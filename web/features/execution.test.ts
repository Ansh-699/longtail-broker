import { describe, expect, it } from "vitest";
import { MandateStatus } from "../../clients/broker/src/index.ts";
import { comparisonSize, fillsCsv, loggedProceeds, readReport, reconcile } from "./execution.ts";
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

/** The report of the first mandate run on the hosted devnet site (14 Dec 2026), as the agent served it: the slice's proceeds were logged as 0. */
const journey: Report = {
  qty_total: 5_000_000_000, qty_sold: 3_201_988_162, proceeds: 32_740, sold_in_auction: 3_000_000_000, sold_in_slices: 201_988_162,
  achieved_px: 10_224, dump_px: 10_018, dump_qty: 5_000_000_000, difference_bps: 205,
  fills: [
    { kind: "auction", qty: 3_000_000_000, ts: 1_797_261_536, tx_sig: "5YArxAZghHRq", usdc: 30_717 },
    { kind: "slice", qty: 201_988_162, ts: 1_797_261_570, tx_sig: "4cvcsiEL1rxr", usdc: 0 },
  ],
  note: "",
};
const account = { qtyTotal: 5_000_000_000n, qtySold: 3_201_988_162n, proceeds: 32_740n };
const devSAMO = { decimals: 9, symbol: "devSAMO" };
const fixed = { ...journey, fills: [journey.fills[0], { ...journey.fills[1], usdc: 2_023 }] };

describe("what the report page shows and says", () => {
  it("agrees: the report is shown and nothing needs saying, whatever the mandate's status", () => {
    for (const status of [MandateStatus.Working, MandateStatus.Closed]) for (const outlasted of [false, true]) {
      expect(readReport(fixed, { ...account, status }, outlasted, devSAMO)).toEqual({ check: "matched", shown: true, waiting: false, note: null });
    }
    // Some of what was sold is in no fill: shown, and the page's own "fills are missing" line covers it.
    expect(readReport({ ...fixed, fills: fixed.fills.slice(0, 1) }, { ...account, status: MandateStatus.Working }, false, devSAMO)).toEqual({ check: "partial", shown: true, waiting: false, note: null });
  });

  it("open and behind: the strict check holds the report back and says it is checking again", () => {
    // The account has moved on since the report was built: the slice is on chain and not in the report yet.
    const behind: Report = { ...journey, qty_sold: 3_000_000_000, proceeds: 30_717, sold_in_slices: 0, achieved_px: 10_239, difference_bps: 220, fills: journey.fills.slice(0, 1) };
    const open = { ...account, status: MandateStatus.Working };
    expect(reconcile(behind, account)).toBe("pending");
    expect(readReport(behind, open, false, devSAMO)).toEqual({
      check: "pending", shown: false, waiting: true,
      note: "The seller agent’s report and the mandate account give different totals. The report: 3 of 5 devSAMO sold for 0.030717 devUSDC. The account on Solana: 3.201988162 of 5 devSAMO sold for 0.03274 devUSDC. The mandate is still being worked and the report can be a step behind, so it is not shown yet. Checking again every 15 seconds. The totals below are read from the mandate account on Solana.",
    });
    // Fills that do not add up are held back too while the mandate is worked: one may not be logged yet.
    const early = readReport(journey, open, false, devSAMO);
    expect(early).toMatchObject({ check: "disputed", shown: false, waiting: true });
    expect(early.note).toBe("The mandate account on Solana has received 0.03274 devUSDC. The fills in the seller agent’s log add up to 0.030717 devUSDC, which is 0.002023 devUSDC less. The mandate is still being worked and a fill may not be logged yet, so the agent’s report is not shown. Checking again every 15 seconds. The totals below are read from the mandate account on Solana.");
    // Neither promise is kept up for ever: after a few polls the page says what is true.
    const late = readReport(behind, open, true, devSAMO);
    expect(late).toMatchObject({ check: "pending", shown: false, waiting: false });
    expect(late.note).toContain("The chain’s figures are the ones that count.");
    expect(late.note).not.toContain("Checking again");
    expect(readReport(journey, open, true, devSAMO)).toMatchObject({ check: "disputed", shown: true, waiting: false });
  });

  it("closed and disagreeing: the report is shown on the account's totals, with the two figures and their difference", () => {
    const closed = { ...account, status: MandateStatus.Closed };
    expect(reconcile(journey, account)).toBe("disputed");
    expect(loggedProceeds(journey)).toBe(30_717n);
    expect(readReport(journey, closed, false, devSAMO)).toEqual({
      check: "disputed", shown: true, waiting: false,
      note: "The mandate account on Solana has received 0.03274 devUSDC. The fills in the seller agent’s log add up to 0.030717 devUSDC, which is 0.002023 devUSDC less. The chain’s figure is the one that counts: the totals and the price comparison on this page come from the mandate account. The fills are listed as the agent logged them, and their prices are left off the chart.",
    });
    // More logged than the chain received is the same disagreement the other way, even with a fill missing.
    const over = readReport({ ...journey, fills: [{ ...journey.fills[0], usdc: 40_000 }] }, closed, false, devSAMO);
    expect(over).toMatchObject({ check: "disputed", shown: true, waiting: false });
    expect(over.note).toContain("add up to 0.04 devUSDC, which is 0.00726 devUSDC more.");
    // Totals that differ on a closed mandate: nothing more will be logged, so no promise, and no comparison from other totals.
    const stale = readReport({ ...journey, proceeds: 30_717, achieved_px: 9_593, difference_bps: -424 }, closed, false, devSAMO);
    expect(stale).toMatchObject({ check: "pending", shown: false, waiting: false });
    expect(stale.note).toBe("The seller agent’s report and the mandate account give different totals. The report: 3.201988162 of 5 devSAMO sold for 0.030717 devUSDC. The account on Solana: 3.201988162 of 5 devSAMO sold for 0.03274 devUSDC. The chain’s figures are the ones that count. The agent’s price comparison was worked out from its own totals, so it is not shown. The totals below are read from the mandate account on Solana.");
  });

  it("a report that contradicts itself is never shown and never promised", () => {
    for (const status of [MandateStatus.Working, MandateStatus.Closed]) {
      // Its price does not follow from its totals; its split does not add up to what it says was sold.
      for (const change of [{ achieved_px: 10_225 }, { sold_in_auction: 3_000_000_001 }]) {
        const reading = readReport({ ...fixed, ...change }, { ...account, status }, false, devSAMO);
        expect(reading).toMatchObject({ check: "invalid", shown: false, waiting: false });
        expect(reading.note).toBe("The seller agent’s report does not hold together: one of its figures is malformed, or its prices do not follow from its totals. It is not shown. The totals below are read from the mandate account on Solana.");
      }
    }
  });
});
