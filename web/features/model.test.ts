import { describe, expect, it } from "vitest";

import { BidMode, Custody, MandateStatus } from "../../clients/broker/src/index.ts";
import { BOOK_NOTE, atoms, biddingNote, chainCorrection, countdown, decisionText, decisionTitle, dumpNow, explorerAddress, explorerTx, failureCause, formatPx, formatQuote, formatQuotePx, formatUnits, formatUsdc, inputFromParsed, mandateActions, minPxFromPrice, parseUnits, poolLine, progress, readForm, reportFigures, saleProgress, statusChip, type Report } from "./model.ts";

const TOKEN = 1_000_000_000n;
const USD = 1_000_000n;
const NOW = 1_800_000_000;

describe("amounts", () => {
  it("turns what a person types into atoms exactly, or refuses", () => {
    // The same cases as `scaled` in agent/src/llm.rs.
    expect(parseUnits("50,000", 9)).toBe(50_000n * TOKEN);
    expect(parseUnits("0.5", 9)).toBe(500_000_000n);
    expect(parseUnits(".5", 6)).toBe(500_000n);
    expect(parseUnits("7.", 2)).toBe(700n);
    expect(parseUnits("1.230", 2)).toBe(123n);
    expect(parseUnits("0.000000001", 9)).toBe(1n);
    expect(parseUnits("0.0000000001", 9)).toBeNull();
    for (const bad of ["", ".", "-1", "1e9", "1.2.3", "12abc", "0,5", "1,2,3", "_5", "$5", "five", " "]) expect(parseUnits(bad, 9), bad).toBeNull();
  });

  it("shows atoms the way people read them, cut not rounded", () => {
    expect(formatUnits(1_250_500_000_000n, 9)).toBe("1,250.5");
    expect(formatUnits(1_000_000n * TOKEN, 9)).toBe("1,000,000");
    expect(formatUnits(1n, 9)).toBe("0");
    expect(formatUnits(1n, 9, 9)).toBe("0.000000001");
    expect(formatUnits(1_999_999n, 6, 2)).toBe("1.99");
    expect(formatUsdc(480n * USD)).toBe("$480");
    expect(formatUsdc(1_234_567_890n)).toBe("$1,234.56");
    // Never one cents digit: 1,954.9 dollars are written with both.
    expect(formatUsdc(1_954_901_960n)).toBe("$1,954.90");
    expect(formatUsdc(1_954_009_999n)).toBe("$1,954");
  });

  it("writes devnet amounts in devUSDC, never with a dollar sign, and never rounds a real amount to nothing", () => {
    expect(formatQuote(80_000n)).toBe("0.08 devUSDC");
    expect(formatQuote(1_234_567_890n)).toBe("1,234.5678 devUSDC");
    expect(formatQuote(47n)).toBe("0.000047 devUSDC");
    expect(formatQuote(0n)).toBe("0 devUSDC");
    expect(formatQuotePx(10_038n, 9)).toBe("0.010038 devUSDC");
    expect(formatQuote(1n) + formatQuotePx(1n, 9)).not.toContain("$");
  });

  it("reads the agent's amounts, which arrive as numbers or as strings past 2^53", () => {
    expect(atoms(268_110_000_000)).toBe(268_110_000_000n);
    expect(atoms("31290000000000000")).toBe(31_290_000_000_000_000n);
    expect(atoms(0)).toBe(0n);
    for (const bad of [null, undefined, -1, 1.5, 2 ** 53, "", "1e9", "-1", "18446744073709551616", {}]) expect(atoms(bad), String(bad)).toBeNull();
  });

  it("turns a dollar price into the program's price, rounded up, and back", () => {
    // The same cases as `min_px` in agent/src/llm.rs.
    expect(minPxFromPrice("1", 9)).toBe(1_000_000n);
    expect(minPxFromPrice("0.012", 9)).toBe(12_000n);
    expect(minPxFromPrice("0.012", 6)).toBe(12_000_000n);
    expect(minPxFromPrice("0.0000015", 9)).toBe(2n);
    expect(minPxFromPrice("0.0000000001", 9)).toBe(1n);
    for (const bad of ["0", "-1", "", "99999999999999999999999"]) expect(minPxFromPrice(bad, 0), bad).toBeNull();
    expect(formatPx(1_000_000n, 9)).toBe("$1");
    expect(formatPx(12_000n, 9)).toBe("$0.012");
    expect(formatPx(12_000_000n, 6)).toBe("$0.012");
    expect(formatPx(1_168_888n, 9)).toBe("$1.168888");
    expect(formatPx(1n, 6)).toBe("$0.000000001");
    expect(formatPx(1n, 0)).toBe("$0.000000000000001");
  });
});

