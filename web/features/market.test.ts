import { inspectSlice, observe } from "../../worker/src/watch.ts";
import { afterAll, describe, expect, it, vi } from "vitest";
import { ATTRIBUTION, JUP, JUP_POOLS, PRCL, PRCL_POOLS, QUOTE_LIFETIME, type Snapshot } from "../../worker/src/coingecko.ts";
import { dumpNow } from "./model.ts";

vi.stubEnv("NEXT_PUBLIC_BROKER_REHEARSAL", "1");
vi.stubEnv("NEXT_PUBLIC_BROKER_SAME_ORIGIN", "1");
afterAll(() => vi.unstubAllEnvs());
const { DEFAULT_TERMS, REPLAY_LIFETIME, loadPractice, readShorthand, rehearse, validQuote } = await import("./rehearsal.ts");

const started = 1_800_000_000;
const quote: Snapshot = {
  ...JUP, attribution: ATTRIBUTION, asOf: started, midPx: "250000000", feeBps: 30,
  rToken: "400000000000", rUsdc: "100000000000", netBuyUsd: -10, flow: "0",
  pools: [{address: JUP_POOLS[0], dex: "dex", priceUsd: 0.25, dollars: 100000, feeBps: 30, name: "JUP / USDC"}],
};
const plan = { quote, started, input: { ...DEFAULT_TERMS, minPrice: "0.2375" }, steps: [] };

describe("market-backed simulations", () => {
  it("prices JUP with the opening reserves and pauses slicing when five-minute net demand is negative", () => {
    expect(readShorthand("Sell 1,000 FIXT over 48 hours at $0.20 or higher")).toBeNull();
    expect(readShorthand("Sell 1,000 JUP over 48 hours at $0.20 or higher")).toBeTruthy();
    const held = rehearse(plan, "observed");
    expect(held.line[0]).toEqual([started, 0.25]);
    expect(held.terms.qtyTotal).toBe(1_000_000_000n);
    expect(held.report.dump_px).toBe(String(dumpNow(quote, held.terms.qtyTotal)?.px));
    expect(held.report.sold_in_slices).toBe("0");
    expect(held.decisions.at(-1)?.text).toContain("No net buying");
    const replay = loadPractice(JSON.stringify({ ...plan, steps: held.replay }), started + 900);
    expect(rehearse(replay!)).toEqual(held);
    expect(rehearse(replay!, "normal").phase).toBe("Sold");
  });

  it("keeps a PRCL order in its own market through replay, payout and reporting", () => {
    const prcl: Snapshot = {
      ...quote, ...PRCL, midPx: "5000000", rToken: "2000000000000", rUsdc: "10000000000",
      pools: [{...quote.pools[0], address: PRCL_POOLS[0], priceUsd: 0.005, dollars: 10000, name: "PRCL / USDC"}],
    };
    expect(validQuote(prcl, started)).toBe(true);
    expect(validQuote({ ...prcl, pools: quote.pools }, started)).toBe(false);
    expect(validQuote({ ...prcl, mint: JUP.mint }, started)).toBe(false);
    expect(validQuote({ ...quote, pools: [quote.pools[0], quote.pools[0]] }, started)).toBe(false);
    expect(readShorthand("Sell 1,000 JUP over 48 hours at $0.004 or higher", PRCL.symbol)).toBeNull();
    const input = readShorthand("Sell 1,000 PRCL over 48 hours at $0.004 or higher", PRCL.symbol)!;
    const sale = { ...plan, quote: prcl, input };
    const result = rehearse(sale, "normal");
    expect(result.phase).toBe("Sold");
    expect(result.report.dump_px).toBe(String(dumpNow(prcl, result.terms.qtyTotal)?.px));
    const replay = loadPractice(JSON.stringify({ ...sale, steps: [...result.replay, "close"] }), started + 900);
    expect(replay?.quote?.mint).toBe(PRCL.mint);
    const paid = rehearse(replay!);
    expect(paid.phase).toBe("Closed");
    expect(paid.decisions.at(-1)?.text).toContain("PRCL");
    expect(JSON.stringify(paid.decisions)).not.toContain("JUP");
    expect(paid.report).toEqual(result.report);
  });

  it("sells at most ten percent of measured volume in a slice", () => {
    const result = rehearse({ ...plan, quote: { ...quote, netBuyUsd: 10, flow: "40000000" }, steps: ["observed", "observed"] });
    expect(result.report.sold_in_slices).toBe("4000000");
  });

  it("requires a current quote when opening, then expires the saved snapshot", () => {
    expect(validQuote(quote, started + QUOTE_LIFETIME)).toBe(false);
    expect(validQuote({ ...quote, mint: "FIXT" }, started)).toBe(false);
    expect(validQuote({ ...quote, pools: [{ address: "unrelated" }] }, started)).toBe(false);
    expect(validQuote({ ...quote, rToken: "0" }, started)).toBe(false);
    expect(loadPractice(JSON.stringify({ ...plan, quote: null }), started)).toBeNull();
    expect(loadPractice(JSON.stringify({ ...plan, started: started + QUOTE_LIFETIME }), started + 900)).toBeNull();
    expect(loadPractice(JSON.stringify(plan), started + REPLAY_LIFETIME)).toBeNull();
  });
});

it("audits both sides of the scheduled slice decision without advancing the mandate", () => {
  expect(observe(quote)).toMatchObject({reason:"flow",qty:"0",out:null});
  expect(observe({...quote,flow:"600000000"})).toMatchObject({qty:"50000000",reason:"eligible",impact:2});
  expect(inspectSlice(1000n,0n,1000n,quote,1n).reason).toBe("disabled");
  expect(inspectSlice(1000n,100n,1000n,{...quote,rToken:"5000"},1n).reason).toBe("impact");
  expect(inspectSlice(1000n,100n,1000n,quote,9999999999n).reason).toBe("floor");
});
