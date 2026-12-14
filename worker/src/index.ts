/**
 * Broker's Worker, as a function of its request, its bindings and the
 * outside world. It runs only for `/rpc` and `/v1/*`; pages are static files.
 * The routes, their limits and their shapes are in `worker/CONTRACT.md`.
 * `GET /v1/market` (CoinGecko, mainnet reference) lives in the entry,
 * `deploy/cloudflare/worker.mjs`, because it uses the Cache API.
 */
import { isMint } from "./coingecko.ts";
import { MAX_TX_BODY, screen } from "./rpc.ts";

/** A Cloudflare rate-limit binding: approximate, per location. */
interface Limit {
  limit(options: { key: string }): Promise<{ success: boolean }>;
}

export interface Env {
  /** The seller agent's API, e.g. `https://api.ansht.in/broker`. */
  BROKER_API_URL: string;
  /** The house agent's API (bids and the faucet), e.g. `https://api.ansht.in/broker/house`. */
  BROKER_HOUSE_API_URL: string;
  /** The same value as the VM's `WORKER_SERVICE_TOKEN`. */
  SERVICE_TOKEN?: string;
  BROKER_PROGRAM_ID: string;
  SOLANA_RPC_URL: string;
  SOLANA_RPC_FALLBACK_URL?: string;
  WATCH: { get(key: string, type: "json"): Promise<unknown>; put(key: string, value: string): Promise<void> };
  RPC_LIMIT: Limit;
  API_LIMIT: Limit;
  FAUCET_LIMIT: Limit;
}

export interface Deps {
  fetch: (input: string, init?: RequestInit) => Promise<Response>;
  /** Milliseconds. */
  now: () => number;
  /** `200` answers, per isolate, oldest first. */
  cache: Map<string, { until: number; body: string }>;
}

const JSON_TYPE = { "content-type": "application/json" };
const NO_STORE = { ...JSON_TYPE, "cache-control": "no-store" };
const refuse = (status: number, error: string, extra: Record<string, unknown> = {}, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify({ error, ...extra }), { status, headers: { ...NO_STORE, ...headers } });

const overLimit = async (limit: Limit, request: Request) => !(await limit.limit({ key: request.headers.get("cf-connecting-ip") ?? "unknown" })).success;
const TOO_MANY = "too many requests; try again in a minute";

/** The body as text, or `null` when it is longer than `max` bytes. Stops reading at the limit. */
async function body(request: Request, max: number): Promise<string | null> {
  if (Number(request.headers.get("content-length") ?? 0) > max) return null;
  const reader = request.body?.getReader();
  if (!reader) return "";
  const bytes = new Uint8Array(max);
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return new TextDecoder().decode(bytes.subarray(0, size));
    if (size + value.length > max) {
      await reader.cancel();
      return null;
    }
    bytes.set(value, size);
    size += value.length;
  }
}

async function rpc(request: Request, env: Env, deps: Deps): Promise<Response> {
  const error = (status: number, code: number, message: string, id: unknown = null, headers: Record<string, string> = {}) =>
    new Response(JSON.stringify({ jsonrpc: "2.0", id, error: { code, message } }), { status, headers: { ...NO_STORE, ...headers } });
  if (request.method !== "POST") return error(405, -32600, "POST a JSON-RPC call");
  if (await overLimit(env.RPC_LIMIT, request)) return error(429, -32005, TOO_MANY, null, { "retry-after": "60" });
  const text = await body(request, MAX_TX_BODY);
  if (text === null) return error(413, -32600, "the request is too large");
  const { id, refusal } = screen(text, env.BROKER_PROGRAM_ID);
  if (refusal) return error(refusal.status, refusal.code, refusal.message, id);
  for (const url of [env.SOLANA_RPC_URL, env.SOLANA_RPC_FALLBACK_URL]) {
    if (!url) continue;
    try {
      const upstream = await deps.fetch(url, { method: "POST", headers: JSON_TYPE, body: text, signal: AbortSignal.timeout(10_000) });
      if (upstream.status !== 429 && upstream.status < 500) return new Response(upstream.body, { status: upstream.status, headers: NO_STORE });
    } catch {
      // Try the next one.
    }
  }
  return error(502, -32000, "the devnet RPC is not reachable", id);
}

