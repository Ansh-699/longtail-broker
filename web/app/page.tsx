"use client";

import Link from "next/link";
import { useState } from "react";
import type { MandateRow } from "../features/chain.ts";
import { useMandates, useNow, useReport, useToken } from "../features/use-broker.ts";
import { TOKENS, type MarketSymbol } from "../../worker/src/coingecko.ts";
import { Watch, MarketPicker, MarketStats, MarketUnavailable } from "./market.tsx";
import { useMarket, usePractice } from "../features/use-practice.ts";
import { countdown, formatUsdc, formatUnits, saleProgress, statusChip } from "../features/model.ts";
import { DEPTH, LIVE, PRACTICE, TOKEN } from "../features/rehearsal.ts";
import { Attribution } from "./attribution.tsx";
import { BlockStack } from "./block-stack.tsx";
import { DepthChart } from "./depth-chart.tsx";
import { useSession } from "./providers.tsx";

function Sale({ row: { address, mandate }, now }: { row: MandateRow; now: number }) {
  const chip = statusChip(mandate, now);
  const { data: report } = useReport(address);
  const { data: token } = useToken(mandate.mint);
  const { bar, sold } = saleProgress(mandate, report);
  return (
    <Link href={`/m/${address}`} className="mandate">
      <div className="row">
        <strong>{token?.symbol ?? "Token"}</strong>
        <span className="mono grow">{mandate.mint}</span>
        <span className={`chip ${chip.tone}`}>{chip.label}</span>
      </div>
      <div className="bar" role="img" aria-label={`${sold}, ${bar.remaining}% remaining`}>
        <div className="auction" style={{ width: `${bar.auction}%` }} />
        <div className="slices" style={{ width: `${bar.slices}%` }} />
      </div>
      <div className="row muted">
        <span className="grow">{sold} · Remaining {bar.remaining}%</span>
        <span>{formatUsdc(mandate.proceeds)} received</span>
        {chip.tone !== "done" && chip.tone !== "stopped" && <span>Expires in {countdown(mandate.expiry, now)}</span>}
      </div>
    </Link>
  );
}

function Planner({ loginLabel, login }: { loginLabel: string | null; login: () => void }) {
  const [size, setSize] = useState(1000);
  const [symbol, setSymbol] = useState<MarketSymbol>("JUP");
  const token = LIVE ? TOKENS[symbol] : TOKEN;
  const { state, plan } = usePractice();
  const saved = plan?.quote ?? TOKEN;
  const sample = process.env.NEXT_PUBLIC_SAMPLE_MANDATE;
  const market = useMarket(symbol);
  const depth = LIVE ? market.quote : DEPTH;
  const label = `${size.toLocaleString("en-US")} ${token.symbol}`;
  return <>
    <div className="planner">
      <section className="intro">
        <div className="eyebrow"><span aria-hidden="true" />Block sales on Solana</div>
        <h1>Sell a block.<br />Set the pace<span>.</span></h1>
        <p>{LIVE ? `Set a floor for ${token.symbol} and simulate a sealed auction. See how much you could sell in slices using current Solana pool data.` : "Set a price floor and a deadline. Broker runs a sealed auction, then sells the rest in small slices as buyers arrive."}</p>
        <div className="row actions">
          <Link href={PRACTICE ? `/new?quantity=${size}${LIVE && symbol !== "JUP" ? "&symbol=" + symbol : ""}` : "/new"} className="button primary">
            {PRACTICE ? "Simulate a sale" : "Preview a sale"}
            <svg aria-hidden="true" width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.8">
              <path d="M2 10H18M11 3L18 10L11 17" />
            </svg>
          </Link>
          {loginLabel && <button onClick={login}>{loginLabel}</button>}
          {PRACTICE && sample && <Link className="action" href={`/m/${sample}`}>View sample mandate</Link>}
        </div>
      </section>
      <BlockStack size={size} symbol={token.symbol} />
    </div>
    {state && <Link href="/m/practice" className="row ledger-entry">
      <span className="chip">{state.phase}</span>
      <div className="grow"><strong>Your simulation</strong><div className="muted">{formatUnits(state.sold, saved.decimals)} of {formatUnits(state.terms.qtyTotal, saved.decimals)} {saved.symbol} sold</div></div>
      <span className="action">Resume simulation</span>
    </Link>}
    <section className="simulator" aria-label="Immediate sale calculator">
      <div className="quantity">
        <div className="row">
          <label className="grow" htmlFor="size">Order size</label>
          {LIVE && <MarketPicker symbol={symbol} onChange={setSymbol} />}
        </div>
        <strong>{label}</strong>
        <input id="size" type="range" min={50} max={5000} step={50} value={size} aria-valuetext={label}
          style={{ backgroundSize: `${(size - 50) * 100 / 4950}% 3px, 100% 3px` }}
          onChange={e => setSize(Number(e.target.value))} />
        <div className="range"><span>50</span><span>5,000 {token.symbol}</span></div>
      </div>
      {depth ? <DepthChart depth={depth} qty={BigInt(size) * 10n ** BigInt(token.decimals)} decimals={token.decimals} />
        : <MarketUnavailable {...market} />}
    </section>
    {LIVE ? market.quote && <>
      <MarketStats quote={market.quote} />
      <p className="footnote">Constant-product estimate. Concentrated liquidity could return more. No orders are submitted.</p>
    </> : <p className="footnote">Synthetic pool of 10,000 FIXT and 11,800 USDC with a 0.30% fee. Concentrated liquidity could return more.</p>}
    {LIVE && <Watch symbol={symbol} />}
    {!PRACTICE && sample && <Link className="action" href={`/m/${sample}`}>View sample mandate</Link>}
  </>;
}

export default function Home() {
  const { authenticated, owner, login, loginLabel } = useSession();
  const { data: mandates, error, loading } = useMandates(owner);
  const now = useNow();
  if (!authenticated) return <Planner loginLabel={loginLabel} login={login} />;
  return (
    <>
      <div className="row heading">
        <h1 className="grow">Your mandates</h1>
        <Link className="button primary" href="/new">New mandate</Link>
      </div>
      {error && <p className="error">{error}</p>}
      {loading && !mandates && <p className="muted">Reading the chain…</p>}
      {mandates?.length === 0 && <p>No mandates yet. Choose New mandate to price your first sale.</p>}
      {mandates?.map((row) => <Sale key={row.address} row={row} now={now} />)}
      {mandates?.length ? <Attribution /> : null}
    </>
  );
}
