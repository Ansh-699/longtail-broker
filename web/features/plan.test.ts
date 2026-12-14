import { describe, expect, it } from "vitest";
import { JUP, type Snapshot } from "../../worker/src/coingecko.ts";
import { slicePace } from "./model.ts";
import { PLAN_ONLY, REFRESH_NOTE, paceVerdict, planSale, readQuote, sliceVerdict, suggestedBlock, type Plan, type PlanInput } from "./plan.ts";

const NOW = 1_797_266_900;
/** `GET /v1/market?symbol=JUP` with round numbers: 400,000 JUP against $100,000 at $0.25, 0.30%, 50 JUP of net buying in five minutes. */
const quote: Snapshot = {
  ...JUP, rToken: "400000000000", rUsdc: "100000000000", feeBps: 30, midPx: "250000000",
  pools: [{ address: "4Ui9QdDNuUaAGqCPcDSp191QrixLzQiLxJ1Gnqvz3szP", name: "JUP / USDC", dex: "orca", dollars: 100_000, priceUsd: 0.25, feeBps: 30 }],
  attribution: "fixed payload of the unit test", asOf: NOW - 5, netBuyUsd: 12.5, flow: "50000000",
};
/** 1,000 JUP, floor 5% under the price, the default cap (5% of the block: 50 JUP), 48 hours. */
const input: PlanInput = { quantity: "1000", floorPercent: "5", maxSlice: "", deadlineHours: "48" };
const JUP_ATOMS = 1_000_000n;

function plan(change: Partial<Snapshot> = {}, typed: Partial<PlanInput> = {}): Plan {
  const result = planSale({ ...quote, ...change }, "JUP", { ...input, ...typed }, NOW);
  if (!("plan" in result)) throw new Error(JSON.stringify(result));
  return result.plan;
}

