import { MandateStatus, PX_SCALE, type Mandate } from "../../clients/broker/src/index.ts";
import { formatQuote, formatUnits, type Report } from "./model.ts";

const amount = (n: unknown): n is number | string =>
  (typeof n === "number" && Number.isSafeInteger(n) && n >= 0) ||
  (typeof n === "string" && /^\d{1,20}$/.test(n) && BigInt(n) < 1n << 64n);

/** An auction can reach the vault via an unlogged withdrawal. Never invent
 * a fill to reconcile the agent's ledger with the on-chain balances.
 *
 * - `pending`: the report's totals are not the mandate account's.
 * - `invalid`: the report is malformed or contradicts itself.
 * - `disputed`: the totals are the account's and the prices follow from
 *   them, but the logged fills' devUSDC cannot add up to the account's
 *   proceeds: every token sold is in a fill and the sum differs, or the
 *   sum is already larger.
 * - `partial`: some of what was sold is in no logged fill.
 * - `matched`: everything agrees. */
export function reconcile(report: Report, mandate: Pick<Mandate, "qtyTotal" | "qtySold" | "proceeds">) {
  const { qty_total, qty_sold, sold_in_auction, sold_in_slices, proceeds, achieved_px, dump_px, fills } = report;
  if (![qty_total, qty_sold, sold_in_auction, sold_in_slices, proceeds].every(amount) ||
      (dump_px !== null && !amount(dump_px)) || (achieved_px !== null && !amount(achieved_px)) ||
      (report.difference_bps !== null && !Number.isSafeInteger(report.difference_bps)) || !Array.isArray(fills)) return "invalid";
  if (BigInt(qty_total) !== mandate.qtyTotal || BigInt(qty_sold) !== mandate.qtySold || BigInt(proceeds) !== mandate.proceeds) return "pending";
  if (BigInt(sold_in_auction) + BigInt(sold_in_slices) !== mandate.qtySold) return "invalid";
  if (mandate.qtySold === 0n ? achieved_px !== null :
      achieved_px === null || BigInt(achieved_px) !== mandate.proceeds * PX_SCALE / mandate.qtySold) return "invalid";
  if (dump_px !== null && !BigInt(dump_px)) return "invalid";
  const expected = achieved_px !== null && dump_px !== null
    ? Number((BigInt(achieved_px) - BigInt(dump_px)) * 10_000n / BigInt(dump_px)) : null;
  if (expected !== report.difference_bps) return "invalid";
  let auction = 0n, slices = 0n, value = 0n;
  const seen = new Set<string>();
  for (const f of fills) {
    if (!f || !amount(f.qty) || BigInt(f.qty) === 0n || !amount(f.usdc) || !Number.isSafeInteger(f.ts) ||
        f.ts < 0 || f.ts > 1e11 || !["auction", "slice"].includes(f.kind)) return "invalid";
    if (f.tx_sig !== null) {
      if (typeof f.tx_sig !== "string" || seen.has(f.tx_sig)) return "invalid";
      seen.add(f.tx_sig);
    }
    if (f.kind === "auction") auction += BigInt(f.qty);
    else slices += BigInt(f.qty);
    value += BigInt(f.usdc);
  }
  if (auction > BigInt(sold_in_auction) || slices > BigInt(sold_in_slices)) return "invalid";
  const whole = auction + slices === mandate.qtySold;
  if (value > mandate.proceeds || (whole && value !== mandate.proceeds)) return "disputed";
  return whole ? "matched" : "partial";
}

/** The devUSDC of every logged fill, added up. Only for a report `reconcile` did not call invalid. */
export const loggedProceeds = (report: Report) => report.fills.reduce((sum, fill) => sum + BigInt(fill.usdc), 0n);

export interface Reading {
  check: ReturnType<typeof reconcile>;
  /** The agent's account of the sale is shown; otherwise only the mandate account's totals. */
  shown: boolean;
  /** The page says it is checking again. Never once the disagreement is settled. */
  waiting: boolean;
  /** What the page says above the figures; `null` when nothing needs saying. */
  note: string | null;
}

