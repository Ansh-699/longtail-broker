"use client";

import Link from "next/link";
import { useState } from "react";
import { useParams } from "next/navigation";
import { address, isAddress } from "@solana/kit";
import { ListingStatus, MandateStatus } from "../../../../clients/broker/src/index.ts";
import { CONFIG, cancelInstructions, closeInstructions } from "../../../features/chain.ts";
import { biddingNote, countdown, decisionTitle, explorerTx, formatPx, formatUnits, formatUsdc, saleProgress, statusChip, type Decision, type Report } from "../../../features/model.ts";
import { MarketStats } from "../../market.tsx";
import { LIVE, MAX_STEPS, PRACTICE, TOKEN, rehearse, scenarios, type Market, type Step } from "../../../features/rehearsal.ts";
import { useAction, useDecisions, useMandate, useNow, useReport, useToken } from "../../../features/use-broker.ts";
import { savePractice, usePractice } from "../../../features/use-practice.ts";
import { Attribution } from "../../attribution.tsx";
import { useSession } from "../../providers.tsx";

export default function MandatePage() {
  const { id } = useParams<{ id: string }>();
  if (id === "practice" && PRACTICE) return <PracticeView />;
  if (!isAddress(id)) return <p className="error">That is not a mandate address.</p>;
  return <MandateView id={id} />;
}

function Position({ id, symbol, status, total, soldQty, proceeds, decimals, report }: {
  id: string; symbol: string; status: string; total: bigint; soldQty: bigint; proceeds: bigint; decimals: number | null; report: Report | null;
}) {
  const { bar, sold } = saleProgress({ qtyTotal: total, qtySold: soldQty }, report);
  const tokens = (n: bigint) => decimals === null ? "…" : formatUnits(n, decimals, decimals);
  return <>
    <div className="row heading">
      <h1>{symbol}</h1>
      <span className="chip">{status}</span>
      <div className="grow" />
      <Link className="button" href={`/m/${id}/report`}>Report</Link>
    </div>
    <div className="position">
      <div className="row">
        <div className="grow"><strong>{tokens(soldQty)}</strong> of {tokens(total)} tokens sold</div>
        <div><strong>{formatUsdc(proceeds)}</strong> in USDC</div>
      </div>
      <div className="bar" role="img" aria-label={`${sold}, ${bar.remaining}% remaining`}>
        <div className="auction" style={{ width: `${bar.auction}%` }} />
        <div className="slices" style={{ width: `${bar.slices}%` }} />
      </div>
      <div className="row muted"><span className="grow">{sold}</span><span>Remaining {bar.remaining}%</span></div>
    </div>
  </>;
}

function History({ decisions, error }: { decisions: Decision[] | null; error?: string | null }) {
  return <section>
    <h2>Agent decisions</h2>
    {error && <p className="error">{error}</p>}
    {!decisions && !error && <p className="muted">Asking the agent…</p>}
    {decisions?.length === 0 && <p className="muted">The agent checks this mandate every 15 seconds.</p>}
    <ol className="events">
      {[...(decisions ?? [])].reverse().map((d) => (
        <li key={d.id}>
          <div className="row">
            <strong className="grow">{decisionTitle(d.kind)}</strong>
            <time className="muted">{new Date(d.ts * 1000).toLocaleString()}</time>
          </div>
          <p>{d.text}</p>
          <p className="muted">{d.rule}</p>
          <details>
            <summary>Inputs and outcome</summary>
            <pre className="mono">{JSON.stringify({ inputs: d.inputs, outcome: d.output }, null, 2)}</pre>
          </details>
          {d.tx_sig && !PRACTICE && <a href={explorerTx(d.tx_sig, CONFIG.cluster)}>Transaction {d.tx_sig.slice(0, 12)}…</a>}
        </li>
      ))}
    </ol>
    {!PRACTICE && <><p className="muted">Market inputs expire after 24 hours.</p><Attribution /></>}
  </section>;
}