type Upstream = "seller" | "house";

/**
 * One call to an agent on the VM. Its JSON answers pass through with their
 * status. No answer, or one that is not JSON (the reverse proxy's page when
 * the unit is down), is a 502 naming the side that failed.
 */
async function agent(who: Upstream, path: string, init: RequestInit, timeoutMs: number, env: Env, deps: Deps): Promise<Response> {
  const down = (error: string) => refuse(502, error, { upstream: who });
  const base = who === "seller" ? env.BROKER_API_URL : env.BROKER_HOUSE_API_URL;
  let upstream: Response;
  let text: string;
  try {
    upstream = await deps.fetch(`${base.replace(/\/+$/, "")}${path}`, { ...init, headers: { ...JSON_TYPE, "x-service-token": env.SERVICE_TOKEN ?? "" }, signal: AbortSignal.timeout(timeoutMs) });
    text = await upstream.text();
  } catch {
    return down(`the ${who} agent is not reachable`);
  }
  if (upstream.status === 401) return down(`the ${who} agent refused the Worker's service token`);
  if (!upstream.headers.get("content-type")?.includes("json")) return down(`the ${who} agent is not reachable`);
  return new Response(text, { status: upstream.status, headers: NO_STORE });
}

/** A `200` answer of `build`, reused for `seconds`. Anything else is passed on and not kept. */
async function cached(key: string, seconds: number, deps: Deps, build: () => Promise<Response>): Promise<Response> {
  const now = deps.now();
  for (const [id, entry] of deps.cache) if (entry.until <= now) deps.cache.delete(id);
  let entry = deps.cache.get(key);
  if (!entry) {
    const fresh = await build();
    if (fresh.status !== 200) return fresh;
    entry = { until: deps.now() + seconds * 1000, body: await fresh.text() };
    deps.cache.set(key, entry);
  }
  return new Response(entry.body, { headers: { ...JSON_TYPE, "cache-control": `public, max-age=${Math.max(0, Math.ceil((entry.until - deps.now()) / 1000))}` } });
}

export const HEARTBEAT_KEY = "agent-heartbeat-v1";
const HEARTBEAT_ROWS = 12;

interface Beat {
  reachable: boolean;
  alive: boolean;
  status: number | null;
  last_tick_at: number | null;
}
export interface HeartbeatRow {
  /** Unix seconds. */
  at: number;
  seller: Beat;
  house: Beat;
}

/** The cron: one look at both agents' `/status`, kept with the 11 looks before it. */
export async function heartbeat(env: Env, deps: Deps): Promise<void> {
  const at = Math.floor(deps.now() / 1000);
  const look = async (who: Upstream): Promise<Beat> => {
    const answer = await agent(who, "/status", { method: "GET" }, 8_000, env, deps);
    // A 502 carrying `upstream` is this Worker saying the agent did not answer.
    const status = await answer.json().catch(() => null) as { upstream?: string; last_tick_at?: unknown; tick_seconds?: unknown } | null;
    if (answer.status !== 200 || !status) return { reachable: false, alive: false, status: status?.upstream ? null : answer.status, last_tick_at: null };
    const tick = typeof status.last_tick_at === "number" ? status.last_tick_at : null;
    const every = typeof status.tick_seconds === "number" ? status.tick_seconds : 15;
    return { reachable: true, alive: tick !== null && at - tick < 4 * every, status: 200, last_tick_at: tick };
  };
  const [seller, house] = await Promise.all([look("seller"), look("house")]);
  const before = (await env.WATCH.get(HEARTBEAT_KEY, "json").catch(() => null)) as HeartbeatRow[] | null;
  await env.WATCH.put(HEARTBEAT_KEY, JSON.stringify([{ at, seller, house }, ...(Array.isArray(before) ? before : [])].slice(0, HEARTBEAT_ROWS)));
}

