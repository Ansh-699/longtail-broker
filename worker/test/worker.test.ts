import {
  AccountRole, address, appendTransactionMessageInstruction, blockhash, compileTransaction, createTransactionMessage,
  getBase64EncodedWireTransaction, pipe, setTransactionMessageFeePayer, setTransactionMessageLifetimeUsingBlockhash,
} from "@solana/kit";
import { describe, expect, it } from "vitest";

import { readFileSync } from "node:fs";

import { ATTRIBUTION, JUP, JUP_POOLS, MARKET_CACHE_SECONDS, PRCL, PRCL_POOLS, QUOTE_LIFETIME, marketBatch, depth, isMint } from "../src/coingecko.ts";
import { HEARTBEAT_KEY, downSince, handle, heartbeat, type Deps, type Env, type HeartbeatRow } from "../src/index.ts";
import { MAX_BODY, MAX_TX_BODY, callsProgram } from "../src/rpc.ts";

const MINT = "So11111111111111111111111111111111111111112";
const USDC = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
const MANDATE = "4WcySSkeZVin4mJucBobBSjJEjxtBAHsMGWehEW63NYE";
/** Stands for the Broker program. */
const PROGRAM = "7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw";
const SYSTEM = "11111111111111111111111111111111";
const WALLET = "9tx4seFJySyuKkR9TyJJYdrvejBnJWVDSwBSKFCxXFxk";
const NOW_MS = 1_800_000_000_000;
const NOW_S = NOW_MS / 1000;

/**
 * A pool as `pools/multi?include_composition=true` describes it: the field
 * names were checked against the live API on 10 Dec 2026
 * (`test/live.test.ts`); every value is invented.
 */
function pool(base: string, quote: string, tokens: number, price: number, dollars: number, extra: Record<string, unknown> = {}) {
  return {
    id: `solana_pool-${tokens}-${dollars}`,
    attributes: {
      address: `pool-${tokens}-${dollars}`,
      name: "THIN / USDC",
      base_token_price_usd: String(price),
      quote_token_price_usd: "1.0",
      base_token_liquidity_usd: String(tokens * price),
      quote_token_liquidity_usd: String(dollars),
      reserve_in_usd: String(tokens * price + dollars),
      pool_fee_percentage: null,
      ...extra,
    },
    relationships: { base_token: { data: { id: `solana_${base}` } }, quote_token: { data: { id: `solana_${quote}` } }, dex: { data: { id: "raydium" } } },
  };
}

describe("the CoinGecko side", () => {
  it("knows an address by its shape", () => {
    expect(isMint(MINT)).toBe(true);
    for (const bad of ["", "bonk", "0x1234567890123456789012345678901234567890", `${MINT}/..`, "l".repeat(40), MINT + MINT]) expect(isMint(bad), bad).toBe(false);
  });

  it("sums a token's pools into one, as the agent does", () => {
    // The same cases as agent/src/depth.rs.
    const one = depth(MINT, 9, { data: [pool(MINT, USDC, 10_000, 1, 10_000)] });
    expect(one).toMatchObject({ rToken: "10000000000000", rUsdc: "10000000000", feeBps: 30, midPx: "1000000", attribution: ATTRIBUTION });
    expect(one?.pools).toHaveLength(1);

    const two = depth(MINT, 9, { data: [pool(MINT, USDC, 10_000, 1, 10_000), pool(MINT, USDC, 5_000, 1.02, 5_100, { pool_fee_percentage: "1" })] });
    // Priced at (1.00 * 10,000 + 1.02 * 5,100) / 15,100; 15,100 dollars buy 14,998.68 tokens there.
    expect(two).toMatchObject({ rUsdc: "15100000000", feeBps: 53 });
    expect(Math.abs(Number(two!.midPx) - 1_006_754.97)).toBeLessThan(1);
    expect(Math.abs(Number(two!.rToken) - 14_998_684_383_000)).toBeLessThan(1_000_000);
  });

  it("gives back the fee a single pool states", () => {
    // PRCL's one pool as /v1/market answered at 21:00 UTC on 14 Dec 2026: 30 bps beside 12,571.248074071498 on the USDC side.
    // In floating point 30 * 12571.248074071498 / 12571.248074071498 is 29.999999999999996, which a bare floor shows as 29.
    const one = depth(MINT, 6, { data: [pool(MINT, USDC, 50_000, 0.25, 12571.248074071498, { pool_fee_percentage: "0.3" })] });
    expect(one?.pools).toMatchObject([{ dollars: 12571.248074071498, feeBps: 30 }]);
    expect(one?.feeBps).toBe(30);
  });

  it("prices a lopsided pool at its own price, with its dollars as the depth", () => {
    // 8,000 dollars of the token against 2,000 of USDC at 1.00: summing the token side would say 0.25.
    const lopsided = pool(MINT, USDC, 8_000, 1, 2_000);
    expect(depth(MINT, 9, { data: [lopsided] })).toMatchObject({ rToken: "2000000000000", rUsdc: "2000000000", midPx: "1000000" });
  });

  it("reads the token from either side, keeps the five deepest and skips empty pools", () => {
    // SOL/TOKEN: the token is the quote side, priced at 0.5.
    const quoted = pool("SoL", MINT, 100, 150, 15_000, { quote_token_price_usd: "0.5" });
    expect(depth(MINT, 6, { data: [quoted] })).toMatchObject({ rToken: "30000000000", rUsdc: "15000000000", midPx: "500000000" });

    const many = [1, 2, 3, 4, 5, 6, 7].map((i) => pool(MINT, USDC, 1_000 * i, 1, 1_000 * i));
    many.push(pool("Other", USDC, 1e9, 1, 1e9), pool(MINT, USDC, 0, 1, 1e9));
    const deep = depth(MINT, 9, { data: many });
    expect(deep?.pools).toHaveLength(5);
    expect(deep?.rUsdc).toBe("25000000000");
    expect(depth(MINT, 9, { data: [] })).toBeNull();
    expect(depth(MINT, 9, { data: [pool("Other", USDC, 1, 1, 1)] })).toBeNull();
    expect(depth(MINT, 9, {})).toBeNull();
  });
});

