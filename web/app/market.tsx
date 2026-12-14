"use client";

import { useState } from "react";
import Link from "next/link";
import { TOKENS, isMarketSymbol, type MarketSymbol } from "../../worker/src/coingecko.ts";
import { inspectSlice } from "../../worker/src/watch.ts";
import { useNow, useReference } from "../features/use-broker.ts";
import { formatPx, formatQuote, formatUsdc, formatUnits, slicePace, type FormValues, type Pool } from "../features/model.ts";
import { readQuote } from "../features/plan.ts";
import { Attribution } from "./attribution.tsx";
import { DepthChart } from "./depth-chart.tsx";

const reasons = {
  disabled: "Auction only",
  flow: "No net buying in the last five minutes: the agent waits",
  impact: "Wait · impact exceeds 50 bps",
  floor: "Wait · the pool pays less than your floor",
  eligible: "Passes the slice rules",
};

/** The agent's slice rules run on the pool measurement the estimate above uses. Nothing is sent. */
export function SliceCheck({ pool, symbol, values, now }: { pool: Pool; symbol: string; values: FormValues; now: number }) {
  const { qtyTotal, maxSliceQty, minGap, minPx, expiry } = values;
  const check = inspectSlice(qtyTotal, maxSliceQty, pool.flow, pool.depth, minPx);
  const { seconds } = slicePace(qtyTotal, maxSliceQty, minGap);
  const tight = !!maxSliceQty && BigInt(now) + seconds >= expiry;
  const tokens = (qty: bigint) => `${formatUnits(qty, pool.decimals, pool.decimals)} ${symbol}`;
  return <section className="slice-check" aria-label="Slice preflight" aria-live="polite">
    <div className="row"><h3>Next slice</h3><span className="chip">{reasons[check.reason]}</span></div>
    <p>{tokens(check.qty)} · {check.impact} bps modeled impact
      {check.out !== null && ` · ${formatQuote(check.out)} estimated`}</p>
    {tight && <p className="error">Even at the maximum size, slices alone cannot finish before expiry after a five-minute auction.</p>}
    {!!maxSliceQty && <p>A slice is a tenth of net buying, up to your cap: reaching the cap takes {tokens(maxSliceQty * 10n)} of net buying in five minutes. This check runs before the auction and never submits a swap.</p>}
  </section>;
}

/**
 * The planner's panel on the overview: the live mainnet reading for JUP and
 * PRCL from CoinGecko, what selling an order at once would return, and the
 * way into `/plan`. Broker's devnet sales never read it.
 */
export function Reference() {
  const [symbol, setSymbol] = useState<MarketSymbol>("JUP");
  const [size, setSize] = useState(1000);
  const now = useNow();
  const { data, error, loading, refresh } = useReference(symbol);
  const read = error ? null : readQuote(data, symbol, now);
  const quote = read && typeof read !== "string" ? read : null;
  const token = TOKENS[symbol];
  const label = `${size.toLocaleString("en-US")} ${token.symbol}`;
  const fetched = quote && new Date(quote.asOf * 1000);
  const net = quote && Math.abs(quote.netBuyUsd).toLocaleString("en-US", { style: "currency", currency: "USD" });
  return <section className="band reference" aria-labelledby="reference">
    <div className="row">
      <h2 className="grow" id="reference">Plan a sale on mainnet data</h2>
      <select aria-label="Mainnet token" className="market-picker" value={symbol} onChange={(event) => { if (isMarketSymbol(event.target.value)) setSymbol(event.target.value); }}>
        {Object.values(TOKENS).map((option) => <option key={option.mint} value={option.symbol}>{option.symbol}</option>)}
      </select>
    </div>
    <p className="muted">Mainnet data from CoinGecko. Not used for execution. The planner runs the agent’s rules on these live numbers: the reserve the auction would open with, the first slice the rules would allow and how long the rest would take. It is a plan only: every sale on this site runs on devnet with test tokens.</p>
    <div className="calculator">
      <div className="quantity">
        <label htmlFor="size">Order size</label>
        <strong>{label}</strong>
        <input id="size" type="range" min={50} max={5000} step={50} value={size} aria-valuetext={label}
          style={{ backgroundSize: `${(size - 50) * 100 / 4950}% 3px, 100% 3px` }}
          onChange={(event) => setSize(Number(event.target.value))} />
        <div className="range"><span>50</span><span>5,000 {token.symbol}</span></div>
      </div>
      {quote ? <DepthChart depth={quote} qty={BigInt(size) * 10n ** BigInt(quote.decimals)} decimals={quote.decimals} />
        : <div className="market-state" role="status">
          {loading ? `Reading mainnet ${symbol}/USDC reserves…` : <>Mainnet {symbol} data is unavailable or older than three minutes. <button onClick={refresh}>Retry</button></>}
        </div>}
    </div>
    <p><Link className="button primary" href={`/plan?symbol=${symbol}&size=${size}`}>Open the planner with {label}</Link></p>
    {quote && fetched && <div className="market-stats">
      <div className="row">
        <strong>{quote.symbol}/USDC on mainnet · {formatPx(BigInt(quote.midPx), quote.decimals)}</strong>
        <span className="grow">{formatUsdc(BigInt(quote.rUsdc))} on the pools’ dollar side · {quote.netBuyUsd < 0 ? `${net} net selling` : `${net} net buying`} in 5 min</span>
        <time dateTime={fetched.toISOString()}>Read {fetched.toLocaleTimeString("en-GB", { timeZone: "UTC" })} UTC</time>
      </div>
      <p>{quote.pools.map((pool, at) => <span key={pool.address}>{at > 0 && " / "}<a href={`https://www.geckoterminal.com/solana/pools/${pool.address}`} target="_blank" rel="noreferrer">{pool.dex || "Pool"} {at + 1}</a></span>)} · constant-product estimate · {quote.feeBps} bps model fee (30 if unreported). Concentrated liquidity could return more.</p>
    </div>}
    <Attribution />
  </section>;
}
