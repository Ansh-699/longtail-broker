"use client";

import { useState } from "react";
import Link from "next/link";
import { useParams } from "next/navigation";
import { address, isAddress } from "@solana/kit";
import { PX_SCALE } from "../../../../../clients/broker/src/index.ts";
import { usePractice } from "../../../../features/use-practice.ts";
import type { Snapshot } from "../../../../../worker/src/coingecko.ts";
import { MarketStats } from "../../../market.tsx";
import { PRACTICE, TOKEN } from "../../../../features/rehearsal.ts";
import { comparisonSize, fillsCsv, reconcile } from "../../../../features/execution.ts";
import { CONFIG } from "../../../../features/chain.ts";
import { decisionTitle, explorerTx, formatPx, formatUnits, formatUsdc, marketLine, reportFigures, type Decision, type Report } from "../../../../features/model.ts";
import { useChart, useDecisions, useMandate, useReport, useToken } from "../../../../features/use-broker.ts";
import { Attribution } from "../../../attribution.tsx";

/** The report: the price achieved against the estimate of dumping it all at once, and every decision behind it. */
export default function ReportPage() {
  const { id } = useParams<{ id: string }>();
  if (PRACTICE && id === "practice") return <PracticeReport />;
  if (!isAddress(id)) return <p className="error">That is not a mandate address.</p>;
  return <ReportView id={id} />;
}

/** Each fill's price over time, against the market (the deepest pool's closes) and the dump estimate. */
function FillsChart({ report, decimals, line }: { report: Report; decimals: number; line: [number, number][] }) {
  const [selected, setSelected] = useState<number | null>(null);
  const fills = report.fills.filter((f) => BigInt(f.qty) > 0n).map((f) => ({ ...f, px: (BigInt(f.usdc) * PX_SCALE) / BigInt(f.qty) }));
  const market = marketLine(line, decimals);
  if (fills.length === 0 && market.length === 0) return <p className="muted">No sales yet.</p>;
  const levels = [...fills.map((f) => Number(f.px)), ...market.map(([, px]) => px), ...(report.dump_px === null ? [] : [Number(report.dump_px)])];
  const [low, high] = [Math.min(...levels) * 0.98, Math.max(...levels) * 1.02];
  const times = [...fills.map((f) => f.ts), ...market.map(([time]) => time)];
  const [first, last] = [Math.min(...times), Math.max(...times)];
  const x = (ts: number) => 65 + (last === first ? 255 : ((ts - first) / (last - first)) * 510);
  const y = (px: number) => 170 - ((px - low) / (high - low || 1)) * 150;
  const index = Math.min(selected ?? fills.length - 1, fills.length - 1);
  const fill = fills[index];
  const timestamp = (ts: number) => new Date(ts * 1000).toLocaleString(undefined, {
    month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23",
  });
  return <>
    <svg viewBox="0 0 600 214" role="img" aria-label="Price of each sale over time, against the market and the dump estimate" style={{ width: "100%" }}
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
          <text x="60" y={y(level) + 4} textAnchor="end" fontSize="10" fill="var(--muted)">{formatPx(BigInt(Math.round(level)), decimals, 2)}</text>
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
          <text x="68" y={y(Number(report.dump_px)) - 4} fontSize="11" fill="var(--bad)">Immediate sale</text>
        </>
      )}
      {fill && <line x1={x(fill.ts)} x2={x(fill.ts)} y1="12" y2="170" stroke="var(--ink)" strokeDasharray="3 4" opacity=".55" />}
      {fills.map((f, i) => (
        <circle key={`${f.ts}-${f.tx_sig}-${i}`} stroke="var(--page)" strokeWidth="1.5" cx={x(f.ts)} cy={y(Number(f.px))} r={f.kind === "auction" ? 7 : 4} fill={f.kind === "auction" ? "var(--auction)" : "var(--slices)"}>
          <title>{`${f.kind}: ${formatUnits(BigInt(f.qty), decimals)} at ${formatPx(f.px, decimals)}`}</title>
        </circle>
      ))}
    </svg>
    {fill && <div className="row inspect">
      <div className="grow" aria-live="polite" aria-atomic="true">
        <span>Fill {index + 1} of {fills.length} · {fill.kind} · {timestamp(fill.ts)}</span>
        <strong>{formatUnits(BigInt(fill.qty), decimals, decimals)} tokens at {formatPx(fill.px, decimals)}</strong>
      </div>
      <button aria-label="Previous fill" disabled={index === 0} onClick={() => setSelected(index - 1)}>←</button>
      <button aria-label="Next fill" disabled={index === fills.length - 1} onClick={() => setSelected(index + 1)}>→</button>
    </div>}
  </>;
}

