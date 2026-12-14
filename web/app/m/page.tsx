"use client";

import { Suspense } from "react";
import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { address, isAddress } from "@solana/kit";
import { ListingStatus, MAX_BIDS, MandateStatus } from "../../../clients/broker/src/index.ts";
import { CONFIG, cancelInstructions, closeInstructions } from "../../features/chain.ts";
import { BOOK_NOTE, RECORD_NOTE, biddingNote, chainCorrection, countdown, decisionText, decisionTitle, explorerTx, failureCause, formatQuote, formatQuotePx, formatUnits, mandateActions, saleProgress, statusChip, tick, utc, type Decision, type Report } from "../../features/model.ts";
import { useAction, useAgentStatus, useDecisions, useMandate, useMarkets, useNow, useReport } from "../../features/use-broker.ts";
import { useSession } from "../providers.tsx";

/** `/m?id=<mandate address>`: one static page for every mandate. */
export default function MandatePage() {
  return <Suspense fallback={<p className="muted" role="status">Opening the mandate…</p>}><Opened /></Suspense>;
}

function Opened() {
  const id = useSearchParams().get("id");
  if (!id) return <p>No mandate was named. <Link href="/">Back to the overview</Link></p>;
  if (!isAddress(id)) return <p className="error">That is not a mandate address.</p>;
  return <MandateView id={id} />;
}

/** The agent's log for the mandate. Its sentences are written by fixed rules, and each says so. */
function History({ decisions, error, token, fills }: { decisions: Decision[] | null; error?: string | null; token: { decimals: number; symbol: string } | null; fills?: Report["fills"] }) {
  return <section>
    <h2>Agent decisions</h2>
    {error && <p className="error" role="status">{error}{decisions ? " Showing the last answer." : " The agent’s log cannot be shown; everything above is read from Solana."}</p>}
    {!decisions && !error && <p className="muted">Asking the agent…</p>}
    {decisions?.length === 0 && <p className="muted">The agent has logged nothing for this mandate yet.</p>}
    <ol className="events">
      {[...(decisions ?? [])].reverse().map((d) => (
        <li key={d.id}>
          <div className="row">
            <strong className="grow">{decisionTitle(d.kind)}</strong>
            <time className="muted" dateTime={new Date(d.ts * 1000).toISOString()}>{utc(d.ts)}</time>
          </div>
          <p><span className="tag">Rule text</span> {decisionText(d.text, token)}</p>
          {/* The agent's sentence opens with its rule: the rule is repeated only when it does not. */}
          {!d.text.startsWith(d.rule) && <p className="muted">{d.rule}</p>}
          {failureCause(d, true) && <p className="muted">{failureCause(d, true)}</p>}
          {chainCorrection(d, fills) && <p className="risk">{chainCorrection(d, fills)}</p>}
          <details>
            <summary>Inputs and outcome</summary>
            <pre className="mono">{JSON.stringify({ inputs: d.inputs, outcome: d.output }, null, 2)}</pre>
          </details>
          {d.tx_sig && <a href={explorerTx(d.tx_sig, CONFIG.cluster)} target="_blank" rel="noreferrer">Transaction {d.tx_sig.slice(0, 12)}…</a>}
        </li>
      ))}
    </ol>
    {!!decisions?.length && <p className="muted">The agent keeps a decision’s inputs for 24 hours. {RECORD_NOTE}</p>}
  </section>;
}

