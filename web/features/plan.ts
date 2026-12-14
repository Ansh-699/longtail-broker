/**
 * The mainnet planner: what the agent's rules would do with a block of a
 * mainnet token right now, on the Worker's CoinGecko reading (`GET
 * /v1/market`, `worker/CONTRACT.md`). A plan only: nothing here signs, sends
 * or executes, and the hosted agent works on devnet. Every rule is the one
 * the mandate form runs (`readForm`, `dumpNow`, `inspectSlice`, `slicePace`);
 * this file lays their answers out and says which limit decided. Pure, so
 * all of it is tested (`plan.test.ts`).
 */
import { MARKET_CACHE_SECONDS, QUOTE_LIFETIME, type MarketSymbol, type Snapshot } from "../../worker/src/coingecko.ts";
import { inspectSlice } from "../../worker/src/watch.ts";
import { atoms, countdown, dumpNow, formatPx, formatUnits, parseUnits, readForm, slicePace, span, type FormProblem, type FormValues } from "./model.ts";

/** The first line of the planner page, always there: nobody may take a plan for a sale. */
export const PLAN_ONLY = "Plan only. Mainnet data from CoinGecko. Nothing is signed or sent. The hosted agent executes on Solana devnet with test tokens.";

/** The page asks the Worker again this often. The Worker itself reuses one CoinGecko answer for up to `MARKET_CACHE_SECONDS`. */
export const PLAN_REFRESH_SECONDS = 60;
/** Said under the plan, so the page cannot drift from the numbers in the code. */
export const REFRESH_NOTE = `This page asks again every ${PLAN_REFRESH_SECONDS} seconds. The Worker reuses one CoinGecko answer for up to ${MARKET_CACHE_SECONDS} seconds and refuses a reading ${QUOTE_LIFETIME / 60} minutes old or older.`;

/**
 * The Worker's answer as a reading the estimates may use, or the sentence
 * saying why there is none: it must be the token asked for, a pool with both
 * sides, and younger than the Worker's own limit.
 */
export function readQuote(quote: Snapshot | null, symbol: MarketSymbol, now: number): Snapshot | string {
  if (!quote || quote.symbol !== symbol) return `Mainnet ${symbol} data is unavailable. No plan is shown.`;
  const whole = Number.isInteger(quote.decimals) && Number.isInteger(quote.feeBps) && quote.feeBps >= 0 && quote.feeBps < 10_000
    && Number.isSafeInteger(quote.asOf) && [quote.rToken, quote.rUsdc, quote.midPx].every((n) => !!atoms(n)) && atoms(quote.flow) !== null;
  if (!whole) return `The Worker’s answer for ${symbol} is not a pool with both sides. No plan is shown.`;
  const age = now - quote.asOf;
  if (age >= QUOTE_LIFETIME) return `The last CoinGecko reading for ${symbol} is ${span(age)} old. A reading ${QUOTE_LIFETIME / 60} minutes old or older is refused, so no plan is shown until a fresh one arrives.`;
  return quote;
}

export interface PlanInput {
  /** The block, in whole tokens. */
  quantity: string;
  /** The floor, as a percentage under the current price. */
  floorPercent: string;
  /** The largest slice, in whole tokens. Blank is 5% of the block, as on the mandate form; zero is auction only. */
  maxSlice: string;
  deadlineHours: string;
}
export type PlanProblem = "quantity" | "floor" | "maxSlice" | "deadline";
const PROBLEMS: Partial<Record<FormProblem, PlanProblem>> = { quantity: "quantity", minPrice: "floor", maxSlice: "maxSlice", deadline: "deadline" };

/** A block to start from: about 2% of the pools' token side, cut to one significant digit. Whole tokens, as the field takes them. */
export function suggestedBlock(quote: Pick<Snapshot, "rToken" | "decimals">): string {
  const whole = BigInt(quote.rToken) / 10n ** BigInt(quote.decimals) / 50n;
  const unit = 10n ** BigInt(whole.toString().length - 1);
  return (whole / unit * unit || 1n).toString();
}

/** Which limit decides the first slice. `cap` and `flow` set its size; `flow` with no net buying, `impact` and `floor` stop it; `disabled` is a cap of zero. */
export type Binding = "cap" | "flow" | "impact" | "floor" | "disabled";

export interface Plan {
  symbol: string;
  decimals: number;
  /** The form's values: the same units the program takes. The gap is the mandate form's default. */
  values: FormValues;
  midPx: bigint;
  /** Selling the whole block into the pools at once: a constant-product estimate. */
  dump: { usdc: bigint; px: bigint; belowMidBps: number };
  /** What `open_auction` would set: the higher of the floor and the dump price of the block. */
  reservePx: bigint;
  reserveFrom: "floor" | "dump";
  slice: {
    /** True when the rules would send this slice now. */
    allowed: boolean;
    binds: Binding;
    /** The slice the rules size: the smaller of the cap and a tenth of net buying. Zero when nobody buys on balance. */
    qty: bigint;
    cap: bigint;
    /** A tenth of the net buying of the last five minutes. */
    tenthOfFlow: bigint;
    flow: bigint;
    impactBps: number;
    /** What the modelled pool would pay for the slice, and that as a price. `null` for an empty slice. */
    out: bigint | null;
    px: bigint | null;
  };
  /** Slices alone at the size allowed now. `null` when no slice is allowed now, so there is no rate to go by. */
  pace: { slices: bigint; seconds: bigint; fits: boolean } | null;
  asOf: number;
}

export type Planned = { plan: Plan } | { problems: PlanProblem[] } | { refused: string };

