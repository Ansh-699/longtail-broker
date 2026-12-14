// The one deployed Worker. It runs only for /rpc and /v1/* (wrangler.json's
// run_worker_first); every page and asset is a static file it never sees.
// Routes and shapes: ../../worker/CONTRACT.md.
import { handle, heartbeat } from "../../worker/src/index.ts";
import { PRO_BASE, POOLS, isMarketSymbol, marketBatch, QUOTE_LIFETIME } from "../../worker/src/coingecko.ts";

const headers = { "Cache-Control": "no-store", "X-Content-Type-Options": "nosniff" };
const empty = status => new Response(null, {status, headers});
const json = (value, status = 200) => Response.json(value, {status, headers});

// GET /v1/market: mainnet JUP and PRCL from CoinGecko, a reference only.
const endpoint = PRO_BASE + "onchain/networks/solana/pools/multi/" + Object.values(POOLS).flat().join(",")
  + "?include_composition=true&include_volume_breakdown=true";
const now = () => Math.floor(Date.now() / 1000);
const unavailable = () => json({error: "Market data is unavailable. Please retry."}, 503);
let pending;
let retryAt = 0;

async function readMarket(key, cacheKey) {
  const response = await fetch(endpoint, {
    headers: {"x-cg-pro-api-key":key, accept:"application/json"},
    signal: AbortSignal.timeout(8_000), redirect:"manual",
  });
  if (!response.ok) throw Error("Market unavailable");
  // HTTP observation time, not the time of the last swap.
  const asOf = Math.min(Math.floor(Date.parse(response.headers.get("date")) / 1000),
    now() - Number(response.headers.get("age") || 0));
  const batch = marketBatch(await response.json(), asOf);
  if (!batch || now() - asOf >= QUOTE_LIFETIME) throw Error("No current pool depth");
  const ttl = Math.min(90, asOf + QUOTE_LIFETIME - now());
  await caches.default.put(cacheKey, Response.json(batch, {
    headers: {"cache-control":"public, max-age=" + ttl},
  })).catch(() => {});
  return batch;
}

async function market(request, key) {
  const params = new URL(request.url).searchParams;
  const symbol = params.get("symbol") ?? "JUP";
  if (!isMarketSymbol(symbol) || params.getAll("symbol").length > 1) return empty(400);
  if (!key) return unavailable();
  const select = batch => batch?.quotes[symbol] ? json(batch.quotes[symbol]) : unavailable();
  const cacheKey = new URL("/__cache/solana-usdc-v2", request.url).href;
  const cached = await caches.default.match(cacheKey);
  if (cached) {
    const batch = await cached.json();
    if (now() - batch.asOf < QUOTE_LIFETIME) return select(batch);
  }
  if (now() < retryAt) return unavailable();
  // Concurrent requests in one isolate share the parsed numbers, never a response stream.
  pending ??= readMarket(key, cacheKey).catch(() => {
    retryAt = now() + 20;
    return null;
  }).finally(() => { pending = undefined; });
  return select(await pending);
}

const deps = { fetch: (input, init) => fetch(input, init), now: () => Date.now(), cache: new Map() };

export default {
  scheduled(event, env, ctx) {
    ctx.waitUntil(heartbeat(env, deps));
  },
  async fetch(request, env) {
    if (new URL(request.url).pathname.replace(/\/+$/, "") === "/v1/market") {
      return request.method === "GET" ? market(request, env.COINGECKO_API_KEY) : empty(405);
    }
    const response = await handle(request, env, deps);
    response.headers.set("X-Content-Type-Options", "nosniff");
    return response;
  },
};
