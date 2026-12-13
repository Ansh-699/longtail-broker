import type { Snapshot } from "../../worker/src/coingecko.ts";
import { formatPx, formatUsdc } from "../features/model.ts";

export function MarketUnavailable({ loading, retry }: { loading: boolean; retry: () => void }) {
  return <div className="market-state" role="status">
    {loading ? "Reading JUP/USDC reserves…" : <>Current JUP data unavailable. <button onClick={retry}>Retry</button></>}
  </div>;
}

export function MarketStats({ quote, frozen = false }: { quote: Snapshot; frozen?: boolean }) {
  const fetched = new Date(quote.asOf * 1000);
  const netBuy = quote.netBuyUsd.toLocaleString("en-US", { style: "currency", currency: "USD", signDisplay: "exceptZero" });
  return <section className="market-stats" aria-label="JUP market data">
    <div className="row">
      <strong>JUP/USDC · {formatPx(BigInt(quote.midPx), quote.decimals)}</strong>
      <span className="grow">{formatUsdc(BigInt(quote.rUsdc))} in liquidity · {netBuy} net buys in 5m</span>
      <time dateTime={fetched.toISOString()}>{frozen ? "Opening snapshot" : "Fetched"} {fetched.toLocaleTimeString("en-GB", { timeZone: "UTC" })} UTC</time>
    </div>
    <p>CoinGecko · {quote.pools.map((p, i) => <span key={p.address}>{i > 0 && " / "}<a href={`https://www.geckoterminal.com/solana/pools/${p.address}`} target="_blank" rel="noreferrer">{p.dex || "Pool"} {i + 1}</a></span>)} · USDC side at USD value · {quote.feeBps} bps model fee (30 if unreported).</p>
  </section>;
}
