"use client";

import { Suspense, useEffect, useState } from "react";
import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { address, isAddress } from "@solana/kit";
import { PX_SCALE, type Mandate } from "../../../../clients/broker/src/index.ts";
import { comparisonSize, fillsCsv, loggedProceeds, readReport, type Reading } from "../../../features/execution.ts";
import { CONFIG } from "../../../features/chain.ts";
import { QUOTE, RECORD_NOTE, chainCorrection, decisionText, decisionTitle, explorerTx, failureCause, formatQuote, formatQuotePx, formatUnits, poolLine, reportFigures, signerLabels, span, trailActions, utc, type Decision, type Report, type Trail } from "../../../features/model.ts";
import { useDecisions, useHouseStatus, useMandate, useMarkets, useNow, useReport, useTrail } from "../../../features/use-broker.ts";

/** `/m/report?id=<mandate address>`: the price achieved against dumping at once, and every transaction behind it. */
export default function ReportPage() {
  return <Suspense fallback={<p className="muted" role="status">Opening the report…</p>}><Opened /></Suspense>;
}

function Opened() {
  const id = useSearchParams().get("id");
  if (!id) return <p>No mandate was named. <Link href="/">Back to the overview</Link></p>;
  if (!isAddress(id)) return <p className="error">That is not a mandate address.</p>;
  return <ReportView id={id} />;
}

/** Each fill's price over time, against the pool price the agent measured and the dump estimate. Without `prices` (the logged amounts do not add up) no fill is drawn. */
function FillsChart({ report, decimals, symbol, prices }: { report: Report; decimals: number; symbol: string; prices: boolean }) {
  const [selected, setSelected] = useState<number | null>(null);
  const fills = !prices ? [] : report.fills.filter((f) => BigInt(f.qty) > 0n).map((f) => ({ ...f, px: (BigInt(f.usdc) * PX_SCALE) / BigInt(f.qty) }));
  const market = poolLine(report.line);
  if (fills.length === 0 && market.length === 0) return <p className="muted">{prices ? "No sale and no pool price sample yet." : "No pool price sample to draw."}</p>;
  const levels = [...fills.map((f) => Number(f.px)), ...market.map(([, px]) => px), ...(report.dump_px === null ? [] : [Number(report.dump_px)])];
  const [low, high] = [Math.min(...levels) * 0.98, Math.max(...levels) * 1.02];
  const times = [...fills.map((f) => f.ts), ...market.map(([time]) => time)];
  const [first, last] = [Math.min(...times), Math.max(...times)];
  const x = (ts: number) => 65 + (last === first ? 255 : ((ts - first) / (last - first)) * 510);
  const y = (px: number) => 170 - ((px - low) / (high - low || 1)) * 150;
  const index = Math.min(selected ?? fills.length - 1, fills.length - 1);
  const fill = fills[index];
  const timestamp = (ts: number) => utc(ts).slice(5);
  return <>
    <svg viewBox="0 0 600 214" role="img" aria-label="Price of each sale over time, against the pool price and the dump estimate" style={{ width: "100%" }}
      onPointerMove={event => {
        if (!fills.length || event.pointerType === "touch") return;
        const rect = event.currentTarget.getBoundingClientRect();
        const point = (event.clientX - rect.left) * 600 / rect.width;
        const distance = (i: number) => Math.abs(x(fills[i].ts) - point);
        setSelected(fills.reduce((best, _, i) => distance(i) < distance(best) ? i : best, 0));
      }}>
      {[low, (low + high) / 2, high].map((level, i) => (
        <g key={i}>
          <line x1="65" x2="580" y1={y(level)} y2={y(level)} stroke="var(--line)" />
          <text x="60" y={y(level) + 4} textAnchor="end" fontSize="10" fill="var(--muted)">{formatQuotePx(BigInt(Math.round(level)), decimals, 4).split(" ")[0]}</text>
        </g>
      ))}
      {[first, last].map((ts, i) => (
        <text key={i} x={i ? 580 : 65} y={202} textAnchor={i ? "end" : "start"} fill="var(--muted)">{timestamp(ts)}</text>
      ))}
      <line x1="65" y1="170" x2="580" y2="170" stroke="var(--line)" />
      {market.length > 1 && <polyline points={market.map(([time, px]) => `${x(time)},${y(px)}`).join(" ")} fill="none" stroke="var(--curve)" strokeWidth="2" />}
      {report.dump_px !== null && (
        <>
          <line x1="65" x2="580" y1={y(Number(report.dump_px))} y2={y(Number(report.dump_px))} stroke="var(--bad)" strokeDasharray="4 4" />
          {/* Under its line: the pool price is never below the estimate for selling at once, so its line would run through a label above. */}
          <text x="68" y={y(Number(report.dump_px)) + 13} fontSize="11" fill="var(--bad)" stroke="var(--page)" strokeWidth="3" paintOrder="stroke">Immediate sale estimate</text>
        </>
      )}
      {fill && <line x1={x(fill.ts)} x2={x(fill.ts)} y1="12" y2="170" stroke="var(--ink)" strokeDasharray="3 4" opacity=".55" />}
      {fills.map((f, i) => (
        <circle key={`${f.ts}-${f.tx_sig}-${i}`} stroke="var(--page)" strokeWidth="1.5" cx={x(f.ts)} cy={y(Number(f.px))} r={f.kind === "auction" ? 7 : 4} fill={f.kind === "auction" ? "var(--auction)" : "var(--slices)"}>
          <title>{`${f.kind}: ${formatUnits(BigInt(f.qty), decimals)} ${symbol} at ${formatQuotePx(f.px, decimals)}`}</title>
        </circle>
      ))}
    </svg>
    {fill && <div className="row inspect">
      <div className="grow" aria-live="polite" aria-atomic="true">
        <span>Fill {index + 1} of {fills.length} · {fill.kind} · {timestamp(fill.ts)}</span>
        <strong>{formatUnits(BigInt(fill.qty), decimals, decimals)} {symbol} at {formatQuotePx(fill.px, decimals)}</strong>
      </div>
      <button aria-label="Previous fill" disabled={index === 0} onClick={() => setSelected(index - 1)}>←</button>
      <button aria-label="Next fill" disabled={index === fills.length - 1} onClick={() => setSelected(index + 1)}>→</button>
    </div>}
  </>;
}

