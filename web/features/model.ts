/**
 * What the pages show, as pure functions of what the chain, the Worker and
 * the agents returned (`worker/CONTRACT.md`, `agent/API.md`). No React and
 * no network here, so all of it is tested.
 */
import { BidMode, Custody, MAX_BIDS, MandateStatus, PX_SCALE, REF_MAX_AGE, dumpOut, dumpPx, type Listing, type Mandate } from "../../clients/broker/src/index.ts";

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

/** Mainnet dollars, for the planner and its panel only: whole dollars as they are, anything else with both cents digits ("$1,954.90"). */
export function formatUsdc(atoms: bigint): string {
  const [whole, cents] = formatUnits(atoms, USDC_DECIMALS, 2).split(".");
  return `$${whole}${cents ? `.${cents.padEnd(2, "0")}` : ""}`;
}

/** Devnet's quote token is Orca's devUSDC, a test dollar: it is never written with a dollar sign. */
export const QUOTE = "devUSDC";
export function formatQuote(atoms: bigint, show = 4): string {
  const text = formatUnits(atoms, USDC_DECIMALS, show);
  return `${text === "0" && atoms > 0n ? formatUnits(atoms, USDC_DECIMALS, USDC_DECIMALS) : text} ${QUOTE}`;
}

/** A whole number from the agent: 2^53 and above arrive as decimal strings. */
export type Amount = number | string;
/** The amount as atoms; `null` for anything that is not a u64. */
export function atoms(n: unknown): bigint | null {
  if (typeof n === "number") return Number.isSafeInteger(n) && n >= 0 ? BigInt(n) : null;
  return typeof n === "string" && /^\d{1,20}$/.test(n) && BigInt(n) < 1n << 64n ? BigInt(n) : null;
}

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
  const scaled = px * 10n ** BigInt(decimals);
  const text = formatUnits(scaled, 15, show);
  return `$${text === "0" && scaled > 0n ? formatUnits(scaled, 15, 15) : text}`;
}
/** The same price on devnet, in devUSDC per whole token. */
export const formatQuotePx = (px: bigint, decimals: number, show = 6) => `${formatPx(px, decimals, show).slice(1)} ${QUOTE}`;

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

/**
 * The least time slices alone need for `qty` at `size` a slice, one every
 * `gap` seconds, after the shortest auction (five minutes). The mandate form
 * asks it at the owner's cap, the planner at the size the rules allow now.
 */
export function slicePace(qty: bigint, size: bigint, gap: number): { slices: bigint; seconds: bigint } {
  const gaps = (qty - 1n) / (size || 1n);
  return { slices: gaps + 1n, seconds: 300n + gaps * BigInt(gap) };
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
  /** `source` (newer agents): where `usdc` comes from, `chain` (the fill's own transaction, as the agent read it from Solana) or `log` (the agent's decision row). */
  fills: { ts: number; kind: string; qty: number | string; usdc: number | string; tx_sig: string | null; source?: string }[];
  /** `[unix seconds, mid_px]`: the pool price the agent measured while the mandate ran. */
  line?: [number, Amount][];
  note: string;
}

/** The three figures at the top of the report. A figure that is not known is a dash, never a zero. */
export function reportFigures(report: Report, decimals: number): { achieved: string; estimate: string; difference: string; better: boolean | null } {
  const px = (value: number | string | null) => (value === null ? "–" : formatQuotePx(BigInt(value), decimals));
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
  /** Present on `/v1/activity` rows. */
  mandate?: string;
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
  refund: "Refunded a losing bid",
  refund_failed: "A refund could not be paid",
  release: "Sent the listing's accounts back again",
  slice: "Sold a slice",
  wait: "Waiting",
  done: "Finished",
  failed: "A step failed and will be tried again",
};

/** The title of a decision card; an unknown kind is shown as it is. */
export const decisionTitle = (kind: string) => TITLES[kind] ?? kind;