describe("the mainnet plan", () => {
  it("is a plan and says so in one fixed line", () => {
    expect(PLAN_ONLY).toBe("Plan only. Mainnet data from CoinGecko. Nothing is signed or sent. The hosted agent executes on Solana devnet with test tokens.");
    expect(REFRESH_NOTE).toBe("This page asks again every 60 seconds. The Worker reuses one CoinGecko answer for up to 90 seconds and refuses a reading 3 minutes old or older.");
  });

  it("estimates the dump by the program's formula and sets the reserve to the higher of it and the floor", () => {
    const p = plan();
    // 100,000 * 1,000 / 401,000 = 249.376558 dollars, less 0.30% = 248.628428: 0.248628 a token, 54 bps under the price.
    expect(p.dump).toEqual({ usdc: 248_628_428n, px: 248_628_428n, belowMidBps: 54 });
    expect(p.values).toMatchObject({ qtyTotal: 1_000n * JUP_ATOMS, minPx: 237_500_000n, maxSliceQty: 50n * JUP_ATOMS, minGap: 60, expiry: BigInt(NOW + 48 * 3600) });
    expect([p.reservePx, p.reserveFrom]).toEqual([248_628_428n, "dump"]);
    // A floor above the dump price is the reserve instead: 1% under the price is 0.2475.
    const high = plan({}, { quantity: "20000", floorPercent: "1" });
    expect(high.dump.px).toBeLessThan(247_500_000n);
    expect([high.reservePx, high.reserveFrom]).toEqual([247_500_000n, "floor"]);
  });

  it("sizes the first slice by a tenth of net buying while that is under the cap", () => {
    const p = plan();
    expect(p.slice).toEqual({ allowed: true, binds: "flow", qty: 5n * JUP_ATOMS, cap: 50n * JUP_ATOMS, tenthOfFlow: 5n * JUP_ATOMS, flow: 50n * JUP_ATOMS, impactBps: 1, out: 1_246_234n, px: 249_246_800n });
    expect(sliceVerdict(p)).toBe("Once the auction is over, the slice rules would allow a first slice of 5 JUP on this reading. A tenth of the net buying of the last five minutes sets its size.");
    // 200 slices, 199 gaps of 60 seconds after a five-minute auction.
    expect(p.pace).toEqual({ slices: 200n, seconds: 12_240n, fits: true });
    expect(paceVerdict(p, NOW)).toBe("Slices alone would need at least 3h 24m for the whole block: 200 slices of up to 5 JUP, one every 60 seconds, after the shortest auction (5 minutes). The deadline is 2d 0h away, so it fits.");
  });

  it("sizes it by the owner's cap once a tenth of net buying reaches the cap", () => {
    const p = plan({ flow: "2000000000" });
    expect(p.slice).toMatchObject({ allowed: true, binds: "cap", qty: 50n * JUP_ATOMS, tenthOfFlow: 200n * JUP_ATOMS });
    expect(sliceVerdict(p)).toBe("Once the auction is over, the slice rules would allow a first slice of 50 JUP on this reading. Your cap sets its size.");
    expect(p.pace).toEqual({ slices: 20n, seconds: 1_440n, fits: true });
    // Exactly at the cap it is the cap that binds, not the flow.
    expect(plan({ flow: "500000000" }).slice.binds).toBe("cap");
    expect(plan({ flow: "499999990" }).slice.binds).toBe("flow");
  });

  it("waits, and says why, when nobody buys on balance", () => {
    const p = plan({ flow: "0", netBuyUsd: -165.7 });
    expect(p.slice).toMatchObject({ allowed: false, binds: "flow", qty: 0n, out: null, px: null });
    expect(sliceVerdict(p)).toBe("The rules would wait: nobody bought on balance in the last five minutes, so there is nothing to sell into.");
    expect(p.pace).toBeNull();
    expect(paceVerdict(p, NOW)).toBe("No slice is allowed now, so there is no rate to go by. While that holds, slices sell nothing and only the auction can.");
  });

  it("waits when the slice would move the modelled pool by more than 50 bps, and does not shrink it", () => {
    // A cap of 5,000 JUP with 60,000 JUP of net buying: 5,000 / 405,000 is 124 bps.
    const p = plan({ flow: "60000000000" }, { quantity: "100000", maxSlice: "5000" });
    expect(p.slice).toMatchObject({ allowed: false, binds: "impact", qty: 5_000n * JUP_ATOMS, impactBps: 124 });
    expect(sliceVerdict(p)).toBe("The rules would wait: a slice of 5,000 JUP would move the modelled pool by 124 bps, over the 50 bps limit. The rules do not shrink a slice to fit. They wait.");
    expect(p.pace).toBeNull();
    // 50 bps passes and 51 does not: 2,010 JUP into 400,000 is 49.99 bps, rounded up to 50; 2,011 is 50.02, rounded up to 51.
    expect(plan({ flow: "60000000000" }, { quantity: "100000", maxSlice: "2010" }).slice).toMatchObject({ allowed: true, impactBps: 50 });
    expect(plan({ flow: "60000000000" }, { quantity: "100000", maxSlice: "2011" }).slice).toMatchObject({ allowed: false, binds: "impact", impactBps: 51 });
  });

  it("waits when the modelled pool would pay less than the floor", () => {
    // A floor at the price itself: the pool's fee alone puts every slice under it.
    const p = plan({}, { floorPercent: "0" });
    expect(p.values.minPx).toBe(250_000_000n);
    expect(p.slice).toMatchObject({ allowed: false, binds: "floor", qty: 5n * JUP_ATOMS, px: 249_246_800n });
    expect(sliceVerdict(p)).toBe("The rules would wait: the modelled pool would pay $0.249246 per JUP for a slice of 5 JUP, under your floor of $0.25.");
    expect([p.reservePx, p.reserveFrom]).toEqual([250_000_000n, "floor"]);
  });

  it("is auction only with a cap of zero", () => {
    const p = plan({}, { maxSlice: "0" });
    expect(p.slice).toMatchObject({ allowed: false, binds: "disabled", cap: 0n });
    expect(sliceVerdict(p)).toBe("Auction only: the slice cap is zero, so nothing would be sold in slices.");
    expect(p.pace).toBeNull();
    expect(paceVerdict(p, NOW)).toBe("With no slices, whatever the auction does not sell stays unsold.");
  });

  it("says when slices cannot finish before the deadline at the present rate", () => {
    // 12,240 seconds are needed and three hours are 10,800.
    const p = plan({}, { deadlineHours: "3" });
    expect(p.pace).toEqual({ slices: 200n, seconds: 12_240n, fits: false });
    expect(paceVerdict(p, NOW)).toBe("Slices alone cannot finish the whole block before the deadline at this rate: 200 slices of up to 5 JUP, one every 60 seconds, after the shortest auction (5 minutes), need at least 3h 24m, and the deadline is 3h 00m away.");
    // The deadline itself does not fit: the sale must end before it.
    expect(plan({}, { deadlineHours: "3.4" }).pace?.fits).toBe(false);
    expect(plan({}, { deadlineHours: "3.41" }).pace?.fits).toBe(true);
  });

  it("refuses a reading three minutes old or older in plain words, and anything that is not a pool", () => {
    expect(planSale({ ...quote, asOf: NOW - 179 }, "JUP", input, NOW)).toHaveProperty("plan");
    expect(planSale({ ...quote, asOf: NOW - 180 }, "JUP", input, NOW)).toEqual({ refused: "The last CoinGecko reading for JUP is 3 min old. A reading 3 minutes old or older is refused, so no plan is shown until a fresh one arrives." });
    expect(planSale({ ...quote, asOf: NOW - 900 }, "JUP", input, NOW)).toEqual({ refused: expect.stringMatching(/^The last CoinGecko reading for JUP is 15 min old\./) });
    expect(planSale(null, "PRCL", input, NOW)).toEqual({ refused: "Mainnet PRCL data is unavailable. No plan is shown." });
    // The answer for another token is not this token's reading.
    expect(planSale(quote, "PRCL", input, NOW)).toEqual({ refused: "Mainnet PRCL data is unavailable. No plan is shown." });
    for (const change of [{ rUsdc: "0" }, { rToken: "many" }, { midPx: "0" }, { feeBps: 10_000 }, { flow: "-1" }, { asOf: 1.5 }]) {
      expect(readQuote({ ...quote, ...change } as Snapshot, "JUP", NOW), JSON.stringify(change)).toBe("The Worker’s answer for JUP is not a pool with both sides. No plan is shown.");
    }
  });

  it("names the field to fix instead of planning from a limit it cannot read", () => {
    const problems = (typed: Partial<PlanInput>) => planSale(quote, "JUP", { ...input, ...typed }, NOW);
    expect(problems({ quantity: "" })).toEqual({ problems: ["quantity"] });
    expect(problems({ quantity: "0.0000001" })).toEqual({ problems: ["quantity"] });
    for (const floorPercent of ["", "100", "5.123", "-1", "five"]) expect(problems({ floorPercent }), floorPercent).toEqual({ problems: ["floor"] });
    expect(problems({ floorPercent: "99.99" })).toHaveProperty("plan");
    expect(problems({ maxSlice: "1000.5" })).toEqual({ problems: ["maxSlice"] });
    expect(problems({ deadlineHours: "0.05" })).toEqual({ problems: ["deadline"] });
    expect(problems({ quantity: "x", deadlineHours: "721" })).toEqual({ problems: ["quantity", "deadline"] });
  });

  it("starts the block at about 2% of the pools' depth, cut to one digit", () => {
    expect(suggestedBlock({ rToken: "418629787984", decimals: 6 })).toBe("8000");
    expect(suggestedBlock({ rToken: "3039862172064", decimals: 6 })).toBe("60000");
    expect(suggestedBlock({ rToken: "49999999", decimals: 6 })).toBe("1");
  });
});

describe("the pace both pages share", () => {
  it("counts the slices and the gaps between them after a five-minute auction", () => {
    expect(slicePace(1_000n, 50n, 60)).toEqual({ slices: 20n, seconds: 300n + 19n * 60n });
    expect(slicePace(1_001n, 50n, 60)).toEqual({ slices: 21n, seconds: 300n + 20n * 60n });
    expect(slicePace(50n, 50n, 60)).toEqual({ slices: 1n, seconds: 300n });
    // The mandate form asks with a cap of zero (auction only) and shows no warning: it must not divide by zero.
    expect(slicePace(10n, 0n, 60)).toEqual({ slices: 10n, seconds: 300n + 9n * 60n });
  });
});
