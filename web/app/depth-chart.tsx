import { dumpNow, formatPx, formatQuote, formatQuotePx, formatUnits, formatUsdc, type Depth } from "../features/model.ts";

/** One sale at the marked size, on the same reserves as the mandate form. `devnet` writes amounts in devUSDC, the test dollar, not in dollars. */
export function DepthChart({ depth, qty, decimals, devnet = false }: { depth: Depth; qty: bigint; decimals: number; devnet?: boolean }) {
  const [amount, price] = devnet ? [formatQuote, formatQuotePx] : [formatUsdc, formatPx];
  const sale = dumpNow(depth, qty);
  if (!sale) return <p>Enter a quantity to see the effect on price.</p>;
  const mid = BigInt(depth.midPx);
  // Keep the marker visible even when the order is tiny relative to the pool.
  const half = BigInt(depth.rToken) / 2n;
  const range = 5_000n * 10n ** BigInt(decimals);
  const extent = [qty * 5n / 4n, half < range ? half : range, 1n].reduce((a, b) => a > b ? a : b);
  const low = Number(dumpNow(depth, extent)?.px ?? 0n);
  const spread = Math.max(1, Number(mid) - low);
  const width = 430;
  // Each point is the average execution price, including fees, for the
  // entire quantity at x. Zero marks the pre-trade mid.
  const coord = (q: bigint) => {
    const px = q ? dumpNow(depth, q)?.px ?? 0n : mid;
    const x = 8 + Number(q) * width / Number(extent);
    const y = 15 + Math.min(1, Math.max(0, (Number(mid) - Number(px)) / spread)) * 104;
    return { x, y, point: `${x.toFixed(2)},${y.toFixed(2)}` };
  };
  const { x, y } = coord(qty);
  const curve = Array.from({ length: 101 }, (_, i) => coord(extent * BigInt(i) / 100n).point);
  const qtyLabel = formatUnits(qty, decimals, decimals);
  return (
    <div className="depth">
      <div className="estimate">
        <span>Immediate sale estimate</span>
        <strong className="big">{amount(sale.usdc)}</strong>
        <div className="loss">{(sale.belowMidBps / 100).toFixed(2)}% below mid</div>
      </div>
      <div className="plot">
        <div className="row chart-caption"><span className="grow">{price(sale.px, decimals)} per token</span><span>Mid {price(mid, decimals)}</span></div>
        <svg className="curve" viewBox="0 0 446 130" role="img" aria-label={`Selling ${qtyLabel} tokens into the pool would average ${price(sale.px, decimals)} each`}>
        {[15, 50, 85, 120].map((level) => <path key={level} stroke="currentColor" opacity=".17" d={`M8 ${level}h430`} />)}
        <defs><linearGradient id="tint" x2="0" y2="1">
          <stop stopColor="currentColor" stopOpacity=".25" />
          <stop offset="1" stopColor="currentColor" stopOpacity="0" />
        </linearGradient></defs>
        <path fill="url(#tint)" d={`M${curve.join(" L")} L438 120 H8 Z`} />
        <path fill="none" stroke="currentColor" strokeWidth="3.5" d={`M${curve.join(" L")}`} />
        <path stroke="currentColor" strokeDasharray="4 3" d={`M${x} 9V120`} />
        <circle cx={x} cy={y} fill="currentColor" stroke="var(--paper)" strokeWidth="3" r="8" />
      </svg>
      <div className="row chart-caption"><span className="grow">0</span><span>Sale size in tokens</span><span className="grow right">{formatUnits(extent, decimals, 2)}</span></div>
      </div>
    </div>
  );
}
