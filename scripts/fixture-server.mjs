// Serves FIXTURE data on one local port, so the web app can be built,
// smoke-tested and screenshotted with no chain, Worker or agent running:
//
//   node scripts/fixture-server.mjs [--port 8788]
//
// * POST /rpc: Solana JSON-RPC getMultipleAccounts / getAccountInfo /
//   getProgramAccounts, answered with account bytes the program itself wrote
//   in a LiteSVM run (clients/broker/fixtures/broker.json: a working mandate
//   that sold 400 tokens at auction and 50 in a slice, and its settled
//   listing). Only the timestamps are moved to today, so nothing shows as
//   expired.
// * GET /v1/...: the Worker's routes, with invented token, pool, chart,
//   decision and report data. None of it is CoinGecko data.
//
// Build the app against it (README, "Verification"): every NEXT_PUBLIC_
// URL points here, and the program id is the fixture's placeholder.
import { createServer } from "node:http";
import { readFileSync } from "node:fs";

const port = Number(process.argv[process.argv.indexOf("--port") + 1] || 8788) || 8788;
const fixture = JSON.parse(readFileSync(new URL("../clients/broker/fixtures/broker.json", import.meta.url), "utf8"));
const program = fixture.programId;
const { mandate, listing } = fixture.pdas;
const MINT = fixture.inputs.mint;
const now = Math.floor(Date.now() / 1000);
const DAY = 86_400;
const ATTRIBUTION = "Data by CoinGecko API (https://www.coingecko.com/en/api). On-chain data provided by GeckoTerminal (https://www.geckoterminal.com)";

/** The sample's bytes with some i64 fields set (offsets from the fixture's own layouts). */
function bytes(sample, layout, times) {
  const data = Buffer.from(fixture.samples[sample].hex, "hex");
  for (const [field, value] of Object.entries(times)) data.writeBigInt64LE(BigInt(value), fixture.layouts[layout].fields[field]);
  return data.toString("base64");
}
const accounts = {
  [mandate]: bytes("mandate", "Mandate", { expiry: now + 3 * DAY, created_at: now - DAY, last_slice_at: now - 2 * 3600 }),
  [listing]: bytes("listingSettled", "Listing", { deadline: now - 6 * 3600, reveal_until: now - 6 * 3600, committed_at: 0 }),
};
const account = (key) => (accounts[key] ? { data: [accounts[key], "base64"], executable: false, lamports: 2_000_000, owner: program, rentEpoch: 0, space: Buffer.from(accounts[key], "base64").length } : null);

function rpc(body) {
  const result = (value) => ({ jsonrpc: "2.0", id: body.id, result: { context: { slot: 1 }, value } });
  switch (body.method) {
    case "getMultipleAccounts":
      return result(body.params[0].map(account));
    case "getAccountInfo":
      return result(account(body.params[0]));
    case "getProgramAccounts":
      return { jsonrpc: "2.0", id: body.id, result: [{ pubkey: mandate, account: account(mandate) }] };
    default:
      return { jsonrpc: "2.0", id: body.id, error: { code: -32601, message: `the fixture server does not answer ${body.method}` } };
  }
}