/**
 * The plan for `input` on the Worker's reading. `refused` when the reading
 * cannot be used (missing, malformed or too old); `problems` names the fields
 * to fix. The gap between slices is the mandate form's default, 60 seconds.
 */
export function planSale(data: Snapshot | null, symbol: MarketSymbol, input: PlanInput, now: number): Planned {
  const quote = readQuote(data, symbol, now);
  if (typeof quote === "string") return { refused: quote };
  const { decimals } = quote;
  const mid = BigInt(quote.midPx);
  // Hundredths of a percent. The floor is rounded down, as the suggested floor on the mandate form is.
  const under = parseUnits(input.floorPercent, 2);
  const floorPx = under !== null && under < 10_000n ? mid * (10_000n - under) / 10_000n : null;
  const read = readForm({
    quantity: input.quantity, deadlineHours: input.deadlineHours, maxSlice: input.maxSlice, minGapSeconds: "",
    minPrice: floorPx === null ? "" : formatPx(floorPx, decimals, 12).slice(1).replace(/,/g, ""),
  }, decimals, now);
  if ("problems" in read) return { problems: [...new Set(read.problems.flatMap((problem) => PROBLEMS[problem] ?? []))] };
  const values = read.values;
  const dump = dumpNow(quote, values.qtyTotal);
  if (!dump) return { problems: ["quantity"] };

  const flow = BigInt(quote.flow);
  const check = inspectSlice(values.qtyTotal, values.maxSliceQty, flow, quote, values.minPx);
  const tenthOfFlow = flow / 10n;
  const allowed = check.reason === "eligible";
  const binds: Binding = !allowed ? check.reason : tenthOfFlow < values.maxSliceQty ? "flow" : "cap";
  const pace = allowed ? slicePace(values.qtyTotal, check.qty, values.minGap) : null;
  return {
    plan: {
      symbol: quote.symbol, decimals, values, midPx: mid, dump,
      reservePx: values.minPx > dump.px ? values.minPx : dump.px,
      reserveFrom: values.minPx > dump.px ? "floor" : "dump",
      slice: {
        allowed, binds, qty: check.qty, cap: values.maxSliceQty, tenthOfFlow, flow, impactBps: check.impact, out: check.out,
        px: check.out === null ? null : dumpNow(quote, check.qty)?.px ?? null,
      },
      pace: pace && { ...pace, fits: BigInt(now) + pace.seconds < values.expiry },
      asOf: quote.asOf,
    },
  };
}

const tokens = (plan: Plan, qty: bigint) => `${formatUnits(qty, plan.decimals, plan.decimals)} ${plan.symbol}`;

/** The headline of the first slice: its size and the limit that set it, or that the rules would wait and why. */
export function sliceVerdict(plan: Plan): string {
  const { slice } = plan;
  switch (slice.binds) {
    case "disabled": return "Auction only: the slice cap is zero, so nothing would be sold in slices.";
    case "cap": return `Once the auction is over, the slice rules would allow a first slice of ${tokens(plan, slice.qty)} on this reading. Your cap sets its size.`;
    case "flow": return slice.allowed
      ? `Once the auction is over, the slice rules would allow a first slice of ${tokens(plan, slice.qty)} on this reading. A tenth of the net buying of the last five minutes sets its size.`
      : "The rules would wait: nobody bought on balance in the last five minutes, so there is nothing to sell into.";
    case "impact": return `The rules would wait: a slice of ${tokens(plan, slice.qty)} would move the modelled pool by ${slice.impactBps} bps, over the 50 bps limit. The rules do not shrink a slice to fit. They wait.`;
    case "floor": return `The rules would wait: the modelled pool would pay ${slice.px === null ? "nothing" : formatPx(slice.px, plan.decimals)} per ${plan.symbol} for a slice of ${tokens(plan, slice.qty)}, under your floor of ${formatPx(plan.values.minPx, plan.decimals)}.`;
  }
}

/** How long slices alone would take at the size allowed now, against the deadline. An estimate, and it says so. */
export function paceVerdict(plan: Plan, now: number): string {
  const { pace, values, slice } = plan;
  if (slice.binds === "disabled") return "With no slices, whatever the auction does not sell stays unsold.";
  if (!pace) return "No slice is allowed now, so there is no rate to go by. While that holds, slices sell nothing and only the auction can.";
  const every = `${pace.slices.toLocaleString("en-US")} ${pace.slices === 1n ? "slice" : "slices"} of up to ${tokens(plan, slice.qty)}, one every ${values.minGap} seconds, after the shortest auction (5 minutes)`;
  const need = countdown(pace.seconds, 0);
  const left = countdown(values.expiry, now);
  return pace.fits
    ? `Slices alone would need at least ${need} for the whole block: ${every}. The deadline is ${left} away, so it fits.`
    : `Slices alone cannot finish the whole block before the deadline at this rate: ${every}, need at least ${need}, and the deadline is ${left} away.`;
}

/** Said beside the pace: the case it covers, and that within it every error runs the same way (the real sale is slower). */
export const PACE_NOTE = "An estimate for the case where no auction sells anything, and within that case an optimistic one. It holds net buying at the present rate for the whole sale, and each slice is itself a sale that lowers the next reading. It counts one five-minute auction and no reveal window: the agent’s auction runs 15 minutes when that fits, and one that sells nothing is run again, up to three in all. Whatever an auction sells comes off the total and shortens it.";

/** Said beside the dump estimate, with the direction of its error. */
export const DUMP_NOTE = "An estimate, more likely too low than too high. It counts only the pools this page names and treats them as one constant-product pool at their own price. Liquidity concentrated near the price and routes through other pools would pay more.";
