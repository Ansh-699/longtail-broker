/**
 * CoinGecko for the Worker: the mainnet JUP and PRCL reading behind the
 * planner page (`/plan`) and its panel on the overview. Nothing on devnet is
 * priced or executed from it. The API key lives in the Worker and nowhere
 * else, and every answer carries the attribution line.
 */

/** CoinGecko's attribution, on every display answer. All of it comes from the onchain endpoints, hence both lines. */
export const ATTRIBUTION = "Data by CoinGecko API (https://www.coingecko.com/en/api). On-chain data provided by GeckoTerminal (https://www.geckoterminal.com)";
export const PRO_BASE = "https://pro-api.coingecko.com/api/v3/";
/** Pools taken into the depth estimate: the deepest five, as the agent does. */
export const MAX_POOLS = 5;
/** Used for a pool that does not state its fee: 0.30%. */
export const DEFAULT_FEE_BPS = 30;
const PX_SCALE = 1_000_000_000n;

/** A Solana address, by shape. */
export const isMint = (text: string) => /^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(text);

type Json = Record<string, any>;

const number = (value: unknown): number | null => {
  const n = typeof value === "number" ? value : typeof value === "string" ? Number.parseFloat(value) : Number.NaN;
  return Number.isFinite(n) ? n : null;
};

/** `relationships.<name>.data.id` without the `<network>_` prefix. */
const related = (resource: Json, name: string): string | null => {
  const id = resource?.relationships?.[name]?.data?.id;
  return typeof id === "string" ? id.slice(id.indexOf("_") + 1) : null;
};

export interface Depth {
  /** Token atoms, as a decimal string. */
  rToken: string;
  /** USDC atoms, as a decimal string. */
  rUsdc: string;
  feeBps: number;
  /** USDC atoms per 1e9 token atoms. */
  midPx: string;
  /** The pools that went in: the dollars on their other side and their own price for the token. */
  pools: { address: string; name: string | null; dex: string | null; dollars: number; priceUsd: number; feeBps: number }[];
  attribution: string;
}

/**
 * The pools of `mint` (a `pools/multi?include_composition=true` answer) as
 * one constant-product pool at the market's price: the model of
 * `agent/src/depth.rs`. The price is the pools' own price for the token,
 * weighted by the dollars on their other side; the dollar side is those
 * dollars, the token side what they buy at the price. `null` when no pool
 * has both sides. The other side of each pool is counted as if it were USDC.
 */
export function depth(mint: string, decimals: number, body: Json): Depth | null {
  const usable = [];
  for (const resource of Array.isArray(body?.data) ? body.data : []) {
    const a = resource?.attributes ?? {};
    const [base, quote] = [related(resource, "base_token"), related(resource, "quote_token")];
    const [baseUsd, quoteUsd] = [number(a.base_token_liquidity_usd), number(a.quote_token_liquidity_usd)];
    const side = base === mint ? { token: baseUsd, other: quoteUsd, price: number(a.base_token_price_usd) } : quote === mint ? { token: quoteUsd, other: baseUsd, price: number(a.quote_token_price_usd) } : null;
    if (!side || !side.token || !side.other || !side.price || side.token <= 0 || side.other <= 0 || side.price <= 0) continue;
    const percent = number(a.pool_fee_percentage);
    usable.push({
      address: typeof a.address === "string" ? a.address : String(resource.id ?? ""),
      name: typeof a.name === "string" ? a.name : null,
      dex: related(resource, "dex"),
      dollars: side.other,
      priceUsd: side.price,
      feeBps: percent !== null && percent >= 0 && percent < 100 ? Math.round(percent * 100) : DEFAULT_FEE_BPS,
    });
  }
  usable.sort((x, y) => y.dollars - x.dollars);
  const pools = usable.slice(0, MAX_POOLS);
  const dollars = pools.reduce((sum, p) => sum + p.dollars, 0);
  const price = pools.reduce((sum, p) => sum + p.priceUsd * p.dollars, 0) / dollars;
  const [rToken, rUsdc] = [Math.floor((dollars / price) * 10 ** decimals), Math.floor(dollars * 1_000_000)];
  if (!(rToken >= 1) || !(rUsdc >= 1)) return null;
  const [token, usdc] = [BigInt(rToken), BigInt(rUsdc)];
  return {
    rToken: token.toString(),
    rUsdc: usdc.toString(),
    feeBps: Math.floor(pools.reduce((sum, p) => sum + p.feeBps * p.dollars, 0) / dollars + 1e-9), // 1e-9: floating point gives 30 * d / d as 29.999999999999996 for some d
    midPx: ((usdc * PX_SCALE) / token).toString(),
    pools,
    attribution: ATTRIBUTION,
  };
}

