import { readFileSync } from "node:fs";
import { AccountRole, address, type AccountMeta, type Instruction } from "@solana/kit";
import { ATA_PROGRAM_ID, SYSTEM_PROGRAM_ID, TOKEN_PROGRAM_ID, ataPda } from "rollup-kit-web";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { BidMode, decodeConfig, decodeMandate } from "../../clients/broker/src/index.ts";

// The instructions the program accepted in LiteSVM (`programs/broker/tests/abi_fixtures.rs`).
const fixture = JSON.parse(readFileSync(new URL("../../clients/broker/fixtures/broker.json", import.meta.url), "utf8"));
const recorded = (name: string) => fixture.instructions.find((ix: { name: string }) => ix.name === name);
const create = recorded("createMandate");

process.env.NEXT_PUBLIC_BROKER_PROGRAM_ID = fixture.programId;
process.env.NEXT_PUBLIC_USDC_MINT = create.args.usdcMint;
process.env.NEXT_PUBLIC_AGENT_ADDRESS = create.args.agent;
const chain = await import("./chain.ts");
// Outside a browser there is no page origin: the module's placeholder stands in for it.
const ORIGIN = "https://broker.invalid";

const hex = (bytes: ArrayLike<number>) => Buffer.from(Uint8Array.from(bytes)).toString("hex");
function plain(ix: Instruction) {
  const signer = (m: AccountMeta) => m.role === AccountRole.READONLY_SIGNER || m.role === AccountRole.WRITABLE_SIGNER;
  const writable = (m: AccountMeta) => m.role === AccountRole.WRITABLE || m.role === AccountRole.WRITABLE_SIGNER;
  return { data: hex(ix.data ?? []), accounts: (ix.accounts ?? []).map((m) => [m.address, signer(m), writable(m)]) };
}
const same = (ix: Instruction, name: string) => expect(plain(ix), name).toEqual({ data: recorded(name).data, accounts: recorded(name).accounts });

/** `CreateIdempotent` of the Associated Token program for `owner`'s account of `mint`, paid by `payer`. */
async function tokenAccountFor(payer: string, owner: string, mint: string) {
  return { data: "01", accounts: [[payer, true, true], [await ataPda(address(owner), address(mint)), false, true], [owner, false, false], [mint, false, false], [SYSTEM_PROGRAM_ID, false, false], [TOKEN_PROGRAM_ID, false, false]] };
}

