// Read-only market data. There is no RPC, signing or custody route.
import { observe } from "../../worker/src/watch.ts";
import { PRO_BASE, POOLS, isMarketSymbol, marketBatch, QUOTE_LIFETIME } from "./coingecko.ts";

const pages = new Map([
  ["/", "home"], ["/new", "new"], ["/m/practice", "practice"], ["/m/practice/report", "practice-report"],
]);
const csp = "default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
const headers = {
  "Cache-Control": "no-store, no-transform",
  "Content-Security-Policy": csp,
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "no-referrer",
};
const empty = status => new Response(null, {status, headers});
const json = (value, status = 200) => Response.json(value, {status, headers});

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

const halfHour = 1800;
async function history(store) {
  const entries = await store.get("watch-v1", "json") ?? [];
  return entries.filter(item => item.asOf <= now() && item.asOf > now() - halfHour);
}

export default {
  async scheduled(event, env) {
    const batch = await readMarket(env.COINGECKO_API_KEY, "https://broker.ansht.in/__cache/solana-usdc-v2");
    const fresh = Object.values(batch.quotes).filter(Boolean).map(observe);
    const previous = await history(env.WATCH);
    const rows = [...fresh,...previous.filter(row =>
      !fresh.some(q => q.symbol === row.symbol && q.asOf === row.asOf))];
    await env.WATCH.put("watch-v1", JSON.stringify(rows.slice(0,12)), { expirationTtl: halfHour });
  },
  async fetch(request, env) {
    const url = new URL(request.url);
    const path = url.pathname.replace(/\/+$/, "") || "/";
    if (path === "/v1/watch") {
      if (request.method !== "GET") return empty(405);
      if (!env.WATCH) return unavailable();
      return json({ decisions:await history(env.WATCH), attribution:"Data by CoinGecko API and GeckoTerminal" });
    }
    if (path === "/v1/market") return request.method === "GET" ? market(request, env.COINGECKO_API_KEY) : empty(405);
    if (request.method !== "GET" && request.method !== "HEAD") return empty(405);
    if (path === "/favicon.ico") return empty(204);
    if (path.startsWith("/_next/static/") || path === "/LICENSE" || path === "/Montserrat-OFL.txt") {
      return env.ASSETS.fetch(request);
    }
    const name = pages.get(path);
    if (!name) return empty(404);
    if (request.headers.has("next-router-segment-prefetch")) return empty(204);
    const rsc = request.headers.get("rsc") === "1";
    const asset = new URL("/pages/" + name + (rsc ? ".rsc" : ".html"), url);
    const page = await env.ASSETS.fetch(asset);
    if (page.status !== 200) return empty(500);
    return new Response(request.method === "HEAD" ? null : page.body, {
      headers: {...headers, Vary: "RSC", "Content-Type": (rsc ? "text/x-component" : "text/html") + "; charset=utf-8"},
    });
  },
};