describe("the mandate form", () => {
  const input = { quantity: "50,000", minPrice: "0.012", deadlineHours: "72", maxSlice: "2000", minGapSeconds: "120" };

  it("reads a complete form into the program's units", () => {
    expect(readForm(input, 9, NOW)).toEqual({ values: { qtyTotal: 50_000n * TOKEN, minPx: 12_000n, maxSliceQty: 2_000n * TOKEN, minGap: 120, expiry: BigInt(NOW + 72 * 3600) } });
    // Left blank: a twentieth of the mandate, a minute apart.
    expect(readForm({ ...input, maxSlice: "", minGapSeconds: "" }, 9, NOW)).toEqual({ values: { qtyTotal: 50_000n * TOKEN, minPx: 12_000n, maxSliceQty: 2_500n * TOKEN, minGap: 60, expiry: BigInt(NOW + 72 * 3600) } });
    expect(readForm({ ...input, maxSlice: "0" }, 9, NOW)).toMatchObject({ values: { maxSliceQty: 0n } });
  });

  it("names every field that is wrong", () => {
    const problems = (change: Partial<typeof input>) => (readForm({ ...input, ...change }, 9, NOW) as { problems: string[] }).problems;
    expect(problems({ quantity: "0" })).toEqual(["quantity"]);
    expect(problems({ quantity: "a lot" })).toEqual(["quantity"]);
    expect(problems({ quantity: "18446744074" })).toEqual(["quantity"]);
    expect(problems({ minPrice: "free" })).toEqual(["minPrice"]);
    expect(problems({ deadlineHours: "0.08" })).toEqual(["deadline"]);
    expect(problems({ deadlineHours: "721" })).toEqual(["deadline"]);
    expect(problems({ deadlineHours: "soon" })).toEqual(["deadline"]);
    expect(problems({ maxSlice: "50001" })).toEqual(["maxSlice"]);
    expect(problems({ minGapSeconds: "1.5" })).toEqual(["minGap"]);
    expect(problems({ minGapSeconds: "1e4", deadlineHours: "0x10" })).toEqual(["deadline", "minGap"]);
    expect(problems({ quantity: "", minPrice: "", deadlineHours: "" })).toEqual(["quantity", "minPrice", "deadline"]);
    expect(readForm({ ...input, deadlineHours: "720" }, 9, NOW)).toHaveProperty("values");
  });

  it("shows the agent's reading of a sentence in the form, and reading it back gives the same mandate", () => {
    const parsed = { mint: "x", qty_total: 50_000_000_000_000, min_px: 12_000, max_slice_qty: 2_500_000_000_000, min_gap: 60, expiry: NOW + 72 * 3600 };
    const shown = inputFromParsed(parsed, 9, NOW);
    expect(shown).toEqual({ quantity: "50000", minPrice: "0.012", deadlineHours: "72", maxSlice: "2500", minGapSeconds: "60" });
    expect(readForm(shown, 9, NOW)).toEqual({ values: { qtyTotal: 50_000n * TOKEN, minPx: 12_000n, maxSliceQty: 2_500n * TOKEN, minGap: 60, expiry: BigInt(NOW + 72 * 3600) } });
  });
});

