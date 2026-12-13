# Broker simulation on Cloudflare

[Broker](https://broker.ansht.in) serves four pages and one read-only market endpoint. It simulates bids and payouts with real JUP/USDC market inputs. No wallet, RPC, signing service or database is connected.

## Market inputs

The Worker calls CoinGecko Pro's onchain multi-pool endpoint for three allowlisted Solana JUP/USDC addresses, with composition and volume breakdown enabled. It uses the pools' USDC-side dollar values to weight JUP prices and model reserves. The model treats a dollar as one USDC. If a pool omits its fee, the estimate uses 30 bps. Concentrated liquidity can give a better execution price.

The Worker sums signed five-minute net buy volume in dollars across eligible pools, then converts positive demand to JUP atoms. Zero or negative aggregate demand pauses slicing in the default scenario. Simulated auction bids are priced separately using the pool estimate. Other scenarios are explicit stress tests.

The Worker caches normalized data for up to 90 seconds per location. The planner polls once a minute, and both the Worker and the form refuse observations three minutes old or older. The timestamp describes the upstream HTTP observation, not a swap. A new run freezes that observation in tab storage for deterministic replay for up to four hours. The CSV includes simulated fills only.

## Rebuild locally

Use Node 24.10+, Chrome, pnpm 10 and Wrangler 4.136.3. Install the repository and web dependencies as described in the root README. Put only the server-side `COINGECKO_API_KEY` in a restricted environment file outside the repository. Building needs no key. The build captures HTML and React Server Component responses from Next.js on port 17886 and replaces the generated public directory.

```sh
cd deploy/cloudflare
node prepare.mjs
wrangler dev --local --config wrangler.json --port 8924 --inspector-port 9924 --env-file "$HOME/.config/broker/market.env"
```

Run `node verify.mjs` in a second terminal from this directory. The Playwright check covers live data, animation controls, reduced motion, auction, floor protection, payout, report persistence, fill inspection, CSV, mobile routes, rejected writes and recovery from a stale quote.

## Packaging

Bundle `worker.mjs` with its generated `coingecko.ts` and bind only `public/` to `ASSETS`. Preserve `run_worker_first: true` and `html_handling: "none"` for the HTML and React Server Component routes. Local development does not provision any domains. Keep scripts, secrets and development files outside the asset root.

## Publish the preview

Set `COINGECKO_API_KEY` as a Worker secret for `longtail-broker` before verifying the published site. Preserve it on subsequent releases. Wrangler uses the authenticated Cloudflare account and provisions the custom domain with TLS.

```sh
wrangler deploy --config wrangler.json --dry-run
wrangler deploy --config wrangler.json --keep-vars
node verify.mjs https://broker.ansht.in
```
