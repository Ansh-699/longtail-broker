# Broker on Cloudflare

One Worker, `longtail-broker`, on [broker.ansht.in](https://broker.ansht.in). It serves three things:

| What | How |
| --- | --- |
| The five pages (`/`, `/new`, `/plan`, `/m`, `/m/report`) and their assets | Static files from the web app's export. Cloudflare serves them without running the Worker, with the headers in `public/_headers` |
| `POST /rpc` | A JSON-RPC proxy to Solana devnet: a short list of read methods, and transactions only when they call the Broker program |
| `/v1/*` | A proxy to the two agents on the VM (status, activity, markets, mandate decisions, report, trail, faucet), the agents' heartbeat, and `/v1/market`, the mainnet reading from CoinGecko that the planner page works from |

The Worker runs only for `/rpc` and `/v1/*` (`run_worker_first` in `wrangler.json`). It holds no key that can sign, decodes no chain data and calls no model. Every route, limit, cache time and answer shape is in [`worker/CONTRACT.md`](../../worker/CONTRACT.md). The code is `worker.mjs` here (entry, cron, `/v1/market`) and [`worker/src`](../../worker/src) (everything else, with tests in `worker/test`).

Every sale on the hosted site is on devnet. The tokens are test tokens; devUSDC is Orca's devnet test dollar, not Circle USDC. `/v1/market` is mainnet data for the planner page, `/plan`, and its panel on the overview. The planner shows a plan and signs nothing, and no sale is priced or executed from that data.

The Worker has served the devnet site since about 15:00 UTC on 14 Dec 2026. The version, the checks that passed and what is still not verified are in the root [README](../../README.md#deployed-state), "Deployed state", and nowhere else.

## Configuration

Plain values, in `wrangler.json` under `vars`:

| Name | Value |
| --- | --- |
| `BROKER_PROGRAM_ID` | The hosted Broker program on Solana devnet, `7GCzW4qVR6PHfD5h7SeNJN7qcseaVPBnc12ER7FPM55D`, in the repository since 14 Dec 2026. For another instance, set its address here before building. With an empty value `prepare.mjs` does not build, and `/rpc` refuses every transaction and `getProgramAccounts` |
| `BROKER_API_URL` | The seller agent, `https://api.ansht.in/broker` |
| `BROKER_HOUSE_API_URL` | The house agent and its faucet, `https://api.ansht.in/broker/house` |
| `SOLANA_RPC_URL` | `https://rpc.magicblock.app/devnet` |
| `SOLANA_RPC_FALLBACK_URL` | `https://api.devnet.solana.com`, asked when the first fails, times out or answers 429 or 5xx |

Secrets, set once with `wrangler secret put <NAME> --config deploy/cloudflare/wrangler.json`:

| Name | Value |
| --- | --- |
| `SERVICE_TOKEN` | The same value as the VM's `WORKER_SERVICE_TOKEN`. Set on the deployed Worker since 14 Dec 2026 (its token routes, such as `/v1/activity`, answer 200). Without it the faucet answers 503 and the agents' token routes answer 502 |
| `COINGECKO_API_KEY` | For `/v1/market`. Already set on the deployed Worker; without it `/v1/market` answers 503 and nothing else changes |

Bindings: KV `WATCH` (the heartbeat rows, key `agent-heartbeat-v1`), and three per-IP rate limits, `RPC_LIMIT` (300 a minute), `API_LIMIT` (120) and `FAUCET_LIMIT` (2). Rate-limit namespaces `2101` to `2103` belong to this Worker: another Worker on the account that reuses an id shares its counter. The limits are approximate and per Cloudflare location; the strict faucet caps (one kit per address, per hour, per day) are in the house agent.

A cron runs every five minutes, reads both agents' `/status` and keeps the last 12 results, so the site can show an unreachable VM as unreachable.

## Build

Node 24.10+, pnpm 10, Wrangler 4.136.3 or newer. Install the repository and `web/` dependencies as the root README describes.

```sh
NEXT_PUBLIC_AGENT_ADDRESS=<seller agent address> \
NEXT_PUBLIC_HOUSE_ADDRESS=<house address> \
node deploy/cloudflare/prepare.mjs
```

`prepare.mjs` reads the program from `wrangler.json`, builds the web app for devnet (`next build`, static export to `web/out`), copies it to `deploy/cloudflare/public` with the `_headers` file, and fails (removing that folder) if a page is missing, if no built file names the program, or if any file still contains `rehearsal`, `Simulate a sale` or `FIXT`. `NEXT_PUBLIC_USDC_MINT` defaults to devUSDC. The build needs no key and no network.

## Content security policy

`prepare.mjs` writes one policy into `public/_headers`, for every static file:

```
default-src 'none'; script-src 'self' 'unsafe-inline' https://static.cloudflareinsights.com; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self' https://cloudflareinsights.com; frame-ancestors 'none'; base-uri 'none'; form-action 'none'
```

Everything is the site's own origin except two sources, both for Cloudflare Web Analytics. It is switched on for the zone, so Cloudflare adds its beacon script (`https://static.cloudflareinsights.com/beacon.min.js/...`) to every page it serves. Up to the first version deployed on 14 Dec 2026, which was live until about 16:35 UTC, the policy blocked that script, and every page logged a policy error in the browser's console. The policy now allows that one script origin and the beacon's reporting endpoint, `https://cloudflareinsights.com`, and nothing wider: no other script host, no frame, no outside font or image, and none of Privy's hosts. `'unsafe-inline'` is there for the inline scripts and styles of Next's static export.

Seen on the deployed site: the three versions deployed since about 16:35 UTC on 14 Dec 2026 carry this policy (root README, "Deployed state"). At 18:37 UTC that day, and at 23:17 UTC on the version deployed at 23:09:58 UTC, each of the five pages answered with exactly the policy above in its `content-security-policy` header. In headless Chrome at 18:30 UTC and again at 23:18 UTC the overview and the planner logged no console error or warning, and the beacon posted to the site's own `/cdn-cgi/rum`, which `'self'` covers. Nothing was posted to `https://cloudflareinsights.com`, in those loads or in the load of 16:43 UTC (`docs/runbook.md`, "The Worker and the site").

Cloudflare's documentation says a beacon that Cloudflare injects itself reports to the site's own `/cdn-cgi/rum`, and that `cloudflareinsights.com` is the endpoint of a beacon embedded by hand. Both were allowed so the beacon could not fail either way. The loads above agree with the documentation, so `https://cloudflareinsights.com` can be removed from `connect-src`. It is still in the policy.

The other way to a clean console is to switch Web Analytics off for the zone in the Cloudflare dashboard. Then remove both sources.

## Deploy and verify

```sh
export WRANGLER_SEND_METRICS=false
wrangler deploy --config deploy/cloudflare/wrangler.json --dry-run
wrangler deploy --config deploy/cloudflare/wrangler.json --keep-vars
node deploy/cloudflare/verify.mjs https://broker.ansht.in
```

`verify.mjs` checks the deployed site from outside and exits 1 on any failure: the five pages answer 200 with the security headers; no page, script or stylesheet the pages name contains the simulator's strings; both agents ticked in the last 60 seconds; markets, activity and the heartbeat answer; `/rpc` reads devnet and serves the accounts of the program the seller agent reports (so the Worker's `BROKER_PROGRAM_ID` matches the VM); `/rpc` refuses `requestAirdrop`, a batch, another program's accounts, and a `sendTransaction` and `simulateTransaction` that do not call Broker; `/v1/watch`, `/v1/parse`, `/v1/ai/status`, `/v1/house/offer` and `/v1/token/*` are 404; `/v1/market` answers. It sends nothing to a cluster and asks for no faucet kit. The heartbeat's first row appears up to five minutes after the first deployment; until then the check says so and passes.

## Run it locally

```sh
wrangler dev --local --test-scheduled --config deploy/cloudflare/wrangler.json --port 8924 \
  --var BROKER_PROGRAM_ID:<program> --var SERVICE_TOKEN:<token>
curl "http://127.0.0.1:8924/cdn-cgi/handler/scheduled"   # one cron run
node deploy/cloudflare/verify.mjs http://127.0.0.1:8924
```

Local `/rpc` calls reach the real devnet RPC. Point `BROKER_API_URL` and `BROKER_HOUSE_API_URL` at local agents with two more `--var` flags.

## Stop it

Remove the cron from `triggers` to stop the heartbeat. Removing `/rpc` or `/v1/*` from `run_worker_first` takes that part of the Worker out of the path without touching the pages.
