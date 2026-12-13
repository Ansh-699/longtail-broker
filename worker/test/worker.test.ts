import { describe, expect, it } from "vitest";

import { sameSecret, verifyPrivyToken } from "../src/auth.ts";
import { ATTRIBUTION, CANDIDATES, JUP, JUP_POOLS, PRCL, PRCL_POOLS, marketBatch, candidates, chart, depth, isMint, proxyPath, tokenDisplay } from "../src/coingecko.ts";
import { handle, type Deps, type Env } from "../src/index.ts";

const MINT = "So11111111111111111111111111111111111111112";
const USDC = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
const MANDATE = "4WcySSkeZVin4mJucBobBSjJEjxtBAHsMGWehEW63NYE";
const APP_ID = "app-123";
const NOW_MS = 1_800_000_000_000;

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
  it("proxies the onchain endpoints the agent polls and nothing else", () => {
    expect(proxyPath(`/v1/cg/onchain/networks/solana/tokens/${MINT}/pools`)).toBe(`onchain/networks/solana/tokens/${MINT}/pools`);
    expect(proxyPath("/v1/cg/onchain/networks/solana/pools/PoolAddr1/trades")).toBe("onchain/networks/solana/pools/PoolAddr1/trades");
    expect(proxyPath("/v1/cg/onchain/networks/solana/pools/multi/a,b")).toBe("onchain/networks/solana/pools/multi/a,b");
    for (const path of ["/v1/cg/simple/price", "/v1/cg/key", "/v1/cg/onchain/networks", "/v1/cg/onchain/networks/solana/../../key", "/v1/cg/onchain/networks/solana/tokens//x", "/v1/cgx/onchain/networks/solana/tokens/x", "/v1/cg/", "/onchain/networks/solana/tokens/x"]) {
      expect(proxyPath(path), path).toBeNull();
    }
  });

  it("knows an address by its shape", () => {
    expect(isMint(MINT)).toBe(true);
    for (const bad of ["", "bonk", "0x1234567890123456789012345678901234567890", `${MINT}/..`, "l".repeat(40), MINT + MINT]) expect(isMint(bad), bad).toBe(false);
  });

  it("shapes a token for the form, with the attribution", () => {
    const shown = tokenDisplay(MINT, { data: { attributes: { name: "Thin", symbol: "THIN", decimals: 9, price_usd: "0.0123", image_url: "https://assets.example/thin.png" } } });
    expect(shown).toEqual({ mint: MINT, name: "Thin", symbol: "THIN", decimals: 9, priceUsd: 0.0123, image: "https://assets.example/thin.png", attribution: ATTRIBUTION });
    // Missing or odd fields become null rather than a guess; a non-https image is dropped.
    expect(tokenDisplay(MINT, { data: { attributes: { decimals: "9", price_usd: "n/a", image_url: "javascript:alert(1)" } } })).toEqual({ mint: MINT, name: null, symbol: null, decimals: null, priceUsd: null, image: null, attribution: ATTRIBUTION });
    expect(tokenDisplay(MINT, {}).symbol).toBeNull();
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

  it("prices a lopsided pool at its own price, with its dollars as the depth", () => {
    // 8,000 dollars of the token against 2,000 of USDC at 1.00: summing the token side would say 0.25.
    const lopsided = pool(MINT, USDC, 8_000, 1, 2_000);
    expect(depth(MINT, 9, { data: [lopsided] })).toMatchObject({ rToken: "2000000000000", rUsdc: "2000000000", midPx: "1000000" });
  });

  it("asks for the composition of the ten largest reserves the pool list names", () => {
    const listed = Array.from({ length: 12 }, (_, i) => ({ attributes: { address: `pool-${i}`, reserve_in_usd: String(i) } }));
    listed[3].attributes.reserve_in_usd = "1e9";
    listed[5].attributes.address = "";
    const picked = candidates({ data: listed });
    expect(picked).toHaveLength(CANDIDATES);
    expect(picked[0]).toBe("pool-3");
    expect(picked).not.toContain("");
    expect(candidates({})).toEqual([]);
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

async function keys() {
  const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"]);
  const spki = Buffer.from(await crypto.subtle.exportKey("spki", pair.publicKey)).toString("base64");
  const pem = `-----BEGIN PUBLIC KEY-----\n${spki.match(/.{1,64}/g)!.join("\n")}\n-----END PUBLIC KEY-----`;
  return { pair, pem };
}

const b64url = (data: string | ArrayBuffer) => Buffer.from(data as never).toString("base64url");

async function token(privateKey: CryptoKey, claims: Record<string, unknown>, header: Record<string, unknown> = { alg: "ES256", typ: "JWT" }) {
  const signed = `${b64url(JSON.stringify(header))}.${b64url(JSON.stringify(claims))}`;
  const signature = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, privateKey, new TextEncoder().encode(signed));
  return `${signed}.${b64url(signature)}`;
}

const claims = (over: Record<string, unknown> = {}) => ({ iss: "privy.io", aud: APP_ID, sub: "did:privy:user-1", exp: NOW_MS / 1000 + 600, ...over });

describe("who is asking", () => {
  it("matches the service token exactly, and an unset one never", () => {
    expect(sameSecret("s3cret-token", "s3cret-token")).toBe(true);
    for (const [presented, secret] of [["s3cret-tokem", "s3cret-token"], ["s3cret", "s3cret-token"], ["s3cret-token2", "s3cret-token"], [null, "s3cret-token"], ["", ""], [undefined, undefined], ["x", undefined], ["", "s3cret-token"]] as const) {
      expect(sameSecret(presented, secret), `${presented} / ${secret}`).toBe(false);
    }
  });

  it("accepts a token Privy signed for this app", async () => {
    const { pair, pem } = await keys();
    const now = NOW_MS / 1000;
    expect(await verifyPrivyToken(await token(pair.privateKey, claims()), pem, APP_ID, now)).toEqual({ sub: "did:privy:user-1", exp: now + 600 });
    expect(await verifyPrivyToken(await token(pair.privateKey, claims({ aud: ["other", APP_ID] })), pem, APP_ID, now)).not.toBeNull();
  });

  it("refuses a forged, foreign, expired or malformed token", async () => {
    const { pair, pem } = await keys();
    const other = await keys();
    const now = NOW_MS / 1000;
    const good = await token(pair.privateKey, claims());
    // Signed by someone else.
    expect(await verifyPrivyToken(await token(other.pair.privateKey, claims()), pem, APP_ID, now)).toBeNull();
    // The payload swapped under a real signature.
    const [header, , signature] = good.split(".");
    expect(await verifyPrivyToken(`${header}.${b64url(JSON.stringify(claims({ sub: "did:privy:someone-else" })))}.${signature}`, pem, APP_ID, now)).toBeNull();
    // Another app's token, another issuer, expired, no subject.
    expect(await verifyPrivyToken(await token(pair.privateKey, claims({ aud: "another-app" })), pem, APP_ID, now)).toBeNull();
    expect(await verifyPrivyToken(await token(pair.privateKey, claims({ iss: "evil.example" })), pem, APP_ID, now)).toBeNull();
    expect(await verifyPrivyToken(await token(pair.privateKey, claims({ exp: now })), pem, APP_ID, now)).toBeNull();
    expect(await verifyPrivyToken(await token(pair.privateKey, claims({ sub: undefined })), pem, APP_ID, now)).toBeNull();
    expect(await verifyPrivyToken(good, pem, APP_ID, now + 601)).toBeNull();
    // "alg: none", an unset app id, a bad key, and things that are not tokens.
    expect(await verifyPrivyToken(await token(pair.privateKey, claims(), { alg: "none" }), pem, APP_ID, now)).toBeNull();
    expect(await verifyPrivyToken(good, pem, "", now)).toBeNull();
    expect(await verifyPrivyToken(good, "not a key", APP_ID, now)).toBeNull();
    for (const junk of ["", "a.b", "a.b.c", `${good}.extra`, "Bearer x"]) expect(await verifyPrivyToken(junk, pem, APP_ID, now), junk).toBeNull();
  });
});

const ENV: Env = {
  COINGECKO_API_KEY: "CG-real-key",
  SERVICE_TOKEN: "service-token-1",
  AGENT_ORIGIN: "https://agent.internal/",
  PRIVY_VERIFICATION_KEY: "",
  PRIVY_APP_ID: APP_ID,
  APP_ORIGIN: "https://broker.example",
};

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

const get = (path: string, headers: Record<string, string> = {}) => new Request(`https://worker.example${path}`, { headers });
const reply = (body: unknown, status = 200, headers: Record<string, string> = {}) => new Response(JSON.stringify(body), { status, headers });

describe("the Worker", () => {
  it("lets only the agent through the CoinGecko proxy, with the real key added here", async () => {
    const w = world(() => reply({ data: [] }));
    const path = `/v1/cg/onchain/networks/solana/tokens/${MINT}/pools?include_composition=true&page=1`;
    const strangers: Record<string, string>[] = [{}, { "x-cg-pro-api-key": "wrong" }, { "x-cg-pro-api-key": ENV.COINGECKO_API_KEY }, { authorization: `Bearer ${ENV.SERVICE_TOKEN}` }];
    for (const headers of strangers) {
      expect((await handle(get(path, headers), ENV, w.deps)).status).toBe(401);
    }
    expect(w.calls).toHaveLength(0);

    const ok = await handle(get(path, { "x-cg-pro-api-key": ENV.SERVICE_TOKEN }), ENV, w.deps);
    expect(ok.status).toBe(200);
    expect(await ok.json()).toEqual({ data: [] });
    expect(ok.headers.get("cache-control")).toBe("no-store");
    expect(w.calls).toHaveLength(1);
    expect(w.calls[0].url).toBe(`https://pro-api.coingecko.com/api/v3/onchain/networks/solana/tokens/${MINT}/pools?include_composition=true&page=1`);
    expect(w.calls[0].headers["x-cg-pro-api-key"]).toBe("CG-real-key");
    // The service token goes no further than this Worker.
    expect(JSON.stringify(w.calls[0])).not.toContain(ENV.SERVICE_TOKEN);
  });

  it("refuses paths outside the allowed endpoints without asking upstream", async () => {
    const w = world(() => reply({}));
    const auth = { "x-cg-pro-api-key": ENV.SERVICE_TOKEN };
    expect((await handle(get("/v1/cg/simple/price?ids=solana", auth), ENV, w.deps)).status).toBe(403);
    expect((await handle(get("/v1/cg/key", auth), ENV, w.deps)).status).toBe(403);
    expect((await handle(get(`/v1/fixtures/onchain/networks/solana/tokens/${MINT}/pools`, auth), ENV, w.deps)).status).toBe(404);
    expect((await handle(new Request("https://worker.example/v1/cg/onchain/networks/solana/tokens/x/pools", { method: "POST", headers: auth }), ENV, w.deps)).status).toBe(405);
    expect(w.calls).toHaveLength(0);
  });

  it("passes a rate limit on to the agent, which backs off", async () => {
    const w = world(() => reply({ status: { error_code: 429 } }, 429, { "retry-after": "17" }));
    const limited = await handle(get(`/v1/cg/onchain/networks/solana/pools/Pool1/trades`, { "x-cg-pro-api-key": ENV.SERVICE_TOKEN }), ENV, w.deps);
    expect(limited.status).toBe(429);
    expect(limited.headers.get("retry-after")).toBe("17");
  });

  it("serves a token for display and asks CoinGecko again only after 30 seconds", async () => {
    const w = world(() => reply({ data: { attributes: { name: "Thin", symbol: "THIN", decimals: 9, price_usd: "0.5" } } }));
    const first = await handle(get(`/v1/token/${MINT}`), ENV, w.deps);
    expect(first.status).toBe(200);
    expect(await first.json()).toMatchObject({ symbol: "THIN", decimals: 9, priceUsd: 0.5, attribution: ATTRIBUTION });
    expect(first.headers.get("cache-control")).toBe("public, max-age=30");
    expect(first.headers.get("access-control-allow-origin")).toBe("https://broker.example");
    w.advance(29_999);
    expect(await (await handle(get(`/v1/token/${MINT}`), ENV, w.deps)).json()).toMatchObject({ symbol: "THIN" });
    expect(w.calls).toHaveLength(1);
    w.advance(1);
    await handle(get(`/v1/token/${MINT}`), ENV, w.deps);
    expect(w.calls).toHaveLength(2);
    expect(w.calls[1].url).toBe(`https://pro-api.coingecko.com/api/v3/onchain/networks/solana/tokens/${MINT}`);
    w.advance(30_000);
    await handle(get("/v1/token/11111111111111111111111111111111"), ENV, w.deps);
    expect(w.deps.cache.has(`token:${MINT}`)).toBe(false);
    expect((await handle(get("/v1/token/not-a-mint"), ENV, w.deps)).status).toBe(400);
    expect(w.calls).toHaveLength(3);
  });

  it("never caches a failure, and says which side failed without quoting it", async () => {
    let status = 500;
    const w = world(() => (status === 200 ? reply({ data: { attributes: { symbol: "THIN" } } }) : reply({ error: "upstream detail with CG-real-key" }, status)));
    const failed = await handle(get(`/v1/token/${MINT}`), ENV, w.deps);
    expect(failed.status).toBe(502);
    expect(await failed.text()).not.toContain("CG-real-key");
    status = 404;
    expect((await handle(get(`/v1/token/${MINT}`), ENV, w.deps)).status).toBe(404);
    status = 200;
    expect((await handle(get(`/v1/token/${MINT}`), ENV, w.deps)).status).toBe(200);
    expect(w.calls).toHaveLength(3);

    const broken = world(() => {
      throw new Error("connect failed: https://pro-api.coingecko.com/?x_cg_pro_api_key=CG-real-key");
    });
    const crashed = await handle(get(`/v1/token/${MINT}`), ENV, broken.deps);
    expect(crashed.status).toBe(500);
    expect(await crashed.text()).toBe('{"error":"something went wrong"}');
  });

  it("serves the pools as one pool for the dumping-now panel", async () => {
    const one = pool(MINT, USDC, 10_000, 1, 10_000);
    // The pool list has no composition; pools/multi has it.
    const listed = { data: [{ ...one, attributes: { address: one.attributes.address, reserve_in_usd: "20000" } }] };
    const w = world((url) => reply(url.includes("/pools/multi/") ? { data: [one] } : listed));
    const shown = await handle(get(`/v1/pools/${MINT}?decimals=9`), ENV, w.deps);
    expect(await shown.json()).toMatchObject({ rToken: "10000000000000", rUsdc: "10000000000", feeBps: 30, midPx: "1000000", attribution: ATTRIBUTION });
    expect(w.calls.map((call) => call.url)).toEqual([
      `https://pro-api.coingecko.com/api/v3/onchain/networks/solana/tokens/${MINT}/pools?page=1`,
      `https://pro-api.coingecko.com/api/v3/onchain/networks/solana/pools/multi/${one.attributes.address}?include_composition=true`,
    ]);
    for (const bad of [`/v1/pools/${MINT}`, `/v1/pools/${MINT}?decimals=19`, `/v1/pools/${MINT}?decimals=1.5`, "/v1/pools/x?decimals=9"]) {
      expect((await handle(get(bad), ENV, w.deps)).status, bad).toBe(400);
    }
    const empty = world(() => reply({ data: [] }));
    expect((await handle(get(`/v1/pools/${MINT}?decimals=9`), ENV, empty.deps)).status).toBe(404);
  });

  it("draws the market line from the deepest pool's candles, priced in the token", async () => {
    // The shape of `ohlcv_list` (checked live); values invented, newest first as the API sends them.
    const candles = { data: { attributes: { ohlcv_list: [[1_800_000_900, 1.1, 1.2, 1.0, 1.15, 10], [1_800_000_000, 1.0, 1.1, 0.9, 1.05, 12], [1_799_999_100, 0, 0, 0, 0, 0], ["x"]] } } };
    expect(chart("PoolA", candles)).toEqual({ pool: "PoolA", points: [[1_800_000_000, 1.05], [1_800_000_900, 1.15]], attribution: ATTRIBUTION });
    expect(chart("PoolA", {}).points).toEqual([]);

    const listed = { data: [{ attributes: { address: "Small", reserve_in_usd: "10" } }, { attributes: { address: "Deep", reserve_in_usd: "1000" } }] };
    const w = world((url) => reply(url.includes("/ohlcv/") ? candles : listed));
    const shown = await handle(get(`/v1/chart/${MINT}`), ENV, w.deps);
    expect(await shown.json()).toMatchObject({ pool: "Deep", points: [[1_800_000_000, 1.05], [1_800_000_900, 1.15]] });
    expect(w.calls[1].url).toBe(`https://pro-api.coingecko.com/api/v3/onchain/networks/solana/pools/Deep/ohlcv/minute?aggregate=15&limit=100&currency=usd&token=${MINT}`);
    // Cached like every display read; a token with no pool, or a bad address, is refused.
    await handle(get(`/v1/chart/${MINT}`), ENV, w.deps);
    expect(w.calls).toHaveLength(2);
    expect((await handle(get(`/v1/chart/${MINT}`), ENV, world(() => reply({ data: [] })).deps)).status).toBe(404);
    expect((await handle(get("/v1/chart/nope"), ENV, w.deps)).status).toBe(400);
    expect((await handle(get(`/v1/chart/${MINT}`), ENV, world(() => reply({}, 500)).deps)).status).toBe(502);
  });

  it("forwards a sentence to the agent only for a logged-in person", async () => {
    const { pair, pem } = await keys();
    const env = { ...ENV, PRIVY_VERIFICATION_KEY: pem };
    const w = world(() => reply({ form: { qty_total: 5 } }));
    const post = (authorization: string | null, body: unknown) =>
      new Request("https://worker.example/v1/parse", { method: "POST", headers: authorization ? { authorization } : {}, body: typeof body === "string" ? body : JSON.stringify(body) });
    const sentence = { text: "sell 50,000 over three days, not under 1.2 cents", mint: MINT, decimals: 9, extra: "dropped" };

    expect((await handle(post(null, sentence), env, w.deps)).status).toBe(401);
    expect((await handle(post("Bearer not-a-token", sentence), env, w.deps)).status).toBe(401);
    expect((await handle(post(`Bearer ${await token(pair.privateKey, claims({ exp: NOW_MS / 1000 - 1 }))}`, sentence), env, w.deps)).status).toBe(401);
    expect(w.calls).toHaveLength(0);

    const bearer = `Bearer ${await token(pair.privateKey, claims())}`;
    const ok = await handle(post(bearer, sentence), env, w.deps);
    expect(ok.status).toBe(200);
    expect(await ok.json()).toEqual({ form: { qty_total: 5 } });
    expect(w.calls).toHaveLength(1);
    expect(w.calls[0].url).toBe("https://agent.internal/parse");
    expect(w.calls[0].headers["x-service-token"]).toBe(ENV.SERVICE_TOKEN);
    // The person's token stays here, and only the three fields go on.
    expect(w.calls[0].headers.authorization).toBeUndefined();
    expect(JSON.parse(w.calls[0].body!)).toEqual({ text: sentence.text, mint: MINT, decimals: 9 });

    for (const bad of ["not json", { text: "x", mint: "nope", decimals: 9 }, { mint: MINT, decimals: 9 }, { text: "x", mint: MINT, decimals: "9" }]) {
      expect((await handle(post(bearer, bad), env, w.deps)).status).toBe(400);
    }
    expect((await handle(post(bearer, { text: "x".repeat(4_001), mint: MINT, decimals: 9 }), env, w.deps)).status).toBe(413);
    expect((await handle(get("/v1/parse", { authorization: bearer }), env, w.deps)).status).toBe(405);
    expect(w.calls).toHaveLength(1);
  });

  it("passes the agent's refusal of a form through as it is", async () => {
    const { pair, pem } = await keys();
    const w = world(() => reply({ problems: ["quantity", "deadline"] }, 422));
    const request = new Request("https://worker.example/v1/parse", { method: "POST", headers: { authorization: `Bearer ${await token(pair.privateKey, claims())}` }, body: JSON.stringify({ text: "dump it", mint: MINT, decimals: 9 }) });
    const refused = await handle(request, { ...ENV, PRIVY_VERIFICATION_KEY: pem }, w.deps);
    expect(refused.status).toBe(422);
    expect(await refused.json()).toEqual({ problems: ["quantity", "deadline"] });
  });

  it("reads a mandate's decisions and report from the agent", async () => {
    const w = world((url) => reply(url.endsWith("/report") ? { report: { qty_sold: 1 } } : { decisions: [] }));
    expect(await (await handle(get(`/v1/mandates/${MANDATE}/decisions`), ENV, w.deps)).json()).toEqual({ decisions: [] });
    expect(await (await handle(get(`/v1/mandates/${MANDATE}/report`), ENV, w.deps)).json()).toEqual({ report: { qty_sold: 1 } });
    expect(w.calls.map((c) => c.url)).toEqual([`https://agent.internal/mandates/${MANDATE}/decisions`, `https://agent.internal/mandates/${MANDATE}/report`]);
    expect(w.calls.every((c) => c.headers["x-service-token"] === ENV.SERVICE_TOKEN)).toBe(true);

    for (const bad of [`/v1/mandates/${MANDATE}/secrets`, `/v1/mandates/${MANDATE}`, `/v1/mandates/${MANDATE}/report/extra`, "/v1/mandates/..%2Fparse/report", "/v1/nothing", "/", "/v2/token/x"]) {
      expect((await handle(get(bad), ENV, w.deps)).status, bad).toBeGreaterThanOrEqual(400);
    }
    expect(w.calls).toHaveLength(2);

    const down = world(() => {
      throw new Error("connection refused");
    });
    const unreachable = await handle(get(`/v1/mandates/${MANDATE}/decisions`), ENV, down.deps);
    expect(unreachable.status).toBe(502);
    expect(await unreachable.json()).toEqual({ error: "the agent is not reachable" });
  });

  it("answers a preflight for the app and sends no CORS header without an app origin", async () => {
    const w = world(() => reply({}));
    const preflight = await handle(new Request("https://worker.example/v1/parse", { method: "OPTIONS" }), ENV, w.deps);
    expect(preflight.status).toBe(204);
    expect(preflight.headers.get("access-control-allow-origin")).toBe("https://broker.example");
    expect(preflight.headers.get("access-control-allow-headers")).toContain("authorization");
    const closed = await handle(get("/v1/nothing"), { ...ENV, APP_ORIGIN: undefined }, w.deps);
    expect(closed.headers.get("access-control-allow-origin")).toBeNull();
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
});