describe("the mandate list", () => {
  const mandate = (status: number, sold = 0n) => ({ status, expiry: BigInt(NOW + 3600), qtySold: sold, qtyTotal: 1_000n * TOKEN });

  it("gives each mandate one chip", () => {
    expect(statusChip(mandate(MandateStatus.Open), NOW)).toEqual({ label: "Waiting for the agent", tone: "idle" });
    expect(statusChip(mandate(MandateStatus.Listed), NOW)).toEqual({ label: "In auction", tone: "live" });
    expect(statusChip(mandate(MandateStatus.Working, 400n * TOKEN), NOW)).toEqual({ label: "Working", tone: "live" });
    expect(statusChip(mandate(MandateStatus.Working, 1_000n * TOKEN), NOW)).toEqual({ label: "Sold", tone: "done" });
    expect(statusChip(mandate(MandateStatus.Cancelled), NOW)).toEqual({ label: "Cancelled", tone: "stopped" });
    expect(statusChip(mandate(MandateStatus.Closed), NOW + 99_999)).toEqual({ label: "Closed", tone: "done" });
    // Past its expiry a mandate is expired whatever its stored status says.
    expect(statusChip(mandate(MandateStatus.Working, 400n * TOKEN), NOW + 3600)).toEqual({ label: "Expired", tone: "stopped" });
    expect(statusChip(mandate(MandateStatus.Open), NOW + 3599).label).toBe("Waiting for the agent");
  });

  it("splits the bar into auction, slices and what is left", () => {
    expect(progress(1_000n * TOKEN, 450n * TOKEN, 400n * TOKEN)).toEqual({ auction: 40, slices: 5, remaining: 55 });
    expect(progress(1_000n * TOKEN, 0n, 0n)).toEqual({ auction: 0, slices: 0, remaining: 100 });
    expect(progress(1_000n * TOKEN, 1_000n * TOKEN, 1_000n * TOKEN)).toEqual({ auction: 100, slices: 0, remaining: 0 });
    expect(progress(3n, 1n, 0n)).toEqual({ auction: 0, slices: 33.3, remaining: 66.7 });
    // No report, or a report that disagrees with the chain: one segment, nothing invented.
    expect(progress(1_000n * TOKEN, 450n * TOKEN, null)).toEqual({ auction: 45, slices: 0, remaining: 55 });
    expect(progress(1_000n * TOKEN, 450n * TOKEN, 900n * TOKEN)).toEqual({ auction: 45, slices: 0, remaining: 55 });
    expect(progress(0n, 0n, null)).toEqual({ auction: 0, slices: 0, remaining: 100 });
    expect(progress(10n, 99n, null)).toEqual({ auction: 100, slices: 0, remaining: 0 });
  });

  it("never shows phantom remaining tokens or a split from a stale report", () => {
    const mandate = { qtyTotal: 3n, qtySold: 3n };
    const report = { qty_total: "3", qty_sold: "3", sold_in_auction: "1", sold_in_slices: "2" };
    expect(saleProgress(mandate, report)).toEqual({ bar: { auction: 33.3, slices: 66.7, remaining: 0 }, sold: "Auction 33.3% · Slices 66.7%" });
    for (const stale of [null, { ...report, qty_sold: "2" }, { ...report, sold_in_slices: "1" }, { ...report, sold_in_auction: "?" }]) {
      expect(saleProgress(mandate, stale).sold).toBe("100% sold");
    }
  });

  it("counts down to a deadline", () => {
    expect(countdown(NOW + 252, NOW)).toBe("4m 12s");
    expect(countdown(BigInt(NOW + 2 * 3600 + 5 * 60), NOW)).toBe("2h 05m");
    expect(countdown(NOW + 3 * 86_400 + 4 * 3600 + 59, NOW)).toBe("3d 4h");
    expect(countdown(NOW + 59, NOW)).toBe("0m 59s");
    expect(countdown(NOW, NOW)).toBe("now");
    expect(countdown(NOW - 5, NOW)).toBe("now");
  });
});

