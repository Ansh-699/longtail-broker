"use client";

import Link from "next/link";
import { useParams } from "next/navigation";
import { address, isAddress } from "@solana/kit";
import { ListingStatus, MandateStatus } from "../../../../clients/broker/src/index.ts";
import { CONFIG, cancelInstructions, closeInstructions } from "../../../features/chain.ts";
import { countdown, decisionTitle, explorerTx, formatPx, formatUnits, formatUsdc, progress, statusChip } from "../../../features/model.ts";
import { useAction, useDecisions, useMandate, useNow, useReport, useToken } from "../../../features/use-broker.ts";
import { useSession } from "../../providers.tsx";

/** One mandate: where it stands, the live auction as a countdown only, and every decision the agent took. */
export default function MandatePage() {
  const { id } = useParams<{ id: string }>();
  if (!isAddress(id)) return <p className="error">That is not a mandate address.</p>;
  return <MandateView id={id} />;
}

function MandateView({ id }: { id: string }) {
  const key = address(id);
  const { owner, wallet } = useSession();
  const { data: view, error, refresh } = useMandate(key);
  const { data: decisions } = useDecisions(id);
  const { data: report } = useReport(id);
  const now = useNow();
  const action = useAction(wallet, refresh);
  const { data: token } = useToken(view?.mandate.mint ?? null);

  if (error && !view) return <p className="error">{error}</p>;
  if (!view) return <p className="muted">Reading the chain…</p>;
  const { mandate, listing } = view;
  const decimals = token?.decimals ?? null;
  const chip = statusChip(mandate, now);
  const bar = progress(mandate.qtyTotal, mandate.qtySold, report ? BigInt(report.sold_in_auction) : null);
  const tokens = (atoms: bigint) => (decimals === null ? "…" : formatUnits(atoms, decimals));
  const isOwner = owner === mandate.owner;
  const expired = BigInt(now) >= mandate.expiry;
  const closed = mandate.status === MandateStatus.Closed;
  const auctionLive = mandate.status === MandateStatus.Listed && listing?.status === ListingStatus.Open;

  return (
    <>
      <div className="row">
        <h1 className="grow">{token?.symbol ?? "Mandate"}</h1>
        <span className={`chip ${chip.tone}`}>{chip.label}</span>
      </div>
      <div className="card">
        <div className="mono">{mandate.mint}</div>
        <div className="bar" role="img" aria-label={`${bar.auction}% sold in the auction, ${bar.slices}% in slices, ${bar.remaining}% remaining`}>
          <div className="auction" style={{ width: `${bar.auction}%` }} />
          <div className="slices" style={{ width: `${bar.slices}%` }} />
        </div>
        <div className="row muted">
          <span>Auction {bar.auction}%</span>
          <span>Slices {bar.slices}%</span>
          <span>Remaining {bar.remaining}%</span>
        </div>
        <p>
          {tokens(mandate.qtySold)} of {tokens(mandate.qtyTotal)} sold for {formatUsdc(mandate.proceeds)}. Minimum price {decimals === null ? "…" : formatPx(mandate.minPx, decimals)}; slices of at most {tokens(mandate.maxSliceQty)}, {mandate.minGap} seconds apart.{" "}
          {closed ? "Closed and paid out." : expired ? "Expired." : `Expires in ${countdown(mandate.expiry, now)}.`}
        </p>
        <div className="row">
          {isOwner && !closed && mandate.status !== MandateStatus.Cancelled && (
            <button className="danger" disabled={action.busy} onClick={() => action.run(() => cancelInstructions(mandate.owner, key))}>
              Cancel the mandate
            </button>
          )}
          {!closed && (isOwner || expired) && mandate.live === 0 && owner && (
            <button disabled={action.busy} onClick={() => action.run(() => closeInstructions(owner, key, mandate))}>Close and pay out</button>
          )}
          <Link className="button" href={`/m/${id}/report`}>Report</Link>
        </div>
        {mandate.live !== 0 && !closed && <p className="muted">A block is out in an auction. The mandate can be closed once it is back in the vault; cancelling ends the auction with no sale.</p>}
        {action.error && <p className="error">{action.error}</p>}
        {action.signature && <p className="muted">Sent: <a href={explorerTx(action.signature, CONFIG.cluster)}>{action.signature.slice(0, 12)}…</a></p>}
      </div>

      {auctionLive && listing && (
        <div className="card">
          <h2 style={{ marginTop: 0 }}>Auction in progress</h2>
          <p>
            {tokens(listing.blockQty)} tokens are on offer. Bids close in <strong>{countdown(listing.deadline, now)}</strong>
            {listing.revealUntil > listing.deadline ? `, and are opened by ${countdown(listing.revealUntil, now)} from now` : ""}.
          </p>
          <p className="muted">Bids hidden. Nobody, including the agent, sees a bid or the reserve price until the auction clears.</p>
        </div>
      )}
      {listing && listing.status !== ListingStatus.Open && listing.clearQty > 0n && (
        <div className="card">
          <h2 style={{ marginTop: 0 }}>Auction result</h2>
          <p>
            {tokens(listing.clearQty)} tokens sold at {decimals === null ? "…" : formatPx(listing.clearPx, decimals)} to <span className="mono">{listing.winner}</span>.
          </p>
        </div>
      )}

      <h2>What the agent did</h2>
      {!decisions && <p className="muted">Asking the agent…</p>}
      {decisions?.length === 0 && <p className="muted">Nothing yet. The agent looks at each mandate every 15 seconds.</p>}
      {[...(decisions ?? [])].reverse().map((d) => (
        <div className="card" key={d.id}>
          <div className="row">
            <strong className="grow">{decisionTitle(d.kind)}</strong>
            <span className="muted">{new Date(d.ts * 1000).toLocaleString()}</span>
          </div>
          <p>{d.text}</p>
          <p className="muted">Rule: {d.rule}</p>
          <details>
            <summary className="muted">Inputs and outcome</summary>
            <pre className="mono">{JSON.stringify({ inputs: d.inputs, outcome: d.output }, null, 2)}</pre>
          </details>
          {d.tx_sig && <a href={explorerTx(d.tx_sig, CONFIG.cluster)}>Transaction {d.tx_sig.slice(0, 12)}…</a>}
        </div>
      ))}
      <p className="muted">Market figures in the inputs are kept for 24 hours. Powered by CoinGecko.</p>
    </>
  );
}
