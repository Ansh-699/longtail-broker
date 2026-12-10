"use client";

import Link from "next/link";
import { useParams } from "next/navigation";
import { address, isAddress } from "@solana/kit";
import { PX_SCALE } from "../../../../../clients/broker/src/index.ts";
import { CONFIG } from "../../../../features/chain.ts";
import { decisionTitle, explorerTx, formatPx, formatUnits, formatUsdc, marketLine, reportFigures, type Report } from "../../../../features/model.ts";
import { useChart, useDecisions, useMandate, useReport, useToken } from "../../../../features/use-broker.ts";
import { Attribution } from "../../../attribution.tsx";

/** The report: the price achieved against the estimate of dumping it all at once, and every decision behind it. */
export default function ReportPage() {
  const { id } = useParams<{ id: string }>();
  if (!isAddress(id)) return <p className="error">That is not a mandate address.</p>;
  return <ReportView id={id} />;
}

/** Each fill's price over time, against the market (the deepest pool's closes) and the dump estimate. */
function FillsChart({ report, decimals, line }: { report: Report; decimals: number; line: [number, number][] }) {
  const fills = report.fills.filter((f) => BigInt(f.qty) > 0n).map((f) => ({ ...f, px: (BigInt(f.usdc) * PX_SCALE) / BigInt(f.qty) }));
  const market = marketLine(line, decimals);
  if (fills.length === 0 && market.length === 0) return <p className="muted">No sales yet.</p>;
  const levels = [...fills.map((f) => Number(f.px)), ...market.map(([, px]) => px), ...(report.dump_px === null ? [] : [Number(report.dump_px)])];
  const [low, high] = [Math.min(...levels) * 0.98, Math.max(...levels) * 1.02];
  const times = [...fills.map((f) => f.ts), ...market.map(([time]) => time)];
  const [first, last] = [Math.min(...times), Math.max(...times)];
  const x = (ts: number) => 40 + (last === first ? 260 : ((ts - first) / (last - first)) * 520);
  const y = (px: number) => 170 - ((px - low) / (high - low || 1)) * 150;
  return (
    <svg viewBox="0 0 600 200" role="img" aria-label="Price of each sale over time, against the market and the dump estimate" style={{ width: "100%" }}>
      <line x1="40" y1="170" x2="580" y2="170" stroke="var(--line)" />
      {market.length > 1 && <polyline points={market.map(([time, px]) => `${x(time)},${y(px)}`).join(" ")} fill="none" stroke="var(--muted)" strokeWidth="1.5" />}
      {report.dump_px !== null && (
        <>
          <line x1="40" x2="580" y1={y(Number(report.dump_px))} y2={y(Number(report.dump_px))} stroke="var(--bad)" strokeDasharray="4 4" />
          <text x="44" y={y(Number(report.dump_px)) - 4} fontSize="11" fill="var(--bad)">dump estimate {formatPx(BigInt(report.dump_px), decimals)}</text>
        </>
      )}
      {fills.map((f) => (
        <circle key={`${f.ts}-${f.tx_sig}`} cx={x(f.ts)} cy={y(Number(f.px))} r={f.kind === "auction" ? 7 : 4} fill={f.kind === "auction" ? "var(--auction)" : "var(--slices)"}>
          <title>{`${f.kind}: ${formatUnits(BigInt(f.qty), decimals)} at ${formatPx(f.px, decimals)}`}</title>
        </circle>
      ))}
    </svg>
  );
}

function ReportView({ id }: { id: string }) {
  const { data: view } = useMandate(address(id));
  const { data: report, error } = useReport(id);
  const { data: decisions } = useDecisions(id);
  const { data: token } = useToken(view?.mandate.mint ?? null);
  const { data: chart } = useChart(view?.mandate.mint ?? null);
  const decimals = token?.decimals ?? null;

  if (error && !report) return <p className="error">{error}</p>;
  if (!report || decimals === null) return <p className="muted">Building the report…</p>;
  const figures = reportFigures(report, decimals);
  return (
    <>
      <div className="row">
        <h1 className="grow">Report{token?.symbol ? `: ${token.symbol}` : ""}</h1>
        <Link className="button" href={`/m/${id}`}>Back to the mandate</Link>
      </div>
      <div className="card figures">
        <div className="figure"><span className="muted">Achieved average price</span><strong>{figures.achieved}</strong></div>
        <div className="figure"><span className="muted">Dump estimate at listing</span><strong>{figures.estimate}</strong></div>
        <div className="figure"><span className="muted">Difference</span><strong className={figures.better === null ? "" : figures.better ? "good" : "bad"}>{figures.difference}</strong></div>
      </div>
      <Attribution />
      <p>
        {formatUnits(BigInt(report.qty_sold), decimals)} of {formatUnits(BigInt(report.qty_total), decimals)} tokens sold for {formatUsdc(BigInt(report.proceeds))}: {formatUnits(BigInt(report.sold_in_auction), decimals)} in the auction and {formatUnits(BigInt(report.sold_in_slices), decimals)} in slices.
      </p>
      <p className="muted">{report.note}</p>
      {report.dump_px === null && <p className="muted">The dump estimate is derived from market data and is kept for 24 hours after the listing. Past that, or before a listing, it is not shown.</p>}

      <h2>Sales</h2>
      <div className="card">
        <FillsChart report={report} decimals={decimals} line={chart?.points ?? []} />
        <p className="muted">Large dots: the auction. Small dots: slices. Grey line: the market, 15-minute closes of the token's deepest pool over the last day.</p>
        <Attribution />
      </div>

      <h2>Every decision</h2>
      <div className="card" style={{ overflowX: "auto" }}>
        <table>
          <thead>
            <tr><th>When</th><th>Decision</th><th>Rule</th><th>Inputs</th><th>Outcome</th><th>Transaction</th></tr>
          </thead>
          <tbody>
            {(decisions ?? []).map((d) => (
              <tr key={d.id}>
                <td>{new Date(d.ts * 1000).toLocaleString()}</td>
                <td>{decisionTitle(d.kind)}</td>
                <td>{d.rule}</td>
                <td className="mono">{JSON.stringify(d.inputs)}</td>
                <td className="mono">{JSON.stringify(d.output)}</td>
                <td>{d.tx_sig ? <a href={explorerTx(d.tx_sig, CONFIG.cluster)}>{d.tx_sig.slice(0, 8)}…</a> : "–"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}