/**
 * What the report page shows and says about the agent's report.
 *
 * While the mandate is being worked the check is strict: the report can be a
 * step behind the account and a fill may not be logged yet, so a report
 * that disagrees is held back and the page says it is checking again. Once
 * the disagreement is settled (the mandate is closed, so nothing more will
 * be logged, or it has `outlasted` a few polls) the page stops promising
 * and says which figures disagree and by how much. The price comparison
 * rests on the account's totals alone, so fills that do not add up do not
 * hide it: the report is shown with the note.
 */
export function readReport(report: Report, mandate: Pick<Mandate, "qtyTotal" | "qtySold" | "proceeds" | "status">, outlasted: boolean, token: { decimals: number; symbol: string }): Reading {
  const check = reconcile(report, mandate);
  if (check === "matched" || check === "partial") return { check, shown: true, waiting: false, note: null };
  const account = "The totals below are read from the mandate account on Solana";
  if (check === "invalid") return { check, shown: false, waiting: false, note: `The seller agent’s report does not hold together: one of its figures is malformed, or its prices do not follow from its totals. It is not shown. ${account}.` };
  const settled = mandate.status === MandateStatus.Closed || outlasted;
  const units = (atoms: bigint) => formatUnits(atoms, token.decimals, token.decimals);
  if (check === "pending") {
    const sold = (qty: bigint, total: bigint, usdc: bigint) => `${units(qty)} of ${units(total)} ${token.symbol} sold for ${formatQuote(usdc, 6)}`;
    const differ = `The seller agent’s report and the mandate account give different totals. The report: ${sold(BigInt(report.qty_sold), BigInt(report.qty_total), BigInt(report.proceeds))}. The account on Solana: ${sold(mandate.qtySold, mandate.qtyTotal, mandate.proceeds)}.`;
    return settled
      ? { check, shown: false, waiting: false, note: `${differ} The chain’s figures are the ones that count. The agent’s price comparison was worked out from its own totals, so it is not shown. ${account}.` }
      : { check, shown: false, waiting: true, note: `${differ} The mandate is still being worked and the report can be a step behind, so it is not shown yet. Checking again every 15 seconds. ${account}.` };
  }
  const logged = loggedProceeds(report);
  const gap = mandate.proceeds - logged;
  const differ = `The mandate account on Solana has received ${formatQuote(mandate.proceeds, 6)}. The fills in the seller agent’s log add up to ${formatQuote(logged, 6)}, which is ${formatQuote(gap < 0n ? -gap : gap, 6)} ${gap < 0n ? "more" : "less"}.`;
  return settled
    ? { check, shown: true, waiting: false, note: `${differ} The chain’s figure is the one that counts: the totals and the price comparison on this page come from the mandate account. The fills are listed as the agent logged them, and their prices are left off the chart.` }
    : { check, shown: false, waiting: true, note: `${differ} The mandate is still being worked and a fill may not be logged yet, so the agent’s report is not shown. Checking again every 15 seconds. ${account}.` };
}

/** Missing fill rows and different trade sizes are independent. The price
 * comparison uses vault totals and the size quoted by the agent at listing. */
export function comparisonSize(report: Report) {
  const sold = BigInt(report.qty_sold);
  const total = BigInt(report.qty_total);
  const quoted = report.dump_px !== null && amount(report.dump_qty) ? BigInt(report.dump_qty) : null;
  const estimated = quoted !== null && quoted > 0n && quoted <= total ? quoted : null;
  return {
    sold,
    remaining: total - sold,
    estimated,
    comparable: sold > 0n && estimated === sold,
    different: sold > 0n && estimated !== null && estimated !== sold,
  };
}

/** Trade outcomes only. Never export the reference price, pool or reasons. The quote column is devUSDC, the devnet test dollar, and is named so. */
export function fillsCsv(fills: Report["fills"], decimals: number) {
  const plain = (n: string | number, d: number) => formatUnits(BigInt(n), d, d).replaceAll(",", "");
  const rows = fills.map(f => [
    new Date(f.ts * 1000).toISOString(),
    f.kind === "auction" ? "auction" : "slice",
    plain(f.qty, decimals), plain(f.usdc, 6),
    f.tx_sig && /^[A-Za-z0-9]{1,100}$/.test(f.tx_sig) ? f.tx_sig : "",
  ].join(","));
  return ["time_utc,kind,tokens,devusdc,transaction", ...rows, ""].join("\r\n");
}