function PracticeView() {
  const { plan, setPlan, state } = usePractice();
  const [market, setMarket] = useState<Market>(LIVE ? "observed" : "normal");
  const [problem, setProblem] = useState(false);
  if (plan === undefined) return <p>Loading your simulation…</p>;
  if (!plan || !state) return <p>This tab has no simulation. <Link href="/new">Start one</Link></p>;
  const { terms, phase, round, sold, proceeds, decisions, report, now, duration } = state;
  const active = phase === "Auction" || phase === "Slicing";
  const token = plan.quote ?? TOKEN;
  const markets = scenarios(plan.quote, terms.qtyTotal);
  const capped = plan.steps.length >= MAX_STEPS;
  function next(step: Step | "run") {
    if (!plan) return;
    const steps = step === "run" ? rehearse(plan, market).replay : [...plan.steps, step];
    const updated = { ...plan, steps };
    if (savePractice(updated)) setPlan(updated);
    else setProblem(true);
  }
  return <>
    <Position id="practice" symbol={token.symbol} status={phase} total={terms.qtyTotal} soldQty={sold} proceeds={proceeds} decimals={token.decimals} report={report} />
    {plan.quote && <MarketStats quote={plan.quote} frozen />}
    <div className="columns history">
      <aside>
        <div className="ticket">
          <h2>{phase === "Auction" ? `Auction ${round} of 3` : phase === "Slicing" ? "Next market sale" : phase === "Closed" ? "Simulated payout" : "Remaining balance"}</h2>
          {active ? <>
            <p>{phase === "Auction" ? `Bids stay hidden until the simulation advances ${duration / 60} minutes to clearing.` : "Each step advances to the next check after your minimum gap."}</p>
            <label htmlFor="market">Simulated market at the next step</label>
            <select id="market" value={market} onChange={e => setMarket(e.target.value as Market)}>
              {Object.entries(markets).filter(([key]) => LIVE || key !== "observed").map(([key, { title }]) => <option key={key} value={key}>{title}</option>)}
            </select>
            <p className="muted">{formatPx(markets[market].mid, token.decimals)} per {token.symbol} with {formatUnits(markets[market].flow, token.decimals)} {token.symbol} in positive net buying over five minutes.</p>
            {capped ? <p>Simulation limit reached. End the sale to see your payout.</p>
              : <button className="primary wide" onClick={() => next(market)}>{phase === "Auction" ? "Clear auction" : "Check next slice"}</button>}
            {!capped && <button className="wide" onClick={() => next("run")}>Run until sold or paused</button>}
            <div className="row">
              <button className="plain danger" onClick={() => next("cancel")}>Cancel sale</button>
              <button className="plain" onClick={() => next("expire")}>Skip to expiry</button>
            </div>
          </> : <>
            <p>{formatUnits(terms.qtyTotal - sold, token.decimals, token.decimals)} {token.symbol} and {formatUsdc(proceeds)} in USDC {phase === "Closed" ? "returned to the simulated owner." : "ready to collect."}</p>
            {phase === "Closed"
              ? <Link className="button primary wide" href={plan.quote ? `/new?symbol=${token.symbol}` : "/new"}>New simulation</Link>
              : <button className="primary wide" onClick={() => next("close")}>Close and pay out</button>}
          </>}
          <dl className="terms">
            <div><dt>Floor price</dt><dd>{formatPx(terms.minPx, token.decimals)}</dd></div>
            <div><dt>Max slice</dt><dd>{formatUnits(terms.maxSliceQty, token.decimals, token.decimals)} {token.symbol}</dd></div>
            {active && <div><dt>Time left</dt><dd>{countdown(terms.expiry, now)}</dd></div>}
          </dl>
          {problem && <p role="alert" className="error">Could not save to this tab. Enable session storage to continue.</p>}
          <p className="muted" role="status">{decisions.at(-1)?.text}</p>
        </div>
        <p className="muted">{LIVE ? "Bids and fills are simulated. Each check reuses the opening reserves unless you change the scenario." : "A local simulation with invented prices and buyers."} No tokens move.</p>
      </aside>
      <History decisions={decisions} />
    </div>
  </>;
}