/** A wire transaction with one instruction that calls `program` and names `accounts`. */
function wire(version: "legacy" | 0, program: string, accounts: string[] = []): string {
  const message = pipe(
    createTransactionMessage({ version }),
    (m) => setTransactionMessageFeePayer(address(WALLET), m),
    (m) => setTransactionMessageLifetimeUsingBlockhash({ blockhash: blockhash(SYSTEM), lastValidBlockHeight: 0n }, m),
    (m) => appendTransactionMessageInstruction({ programAddress: address(program), accounts: accounts.map((a) => ({ address: address(a), role: AccountRole.READONLY })), data: new Uint8Array([1, 2, 3]) }, m),
  );
  return getBase64EncodedWireTransaction(compileTransaction(message));
}

/** A rate-limit binding that lets `allow` calls through, then refuses. */
function limiter(allow = Number.POSITIVE_INFINITY) {
  const keys: string[] = [];
  return { keys, limit: async ({ key }: { key: string }) => ({ success: keys.push(key) <= allow }) };
}

function kv() {
  const store = new Map<string, string>();
  return { store, get: async (key: string) => JSON.parse(store.get(key) ?? "null"), put: async (key: string, value: string) => void store.set(key, value) };
}

const env = (over: Partial<Env> = {}): Env => ({
  BROKER_API_URL: "https://vm.example/broker/",
  BROKER_HOUSE_API_URL: "https://vm.example/broker/house",
  SERVICE_TOKEN: "service-token-1",
  BROKER_PROGRAM_ID: PROGRAM,
  SOLANA_RPC_URL: "https://rpc-one.example/devnet",
  SOLANA_RPC_FALLBACK_URL: "https://rpc-two.example",
  WATCH: kv(),
  RPC_LIMIT: limiter(),
  API_LIMIT: limiter(),
  FAUCET_LIMIT: limiter(),
  ...over,
});

/** The outside world: records every request and answers from `answer`. */
function world(answer: (url: string, init?: RequestInit) => Response | Promise<Response>) {
  const calls: { url: string; headers: Record<string, string>; method: string; body: string | null }[] = [];
  let now = NOW_MS;
  const deps: Deps = {
    now: () => now,
    cache: new Map(),
    fetch: async (url, init) => {
      calls.push({ url, headers: Object.fromEntries(new Headers(init?.headers).entries()), method: init?.method ?? "GET", body: typeof init?.body === "string" ? init.body : null });
      return answer(url, init);
    },
  };
  return { deps, calls, advance: (ms: number) => (now += ms) };
}

const IP = { "cf-connecting-ip": "203.0.113.7" };
const get = (path: string) => new Request(`https://broker.example${path}`, { headers: IP });
const post = (path: string, body: unknown) => new Request(`https://broker.example${path}`, { method: "POST", headers: IP, body: typeof body === "string" ? body : JSON.stringify(body) });
const reply = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const call = (method: string, params?: unknown[]) => ({ jsonrpc: "2.0", id: 7, method, ...(params ? { params } : {}) });
const BASE64 = { encoding: "base64" };

