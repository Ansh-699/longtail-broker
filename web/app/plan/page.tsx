"use client";

import { Suspense, useEffect, useRef, useState } from "react";
import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { TOKENS, isMarketSymbol, type MarketSymbol, type Snapshot } from "../../../worker/src/coingecko.ts";
import { formatPx, formatUnits, formatUsdc, span } from "../../features/model.ts";
import { DUMP_NOTE, PACE_NOTE, PLAN_ONLY, REFRESH_NOTE, paceVerdict, planSale, readQuote, sliceVerdict, suggestedBlock, type Plan, type PlanInput, type PlanProblem } from "../../features/plan.ts";
import { useNow, useReference } from "../../features/use-broker.ts";
import { Attribution } from "../attribution.tsx";
import { DepthChart } from "../depth-chart.tsx";

const FIELDS: { key: keyof PlanInput; problem: PlanProblem; label: string; unit: "token" | string; placeholder: string; error: string }[] = [
  { key: "quantity", problem: "quantity", label: "Block size", unit: "token", placeholder: "Tokens to sell", error: "Enter a positive quantity with at most six decimals." },
  { key: "floorPercent", problem: "floor", label: "Floor, under the current price", unit: "%", placeholder: "5", error: "Enter a percentage from 0 to under 100, with at most two decimals." },
  { key: "maxSlice", problem: "maxSlice", label: "Largest slice", unit: "token", placeholder: "5% of the block", error: "Enter a number from zero to the block size." },
  { key: "deadlineHours", problem: "deadline", label: "Deadline", unit: "hours", placeholder: "48", error: "Choose over five minutes and up to 720 hours." },
];

/** Mainnet dollars. Under one dollar every digit is shown, so a small slice is not written as $0. */
const usd = (atoms: bigint) => atoms < 1_000_000n ? `$${formatUnits(atoms, 6, 6)}` : formatUsdc(atoms);
const clock = (seconds: number) => `${new Date(seconds * 1000).toISOString().slice(0, 19).replace("T", " ")} UTC`;

export default function PlanPage() {
  return <>
    <h1>Plan a sale on mainnet data</h1>
    <p className="risk" role="note">{PLAN_ONLY}</p>
    {/* The static page has no query string: the planner reads `?symbol=` and `?size=` once it runs in the browser. */}
    <Suspense fallback={<p role="status">Opening the planner…</p>}><Planner /></Suspense>
  </>;
}

function Planner() {
  const params = useSearchParams();
  const [symbol, setSymbol] = useState<MarketSymbol>(() => { const asked = params.get("symbol"); return isMarketSymbol(asked) ? asked : "JUP"; });
  const [input, setInput] = useState<PlanInput>(() => ({ quantity: /^\d{1,12}$/.test(params.get("size") ?? "") ? params.get("size")! : "", floorPercent: "5", maxSlice: "", deadlineHours: "48" }));
  const now = useNow();
  const { data, error, loading, refresh } = useReference(symbol);
  const token = TOKENS[symbol];
  const reading = readQuote(data, symbol, now);
  const quote = typeof reading === "string" ? null : reading;

  // The block starts at about 2% of the pools' depth as first read for this token; a typed block is never replaced.
  const seeded = useRef("");
  const suggestion = quote && suggestedBlock(quote);
  useEffect(() => {
    if (!suggestion || seeded.current === symbol) return;
    seeded.current = symbol;
    setInput((previous) => ({ ...previous, quantity: previous.quantity || suggestion }));
  }, [suggestion, symbol]);

  const result = planSale(data, symbol, input, now);
  const plan = "plan" in result ? result.plan : null;
  const problems = "problems" in result ? result.problems : [];

  return <div className="columns plan">
    <section className="ticket">
      <div className="row"><h2 className="grow">Token</h2><span className="ticker">{token.name}</span></div>
      <label htmlFor="token">Mainnet market</label>
      <select id="token" value={symbol} onChange={(event) => { if (isMarketSymbol(event.target.value)) { setSymbol(event.target.value); setInput((previous) => ({ ...previous, quantity: "", maxSlice: "" })); } }}>
        {Object.values(TOKENS).map((option) => <option key={option.mint} value={option.symbol}>{option.symbol}/USDC pools on Solana mainnet</option>)}
      </select>
      <p className="mono">{token.mint}</p>
      {quote
        ? <div className="market-stats" role="group" aria-label="The mainnet reading">
          <p><strong>{quote.symbol}/USDC on mainnet · {formatPx(BigInt(quote.midPx), quote.decimals)}</strong></p>
          <p>Read from CoinGecko at <time dateTime={new Date(quote.asOf * 1000).toISOString()}>{clock(quote.asOf)}</time>, {span(Math.max(0, now - quote.asOf))} ago. {REFRESH_NOTE}</p>
          <p>Virtual depth: {formatUnits(BigInt(quote.rToken), quote.decimals, 0)} {quote.symbol} against {formatUsdc(BigInt(quote.rUsdc))} on the pools’ dollar side, each dollar-side token counted as one dollar. Model fee {quote.feeBps} bps (30 where a pool states none). Net {quote.netBuyUsd < 0 ? "selling" : "buying"} in the last five minutes: {Math.abs(quote.netBuyUsd).toLocaleString("en-US", { style: "currency", currency: "USD" })}.</p>
          <p>Pools counted: {quote.pools.map((pool, at) => <span key={pool.address}>{at > 0 && ", "}<a href={`https://www.geckoterminal.com/solana/pools/${pool.address}`} target="_blank" rel="noreferrer">{pool.dex || "pool"} {at + 1}</a></span>)}. Price, depth, fee and net buying all come from CoinGecko’s on-chain endpoint for these pools.</p>
          <Attribution />
        </div>
        : <p className="muted">The two mainnet tokens the Worker reads from CoinGecko. The devnet markets are on the overview.</p>}
      <h2>Sale limits</h2>
      <div className="fields">
        {FIELDS.map(({ key, problem, label, unit, placeholder, error: message }) => {
          const invalid = input[key] !== "" && problems.includes(problem);
          return <div key={key}>
            <label htmlFor={key}>{label}</label>
            <div className="field">
              <input id={key} inputMode="decimal" value={input[key]} placeholder={placeholder} maxLength={80}
                onChange={(event) => setInput({ ...input, [key]: event.target.value })} aria-invalid={invalid} aria-describedby={invalid ? `${key}Error` : undefined} />
              <span>{unit === "token" ? token.symbol : unit}</span>
            </div>
            {invalid && <div className="error" id={`${key}Error`}>{message}</div>}
          </div>;
        })}
      </div>
      <p className="muted">Opened without a size, the block starts at about 2% of the pools’ depth as first read here. You can change it.</p>
      <p className="muted">Leave the slice blank for 5% of the block or use zero for auction only. Slices are planned 60 seconds apart, the mandate form’s default gap.</p>
      <p className="muted">These are the limits a mandate carries. To run them with test tokens, open <Link href="/new">New mandate</Link>.</p>
    </section>

    <aside>
      {plan && quote ? <Result plan={plan} quote={quote} now={now} />
        : <div className="ink">
          <h2>{loading ? `Reading the mainnet ${symbol}/USDC pools…` : quote ? "Enter the limits to see the plan" : "No current mainnet reading"}</h2>
          {"refused" in result && !loading && <>
            <p role="status">{result.refused}{error && ` The service said: “${error}”`}</p>
            <p><button onClick={refresh}>Ask again</button></p>
          </>}
          {quote && problems.length > 0 && <p>The plan needs a block size, a floor, a slice cap and a deadline it can read.</p>}
        </div>}
      {error && quote && <p className="error" role="status">The last refresh failed: “{error}” Showing the reading from {clock(quote.asOf)}.</p>}
    </aside>
  </div>;
}

