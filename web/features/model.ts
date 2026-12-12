/**
 * What the pages show, as pure functions of what the chain, the Worker and
 * the agent returned. No React and no network here, so all of it is tested.
 */
import { BidMode, Custody, MandateStatus, PX_SCALE, dumpOut, dumpPx, type Listing, type Mandate } from "../../clients/broker/src/index.ts";

const USDC_DECIMALS = 6;

/** A plain decimal (`"1,250.5"`) as atoms; `null` for anything else, or finer than `decimals`. Nothing is rounded away. */
export function parseUnits(text: string, decimals: number): bigint | null {
  const raw = text.trim();
  if (raw.length > 80 || !/^(?:\d+|\d{1,3}(?:,\d{3})+)?(?:\.\d*)?$/.test(raw)) return null;
  const clean = raw.replace(/,/g, "");
  if (!clean || clean === ".") return null;
  const [whole, fraction = ""] = clean.split(".");
  const trimmed = fraction.replace(/0+$/, "");
  if (trimmed.length > decimals) return null;
  return BigInt(whole || "0") * 10n ** BigInt(decimals) + BigInt((trimmed || "0").padEnd(decimals, "0") || "0");
}

/** Atoms as a decimal with thousands separators and at most `show` fractional digits (cut, not rounded). */
export function formatUnits(atoms: bigint, decimals: number, show = 4): string {
  const base = 10n ** BigInt(decimals);
  const whole = (atoms / base).toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  const fraction = (atoms % base).toString().padStart(decimals, "0").slice(0, show).replace(/0+$/, "");
  return fraction ? `${whole}.${fraction}` : whole;
}

export const formatUsdc = (atoms: bigint) => `$${formatUnits(atoms, USDC_DECIMALS, 2)}`;

/**
 * A price in dollars per whole token as the program's `min_px` (USDC atoms
 * per 1e9 token atoms), rounded up so the owner's minimum is never lowered.
 * The mirror of `min_px` in `agent/src/llm.rs`.
 */
export function minPxFromPrice(price: string, decimals: number): bigint | null {
  const scaled = parseUnits(price, 12);
  if (scaled === null) return null;
  const numerator = scaled * 1_000_000n * PX_SCALE;
  const denominator = 10n ** BigInt(decimals + 12);
  const px = (numerator + denominator - 1n) / denominator;
  return px > 0n && px < 1n << 64n ? px : null;
}

/** A program price as dollars per whole token, to `show` digits. */
export function formatPx(px: bigint, decimals: number, show = 6): string {
  // px is USDC atoms per 1e9 token atoms; a whole token is 10^decimals atoms.
  const atoms = px * 10n ** BigInt(decimals);
  const text = formatUnits(atoms, 15, show);
  return `$${text === "0" && atoms > 0n ? formatUnits(atoms, 15, 15) : text}`;
}

export interface FormInput {
  quantity: string;
  minPrice: string;
  deadlineHours: string;
  maxSlice: string;
  minGapSeconds: string;
}

export interface FormValues {
  qtyTotal: bigint;
  minPx: bigint;
  maxSliceQty: bigint;
  minGap: number;
  expiry: bigint;
}

export type FormProblem = "quantity" | "minPrice" | "deadline" | "maxSlice" | "minGap";

/** The shortest auction is five minutes and a mandate lasts at most thirty days. */
const MIN_SECONDS = 5 * 60;
const MAX_SECONDS = 30 * 24 * 3600;

/** The form as the program's units, or which fields to fix. The agent applies the same rules; the program has the last word. */
export function readForm(input: FormInput, decimals: number, nowSeconds: number): { values: FormValues } | { problems: FormProblem[] } {
  const problems: FormProblem[] = [];
  const typed = parseUnits(input.quantity, decimals);
  const qtyTotal = typed !== null && typed > 0n && typed < 1n << 64n ? typed : null;
  if (qtyTotal === null) problems.push("quantity");
  const minPx = minPxFromPrice(input.minPrice, decimals);
  if (minPx === null) problems.push("minPrice");
  const hours = Number(input.deadlineHours);
  const seconds = Math.floor(hours * 3600);
  if (parseUnits(input.deadlineHours, 12) === null || !Number.isFinite(hours) || seconds <= MIN_SECONDS || seconds > MAX_SECONDS) problems.push("deadline");
  // Judged against the quantity only when there is one: a bad quantity is one problem, not two.
  let maxSliceQty: bigint | null = 0n;
  if (qtyTotal !== null) {
    maxSliceQty = input.maxSlice.trim() === "" ? (qtyTotal / 20n > 0n ? qtyTotal / 20n : 1n) : parseUnits(input.maxSlice, decimals);
    if (maxSliceQty === null || maxSliceQty > qtyTotal) problems.push("maxSlice");
  }
  const minGap = input.minGapSeconds.trim() === "" ? 60 : Number(input.minGapSeconds);
  if (!/^\d*$/.test(input.minGapSeconds.trim()) || !Number.isInteger(minGap) || minGap < 0 || minGap > 0xffff_ffff) problems.push("minGap");
  if (problems.length || qtyTotal === null || minPx === null || maxSliceQty === null) return { problems };
  return { values: { qtyTotal, minPx, maxSliceQty, minGap, expiry: BigInt(nowSeconds + seconds) } };
}