/**
 * A decision's sentence with its amounts in whole units. The agent sends no
 * list of facts, only the finished sentence (`text`). Its rows up to 14 Dec
 * 2026 wrote every amount in atoms ("2002 USDC atoms"); its later rows write
 * whole units themselves, and atoms only while it has not read a mint's
 * decimals ("7 devUSDC atoms", `Units` in `agent/src/seller.rs`). Those atom
 * phrases are rewritten here, exactly and without rounding, the way the
 * agent's own unit sentences read (no thousands separators); a time written
 * as "unix time N" becomes a UTC time; every other word stays as the agent
 * wrote it. Token amounts stay in atoms when the token's decimals are not known.
 */
export function decisionText(text: string, token: { decimals: number; symbol: string } | null): string {
  const plain = (formatted: string) => formatted.replaceAll(",", "");
  const quote = (n: string) => plain(formatQuote(BigInt(n), USDC_DECIMALS));
  const sol = (n: string) => `${plain(formatUnits(BigInt(n), 9, 9))} SOL`;
  const QUOTE_NAME = "(?:USDC|devUSDC|quote token)";
  const TOKEN_NAME = token ? `(?:token|${token.symbol.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")})` : "token";
  const each = (pattern: string) => new RegExp(pattern, "g");
  return text
    .replace(each(`\\b(\\d+) ${QUOTE_NAME} atoms per 1e9 ${TOKEN_NAME} atoms`), (all, px: string) => token ? `${plain(formatQuotePx(BigInt(px), token.decimals))} per ${token.symbol}` : all)
    .replace(each(`\\b(\\d+) ${QUOTE_NAME} atoms at its floor price, under (\\d+)\\b`), (_, worth: string, minimum: string) => `${quote(worth)} at its floor price, under ${quote(minimum)}`)
    .replace(each(`\\b(\\d+) ${QUOTE_NAME} atoms(?! per 1e9)`), (_, n: string) => quote(n))
    .replace(each(`\\b(\\d+) ${TOKEN_NAME} atoms`), (all, n: string) => token ? `${plain(formatUnits(BigInt(n), token.decimals, token.decimals))} ${token.symbol}` : all)
    .replace(/\b(\d+) lamports, at or under its reserve of (\d+)\b/g, (_, held: string, reserve: string) => `${sol(held)}, at or under its reserve of ${sol(reserve)}`)
    .replace(/\bunix time (\d{9,11})\b/g, (_, seconds: string) => utc(Number(seconds)));
}

/**
 * What the page says of why a `failed` step failed. The agent's rows from 14
 * Dec 2026 on carry the first line of the error in `output.error` and say it
 * in their sentence ("because ..."); earlier rows carry nothing. With
 * `sentenceShown` (the row's sentence is on screen beside this line) a cause
 * the sentence already gives is not said twice. `null` when there is nothing
 * to add, and for any other kind of row.
 */
export function failureCause(decision: Pick<Decision, "kind" | "output" | "text">, sentenceShown = false): string | null {
  if (decision.kind !== "failed") return null;
  const error = (decision.output as { error?: unknown } | null)?.error;
  const cause = typeof error === "string" ? error.split("\n")[0].trim() : "";
  if (cause) return sentenceShown && decision.text.includes(cause) ? null : `Cause: ${cause}`;
  // A row whose output was dropped after 24 hours keeps its sentence, and the sentence its cause.
  return /\. because /.test(decision.text) ? null : "Cause not recorded.";
}

/**
 * The line under a slice's row when the row's own figure is not what the
 * chain says: the report's fill for the same transaction carries the amount
 * the agent later read from that transaction (`source: "chain"`), and the
 * row was logged with another amount or with none. The first slice on the
 * hosted site was logged with 0. `null` when they agree or nothing was read
 * from the chain.
 */
