/**
 * Broker's Worker: the only holder of the CoinGecko key, and the door
 * between the app and the agent.
 *
 * | Route | Who | What |
 * | --- | --- | --- |
 * | `GET /v1/token/:mint` | anyone | name, symbol, decimals, price |
 * | `GET /v1/pools/:mint?decimals=` | anyone | the token's pools as one pool, for the "dumping now" panel (two upstream reads) |
 * | `GET /v1/chart/:mint` | anyone | the market line of the report: 15-minute closes of the token's deepest pool, about a day |
 * | `GET /v1/cg/*` | the agent (service token) | CoinGecko's onchain endpoints |
 * | `POST /v1/parse` | a logged-in person (Privy token) | the agent reads a sentence into the mandate form |
 * | `GET /v1/mandates/:id/decisions`, `.../report` | anyone | the agent's log and report for a mandate |
 */
import { sameSecret, verifyPrivyToken } from "./auth.ts";
import { DISPLAY_TTL_MS, PRO_BASE, candidates, chart, depth, isMint, proxyPath, tokenDisplay } from "./coingecko.ts";

export interface Env {
  COINGECKO_API_KEY: string;
  /** Shared with the agent, in both directions. */
  SERVICE_TOKEN: string;
  /** Where the agent's API listens, e.g. `https://broker-api.example`. */
  AGENT_ORIGIN: string;
  /** Privy's verification key for the app (PEM). */
  PRIVY_VERIFICATION_KEY: string;
  PRIVY_APP_ID: string;
  /** The app's origin, for CORS. */
  APP_ORIGIN?: string;
}

export interface Deps {
  fetch: (input: string, init?: RequestInit) => Promise<Response>;
  /** Milliseconds. */
  now: () => number;
  /** Display answers, per isolate, for `DISPLAY_TTL_MS`. */
  cache: Map<string, { at: number; body: string }>;
}

const NETWORK = "solana";

function json(body: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json", ...headers } });
}
const refuse = (status: number, error: string) => json({ error }, status, { "cache-control": "no-store" });

async function coingecko(path: string, search: string, env: Env, deps: Deps): Promise<Response> {
  return deps.fetch(`${PRO_BASE}${path}${search}`, { headers: { "x-cg-pro-api-key": env.COINGECKO_API_KEY, accept: "application/json" } });
}

/** An upstream read for display: the body, or the refusal to pass on. */
async function read(path: string, search: string, env: Env, deps: Deps): Promise<any> {
  const upstream = await coingecko(path, search, env, deps);
  if (upstream.status === 404) return refuse(404, "CoinGecko does not know this token");
  if (!upstream.ok) return refuse(502, `the data source answered ${upstream.status}`);
  return upstream.json();
}

/**
 * A display answer: reused for 30 seconds, then built again by `build`,
 * which returns the shaped body, `null` for nothing to show, or a refusal.
 * Refusals are passed on and never cached.
 */
async function display(key: string, build: () => Promise<unknown>, deps: Deps): Promise<Response> {
  const headers = { "cache-control": `public, max-age=${DISPLAY_TTL_MS / 1000}` };
  const now = deps.now();
  for (const [id, entry] of deps.cache) {
    if (now - entry.at < DISPLAY_TTL_MS) break;
    deps.cache.delete(id);
  }
  const cached = deps.cache.get(key);
  if (cached) return new Response(cached.body, { headers: { "content-type": "application/json", "cache-control": `public, max-age=${Math.floor((cached.at + DISPLAY_TTL_MS - now) / 1000)}` } });
  const shaped = await build();
  if (shaped instanceof Response) return shaped;
  if (shaped === null) return refuse(404, "no pool of this token has liquidity on both sides");
  const body = JSON.stringify(shaped);
  // Updating a concurrently filled key must keep the map ordered by insertion time.
  deps.cache.delete(key);
  deps.cache.set(key, { at: deps.now(), body });
  return new Response(body, { headers: { "content-type": "application/json", ...headers } });
}

/** Forwards to the agent with the service token; the caller's own headers are not passed on. */
async function agent(path: string, init: RequestInit, env: Env, deps: Deps): Promise<Response> {
  let upstream: Response;
  try {
    upstream = await deps.fetch(`${env.AGENT_ORIGIN.replace(/\/$/, "")}${path}`, { ...init, headers: { "content-type": "application/json", "x-service-token": env.SERVICE_TOKEN } });
  } catch {
    return refuse(502, "the agent is not reachable");
  }
  return new Response(await upstream.text(), { status: upstream.status, headers: { "content-type": "application/json", "cache-control": "no-store" } });
}