/** The agent's parsed form (`POST /v1/parse`) as the fields of the form on screen, for the owner to confirm or change. */
export function inputFromParsed(form: { qty_total: number | string; min_px: number | string; max_slice_qty: number | string; min_gap: number; expiry: number }, decimals: number, nowSeconds: number): FormInput {
  const plain = (atoms: bigint, places: number) => formatUnits(atoms, places, places).replace(/,/g, "");
  return {
    quantity: plain(BigInt(form.qty_total), decimals),
    minPrice: formatPx(BigInt(form.min_px), decimals, 12).slice(1).replace(/,/g, ""),
    deadlineHours: String(Math.round(((form.expiry - nowSeconds) / 3600) * 100) / 100),
    maxSlice: plain(BigInt(form.max_slice_qty), decimals),
    minGapSeconds: String(form.min_gap),
  };
}

export interface Chip {
  label: string;
  tone: "idle" | "live" | "done" | "stopped";
}

/** The status chip of a mandate. An expired mandate is shown as such whatever its stored status. */
export function statusChip(mandate: Pick<Mandate, "status" | "expiry" | "qtySold" | "qtyTotal">, nowSeconds: number): Chip {
  if (mandate.status === MandateStatus.Closed) return { label: "Closed", tone: "done" };
  if (mandate.status === MandateStatus.Cancelled) return { label: "Cancelled", tone: "stopped" };
  if (mandate.qtySold >= mandate.qtyTotal) return { label: "Sold", tone: "done" };
  if (BigInt(nowSeconds) >= mandate.expiry) return { label: "Expired", tone: "stopped" };
  if (mandate.status === MandateStatus.Listed) return { label: "In auction", tone: "live" };
  if (mandate.status === MandateStatus.Working) return { label: "Working", tone: "live" };
  return { label: "Waiting for the agent", tone: "idle" };
}

export interface Progress {
  /** Percent of the mandate, to one decimal; the three add up to 100. */
  auction: number;
  slices: number;
  remaining: number;
}

/**
 * The three segments of the progress bar. `soldInAuction` comes from the
 * agent's report; when it is missing or larger than what the chain says was
 * sold, everything sold is shown as one segment rather than guessed.
 */
export function progress(qtyTotal: bigint, qtySold: bigint, soldInAuction: bigint | null): Progress {
  if (qtyTotal <= 0n) return { auction: 0, slices: 0, remaining: 100 };
  const sold = qtySold > qtyTotal ? qtyTotal : qtySold;
  const auction = soldInAuction === null || soldInAuction > sold ? sold : soldInAuction;
  const tenths = (part: bigint) => Number((part * 1000n) / qtyTotal) / 10;
  const [a, total] = [tenths(auction), tenths(sold)];
  return { auction: a, slices: Math.round((total - a) * 10) / 10, remaining: Math.round((100 - total) * 10) / 10 };
}

/** Use the report breakdown only while its totals agree with Solana. */
export function saleProgress(mandate: Pick<Mandate, "qtyTotal" | "qtySold">, report: Pick<Report, "qty_total" | "qty_sold" | "sold_in_auction" | "sold_in_slices"> | null) {
  const atoms = (n: number | string) => typeof n === "number" ? Number.isSafeInteger(n) && n >= 0 : /^\d{1,20}$/.test(n);
  const valid = report && [report.qty_total, report.qty_sold, report.sold_in_auction, report.sold_in_slices].every(atoms)
    && BigInt(report.qty_total) === mandate.qtyTotal && BigInt(report.qty_sold) === mandate.qtySold
    && BigInt(report.sold_in_auction) + BigInt(report.sold_in_slices) === mandate.qtySold;
  const bar = progress(mandate.qtyTotal, mandate.qtySold, valid ? BigInt(report.sold_in_auction) : null);
  const sold = valid ? `Auction ${bar.auction}% · Slices ${bar.slices}%` : `${bar.auction}% sold`;
  return { bar, sold };
}