describe("POST /rpc", () => {
  it("forwards the listed reads as they were sent and nothing else", async () => {
    const w = world(() => reply({ jsonrpc: "2.0", id: 7, result: 1 }));
    const e = env();
    const reads = ["getAccountInfo", "getMultipleAccounts", "getBalance", "getTokenAccountBalance", "getLatestBlockhash", "getSignatureStatuses", "getSlot", "getBlockTime", "getMinimumBalanceForRentExemption", "getTransaction"];
    for (const method of reads) {
      // A number past 2^53, as kit writes a u64: the text must not be re-serialised.
      const text = `{"jsonrpc":"2.0","id":7,"method":"${method}","params":[18446744073709551615]}`;
      const answer = await handle(post("/rpc", text), e, w.deps);
      expect(answer.status, method).toBe(200);
      expect(await answer.json()).toEqual({ jsonrpc: "2.0", id: 7, result: 1 });
      expect(answer.headers.get("cache-control")).toBe("no-store");
      expect(w.calls.at(-1)).toMatchObject({ url: "https://rpc-one.example/devnet", method: "POST", body: text });
    }
    expect(w.calls).toHaveLength(reads.length);

    for (const method of ["requestAirdrop", "getSignaturesForAddress", "getTokenAccountsByOwner", "getBlock", "getLargestAccounts", "getVoteAccounts", "sendtransaction", "", "constructor", "toString"]) {
      const refused = await handle(post("/rpc", call(method, [WALLET, 1_000_000_000])), e, w.deps);
      expect(refused.status, method).toBe(403);
      expect(await refused.json()).toMatchObject({ jsonrpc: "2.0", id: 7, error: { code: -32601 } });
    }
    expect(w.calls).toHaveLength(reads.length);
  });

  it("serves getProgramAccounts for the Broker program only", async () => {
    const w = world(() => reply({ jsonrpc: "2.0", id: 7, result: [] }));
    expect((await handle(post("/rpc", call("getProgramAccounts", [PROGRAM, BASE64])), env(), w.deps)).status).toBe(200);
    expect(w.calls).toHaveLength(1);
    for (const params of [[SYSTEM, BASE64], ["TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"], [], [[PROGRAM]], [{ programId: PROGRAM }]]) {
      const refused = await handle(post("/rpc", call("getProgramAccounts", params)), env(), w.deps);
      expect(refused.status, JSON.stringify(params)).toBe(403);
      expect((await refused.json()).error.code).toBe(-32602);
    }
    // With no program configured nothing matches, not even an empty parameter.
    expect((await handle(post("/rpc", call("getProgramAccounts", [""])), env({ BROKER_PROGRAM_ID: "" }), w.deps)).status).toBe(403);
    expect(w.calls).toHaveLength(1);
  });

  it("forwards a transaction only when one of its instructions calls Broker", async () => {
    const w = world(() => reply({ jsonrpc: "2.0", id: 7, result: "sig" }));
    for (const method of ["sendTransaction", "simulateTransaction"]) {
      for (const version of ["legacy", 0] as const) {
        const before = w.calls.length;
        const sent = call(method, [wire(version, PROGRAM, [MINT]), { ...BASE64, skipPreflight: true }]);
        expect((await handle(post("/rpc", sent), env(), w.deps)).status, `${method} ${version}`).toBe(200);
        expect(w.calls).toHaveLength(before + 1);
        expect(w.calls.at(-1)?.body).toBe(JSON.stringify(sent));

        // A transfer; and one that only lists Broker among its accounts without calling it.
        for (const other of [wire(version, SYSTEM, [MINT]), wire(version, SYSTEM, [PROGRAM])]) {
          const refused = await handle(post("/rpc", call(method, [other, BASE64])), env(), w.deps);
          expect(refused.status, `${method} ${version}`).toBe(403);
          expect(await refused.json()).toEqual({ jsonrpc: "2.0", id: 7, error: { code: -32602, message: "only transactions that call the Broker program are forwarded" } });
        }
        expect(w.calls).toHaveLength(before + 1);
      }
    }
    const good = wire(0, PROGRAM);
    const count = w.calls.length;
    // The RPC's default encoding is base58: refused rather than guessed at. Then bytes that are no transaction.
    for (const params of [[good], [good, { encoding: "base58" }], [good, {}], ["AAAA", BASE64], ["not base64!", BASE64], [good.slice(0, 80), BASE64], [12, BASE64], []]) {
      expect((await handle(post("/rpc", call("sendTransaction", params)), env(), w.deps)).status, JSON.stringify(params)).toBe(403);
    }
    expect((await handle(post("/rpc", call("sendTransaction", [good, BASE64])), env({ BROKER_PROGRAM_ID: "" }), w.deps)).status).toBe(403);
    expect(w.calls).toHaveLength(count);

    expect(callsProgram(good, PROGRAM)).toBe(true);
    expect(callsProgram(good, SYSTEM)).toBe(false);
  });

  it("refuses a batch, a body that is no call, and any method but POST", async () => {
    const w = world(() => reply({}));
    const batch = await handle(post("/rpc", [call("getSlot"), call("getSlot")]), env(), w.deps);
    expect(batch.status).toBe(400);
    expect(await batch.json()).toEqual({ jsonrpc: "2.0", id: null, error: { code: -32600, message: "batches are not accepted: send one call per request" } });
    for (const body of ["not json", "[]", "null", "7", '"getSlot"', "{}", '{"method":7}']) expect((await handle(post("/rpc", body), env(), w.deps)).status, body).toBe(400);
    expect((await handle(get("/rpc"), env(), w.deps)).status).toBe(405);
    expect(w.calls).toHaveLength(0);
  });

  it("bounds the body: 4,096 bytes, or 6,144 when it carries a transaction", async () => {
    const w = world(() => reply({ jsonrpc: "2.0", id: 7, result: null }));
    const padded = (method: string, params: unknown[], size: number) => {
      const bare = JSON.stringify({ ...call(method, params), pad: "" });
      return JSON.stringify({ ...call(method, params), pad: "x".repeat(size - bare.length) });
    };
    expect((await handle(post("/rpc", padded("getAccountInfo", [WALLET], MAX_BODY)), env(), w.deps)).status).toBe(200);
    expect((await handle(post("/rpc", padded("getAccountInfo", [WALLET], MAX_BODY + 1)), env(), w.deps)).status).toBe(413);
    const tx = [wire(0, PROGRAM), BASE64];
    expect((await handle(post("/rpc", padded("sendTransaction", tx, MAX_TX_BODY)), env(), w.deps)).status).toBe(200);
    expect((await handle(post("/rpc", padded("sendTransaction", tx, MAX_TX_BODY + 1)), env(), w.deps)).status).toBe(413);
    expect(w.calls).toHaveLength(2);
    // A declared length over the bound is refused before anything is read.
    const declared = new Request("https://broker.example/rpc", { method: "POST", headers: { ...IP, "content-length": "999999" }, body: "{}" });
    expect((await handle(declared, env(), w.deps)).status).toBe(413);
  });

  it("limits calls per IP before reading them", async () => {
    const w = world(() => reply({ jsonrpc: "2.0", id: 7, result: 1 }));
    const e = env({ RPC_LIMIT: limiter(2) });
    expect((await handle(post("/rpc", call("getSlot")), e, w.deps)).status).toBe(200);
    expect((await handle(post("/rpc", call("getSlot")), e, w.deps)).status).toBe(200);
    const limited = await handle(post("/rpc", call("getSlot")), e, w.deps);
    expect(limited.status).toBe(429);
    expect(limited.headers.get("retry-after")).toBe("60");
    expect((await limited.json()).error.code).toBe(-32005);
    expect(w.calls).toHaveLength(2);
    expect((e.RPC_LIMIT as ReturnType<typeof limiter>).keys).toEqual(["203.0.113.7", "203.0.113.7", "203.0.113.7"]);
  });

  it("asks the second RPC when the first fails, and says so when both do", async () => {
    for (const first of [() => reply({}, 429), () => reply({}, 503), () => { throw new Error("connect failed"); }]) {
      const w = world((url) => (url.includes("rpc-one") ? first() : reply({ jsonrpc: "2.0", id: 7, result: 5 })));
      const answer = await handle(post("/rpc", call("getSlot")), env(), w.deps);
      expect(await answer.json()).toEqual({ jsonrpc: "2.0", id: 7, result: 5 });
      expect(w.calls.map((c) => c.url)).toEqual(["https://rpc-one.example/devnet", "https://rpc-two.example"]);
    }
    // An RPC error in a 200 is the answer, not a failure: no second call.
    const answered = world(() => reply({ jsonrpc: "2.0", id: 7, error: { code: -32002, message: "simulation failed" } }));
    expect((await (await handle(post("/rpc", call("getSlot")), env(), answered.deps)).json()).error.code).toBe(-32002);
    expect(answered.calls).toHaveLength(1);

    const down = world(() => reply({}, 502));
    const failed = await handle(post("/rpc", call("getSlot")), env(), down.deps);
    expect(failed.status).toBe(502);
    expect(await failed.json()).toEqual({ jsonrpc: "2.0", id: 7, error: { code: -32000, message: "the devnet RPC is not reachable" } });
    expect(down.calls).toHaveLength(2);
    const alone = world(() => reply({}, 500));
    expect((await handle(post("/rpc", call("getSlot")), env({ SOLANA_RPC_FALLBACK_URL: undefined }), alone.deps)).status).toBe(502);
    expect(alone.calls).toHaveLength(1);
  });
});

