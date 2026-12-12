/** Synthetic market only. Replaying the inputs and steps gives the same
 * result after a refresh, without persisting a quote, a wallet or a bid. */
import { PX_SCALE, cost, meetsMin, minBidQty } from "../../clients/broker/src/index.ts";
import { dumpNow, formatPx, formatUnits, formatUsdc, readForm, type Decision, type Depth, type FormInput, type Report } from "./model.ts";

export const PRACTICE = process.env.NEXT_PUBLIC_BROKER_REHEARSAL === "1" ||
  !process.env.NEXT_PUBLIC_BROKER_PROGRAM_ID || !process.env.NEXT_PUBLIC_WORKER_URL ||
  !process.env.NEXT_PUBLIC_USDC_MINT || !process.env.NEXT_PUBLIC_AGENT_ADDRESS;
export const TOKEN = {
  name: "Fixture Token", symbol: "FIXT", decimals: 9,
  mint: "8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR",
};
const UNIT = 1_000_000_000n;
export const DEPTH: Depth = { rToken: "10000000000000", rUsdc: "11800000000", feeBps: 30, midPx: "1180000" };
export const DEFAULT_TERMS: FormInput = { quantity: "1,000", minPrice: "0.90", deadlineHours: "48", maxSlice: "", minGapSeconds: "" };
export const EXAMPLE = "Sell 1,000 over 48 hours at $0.90 or higher, up to 50 every 60 seconds";

/** Offline shorthand is deliberately narrow. Never silently drop a clause. */
export function readShorthand(sentence: string): FormInput | null {
  const match = /^sell ([\d,.]+)(?: fixt)? over ([\d.]+) hours? at \$?([\d.]+) or higher(?:, up to ([\d,.]+) every (\d+) seconds?)?\.?$/i.exec(sentence.trim().replace(/\s+/g, " "));
  if (!match) return null;
  const [, quantity, deadlineHours, minPrice, maxSlice = "", minGapSeconds = ""] = match;
  const input = { quantity, deadlineHours, minPrice, maxSlice, minGapSeconds };
  return "values" in readForm(input, TOKEN.decimals, 0) ? input : null;
}

export const MARKETS = {
  normal: { title: "Steady demand", mid: 1_180_000n, flow: 500n * UNIT },
  quiet: { title: "No buyers", mid: 1_180_000n, flow: 0n },
  strong: { title: "Strong demand", mid: 1_220_000n, flow: 2_000n * UNIT },
  drop: { title: "Price drop", mid: 780_000n, flow: 300n * UNIT },
};
export type Market = keyof typeof MARKETS;
export type Step = Market | "cancel" | "close" | "expire";
export interface Practice { input: FormInput; started: number; steps: Step[] }
type Phase = "Auction" | "Slicing" | "Sold" | "Expired" | "Cancelled" | "Closed";

const qtyText = (qty: bigint) => formatUnits(qty, TOKEN.decimals, TOKEN.decimals);
const price = (px: bigint) => formatPx(px, TOKEN.decimals);
const min = (a: bigint, b: bigint) => a < b ? a : b;

/** Mirrors agent/src/rules.rs. The program rounds payment up and quote
 * impact up, even when one token atom would cross the limit. */
export function slicePlan(left: bigint, max: bigint, netBuy: bigint, depth: Depth, minPx: bigint) {
  const qty = min(left, min(max, netBuy / 10n));
  if (qty === 0n) return { wait: max === 0n ? "You disabled market sales." : "No net buying in the last five minutes." };
  const total = BigInt(depth.rToken) + qty;
  const impact = (qty * 10_000n + total - 1n) / total;
  if (impact > 50n) return { wait: `A ${qtyText(qty)} token sale would move the price by ${impact} bps. The limit is 50 bps.` };
  const quote = dumpNow(depth, qty);
  if (!quote || !meetsMin(qty, quote.usdc, minPx)) return { wait: "The pool quote falls below your floor." };
  return { qty, usdc: quote.usdc, impact: Number(impact) };
}

