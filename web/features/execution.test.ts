import { describe, expect, it } from "vitest";
import { comparisonSize, fillsCsv, reconcile } from "./execution.ts";
import type { Report } from "./model.ts";

const unit = 1_000_000_000n;
const ts = 1_797_243_000;
/** 1,000 tokens: 400 sold at auction for 480, then 50 in a slice for 45. The estimate was for the whole 1,000 at once. */
const report: Report = {
  qty_total: String(1_000n * unit), qty_sold: String(450n * unit), proceeds: "525000000",
  sold_in_auction: String(400n * unit), sold_in_slices: String(50n * unit),
  achieved_px: "1166666", dump_px: "958653", dump_qty: String(1_000n * unit), difference_bps: 2169,
  fills: [
    { ts, kind: "auction", qty: String(400n * unit), usdc: "480000000", tx_sig: "SigAuction" },
    { ts: ts + 3600, kind: "slice", qty: String(50n * unit), usdc: "45000000", tx_sig: "SigSlice" },
  ],
  note: "",
};
const mandate = { qtyTotal: 1_000n * unit, qtySold: 450n * unit, proceeds: 525_000_000n };

describe("report reconciliation", () => {
  it("separates mismatched sale sizes from missing ledger entries", () => {
    const basis = { sold: 450n * unit, remaining: 550n * unit, estimated: 1_000n * unit, different: true, comparable: false };
    const missing = { ...report, fills: report.fills.slice(1) };
    expect(reconcile(report, mandate)).toBe("matched");
    expect(reconcile(missing, mandate)).toBe("partial");
    expect(comparisonSize(report)).toEqual(basis);
    expect(comparisonSize(missing)).toEqual(basis);
    expect(comparisonSize({ ...report, qty_sold: "0" })).toMatchObject({ sold: 0n, comparable: false, different: false });
    expect(comparisonSize({ ...report, qty_sold: report.qty_total })).toMatchObject({ sold: 1_000n * unit, remaining: 0n, comparable: true, different: false });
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
    expect(reconcile(report, { ...mandate, proceeds: mandate.proceeds + 1n })).toBe("pending");
    for (const change of [{ achieved_px: 1 }, { difference_bps: 0 }, { dump_px: 0 }, { qty_sold: "invalid" },
      { fills: report.fills.map(f => ({ ...f, tx_sig: "same" })) }, { fills: [...report.fills, report.fills[0]] }])
      expect(reconcile({ ...report, ...change }, mandate)).toBe("invalid");
    expect(reconcile({ ...report, dump_px: null, difference_bps: null }, mandate)).toBe("matched");
  });

  it("exports only completed fills at atom precision, names the test dollar, and writes no executable cell", () => {
    const csv = fillsCsv([{ ...report.fills[0], qty: "1", usdc: "1", tx_sig: "=1+1" }], 9);
    expect(csv).toBe("time_utc,kind,tokens,devusdc,transaction\r\n" + new Date(ts * 1000).toISOString() + ",auction,0.000000001,0.000001,\r\n");
  });
});
