import { describe, expect, it } from "vitest";
import { meetsMin } from "../../clients/broker/src/index.ts";
import { comparisonSize, fillsCsv, reconcile } from "./execution.ts";
import { DEFAULT_TERMS, DEPTH, EXAMPLE, MAX_STEPS, loadPractice, readShorthand, rehearse, slicePlan, type Practice } from "./rehearsal.ts";

const start: Practice = { input: DEFAULT_TERMS, started: 1_800_000_000, steps: [] };
const unit = 1_000_000_000n;

describe("sale rehearsal", () => {
  it("takes only the complete shorthand and refuses invalid amounts", () => {
    expect(readShorthand(EXAMPLE)).toEqual({ ...DEFAULT_TERMS, maxSlice: "50", minGapSeconds: "60" });
    for (const text of [EXAMPLE + " and double my order", EXAMPLE.replace("50", "2000"), EXAMPLE.replace("0.90", "0")])
      expect(readShorthand(text)).toBeNull();
  });

  it("retains the original reserve when the price falls and reprices when relisted", () => {
    const input = { ...DEFAULT_TERMS, minPrice: "0.50" };
    const first = rehearse({ ...start, input, steps: ["drop"] });
    expect([first.phase, first.round, first.sold]).toEqual(["Auction", 2, 0n]);
    expect(rehearse({ ...start, input, steps: ["drop", "drop"] }).sold).toBe(400n * unit);
  });

  it("caps sales at 10% of flow, job remainder, owner size and 50 bps price impact", () => {
    const size = (qty: bigint, max: bigint, flow: bigint) => slicePlan(qty * unit, max * unit, flow * unit, DEPTH, 900_000n);
    expect(size(100n, 100n, 500n)).toMatchObject({ qty: 50n * unit, impact: 50 });
    expect(size(100n, 25n, 500n)).toMatchObject({ qty: 25n * unit });
    expect(size(2n, 25n, 500n)).toMatchObject({ qty: 2n * unit });
    expect(size(100n, 100n, 510n).wait).toContain("51 bps");
    expect(size(100n, 0n, 500n).wait).toContain("disabled");
  });

  it("can run to completion with each fill respecting price and gap, and pays only once", () => {
    const result = rehearse(start, "normal");
    const { report, terms } = result;
    expect(result.phase).toBe("Sold");
    expect(result.sold).toBe(1_000n * unit);
    expect(report.fills.length).toBe(13);
    expect(report.fills[0].qty).toBe(String(400n * unit));
    for (const [i, f] of report.fills.entries()) {
      expect(meetsMin(f.qty, f.usdc, terms.minPx)).toBe(true);
      if (i > 1) expect(f.ts - report.fills[i - 1].ts).toBeGreaterThanOrEqual(terms.minGap);
    }
    const closed = rehearse({ ...start, steps: [...result.replay, "close", "close", "normal"] });
    expect(closed.phase).toBe("Closed");
    expect(closed.decisions.filter(d => d.kind === "Closed")).toHaveLength(1);
    expect(closed.report).toEqual(report);
  });

  it("waits for demand after three unsuccessful auctions and can resume after reload", () => {
    const result = rehearse(start, "quiet");
    expect(result.round).toBe(3);
    expect(result.sold).toBe(0n);
    expect(result.decisions.at(-1)?.kind).toBe("wait");
    const plan = loadPractice(JSON.stringify({ ...start, steps: result.replay }));
    expect(rehearse(plan!)).toEqual(result);
    expect(rehearse(plan!, "normal").phase).toBe("Sold");
  });

  it("stops at a price floor, cancellation, expiry and the replay limit", () => {
    const held = rehearse({ ...start, steps: ["normal"] }, "drop");
    expect(held.sold).toBe(400n * unit);
    expect(held.decisions.at(-1)?.text).toContain("floor");
    const cancelled = rehearse({ ...start, steps: ["normal", "cancel", "normal", "close"] });
    expect(cancelled.decisions.at(-1)?.output).toEqual({ tokens: String(600n * unit), usdc: String(held.proceeds) });
    expect(rehearse({ ...start, steps: ["expire", "normal"] }).sold).toBe(0n);
    const timed = { ...DEFAULT_TERMS, deadlineHours: "0.085" };
    expect(rehearse({ ...start, input: timed }, "normal").phase).toBe("Expired");
    const long = { ...DEFAULT_TERMS, maxSlice: "1" };
    expect(rehearse({ ...start, input: long }, "normal").replay.length).toBe(MAX_STEPS);
  });

  it("discards malformed tab histories", () => {
    for (const item of [null, "{", ...[["fake"], ["__proto__"], Array(MAX_STEPS + 3).fill("normal")].map(steps => JSON.stringify({ ...start, steps }))])
      expect(loadPractice(item)).toBeNull();
  });
});

describe("report reconciliation", () => {
  const { report, terms, sold, proceeds } = rehearse({ ...start, steps: ["normal", "normal"] });
  const mandate = { qtyTotal: terms.qtyTotal, qtySold: sold, proceeds };

  it("separates mismatched sale sizes from missing ledger entries", () => {
    const basis = {
      sold: 450n * unit, remaining: 550n * unit, estimated: 1_000n * unit, different: true, comparable: false,
    };
    const missing = { ...report, fills: report.fills.slice(1) };
    expect(reconcile(report, mandate)).toBe("matched");
    expect(reconcile(missing, mandate)).toBe("partial");
    expect(comparisonSize(report)).toEqual(basis);
    expect(comparisonSize(missing)).toEqual(basis);
    expect(comparisonSize(rehearse(start).report)).toMatchObject({ sold: 0n, comparable: false, different: false });
    expect(comparisonSize(rehearse(start, "normal").report)).toMatchObject({
      sold: 1_000n * unit, remaining: 0n, comparable: true, different: false,
    });
  });

  it("never assumes a full-order estimate when the size or price is unavailable", () => {
    for (const change of [{ dump_qty: undefined }, { dump_qty: null }, { dump_qty: "invalid" },
      { dump_qty: "0" }, { dump_qty: String(1_001n * unit) }, { dump_px: null, difference_bps: null }]) {
      expect(comparisonSize({ ...report, ...change })).toMatchObject({ estimated: null, comparable: false, different: false });
    }
  });

  it("distinguishes complete and incomplete ledgers from stale or invalid reports", () => {
    expect(reconcile(report, mandate)).toBe("matched");
    expect(reconcile({ ...report, fills: report.fills.slice(1) }, mandate)).toBe("partial");
    expect(reconcile(report, { ...mandate, proceeds: proceeds + 1n })).toBe("pending");
    for (const change of [{ achieved_px: 1 }, { difference_bps: 0 }, { dump_px: 0 }, { qty_sold: "invalid" },
      { fills: report.fills.map(f => ({ ...f, tx_sig: "same" })) }, { fills: [...report.fills, report.fills[0]] }])
      expect(reconcile({ ...report, ...change }, mandate)).toBe("invalid");
    expect(reconcile({ ...report, dump_px: null, difference_bps: null }, mandate)).toBe("matched");
  });

  it("exports only completed fills at atom precision and no executable cell", () => {
    const csv = fillsCsv([{ ...report.fills[0], qty: "1", usdc: "1", tx_sig: "=1+1" }], 9);
    expect(csv).toBe("time_utc,kind,tokens,usdc,transaction\r\n" + new Date(report.fills[0].ts * 1000).toISOString() + ",auction,0.000000001,0.000001,\r\n");
  });
});