export function clearBlock(qty: bigint, floor: bigint, depth: Depth, demand: boolean, opened = depth) {
  const dump = dumpNow(depth, qty)?.px ?? 0n;
  const reference = dumpNow(opened, qty)?.px ?? 0n;
  const reserve = floor > reference ? floor : reference;
  const mid = BigInt(depth.midPx);
  // Synthetic offers, in arrival order. The house pays the dump estimate
  // plus 50 bps. A second buyer bids 1% below mid for 40% of the block.
  const offers = demand ? [
    { px: dump + (dump * 50n + 9_999n) / 10_000n, qty: qty / 3n },
    { px: mid * 99n / 100n, qty: qty * 4n / 10n },
  ] : [];
  const startMid = BigInt(opened.midPx);
  const lock = cost(qty, startMid > floor ? startMid : floor);
  let winner = { qty: 0n, px: 0n, usdc: 0n };
  for (const bid of offers) {
    const usdc = cost(bid.qty, bid.px);
    if (bid.px < reserve || bid.px <= winner.px || bid.qty < minBidQty(qty)) continue;
    if (usdc !== null && lock !== null && usdc <= lock) winner = { ...bid, usdc };
  }
  return { ...winner, reserve };
}

// One step advances a synthetic clock to the next decision. A stable market
// means the same pool depth is available at each step, not a price forecast.
export function rehearse({ input, started, steps }: Practice, auto?: Market) {
  let opened = DEPTH;
  const replay = [...steps];
  const parsed = readForm(input, TOKEN.decimals, started);
  if (!("values" in parsed)) throw new Error("Check the sale limits.");
  const terms = parsed.values;
  const { qtyTotal, minPx, maxSliceQty, minGap, expiry } = terms;
  let now = started;
  let phase: Phase = "Auction";
  let round = 1, lastSlice = 0;
  let sold = 0n, proceeds = 0n, auction = 0n;
  const decisions: Decision[] = [];
  const fills: Report["fills"] = [];
  const line: [number, number][] = [[started, 1.18]];
  function log(kind: string, rule: string, text: string, inputs: unknown = {}, output: unknown = {}) {
    decisions.push({ id: decisions.length + 1, ts: now, kind, inputs, rule, output, text, tx_sig: null });
  }
  const duration = () => now + 900 < Number(expiry) ? 900 : 300;
  function open() {
    log("open", "Offer the full balance before selling any slice.", `Auction ${round} accepts bids for ${qtyText(qtyTotal)} FIXT for ${duration() / 60} minutes.`,
      { floor: String(minPx), expiry: String(expiry) }, { deadline: now + duration() });
  }
  open();
  for (let i = 0; ; i++) {
    if (i === replay.length) {
      if (!auto || i >= MAX_STEPS || (phase !== "Slicing" && phase !== "Auction")) break;
      replay.push(auto);
    }
    const step = replay[i];
    if (phase === "Closed") break;
    const active = phase === "Auction" || phase === "Slicing";
    const remaining = qtyTotal - sold;
    if (step === "close" && phase !== "Auction") {
      phase = "Closed";
      log("Closed", "Return the entire balance to the owner.", `Simulated payout of ${qtyText(remaining)} FIXT and ${formatUsdc(proceeds)} in USDC.`,
        {}, { tokens: String(remaining), usdc: String(proceeds) });
      continue;
    }
    if (!active) continue;
    if (step === "cancel") {
      phase = "Cancelled";
      log("Cancelled", "Stop new sales on owner request.", "Any pending block returns unsold. Close the mandate to collect the balance.");
      continue;
    }
    if (step === "expire" || step === "close") now = Number(expiry);
    else now = Math.min(Number(expiry), phase === "Auction" ? now + duration() : Math.max(now + 15, lastSlice + minGap));
    if (now >= Number(expiry)) {
      phase = "Expired";
      log("Expired", "Stop at the deadline.", "Time is up. Close the mandate to collect the balances.");
      continue;
    }
    if (step === "expire" || step === "close") continue;
    const { mid, flow } = MARKETS[step];
    const depth = { ...DEPTH, midPx: String(mid), rUsdc: String(mid * 10_000n) };
    line.push([now, Number(mid) / 1e6]);
    const inputs = { mid: String(mid), floor: String(minPx), net_buy_5m: String(flow) };
    if (phase === "Auction") {
      const cleared = clearBlock(remaining, minPx, depth, flow > 0n, opened);
      log("clear", "Highest eligible price wins. The earlier bid wins a tie.",
        cleared.qty ? `Sold ${qtyText(cleared.qty)} FIXT at ${price(cleared.px)} each.` : "No bid met the reserve.",
        { ...inputs, reserve: String(cleared.reserve) }, { qty: String(cleared.qty), usdc: String(cleared.usdc) });
      if (cleared.qty) {
        auction += cleared.qty;
        sold += cleared.qty;
        proceeds += cleared.usdc;
        fills.push({ ts: now, kind: "auction", qty: String(cleared.qty), usdc: String(cleared.usdc), tx_sig: null });
      } else if (round < 3 && now + 300 < Number(expiry)) {
        opened = depth;
        round++;
        open();
        continue;
      }
      phase = "Slicing";
    } else {
      const plan = slicePlan(remaining, maxSliceQty, flow, depth, minPx);
      if (plan.wait !== undefined) {
        log("wait", "Wait until demand, price and impact meet every limit.", plan.wait, inputs);
        if (i >= steps.length) break;
        continue;
      }
      sold += plan.qty;
      proceeds += plan.usdc;
      lastSlice = now;
      fills.push({ ts: now, kind: "slice", qty: String(plan.qty), usdc: String(plan.usdc), tx_sig: null });
      log("slice", "Take up to 10% of five-minute net buying inside the slice cap and 50 bps impact limit.",
        `Sold ${qtyText(plan.qty)} FIXT for ${formatUsdc(plan.usdc)} at ${plan.impact} bps impact.`,
        { ...inputs, cap: String(maxSliceQty), min_gap: minGap }, { qty: String(plan.qty), usdc: String(plan.usdc) });
    }
    if (sold === qtyTotal) phase = "Sold";
  }
  const achieved = sold ? proceeds * PX_SCALE / sold : null;
  const dump = dumpNow(DEPTH, qtyTotal)?.px;
  const report: Report = {
    qty_total: String(qtyTotal), qty_sold: String(sold), proceeds: String(proceeds),
    sold_in_auction: String(auction), sold_in_slices: String(sold - auction),
    achieved_px: achieved === null ? null : String(achieved), dump_px: dump ? String(dump) : null,
    dump_qty: dump ? String(qtyTotal) : null,
    difference_bps: achieved !== null && dump ? Number((achieved - dump) * 10_000n / dump) : null,
    fills, note: "Synthetic market. Each step starts with fresh reserves. Concentrated liquidity can pay more than the constant-product estimate.",
  };
  return { replay, terms, phase: phase as Phase, round, now, sold, proceeds, line, decisions, report, duration: duration() };
}

export const MAX_STEPS = 120;
export function loadPractice(raw: string | null): Practice | null {
  if (!raw || raw.length > 8_192) return null;
  try {
    const { input, started, steps } = JSON.parse(raw);
    if (!Number.isSafeInteger(started) || started < 1 || started > 1e11) return null;
    if (!Object.keys(DEFAULT_TERMS).every(k => typeof input[k] === "string")) return null;
    if (!Array.isArray(steps) || steps.length > MAX_STEPS + 2 ||
        !steps.every(s => typeof s === "string" && (Object.hasOwn(MARKETS, s) || ["cancel", "close", "expire"].includes(s)))) return null;
    if (!("values" in readForm(input, TOKEN.decimals, started))) return null;
    return { input, started, steps };
  } catch { return null; }
}
