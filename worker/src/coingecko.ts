/**
 * CoinGecko for the Worker: the proxy the agent polls through, and the two
 * display reads the app makes. The API key lives here and nowhere else.
 *
 * Nothing is stored: answers are kept in this isolate's memory for at most
 * 30 seconds, and every display answer carries the attribution line.
 */

export const ATTRIBUTION = "Powered by CoinGecko";
export const PRO_BASE = "https://pro-api.coingecko.com/api/v3/";
/** How long a display answer is reused, in milliseconds. */
export const DISPLAY_TTL_MS = 30_000;
/** Pools taken into the depth estimate: the deepest five, as the agent does. */
export const MAX_POOLS = 5;
/** Used for a pool that does not state its fee: 0.30%. */
export const DEFAULT_FEE_BPS = 30;
const PX_SCALE = 1_000_000_000n;

/** The agent may read only what it needs: the onchain endpoints. */
export function proxyPath(pathname: string): string | null {
  const path = pathname.replace(/^\/v1\/cg\//, "");
  if (path === pathname || path.includes("..") || path.includes("//")) return null;
  return /^onchain\/networks\/[a-z0-9-]+\/(tokens|pools)\/[A-Za-z0-9,_/-]+$/.test(path) ? path : null;
}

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

export interface TokenDisplay {
  mint: string;
  name: string | null;
  symbol: string | null;
  decimals: number | null;
  priceUsd: number | null;
  image: string | null;
  attribution: string;
}

/** `/onchain/networks/solana/tokens/{mint}` as what the form shows. */
export function tokenDisplay(mint: string, body: Json): TokenDisplay {
  const a = body?.data?.attributes ?? {};
  return {
    mint,
    name: typeof a.name === "string" ? a.name : null,
    symbol: typeof a.symbol === "string" ? a.symbol : null,
    decimals: Number.isInteger(a.decimals) ? a.decimals : null,
    priceUsd: number(a.price_usd),
    image: typeof a.image_url === "string" && a.image_url.startsWith("https://") ? a.image_url : null,
    attribution: ATTRIBUTION,
  };
}

export interface Depth {
  /** Token atoms, as a decimal string. */
  rToken: string;
  /** USDC atoms, as a decimal string. */
  rUsdc: string;
  feeBps: number;
  /** USDC atoms per 1e9 token atoms. */
  midPx: string;
  pools: { address: string; name: string | null; dex: string | null; tokens: number; dollars: number; feeBps: number }[];
  attribution: string;
}

/**
 * The pools of `mint` as one constant-product pool: the same sum the agent
 * makes (`agent/src/depth.rs`). `null` when no pool has both sides. The
 * other side of each pool is counted in dollars as if it were USDC.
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
      tokens: side.token / side.price,
      dollars: side.other,
      feeBps: percent !== null && percent >= 0 && percent < 100 ? Math.round(percent * 100) : DEFAULT_FEE_BPS,
    });
  }
  usable.sort((x, y) => y.dollars - x.dollars);
  const pools = usable.slice(0, MAX_POOLS);
  const tokens = pools.reduce((sum, p) => sum + p.tokens, 0);
  const dollars = pools.reduce((sum, p) => sum + p.dollars, 0);
  const [rToken, rUsdc] = [Math.floor(tokens * 10 ** decimals), Math.floor(dollars * 1_000_000)];
  if (!(rToken >= 1) || !(rUsdc >= 1)) return null;
  const [token, usdc] = [BigInt(rToken), BigInt(rUsdc)];
  return {
    rToken: token.toString(),
    rUsdc: usdc.toString(),
    feeBps: Math.floor(pools.reduce((sum, p) => sum + p.feeBps * p.dollars, 0) / dollars),
    midPx: ((usdc * PX_SCALE) / token).toString(),
    pools,
    attribution: ATTRIBUTION,
  };
}