function ReportView({ id }: { id: string }) {
  const { data: view, error: chainError } = useMandate(address(id));
  const { data: report, error } = useReport(id);
  const { data: decisions, error: decisionError } = useDecisions(id);
  const { data: token, error: tokenError } = useToken(view?.mandate.mint ?? null);
  const { data: chart } = useChart(view?.mandate.mint ?? null);
  const decimals = token?.decimals ?? null;

  if ((!view && chainError) || (decimals === null && tokenError)) return <p className="error">{chainError ?? tokenError}</p>;
  if (error && !report) return <p className="error">{error}</p>;
  if (!report || decimals === null) return <p className="muted">Building the report…</p>;
  if (!view) return null;
  const checked = reconcile(report, view.mandate);
  if (checked === "invalid" || checked === "pending") return <>
    <h1>Report pending</h1>
    <p role="status">The agent’s figures and the vault balances don’t agree yet. Checking again in 15 seconds.</p>
    <Link href={`/m/${id}`}>Back to the mandate</Link>
  </>;
  return <>
    {(error || chainError || decisionError) && <p className="error">Some updates failed. Showing the latest available records.</p>}
    <Execution id={id} report={report} decisions={decisions ?? []} decimals={decimals} symbol={token?.symbol}
      line={chart?.points ?? []} partial={checked === "partial"} />
  </>;
}

function PracticeReport() {
  const { plan, state } = usePractice();
  if (plan === undefined) return <p>Loading your simulation…</p>;
  if (!state) return <p>This tab has no simulation. <Link href="/new">Start one</Link></p>;
  const token = plan?.quote ?? TOKEN;
  return <Execution id="practice" report={state.report} decisions={state.decisions} decimals={token.decimals} symbol={token.symbol} quote={plan?.quote} line={state.line} />;
}

