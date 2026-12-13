// Read-only market data. There is no RPC, signing or custody route.
import { PRO_BASE, JUP_POOLS, jupSnapshot, QUOTE_LIFETIME } from "./coingecko.ts";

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

const endpoint = PRO_BASE + "onchain/networks/solana/pools/multi/" + JUP_POOLS.join(",")
  + "?include_composition=true&include_volume_breakdown=true";
const now = () => Math.floor(Date.now() / 1000);
const unavailable = () => json({error: "JUP market data is unavailable. Please retry."}, 503);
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
  const quote = jupSnapshot(await response.json(), asOf);
  if (!quote || now() - asOf >= QUOTE_LIFETIME) throw Error("No current pool depth");
  const ttl = Math.min(90, asOf + QUOTE_LIFETIME - now());
  await caches.default.put(cacheKey, Response.json(quote, {
    headers: {"cache-control":"public, max-age=" + ttl},
  })).catch(() => {});
  return quote;
}

async function market(request, key) {
  if (!key) return unavailable();
  const cacheKey = new URL("/__cache/jup-usdc-v1", request.url).href;
  const cached = await caches.default.match(cacheKey);
  if (cached) {
    const quote = await cached.json();
    if (now() - quote.asOf < QUOTE_LIFETIME) return json(quote);
  }
  if (now() < retryAt) return unavailable();
  // Concurrent requests in one isolate share the parsed numbers, never a response stream.
  pending ??= readMarket(key, cacheKey).catch(() => {
    retryAt = now() + 20;
    return null;
  }).finally(() => { pending = undefined; });
  const quote = await pending;
  return quote ? json(quote) : unavailable();
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const path = url.pathname.replace(/\/+$/, "") || "/";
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