function MandateView({ id }: { id: string }) {
  const key = address(id);
  const { owner, wallet } = useSession();
  const { data: view, error, refresh } = useMandate(key);
  const { data: decisions, error: decisionsError } = useDecisions(id);
  const { data: report } = useReport(id);
  const { data: markets } = useMarkets();
  const { data: agent } = useAgentStatus();
  const now = useNow();
  const action = useAction(wallet, refresh);

  if (error && !view) return <p className="error" role="alert">{error}</p>;
  if (!view) return <p className="muted" role="status">Reading Solana devnet…</p>;
  const { mandate, listing, book } = view;
  const market = markets?.find((candidate) => candidate.mint === mandate.mint);
  const decimals = market?.decimals ?? null;
  const symbol = market?.symbol ?? "tokens";
  const chip = statusChip(mandate, now);
  const tokens = (atoms: bigint) => decimals === null ? "…" : `${formatUnits(atoms, decimals, decimals)} ${symbol}`;
  const price = (px: bigint) => decimals === null ? "…" : formatQuotePx(px, decimals);
  const expired = BigInt(now) >= mandate.expiry;
  const closed = mandate.status === MandateStatus.Closed;
  const token = decimals === null ? null : { decimals, symbol };
  const actions = mandateActions(mandate, owner, now, token);
  const auctionLive = mandate.status === MandateStatus.Listed && listing?.status === ListingStatus.Open;
  const { bar, sold } = saleProgress(mandate, report);
  const working = chip.tone === "idle" || chip.tone === "live";
  const silent = working && agent && !tick(agent.last_tick_at, now).live ? tick(agent.last_tick_at, now).text : null;

  return (
    <>
      <div className="row heading">
        <h1>{market?.symbol ?? "Mandate"}</h1>
        <span className={`chip ${chip.tone}`}>{chip.label}</span>
        <div className="grow" />
        <Link className="button" href={`/m/report?id=${id}`}>Report</Link>
      </div>
      <div className="position">
        <div className="row">
          <div className="grow"><strong>{decimals === null ? "…" : formatUnits(mandate.qtySold, decimals, decimals)}</strong> of {tokens(mandate.qtyTotal)} sold</div>
          <div><strong>{formatQuote(mandate.proceeds, 6)}</strong> received</div>
        </div>
        <div className="bar" role="img" aria-label={`${sold}, ${bar.remaining}% remaining`}>
          <div className="auction" style={{ width: `${bar.auction}%` }} />
          <div className="slices" style={{ width: `${bar.slices}%` }} />
        </div>
        <div className="row muted"><span className="grow">{sold}</span><span>Remaining {bar.remaining}%</span></div>
      </div>
      {error && <p className="error" role="status">{error} Showing the last balances read.</p>}
      {mandate.agent !== CONFIG.agent && <p className="risk">This mandate names agent <span className="mono">{mandate.agent}</span>, not the hosted one. The hosted agent does not work it.</p>}
      {silent && <p className="error" role="status">{silent}. Nothing happens to this mandate until it does. You can still cancel and close.</p>}
      {markets && !market && <p className="risk">This token is not one of the agent’s devnet markets, so amounts are not shown in whole tokens.</p>}
      <div className="columns history">
        <aside>
          {auctionLive && listing && <div className="ink">
            <h2>Auction in progress</h2>
            <p>{tokens(listing.blockQty)} on offer. {BigInt(now) < listing.deadline
              ? <>Bids close in <strong>{countdown(listing.deadline, now)}</strong>.</>
              : BigInt(now) < listing.revealUntil ? <>Bids are closed. Reveals end in <strong>{countdown(listing.revealUntil, now)}</strong>.</>
              : "Bids and reveals are closed. The agent clears it on its next tick."}</p>
            {book && <p>{book.entries.length} of {MAX_BIDS} bids placed{book.reservePx > 0n && <>. Reserve {price(book.reservePx)} per token</>}.</p>}
            <p>{biddingNote(listing)}</p>
            <p>{BOOK_NOTE}</p>
            <p>This site has no bid form yet. Bids are placed with the program’s client.</p>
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
            <div><dt>Max slice</dt><dd>{tokens(mandate.maxSliceQty)}</dd></div>
            <div><dt>Minimum gap</dt><dd>{mandate.minGap} seconds</dd></div>
            <div><dt>Deadline</dt><dd>{closed ? utc(Number(mandate.expiry)) : expired ? "Expired" : countdown(mandate.expiry, now)}</dd></div>
          </dl>
          <span className="muted">Token mint</span>
          <p className="mono">{mandate.mint}</p>
          <div className="row">
            {actions.cancel && (
              <button className="danger" disabled={action.busy || !!error} onClick={() => action.run(() => cancelInstructions(mandate.owner, key))}>
                Cancel the mandate
              </button>
            )}
            {actions.close && owner && (
              <button disabled={action.busy || !!error} onClick={() => action.run(() => closeInstructions(owner, key, mandate))}>Close and pay out</button>
            )}
          </div>
          {actions.notes.map((note) => <p className="muted" key={note}>{note}</p>)}
          {action.error && <p className="error" role="alert">{action.error}</p>}
          {action.signature && <p className="muted">Sent <a href={explorerTx(action.signature, CONFIG.cluster)} target="_blank" rel="noreferrer">{action.signature.slice(0, 12)}…</a></p>}
        </aside>
        <History decisions={decisions} error={decisionsError} token={token} fills={report?.fills} />
      </div>
    </>
  );
}