function Execution({ id, report, decisions, decimals, symbol, line, partial, quote }: {
  id: string; report: Report; decisions: Decision[]; decimals: number; symbol?: string | null;
  line: [number, number][]; partial?: boolean; quote?: Snapshot;
}) {
  const [filter, setFilter] = useState("all");
  const shown = decisions.filter(d => filter === "all" || d.kind === filter);
  const figures = reportFigures(report, decimals);
  const qty = (n: number | string | bigint) => formatUnits(BigInt(n), decimals, decimals);
  const size = comparisonSize(report);
  const units = symbol || "tokens";
  const gapTone = !size.comparable || figures.better === null ? "" : figures.better ? "good" : "bad";
  const missingSize = report.dump_px !== null && size.estimated === null;
  function download() {
    const content = fillsCsv(report.fills, decimals);
    const url = URL.createObjectURL(new Blob([content], { type: "text/csv;charset=utf-8" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = `broker-${PRACTICE ? "demo-" : ""}${id}${quote ? "-" + quote.symbol : ""}-fills.csv`;
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
  return (
    <>
      <div className="row heading">
        <h1 className="grow">{symbol} report</h1>
        <Link className="button" href={`/m/${id}`}>Back to the mandate</Link>
      </div>
      <div className="figures">
        <div className="figure">
          <span>Average sale price</span>
          <strong>{figures.achieved}</strong>
          <small>{qty(size.sold)} {units} sold</small>
        </div>
        <div className="figure">
          <span>Immediate sale estimate</span>
          <strong>{figures.estimate}</strong>
          <small>{size.estimated !== null ? `${qty(size.estimated)} ${units} at once` : missingSize ? "Size unavailable" : "Estimate unavailable"}</small>
        </div>
        <div className="figure">
          <span>Price difference</span>
          <strong className={gapTone}>{missingSize ? "–" : figures.difference}</strong>
          <small>Per token vs. estimate</small>
        </div>
        {size.different && <p className="comparison-note" role="note">
          <b>Different sale sizes.</b> {size.remaining > 0n && <>{qty(size.remaining)} {units} remain unsold. </>}
          A larger sale can lower the price per token. The percentage compares prices only and excludes any value for unsold tokens.
        </p>}
        {missingSize && <p className="comparison-note" role="note">The estimate has no verified sale size. A price comparison is unavailable.</p>}
      </div>
      {quote && <MarketStats quote={quote} frozen />}
      <div className="columns report">
        <section>
          <h2>Execution prices</h2>
          <div className="chart"><FillsChart report={report} decimals={decimals} line={line} /></div>
          <div className="row legend">
            <span>Auction</span><span>Slice</span><span>{id === "practice" ? "Simulated price" : "Market at 15-minute intervals"}</span>
          </div>
          {!PRACTICE && <Attribution />}
        </section>
        <aside>
          <h2>Sale breakdown</h2>
          <dl className="terms">
            <div><dt>Sold</dt><dd>{qty(report.qty_sold)} of {qty(report.qty_total)}</dd></div>
            <div><dt>At auction</dt><dd>{qty(report.sold_in_auction)}</dd></div>
            <div><dt>In slices</dt><dd>{qty(report.sold_in_slices)}</dd></div>
            <div><dt>USDC received</dt><dd>{formatUsdc(BigInt(report.proceeds))}</dd></div>
          </dl>
          {partial && <p className="risk">Some fills are missing from the log. The totals above include every sale recorded by the program.</p>}
          <button className="wide" onClick={download} disabled={!report.fills.length}>Download {report.fills.length} logged {report.fills.length === 1 ? "fill" : "fills"} (CSV)</button>
        </aside>
      </div>
      <p className="muted">{report.note}</p>
      {report.dump_px === null && <p className="muted">Immediate sale estimates are available for 24 hours after listing.</p>}

      <div className="row section-title">
        <h2 className="grow">Agent decisions</h2>
        <select aria-label="Filter decisions" value={filter} onChange={e => setFilter(e.target.value)}>
          <option value="all">All decisions ({decisions.length})</option>
          {[...new Set(decisions.map(d => d.kind))].map(k => <option key={k} value={k}>{decisionTitle(k)}</option>)}
        </select>
      </div>
      {shown.length ? <table>
        <thead><tr><th>When</th><th>Decision</th><th>Rule and evidence</th>{!PRACTICE && <th>Transaction</th>}</tr></thead>
        <tbody>
          {shown.map((d) => (
            <tr key={d.id}>
              <td>{new Date(d.ts * 1000).toLocaleString()}</td>
              <td><strong>{decisionTitle(d.kind)}</strong></td>
              <td>{d.rule}
                <details>
                  <summary>Inputs and outcome</summary>
                  <p>{d.text}</p>
                  <pre className="mono">{JSON.stringify({ inputs: d.inputs, outcome: d.output }, null, 2)}</pre>
                </details>
              </td>
              {!PRACTICE && <td>{d.tx_sig ? <a href={explorerTx(d.tx_sig, CONFIG.cluster)}>{d.tx_sig.slice(0, 8)}…</a> : "–"}</td>}
            </tr>
          ))}
        </tbody>
      </table> : <p className="muted">No decisions to display yet.</p>}
    </>
  );
}