async function route(request: Request, env: Env, deps: Deps): Promise<Response> {
  const url = new URL(request.url);
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "v1") return refuse(404, "not found");
  const [, resource, id, tail] = parts;

  if (resource === "cg") {
    if (request.method !== "GET") return refuse(405, "method not allowed");
    // The agent's CoinGecko client sends its key header; here that is the service token.
    if (!sameSecret(request.headers.get("x-cg-pro-api-key"), env.SERVICE_TOKEN)) return refuse(401, "unauthorised");
    const path = proxyPath(url.pathname);
    if (!path) return refuse(403, "this path is not proxied");
    const upstream = await coingecko(path, url.search, env, deps);
    const headers: Record<string, string> = { "content-type": "application/json", "cache-control": "no-store" };
    const retry = upstream.headers.get("retry-after");
    if (retry) headers["retry-after"] = retry;
    return new Response(await upstream.text(), { status: upstream.status, headers });
  }

  if (resource === "token" && id && !tail) {
    if (request.method !== "GET") return refuse(405, "method not allowed");
    if (!isMint(id)) return refuse(400, "not a token address");
    return display(`token:${id}`, async () => {
      const body = await read(`onchain/networks/${NETWORK}/tokens/${id}`, "", env, deps);
      return body instanceof Response ? body : tokenDisplay(id, body);
    }, deps);
  }

  if (resource === "pools" && id && !tail) {
    if (request.method !== "GET") return refuse(405, "method not allowed");
    const decimals = Number(url.searchParams.get("decimals"));
    if (!isMint(id) || !Number.isInteger(decimals) || decimals < 0 || decimals > 18 || url.searchParams.get("decimals") === null) return refuse(400, "a token address and its decimals are needed");
    // Two reads: the token's pool list names the pools, `pools/multi` has
    // their composition (the list has none).
    return display(`pools:${id}:${decimals}`, async () => {
      const listed = await read(`onchain/networks/${NETWORK}/tokens/${id}/pools`, "?page=1", env, deps);
      if (listed instanceof Response) return listed;
      const addresses = candidates(listed);
      if (addresses.length === 0) return null;
      const detailed = await read(`onchain/networks/${NETWORK}/pools/multi/${addresses.join(",")}`, "?include_composition=true", env, deps);
      return detailed instanceof Response ? detailed : depth(id, decimals, detailed);
    }, deps);
  }

  if (resource === "chart" && id && !tail) {
    if (request.method !== "GET") return refuse(405, "method not allowed");
    if (!isMint(id)) return refuse(400, "not a token address");
    return display(`chart:${id}`, async () => {
      const listed = await read(`onchain/networks/${NETWORK}/tokens/${id}/pools`, "?page=1", env, deps);
      if (listed instanceof Response) return listed;
      const [deepest] = candidates(listed);
      if (!deepest) return refuse(404, "CoinGecko lists no pool of this token");
      // `token=<mint>` prices the candles in this token whichever side of the pool it is.
      const body = await read(`onchain/networks/${NETWORK}/pools/${deepest}/ohlcv/minute`, `?aggregate=15&limit=100&currency=usd&token=${id}`, env, deps);
      return body instanceof Response ? body : chart(deepest, body);
    }, deps);
  }

  if (resource === "parse" && !id) {
    if (request.method !== "POST") return refuse(405, "method not allowed");
    const token = /^Bearer (.+)$/.exec(request.headers.get("authorization") ?? "")?.[1] ?? "";
    if (!(await verifyPrivyToken(token, env.PRIVY_VERIFICATION_KEY, env.PRIVY_APP_ID, Math.floor(deps.now() / 1000)))) return refuse(401, "log in first");
    const text = await request.text();
    if (text.length > 4_000) return refuse(413, "the instruction is too long");
    let body: { text?: unknown; mint?: unknown; decimals?: unknown };
    try {
      body = JSON.parse(text);
    } catch {
      return refuse(400, "the request is not JSON");
    }
    if (typeof body.text !== "string" || typeof body.mint !== "string" || !isMint(body.mint) || !Number.isInteger(body.decimals)) return refuse(400, "text, mint and decimals are needed");
    return agent("/parse", { method: "POST", body: JSON.stringify({ text: body.text, mint: body.mint, decimals: body.decimals }) }, env, deps);
  }

  if (resource === "mandates" && id && (tail === "decisions" || tail === "report") && parts.length === 4) {
    if (request.method !== "GET") return refuse(405, "method not allowed");
    if (!isMint(id)) return refuse(400, "not a mandate address");
    return agent(`/mandates/${id}/${tail}`, { method: "GET" }, env, deps);
  }

  return refuse(404, "not found");
}

/** The whole Worker as a function of its request, its secrets and the outside world. */
export async function handle(request: Request, env: Env, deps: Deps): Promise<Response> {
  const cors: Record<string, string> = env.APP_ORIGIN
    ? { "access-control-allow-origin": env.APP_ORIGIN, "access-control-allow-headers": "authorization, content-type", "access-control-allow-methods": "GET, POST, OPTIONS", vary: "origin" }
    : {};
  if (request.method === "OPTIONS") return new Response(null, { status: 204, headers: cors });
  let response: Response;
  try {
    response = await route(request, env, deps);
  } catch {
    // Never the error itself: it may quote an upstream URL.
    response = refuse(500, "something went wrong");
  }
  for (const [name, value] of Object.entries(cors)) response.headers.set(name, value);
  return response;
}

const cache: Deps["cache"] = new Map();

export default {
  fetch: (request: Request, env: Env) => handle(request, env, { fetch: (input, init) => fetch(input, init), now: () => Date.now(), cache }),
};