/** The agent's account of the sale, shown only when its totals are the mandate account's. */
function Execution({ id, report, decimals, symbol, check }: { id: string; report: Report; decimals: number; symbol: string; check: Reading["check"] }) {
  const disputed = check === "disputed";
  const figures = reportFigures(report, decimals);
  const qty = (n: number | string | bigint) => formatUnits(BigInt(n), decimals, decimals);
  const size = comparisonSize(report);
  const gapTone = !size.comparable || figures.better === null ? "" : figures.better ? "good" : "bad";
  const missingSize = report.dump_px !== null && size.estimated === null;
  // The number large, its unit small beside it: "1.166666 devUSDC" does not fit a narrow card at display size.
  const figure = (text: string) => { const [amount, unit] = text.split(" "); return <>{amount}{unit && <span className="unit"> {unit}</span>}</>; };
  function download() {
    const url = URL.createObjectURL(new Blob([fillsCsv(report.fills, decimals)], { type: "text/csv;charset=utf-8" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = `broker-devnet-${id}-fills.csv`;
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
  return <>
    <div className="figures">
      <div className="figure">
        <span>Average sale price</span>
        <strong>{figure(figures.achieved)}</strong>
        <small>{qty(size.sold)} {symbol} sold</small>
      </div>
      <div className="figure">
        <span>Immediate sale estimate</span>
        <strong>{figure(figures.estimate)}</strong>
        <small>{size.estimated !== null ? `${qty(size.estimated)} ${symbol} at once` : missingSize ? "Size unavailable" : "Estimate unavailable"}</small>
      </div>
      <div className="figure">
        <span>Price difference</span>
        <strong className={gapTone}>{missingSize ? "–" : figures.difference}</strong>
        <small>Per token vs. estimate</small>
      </div>
      {size.different && <p className="comparison-note" role="note">
        <b>Different sale sizes.</b> {size.remaining > 0n && <>{qty(size.remaining)} {symbol} remain unsold. </>}
        A larger sale can lower the price per token. The percentage compares prices only and excludes any value for unsold tokens.
      </p>}
      {missingSize && <p className="comparison-note" role="note">The estimate has no verified sale size. A price comparison is unavailable.</p>}
    </div>
    <div className="columns report">
      <section>
        <h2>Execution prices</h2>
        <div className="chart"><FillsChart report={report} decimals={decimals} symbol={symbol} prices={!disputed} /></div>
        {disputed
          ? <p className="muted">The line is the pool price as the agent measured it. The fills’ prices are not drawn: their logged amounts do not add up to the account’s proceeds.</p>
          : <div className="row legend">
            <span>Auction</span><span>Slice</span><span>Pool price, as the agent measured it</span>
          </div>}
      </section>
      <aside>
        <h2>Sale breakdown</h2>
        <dl className="terms">
          <div><dt>Sold</dt><dd>{qty(report.qty_sold)} of {qty(report.qty_total)} {symbol}</dd></div>
          <div><dt>At auction</dt><dd>{qty(report.sold_in_auction)} {symbol}</dd></div>
          <div><dt>In slices</dt><dd>{qty(report.sold_in_slices)} {symbol}</dd></div>
          <div><dt>{QUOTE} received</dt><dd>{formatQuote(BigInt(report.proceeds), 6)}</dd></div>
        </dl>
        {check === "partial" && <p className="risk">Some fills are missing from the agent’s log. The totals above include every sale recorded by the program.</p>}
        <button className="wide" onClick={download} disabled={!report.fills.length}>Download {report.fills.length} logged {report.fills.length === 1 ? "fill" : "fills"} (CSV)</button>
      </aside>
    </div>
    <p className="muted">{report.note}</p>
    {report.dump_px === null && <p className="muted">Immediate sale estimates are available for 24 hours after listing.</p>}
    {!!report.fills.length && <section aria-labelledby="fills">
      <h2 id="fills" className="section-title">Fills the agent logged</h2>
      <p className="muted">From the seller agent’s own log: each sale it recorded and the transaction that made it.
        {report.fills.some((fill) => fill.source) && " An amount marked “chain” is what the agent read from that transaction on Solana; one marked “log” is the figure in its own row."}</p>
      <table className="cards tabular">
        <thead><tr><th>Time</th><th>Kind</th><th>Sold</th><th>Received</th><th>Transaction</th></tr></thead>
        <tbody>{report.fills.map((fill, at) => <tr key={fill.tx_sig ?? at}>
          <td data-label="Time">{utc(fill.ts)}</td>
          <td data-label="Kind"><strong>{fill.kind === "auction" ? "Auction" : "Slice"}</strong></td>
          <td data-label="Sold">{qty(fill.qty)} {symbol}</td>
          <td data-label="Received">{formatQuote(BigInt(fill.usdc), 6)}{(fill.source === "chain" || fill.source === "log") && <> <span className="tag">{fill.source}</span></>}</td>
          <td data-label="Transaction">{fill.tx_sig ? <a className="mono" href={explorerTx(fill.tx_sig, CONFIG.cluster)} target="_blank" rel="noreferrer">{fill.tx_sig.slice(0, 8)}…</a> : "–"}</td>
        </tr>)}</tbody>
      </table>
      <p className="muted">These fills add up to {qty(report.fills.reduce((sum, fill) => sum + BigInt(fill.qty), 0n))} {symbol} for {formatQuote(loggedProceeds(report), 6)}. The mandate account on Solana: {qty(report.qty_sold)} {symbol} sold for {formatQuote(BigInt(report.proceeds), 6)}.</p>
    </section>}
  </>;
}

/** What the mandate account alone says, for when the agent's report cannot be shown. */
function Totals({ mandate, decimals, symbol }: { mandate: Mandate; decimals: number | null; symbol: string }) {
  return <dl className="terms">
    <div><dt>Sold</dt><dd>{decimals === null ? "…" : `${formatUnits(mandate.qtySold, decimals, decimals)} of ${formatUnits(mandate.qtyTotal, decimals, decimals)} ${symbol}`}</dd></div>
    <div><dt>{QUOTE} received</dt><dd>{formatQuote(mandate.proceeds, 6)}</dd></div>
  </dl>;
}

function Transactions({ trail, error, mandate, house, now }: { trail: Trail | null; error: string | null; mandate: Mandate; house: string | null; now: number }) {
  const labels = trail ? signerLabels(trail.trail, { owner: mandate.owner, agent: mandate.agent, house }) : [];
  return <section aria-labelledby="trail">
    <h2 id="trail" className="section-title">Every transaction, read from Solana</h2>
    <p className="muted">The mandate’s, its listings’ and their books’ transactions on devnet, read from the chain by the seller agent and decoded there. Nothing in this table comes from the agent’s own log.</p>
    {error && <p className="error" role="status">{error}{trail ? " Showing the last answer." : " The trail cannot be shown until the seller agent answers."}</p>}
    {!trail && !error && <p className="muted">Reading the trail…</p>}
    {trail?.trail.length === 0 && !trail.pending && <p>No transaction was found for this mandate.</p>}
    {!!trail?.pending && <p className="risk" role="status">{trail.pending} more {trail.pending === 1 ? "transaction was" : "transactions were"} found on Solana and {trail.pending === 1 ? "is" : "are"} not read yet. Until then {trail.pending === 1 ? "it is" : "they are"} missing from this table, wherever {trail.pending === 1 ? "it belongs" : "they belong"} in it. Asking again every few seconds.</p>}
    {trail?.truncated && <p className="risk">More than 60 transactions were found. Only the latest 60 are listed.</p>}
    {!!trail?.trail.length && <table className="cards tabular trail">
      <thead><tr><th>Time</th><th>Action</th><th>Signer</th><th>Transaction</th></tr></thead>
      <tbody>{trail.trail.map((entry, at) => <tr key={entry.signature}>
        <td data-label="Time">{entry.block_time === null ? `Slot ${entry.slot}` : utc(entry.block_time)}</td>
        <td data-label="Action"><strong>{trailActions(entry.actions)}</strong>{!entry.ok && <span className="error"> Failed on chain</span>}</td>
        <td data-label="Signer"><span className="tag">{labels[at]}</span> <span className="mono" title={entry.signer}>{entry.signer.slice(0, 4)}…{entry.signer.slice(-4)}</span></td>
        <td data-label="Transaction"><a className="mono" href={explorerTx(entry.signature, CONFIG.cluster)} target="_blank" rel="noreferrer">{entry.signature.slice(0, 8)}…</a></td>
      </tr>)}</tbody>
    </table>}
    {trail && <p className="muted">Read {span(now - trail.read_at)} ago. Signers are labelled owner, agent or house by their address; a bidder is a wallet that placed a bid here; anything else is “other”.</p>}
  </section>;
}

function Decisions({ decisions, error, token, fills }: { decisions: Decision[] | null; error: string | null; token: { decimals: number; symbol: string } | null; fills?: Report["fills"] }) {
  const [filter, setFilter] = useState("all");
  const shown = (decisions ?? []).filter((d) => filter === "all" || d.kind === filter);
  return <section>
    <div className="row section-title">
      <h2 className="grow">Agent decisions</h2>
      {!!decisions?.length && <select aria-label="Filter decisions" value={filter} onChange={(e) => setFilter(e.target.value)}>
        <option value="all">All decisions ({decisions.length})</option>
        {[...new Set(decisions.map((d) => d.kind))].map((k) => <option key={k} value={k}>{decisionTitle(k)}</option>)}
      </select>}
    </div>
    {error && <p className="error" role="status">{error}{decisions && " Showing the last answer."}</p>}
    {shown.length ? <table className="decisions">
      <thead><tr><th>When</th><th>Decision</th><th>Rule and evidence</th><th>Transaction</th></tr></thead>
      <tbody>
        {shown.map((d) => (
          <tr key={d.id}>
            <td>{utc(d.ts)}</td>
            <td><strong>{decisionTitle(d.kind)}</strong></td>
            <td>{d.rule}
              {failureCause(d) && <div className="muted">{failureCause(d)}</div>}
              <details>
                <summary>Inputs and outcome</summary>
                <p><span className="tag">Rule text</span> {decisionText(d.text, token)}</p>
                {chainCorrection(d, fills) && <p className="risk">{chainCorrection(d, fills)}</p>}
                <pre className="mono">{JSON.stringify({ inputs: d.inputs, outcome: d.output }, null, 2)}</pre>
              </details>
            </td>
            <td>{d.tx_sig ? <a href={explorerTx(d.tx_sig, CONFIG.cluster)} target="_blank" rel="noreferrer">{d.tx_sig.slice(0, 8)}…</a> : "–"}</td>
          </tr>
        ))}
      </tbody>
    </table> : !error && <p className="muted">{decisions ? "No decisions to display yet." : "Asking the agent…"}</p>}
    {!!shown.length && <p className="muted">{RECORD_NOTE}</p>}
  </section>;
}

/** A disagreement that is still there after this long has outlasted three polls of the report. */
const PATIENCE_SECONDS = 45;

function ReportView({ id }: { id: string }) {
  const { data: view, error: chainError } = useMandate(address(id));
  const { data: report, error: reportError } = useReport(id);
  const { data: decisions, error: decisionError } = useDecisions(id);
  const { data: trail, error: trailError } = useTrail(id);
  const { data: markets } = useMarkets();
  const { data: house } = useHouseStatus();
  const now = useNow();
  const [behindSince, setBehindSince] = useState<number | null>(null);

  const mandate = view?.mandate;
  const market = mandate && markets?.find((candidate) => candidate.mint === mandate.mint);
  const decimals = market?.decimals ?? null;
  const symbol = market?.symbol ?? "tokens";
  const token = decimals === null ? null : { decimals, symbol };
  const reading = report && mandate && token ? readReport(report, mandate, behindSince !== null && now - behindSince >= PATIENCE_SECONDS, token) : null;
  const behind = reading?.check === "pending" || reading?.check === "disputed";
  useEffect(() => setBehindSince((since) => (behind ? since ?? Math.floor(Date.now() / 1000) : null)), [behind]);

  if (!mandate) return chainError ? <p className="error" role="alert">{chainError}</p> : <p className="muted" role="status">Reading Solana devnet…</p>;
  return <>
    <div className="row heading">
      <h1 className="grow">{market?.symbol ?? "Mandate"} report</h1>
      <Link className="button" href={`/m?id=${id}`}>Back to the mandate</Link>
    </div>
    <p className="lead">Venue: Orca Whirlpools on devnet. Amounts are in {QUOTE}, Orca’s devnet test dollar, not Circle USDC. Every token here is a test token.</p>
    {chainError && <p className="error" role="status">{chainError} Showing the last balances read.</p>}
    {report && token && reading?.shown
      ? <>
        {reading.note && <p className="risk" role="note">{reading.note}</p>}
        <Execution id={id} report={report} decimals={token.decimals} symbol={symbol} check={reading.check} />
      </>
      : <>
        {reading ? <p className={reading.waiting ? undefined : "risk"} role={reading.waiting ? "status" : "note"}>{reading.note}</p>
          : reportError && !report ? <p className="error" role="status">{reportError} The agent’s report cannot be shown. The totals below are read from the mandate account on Solana.</p>
          : markets && !market ? <p className="risk" role="note">This token is not one of the seller agent’s devnet markets, so its amounts cannot be written in whole tokens and no report is drawn.</p>
          : <p className="muted" role="status">Building the report…</p>}
        <Totals mandate={mandate} decimals={decimals} symbol={symbol} />
      </>}
    <Transactions trail={trail} error={trailError} mandate={mandate} house={CONFIG.house ?? house?.addresses?.house?.address ?? null} now={now} />
    <Decisions decisions={decisions} error={decisionError} token={token} fills={report?.fills} />
  </>;
}