function MandateView({ id }: { id: string }) {
  const key = address(id);
  const { owner, wallet } = useSession();
  const { data: view, error, refresh } = useMandate(key);
  const { data: decisions, error: decisionsError } = useDecisions(id);
  const { data: report } = useReport(id);
  const now = useNow();
  const action = useAction(wallet, refresh);
  const { data: token } = useToken(view?.mandate.mint ?? null);

  if (error && !view) return <p className="error">{error}</p>;
  if (!view) return <p className="muted">Reading the chain…</p>;
  const { mandate, listing } = view;
  const decimals = token?.decimals ?? null;
  const chip = statusChip(mandate, now);
  const tokens = (atoms: bigint) => decimals === null ? "…" : formatUnits(atoms, decimals, decimals);
  const price = (px: bigint) => decimals === null ? "…" : formatPx(px, decimals);
  const isOwner = owner === mandate.owner;
  const expired = BigInt(now) >= mandate.expiry;
  const closed = mandate.status === MandateStatus.Closed;
  const auctionLive = mandate.status === MandateStatus.Listed && listing?.status === ListingStatus.Open;

  return (
    <>
      <Position id={id} symbol={token?.symbol ?? "Mandate"} status={chip.label} total={mandate.qtyTotal} soldQty={mandate.qtySold} proceeds={mandate.proceeds} decimals={decimals} report={report} />
      {error && <p className="error">Refresh failed. Showing the last known balances.</p>}
      <div className="columns history">
        <aside>
          {auctionLive && listing && <div className="ink">
            <h2>Auction in progress</h2>
            <p>{tokens(listing.blockQty)} tokens on offer. Bids close in <strong>{countdown(listing.deadline, now)}</strong>.</p>
            {listing.revealUntil > listing.deadline && <p>Reveal ends in {countdown(listing.revealUntil, now)}.</p>}
            <p>{biddingNote(listing)}</p>
          </div>}
          {listing && listing.status !== ListingStatus.Open && <div className="ink">
            <h2>Auction result</h2>
            {listing.clearQty ? <>
              <strong className="big">{tokens(listing.clearQty)} at {price(listing.clearPx)}</strong>
              <p>Winning wallet</p><div className="mono">{listing.winner}</div>
            </> : <p>No qualifying bid.</p>}
          </div>}
          <dl className="terms">
            <div><dt>Floor price</dt><dd>{price(mandate.minPx)}</dd></div>
            <div><dt>Max slice</dt><dd>{tokens(mandate.maxSliceQty)} tokens</dd></div>
            <div><dt>Minimum gap</dt><dd>{mandate.minGap} seconds</dd></div>
            <div><dt>Deadline</dt><dd>{closed ? "Paid out" : expired ? "Expired" : countdown(mandate.expiry, now)}</dd></div>
          </dl>
          <span className="muted">Token mint</span>
          <p className="mono">{mandate.mint}</p>
          <div className="row">
            {isOwner && !closed && mandate.status !== MandateStatus.Cancelled && (
              <button className="danger" disabled={action.busy || !!error} onClick={() => action.run(() => cancelInstructions(mandate.owner, key))}>
                Cancel the mandate
              </button>
            )}
            {!closed && (isOwner || expired) && mandate.live === 0 && owner && (
              <button disabled={action.busy || !!error} onClick={() => action.run(() => closeInstructions(owner, key, mandate))}>Close and pay out</button>
            )}
          </div>
          {mandate.live !== 0 && !closed && <p className="muted">A block is in auction. You can close the mandate once the block returns to the vault.</p>}
          {action.error && <p className="error">{action.error}</p>}
          {action.signature && <p className="muted">Sent <a href={explorerTx(action.signature, CONFIG.cluster)}>{action.signature.slice(0, 12)}…</a></p>}
        </aside>
        <History decisions={decisions} error={decisionsError} />
      </div>
    </>
  );
}