describe("the agents behind /v1", () => {
  it("reads each route from the right agent and path", async () => {
    const w = world((url) => reply({ from: url }));
    const routes: [string, string][] = [
      ["/v1/agent/status", "https://vm.example/broker/status"],
      ["/v1/markets", "https://vm.example/broker/markets"],
      ["/v1/activity", "https://vm.example/broker/activity"],
      ["/v1/activity?limit=10", "https://vm.example/broker/activity?limit=10"],
      ["/v1/house/status", "https://vm.example/broker/house/status"],
      [`/v1/mandates/${MANDATE}/decisions`, `https://vm.example/broker/mandates/${MANDATE}/decisions`],
      [`/v1/mandates/${MANDATE}/report`, `https://vm.example/broker/mandates/${MANDATE}/report`],
      [`/v1/mandates/${MANDATE}/trail`, `https://vm.example/broker/mandates/${MANDATE}/trail`],
    ];
    for (const [path, upstream] of routes) {
      const answer = await handle(get(path), env(), w.deps);
      expect(answer.status, path).toBe(200);
      expect(await answer.json()).toEqual({ from: upstream });
      expect(w.calls.at(-1)).toMatchObject({ url: upstream, method: "GET" });
      // The token routes of the agent need it; the open ones ignore it.
      expect(w.calls.at(-1)?.headers["x-service-token"]).toBe("service-token-1");
      expect((await handle(post(path, {}), env(), w.deps)).status, path).toBe(405);
    }
    expect(w.calls).toHaveLength(routes.length);
  });

  it("serves nothing else: the old routes and the ones of later passes are 404", async () => {
    const w = world(() => reply({}));
    for (const path of ["/v1/watch", "/v1/parse", "/v1/ai", "/v1/ai/status", "/v1/house/offer", `/v1/token/${MINT}`, `/v1/pools/${MINT}?decimals=9`, `/v1/chart/${MINT}`, `/v1/cg/onchain/networks/solana/tokens/${MINT}/pools`,
      `/v1/mandates/${MANDATE}`, `/v1/mandates/${MANDATE}/secrets`, `/v1/mandates/${MANDATE}/report/extra`, "/v1/agent", "/v1/house", "/v1/healthz", "/v1", "/", "/v2/agent/status"]) {
      for (const request of [get(path), post(path, {})]) {
        const answer = await handle(request, env(), w.deps);
        expect(answer.status, path).toBe(404);
        expect(await answer.json()).toEqual({ error: "not found" });
      }
    }
    expect((await handle(get("/v1/mandates/..%2Fstatus/report"), env(), w.deps)).status).toBe(400);
    expect((await handle(get("/v1/mandates/short/trail"), env(), w.deps)).status).toBe(400);
    for (const limit of ["0", "201", "abc", "1e2", "-1", "5.5", ""]) expect((await handle(get(`/v1/activity?limit=${limit}`), env(), w.deps)).status, limit).toBe(400);
    expect(w.calls).toHaveLength(0);
  });

  it("reuses an answer for ten seconds, a trail for fifteen, and asks again after", async () => {
    const w = world(() => reply({ last_tick_at: NOW_S }));
    const first = await handle(get("/v1/agent/status"), env(), w.deps);
    expect(first.headers.get("cache-control")).toBe("public, max-age=10");
    w.advance(9_999);
    const second = await handle(get("/v1/agent/status"), env(), w.deps);
    expect(await second.json()).toEqual({ last_tick_at: NOW_S });
    expect(second.headers.get("cache-control")).toBe("public, max-age=1");
    expect(w.calls).toHaveLength(1);
    w.advance(1);
    await handle(get("/v1/agent/status"), env(), w.deps);
    expect(w.calls).toHaveLength(2);

    await handle(get(`/v1/mandates/${MANDATE}/trail`), env(), w.deps);
    w.advance(14_999);
    await handle(get(`/v1/mandates/${MANDATE}/trail`), env(), w.deps);
    expect(w.calls).toHaveLength(3);
    w.advance(1);
    await handle(get(`/v1/mandates/${MANDATE}/trail`), env(), w.deps);
    expect(w.calls).toHaveLength(4);
    // Each limit and each mandate is its own answer; expired ones are dropped.
    await handle(get("/v1/activity?limit=5"), env(), w.deps);
    await handle(get("/v1/activity?limit=6"), env(), w.deps);
    expect(w.calls).toHaveLength(6);
    w.advance(60_000);
    await handle(get("/v1/markets"), env(), w.deps);
    expect([...w.deps.cache.keys()]).toEqual(["seller/markets"]);
  });

  it("says which agent is down in a 502, and never keeps a failure", async () => {
    let mode: "throw" | "html" | "unauthorised" | "ok" = "throw";
    const w = world(() => {
      if (mode === "throw") throw new Error("connect ECONNREFUSED https://vm.example/broker/status?token=service-token-1");
      if (mode === "html") return new Response("<html>502 Bad Gateway</html>", { status: 502, headers: { "content-type": "text/html" } });
      if (mode === "unauthorised") return reply({ error: "unauthorised" }, 401);
      return reply({ role: "seller" });
    });
    const unreachable = await handle(get("/v1/agent/status"), env(), w.deps);
    expect(unreachable.status).toBe(502);
    expect(await unreachable.json()).toEqual({ error: "the seller agent is not reachable", upstream: "seller" });
    expect(unreachable.headers.get("cache-control")).toBe("no-store");

    mode = "html";
    const proxyPage = await handle(get("/v1/house/status"), env(), w.deps);
    expect(proxyPage.status).toBe(502);
    expect(await proxyPage.json()).toEqual({ error: "the house agent is not reachable", upstream: "house" });

    mode = "unauthorised";
    const mismatch = await handle(get("/v1/activity"), env(), w.deps);
    expect(mismatch.status).toBe(502);
    expect(await mismatch.json()).toEqual({ error: "the seller agent refused the Worker's service token", upstream: "seller" });

    mode = "ok";
    expect(await (await handle(get("/v1/agent/status"), env(), w.deps)).json()).toEqual({ role: "seller" });
    expect(w.calls).toHaveLength(4);
  });

  it("passes the agent's own refusals through with their status", async () => {
    const w = world((url) => (url.endsWith("/report") ? reply({ error: "no such mandate" }, 404) : reply({ error: "the chain could not be read" }, 502)));
    const missing = await handle(get(`/v1/mandates/${MANDATE}/report`), env(), w.deps);
    expect(missing.status).toBe(404);
    expect(await missing.json()).toEqual({ error: "no such mandate" });
    const chain = await handle(get(`/v1/mandates/${MANDATE}/trail`), env(), w.deps);
    expect(chain.status).toBe(502);
    // No `upstream` field: the agent answered, the chain did not.
    expect(await chain.json()).toEqual({ error: "the chain could not be read" });
    await handle(get(`/v1/mandates/${MANDATE}/trail`), env(), w.deps);
    expect(w.calls).toHaveLength(3);
  });

  it("limits per IP the reads that reach the agent, not the reused answers", async () => {
    const w = world(() => reply({}));
    const e = env({ API_LIMIT: limiter(1) });
    const counted = (e.API_LIMIT as ReturnType<typeof limiter>).keys;
    expect((await handle(get("/v1/markets"), e, w.deps)).status).toBe(200);
    expect((await handle(get("/v1/markets"), e, w.deps)).status).toBe(200);
    expect(counted).toEqual(["203.0.113.7"]);
    const limited = await handle(get(`/v1/mandates/${MANDATE}/trail`), e, w.deps);
    expect(limited.status).toBe(429);
    expect(limited.headers.get("retry-after")).toBe("60");
    expect(await limited.json()).toEqual({ error: "too many requests; try again in a minute" });
    expect(w.calls).toHaveLength(1);
    // The refusal is not kept: the next minute's request is asked again.
    expect(w.deps.cache.size).toBe(1);
  });

  it("hides whatever went wrong inside the Worker", async () => {
    const w = world(() => reply({}));
    const broken = env({ API_LIMIT: { limit: async () => { throw new Error("binding failed: service-token-1"); } } });
    const answer = await handle(get("/v1/markets"), broken, w.deps);
    expect(answer.status).toBe(500);
    expect(await answer.text()).toBe('{"error":"something went wrong"}');
  });
});

