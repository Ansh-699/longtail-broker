# Broker simulation on Cloudflare

[Broker](https://broker.ansht.in) serves four pages and two read-only endpoints. It simulates bids and payouts with real JUP/USDC or PRCL/USDC market inputs. No wallet, RPC, signing service or database is connected.

## Market inputs

`GET /v1/market` defaults to Jupiter (JUP). Use `GET /v1/market?symbol=PRCL` for Parcl. The order-size selector and the new mandate form both switch markets. Each form change clears the prior token's floor and draft. The original ticker stays attached to the saved simulation, report and CSV filename.

The Worker calls CoinGecko Pro's onchain multi-pool endpoint once for three allowlisted JUP/USDC addresses and one thinner Orca PRCL/USDC pool, with composition and volume breakdown enabled. The [Parcl mint](https://solscan.io/token/4LLbsb5ReP3yEtYzmXewyGjcir5uXtKFURtaEUVC2AHs) and the [Orca pair](https://www.geckoterminal.com/solana/pools/7AhWSjMiXtxgZ6tB39V65sF3Rguv6arkbLWyk2v9MxRV) were checked against CoinGecko metadata and pool composition. Both base mints have six decimals. Each market has its own reserves and net flow. A missing market disables its own estimates. The Worker checks each pool address and both mint addresses, then uses the pools' USDC-side dollar values to weight prices and model reserves. The model treats a dollar as one USDC. If a pool omits its fee, the estimate uses 30 bps. Concentrated liquidity can give a better execution price.

The Worker sums signed five-minute net buy volume in dollars across eligible pools, then converts positive demand to the selected token’s atoms. Zero or negative aggregate demand pauses slicing in the default scenario. Simulated auction bids are priced separately using the pool estimate. Other scenarios are explicit stress tests.

The Worker caches normalized data for up to 90 seconds per location. The planner polls once a minute, and both the Worker and the form refuse observations three minutes old or older. The timestamp describes the upstream HTTP observation, not a swap. A new run freezes that observation in tab storage for deterministic replay for up to four hours. The CSV includes simulated fills only.

## Agent watch

Every five minutes a scheduled event makes one fixed batch request and runs the same [slice checks](../../worker/src/watch.ts) as the mandate form. This adds at most 288 scheduled market reads a day under normal operation. The read-only `/v1/watch` endpoint cannot trigger jobs. It shows the last 30 minutes of checks. A separate Workers KV namespace receives one write per successful tick. Each batch expires in 30 minutes. Rows age out of the public feed by their original timestamps even if a later batch includes them. Allow for KV replication and cron propagation after deploying.

Each market gets an independent example. The proposal is the smallest of remaining quantity, a 50-token ceiling and a tenth of positive net buys. Impact rounds up to the nearest basis point. The fee-adjusted USDC quote must cover a floor at 95% of that observation’s midpoint. There is no custody or signing route. To stop the watch, remove the cron from the Worker triggers.

## Rebuild locally

Use Node 24.10+, Chrome, pnpm 10 and Wrangler 4.136.3. Install the repository and web dependencies as described in the root README. Put only the server-side `COINGECKO_API_KEY` in a restricted environment file outside the repository. Building needs no key. The build captures HTML and React Server Component responses from Next.js on port 17886 and replaces the generated public directory.

```sh
cd deploy/cloudflare
node prepare.mjs
wrangler dev --test-scheduled --local --config wrangler.json --port 8924 --inspector-port 9924 --env-file "$HOME/.config/broker/market.env"
```

Run `node verify.mjs` in a second terminal from this directory. The Playwright check covers both live markets, cross-market rejection, animation controls, reduced motion, auction, floor protection, payout, report persistence, fill inspection, CSV, mobile routes, rejected writes and recovery from a stale quote.

## Packaging

Bundle `worker.mjs` with its generated `coingecko.ts` and bind only `public/` to `ASSETS`. Preserve `run_worker_first: true` and `html_handling: "none"` for the HTML and React Server Component routes. Local development does not provision any domains. Keep scripts, secrets and development files outside the asset root.

## Publish the preview

Set `COINGECKO_API_KEY` as a Worker secret for `longtail-broker` before verifying the published site. Preserve it on subsequent releases. Wrangler uses the authenticated Cloudflare account and provisions the custom domain with TLS.

```sh
wrangler deploy --config wrangler.json --dry-run
wrangler deploy --config wrangler.json --keep-vars
node verify.mjs https://broker.ansht.in
```
