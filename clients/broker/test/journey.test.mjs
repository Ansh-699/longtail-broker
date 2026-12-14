// The planning of scripts/real-journey.mjs: what it asks for before it
// sends, what it prints, the amounts it derives from the pool and the checks
// it runs on what it reads back. Nothing here touches the network.
import { readFileSync } from "node:fs";
import { getBase58Decoder } from "@solana/kit";
import { describe, expect, it, vi } from "vitest";

import { DEV_USDC, MARKETS, atoms, flags, units } from "../../../scripts/lib.mjs";
import { main, missing, parse, plan, readTx, sliceChecks, terms, trailChecks } from "../../../scripts/real-journey.mjs";
import * as broker from "../src/index.ts";

const [PROGRAM, AGENT, HOUSE, S, A, B] = [
  "7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw",
  "8SFqwqnq4whPhs8icwHA2hQg3hUoN1qrCLK1SBx3WKwe",
  "8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR",
  "CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8",
  "9tx4seFJySyuKkR9TyJJYdrvejBnJWVDSwBSKFCxXFxk",
  "3otH3AHWqkqgSVfKFkrxyDqd2vK6LcaqigHrFEmWcGuo",
];
const KEY_PATH = "/somewhere/private/funder-key.json";
const ALL = ["--site", "https://broker.example/x?y", "--program", PROGRAM, "--agent", AGENT, "--house", HOUSE, "--funder", KEY_PATH];

describe("the journey's command line", () => {
  it("is a plan unless --send is given, with the plan's defaults", () => {
    const o = parse([]);
    expect(o.send).toBe(false);
    expect([o.site, o.program, o.agent, o.house, o.funder, o.out]).toEqual([null, null, null, null, null, null]);
    expect(o.market.symbol).toBe("devSAMO");
    expect([o.qty, o.expiryMin]).toEqual([5_000_000_000n, 16]);
    expect([o.l1, o.fallback]).toEqual(["https://api.devnet.solana.com/", "https://rpc.magicblock.app/devnet"]);
    expect(parse(["--fallback", "none"]).fallback).toBeNull();
    expect(parse([...ALL, "--send"]).send).toBe(true);
    // Only the origin of the site is kept.
    expect(parse(ALL).site).toBe("https://broker.example");
  });

  it("names every flag --send needs and takes none from the environment", () => {
    expect(missing(parse([]))).toEqual(["--site", "--program", "--agent", "--house", "--funder"]);
    expect(missing(parse(ALL))).toEqual([]);
    for (let drop = 0; drop < ALL.length; drop += 2) {
      const argv = ALL.filter((_, at) => at !== drop && at !== drop + 1);
      expect(missing(parse(argv))).toEqual([ALL[drop]]);
    }
    process.env.BROKER_PROGRAM_ID = PROGRAM;
    try {
      expect(missing(parse([]))).toContain("--program");
    } finally {
      delete process.env.BROKER_PROGRAM_ID;
    }
  });

  it("refuses --send before anything is read when a prerequisite is not on the command line", async () => {
    const network = vi.spyOn(globalThis, "fetch").mockRejectedValue(new Error("the network was touched"));
    const printed = vi.spyOn(console, "log").mockImplementation(() => {});
    try {
      await expect(main(["--send"])).rejects.toThrow("--send needs --site, --program, --agent, --house, --funder on the command line");
      for (let drop = 0; drop < ALL.length; drop += 2) {
        const argv = ALL.filter((_, at) => at !== drop && at !== drop + 1);
        await expect(main([...argv, "--send"])).rejects.toThrow(`--send needs ${ALL[drop]} on the command line`);
      }
      // Refused first: it never said it was sending.
      expect(printed).not.toHaveBeenCalled();
      expect(network).not.toHaveBeenCalled();
    } finally {
      network.mockRestore();
      printed.mockRestore();
    }
  });

  it("prints the plan and returns 0 without --send, the key file's path nowhere in it", async () => {
    const network = vi.spyOn(globalThis, "fetch").mockRejectedValue(new Error("the network was touched"));
    const printed = vi.spyOn(console, "log").mockImplementation(() => {});
    try {
      expect(await main(ALL)).toBe(0);
      expect(await main([])).toBe(0);
      const text = printed.mock.calls.flat().join("\n");
      expect(text).toContain("plan only: reads nothing and sends nothing");
      expect(text).toContain("[12] Everything goes back to the funder");
      expect(text).toContain("(all given)");
      expect(text).toContain("(not given here: --site, --program, --agent, --house, --funder)");
      expect(text).not.toContain(KEY_PATH);
      expect(network).not.toHaveBeenCalled();
    } finally {
      network.mockRestore();
      printed.mockRestore();
    }
  });

  it("refuses what it cannot run", () => {
    expect(() => parse(["--sned"])).toThrow(/unknown argument/);
    expect(() => parse(["--site"])).toThrow(/takes 1 value/);
    expect(() => parse(["--site", "not a url"])).toThrow();
    expect(() => parse(["--program", "not-an-address"])).toThrow();
    expect(() => parse(["--agent", AGENT, "--house", AGENT])).toThrow(/same key/);
    expect(() => parse(["--qty", "0"])).toThrow(/more than nothing/);
    expect(() => parse(["--qty", "1.0000000001"])).toThrow(/at most 9 decimals/);
    expect(() => parse(["--expiry-min", "11"])).toThrow(/12 to 120/);
    expect(() => parse(["--market", DEV_USDC])).toThrow(/--market is one of/);
    expect(parse(["--market", MARKETS[1].mint, "--qty", "2.5"]).qty).toBe(2_500_000n);
  });

  it("shares its flag and amount reading with the setup script", () => {
    expect(flags(["--fund", "a", "--fund", "b", "--send"], { fund: 1, send: 0 })).toEqual({ fund: [["a"], ["b"]], send: [[]] });
    expect(() => flags(["--toString"], { fund: 1 })).toThrow(/unknown argument/);
    expect(() => flags(["--fund", "--send"], { fund: 1, send: 0 })).toThrow(/takes 1 value/);
    expect([atoms("0.25", 9, "x"), atoms("3", 6, "x"), atoms("0.000001", 6, "x")]).toEqual([250_000_000n, 3_000_000n, 1n]);
    expect(() => atoms("1e3", 6, "x")).toThrow();
    expect([units(250_000_000n, 9), units(3_000_000n, 6), units(1n, 6), units(0n, 9)]).toEqual(["0.25", "3", "0.000001", "0"]);
  });
});