describe("POST /v1/faucet", () => {
  const kit = { signature: "sig", address: WALLET, kit: { sol_lamports: 4_000_000 } };

  it("forwards the address to the house agent with the service token", async () => {
    const w = world(() => reply(kit));
    const answer = await handle(post("/v1/faucet", { address: WALLET, amount: 10 ** 9, token: "from-the-browser" }), env(), w.deps);
    expect(answer.status).toBe(200);
    expect(await answer.json()).toEqual(kit);
    expect(answer.headers.get("cache-control")).toBe("no-store");
    expect(w.calls).toHaveLength(1);
    expect(w.calls[0]).toMatchObject({ url: "https://vm.example/broker/house/faucet", method: "POST" });
    expect(w.calls[0].headers["x-service-token"]).toBe("service-token-1");
    // Only the address goes on.
    expect(JSON.parse(w.calls[0].body!)).toEqual({ address: WALLET });
  });

  it("allows two requests a minute per IP and asks the agent for no more", async () => {
    const w = world(() => reply(kit));
    const e = env({ FAUCET_LIMIT: limiter(2) });
    expect((await handle(post("/v1/faucet", { address: WALLET }), e, w.deps)).status).toBe(200);
    expect((await handle(post("/v1/faucet", { address: WALLET }), e, w.deps)).status).toBe(200);
    const limited = await handle(post("/v1/faucet", { address: WALLET }), e, w.deps);
    expect(limited.status).toBe(429);
    expect(limited.headers.get("retry-after")).toBe("60");
    expect(await limited.json()).toEqual({ error: "too many requests; try again in a minute" });
    expect(w.calls).toHaveLength(2);
    expect((e.FAUCET_LIMIT as ReturnType<typeof limiter>).keys).toEqual(["203.0.113.7", "203.0.113.7", "203.0.113.7"]);
    // The reads' limit is a different one.
    expect((e.API_LIMIT as ReturnType<typeof limiter>).keys).toEqual([]);
  });

  it("refuses what is not a request for a kit without asking the agent", async () => {
    const w = world(() => reply(kit));
    for (const body of ["not json", "{}", "null", { address: "nope" }, { address: 7 }, { address: [WALLET] }]) expect((await handle(post("/v1/faucet", body), env(), w.deps)).status, JSON.stringify(body)).toBe(400);
    expect((await handle(post("/v1/faucet", { address: WALLET, pad: "x".repeat(300) }), env(), w.deps)).status).toBe(413);
    expect((await handle(get("/v1/faucet"), env(), w.deps)).status).toBe(405);
    // Without the token the agent would refuse everyone: say so here.
    const unset = await handle(post("/v1/faucet", { address: WALLET }), env({ SERVICE_TOKEN: undefined }), w.deps);
    expect(unset.status).toBe(503);
    expect(await unset.json()).toEqual({ error: "the faucet is not configured" });
    expect(w.calls).toHaveLength(0);
  });

  it("passes the agent's refusals through, and a dead VM as a 502", async () => {
    const answers: [number, Record<string, unknown>][] = [
      [429, { error: "This address already had a kit.", reason: "already_served" }],
      [503, { error: "The faucet is short of SOL.", reason: "low_sol" }],
      [504, { error: "Sent, not confirmed yet.", reason: "unconfirmed", signature: "sig" }],
    ];
    for (const [status, body] of answers) {
      const answer = await handle(post("/v1/faucet", { address: WALLET }), env(), world(() => reply(body, status)).deps);
      expect(answer.status).toBe(status);
      expect(await answer.json()).toEqual(body);
    }
    const down = world(() => { throw new Error("timeout"); });
    const dead = await handle(post("/v1/faucet", { address: WALLET }), env(), down.deps);
    expect(dead.status).toBe(502);
    expect(await dead.json()).toEqual({ error: "the house agent is not reachable", upstream: "house" });
  });
});

