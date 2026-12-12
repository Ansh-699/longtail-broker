"use client";

import Link from "next/link";
import { useState } from "react";
import type { MandateRow } from "../features/chain.ts";
import { useMandates, useNow, useReport, useToken } from "../features/use-broker.ts";
import { usePractice } from "../features/use-practice.ts";
import { countdown, formatUsdc, formatUnits, saleProgress, statusChip } from "../features/model.ts";
import { DEPTH, PRACTICE } from "../features/rehearsal.ts";
import { Attribution } from "./attribution.tsx";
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
  const { state } = usePractice();
  const sample = process.env.NEXT_PUBLIC_SAMPLE_MANDATE;
  return <>
    <div className="planner">
      <section>
        <h1>Sell a block on your terms</h1>
        <p>Choose a price floor and deadline. Broker auctions the block first, then sells smaller amounts as buyers enter the market.</p>
        <div className="row">
          <label htmlFor="size" className="grow">Try a sample order</label>
          <strong>{size.toLocaleString("en-US")} FIXT</strong>
        </div>
        <input id="size" type="range" min={50} max={5000} step={50} value={size} onChange={e => setSize(Number(e.target.value))} />
        <div className="row">
          <Link href={PRACTICE ? `/new?quantity=${size}` : "/new"} className="button primary">{PRACTICE ? "Simulate a sale" : "Preview a sale"}</Link>
          {loginLabel && <button onClick={login}>{loginLabel}</button>}
        </div>
      </section>
      <aside className="ink">
        <DepthChart depth={DEPTH} qty={BigInt(size) * 1_000_000_000n} decimals={9} />
        <p>Synthetic pool of 10,000 FIXT and 11,800 USDC with a 0.30% fee. Concentrated liquidity could return more.</p>
      </aside>
    </div>
    {(sample || state) && <section className="ledger">
      <h2>Example mandates</h2>
      {state && <Link href="/m/practice" className="row ledger-entry">
        <div className="grow"><strong>Your simulation</strong><div className="muted">{state.phase}</div></div>
        <span>{formatUnits(state.sold, 9)} of {formatUnits(state.terms.qtyTotal, 9)} FIXT sold</span>
        <span className="action">Resume simulation</span>
      </Link>}
      {sample && <Link href={`/m/${sample}`} className="row ledger-entry">
        <div className="grow"><strong>Block auction and slice</strong><div className="muted">Sample execution report</div></div>
        <span className="action">View sample mandate</span>
      </Link>}
    </section>}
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