describe("what the owner signs", () => {
  const { owner, mint, usdcMint } = create.args;

  it("refuses unsafe or unexpected custody before signing and preserves the explicit test path", () => {
    const config = decodeConfig(Buffer.from(fixture.samples.config.hex, "hex"));
    const local = { ...config, validator: SYSTEM_PROGRAM_ID, bidMode: BidMode.CommitReveal, revealSecs: 120 };
    expect(() => chain.checkFunding(null, 900)).toThrow("mismatch");
    expect(() => chain.checkFunding({ ...local, usdcMint: config.admin }, 900)).toThrow("mismatch");
    expect(() => chain.checkFunding({ ...local, pause: 1 }, 900)).toThrow("paused");
    expect(() => chain.checkFunding({ ...local, bidMode: BidMode.Direct }, 900)).toThrow("commit and reveal");
    expect(() => chain.checkFunding(local, 420)).toThrow("deadline");
    expect(() => chain.checkFunding(local, 421)).not.toThrow();
    expect(() => chain.checkFunding(config, 900, "")).toThrow("freeze");
    expect(() => chain.checkFunding(config, 900, config.admin)).toThrow("freeze");
    expect(() => chain.checkFunding(config, 900, config.validator)).not.toThrow();
    const cluster = chain.CONFIG.cluster;
    try {
      chain.CONFIG.cluster = "mainnet";
      expect(() => chain.checkFunding(config, 900, config.validator)).toThrow("freeze");
    } finally { chain.CONFIG.cluster = cluster; }
  });

  describe("a new mandate", () => {
    const now = Number(create.args.expiry) - 3600;
    const form = {
      mint: address(mint),
      qtyTotal: BigInt(create.args.qtyTotal),
      minPx: BigInt(create.args.minPx),
      maxSliceQty: BigInt(create.args.maxSliceQty),
      minGap: create.args.minGap,
      expiry: BigInt(create.args.expiry),
    };
    const build = (decimals = 9) => chain.createMandateInstructions(address(owner), BigInt(create.args.id), form, decimals);
    /** `/v1/agent/status` as the hosted seller answers it, five seconds after a tick. */
    const live = { program: fixture.programId, addresses: { agent: { address: create.args.agent, lamports: 1, low_sol: false }, reporter: null }, last_tick_at: now - 5, tick_seconds: 15, caps: { min_mandate_usdc_atoms: 50_000 } };
    /** Answers the status route with `status` (a number is an HTTP failure) and the chain with the mint and config; returns the RPC methods asked. */
    function serve(status: object | number) {
      const config = Buffer.from(fixture.samples.config.hex, "hex");
      config.fill(0, 80, 112);
      config[11] = BidMode.CommitReveal;
      config.writeUInt32LE(60, 12);
      const account = Buffer.alloc(82);
      account.set([9, 1], 44);
      const asked: string[] = [];
      vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
        if (url === `${ORIGIN}/v1/agent/status`) return typeof status === "number" ? new Response("{}", { status }) : new Response(JSON.stringify(status));
        expect(url).toBe(`${ORIGIN}/rpc`);
        const { id, method } = JSON.parse(String(init.body));
        asked.push(method);
        return new Response(JSON.stringify({ jsonrpc: "2.0", id, result: { context: { slot: 1 }, value: [{ owner: fixture.programId, lamports: 1, data: [config.toString("base64"), "base64"] }, { owner: TOKEN_PROGRAM_ID, lamports: 1, data: [account.toString("base64"), "base64"] }].reverse() } }));
      });
      return asked;
    }
    beforeEach(() => void vi.setSystemTime(new Date(now * 1000)));
    afterEach(() => {
      vi.unstubAllGlobals();
      vi.useRealTimers();
    });

    it("is the instruction the program accepted, after making sure the owner can be paid", async () => {
      serve(live);
      await expect(build(6)).rejects.toThrow("disagree");
      const instructions = await build();
      expect(instructions).toHaveLength(2);
      expect(instructions[0].programAddress).toBe(ATA_PROGRAM_ID);
      expect(plain(instructions[0])).toEqual(await tokenAccountFor(owner, owner, usdcMint));
      same(instructions[1], "createMandate");
    });

    it("is not built while the hosted agent is silent, is another wallet, serves another program or cannot be read", async () => {
      // 60 seconds since the last tick is still alive; 61 is not.
      serve({ ...live, last_tick_at: now - 60 });
      expect(await build()).toHaveLength(2);
      for (const [status, why] of [
        [{ ...live, last_tick_at: now - 61 }, "The agent has not ticked for 61 s"],
        [{ ...live, last_tick_at: null }, "has not ticked since it started"],
        [{ ...live, addresses: { agent: { address: owner }, reporter: null } }, `The hosted agent is ${owner}, not the ${create.args.agent}`],
        [{ ...live, program: usdcMint }, `serves program ${usdcMint}`],
        [502, "could not be read"],
      ] as const) {
        const asked = serve(status);
        await expect(build(), why).rejects.toThrow(why);
        // Refused before the chain is read: there is nothing for a wallet to sign.
        expect(asked, why).toEqual([]);
      }
    });

    it("is not built for a mandate the hosted agent would leave alone", async () => {
      // 1,000 tokens at a floor of 0.0008 a token are worth 800 at the floor.
      serve({ ...live, caps: { min_mandate_usdc_atoms: 800_000_000 } });
      expect(await build()).toHaveLength(2);
      const asked = serve({ ...live, caps: { min_mandate_usdc_atoms: 800_000_001 } });
      await expect(build()).rejects.toThrow("worth under 800.000001 devUSDC at its floor alone. This one is worth 800 devUSDC");
      expect(asked).toEqual([]);
    });
  });

  it("cancels with the owner as the signer and the mandate as the account", () => {
    const { owner, mandate } = recorded("cancelMandate").args;
    const instructions = chain.cancelInstructions(address(owner), address(mandate));
    expect(instructions).toHaveLength(1);
    same(instructions[0], "cancelMandate");
  });

  it("closes to the owner's own token accounts, creating them if they are gone", async () => {
    const { caller, mandate } = recorded("closeMandate").args;
    const state = decodeMandate(new Uint8Array(Buffer.from(fixture.samples.mandate.hex, "hex")));
    const instructions = await chain.closeInstructions(address(caller), address(mandate), state);
    expect(instructions).toHaveLength(3);
    expect(plain(instructions[0])).toEqual(await tokenAccountFor(caller, state.owner, state.mint));
    expect(plain(instructions[1])).toEqual(await tokenAccountFor(caller, state.owner, usdcMint));
    same(instructions[2], "closeMandate");
    // Someone else closing an expired mandate pays for the accounts; the owner is still who is paid.
    const stranger = recorded("initConfig").args.admin;
    const byStranger = await chain.closeInstructions(address(stranger), address(mandate), state);
    expect(plain(byStranger[1])).toEqual(await tokenAccountFor(stranger, state.owner, usdcMint));
    expect(plain(byStranger[2]).accounts[0]).toEqual([stranger, true, false]);
    expect(plain(byStranger[2]).accounts.slice(1)).toEqual(recorded("closeMandate").accounts.slice(1));
  });
});