export function chainCorrection(decision: Pick<Decision, "kind" | "output" | "tx_sig">, fills: Report["fills"] | undefined): string | null {
  if (decision.kind !== "slice" || !decision.tx_sig) return null;
  const fill = fills?.find((candidate) => candidate.tx_sig === decision.tx_sig && candidate.source === "chain");
  const paid = fill ? atoms(fill.usdc) : null;
  const logged = atoms((decision.output as { usdc?: unknown } | null)?.usdc);
  if (paid === null || paid === logged) return null;
  return `On Solana this slice’s transaction paid the vault ${formatQuote(paid, USDC_DECIMALS)}: the agent read that from the transaction afterwards. Its row was logged ${logged === null ? "without an amount" : `with ${formatQuote(logged, USDC_DECIMALS)}`}, and the chain’s figure is the one that counts.`;
}

/** Said once under a list of decisions. True of rows the agent wrote in atoms and of rows it wrote in whole tokens. */
export const RECORD_NOTE = "Each sentence shows its amounts in whole tokens; where the agent wrote one in atoms, this page converted it exactly. “Inputs and outcome” is the agent’s stored record, in atoms.";

export interface MandateActions {
  cancel: boolean;
  close: boolean;
  /** What each offered button does to the tokens and the proceeds, and why a button is not offered. */
  notes: string[];
}

/**
 * The buttons the mandate page offers `viewer` (a wallet address, or `null`
 * when none is connected), by the program's own rules (`programs/broker/src/mandate.rs`).
 *
 * `close_mandate`: the owner at any time, any wallet once the mandate has
 * expired; never while a block is out at auction; never twice. It pays both
 * vaults to the owner. `cancel_mandate`: the owner, in any state but closed.
 * The program accepts a cancel that changes nothing, so it is offered only
 * where it stops something: tokens are unsold, the mandate is not already
 * cancelled, and it has not expired (an expired mandate lists and slices
 * nothing, and its running auction clears as unsold, exactly as a cancelled
 * one's does: `clear` in `auction.rs`).
 */
export function mandateActions(mandate: Pick<Mandate, "status" | "owner" | "expiry" | "live" | "qtyTotal" | "qtySold" | "proceeds">, viewer: string | null, nowSeconds: number, token: { decimals: number; symbol: string } | null): MandateActions {
  if (mandate.status === MandateStatus.Closed) return { cancel: false, close: false, notes: ["Closed: the vault was paid out to the owner’s wallet. Nothing is left to cancel or close."] };
  const owner = viewer === mandate.owner;
  const expired = BigInt(nowSeconds) >= mandate.expiry;
  const out = mandate.live !== 0;
  const unsold = mandate.qtyTotal > mandate.qtySold ? mandate.qtyTotal - mandate.qtySold : 0n;
  const cancelled = mandate.status === MandateStatus.Cancelled;
  const stoppable = !cancelled && unsold > 0n && !expired;
  const cancel = owner && stoppable;
  const close = viewer !== null && (owner || expired) && !out;
  const proceeds = `${formatQuote(mandate.proceeds, USDC_DECIMALS)} of proceeds`;
  const left = token ? `${formatUnits(unsold, token.decimals, token.decimals)} ${token.symbol} unsold` : "the unsold tokens";
  const payout = unsold === 0n ? `the ${proceeds}` : `${left} and ${proceeds}`;
  const notes: string[] = [];
  if (cancelled) notes.push("Cancelled: the agent lists and slices nothing more.");
  else if (unsold === 0n) notes.push("The whole block is sold, so there is nothing to cancel.");
  else if (expired) notes.push("Expired: the agent lists and slices nothing more, and an auction still running clears as unsold. There is nothing left to cancel.");
  if (cancel) notes.push("“Cancel the mandate” stops the sale: the agent lists and slices nothing more, and an auction still running clears as unsold. The unsold tokens and the proceeds stay in the mandate’s vault until the mandate is closed.");
  if (close) notes.push(owner
    ? `“Close and pay out” sends ${payout} from the mandate’s vault to your wallet and ends the mandate. It cannot be reopened.`
    : `Any wallet may close an expired mandate. “Close and pay out” sends ${payout} to the owner’s wallet, not to yours, and ends the mandate.`);
  else if (out) notes.push("A block is out at auction, so the mandate cannot be closed yet. It can be once the block is back in the vault.");
  else if (viewer === null) notes.push(expired
    ? `Any connected wallet may close an expired mandate. Closing pays ${payout} to the owner’s wallet.`
    : `Connect the owner’s wallet to ${stoppable ? "cancel or close" : "close"}. Closing pays ${payout} to the owner’s wallet.`);
  else notes.push(`This wallet is not the owner’s. Only the owner can ${stoppable ? "cancel or close" : "close"} before the mandate expires; after that any wallet may close it, and the owner is paid.`);
  return { cancel, close, notes };
}

