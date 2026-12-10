import { describe, expect, it } from "vitest";

import { handle, type Deps, type Env } from "../src/index.ts";

// The Worker's display reads against the real CoinGecko API, through the
// Worker's own handler. Opt-in, five calls, nothing stored; a failure names
// fields, never values:
//
//   set -a; . <a file defining COINGECKO_API_KEY>; set +a; COINGECKO_LIVE=1 pnpm vitest run worker/test/live.test.ts
const live = process.env.COINGECKO_LIVE === "1" && !!process.env.COINGECKO_API_KEY;
/** BONK: pools on several venues, 5 decimals. */
const MINT = "DezXAZ8z7PnrnRJjz3wXBoRgixCa6xjnB7YaB1pPB263";
const ENV: Env = { COINGECKO_API_KEY: process.env.COINGECKO_API_KEY ?? "", SERVICE_TOKEN: "", AGENT_ORIGIN: "", PRIVY_VERIFICATION_KEY: "", PRIVY_APP_ID: "" };
const deps: Deps = { fetch: (input, init) => fetch(input, init), now: () => Date.now(), cache: new Map() };
const get = async (path: string) => {
  const response = await handle(new Request(`https://worker.example${path}`), ENV, deps);
  expect(response.status, path).toBe(200);
  return response.json();
};

describe.skipIf(!live)("the Worker against the live API", () => {
  it("shapes the token for the form", async () => {
    const token = await get(`/v1/token/${MINT}`);
    for (const field of ["name", "symbol", "decimals", "priceUsd", "image"]) expect(token[field], `${field} is null`).not.toBeNull();
    expect(token.decimals).toBe(5);
  });

  it("measures the pools at the market's price, from their composition", async () => {
    const [token, depth] = [await get(`/v1/token/${MINT}`), await get(`/v1/pools/${MINT}?decimals=5`)];
    expect(depth.pools.length).toBeGreaterThanOrEqual(1);
    for (const field of ["rToken", "rUsdc", "midPx"]) expect(BigInt(depth[field]) > 0n, field).toBe(true);
    // midPx is USDC atoms per 1e9 token atoms: a whole token (1e5 atoms) is midPx / 1e10 dollars.
    expect(Math.abs(Number(depth.midPx) / 1e10 / token.priceUsd - 1), "the pools' price against the token's").toBeLessThan(0.05);
  });

  it("draws the market line from the deepest pool", async () => {
    const line = await get(`/v1/chart/${MINT}`);
    expect(line.points.length).toBeGreaterThan(10);
    const times = line.points.map(([time]: [number, number]) => time);
    expect(times).toEqual([...times].sort((a, b) => a - b));
    expect(line.points.every(([, close]: [number, number]) => close > 0)).toBe(true);
    // 100 candles of 15 minutes: the newest within that day. On 10 Dec 2026 it was 1.7 hours old.
    const age = Date.now() / 1000 - times.at(-1);
    console.log(`newest candle: ${Math.round(age / 60)} minutes old`);
    expect(age).toBeLessThan(25 * 3_600);
  });
});