describe("the heartbeat", () => {
  const up = (tick: number) => reply({ role: "seller", last_tick_at: tick, tick_seconds: 15 });

  it("writes a row for both agents and keeps the last twelve, newest first", async () => {
    let house: "up" | "down" | "stuck" = "down";
    const w = world((url) => {
      if (!url.includes("/house/")) return up(NOW_S - 5);
      if (house === "down") throw new Error("connect failed");
      return up(house === "stuck" ? NOW_S - 600 : NOW_S);
    });
    const e = env();
    const store = (e.WATCH as ReturnType<typeof kv>).store;
    await heartbeat(e, w.deps);
    expect(w.calls.map((c) => c.url).sort()).toEqual(["https://vm.example/broker/house/status", "https://vm.example/broker/status"]);
    expect(JSON.parse(store.get(HEARTBEAT_KEY)!)).toEqual([{
      at: NOW_S,
      seller: { reachable: true, alive: true, status: 200, last_tick_at: NOW_S - 5 },
      house: { reachable: false, alive: false, status: null, last_tick_at: null },
    }]);

    // Answering, but the loop last ticked ten minutes ago: reachable, not alive.
    house = "stuck";
    w.advance(300_000);
    await heartbeat(e, w.deps);
    const [stuck] = JSON.parse(store.get(HEARTBEAT_KEY)!) as HeartbeatRow[];
    expect(stuck.at).toBe(NOW_S + 300);
    expect(stuck.house).toEqual({ reachable: true, alive: false, status: 200, last_tick_at: NOW_S - 600 });
    // The seller's tick is now 305 seconds old too.
    expect(stuck.seller.alive).toBe(false);

    for (let i = 0; i < 13; i++) {
      w.advance(300_000);
      await heartbeat(e, w.deps);
    }
    const rows = JSON.parse(store.get(HEARTBEAT_KEY)!) as HeartbeatRow[];
    expect(rows).toHaveLength(12);
    expect(rows.map((row) => row.at)).toEqual(Array.from({ length: 12 }, (_, i) => NOW_S + 300 * (14 - i)));
  });

  it("records an agent's error status, and survives an unreadable store", async () => {
    const w = world((url) => (url.includes("/house/") ? reply({ error: "boom" }, 500) : new Response("<html>", { status: 502, headers: { "content-type": "text/html" } })));
    const e = env();
    const watch = e.WATCH as ReturnType<typeof kv>;
    watch.store.set(HEARTBEAT_KEY, '{"not":"rows"}');
    await heartbeat(e, w.deps);
    expect(JSON.parse(watch.store.get(HEARTBEAT_KEY)!)).toEqual([{
      at: NOW_S,
      seller: { reachable: false, alive: false, status: null, last_tick_at: null },
      house: { reachable: false, alive: false, status: 500, last_tick_at: null },
    }]);
  });

  it("serves the rows with the start of each agent's current outage", async () => {
    const beat = (alive: boolean) => ({ reachable: alive, alive, status: alive ? 200 : null, last_tick_at: alive ? NOW_S : null });
    const row = (at: number, seller: boolean, house: boolean): HeartbeatRow => ({ at, seller: beat(seller), house: beat(house) });
    // Newest first: the house has been down for the last two looks; the seller's outage is over.
    const rows = [row(900, true, false), row(600, true, false), row(300, false, true), row(0, true, false)];
    expect(downSince(rows, "house")).toBe(600);
    expect(downSince(rows, "seller")).toBeNull();
    expect(downSince(rows.slice(2), "seller")).toBe(300);
    expect(downSince([], "seller")).toBeNull();

    const w = world(() => reply({}));
    const e = env();
    const watch = e.WATCH as ReturnType<typeof kv>;
    const empty = await handle(get("/v1/heartbeat"), e, w.deps);
    expect(await empty.json()).toEqual({ interval_seconds: 300, rows: [], seller_down_since: null, house_down_since: null });
    watch.store.set(HEARTBEAT_KEY, JSON.stringify(rows));
    // Reused for 30 seconds: the store is read again only after that.
    expect((await (await handle(get("/v1/heartbeat"), e, w.deps)).json()).rows).toEqual([]);
    w.advance(30_000);
    const served = await handle(get("/v1/heartbeat"), e, w.deps);
    expect(served.headers.get("cache-control")).toBe("public, max-age=30");
    expect(await served.json()).toEqual({ interval_seconds: 300, rows, seller_down_since: null, house_down_since: 600 });
    expect((await handle(post("/v1/heartbeat", {}), e, w.deps)).status).toBe(405);
    expect(w.calls).toHaveLength(0);
  });
});

