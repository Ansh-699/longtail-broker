import { readFileSync } from "node:fs";
import { AccountRole, address, type AccountMeta, type Instruction } from "@solana/kit";
import { ATA_PROGRAM_ID, SYSTEM_PROGRAM_ID, TOKEN_PROGRAM_ID, ataPda } from "rollup-kit-web";
import { afterEach, describe, expect, it, vi } from "vitest";

import { BidMode, decodeConfig, decodeMandate } from "../../clients/broker/src/index.ts";

// The instructions the program accepted in LiteSVM (`programs/broker/tests/abi_fixtures.rs`).
const fixture = JSON.parse(readFileSync(new URL("../../clients/broker/fixtures/broker.json", import.meta.url), "utf8"));
const recorded = (name: string) => fixture.instructions.find((ix: { name: string }) => ix.name === name);
const create = recorded("createMandate");

process.env.NEXT_PUBLIC_BROKER_PROGRAM_ID = fixture.programId;
process.env.NEXT_PUBLIC_USDC_MINT = create.args.usdcMint;
process.env.NEXT_PUBLIC_AGENT_ADDRESS = create.args.agent;
process.env.NEXT_PUBLIC_WORKER_URL = "https://worker.example/";
const chain = await import("./chain.ts");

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

  it("creates a mandate with the instruction the program accepted, after making sure the owner can be paid", async () => {
    vi.setSystemTime(new Date((Number(create.args.expiry) - 3600) * 1000));
    const config = Buffer.from(fixture.samples.config.hex, "hex");
    config.fill(0, 80, 112);
    config[11] = BidMode.CommitReveal;
    config.writeUInt32LE(60, 12);
    const account = Buffer.alloc(82);
    account.set([9, 1], 44);
    vi.stubGlobal("fetch", async (_url: string, init: RequestInit) => {
      const { id } = JSON.parse(String(init.body));
      return new Response(JSON.stringify({ jsonrpc: "2.0", id, result: { context: { slot: 1 }, value: [{ owner: fixture.programId, lamports: 1, data: [config.toString("base64"), "base64"] }, { owner: TOKEN_PROGRAM_ID, lamports: 1, data: [account.toString("base64"), "base64"] }].reverse() } }));
    });
    const form = {
      mint: address(mint),
      qtyTotal: BigInt(create.args.qtyTotal),
      minPx: BigInt(create.args.minPx),
      maxSliceQty: BigInt(create.args.maxSliceQty),
      minGap: create.args.minGap,
      expiry: BigInt(create.args.expiry),
    };
    const build = (decimals: number) => chain.createMandateInstructions(address(owner), BigInt(create.args.id), form, decimals);
    await expect(build(6)).rejects.toThrow("disagree");
    const instructions = await build(9);
    vi.unstubAllGlobals();
    vi.useRealTimers();
    expect(instructions).toHaveLength(2);
    expect(instructions[0].programAddress).toBe(ATA_PROGRAM_ID);
    expect(plain(instructions[0])).toEqual(await tokenAccountFor(owner, owner, usdcMint));
    same(instructions[1], "createMandate");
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

describe("what the pages ask the Worker", () => {
  afterEach(() => vi.unstubAllGlobals());
  const answer = (body: unknown, status = 200) => vi.fn(async (_url: string, _init?: RequestInit) => new Response(JSON.stringify(body), { status }));

  it("reads the token, its depth, the decisions and the report from their routes", async () => {
    const fetched = answer({ decisions: [{ id: 1 }], report: { qty_sold: "5" }, mint: "Mint1", decimals: 9, symbol: "THIN", rToken: "1", rUsdc: "2", midPx: "3", feeBps: 30 });
    vi.stubGlobal("fetch", fetched);
    expect((await chain.fetchToken("Mint1")).symbol).toBe("THIN");
    expect((await chain.fetchDepth("Mint1", 9)).rToken).toBe("1");
    expect(await chain.fetchDecisions("Mandate1")).toEqual([{ id: 1 }]);
    expect(await chain.fetchReport("Mandate1")).toEqual({ qty_sold: "5" });
    expect(fetched.mock.calls.map(([url]) => url)).toEqual([
      "https://worker.example/v1/token/Mint1",
      "https://worker.example/v1/pools/Mint1?decimals=9",
      "https://worker.example/v1/mandates/Mandate1/decisions",
      "https://worker.example/v1/mandates/Mandate1/report",
    ]);
  });

  it("rejects a partial or invalid pool before calculating a price", async () => {
    for (const change of [{ midPx: "0" }, { feeBps: -1 }, { feeBps: 0.5 }, { rUsdc: "unknown" }, { rToken: "0" }]) {
      vi.stubGlobal("fetch", answer({ rToken: "1", rUsdc: "2", midPx: "3", feeBps: 30, ...change }));
      await expect(chain.fetchDepth("Mint1", 9)).rejects.toThrow("No reliable pool");
    }
  });

  it("refuses mismatched mints and unsupported decimal counts before calculating amounts", async () => {
    for (const token of [{ mint: "Mint2", decimals: 9 }, { mint: "Mint1", decimals: -1 }, { mint: "Mint1", decimals: 1e10 }, { mint: "Mint1", decimals: null }]) {
      vi.stubGlobal("fetch", answer(token));
      await expect(chain.fetchToken("Mint1")).rejects.toThrow("Token metadata");
    }
  });

  it("sends a sentence with the person's access token and returns the form or what is missing", async () => {
    const fetched = answer({ form: { qty_total: 5 } });
    vi.stubGlobal("fetch", fetched);
    expect(await chain.parseSentence("access-token", "sell 5", "Mint1", 9)).toEqual({ form: { qty_total: 5 } });
    const [url, init] = fetched.mock.calls[0];
    expect(url).toBe("https://worker.example/v1/parse");
    expect(init?.method).toBe("POST");
    expect(new Headers(init?.headers).get("authorization")).toBe("Bearer access-token");
    expect(JSON.parse(init?.body as string)).toEqual({ text: "sell 5", mint: "Mint1", decimals: 9 });

    // A form the rules refused is an answer, not a failure.
    vi.stubGlobal("fetch", answer({ problems: ["quantity"] }, 422));
    expect(await chain.parseSentence("t", "dump it", "Mint1", 9)).toEqual({ problems: ["quantity"] });
  });

  it("turns a refusal into the Worker's own sentence", async () => {
    vi.stubGlobal("fetch", answer({ error: "log in first" }, 401));
    await expect(chain.parseSentence("bad", "x", "Mint1", 9)).rejects.toThrow("log in first");
    vi.stubGlobal("fetch", vi.fn(async () => new Response("<html>bad gateway</html>", { status: 502 })));
    await expect(chain.fetchToken("Mint1")).rejects.toThrow("The service answered 502.");
  });
});