/** A transaction on the explorer for the cluster in use. */
export const explorerTx = (signature: string, cluster: string) => `https://explorer.solana.com/tx/${encodeURIComponent(signature)}${cluster === "mainnet" ? "" : `?cluster=${encodeURIComponent(cluster)}`}`;
/** An account (a pool, a wallet) on the explorer. */
export const explorerAddress = (address: string, cluster: string) => `https://explorer.solana.com/address/${encodeURIComponent(address)}${cluster === "mainnet" ? "" : `?cluster=${encodeURIComponent(cluster)}`}`;

/**
 * The report's pool price line: the agent's `[unix seconds, mid_px]` samples,
 * already program prices, oldest first, dropping anything that is not a
 * positive price.
 */
export function poolLine(line: unknown): [number, number][] {
  return (Array.isArray(line) ? line : [])
    .map((point): [number, number] => [Number(point?.[0]), Number(point?.[1])])
    .filter(([time, px]) => Number.isFinite(time) && Number.isFinite(px) && px > 0)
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

/** What the UI says of every auction, whatever the listing (plan R9). */
export const BOOK_NOTE = `A book holds at most ${MAX_BIDS} bids. A bid that is not revealed cannot win and costs nothing.`;

/** "45 s", "12 min", "3 h": a span a person can read at a glance. */
export function span(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  return s < 120 ? `${s} s` : s < 7200 ? `${Math.floor(s / 60)} min` : `${Math.floor(s / 3600)} h`;
}
/** `2026-12-14 10:35 UTC`. */
export const utc = (seconds: number) => `${new Date(seconds * 1000).toISOString().slice(0, 16).replace("T", " ")} UTC`;

/** A devnet market as the seller agent measures it (`agent/API.md`, Market). */
export interface Market {
  mint: string;
  symbol: string;
  name: string;
  pool: string;
  decimals: number | null;
  /** The last successful measurement; `error` says why a later one failed. */
  measured_at: number | null;
  mid_px: Amount | null;
  r_token: Amount | null;
  r_usdc: Amount | null;
  fee_bps: number | null;
  net_buy_qty: Amount | null;
  error: string | null;
}

/** A pool measurement older than this is not priced from. The program refuses a reference that old too (`REF_MAX_AGE`). */
export const MARKET_LIFETIME = REF_MAX_AGE;

export interface Pool {
  depth: Depth;
  /** Buys less sells over the last five minutes, token atoms. */
  flow: bigint;
  decimals: number;
  measuredAt: number;
}

/** The market as the pool the estimate and the preflight share, or the sentence saying why there is none. */
export function readMarket(market: Market, now: number): Pool | string {
  const [rToken, rUsdc, midPx, flow] = [market.r_token, market.r_usdc, market.mid_px, market.net_buy_qty].map(atoms);
  const { decimals, fee_bps: feeBps, measured_at: at } = market;
  const why = market.error ? `: ${market.error.replace(/\.$/, "")}.` : ".";
  if (at === null || !rToken || !rUsdc || !midPx || flow === null || decimals === null || !Number.isInteger(decimals) || decimals < 0 || decimals > 18 ||
      feeBps === null || !Number.isInteger(feeBps) || feeBps < 0 || feeBps >= 10_000) return `The agent has no measurement of this pool${why}`;
  if (now - at > MARKET_LIFETIME) return `The last pool measurement is ${span(now - at)} old${why}`;
  return { depth: { rToken: String(rToken), rUsdc: String(rUsdc), midPx: String(midPx), feeBps }, flow, decimals, measuredAt: at };
}

interface Key {
  address: string;
  lamports: Amount | null;
  low_sol: boolean;
}
interface Holder extends Key {
  usdc_atoms: Amount | null;
  tokens: { mint: string; symbol: string; atoms: Amount | null }[];
}

/** `GET /v1/agent/status`. */
export interface AgentStatus {
  program: string;
  cluster: string;
  venue_name: string;
  addresses: { agent: Key; reporter: Key | null };
  last_tick_at: number | null;
  tick_seconds: number;
  mandates_live: number;
  listings_live: number;
  caps: {
    live_listings: { cap: number; used: number };
    listings_per_day: { cap: number; used: number; resets_at: number };
    min_mandate_usdc_atoms: Amount;
    min_sol_lamports: Amount;
  };
}

export interface Faucet {
  token_mint: string;
  token_symbol: string;
  kit: { sol_lamports: Amount; token_atoms: Amount; usdc_atoms: Amount };
  kits: { per_day: { cap: number; used: number; resets_at: number }; per_hour: { cap: number; used: number }; total: number };
  available: boolean;
  /** The sentence the faucet would refuse everyone with right now. */
  unavailable: string | null;
}

/** `GET /v1/house/status`. */
export interface HouseStatus {
  addresses: { house?: Holder; faucet?: Holder | null };
  last_tick_at: number | null;
  tick_seconds: number;
  house: { agent: string; resale: boolean; bids_open: number } | null;
  faucet: Faucet | null;
}

/** A mandate is funded only while the agent it names ticked this recently. */
export const AGENT_SILENT_AFTER = 60;

/** How long ago an agent last ticked, in the words the pages use. `live` is false once it is silent. */
export function tick(lastTickAt: number | null, now: number, who = "The agent"): { live: boolean; text: string } {
  if (lastTickAt === null) return { live: false, text: `${who} has not ticked since it started` };
  const silent = Math.max(0, now - lastTickAt);
  return silent > AGENT_SILENT_AFTER ? { live: false, text: `${who} has not ticked for ${span(silent)}` } : { live: true, text: `Last tick ${span(silent)} ago` };
}

/**
 * Why a new mandate must not be signed now, or `null` when the hosted agent
 * is the one this build names, serves this program and ticked in the last
 * minute. A mandate naming a silent or different agent would lock tokens
 * that nobody works.
 */
export function agentRefusal(status: AgentStatus | null, expected: { agent: string; program: string }, now: number): string | null {
  if (!status) return "The agent's status could not be read, so nobody can say it is running. Nothing will be signed.";
  const hosted = status.addresses?.agent?.address;
  if (hosted !== expected.agent) return `The hosted agent is ${hosted ?? "unknown"}, not the ${expected.agent} this page would name. Nothing will be signed.`;
  if (status.program !== expected.program) return `The hosted agent serves program ${status.program}, not this page's ${expected.program}. Nothing will be signed.`;
  const { live, text } = tick(status.last_tick_at, now);
  return live ? null : `${text}. A mandate signed now would lock tokens that nobody works. Nothing will be signed.`;
}

/** The hosted agent leaves a mandate worth less than its minimum alone: say so before the tokens are locked. */
export function belowMinimum(status: AgentStatus | null, nominal: bigint | null): string | null {
  const minimum = atoms(status?.caps?.min_mandate_usdc_atoms);
  if (minimum === null || nominal === null || nominal >= minimum) return null;
  return `The hosted agent leaves a mandate worth under ${formatQuote(minimum, 6)} at its floor alone. This one is worth ${formatQuote(nominal, 6)}. Raise the quantity or the floor.`;
}

interface Beat {
  reachable: boolean;
  alive: boolean;
  status: number | null;
  last_tick_at: number | null;
}
/** `GET /v1/heartbeat`: the Worker's own five-minute checks of both agents, newest first. */
export interface Heartbeat {
  interval_seconds: number;
  rows: { at: number; seller: Beat; house: Beat }[];
  seller_down_since: number | null;
  house_down_since: number | null;
}

/** The heartbeat line of one agent: down since when, alive at the last check, or unknown. Never "up" without a recent check. */
export function heartbeatLine(heartbeat: Heartbeat | null, who: "seller" | "house", now: number): { tone: "up" | "down" | "unknown"; text: string } {
  const rows = heartbeat?.rows;
  if (!heartbeat || !Array.isArray(rows)) return { tone: "unknown", text: "Heartbeat unknown: the record of checks could not be read." };
  if (rows.length === 0) return { tone: "unknown", text: "Heartbeat unknown: no check has run yet." };
  // More than two intervals without a row: the check itself has stopped.
  if (now - rows[0].at > 660) return { tone: "unknown", text: `Heartbeat unknown: the five-minute check last ran ${utc(rows[0].at)}.` };
  const since = heartbeat[`${who}_down_since`];
  if (since === null) return { tone: "up", text: `Alive at the last check, ${utc(rows[0].at)}.` };
  const whole = rows.length >= 12 && since === rows.at(-1)!.at;
  return { tone: "down", text: whole ? `Down for at least an hour (every check since ${utc(since)}).` : `Down since ${utc(since)}.` };
}

/** One transaction of a mandate, as the seller agent read it from Solana. */
export interface TrailEntry {
  signature: string;
  slot: number;
  block_time: number | null;
  /** The fee payer. */
  signer: string;
  ok: boolean;
  actions: string[];
}
export interface Trail {
  mandate: string;
  read_at: number;
  truncated: boolean;
  /** Transactions found on chain and not read yet: missing from `trail`, wherever they belong in it, until a later answer. */
  pending?: number;
  trail: TrailEntry[];
}

export type SignerLabel = "owner" | "agent" | "house" | "bidder" | "other";

/**
 * Who signed each transaction of a trail. A bidder is a wallet that paid for
 * a `place_bid` somewhere in the trail, so its reveal and refund claim carry
 * the same label; anything else that is not the owner, the mandate's agent
 * or the house is `other`.
 */
export function signerLabels(trail: readonly Pick<TrailEntry, "signer" | "actions">[], known: { owner: string; agent: string; house: string | null }): SignerLabel[] {
  const bidders = new Set(trail.filter((entry) => entry.actions.includes("place_bid")).map((entry) => entry.signer));
  return trail.map(({ signer }) => signer === known.owner ? "owner" : signer === known.agent ? "agent" : signer === known.house ? "house" : bidders.has(signer) ? "bidder" : "other");
}

const ACTIONS: Record<string, string> = {
  create_mandate: "Create the mandate",
  cancel_mandate: "Cancel the mandate",
  close_mandate: "Close and pay out",
  list_block: "List a block",
  post_ref: "Post the pool reference",
  open_auction: "Open the auction",
  place_bid: "Place a sealed bid",
  reveal_bid: "Reveal a bid",
  clear: "Clear the auction",
  settle: "Settle with the winner",
  claim_refund: "Refund a bid",
  withdraw_listing: "Return the listing to the vault",
  slice_swap: "Swap a slice on Orca",
  close_book: "Close the book",
};
/** What a trail row did, in words; an instruction this page does not know is shown by its name. */
export const trailActions = (actions: readonly string[]) => actions.length ? actions.map((name) => ACTIONS[name] ?? name).join(", ") : "No Broker instruction (a token transfer)";

/** The starter kit is offered to a wallet that cannot pay for a mandate or has nothing to sell. */
export const KIT_BELOW_LAMPORTS = 3_000_000n;
export const needsKit = (lamports: bigint, tokenAtoms: bigint) => lamports < KIT_BELOW_LAMPORTS || tokenAtoms === 0n;
/** Kits the faucet can still give today, by its own daily count. */
export const kitsLeft = (faucet: Faucet) => Math.max(0, faucet.kits.per_day.cap - faucet.kits.per_day.used);