describe("what the pages ask the page's own origin", () => {
  afterEach(() => vi.unstubAllGlobals());
  const answer = (body: unknown, status = 200) => vi.fn(async (_url: string, _init?: RequestInit) => new Response(JSON.stringify(body), { status }));

  it("reads the agents, the markets, the activity and a mandate's log, report and trail from their routes", async () => {
    const fetched = answer({ markets: [{ mint: "Mint1" }], decisions: [{ id: 1 }], report: { qty_sold: "5" }, trail: [], rows: [] });
    vi.stubGlobal("fetch", fetched);
    await chain.fetchAgentStatus();
    await chain.fetchHouseStatus();
    await chain.fetchHeartbeat();
    expect(await chain.fetchMarkets()).toEqual([{ mint: "Mint1" }]);
    expect(await chain.fetchActivity(50)).toEqual([{ id: 1 }]);
    expect(await chain.fetchDecisions("Mandate1")).toEqual([{ id: 1 }]);
    expect(await chain.fetchReport("Mandate1")).toEqual({ qty_sold: "5" });
    expect((await chain.fetchTrail("Mandate1")).trail).toEqual([]);
    await chain.fetchReference("PRCL");
    expect(fetched.mock.calls.map(([url]) => url)).toEqual([
      "/v1/agent/status", "/v1/house/status", "/v1/heartbeat", "/v1/markets", "/v1/activity?limit=50",
      "/v1/mandates/Mandate1/decisions", "/v1/mandates/Mandate1/report", "/v1/mandates/Mandate1/trail", "/v1/market?symbol=PRCL",
    ].map((path) => ORIGIN + path));
  });

  it("asks the faucet for a kit for one address and passes its refusal on as it was written", async () => {
    const fetched = answer({ signature: "5sig", address: "Wallet1" });
    vi.stubGlobal("fetch", fetched);
    expect((await chain.requestKit("Wallet1")).signature).toBe("5sig");
    const [url, init] = fetched.mock.calls[0];
    expect(url).toBe(`${ORIGIN}/v1/faucet`);
    expect(init?.method).toBe("POST");
    expect(JSON.parse(init?.body as string)).toEqual({ address: "Wallet1" });
    vi.stubGlobal("fetch", answer({ error: "this address already had a starter kit", reason: "already_served" }, 429));
    await expect(chain.requestKit("Wallet1")).rejects.toThrow("This address already had a starter kit.");
  });

  it("says which service is down in the service's own sentence, and never invents one", async () => {
    vi.stubGlobal("fetch", answer({ error: "the seller agent is not reachable", upstream: "seller" }, 502));
    await expect(chain.fetchMarkets()).rejects.toThrow("The seller agent is not reachable.");
    vi.stubGlobal("fetch", vi.fn(async () => new Response("<html>bad gateway</html>", { status: 502 })));
    await expect(chain.fetchAgentStatus()).rejects.toThrow("The service answered 502.");
    vi.stubGlobal("fetch", vi.fn(async () => { throw new TypeError("fetch failed"); }));
    await expect(chain.fetchHeartbeat()).rejects.toThrow("The Broker service did not answer.");
  });
});