/** `4m 12s`, `2h 05m`, `3d 4h`; `now` once it has passed. */
export function countdown(untilSeconds: bigint | number, nowSeconds: number): string {
  const left = Number(untilSeconds) - nowSeconds;
  if (left <= 0) return "now";
  const [d, h, m, s] = [Math.floor(left / 86_400), Math.floor(left / 3600) % 24, Math.floor(left / 60) % 60, left % 60];
  const two = (n: number) => String(n).padStart(2, "0");
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${two(m)}m`;
  return `${m}m ${two(s)}s`;
}

export interface Depth {
  rToken: string;
  rUsdc: string;
  feeBps: number;
  midPx: string;
}

/** "Dumping now would return about X": the whole quantity into the pools at once, by the program's own formula. */
export function dumpNow(depth: Depth, qty: bigint): { usdc: bigint; px: bigint; belowMidBps: number } | null {
  const usdc = dumpOut(qty, depth.rToken, depth.rUsdc, depth.feeBps);
  const px = dumpPx(qty, depth.rToken, depth.rUsdc, depth.feeBps);
  const mid = BigInt(depth.midPx);
  if (usdc === null || px === null || mid <= 0n) return null;
  return { usdc, px, belowMidBps: Number(((mid - px) * 10_000n) / mid) };
}

export interface Report {
  qty_total: number | string;
  qty_sold: number | string;
  proceeds: number | string;
  sold_in_auction: number | string;
  sold_in_slices: number | string;
  achieved_px: number | string | null;
  dump_px: number | string | null;
  /** Size of the block quoted at listing. Older agents omit it. */
  dump_qty?: number | string | null;
  difference_bps: number | null;
  fills: { ts: number; kind: string; qty: number | string; usdc: number | string; tx_sig: string | null }[];
  note: string;
}

/** The three figures at the top of the report. A figure that is not known is a dash, never a zero. */
export function reportFigures(report: Report, decimals: number): { achieved: string; estimate: string; difference: string; better: boolean | null } {
  const px = (value: number | string | null) => (value === null ? "–" : formatPx(BigInt(value), decimals));
  const bps = report.difference_bps;
  return {
    achieved: px(report.achieved_px),
    estimate: px(report.dump_px),
    difference: bps === null ? "–" : `${bps >= 0 ? "+" : "−"}${(Math.abs(bps) / 100).toFixed(2)}%`,
    better: bps === null ? null : bps >= 0,
  };
}

export interface Decision {
  id: number;
  ts: number;
  kind: string;
  inputs: unknown;
  rule: string;
  output: unknown;
  tx_sig: string | null;
  text: string;
}

const TITLES: Record<string, string> = {
  list: "Listed the block",
  delegate: "Moved the listing into the rollup",
  open: "Opened the auction",
  clear: "Cleared the auction",
  settle: "Settled with the winner",
  withdraw: "Returned tokens and proceeds to the vault",
  close_book: "Closed the book",
  slice: "Sold a slice",
  wait: "Waiting",
  done: "Finished",
  failed: "A step failed and will be tried again",
};

/** The title of a decision card; an unknown kind is shown as it is. */
export const decisionTitle = (kind: string) => TITLES[kind] ?? kind;

/** A transaction on the explorer for the cluster in use. */
export const explorerTx = (signature: string, cluster: string) => `https://explorer.solana.com/tx/${encodeURIComponent(signature)}${cluster === "mainnet" ? "" : `?cluster=${encodeURIComponent(cluster)}`}`;

/**
 * The report's market line: the Worker's `[unix seconds, dollars per whole
 * token]` closes as program prices (USDC atoms per 1e9 token atoms), oldest
 * first, dropping anything that is not a positive price.
 */
export function marketLine(points: [number, number][], decimals: number): [number, number][] {
  const scale = (1_000_000 * Number(PX_SCALE)) / 10 ** decimals;
  return points
    .filter(([time, close]) => Number.isFinite(time) && Number.isFinite(close) && close > 0)
    .map(([time, close]): [number, number] => [time, close * scale])
    .sort((a, b) => a[0] - b[0]);
}

/**
 * What the auction card says about who can see the bids: exactly what this
 * listing's custody and bid mode give, and no more. A wallet's own rollup
 * signatures are visible to others, so who bid is never claimed hidden. In
 * the private rollup the seal hides a bid's price and quantity; every bid
 * locks the listing's same amount, so token balances show only that a bid
 * was placed; the reserve follows from the listing and the public reference
 * board; the winner and its price are on the listing once it clears.
 */
export function biddingNote(listing: Pick<Listing, "mode" | "custody">): string {
  if (listing.custody === Custody.Ephemeral) {
    return "Bids sealed: no wallet, the agent and the seller included, can read a bid's price or quantity, and losing bids are never shown. Every bid locks the same amount, so token balances show how many bids there are and who sent them, not what they offer. The reserve can be worked out from the public reference price, and the winner and its price are public once the auction clears.";
  }
  if (listing.mode === BidMode.CommitReveal) {
    return "Bids are hashes until the deadline, then opened. This ledger is public: anyone can read the reserve, the opened bids and who bid.";
  }
  return "Bids are in the clear on this ledger: a test configuration, not a sealed auction.";
}
