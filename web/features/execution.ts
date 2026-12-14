import { PX_SCALE, type Mandate } from "../../clients/broker/src/index.ts";
import { formatUnits, type Report } from "./model.ts";

const amount = (n: unknown): n is number | string =>
  (typeof n === "number" && Number.isSafeInteger(n) && n >= 0) ||
  (typeof n === "string" && /^\d{1,20}$/.test(n) && BigInt(n) < 1n << 64n);

/** An auction can reach the vault via an unlogged withdrawal. Never invent
 * a fill to reconcile the agent's ledger with the on-chain balances. */
export function reconcile(report: Report, mandate: Pick<Mandate, "qtyTotal" | "qtySold" | "proceeds">) {
  const { qty_total, qty_sold, sold_in_auction, sold_in_slices, proceeds, achieved_px, dump_px, fills } = report;
  if (![qty_total, qty_sold, sold_in_auction, sold_in_slices, proceeds].every(amount) ||
      (dump_px !== null && !amount(dump_px)) || (achieved_px !== null && !amount(achieved_px)) ||
      (report.difference_bps !== null && !Number.isSafeInteger(report.difference_bps)) || !Array.isArray(fills)) return "invalid";
  if (BigInt(qty_total) !== mandate.qtyTotal || BigInt(qty_sold) !== mandate.qtySold ||
      BigInt(proceeds) !== mandate.proceeds || BigInt(sold_in_auction) + BigInt(sold_in_slices) !== mandate.qtySold) return "pending";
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
  if (auction > BigInt(sold_in_auction) || slices > BigInt(sold_in_slices) || value > mandate.proceeds) return "invalid";
  if (auction + slices === mandate.qtySold && value !== mandate.proceeds) return "invalid";
  return auction + slices === mandate.qtySold ? "matched" : "partial";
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
