import { TOKENS, isMarketSymbol, type MarketSymbol, type Snapshot } from "../../worker/src/coingecko.ts";
import { inspectSlice, type Observation } from "../../worker/src/watch.ts";
import { useNow, usePolled } from "../features/use-broker.ts";
import { formatPx, formatUsdc, formatUnits, type FormValues } from "../features/model.ts";

export function MarketPicker({ symbol, onChange }: { symbol: MarketSymbol; onChange: (symbol: MarketSymbol) => void }) {
  return <select aria-label="Sale token" className="market-picker" value={symbol} onChange={event => {
    if (isMarketSymbol(event.target.value)) onChange(event.target.value);
  }}>
    {Object.values(TOKENS).map(token => <option key={token.mint} value={token.symbol}>{token.symbol}</option>)}
  </select>;
}

export function MarketUnavailable({ symbol, loading, retry }: { symbol: MarketSymbol; loading: boolean; retry: () => void }) {
  return <div className="market-state" role="status">
    {loading ? `Reading ${symbol}/USDC reserves…` : <>Current {symbol} data unavailable. <button onClick={retry}>Retry</button></>}
  </div>;
}

export function MarketStats({ quote, frozen = false }: { quote: Snapshot; frozen?: boolean }) {
  const fetched = new Date(quote.asOf * 1000);
  const netBuy = quote.netBuyUsd.toLocaleString("en-US", { style: "currency", currency: "USD", signDisplay: "exceptZero" });
  return <section className="market-stats" aria-label={`${quote.symbol} market data`}>
    <div className="row">
      <strong>{quote.symbol}/USDC · {formatPx(BigInt(quote.midPx), quote.decimals)}</strong>
      <span className="grow">{formatUsdc(BigInt(quote.rUsdc))} in liquidity · {netBuy} net buys in 5m</span>
      <time dateTime={fetched.toISOString()}>{frozen ? "Opening snapshot" : "Fetched"} {fetched.toLocaleTimeString("en-GB", { timeZone: "UTC" })} UTC</time>
    </div>
    <p>CoinGecko · {quote.pools.map((p, i) => <span key={p.address}>{i > 0 && " / "}<a href={`https://www.geckoterminal.com/solana/pools/${p.address}`} target="_blank" rel="noreferrer">{p.dex || "Pool"} {i + 1}</a></span>)} · USDC side at USD value · {quote.feeBps} bps model fee (30 if unreported).</p>
  </section>;
}

const reasons = {
  disabled: "Auction only",
  flow: "Wait for net buying",
  impact: "Wait · impact exceeds 50 bps",
  floor: "Wait · price below floor",
  eligible: "Passes the model checks",
};

export function SliceCheck({ quote, values, now }: { quote: Snapshot; values: FormValues; now: number }) {
  const { qtyTotal, maxSliceQty, minGap, minPx, expiry } = values;
  const check = inspectSlice(qtyTotal,maxSliceQty,BigInt(quote.flow),quote,minPx);
  const seconds = 300n + ((qtyTotal - 1n) / (maxSliceQty || 1n)) * BigInt(minGap);
  const tight = !!maxSliceQty && BigInt(now) + seconds >= expiry;
  return <section className="slice-check" aria-label="Agent preflight" aria-live="polite">
    <div className="row"><h3>Next slice</h3><span className="chip">{reasons[check.reason]}</span></div>
    <p>{formatUnits(check.qty,quote.decimals,quote.decimals)} {quote.symbol} · {check.impact} bps modeled impact
      {check.out !== null && " · " + formatUsdc(check.out) + " estimated"}</p>
    {tight && <p className="error">Even at the maximum size, slices alone cannot finish before expiry after a five-minute auction.</p>}
    {!!maxSliceQty && <p>Reaching your slice cap takes {formatUnits(maxSliceQty * 10n,quote.decimals,quote.decimals)} {quote.symbol} in net buys over five minutes. This check runs before the auction and never submits a swap.</p>}
  </section>;
}

export function Watch({ symbol }: { symbol: MarketSymbol }) {
  const now = useNow();
  const { data, error, loading } = usePolled(async () => {
    const res = await fetch("/v1/watch",{cache:"no-store",signal:AbortSignal.timeout(10000)});
    if (!res.ok) throw Error("Check unavailable");
    return (await res.json()).decisions as Observation[];
  },60000,"scheduled-checks");
  const rows = (data ?? []).filter(x => x.symbol === symbol && x.asOf <= now && x.asOf > now - 1800);
  const recent = !error && rows.length > 0 && now - rows[0].asOf < 450;
  const decimals = TOKENS[symbol].decimals;
  return <section className="watch" aria-label="Scheduled market decisions">
    <div className="row"><h2 className="grow">Agent watch</h2>
      <span className="chip">{recent ? "Checked within 7½ min" : loading ? "Checking…" : "Waiting for a fresh check"}</span></div>
    <p>Every five minutes, a Cloudflare Worker checks a separate 1,000 {symbol} example. It allows up to 50 tokens, 10% of positive net buys and 50 bps of impact. Each check sets its floor 5% below that observation’s mid price.</p>
    {rows.map(row => <details key={row.asOf}>
      <summary><time>{new Date(row.asOf*1000).toISOString().slice(11,19)} UTC</time>
        <span>{reasons[row.reason]}</span><b>{formatUnits(BigInt(row.qty),decimals,decimals)} {symbol}</b></summary>
      <p>Buy flow available · {formatUnits(BigInt(row.flow),decimals,decimals)} {symbol} · Floor {formatPx(BigInt(row.floor),decimals,9)} · Impact {row.impact} bps
        {row.out !== null && " · Modeled proceeds " + formatUsdc(BigInt(row.out))}</p>
    </details>)}
    <p className="footnote">Decision history only. No trades or wallet access. The last 30 minutes appear here. <a href="https://www.coingecko.com/en/api">Data by CoinGecko API</a> · <a href="https://www.geckoterminal.com">GeckoTerminal</a></p>
  </section>;
}