/** When the unbroken run of not-alive rows ending at the newest began; `null` when the newest is alive. Rows are newest first. */
export function downSince(rows: HeartbeatRow[], who: Upstream): number | null {
  let since: number | null = null;
  for (const row of rows) {
    if (row[who].alive) break;
    since = row.at;
  }
  return since;
}

async function route(request: Request, env: Env, deps: Deps): Promise<Response> {
  const url = new URL(request.url);
  if (url.pathname === "/rpc") return rpc(request, env, deps);
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "v1") return refuse(404, "not found");
  const path = parts.slice(1).join("/");
  const method = (wanted: string) => (request.method === wanted ? null : refuse(405, "method not allowed"));

  if (path === "faucet") {
    const wrong = method("POST");
    if (wrong) return wrong;
    if (!env.SERVICE_TOKEN) return refuse(503, "the faucet is not configured");
    if (await overLimit(env.FAUCET_LIMIT, request)) return refuse(429, TOO_MANY, {}, { "retry-after": "60" });
    const text = await body(request, 256);
    if (text === null) return refuse(413, "the request is too large");
    let address: unknown;
    try {
      address = JSON.parse(text)?.address;
    } catch {
      // Refused below.
    }
    if (typeof address !== "string" || !isMint(address)) return refuse(400, "an address is needed");
    // The agent waits up to 45 seconds for the kit's transaction to confirm.
    return agent("house", "/faucet", { method: "POST", body: JSON.stringify({ address }) }, 60_000, env, deps);
  }

  if (path === "heartbeat") {
    const wrong = method("GET");
    if (wrong) return wrong;
    return cached("heartbeat", 30, deps, async () => {
      const stored = await env.WATCH.get(HEARTBEAT_KEY, "json");
      const rows = (Array.isArray(stored) ? stored : []) as HeartbeatRow[];
      return new Response(JSON.stringify({ interval_seconds: 300, rows, seller_down_since: downSince(rows, "seller"), house_down_since: downSince(rows, "house") }));
    });
  }

  // Everything else is a read from an agent: [who, the agent's path, seconds reused].
  let read: [Upstream, string, number] | null = null;
  const [, id, tail] = parts.slice(1);
  if (path === "agent/status") read = ["seller", "/status", 10];
  else if (path === "markets") read = ["seller", "/markets", 10];
  else if (path === "house/status") read = ["house", "/status", 10];
  else if (path === "activity") {
    const limit = url.searchParams.get("limit");
    if (limit !== null && !(/^\d{1,3}$/.test(limit) && Number(limit) >= 1 && Number(limit) <= 200)) return refuse(400, "limit is a number from 1 to 200");
    read = ["seller", limit === null ? "/activity" : `/activity?limit=${Number(limit)}`, 10];
  } else if (parts[1] === "mandates" && parts.length === 4 && (tail === "decisions" || tail === "report" || tail === "trail")) {
    if (!isMint(id)) return refuse(400, "not a mandate address");
    read = ["seller", `/mandates/${id}/${tail}`, tail === "trail" ? 15 : 10];
  }
  if (!read) return refuse(404, "not found");
  const wrong = method("GET");
  if (wrong) return wrong;
  const [who, upstreamPath, seconds] = read;
  // The limit guards the VM, so it counts only the requests that reach it: a reused answer is free.
  return cached(`${who}${upstreamPath}`, seconds, deps, async () =>
    (await overLimit(env.API_LIMIT, request)) ? refuse(429, TOO_MANY, {}, { "retry-after": "60" }) : agent(who, upstreamPath, { method: "GET" }, 8_000, env, deps));
}

export async function handle(request: Request, env: Env, deps: Deps): Promise<Response> {
  try {
    return await route(request, env, deps);
  } catch {
    // Never the error itself: it may quote an upstream URL.
    return refuse(500, "something went wrong");
  }
}