function Result({ plan, quote, now }: { plan: Plan; quote: Snapshot; now: number }) {
  const { symbol, decimals, values, dump, slice } = plan;
  const tokens = (qty: bigint) => `${formatUnits(qty, decimals, decimals)} ${symbol}`;
  const px = (price: bigint) => formatPx(price, decimals);
  const mark = (binding: typeof slice.binds) => slice.binds === binding && <span className="tag">{slice.allowed ? "Sets the size" : "Stops it"}</span>;
  return <>
    <div className="ink">
      <DepthChart depth={quote} qty={values.qtyTotal} decimals={decimals} />
      <p>Selling {tokens(values.qtyTotal)} at once would return about {usd(dump.usdc)} now, an average of {px(dump.px)} per {symbol}. {DUMP_NOTE}</p>
    </div>

    <section className="slice-check" aria-label="Auction reserve">
      <div className="row"><h3 className="grow">Auction reserve</h3><span className="chip">{px(plan.reservePx)} per {symbol}</span></div>
      <p>{plan.reserveFrom === "dump"
        ? `The agent’s auction would open with the estimate for selling the block at once as its reserve. That is above your floor of ${px(values.minPx)}, and the program takes the higher of the two.`
        : `The agent’s auction would open with your floor as its reserve. The estimate for selling the block at once, ${px(dump.px)}, is lower, and the program takes the higher of the two.`}</p>
    </section>

    <section className="slice-check" aria-label="First slice">
      <div className="row"><h3 className="grow">First slice</h3><span className={`chip ${slice.allowed ? "done" : "stopped"}`}>{slice.allowed ? "Allowed on this reading" : slice.binds === "disabled" ? "Auction only" : "The rules would wait"}</span></div>
      <p>{sliceVerdict(plan)}</p>
      <dl className="terms">
        <div><dt>Your cap {mark("cap")}{mark("disabled")}</dt><dd>{tokens(slice.cap)}</dd></div>
        <div><dt>A tenth of net buying, 5 min {mark("flow")}</dt><dd>{tokens(slice.tenthOfFlow)}</dd></div>
        <div><dt>Impact, limit 50 bps {mark("impact")}</dt><dd>{slice.qty ? `${slice.impactBps} bps modelled` : "–"}</dd></div>
        <div><dt>Slice price, floor {px(values.minPx)} {mark("floor")}</dt><dd>{slice.px === null ? "–" : `${px(slice.px)} modelled`}</dd></div>
      </dl>
      {slice.allowed && slice.out !== null && <p>The modelled pools would pay about {usd(slice.out)} for it: an estimate on the same reading.</p>}
    </section>

    <section className="slice-check" aria-label="The remainder">
      <div className="row"><h3 className="grow">The remainder</h3>{plan.pace && <span className={`chip ${plan.pace.fits ? "done" : "stopped"}`}>{plan.pace.fits ? "Fits the deadline" : "Cannot finish in time"}</span>}</div>
      <p>{paceVerdict(plan, now)}</p>
      {plan.pace && <p>{PACE_NOTE}</p>}
    </section>
    <p className="muted">Every figure in this plan is worked out from the CoinGecko reading of {clock(plan.asOf)}.</p>
    <Attribution />
  </>;
}
