# Broker Worker: what the browser may call

Written 14 Dec 2026 by lane BR-C. The web app codes against this file. A change
to a shape is made here first, with a dated line under this paragraph.

Changes:
- 14 Dec 2026: `/rpc` decodes legacy and version 0 transactions. The newer version 1 layout is refused like any transaction that does not call Broker. No answer shape changed.
- 14 Dec 2026: `/v1/market` now also feeds the planner page, `/plan` ("Plan a sale on mainnet data"). The route, its answer shape, its cache and its one CoinGecko endpoint are unchanged: the page needs nothing the answer did not already carry (`rToken`, `rUsdc`, `feeBps`, `midPx`, `flow`, `asOf`, `pools`). `coingecko.ts` exports `MARKET_CACHE_SECONDS` (90), the reuse time the page prints; a Worker test fails if the entry uses another number.

One Worker, `longtail-broker`, on `https://broker.ansht.in`. It runs only for
`POST /rpc` and `/v1/*`. Every other path is a static file served by Cloudflare
without invoking the Worker (the web build's `out/`). Everything is same-origin:
there is no CORS header and `OPTIONS` is refused.

Proxied shapes are defined in [`agent/API.md`](../agent/API.md); "seller" and
"house" below mean its two sections. The Worker adds and strips nothing in a
proxied body.

## Conventions

- Every Worker answer under `/v1/*` is JSON. A refusal is `{"error": "<one sentence>"}`, sometimes with more fields (listed per route). Agent refusals pass through unchanged with the agent's own status, `error` and `reason`.
- **The VM is down** is always `502 {"error": "the seller agent is not reachable", "upstream": "seller"}` (or `house agent`, `"house"`). It is sent when the request to the VM fails, times out (8 s; 60 s for the faucet), or comes back as something that is not JSON. A wrong service token between Worker and VM is `502 {"error": "the seller agent refused the Worker's service token", "upstream": "seller"}`. Any body carrying `upstream` came from the Worker, not the agent.
- **Per-IP limits** are Cloudflare rate-limit bindings: approximate, counted per Cloudflare location, 60 second window. Over the limit: `429 {"error": "too many requests; try again in a minute"}` with `retry-after: 60` (on `/rpc` the JSON-RPC error shape below).
- **Cache** means the Worker reuses a `200` answer for that many seconds (per isolate) and sends `cache-control: public, max-age=<seconds left>`. Anything else is `no-store`. Refusals are never cached.
- Wrong method on a known route: `405`. Unknown route under `/v1/`: `404 {"error": "not found"}`.

## Routes

| Route | Method | Per-IP limit | Cache | Answer |
| --- | --- | --- | --- | --- |
| `/rpc` | POST | 300 / 60 s (`RPC_LIMIT`) | none | JSON-RPC, see below |
| `/v1/agent/status` | GET | 120 / 60 s (`API_LIMIT`, shared by every row marked API; counted only when the Worker has to ask the VM, so a reused answer is free) | 10 s | as agent/API.md seller `GET /status` |
| `/v1/markets` | GET | API | 10 s | as agent/API.md seller `GET /markets` |
| `/v1/activity?limit=N` | GET | API | 10 s per `limit` | as agent/API.md seller `GET /activity`. `limit` is optional; when present it must be an integer 1..200, else `400` |
| `/v1/mandates/:id/decisions` | GET | API | 10 s | as agent/API.md seller `GET /mandates/{mandate}/decisions` |
| `/v1/mandates/:id/report` | GET | API | 10 s | as agent/API.md seller `GET /mandates/{mandate}/report` |
| `/v1/mandates/:id/trail` | GET | API | 15 s (on top of the agent's own 15 s) | as agent/API.md seller `GET /mandates/{mandate}/trail`. The Worker decodes nothing |
| `/v1/house/status` | GET | API | 10 s | as agent/API.md house `GET /status` |
| `/v1/heartbeat` | GET | none | 30 s | Worker's own, see below |
| `/v1/faucet` | POST | 2 / 60 s (`FAUCET_LIMIT`) | none | as agent/API.md house `POST /faucet`, every status in its table. Body `{"address": "<wallet address>"}`, at most 256 bytes. The Worker adds: `400 {"error": "an address is needed"}` for a body that is not that, `413` over 256 bytes, `503 {"error": "the faucet is not configured"}` when the Worker has no service token. It can take up to 45 seconds |
| `/v1/market?symbol=JUP\|PRCL` | GET | none | up to 90 s per Cloudflare location | Worker's own, see below. Mainnet data for the planner page: a plan only, never execution |

`:id` must look like an address (base58, 32 to 44 characters), else `400 {"error": "not a mandate address"}`.

Not served in pass 1 (all `404`): `/v1/parse` (the seller's `/parse` needs a
language model and this build has none, so the form is filled by hand),
`/v1/ai`, `/v1/ai/status`, `/v1/house/offer`. Removed for good: `/v1/watch`,
`/v1/token/:mint`, `/v1/pools/:mint`, `/v1/chart/:mint`, and `/v1/cg/*` (the
agent's CoinGecko proxy for rollup mode, never deployed; the hosted agent reads
Orca). Devnet tokens and depth come from `/v1/markets`; the report's price
line is `report.line`.

## `POST /rpc`

One JSON-RPC 2.0 call to Solana **devnet** per request. The body is forwarded
as sent, and the upstream's answer and status come back unchanged
(`cache-control: no-store`). Use it as the URL of `createSolanaRpc`. There is
no WebSocket: confirm by polling `getSignatureStatuses`.

Allowed methods:

`getAccountInfo`, `getMultipleAccounts`, `getBalance`, `getTokenAccountBalance`,
`getLatestBlockhash`, `getSignatureStatuses`, `getSlot`, `getBlockTime`,
`getMinimumBalanceForRentExemption`, `getTransaction`, and with conditions:

- `getProgramAccounts`: only when `params[0]` is the Broker program (`NEXT_PUBLIC_BROKER_PROGRAM_ID`).
- `sendTransaction`, `simulateTransaction`: `params[1].encoding` must be `"base64"`, and at least one top-level instruction of the transaction must call the Broker program (legacy and version 0 transactions are decoded; version 1 is refused). A transaction that only creates a token account or moves tokens is refused: put those instructions in the same transaction as the Broker instruction.

Refusals use the JSON-RPC error shape, `{"jsonrpc": "2.0", "id": <the request's id or null>, "error": {"code": <n>, "message": "<one sentence>"}}`, with these HTTP statuses:

| Status | `code` | When |
| --- | --- | --- |
| `400` | `-32600` | Not JSON, a batch (array), or not a JSON-RPC call |
| `403` | `-32601` | Method not on the list |
| `403` | `-32602` | `getProgramAccounts` for another program; a transaction that is not base64 or does not call Broker |
| `405` | `-32600` | Not `POST` |
| `413` | `-32600` | Body over 4,096 bytes (over 6,144 bytes for `sendTransaction` and `simulateTransaction`: 4,096 of base64 transaction plus 2,048 of envelope) |
| `429` | `-32005` | Per-IP limit, with `retry-after: 60` |
| `502` | `-32000` | Neither devnet RPC answered (the second is tried when the first fails, times out after 10 s, or answers 429 or 5xx) |

`@solana/kit` throws on any non-2xx status, so a refusal surfaces as an HTTP
error with that status.

Budget: 300 calls a minute per IP. `rollup-kit-web`'s `execute` polls every
100 ms by default (`pollMs`), which is 600 calls a minute while a transaction
is pending: pass `pollMs: 1000` or slower.

## `GET /v1/heartbeat`

Every five minutes a cron reads both agents' `/status` and keeps the last 12
results (one hour).

```json
{
  "interval_seconds": 300,
  "rows": [
    {
      "at": 1797243000,
      "seller": {"reachable": true, "alive": true, "status": 200, "last_tick_at": 1797242990},
      "house":  {"reachable": false, "alive": false, "status": null, "last_tick_at": null}
    }
  ],
  "seller_down_since": null,
  "house_down_since": 1797242400
}
```

- `rows` is newest first, at most 12, `[]` before the first cron run. `at` is when the Worker asked (unix seconds). If `rows[0].at` is more than 11 minutes old the cron itself is not running: show the heartbeat as unknown, not as up.
- `reachable`: `/status` answered `200` with JSON within 8 seconds. `status` is the HTTP status received, `null` when there was none.
- `alive`: reachable, and `last_tick_at` is within `4 × tick_seconds` of `at` (the rule in agent/API.md). A process that answers but has stopped ticking is `reachable: true, alive: false`.
- `seller_down_since`, `house_down_since`: `null` when the newest row is alive or there are no rows. Otherwise the `at` of the oldest row in the unbroken run of not-alive rows ending at the newest. When all 12 rows are down it is the oldest row's `at`: say "for at least an hour".

## `GET /v1/market`

Mainnet JUP/USDC or PRCL/USDC pool depth, fee and five-minute net buying from
CoinGecko's onchain (GeckoTerminal) API. The planner page (`/plan`) and its
panel on the overview run the agent's rules on it and show the result as a
plan. Nothing on devnet is priced or executed from it, and nothing is signed
or sent from that page.

One upstream call serves both tokens:
`/onchain/networks/solana/pools/multi/{4 allowlisted pools}?include_composition=true&include_volume_breakdown=true`.
One answer is reused for up to 90 seconds per Cloudflare location
(`MARKET_CACHE_SECONDS`), so a location makes about one call every 90 seconds
while visitors ask (960 a day if they never stop) and none while nobody asks.
Two isolates that miss the cache in the same moment each make one call. After
a failed call an isolate waits 20 seconds before it asks again.

`200`:

```json
{
  "name": "Jupiter", "symbol": "JUP", "decimals": 6, "mint": "<mainnet mint>",
  "rToken": "<token atoms>", "rUsdc": "<USDC atoms>", "feeBps": 30, "midPx": "<USDC atoms per 1e9 token atoms>",
  "pools": [{"address": "", "name": "", "dex": "", "dollars": 0, "priceUsd": 0, "feeBps": 30}],
  "attribution": "Data by CoinGecko API (...). On-chain data provided by GeckoTerminal (...)",
  "asOf": 1797243000, "netBuyUsd": 12.5, "flow": "<token atoms>"
}
```

- `rToken`, `rUsdc`, `midPx`, `feeBps`: the token's allowlisted pools seen as one constant-product pool at the pools' own price, weighted by the dollars on their other side. A pool that states no fee counts as 30 bps.
- `netBuyUsd`: buys less sells over the last five minutes, in dollars, summed over those pools (`net_buy_volume_usd.m5`). `flow` is the same in token atoms at `midPx`, and `"0"` when sells were larger.
- `asOf`: when CoinGecko's answer was made (unix seconds, from the upstream's `date` and `age` headers), not the time of the last swap.
- `pools`: what went in, deepest first. `attribution` names the source of every number: all of them come from that one onchain endpoint.

`400` (empty body) for another `symbol`; `503 {"error": "Market data is unavailable. Please retry."}` when CoinGecko did not answer or the observation is three minutes old or older; `405` for another method.

## Types the web may import from `worker/src`

`coingecko.ts`: `TOKENS`, `POOLS`, `JUP`, `PRCL`, `JUP_POOLS`, `PRCL_POOLS`, `QUOTE_LIFETIME`, `MARKET_CACHE_SECONDS`, `ATTRIBUTION`, `isMarketSymbol`, `MarketSymbol`, `Snapshot`, `Depth`.
`watch.ts`: `inspectSlice`. `observe` and `Observation` go away with `/v1/watch`: stop importing them.