/** Fixed, six-decimal Solana mints and direct USDC pools. No user-defined upstream URLs. */
export const JUP = { name: "Jupiter", symbol: "JUP", decimals: 6, mint: "JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN" };
export const JUP_POOLS = [
  "4Ui9QdDNuUaAGqCPcDSp191QrixLzQiLxJ1Gnqvz3szP",
  "HfgjZDmexhFVD28Vkb1NbQwWeXP3uDcVTLPjSGHmRHhL",
  "Et6HnPjetV8AzmxNAfzKJ6ax5VM82ZB7phY465Ns5iZW",
];
export const PRCL = { name: "Parcl", symbol: "PRCL", decimals: 6, mint: "4LLbsb5ReP3yEtYzmXewyGjcir5uXtKFURtaEUVC2AHs" };
export const PRCL_POOLS = ["7AhWSjMiXtxgZ6tB39V65sF3Rguv6arkbLWyk2v9MxRV"];
export const TOKENS = { JUP, PRCL };
export const POOLS = { JUP: JUP_POOLS, PRCL: PRCL_POOLS };
export type MarketSymbol = keyof typeof TOKENS;
export const isMarketSymbol = (key: unknown): key is MarketSymbol => typeof key === "string" && Object.hasOwn(TOKENS, key);
export const QUOTE_LIFETIME = 180;
/** One CoinGecko answer is reused for at most this long per Cloudflare location (the entry, `deploy/cloudflare/worker.mjs`; the Worker's tests hold the two together). */
export const MARKET_CACHE_SECONDS = 90;
export type Snapshot = Depth & typeof JUP & { asOf: number; netBuyUsd: number; flow: string };

function snapshot(symbol: MarketSymbol, rows: Json[], asOf: number): Snapshot | null {
  const token = TOKENS[symbol];
  const pools = new Map<string, Json>();
  for (const pool of rows) {
    const a = pool?.attributes;
    if (pools.has(a.address) ||
        pool.relationships?.base_token?.data?.id !== "solana_" + token.mint ||
        pool.relationships?.quote_token?.data?.id !== "solana_EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v") return null;
    if (![a.base_token_price_usd, a.base_token_liquidity_usd, a.quote_token_liquidity_usd, a.net_buy_volume_usd?.m5]
        .every(x => typeof x === "string" && /^-?\d+(\.\d+)?$/.test(x) && Number.isFinite(Number(x)))) return null;
    pools.set(a.address, pool);
  }
  const estimate = depth(token.mint, token.decimals, {data: [...pools.values()]});
  if (!estimate || !Number.isSafeInteger(asOf)) return null;
  const mid = Number(estimate.midPx) / 1e9;
  if (!mid || estimate.pools.some(p => Math.abs(p.priceUsd / mid - 1) > 0.05)) return null;
  const netBuyUsd = estimate.pools.reduce((total, p) => total + Number(pools.get(p.address)!.attributes.net_buy_volume_usd.m5), 0);
  const flow = Math.floor(Math.max(0, netBuyUsd) / mid * 1e6);
  if (!Number.isSafeInteger(flow) || !Number.isFinite(netBuyUsd)) return null;
  return { ...token, ...estimate, asOf, netBuyUsd, flow: String(flow) };
}

/** One upstream response, separate reserves and flow. A missing or bad market
 * disables only its own estimates. Unknown pool addresses invalidate the batch. */
export function marketBatch(body: Json, asOf: number) {
  const rows: Record<MarketSymbol, Json[]> = { JUP: [], PRCL: [] };
  for (const row of Array.isArray(body?.data) ? body.data : []) {
    const address = row?.attributes?.address;
    if (JUP_POOLS.includes(address)) rows.JUP.push(row);
    else if (PRCL_POOLS.includes(address)) rows.PRCL.push(row);
    else return null;
  }
  const quotes = { JUP: snapshot("JUP", rows.JUP, asOf), PRCL: snapshot("PRCL", rows.PRCL, asOf) };
  return quotes.JUP || quotes.PRCL ? { asOf, quotes } : null;
}
