# Broker simulation on Cloudflare

The site serves six pages and read-only sample data from a single origin. It requires no wallet, keys, database or live RPC. Each simulation stays in the current browser tab. The example mandate uses LiteSVM account data and invented market activity.

## Rebuild locally

Use Node 24, Chrome, pnpm 10 and Wrangler 4.136.3. Install the repository and web dependencies as described in the root README. The build uses the local Broker fixture and captures the six HTML and React Server Component responses from Next.js on port 17886. It replaces the generated public directory.

```sh
cd deploy/cloudflare
node prepare.mjs
wrangler dev --local --config wrangler.json --port 8924 --inspector-port 9924
```

Run `node verify.mjs` in a second terminal from this directory. The check imports Playwright from the project’s installed dependencies. It exercises the animated preview, reduced-motion mode, auction, floor protection, payout, saved report, fill inspection, CSV, mobile routes and rejected writes.

## Packaging

Bundle `worker.mjs` with its generated `sample.mjs` and bind only `public/` to `ASSETS`. Preserve `run_worker_first: true` and `html_handling: "none"` for the HTML and React Server Component routes. Local development does not provision any domains. Keep the fixture, scripts, tests and development files outside the asset root.


## Publish the preview

Run these commands from `deploy/cloudflare` after building and verifying the local site. Wrangler uses the authenticated Cloudflare account and provisions the custom domain with TLS. This Worker requires no secrets.

```sh
wrangler deploy --config wrangler.json --dry-run
wrangler deploy --config wrangler.json
node verify.mjs https://broker.ansht.in
```