describe("public JUP and PRCL markets", () => {
  const jupSnapshot = (body: object, at: number) => marketBatch(body, at)?.quotes.JUP ?? null;
  const observed = NOW_MS / 1_000;
  const make = (poolIndex: number, netUsd: string, price = 0.25) => pool(JUP.mint, USDC, 1_000, price, 250, {
    address: JUP_POOLS[poolIndex], net_buy_volume_usd: { m5: netUsd },
  });

  it("nets the signed five-minute USD volumes before converting to six-decimal JUP", () => {
    const pair = { data: [make(0, "-40"), make(1, "50")] };
    expect(jupSnapshot(pair, observed)).toMatchObject({
      ...JUP, asOf: observed, midPx: "250000000", rToken: "2000000000", rUsdc: "500000000",
      netBuyUsd: 10, flow: "40000000", feeBps: 30, attribution: ATTRIBUTION,
    });
    expect(jupSnapshot({ data: [make(0, "-40")] }, observed)).toMatchObject({ netBuyUsd: -40, flow: "0" });
  });

  it("splits the batch by pool, checks both mints and never shares liquidity or flow", () => {
    const jup = make(0, "-40");
    const prcl = pool(PRCL.mint, USDC, 20_000, 0.005, 100, {
      address: PRCL_POOLS[0], net_buy_volume_usd: { m5: "20" },
    });
    const both = marketBatch({data: [prcl, jup]}, observed)?.quotes;
    expect(both?.JUP).toMatchObject({ ...JUP, netBuyUsd: -40, flow: "0", rUsdc: "250000000" });
    expect(both?.PRCL).toMatchObject({ ...PRCL, netBuyUsd: 20, flow: "4000000000", rUsdc: "100000000" });
    expect(marketBatch({data: [prcl]}, observed)?.quotes.JUP).toBeNull();
    expect(marketBatch({data: [jup]}, observed)?.quotes.PRCL).toBeNull();
    expect(marketBatch({data: [prcl, prcl, jup]}, observed)?.quotes.PRCL).toBeNull();
    prcl.relationships.base_token.data.id = "solana_" + JUP.mint;
    expect(marketBatch({data: [prcl, jup]}, observed)?.quotes).toEqual({JUP: both?.JUP, PRCL: null});
    prcl.attributes.address = "unverified";
    expect(marketBatch({data: [prcl, jup]}, observed)).toBeNull();
  });

  it("refuses unrelated, malformed, duplicated, empty or materially inconsistent inputs", () => {
    const one = make(0, "10");
    const wrongPair = make(1, "10");
    wrongPair.relationships.quote_token.data.id = "solana_" + MINT;
    for (const data of [[], [one, one], [wrongPair], [make(10, "1")], [make(0, "")], [make(0, "n/a")],
      [make(0, "0", 0)], [one, make(1, "2", 1)]]) expect(jupSnapshot({ data }, observed)).toBeNull();
    expect(jupSnapshot({data: [one]}, NaN)).toBeNull();
  });

  it("is cached by the entry for the seconds the planner page tells its visitor", () => {
    // `/v1/market` lives in the entry because it uses the Cache API. The page prints these two numbers
    // (`web/features/plan.ts`), so the entry must use the same ones.
    const entry = readFileSync(new URL("../../deploy/cloudflare/worker.mjs", import.meta.url), "utf8");
    expect(entry).toContain(`Math.min(${MARKET_CACHE_SECONDS}, asOf + QUOTE_LIFETIME - now())`);
    expect(entry).toContain("now() - asOf >= QUOTE_LIFETIME");
    expect([MARKET_CACHE_SECONDS, QUOTE_LIFETIME]).toEqual([90, 180]);
  });
});