describe("what the pages read from Solana through /rpc", () => {
  afterEach(() => vi.unstubAllGlobals());
  const { owner, mint, usdcMint } = create.args;
  const base64 = (hex: string) => Buffer.from(hex, "hex").toString("base64");
  /** Answers each JSON-RPC method from `replies`; returns the calls made. */
  function node(replies: Record<string, (params: any[]) => unknown>) {
    const calls: { method: string; params: any[] }[] = [];
    vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
      expect(url).toBe(`${ORIGIN}/rpc`);
      const { id, method, params } = JSON.parse(String(init.body));
      calls.push({ method, params });
      return new Response(JSON.stringify({ jsonrpc: "2.0", id, result: replies[method](params) }));
    });
    return calls;
  }
  const wrapped = (value: unknown) => ({ context: { slot: 1 }, value });
  const held = (data: string, holder = fixture.programId) => ({ owner: holder, lamports: 1, data: [data, "base64"] });

  it("lists the auctions that are not cleared yet with the mandate each sells for", async () => {
    const { listing, mandate } = fixture.pdas;
    const calls = node({
      getProgramAccounts: () => [{ pubkey: listing, account: held(base64(fixture.samples.listingOpen.hex)) }, { pubkey: mandate, account: held("AAAA") }],
      getMultipleAccounts: () => wrapped([held(base64(fixture.samples.mandate.hex))]),
    });
    const rows = await chain.fetchOpenAuctions();
    expect(rows).toHaveLength(1);
    expect(rows[0].address).toBe(listing);
    expect(rows[0].listing.mandate).toBe(mandate);
    expect(rows[0].mandate?.mint).toBe(mint);
    // Listings only ("BRKLISTG" in base58), and only those whose status byte is Open (0, base58 "1").
    const { size, fields } = fixture.layouts.Listing;
    expect(calls[0].params[0]).toBe(fixture.programId);
    expect(calls[0].params[1].filters).toEqual([{ dataSize: size }, { memcmp: { offset: 0, bytes: "C6QGpRcDLdc", encoding: "base58" } }, { memcmp: { offset: fields.status, bytes: "1", encoding: "base58" } }]);
    expect(calls[1].params[0]).toEqual([mandate]);
  });

  it("reads a mandate with its latest listing and that listing's book", async () => {
    const { listing, mandate, book } = fixture.pdas;
    const calls = node({
      getMultipleAccounts: ([keys]) => wrapped(keys.map((key: string) =>
        key === mandate ? held(base64(fixture.samples.mandate.hex)) : key === listing ? held(base64(fixture.samples.listingOpen.hex)) : key === book ? held(base64(fixture.samples.book.hex)) : null)),
    });
    const view = await chain.fetchMandate(address(mandate));
    expect(view?.mandate.owner).toBe(owner);
    expect(view?.listing?.mandate).toBe(mandate);
    expect(view?.book?.listing).toBe(listing);
    expect(calls.map((call) => call.params[0])).toEqual([[mandate], [listing, book]]);
    // An account of another program at that address is not a mandate.
    node({ getMultipleAccounts: () => wrapped([held(base64(fixture.samples.mandate.hex), TOKEN_PROGRAM_ID)]) });
    await expect(chain.fetchMandate(address(mandate))).rejects.toThrow("Mandate not found on Solana devnet.");
  });

  it("reads what a wallet holds, and counts a missing token account as nothing", async () => {
    const token = Buffer.alloc(165);
    token.writeBigUInt64LE(5_000_000_000n, 64);
    const calls = node({ getMultipleAccounts: () => wrapped([{ owner: SYSTEM_PROGRAM_ID, lamports: 4_000_000, data: ["", "base64"] }, held(token.toString("base64"), TOKEN_PROGRAM_ID), null]) });
    expect(await chain.fetchHoldings(address(owner), address(mint))).toEqual({ lamports: 4_000_000n, token: 5_000_000_000n, usdc: 0n });
    expect(calls[0].params[0]).toEqual([owner, await ataPda(address(owner), address(mint)), await ataPda(address(owner), address(usdcMint))]);
  });

  it("says that Solana devnet did not answer, or that the proxy is limiting, and nothing else", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => { throw new TypeError("fetch failed"); }));
    await expect(chain.fetchMandates(address(owner))).rejects.toThrow("Solana devnet did not answer.");
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ jsonrpc: "2.0", id: null, error: { code: -32000, message: "neither RPC answered" } }), { status: 502 })));
    await expect(chain.fetchOpenAuctions()).rejects.toThrow("Solana devnet did not answer.");
    vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 429 })));
    await expect(chain.fetchHoldings(address(owner), address(mint))).rejects.toThrow("Too many chain reads");
  });
});
