# Broker simulation on Cloudflare

The site serves six pages and read-only sample data from a single origin. It requires no wallet, keys, database or live RPC. Each simulation stays in the current browser tab. The example mandate uses LiteSVM account data and invented market activity.

## Rebuild locally

Start in a clean copy of this folder with Node 24, Chrome and Wrangler 4.136.3. The input archive comes from the Long Tail release. Check its SHA-256 before unpacking because the build imports code from it.

```sh
archive=../../../releases/broker-fixture.zip
echo "ea96f0439cda9f7dbfc42303ca4c85fe763039b3ea8f5f3b941ad697220ebcf8  $archive" | sha256sum -c - &&
  unzip -qo "$archive" &&
  node prepare.mjs
wrangler dev --local --config wrangler.json --port 8924 --inspector-port 9924
```

Run `node verify.mjs` in a second terminal from this directory. The check imports Playwright from the project’s installed dependencies. It exercises the auction, floor protection, payout, saved report, CSV, mobile routes and rejected writes.

## Packaging

Bundle `worker.mjs` with its generated `sample.mjs` and bind only `public/` to `ASSETS`. Preserve `run_worker_first: true` and `html_handling: "none"` for the HTML and React Server Component routes. Local development does not provision any domains. Keep the extracted fixture, scripts, tests and development files outside the asset root.


## Publish the preview

Run these commands from `deploy/cloudflare` after building and verifying the local site. Wrangler uses the authenticated Cloudflare account and provisions the custom domain with TLS. This Worker requires no secrets.

```sh
wrangler deploy --config wrangler.json --dry-run
wrangler deploy --config wrangler.json
node verify.mjs https://broker.ansht.in
```