describe("the journey's plan", () => {
  it("has thirteen steps that name every endpoint and every address known before the run", async () => {
    const o = parse(ALL);
    const steps = await plan(o);
    expect(steps.map((step) => step.n)).toEqual([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    expect(steps.every((step) => step.title && step.lines.length >= 2)).toBe(true);
    const text = steps.flatMap((step) => [step.title, ...step.lines]).join("\n");
    const [config, payer] = await Promise.all([broker.configPda(o.program), broker.payerPda(o.program)]);
    for (const endpoint of ["/v1/agent/status", "/v1/house/status", "/v1/parse", "/v1/mandates/<mandate>/report", "/v1/mandates/<mandate>/decisions", "/v1/mandates/<mandate>/trail"]) {
      expect(text).toContain(`https://broker.example${endpoint}`);
    }
    for (const known of [PROGRAM, AGENT, HOUSE, config, payer, o.market.mint, o.market.pool, DEV_USDC, broker.WHIRLPOOL_PROGRAM_ID, "https://api.devnet.solana.com/", "https://rpc.magicblock.app/devnet"]) {
      expect(text).toContain(known);
    }
    // The key file is a path the script reads with --send: it is never printed.
    expect(text).not.toContain(KEY_PATH);
    expect(text).not.toContain("funder-key");
    // What is the script's own is called so.
    expect(text).toMatch(/M buys from the pool \(a real trade by a journey wallet\)/);
    expect(text).toMatch(/also when a step above failed/);
  });

  it("prints placeholders, not guesses, for what was not given", async () => {
    const text = (await plan(parse([]))).flatMap((step) => step.lines).join("\n");
    for (const placeholder of ["<--site>/v1/agent/status", "program <--program>", "agent <--agent>", "house <--house>", "<the config PDA of --program>"]) expect(text).toContain(placeholder);
    expect(text).toContain("5 devSAMO");
    expect((await plan(parse(["--expiry-min", "30"]))).flatMap((step) => step.lines).join("\n")).not.toContain("only the 5-minute auction fits");
  });
});

// The devSAMO/devUSDC pool as captured for the program's own tests.
const ORCA = new URL("../../../programs/broker/tests/fixtures/orca/", import.meta.url);
const slice = JSON.parse(readFileSync(new URL("slice.json", ORCA), "utf8"));
const state = broker.decodeWhirlpool(new Uint8Array(readFileSync(new URL(`accounts/${slice.pool}.bin`, ORCA))));
const market = parse([]).market;

describe("the journey's terms, from the captured pool", () => {
  const t = terms(state, market, DEV_USDC, 5_000_000_000n);
  const mid = BigInt(slice.measure.mid_px);

  it("sets the floor at 95% of the pool's mid price and slices at a tenth", () => {
    expect(t.midPx).toBe(mid);
    expect(t.minPx).toBe((mid * 95n) / 100n);
    expect(t.maxSliceQty).toBe(500_000_000n);
    // What the hosted agent compares with SELLER_MIN_MANDATE_USDC_ATOMS (agent/src/caps.rs).
    expect(t.value).toBe((5_000_000_000n * t.minPx) / broker.PX_SCALE);
  });

  it("has bidder A win under the program's and the house agent's rules", () => {
    const dump = broker.dumpPx(t.qty, slice.measure.r_token, slice.measure.r_usdc, slice.measure.fee_bps);
    expect(t.reservePx).toBe(dump > t.minPx ? dump : t.minPx);
    // agent/src/rules.rs, house_bid: the dump price plus 50 bps, rounded up.
    expect(t.housePx).toBe(dump + (dump * 50n + 9_999n) / 10_000n);
    expect(t.a.px).toBe(mid + (mid * 200n + 9_999n) / 10_000n);
    expect(t.a.px > t.housePx && t.housePx >= t.reservePx && t.reservePx > t.b.px).toBe(true);
    expect([t.a.qty, t.b.qty, t.buyQty]).toEqual([3_000_000_000n, 5_000_000_000n, 2_000_000_000n]);
    expect(t.b.px).toBe(t.minPx);
    // Each bid locks exactly its cost, and is one the program takes.
    expect([t.a.locked, t.b.locked]).toEqual([broker.cost(t.a.qty, t.a.px), broker.cost(t.b.qty, t.b.px)]);
    expect(t.a.qty >= broker.minBidQty(t.qty) && t.b.px >= t.minPx).toBe(true);
  });

  it("pays the pool enough for the market buyer's two fifths", () => {
    const bought = broker.orcaQuote(state, DEV_USDC, t.buyIn);
    expect(bought >= t.buyQty).toBe(true);
    expect(bought <= (t.buyQty * 102n) / 100n).toBe(true);
    // A tenth of that purchase is a slice the mandate allows.
    expect(bought / 10n > 0n && bought / 10n <= t.maxSliceQty).toBe(true);
  });

  it("refuses a quantity too small to bid on or to slice", () => {
    expect(() => terms(state, market, DEV_USDC, 4n)).toThrow(/too small/);
    expect(() => terms(state, market, market.mint, 5_000_000_000n)).toThrow(/USDC mint/);
  });
});

// One slice_swap as `getTransaction` (encoding json) returns it: the agent
// pays, the program's instruction carries the quantity, the Whirlpool
// program runs inside it and the two vaults move.
const [VAULT_T, VAULT_USDC, MANDATE] = [slice.slice.vault_t, slice.slice.vault_usdc, slice.slice.mandate];
const QTY = 200_000_000n;
async function sliceTx({ payer = AGENT, sold = QTY, out = 2_004n, inner = broker.WHIRLPOOL_PROGRAM_ID, err = null } = {}) {
  const ix = await broker.sliceSwap(PROGRAM, { agent: AGENT, mandate: MANDATE, mint: market.mint, usdcMint: DEV_USDC, qty: QTY, swapProgram: broker.WHIRLPOOL_PROGRAM_ID, route: [], routeData: Uint8Array.of(1, 2, 3) });
  // The last two keys come from a lookup table, as in a version 0 transaction.
  const keys = [payer, VAULT_T, VAULT_USDC, MANDATE, PROGRAM];
  const loaded = { writable: [inner], readonly: ["ComputeBudget111111111111111111111111111111"] };
  const balance = (accountIndex, amount) => ({ accountIndex, mint: "x", uiTokenAmount: { amount: String(amount) } });
  return {
    slot: 7,
    transaction: {
      message: {
        header: { numRequiredSignatures: 1 },
        accountKeys: keys,
        instructions: [
          { programIdIndex: 6, accounts: [], data: "3DTZbgwsozUF" },
          { programIdIndex: 4, accounts: [0, 3, 1, 2], data: getBase58Decoder().decode(ix.data) },
        ],
      },
    },
    meta: { err, loadedAddresses: loaded, innerInstructions: [{ index: 1, instructions: [{ programIdIndex: 5, accounts: [], data: "" }] }], preTokenBalances: [balance(1, 2_000_000_000n), balance(2, 30_717n)], postTokenBalances: [balance(1, 2_000_000_000n - sold), balance(2, 30_717n + out)] },
  };
}
const m = { agent: AGENT, vaultT: VAULT_T, vaultUsdc: VAULT_USDC, minPx: 9_536n, maxSliceQty: 500_000_000n };
const results = (found) => Object.fromEntries(found.checks.map(([name, pass]) => [name, pass]));

describe("a slice, read from the chain", () => {
  it("reads who paid, what the program was asked and what moved", async () => {
    const read = readTx(await sliceTx(), PROGRAM);
    expect([read.slot, read.payer, read.ok, read.signers]).toEqual([7, AGENT, true, [AGENT]]);
    // Only the program's own instructions, by the names the agent's trail uses.
    expect(read.actions).toEqual(["slice_swap"]);
    expect(read.instructions[0].accounts).toEqual([AGENT, MANDATE, VAULT_T, VAULT_USDC]);
    expect(read.innerPrograms).toEqual([broker.WHIRLPOOL_PROGRAM_ID]);
    expect([read.delta(VAULT_T), read.delta(VAULT_USDC), read.delta(MANDATE)]).toEqual([-QTY, 2_004n, 0n]);
    expect(readTx(await sliceTx({ err: { InstructionError: [1, { Custom: 0x7010 }] } }), PROGRAM).ok).toBe(false);
    // Every opcode has its name; one the client does not know is numbered.
    const unknown = await sliceTx();
    unknown.transaction.message.instructions[1].data = getBase58Decoder().decode(Uint8Array.of(200));
    expect(readTx(unknown, PROGRAM).actions).toEqual(["unknown_200"]);
  });

  it("passes a slice the agent sold through the pool at or above the floor", async () => {
    const found = sliceChecks(readTx(await sliceTx(), PROGRAM), m);
    expect([found.qty, found.out]).toEqual([QTY, 2_004n]);
    expect(found.checks.map(([, pass]) => pass)).toEqual([true, true, true, true, true]);
  });

  it("fails each check on the slice that breaks it", async () => {
    const check = async (change, cap = m) => results(sliceChecks(readTx(await sliceTx(change), PROGRAM), cap));
    expect((await check({ payer: HOUSE }))["signed by the hosted agent"]).toBe(false);
    expect((await check({ err: { InstructionError: [1, { Custom: 1 }] } }))["signed by the hosted agent"]).toBe(false);
    expect((await check({ inner: "8pzbuYJD4za58DAozoe3UNxaMiLwf6nD8DFrjtGrrMuj" }))["the swap ran inside the Whirlpool program"]).toBe(false);
    expect((await check({ sold: QTY + 1n }))["the token vault went down by the slice exactly"]).toBe(false);
    expect((await check({ sold: QTY - 1n }))["the token vault went down by the slice exactly"]).toBe(false);
    // 0.2 tokens at a floor of 9,536 need 1,908 atoms (rounded up).
    expect((await check({ out: 1_908n }))["the proceeds are at or above the floor"]).toBe(true);
    expect((await check({ out: 1_907n }))["the proceeds are at or above the floor"]).toBe(false);
    expect((await check({ out: 0n }))["the proceeds are at or above the floor"]).toBe(false);
    expect((await check({}, { ...m, maxSliceQty: QTY - 1n }))["the slice is at most the mandate's cap"]).toBe(false);
  });
});

describe("a mandate's trail", () => {
  const who = { seller: S, agent: AGENT, house: HOUSE, a: A, b: B };
  const entry = (signer, ...actions) => ({ signature: `${signer.slice(0, 4)}-${actions.join("-")}-${Math.random()}`, signer, ok: true, actions });
  const whole = () => [
    entry(S, "create_mandate"),
    entry(AGENT, "list_block"),
    entry(AGENT, "open_auction"),
    entry(A, "place_bid"),
    entry(B, "place_bid"),
    entry(HOUSE, "place_bid"),
    entry(A, "reveal_bid"),
    entry(B, "reveal_bid"),
    entry(HOUSE, "reveal_bid"),
    entry(AGENT, "clear"),
    entry(AGENT, "settle"),
    // Two refunds in one transaction count as two.
    entry(AGENT, "claim_refund", "claim_refund"),
    entry(AGENT, "withdraw_listing"),
    entry(AGENT, "close_book"),
    entry(AGENT, "slice_swap"),
    entry(S, "close_mandate"),
  ];
  const failed = (trail) => trailChecks(trail, who).filter(([, pass]) => !pass).map(([name]) => name);

  it("passes the whole sale", () => {
    const checks = trailChecks(whole(), who);
    expect(checks).toHaveLength(8);
    expect(failed(whole())).toEqual([]);
    // Every check says what it saw.
    expect(checks.every(([, , detail]) => detail.length > 0)).toBe(true);
  });

  it("fails the check of whatever is missing or signed by the wrong key", () => {
    const without = (signer, action) => whole().filter((found) => !(found.signer === signer && found.actions.includes(action)));
    expect(failed(without(HOUSE, "place_bid"))).toEqual(["three sealed bids: bidder A, bidder B and the hosted house agent"]);
    expect(failed(without(HOUSE, "reveal_bid"))).toEqual(["three reveals, each by its own bidder"]);
    expect(failed(without(AGENT, "slice_swap"))).toEqual(["at least one slice, every one signed by the hosted agent"]);
    expect(failed(without(AGENT, "close_book"))).toEqual(["clear, settle, withdraw_listing and close_book"]);
    expect(failed(without(AGENT, "claim_refund"))).toEqual(["two refunds: bidder B's and the house agent's"]);
    expect(failed(without(S, "close_mandate"))).toEqual(["close_mandate, signed by the seller"]);
    // The script's own wallet listing or slicing is not the hosted agent doing it.
    expect(failed([...without(AGENT, "list_block"), entry(S, "list_block")])).toEqual(["one list_block and one open_auction, signed by the hosted agent"]);
    expect(failed([...whole(), entry(S, "slice_swap")])).toEqual(["at least one slice, every one signed by the hosted agent"]);
    // The house's reveal sent by somebody else is not the house agent revealing.
    expect(failed([...without(HOUSE, "reveal_bid"), entry(AGENT, "reveal_bid")])).toEqual(["three reveals, each by its own bidder"]);
    expect(failed([...whole(), entry(AGENT, "list_block")])).toEqual(["one list_block and one open_auction, signed by the hosted agent"]);
  });

  it("does not count a transaction that failed on chain", () => {
    const trail = whole().map((found) => (found.actions.includes("slice_swap") ? { ...found, ok: false } : found));
    expect(failed(trail)).toEqual(["at least one slice, every one signed by the hosted agent"]);
    // A failed attempt beside the real one changes nothing.
    expect(failed([...whole(), { ...entry(HOUSE, "place_bid"), ok: false }])).toEqual([]);
  });
});