// Invented market: a token near $1.18 over the last day.
const price = (t) => 1.15 + 0.05 * Math.sin(t / 9_000) + 0.02 * Math.sin(t / 1_700);
const points = Array.from({ length: 96 }, (_, i) => {
  const t = now - (96 - i) * 900;
  return [t, Math.round(price(t) * 10_000) / 10_000];
});
const fills = [
  { ts: now - 6 * 3600, kind: "auction", qty: "400000000000", usdc: "480000000", tx_sig: "FixtureAuctionSettlement1111111111111111111111111111111111111111" },
  { ts: now - 2 * 3600, kind: "slice", qty: "50000000000", usdc: "45000000", tx_sig: "FixtureSlice111111111111111111111111111111111111111111111111111111" },
];
const decision = (id, ago, kind, rule, text, inputs, output, tx_sig = null) => ({ id, ts: now - ago, kind, inputs, rule, output, tx_sig, text });
const decisions = [
  decision(1, 7 * 3600, "list", "List the whole remainder as one block in a sealed-bid auction", "The pools could take about 958 dollars for 1,000 tokens at once, so the whole block goes to a 60 minute sealed-bid auction instead.", { mid_px: 1_180_000, dump_px: 958_653 }, { action: "list", block_qty: 1_000_000_000_000, minutes: 60 }, "FixtureList1111111111111111111111111111111111111111111111111111111"),
  decision(2, 7 * 3600 - 60, "open", "Open the auction; the program sets the reserve to the higher of the owner's minimum and the dump price", "Bids are taken for the next hour.", {}, { action: "open" }, "FixtureOpen1111111111111111111111111111111111111111111111111111111"),
  decision(3, 6 * 3600, "clear", "Clear the auction: the highest bid at or above the reserve wins", "One bid cleared the reserve: 400 tokens at 1.20.", {}, { action: "clear" }, "FixtureClear111111111111111111111111111111111111111111111111111111"),
  decision(4, 6 * 3600 - 30, "settle", "Settle: tokens to the winner and its payment to the listing", "The winner was paid its tokens and the listing its 480 dollars.", {}, { action: "settle" }, fills[0].tx_sig),
  decision(5, 2 * 3600, "slice", "Slice: a tenth of net buying, capped by the owner's maximum, only under 50 bps of impact and at or above the minimum price", "Buyers took about 500 tokens in five minutes, so 50 were sold into that, for 45 dollars.", { net_buy_qty: 500_000_000_000 }, { action: "slice", qty: 50_000_000_000, usdc: 45_000_000 }, fills[1].tx_sig),
  decision(6, 600, "wait", "Wait: no rule allows a step now", "Nobody is buying on balance, so there is nothing to sell into.", {}, { action: "wait", why: "no_buy_flow" }),
];

const routes = {
  [`/v1/token/${MINT}`]: { mint: MINT, name: "Fixture Token", symbol: "FIXT", decimals: 9, priceUsd: 1.18, image: null, attribution: ATTRIBUTION },
  [`/v1/pools/${MINT}`]: { rToken: "10000000000000", rUsdc: "11800000000", feeBps: 30, midPx: "1180000", pools: [{ address: "FixturePool", name: "FIXT / USDC", dex: "fixture", dollars: 11_800, priceUsd: 1.18, feeBps: 30 }], attribution: ATTRIBUTION },
  [`/v1/chart/${MINT}`]: { pool: "FixturePool", points, attribution: ATTRIBUTION },
  [`/v1/mandates/${mandate}/decisions`]: { decisions },
  [`/v1/mandates/${mandate}/report`]: {
    report: {
      qty_total: "1000000000000",
      qty_sold: "450000000000",
      proceeds: "525000000",
      sold_in_auction: "400000000000",
      sold_in_slices: "50000000000",
      achieved_px: "1166666",
      dump_px: "958653",
      dump_qty: String(decisions[0].output.block_qty),
      difference_bps: 2169,
      fills,
      note: "Sample data. The constant-product estimate can understate proceeds from a pool with concentrated liquidity.",
    },
  },
};

createServer(async (request, response) => {
  const url = new URL(request.url, "http://local");
  const reply = (body, status = 200) =>
    response.writeHead(status, { "content-type": "application/json", "access-control-allow-origin": "*", "access-control-allow-headers": "content-type, authorization, solana-client" }).end(JSON.stringify(body));
  if (request.method === "OPTIONS") return reply({});
  if (url.pathname === "/rpc" && request.method === "POST") {
    let text = "";
    for await (const chunk of request) text += chunk;
    return reply(rpc(JSON.parse(text)));
  }
  const body = routes[url.pathname];
  return body ? reply(body) : reply({ error: "not in the fixture" }, 404);
}).listen(port, "127.0.0.1", () => console.log(`fixture server on http://127.0.0.1:${port} (mandate ${mandate}, token ${MINT})`));