describe("depth and the report", () => {
  const depth = { rToken: (10_000n * TOKEN).toString(), rUsdc: (10_000n * USD).toString(), feeBps: 30, midPx: "1000000" };

  it("says what dumping the whole quantity now would return", () => {
    // The program's own formula: 10,000e6 * 400 / 10,400 = 384,615,384 (floor), less 0.30% is
    // 383,461,537 (floor), which is 958,653 per token: the reserve the program's tests see too.
    expect(dumpNow(depth, 400n * TOKEN)).toEqual({ usdc: 383_461_537n, px: 958_653n, belowMidBps: 413 });
    expect(dumpNow(depth, 0n)).toBeNull();
    expect(dumpNow({ ...depth, rToken: "0" }, TOKEN)).toBeNull();
    expect(dumpNow({ ...depth, midPx: "0" }, TOKEN)).toBeNull();
  });

  const report: Report = { qty_total: "1000000000000", qty_sold: "450000000000", proceeds: "526000000", sold_in_auction: "400000000000", sold_in_slices: "50000000000", achieved_px: 1_168_888, dump_px: 900_000, difference_bps: 2_987, fills: [], note: "" };

  it("shows achieved, estimate and difference, and a dash for what is not known", () => {
    expect(reportFigures(report, 9)).toEqual({ achieved: "1.168888 devUSDC", estimate: "0.9 devUSDC", difference: "+29.87%", better: true });
    expect(reportFigures({ ...report, achieved_px: 810_000, difference_bps: -1_000 }, 9)).toEqual({ achieved: "0.81 devUSDC", estimate: "0.9 devUSDC", difference: "−10.00%", better: false });
    // A day after the listing the estimate is no longer kept: no number rather than a wrong one.
    expect(reportFigures({ ...report, dump_px: null, difference_bps: null }, 9)).toEqual({ achieved: "1.168888 devUSDC", estimate: "–", difference: "–", better: null });
    expect(reportFigures({ ...report, achieved_px: null, dump_px: null, difference_bps: null }, 9).achieved).toBe("–");
  });

  it("draws the pool price line the agent sampled, oldest first, without anything that is not a price", () => {
    // The samples are already program prices; a large one arrives as a string.
    expect(poolLine([[200, 10_040], [100, "10038"]])).toEqual([[100, 10_038], [200, 10_040]]);
    expect(poolLine([[100, 0], [200, -1], [300, null], [Number.NaN, 1], "x", [400]])).toEqual([]);
    expect(poolLine(undefined)).toEqual([]);
  });

  it("promises bid privacy only where the listing has it", () => {
    expect(biddingNote({ custody: Custody.Ephemeral, mode: BidMode.Direct })).toMatch(/^Bids sealed/);
    // Every private bid locks the same amount: balances count bids, they do not price them.
    expect(biddingNote({ custody: Custody.Ephemeral, mode: BidMode.Direct })).toMatch(/Every bid locks the same amount/);
    expect(biddingNote({ custody: Custody.Ephemeral, mode: BidMode.Direct })).not.toMatch(/price times quantity/);
    for (const listing of [{ custody: Custody.Spl, mode: BidMode.CommitReveal }, { custody: Custody.Spl, mode: BidMode.Direct }]) {
      expect(biddingNote(listing)).not.toMatch(/sealed:|cannot|can read a bid/);
    }
    // Never that the number of bidders or who bid is hidden.
    for (const custody of [Custody.Ephemeral, Custody.Spl]) for (const mode of [BidMode.Direct, BidMode.CommitReveal]) expect(biddingNote({ custody, mode })).not.toMatch(/who bid is hidden|number of bid/i);
  });

  it("says of every auction how many bids a book holds and what an unrevealed bid is worth", () => {
    expect(BOOK_NOTE).toBe("A book holds at most 16 bids. A bid that is not revealed cannot win and costs nothing.");
  });

  it("says what the seal leaves readable in the private rollup", () => {
    // The reserve is max(min_px, dump_px(block)) over the listing and the
    // reference board, neither of them sealed; every bid's lock, the same
    // for all (the local rollup read 2 x 640 in the escrow for bids of 330
    // and 480), sits in token balances anyone can watch.
    const note = biddingNote({ custody: Custody.Ephemeral, mode: BidMode.Direct });
    expect(note).not.toMatch(/reserve until|read a bid or/);
    expect(note).toMatch(/read a bid's price or quantity/);
    expect(note).toMatch(/reserve can be worked out/);
    expect(note).toMatch(/how many bids there are and who sent them/);
    expect(note).toMatch(/winner and its price are public/);
  });

  it("titles a decision and links its transaction", () => {
    expect(decisionTitle("slice")).toBe("Sold a slice");
    expect(decisionTitle("withdraw")).toBe("Returned tokens and proceeds to the vault");
    expect(decisionTitle("refund")).toBe("Refunded a losing bid");
    expect(decisionTitle("refund_failed")).toBe("A refund could not be paid");
    expect(decisionTitle("something-new")).toBe("something-new");
    expect(explorerAddress("Pool1", "devnet")).toBe("https://explorer.solana.com/address/Pool1?cluster=devnet");
    expect(explorerTx("5sig", "devnet")).toBe("https://explorer.solana.com/tx/5sig?cluster=devnet");
    expect(explorerTx("5sig", "mainnet")).toBe("https://explorer.solana.com/tx/5sig");
    expect(explorerTx("a/b?c", "devnet")).toBe("https://explorer.solana.com/tx/a%2Fb%3Fc?cluster=devnet");
  });
});

describe("what a decision row says", () => {
  const devSAMO = { decimals: 9, symbol: "devSAMO" };
  const RULE = "Slice: a tenth of net buying, capped by the owner's maximum, only under 50 bps of impact and at or above the minimum price.";

  it("writes the amounts of the agent's sentence in whole tokens with their symbol, exactly", () => {
    // The sentences of the first mandate on the hosted devnet site, as the agent stored them.
    expect(decisionText(`${RULE} slice 201988162 token atoms; net buying in the last 5 minutes 2019881621 token atoms; share of net buying sold 10%; price impact in bps 1; impact limit in bps 50; quote after slippage 2002 USDC atoms; venue Orca Whirlpools; pool EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4; least the swap may pay 2002 USDC atoms; received 2023 USDC atoms.`, devSAMO))
      .toBe(`${RULE} slice 0.201988162 devSAMO; net buying in the last 5 minutes 2.019881621 devSAMO; share of net buying sold 10%; price impact in bps 1; impact limit in bps 50; quote after slippage 0.002002 devUSDC; venue Orca Whirlpools; pool EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4; least the swap may pay 0.002002 devUSDC; received 0.002023 devUSDC.`);
    expect(decisionText("List the whole remainder as one block in a sealed-bid auction. block 5000000000 token atoms; pool depth 145930277554293015 token atoms; estimated price if dumped at once 10018 USDC atoms per 1e9 token atoms; auction lengths in minutes 5, 15 or 60; chosen auction length in minutes 5.", devSAMO))
      .toBe("List the whole remainder as one block in a sealed-bid auction. block 5 devSAMO; pool depth 145930277.554293015 devSAMO; estimated price if dumped at once 0.010018 devUSDC per devSAMO; auction lengths in minutes 5, 15 or 60; chosen auction length in minutes 5.");
    expect(decisionText("Done: nothing is left for the agent to do on this mandate. sold 3201988162 token atoms; of 5000000000 token atoms; proceeds 32740 USDC atoms.", devSAMO))
      .toBe("Done: nothing is left for the agent to do on this mandate. sold 3.201988162 devSAMO; of 5 devSAMO; proceeds 0.03274 devUSDC.");
    expect(decisionText("Wait: no rule allows a step now. because the auction takes bids and reveals until unix time 1797261489.", devSAMO))
      .toBe("Wait: no rule allows a step now. because the auction takes bids and reveals until 2026-12-14 15:18 UTC.");
    // The two waits whose second figure has no unit of its own.
    expect(decisionText("because the mandate is below the hosted agent's minimum size: 44840 USDC atoms at its floor price, under 50000.", devSAMO))
      .toBe("because the mandate is below the hosted agent's minimum size: 0.04484 devUSDC at its floor price, under 0.05 devUSDC.");
    expect(decisionText("because the agent holds 50000000 lamports, at or under its reserve of 50000000, which pays only for winding down what is already listed.", devSAMO))
      .toBe("because the agent holds 0.05 SOL, at or under its reserve of 0.05 SOL, which pays only for winding down what is already listed.");
  });

  it("leaves alone what is already in units, and a token amount whose decimals are unknown", () => {
    // The agent's sentences from 14 Dec 2026 on (`Units` in agent/src/seller.rs) are in whole units already.
    const units = "Slice. slice 0.201988162 devSAMO; pool depth 145930277.554293015 devSAMO; estimated price if dumped at once 0.010018 devUSDC per devSAMO; received 0.002023 devUSDC; tried again in 15 seconds; bidder 2WePn8tovbga6M6djyqACjGqXAP8sbdkTv4XX4PPMTkA.";
    expect(decisionText(units, devSAMO)).toBe(units);
    // What it writes while it has not read a mint's decimals: atoms under the token's own name, or under none.
    expect(decisionText("block 5000000000 devSAMO atoms; estimated price if dumped at once 10018 devUSDC atoms per 1e9 devSAMO atoms; received 7 devUSDC atoms; the route would pay 7 quote token atoms; of 5 token atoms at 9 quote token atoms per 1e9 token atoms.", devSAMO))
      .toBe("block 5 devSAMO; estimated price if dumped at once 0.010018 devUSDC per devSAMO; received 0.000007 devUSDC; the route would pay 0.000007 devUSDC; of 0.000000005 devSAMO at 0.000009 devUSDC per devSAMO.");
    expect(decisionText("block 5000000000 token atoms; estimated price if dumped at once 10018 USDC atoms per 1e9 token atoms; received 30717 USDC atoms.", null))
      .toBe("block 5000000000 token atoms; estimated price if dumped at once 10018 USDC atoms per 1e9 token atoms; received 0.030717 devUSDC.");
    // A number that is not a time is not turned into one.
    expect(decisionText("until unix time 99999999999999999999.", devSAMO)).toBe("until unix time 99999999999999999999.");
  });

  it("shows a failed step's cause when the row carries one, and says so when it does not", () => {
    const RETRY = "The step could not be completed; it is tried again after a wait that doubles each time.";
    // The journey's row: written before the agent recorded causes.
    const old = { kind: "failed", output: { attempted: { action: "open" }, retry_in: 15 }, text: `${RETRY} tried again in 15 seconds.` };
    expect(failureCause(old)).toBe("Cause not recorded.");
    expect(failureCause(old, true)).toBe("Cause not recorded.");
    expect(failureCause({ ...old, output: { error: "  " } })).toBe("Cause not recorded.");
    expect(failureCause({ ...old, output: null })).toBe("Cause not recorded.");
    expect(failureCause({ ...old, output: { purged: true } })).toBe("Cause not recorded.");
    // A row that carries one: its first line, and not twice where the sentence that already says it is on screen.
    const cause = "the RPC refused the transaction: custom program error 0x7011";
    const row = { kind: "failed", output: { attempted: { action: "open" }, retry_in: 15, error: `${cause}\n    at submit` }, text: `${RETRY} because ${cause}; tried again in 15 seconds.` };
    expect(failureCause(row)).toBe(`Cause: ${cause}`);
    expect(failureCause(row, true)).toBeNull();
    expect(failureCause({ ...row, text: old.text }, true)).toBe(`Cause: ${cause}`);
    // A day later the output is gone and the sentence still says why: "not recorded" would be untrue.
    expect(failureCause({ ...row, output: { purged: true } })).toBeNull();
    expect(failureCause({ kind: "slice", output: { error: "x" }, text: "" })).toBeNull();
  });
});

describe("a slice whose row and transaction disagree", () => {
  // The journey's slice: the row logged 0, its transaction paid the vault 2,023 atoms.
  const row = { kind: "slice", tx_sig: "4cvcsiEL1rxr", output: { action: "slice", qty: 201_988_162, usdc: 0 } };
  const fill = { ts: 1_797_261_570, kind: "slice", qty: 201_988_162, usdc: 2_023, tx_sig: "4cvcsiEL1rxr", source: "chain" };

  it("says what the chain paid and what the row said, only when the amount was read from the chain", () => {
    expect(chainCorrection(row, [fill])).toBe("On Solana this slice’s transaction paid the vault 0.002023 devUSDC: the agent read that from the transaction afterwards. Its row was logged with 0 devUSDC, and the chain’s figure is the one that counts.");
    // The agent could not read the transaction in time and logged no amount.
    expect(chainCorrection({ ...row, output: { action: "slice", qty: 201_988_162, usdc: null } }, [fill])).toBe("On Solana this slice’s transaction paid the vault 0.002023 devUSDC: the agent read that from the transaction afterwards. Its row was logged without an amount, and the chain’s figure is the one that counts.");
    // Nothing to add: they agree, the amount is the log's own, another transaction, no report, another kind of row.
    expect(chainCorrection({ ...row, output: { usdc: "2023" } }, [fill])).toBeNull();
    expect(chainCorrection(row, [{ ...fill, source: "log" }])).toBeNull();
    expect(chainCorrection(row, [{ ...fill, source: undefined }])).toBeNull();
    expect(chainCorrection(row, [{ ...fill, tx_sig: "another" }])).toBeNull();
    expect(chainCorrection(row, undefined)).toBeNull();
    expect(chainCorrection({ ...row, tx_sig: null }, [{ ...fill, tx_sig: null }])).toBeNull();
    expect(chainCorrection({ ...row, kind: "withdraw" }, [fill])).toBeNull();
  });
});

describe("the buttons a mandate offers", () => {
  const devSAMO = { decimals: 9, symbol: "devSAMO" };
  const OWNER = "Owner1111", STRANGER = "Stranger1";
  const mandate = (status: number, change: { sold?: bigint; live?: number } = {}) =>
    ({ status, owner: OWNER as never, expiry: BigInt(NOW + 3600), live: change.live ?? 0, qtyTotal: 5n * TOKEN, qtySold: change.sold ?? 0n, proceeds: (change.sold ?? 0n) / 100_000n });
  const offered = (m: ReturnType<typeof mandate>, viewer: string | null, now = NOW) => { const { cancel, close } = mandateActions(m, viewer, now, devSAMO); return { cancel, close }; };

  it("open with tokens unsold: the owner may cancel, and close when no block is out", () => {
    expect(offered(mandate(MandateStatus.Open), OWNER)).toEqual({ cancel: true, close: true });
    // In auction: the block is out of the vault, so the program refuses a close (ListingLive).
    expect(offered(mandate(MandateStatus.Listed, { live: 1 }), OWNER)).toEqual({ cancel: true, close: false });
    expect(mandateActions(mandate(MandateStatus.Listed, { live: 1 }), OWNER, NOW, devSAMO).notes).toEqual([
      "“Cancel the mandate” stops the sale: the agent lists and slices nothing more, and an auction still running clears as unsold. The unsold tokens and the proceeds stay in the mandate’s vault until the mandate is closed.",
      "A block is out at auction, so the mandate cannot be closed yet. It can be once the block is back in the vault.",
    ]);
    // Anyone else, and nobody: the program wants the owner's signature until the mandate expires.
    for (const viewer of [STRANGER, null]) for (const status of [MandateStatus.Open, MandateStatus.Listed, MandateStatus.Working]) expect(offered(mandate(status), viewer)).toEqual({ cancel: false, close: false });
    expect(mandateActions(mandate(MandateStatus.Open), null, NOW, devSAMO).notes).toEqual(["Connect the owner’s wallet to cancel or close. Closing pays 5 devSAMO unsold and 0 devUSDC of proceeds to the owner’s wallet."]);
  });

  it("working: cancel and close, and the close note says what leaves the vault", () => {
    const working = mandate(MandateStatus.Working, { sold: 3n * TOKEN });
    expect(offered(working, OWNER)).toEqual({ cancel: true, close: true });
    expect(mandateActions(working, OWNER, NOW, devSAMO).notes[1]).toBe("“Close and pay out” sends 2 devSAMO unsold and 0.03 devUSDC of proceeds from the mandate’s vault to your wallet and ends the mandate. It cannot be reopened.");
    // Without the token's decimals the amount is not written in atoms.
    expect(mandateActions(working, OWNER, NOW, null).notes[1]).toContain("sends the unsold tokens and 0.03 devUSDC of proceeds");
  });

  it("fully sold: nothing is left to cancel, only the proceeds to take", () => {
    const sold = mandate(MandateStatus.Working, { sold: 5n * TOKEN });
    expect(offered(sold, OWNER)).toEqual({ cancel: false, close: true });
    expect(mandateActions(sold, OWNER, NOW, devSAMO).notes).toEqual([
      "The whole block is sold, so there is nothing to cancel.",
      "“Close and pay out” sends the 0.05 devUSDC of proceeds from the mandate’s vault to your wallet and ends the mandate. It cannot be reopened.",
    ]);
    expect(mandateActions(sold, null, NOW, devSAMO).notes[1]).toBe("Connect the owner’s wallet to close. Closing pays the 0.05 devUSDC of proceeds to the owner’s wallet.");
    // Sold in the auction and not yet back in the vault.
    expect(offered(mandate(MandateStatus.Listed, { sold: 5n * TOKEN, live: 1 }), OWNER)).toEqual({ cancel: false, close: false });
  });

  it("cancelled: not offered twice; close once every block is back", () => {
    expect(offered(mandate(MandateStatus.Cancelled), OWNER)).toEqual({ cancel: false, close: true });
    expect(offered(mandate(MandateStatus.Cancelled, { live: 1 }), OWNER)).toEqual({ cancel: false, close: false });
    expect(offered(mandate(MandateStatus.Cancelled), STRANGER)).toEqual({ cancel: false, close: false });
    expect(mandateActions(mandate(MandateStatus.Cancelled), OWNER, NOW, devSAMO).notes[0]).toBe("Cancelled: the agent lists and slices nothing more.");
  });

  it("expired: nothing left to cancel, and any wallet may close for the owner", () => {
    const expired = mandate(MandateStatus.Working, { sold: 3n * TOKEN });
    expect(offered(expired, OWNER, NOW + 3600)).toEqual({ cancel: false, close: true });
    expect(offered(expired, STRANGER, NOW + 3600)).toEqual({ cancel: false, close: true });
    expect(offered(expired, STRANGER, NOW + 3599)).toEqual({ cancel: false, close: false });
    expect(offered(expired, null, NOW + 3600)).toEqual({ cancel: false, close: false });
    expect(offered(mandate(MandateStatus.Listed, { live: 1 }), OWNER, NOW + 3600)).toEqual({ cancel: false, close: false });
    expect(mandateActions(expired, STRANGER, NOW + 3600, devSAMO).notes).toEqual([
      "Expired: the agent lists and slices nothing more, and an auction still running clears as unsold. There is nothing left to cancel.",
      "Any wallet may close an expired mandate. “Close and pay out” sends 2 devSAMO unsold and 0.03 devUSDC of proceeds to the owner’s wallet, not to yours, and ends the mandate.",
    ]);
  });

  it("closed: nothing is offered to anyone", () => {
    for (const viewer of [OWNER, STRANGER, null]) for (const now of [NOW, NOW + 99_999]) {
      expect(mandateActions(mandate(MandateStatus.Closed, { sold: 5n * TOKEN }), viewer, now, devSAMO)).toEqual({ cancel: false, close: false, notes: ["Closed: the vault was paid out to the owner’s wallet. Nothing is left to cancel or close."] });
    }
  });
});
