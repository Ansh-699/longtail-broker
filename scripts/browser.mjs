// LOCAL TEST: canned replies, synthetic prices, a throwaway signing key, no chain.
//
// A headless walk of the built site at 320, 768 and 1280 px. One local server
// serves the static export (`web/out`) and answers every route of
// `worker/CONTRACT.md` the pages call: `POST /rpc` and `/v1/*`, same origin,
// in the shapes of `agent/API.md`. Account bytes are the ones the program
// wrote in LiteSVM (`clients/broker/fixtures/broker.json`) with their times
// moved to today. Nothing is sent to any cluster.
//
//   cd web && env <the values this script prints when the build does not match> pnpm build --webpack
//   node scripts/browser.mjs            # SHOTS=<directory> also writes a screenshot of each scene
//
// What it covers: the overview with a live, a silent and an unreachable
// agent; the seller form refusing while the agent is silent; the starter
// kit; create, cancel and close signed through the Wallet Standard by a key
// made for this run (each signature is verified here), with the buttons each
// state offers; a mandate page with decisions, their amounts in whole tokens
// and a failed step's cause; a report with its trail in three states: it
// agrees with the mandate account, it is behind an open mandate (and stays
// behind past a few polls, on a fake clock), its fills do not add up on a
// closed one; the mainnet planner on a canned CoinGecko reading: allowed,
// too slow for the deadline, waiting, and no reading, with no wallet control
// on the page even while a wallet is connected.
// What it cannot cover: a real wallet extension, and Solana devnet itself.
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { existsSync, mkdirSync, readFileSync, readdirSync, statSync } from "node:fs";
import { extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";
import { generateKeyPairSigner, getAddressEncoder, getCompiledTransactionMessageDecoder, getSignatureFromTransaction, getTransactionDecoder, verifySignature } from "@solana/kit";
import { SYSTEM_PROGRAM_ID, TOKEN_PROGRAM_ID, ataPda, keyPairSigner } from "rollup-kit-web";
import { bookPda, configPda, listingPda, mandatePda, ListingStatus, MandateStatus, Opcode } from "../clients/broker/src/index.ts";

const fixture = JSON.parse(readFileSync(new URL("../clients/broker/fixtures/broker.json", import.meta.url), "utf8"));
const OUT = fileURLToPath(new URL("../web/out/", import.meta.url));
const recorded = (name) => fixture.instructions.find((ix) => ix.name === name).args;
const PROGRAM = fixture.programId;
const { mint: MINT, usdcMint: USDC, owner: OWNER } = fixture.inputs;
const AGENT = recorded("createMandate").agent;
const REPORTER = recorded("initConfig").reporter;
const HOUSE = recorded("placeBid").bidder;
const BIDDER = recorded("placeSealedBid").bidder;
const STRANGER = recorded("initConfig").admin;
const POOL = fixture.pdas.feeVault; // Any address: the pool link only has to open the explorer.
const { mandate: MANDATE, listing: LISTING, book: BOOK } = fixture.pdas;
const BUILD = { NEXT_PUBLIC_BROKER_PROGRAM_ID: PROGRAM, NEXT_PUBLIC_USDC_MINT: USDC, NEXT_PUBLIC_AGENT_ADDRESS: AGENT, NEXT_PUBLIC_HOUSE_ADDRESS: HOUSE };

// The build inlines its addresses: a build made for other ones cannot be tested against this fixture.
const built = existsSync(join(OUT, "index.html")) && readdirSync(join(OUT, "_next/static"), { recursive: true })
  .filter((path) => path.endsWith(".js")).map((path) => readFileSync(join(OUT, "_next/static", path), "utf8")).join("");
if (!built || Object.values(BUILD).some((value) => !built.includes(value))) {
  console.error(`web/out is missing or was built for other addresses. Build it for this fixture first:\n\n  cd web && env ${Object.entries(BUILD).map(([name, value]) => `${name}=${value}`).join(" ")} NEXT_PUBLIC_PRIVY_APP_ID= pnpm build --webpack\n`);
  process.exit(2);
}

const signer = await generateKeyPairSigner();
const wallet = keyPairSigner(signer);
const now = () => Math.floor(Date.now() / 1000);
const DAY = 86_400;
const L = fixture.layouts;

/** What the canned services answer, changed between scenes. */
const world = { seller: "live", auction: "settled", report: "agrees", funded: false, kits: 1, own: null, sent: [], buying: true };

/** A sample's bytes with some fields set (offsets from the fixture's own layouts). */
function sample(name, layout, { times = {}, bytes = {}, amounts = {}, counts = {} } = {}) {
  const data = Buffer.from(fixture.samples[name].hex, "hex");
  const at = (field) => L[layout].fields[field];
  for (const [field, value] of Object.entries(times)) data.writeBigInt64LE(BigInt(value), at(field));
  for (const [field, value] of Object.entries(amounts)) data.writeBigUInt64LE(BigInt(value), at(field));
  for (const [field, value] of Object.entries(counts)) data.writeUInt32LE(value, at(field));
  for (const [field, value] of Object.entries(bytes)) data[at(field)] = value;
  return data;
}
const settings = sample("config", "Config", { bytes: { bid_mode: 1 }, counts: { reveal_secs: 60 } });
settings.fill(0, L.Config.fields.validator, L.Config.fields.validator + 32);
const mintData = Buffer.alloc(82);
mintData.set([9, 1], 44);
const CONFIG = await configPda(PROGRAM);
const [walletToken, walletUsdc] = await Promise.all([ataPda(signer.address, MINT), ataPda(signer.address, USDC)]);
const tokenAccount = (amount) => {
  const data = Buffer.alloc(165);
  data.writeBigUInt64LE(amount, 64);
  return data;
};

/** Every account the pages may read, as the scene has it. */
function accounts() {
  const open = world.auction === "open";
  const held = (data, owner = PROGRAM, lamports = 2_000_000) => ({ data, owner, lamports });
  return {
    [MINT]: held(mintData, TOKEN_PROGRAM_ID),
    [CONFIG]: held(settings),
    // The sample mandate sold 400 at auction and 50 in a slice. While its auction is open it has sold nothing yet.
    [MANDATE]: held(sample("mandate", "Mandate", {
      times: { expiry: now() + 3 * DAY, created_at: now() - DAY, last_slice_at: now() - 2 * 3600 },
      ...(open ? { bytes: { status: MandateStatus.Listed, live: 1 }, amounts: { qty_sold: 0, proceeds: 0 } }
        // The report whose fills do not add up belongs to a mandate its owner has closed.
        : world.report === "disputed" ? { bytes: { status: MandateStatus.Closed } } : {}),
    })),
    [LISTING]: held(open
      ? sample("listingOpen", "Listing", { times: { deadline: now() + 240, reveal_until: now() + 300 }, bytes: { mode: 1 } })
      : sample("listingSettled", "Listing", { times: { deadline: now() - 6 * 3600, reveal_until: now() - 6 * 3600, committed_at: 0 }, bytes: { mode: 1 } })),
    ...(open ? { [BOOK]: held(sample("book", "Book")) } : {}),
    ...(world.own ? { [world.own.address]: held(world.own.state) } : {}),
    [signer.address]: held(Buffer.alloc(0), SYSTEM_PROGRAM_ID, world.funded ? 4_000_000 : 0),
    ...(world.funded ? { [walletToken]: held(tokenAccount(5_000_000_000n), TOKEN_PROGRAM_ID), [walletUsdc]: held(tokenAccount(80_000n), TOKEN_PROGRAM_ID) } : {}),
  };
}
const encoded = (account) => account ? { data: [account.data.toString("base64"), "base64"], executable: false, lamports: account.lamports, owner: account.owner, rentEpoch: 0, space: account.data.length } : null;

/** `sendTransaction`: the signature must be the wallet's, and the last instruction one of the three the owner signs. */
async function accept([wire, options]) {
  assert.equal(options?.encoding, "base64");
  const tx = getTransactionDecoder().decode(Buffer.from(wire, "base64"));
  assert(await verifySignature(signer.keyPair.publicKey, tx.signatures[signer.address], tx.messageBytes), "the transaction is not signed by the connected wallet");
  const { staticAccounts, instructions } = getCompiledTransactionMessageDecoder().decode(tx.messageBytes);
  const ix = instructions.at(-1);
  assert.equal(staticAccounts[ix.programAddressIndex], PROGRAM);
  const data = Buffer.from(ix.data);
  const fields = L.Mandate.fields;
  if (data[0] === Opcode.CREATE_MANDATE) {
    const id = data.readBigUInt64LE(1);
    const address = await mandatePda(PROGRAM, signer.address, id);
    assert.equal(staticAccounts[ix.accountIndices[2]], address);
    assert(Buffer.from(getAddressEncoder().encode(AGENT)).equals(data.subarray(9, 41)), "the mandate names the hosted agent");
    const state = sample("mandate", "Mandate", {
      times: { expiry: data.readBigInt64LE(69), created_at: now(), last_slice_at: 0 },
      amounts: { id, qty_total: data.readBigUInt64LE(41), min_px: data.readBigUInt64LE(49), max_slice_qty: data.readBigUInt64LE(57), qty_sold: 0, proceeds: 0 },
      counts: { listings: 0, slices: 0, min_gap: data.readUInt32LE(65) },
      bytes: { status: MandateStatus.Open, live: 0 },
    });
    state.set(getAddressEncoder().encode(signer.address), fields.owner);
    world.own = { address, state, qty: data.readBigUInt64LE(41), minPx: data.readBigUInt64LE(49) };
  } else {
    assert.equal(staticAccounts[ix.accountIndices[1]], world.own?.address);
    assert([Opcode.CANCEL_MANDATE, Opcode.CLOSE_MANDATE].includes(data[0]));
    world.own.state[fields.status] = data[0] === Opcode.CANCEL_MANDATE ? MandateStatus.Cancelled : MandateStatus.Closed;
  }
  world.sent.push(data[0]);
  return getSignatureFromTransaction(tx);
}

/** `POST /rpc`: the Worker's allowlist, answered from the scene. */
async function rpc({ id, method, params }) {
  const result = (value) => [200, { jsonrpc: "2.0", id, result: value }];
  const wrapped = (value) => result({ context: { slot: 1 }, value });
  switch (method) {
    case "getMultipleAccounts":
      return wrapped(params[0].map((key) => encoded(accounts()[key])));
    case "getProgramAccounts": {
      assert.equal(params[0], PROGRAM);
      const [{ dataSize }, , { memcmp }] = params[1].filters;
      const rows = dataSize === L.Listing.size
        ? (memcmp.bytes === "1" && world.auction === "open" ? [LISTING] : [])
        : memcmp.bytes === OWNER ? [MANDATE] : memcmp.bytes === signer.address && world.own ? [world.own.address] : [];
      return result(rows.map((pubkey) => ({ pubkey, account: encoded(accounts()[pubkey]) })));
    }
    case "getLatestBlockhash":
      return wrapped({ blockhash: MINT, lastValidBlockHeight: 100 });
    case "getSignatureStatuses":
      return wrapped(params[0].map(() => ({ slot: 1, confirmations: null, err: null, confirmationStatus: "confirmed" })));
    case "sendTransaction":
      return result(await accept(params));
    default:
      return [403, { jsonrpc: "2.0", id, error: { code: -32601, message: `the fixture does not allow ${method}` } }];
  }
}

const sig = (name) => `Fixture${name}`.padEnd(64, "1");
const market = () => ({
  mint: MINT, symbol: "devTEST", name: "Local test token", pool: POOL, decimals: 9, measured_at: now() - (world.seller === "live" ? 6 : 306),
  mid_px: 1_180_000, r_token: "10000000000000", r_usdc: 11_800_000_000, fee_bps: 30, net_buy_qty: 500_000_000_000,
  error: world.seller === "live" ? null : "the agent stopped measuring",
});
const sellerStatus = () => ({
  role: "seller", program: PROGRAM, cluster: "devnet", mode: "local", build_sha: "fixture", usdc_mint: USDC,
  addresses: { agent: { address: AGENT, lamports: 812_345_678, low_sol: false }, reporter: { address: REPORTER, lamports: 99_000_000, low_sol: false } },
  low_sol: false, venue: "orca", venue_name: "Orca Whirlpools", markets: [market()],
  last_tick_at: now() - (world.seller === "live" ? 5 : 300), tick_seconds: 15, mandates_live: 2, listings_live: 1,
  caps: { live_listings: { cap: 6, used: 1 }, listings_per_day: { cap: 20, used: 3, resets_at: now() + 3600 }, min_mandate_usdc_atoms: 50_000, min_sol_lamports: 50_000_000 },
  payer: null,
});
const houseStatus = () => ({
  role: "house", program: PROGRAM, cluster: "devnet", mode: "local", build_sha: "fixture", usdc_mint: USDC,
  addresses: {
    house: { address: HOUSE, lamports: 500_000_000, low_sol: false, usdc_atoms: 20_000_000, tokens: [{ mint: MINT, symbol: "devTEST", atoms: 0 }] },
    faucet: { address: STRANGER, lamports: 300_000_000, low_sol: false, usdc_atoms: 4_000_000, tokens: [{ mint: MINT, symbol: "devTEST", atoms: 250_000_000_000 }] },
  },
  low_sol: false, last_tick_at: now() - 4, tick_seconds: 15,
  house: { agent: AGENT, resale: false, inventory_cap: 100_000_000_000, bids_open: 1 },
  faucet: {
    token_mint: MINT, token_symbol: "devTEST", kit: { sol_lamports: 4_000_000, token_atoms: 5_000_000_000, usdc_atoms: 80_000 },
    kits: { per_day: { cap: 8, used: world.kits, resets_at: now() + 3600 }, per_hour: { cap: 2, used: world.kits }, total: 12 },
    available: true, unavailable: null,
  },
});
function heartbeat() {
  const beat = (alive) => ({ reachable: alive, alive, status: alive ? 200 : null, last_tick_at: alive ? now() - 20 : null });
  const down = world.seller === "live" ? 0 : 3;
  const rows = Array.from({ length: 6 }, (_, i) => ({ at: now() - 40 - i * 300, seller: beat(i >= down), house: beat(true) }));
  return { interval_seconds: 300, rows, seller_down_since: down ? rows[down - 1].at : null, house_down_since: null };
}

// "disputed": the slice's proceeds logged as 0, as the hosted agent did on 14 Dec 2026.
const fills = () => [
  { ts: now() - 6 * 3600, kind: "auction", qty: "400000000000", usdc: "480000000", tx_sig: sig("Settle"), source: "log" },
  { ts: now() - 2 * 3600, kind: "slice", qty: "50000000000", ...(world.report === "disputed" ? { usdc: "0", source: "log" } : { usdc: "45000000", source: "chain" }), tx_sig: sig("Slice") },
];
const RETRY = "The step could not be completed; it is tried again after a wait that doubles each time";
const SLICE = "Slice: a tenth of net buying, capped by the owner's maximum, only under 50 bps of impact and at or above the minimum price";
const REFUSED = "the RPC refused the transaction: custom program error 0x1771";
const decision = (id, ago, kind, rule, text, inputs, output, tx_sig = null) => ({ id, mandate: MANDATE, ts: now() - ago, kind, inputs, rule, output, tx_sig, text });
const decisions = () => [
  decision(1, 7 * 3600, "list", "List the whole remainder as one block in a sealed-bid auction", "The pool would pay about 958 devUSDC for 1,000 tokens at once, so the whole block goes to a 60 minute sealed-bid auction instead.", { mid_px: 1_180_000, dump_px: 958_653 }, { action: "list", block_qty: 1_000_000_000_000, minutes: 60 }, sig("List")),
  // A failed step as the agent logged it before it recorded causes, then one that carries its cause.
  decision(7, 7 * 3600 - 30, "failed", RETRY, `${RETRY}. tried again in 15 seconds.`, {}, { attempted: { action: "open" }, retry_in: 15 }),
  // Amounts in atoms and a time in unix seconds, as the agent's stored sentences have them.
  decision(2, 7 * 3600 - 60, "open", "Open the auction; the program sets the reserve to the higher of the owner's minimum and the dump price", "Open the auction; the program sets the reserve to the higher of the owner's minimum and the dump price. block 1000000000000 token atoms; bids close at unix time 1797261309.", {}, { action: "open", listing: LISTING }, sig("Open")),
  decision(3, 6 * 3600, "clear", "Clear the auction: the highest bid at or above the reserve wins", "One bid cleared the reserve: 400 tokens at 1.20.", {}, { action: "clear", listing: LISTING }, sig("Clear")),
  decision(4, 6 * 3600 - 30, "settle", "Settle: tokens to the winner and its payment to the listing", "The winner was paid its tokens and the listing its 480 devUSDC.", {}, { action: "settle", listing: LISTING, winner: BIDDER }, sig("Settle")),
  decision(8, 3 * 3600, "failed", RETRY, `${RETRY}. because ${REFUSED}; tried again in 15 seconds.`, {}, { attempted: { action: "slice" }, retry_in: 15, error: REFUSED }),
  // The slice as the hosted agent logged its first one: proceeds 0. The report's fill for the same transaction has the amount from the chain.
  decision(5, 2 * 3600, "slice", SLICE, `${SLICE}. slice 50000000000 token atoms; net buying in the last 5 minutes 500000000000 token atoms; share of net buying sold 10%; price impact in bps 5; impact limit in bps 50; quote after slippage 44550000 USDC atoms; least the swap may pay 44550000 USDC atoms; received 0 USDC atoms.`, { net_buy_qty: 500_000_000_000 }, { action: "slice", qty: 50_000_000_000, usdc: 0 }, sig("Slice")),
  decision(6, 600, "wait", "Wait: no rule allows a step now", "Nobody is buying on balance, so there is nothing to sell into.", {}, { action: "wait", why: { why: "no_slice" } }),
];
/** Twelve steps that sent a transaction and three that did not: the overview lists the latest ten of the twelve. */
const activity = () => Array.from({ length: 15 }, (_, i) =>
  decision(100 - i, 60 + i * 90, i % 5 === 0 ? "wait" : "slice", "Slice rule", "Rule text for the card.", {}, { action: "slice" }, i % 5 === 0 ? null : sig(`Step${i}x`)));
const report = () => ({
  qty_total: "1000000000000", qty_sold: "450000000000", proceeds: "525000000", sold_in_auction: "400000000000", sold_in_slices: "50000000000",
  achieved_px: "1166666", dump_px: "958653", dump_qty: 1_000_000_000_000, difference_bps: 2169, fills: fills(),
  // "behind": built before the slice landed, while the mandate account already counts it.
  ...(world.report === "behind" ? { qty_sold: "400000000000", proceeds: "480000000", sold_in_slices: 0, achieved_px: 1_200_000, difference_bps: 2517, fills: fills().slice(0, 1) } : {}),
  line: Array.from({ length: 24 }, (_, i) => [now() - (24 - i) * 1200, Math.round(1_180_000 + 40_000 * Math.sin(i / 3))]),
  note: "The dump estimate assumes one constant-product pool at the price measured when the block was listed.",
});
const zeroReport = (own) => ({ qty_total: String(own.qty), qty_sold: 0, proceeds: 0, sold_in_auction: 0, sold_in_slices: 0, achieved_px: null, dump_px: null, dump_qty: null, difference_bps: null, fills: [], line: [], note: "Nothing is sold yet." });
const step = (ago, signer, ok, ...actions) => ({ signature: sig(`Trail${ago}`), slot: 500_000_000 - ago, block_time: now() - ago, signer, ok, actions });
const trail = () => ({
  mandate: MANDATE, read_at: now() - 3, truncated: false, pending: 0,
  trail: [
    step(25_300, OWNER, true, "create_mandate"), step(25_200, AGENT, true, "list_block"), step(25_140, AGENT, true, "open_auction"),
    step(24_000, BIDDER, true, "place_bid"), step(23_900, HOUSE, true, "place_bid"), step(21_700, BIDDER, true, "reveal_bid"), step(21_690, HOUSE, true, "reveal_bid"),
    step(21_600, AGENT, true, "clear"), step(21_570, AGENT, true, "settle"), step(21_560, AGENT, true, "claim_refund"), step(21_550, AGENT, true, "withdraw_listing"),
    step(21_540, AGENT, true, "close_book"), step(9_000, AGENT, false, "slice_swap"), step(7_200, AGENT, true, "slice_swap"), step(3_000, STRANGER, true),
  ],
});
const reference = () => ({
  name: "Jupiter", symbol: "JUP", decimals: 6, mint: "JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN",
  rToken: "400000000000", rUsdc: "100000000000", feeBps: 30, midPx: "250000000",
  pools: [{ address: "4Ui9QdDNuUaAGqCPcDSp191QrixLzQiLxJ1Gnqvz3szP", name: "JUP / USDC", dex: "fixture", dollars: 100_000, priceUsd: 0.25, feeBps: 30 }],
  // 50 JUP of net buying in five minutes, or net selling: the planner's rules wait on the second.
  attribution: "Canned reply of the local test, not CoinGecko data.", asOf: now() - 5, ...(world.buying ? { netBuyUsd: 12.5, flow: "50000000" } : { netBuyUsd: -165.75, flow: "0" }),
});

/** `/v1/*`: `[status, body]`, or nothing for a route the Worker does not serve. */
function api(method, url, body) {
  const down = [502, { error: "the seller agent is not reachable", upstream: "seller" }];
  const seller = (answer) => world.seller === "down" ? down : [200, answer()];
  const [, , resource, id, tail] = url.pathname.split("/");
  if (method === "POST" && url.pathname === "/v1/faucet") {
    assert.deepEqual(body, { address: signer.address });
    if (world.funded) return [429, { error: "this address already had a starter kit", reason: "already_served" }];
    world.funded = true;
    world.kits += 1;
    return [200, { signature: sig("FaucetKit"), address: signer.address, kit: { sol_lamports: 4_000_000, token_mint: MINT, token_atoms: 5_000_000_000, usdc_mint: USDC, usdc_atoms: 80_000 } }];
  }
  if (method !== "GET") return;
  switch (url.pathname) {
    case "/v1/agent/status": return seller(sellerStatus);
    case "/v1/markets": return seller(() => ({ venue: "orca", venue_name: "Orca Whirlpools", usdc_mint: USDC, markets: [market()] }));
    case "/v1/activity": return seller(() => ({ decisions: activity().slice(0, Number(url.searchParams.get("limit") ?? 50)) }));
    case "/v1/house/status": return [200, houseStatus()];
    case "/v1/heartbeat": return [200, heartbeat()];
    case "/v1/market": return url.searchParams.get("symbol") === "JUP" ? [200, reference()] : [503, { error: "Market data is unavailable. Please retry." }];
  }
  if (resource !== "mandates" || !["decisions", "report", "trail"].includes(tail)) return;
  const own = world.own?.address === id ? world.own : null;
  if (id !== MANDATE && !own) return tail === "decisions" ? seller(() => ({ decisions: [] })) : [404, { error: "no such mandate" }];
  const settled = !own && world.auction === "settled";
  return seller(() => tail === "decisions" ? { decisions: settled ? decisions() : [] }
    : tail === "report" ? { report: settled ? report() : zeroReport(own ?? { qty: 1_000_000_000_000n }) }
    // While the auction is open the agent has read one transaction of the sample mandate's four so far.
    : settled ? trail() : { mandate: id, read_at: now(), truncated: false, pending: own ? 0 : 3, trail: own ? [] : trail().trail.slice(0, 1) });
}

const TYPES = { ".html": "text/html; charset=utf-8", ".js": "text/javascript", ".css": "text/css", ".txt": "text/plain", ".json": "application/json", ".otf": "font/otf", ".woff2": "font/woff2", ".svg": "image/svg+xml", ".ico": "image/x-icon" };
/** A file of the export, found the way Cloudflare's assets find it: the path, `<path>.html`, `<path>/index.html`. */
function asset(pathname) {
  const clean = normalize(decodeURIComponent(pathname)).replace(/^([/\\]|\.\.)+/, "");
  return [clean, `${clean}.html`, join(clean, "index.html")].map((candidate) => join(OUT, candidate)).find((path) => path.startsWith(OUT) && existsSync(path) && statSync(path).isFile());
}

const failures = [];
const server = createServer(async (request, response) => {
  const url = new URL(request.url, "http://local");
  const json = (status, body) => response.writeHead(status, { "content-type": "application/json", "cache-control": "no-store" }).end(JSON.stringify(body));
  try {
    let text = "";
    for await (const chunk of request) text += chunk;
    if (url.pathname === "/rpc") return json(...(request.method === "POST" ? await rpc(JSON.parse(text)) : [405, { jsonrpc: "2.0", id: null, error: { code: -32600, message: "POST only" } }]));
    if (url.pathname.startsWith("/v1/")) return json(...(api(request.method, url, text ? JSON.parse(text) : null) ?? [404, { error: "not found" }]));
    const path = request.method === "GET" && asset(url.pathname);
    if (!path) return response.writeHead(404).end();
    response.writeHead(200, { "content-type": TYPES[extname(path)] ?? "application/octet-stream" }).end(readFileSync(path));
  } catch (error) {
    // An assertion inside a canned reply must fail the run, not only the request.
    failures.push(error);
    json(500, { error: String(error) });
  }
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const site = `http://127.0.0.1:${server.address().port}`;

const browser = await chromium.launch({ channel: process.env.CHROME_CHANNEL || "chrome", headless: true });
const shots = process.env.SHOTS;
if (shots) mkdirSync(shots, { recursive: true });
const checked = [];
try {
  for (const width of [320, 768, 1280]) {
    const context = await browser.newContext({ viewport: { width, height: 900 }, reducedMotion: "reduce" });
    const page = await context.newPage();
    page.setDefaultTimeout(15_000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    // Nothing outside this machine: explorer and wallet links are checked by their address, never opened.
    await page.route("**/*", (route) => new URL(route.request().url()).hostname === "127.0.0.1" ? route.continue() : route.abort());
    await page.exposeFunction("signWire", async (bytes) => Array.from(await wallet.signTransaction(Uint8Array.from(bytes))));
    // A Wallet Standard wallet that registers after the page has loaded, as an extension does.
    await page.addInitScript((address) => {
      const account = { address, publicKey: new Uint8Array(32), chains: ["solana:devnet"], features: ["solana:signTransaction"] };
      const standard = {
        version: "1.0.0", name: "Disposable signer", icon: "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciLz4=", chains: ["solana:devnet"], accounts: [],
        features: {
          "standard:connect": { version: "1.0.0", connect: async () => ({ accounts: [account] }) },
          "solana:signTransaction": { version: "1.0.0", signTransaction: async ({ transaction }) => [{ signedTransaction: Uint8Array.from(await window.signWire(Array.from(transaction))) }] },
        },
      };
      const register = (api) => api.register(standard);
      setTimeout(() => {
        window.dispatchEvent(Object.assign(new Event("wallet-standard:register-wallet"), { detail: register }));
        window.addEventListener("wallet-standard:app-ready", ({ detail }) => register(detail));
      }, 400);
    }, signer.address);

    const text = (value, options) => page.getByText(value, options).first().waitFor();
    /** Ends a scene: nothing wider than the screen, no uncaught error, no word the product may not use. */
    async function scene(name) {
      // Wider than the screen means a horizontal scrollbar: the layout is broken at this width.
      const [scroll, inner] = await page.evaluate(() => [document.documentElement.scrollWidth, innerWidth]);
      assert(scroll <= inner, `${name} at ${width}px is ${scroll}px wide`);
      const body = await page.evaluate(() => document.body.innerText);
      assert(!/\bAI\b|simulat|rehears|\bFIXT\b/i.test(body), `${name} uses a word this build may not: ${body.match(/\bAI\b|simulat\w*|rehears\w*|\bFIXT\b/i)?.[0]}`);
      // An amount is in whole tokens under the token's own name: never a count of atoms, never "USDC" for the test dollar
      // (the two places that may say USDC are "not Circle USDC" and the mainnet reference pair).
      assert(!/\d (?:[A-Za-z]+ ){0,2}atoms\b/.test(body), `${name} shows raw atoms: ${body.match(/\d+ (?:[A-Za-z]+ ){0,2}atoms\b/)?.[0]}`);
      assert(!/(?<!Circle )(?<!\/)\bUSDC\b/.test(body), `${name} calls the test dollar USDC: ${body.match(/.{0,40}(?<!Circle )(?<!\/)\bUSDC\b/)?.[0]}`);
      assert.deepEqual(errors, [], `${name} at ${width}px`);
      assert.deepEqual(failures.map(String), [], `${name} at ${width}px`);
      if (shots) await page.screenshot({ path: join(shots, `${name}-${width}.png`), fullPage: true, animations: "disabled" });
      checked.push(`${name}@${width}`);
    }

    // The overview with both agents alive and an auction open.
    Object.assign(world, { seller: "live", auction: "open" });
    await page.goto(site);
    await text("Last tick", { exact: false });
    assert.equal(await page.locator(".agent .chip", { hasText: "Live" }).count(), 2);
    await text(/Alive at the last check, \d{4}-\d\d-\d\d \d\d:\d\d UTC\./);
    await text("0.8123 SOL", { exact: false });
    await text("7 of 8", { exact: true });
    const pool = page.locator("table.markets a", { hasText: POOL.slice(0, 4) });
    assert.equal(await pool.getAttribute("href"), `https://explorer.solana.com/address/${POOL}?cluster=devnet`);
    await text("1.18 devUSDC", { exact: true });
    await text("10,000 devTEST against 11,800 devUSDC");
    await text("Bids close in", { exact: false });
    await text("A book holds at most 16 bids. A bid that is not revealed cannot win and costs nothing.", { exact: false });
    await page.locator("#activity ~ table tbody tr").nth(9).waitFor();
    assert.equal(await page.locator("#activity ~ table tbody tr").count(), 10);
    const links = await page.locator("#activity ~ table a[href^='https://explorer.solana.com/tx/']").evaluateAll((all) => all.map((a) => a.getAttribute("href")));
    assert.equal(links.length, 10);
    assert(links.every((href) => href.endsWith("?cluster=devnet")));
    await text("Mainnet data from CoinGecko. Not used for execution.", { exact: false });
    await text("JUP/USDC on mainnet", { exact: false });
    await text("$12.50 net buying in 5 min", { exact: false });
    assert.equal(await page.locator(".reference .attribution a").count(), 2);
    await scene("overview-live");

    // The panel is the way into the planner, and carries the token and the size over.
    const PLAN_ONLY = "Plan only. Mainnet data from CoinGecko. Nothing is signed or sent. The hosted agent executes on Solana devnet with test tokens.";
    /** Nothing on the planner can connect, sign or sell: no wallet control in the header or the page, no primary button. */
    const cannotSign = async () => {
      await text(PLAN_ONLY, { exact: true });
      assert.equal(await page.getByRole("button", { name: /wallet|disconnect|sign|sell|fund/i }).count(), 0, "a wallet or signing control on the planner");
      assert.equal(await page.locator(".wallet, .wallets, button.primary, [popovertarget]").count(), 0, "a wallet or signing control on the planner");
      assert.equal(await page.locator("header.site nav a[aria-current='page']").innerText(), "Planner");
    };
    await page.getByRole("link", { name: "Open the planner with 1,000 JUP" }).click();
    await page.waitForURL(`${site}/plan?symbol=JUP&size=1000`);
    await text("Plan a sale on mainnet data", { exact: true });
    await cannotSign();
    assert.equal(await page.locator("#quantity").inputValue(), "1000");
    // 400,000 JUP against $100,000 at 0.30%: 1,000 JUP at once pays 248.62, 0.248628 each, above the floor of 0.2375.
    await text(/Selling 1,000 JUP at once would return about \$248\.62 now, an average of \$0\.248628 per JUP\. An estimate, more likely too low than too high\./);
    await page.locator("section[aria-label='Auction reserve'] .chip", { hasText: "$0.248628 per JUP" }).waitFor();
    await page.locator("section[aria-label='First slice'] .chip", { hasText: "Allowed on this reading" }).waitFor();
    await text("Once the auction is over, the slice rules would allow a first slice of 5 JUP on this reading. A tenth of the net buying of the last five minutes sets its size.");
    assert.deepEqual(await page.locator("section[aria-label='First slice'] .terms .tag").allInnerTexts().then((tags) => tags.map((tag) => tag.toLowerCase())), ["sets the size"]);
    assert.equal(await page.locator("section[aria-label='First slice'] .terms div", { hasText: "A tenth of net buying" }).locator(".tag").count(), 1);
    await text("Slices alone would need at least 3h 24m for the whole block: 200 slices of up to 5 JUP, one every 60 seconds, after the shortest auction (5 minutes). The deadline is 2d 0h away, so it fits.");
    await text(/Read from CoinGecko at \d{4}-\d\d-\d\d \d\d:\d\d:\d\d UTC, \d+ s ago\. This page asks again every 60 seconds\. The Worker reuses one CoinGecko answer for up to 90 seconds and refuses a reading 3 minutes old or older\./);
    // Both attribution lines beside the reading and again under the plan worked out from it.
    for (const where of [".ticket", "aside"]) {
      assert.equal(await page.locator(`${where} .attribution a[href='https://www.coingecko.com/en/api']`, { hasText: "Data by CoinGecko API" }).count(), 1, where);
      assert.equal(await page.locator(`${where} .attribution a[href='https://www.geckoterminal.com']`, { hasText: "On-chain data provided by GeckoTerminal" }).count(), 1, where);
    }
    assert.equal(await page.locator(".ticket a[href='https://www.geckoterminal.com/solana/pools/4Ui9QdDNuUaAGqCPcDSp191QrixLzQiLxJ1Gnqvz3szP']").count(), 1);
    await scene("plan");

    // Three hours are not enough for 200 slices: said, with both times.
    await page.locator("#deadlineHours").fill("3");
    await page.locator("section[aria-label='The remainder'] .chip", { hasText: "Cannot finish in time" }).waitFor();
    await text("Slices alone cannot finish the whole block before the deadline at this rate: 200 slices of up to 5 JUP, one every 60 seconds, after the shortest auction (5 minutes), need at least 3h 24m, and the deadline is 3h 00m away.");
    await scene("plan-late");

    // Opened by its own address: the block starts at 2% of the pools' depth. With net selling the rules wait and say why.
    world.buying = false;
    await page.goto(`${site}/plan`);
    await page.locator("section[aria-label='First slice'] .chip", { hasText: "The rules would wait" }).waitFor();
    assert.equal(await page.locator("#quantity").inputValue(), "8000");
    await text("The rules would wait: nobody bought on balance in the last five minutes, so there is nothing to sell into.");
    assert.deepEqual(await page.locator("section[aria-label='First slice'] .terms .tag").allInnerTexts().then((tags) => tags.map((tag) => tag.toLowerCase())), ["stops it"]);
    await text("Net selling in the last five minutes: $165.75.", { exact: false });
    await cannotSign();
    await scene("plan-wait");
    world.buying = true;

    // A token the Worker has no reading for: no plan, in so many words, and nothing left over from the other token.
    await page.locator("#token").selectOption("PRCL");
    await text("No current mainnet reading", { exact: true });
    await text("Mainnet PRCL data is unavailable. No plan is shown.", { exact: false });
    assert.equal(await page.locator(".slice-check, .depth").count(), 0);
    await cannotSign();
    await scene("plan-unavailable");

    // The same page when the seller has stopped ticking: said in so many words, with since when.
    Object.assign(world, { seller: "silent", auction: "settled" });
    await page.goto(site);
    await text(/The seller agent has not ticked for 5 min\./);
    await page.locator(".agent .chip.stopped", { hasText: "Silent" }).waitFor();
    await text(/Down since \d{4}-\d\d-\d\d \d\d:\d\d UTC\./);
    await text("No auction is open.");
    await text("The last pool measurement is 5 min old: the agent stopped measuring.");
    await scene("overview-silent");

    // And when the VM does not answer at all.
    world.seller = "down";
    await page.goto(site);
    await page.locator(".agent .chip", { hasText: "Unreachable" }).waitFor();
    assert((await page.getByText("The seller agent is not reachable.").count()) >= 3, "the agent card, the markets and the activity each say so");
    await scene("overview-unreachable");

    // The seller form refuses while the agent is silent: connected, with the button there and disabled.
    world.seller = "silent";
    await page.goto(`${site}/new?mint=${MINT}`);
    await page.getByRole("button", { name: "Connect wallet" }).first().click();
    await page.getByRole("button", { name: "Disposable signer" }).click();
    await text(`${signer.address.slice(0, 4)}…${signer.address.slice(-4)}`);
    await page.getByRole("alert").filter({ hasText: /The agent has not ticked for 5 min\. A mandate signed now would lock tokens that nobody works\. Nothing will be signed\./ }).waitFor();
    await text("No current pool measurement");
    assert(await page.getByRole("button", { name: "Sign and fund the mandate" }).isDisabled());
    await scene("new-refused");

    // With that wallet connected and remembered, the planner still shows no wallet control; the next page does.
    await page.goto(`${site}/plan`);
    await page.locator("section[aria-label='First slice']").waitFor();
    await page.waitForTimeout(1_000); // the wallet registers 400 ms after load and reconnects silently
    await cannotSign();
    await page.getByRole("link", { name: "Overview" }).click();
    await text(`${signer.address.slice(0, 4)}…${signer.address.slice(-4)}`);

    // A mandate while its auction is open.
    Object.assign(world, { seller: "live", auction: "open" });
    await page.goto(`${site}/m?id=${MANDATE}`);
    await text("Auction in progress", { exact: true });
    await text("2 of 16 bids placed", { exact: false });
    await text("Bids are hashes until the deadline", { exact: false });
    await text("A book holds at most 16 bids. A bid that is not revealed cannot win and costs nothing.");
    await scene("mandate-auction");

    // Its report before anything sold, with the trail still being read: said, not shown as complete.
    await page.goto(`${site}/m/report?id=${MANDATE}`);
    await text("3 more transactions were found on Solana and are not read yet.", { exact: false });
    assert.equal(await page.locator("table.trail tbody tr").count(), 1);
    await text("No sale and no pool price sample yet.");
    await scene("report-pending");

    // The same mandate after it: the result, the split, and each decision labelled as rule text.
    world.auction = "settled";
    await page.goto(`${site}/m?id=${MANDATE}`);
    await text("Auction result", { exact: true });
    await text(/Auction 40% · Slices 5%/);
    await text("Sold a slice", { exact: true });
    await text("525 devUSDC", { exact: true });
    await page.locator(".events li").nth(7).waitFor();
    assert.equal(await page.locator(".events li").count(), 8);
    assert.equal(await page.locator(".events .tag", { hasText: "Rule text" }).count(), 8);
    assert.equal(await page.locator(".events a[href^='https://explorer.solana.com/tx/']").count(), 5);
    // The agent's stored sentence is in atoms; the page writes whole tokens with their symbols, and the rule once.
    const slice = await page.locator(".events li", { hasText: "Sold a slice" }).innerText();
    assert(slice.includes("slice 50 devTEST; net buying in the last 5 minutes 500 devTEST;"), slice);
    assert(slice.includes("quote after slippage 44.55 devUSDC; least the swap may pay 44.55 devUSDC; received 0 devUSDC."), slice);
    // The row was logged with 0; its transaction paid 45. The page says both and which one counts.
    assert(slice.includes("On Solana this slice’s transaction paid the vault 45 devUSDC: the agent read that from the transaction afterwards. Its row was logged with 0 devUSDC, and the chain’s figure is the one that counts."), slice);
    assert.equal(await page.locator(".events li .risk").count(), 1);
    assert.equal(slice.split(SLICE).length - 1, 1, "the rule is not printed a second time under its own sentence");
    await text("block 1000 devTEST; bids close at 2026-12-14 15:15 UTC.", { exact: false });
    // A failed step: the cause when the row carries one (its sentence says it, so once), and that there is none when it does not.
    assert.equal(await page.locator(".events li", { hasText: "Cause not recorded." }).count(), 1);
    assert.equal(await page.locator(".events li", { hasText: `because ${REFUSED}; tried again in 15 seconds.` }).count(), 1);
    assert.equal(await page.getByText(`Cause: ${REFUSED}`).count(), 0);
    // The connected wallet is not the owner, the mandate has not expired: no button, and the reason.
    await text("This wallet is not the owner’s. Only the owner can cancel or close before the mandate expires; after that any wallet may close it, and the owner is paid.");
    assert.equal(await page.getByRole("button", { name: /Cancel the mandate|Close and pay out/ }).count(), 0);
    await scene("mandate");

    // Its report: the figures, the chart with the pool price line, the trail read from Solana, the file.
    await page.getByRole("link", { name: "Report" }).click();
    await page.waitForURL(`${site}/m/report?id=${MANDATE}`);
    await text("+21.69%");
    await text("Venue: Orca Whirlpools on devnet.", { exact: false });
    await text("Orca’s devnet test dollar, not Circle USDC", { exact: false });
    await text("450 devTEST sold", { exact: true });
    await text("1,000 devTEST at once", { exact: true });
    await page.getByRole("note").filter({ hasText: "550 devTEST remain unsold" }).waitFor();
    await page.locator("svg circle").nth(1).waitFor({ state: "attached" });
    assert.equal(await page.locator("svg circle").count(), 2);
    await page.locator("svg polyline").waitFor({ state: "attached" });
    await text("Every transaction, read from Solana", { exact: true });
    await page.locator("table.trail tbody tr").nth(14).waitFor();
    assert.equal(await page.locator("table.trail tbody tr").count(), 15);
    assert.deepEqual(await page.locator("table.trail .tag").allInnerTexts().then((labels) => labels.map((label) => label.toLowerCase())),
      ["owner", "agent", "agent", "bidder", "house", "bidder", "house", "agent", "agent", "agent", "agent", "agent", "agent", "agent", "other"]);
    assert.equal(await page.locator("table.trail a[href^='https://explorer.solana.com/tx/'][href$='?cluster=devnet']").count(), 15);
    assert.equal(await page.locator("table.trail tr", { hasText: "Failed on chain" }).count(), 1);
    await text("No Broker instruction (a token transfer)");
    assert.equal(await page.locator("table.decisions tbody tr").count(), 8);
    // In the table a row's sentence is folded away, so a failed step's cause is in the row itself.
    assert.equal(await page.locator("table.decisions tr", { hasText: `Cause: ${REFUSED}` }).count(), 1);
    assert.equal(await page.locator("table.decisions tr", { hasText: "Cause not recorded." }).count(), 1);
    // The report agrees with the mandate account: no standing note, and the logged fills add up to the account's totals.
    assert.equal(await page.locator("p.risk[role='note']").count(), 0);
    assert.equal(await page.getByText("Checking again").count(), 0);
    assert.equal(await page.locator("section[aria-labelledby='fills'] tbody tr").count(), 2);
    // Each amount says where the agent took it from: its own row, or the fill's transaction on Solana.
    assert.deepEqual(await page.locator("section[aria-labelledby='fills'] td[data-label='Received']").allInnerTexts().then((cells) => cells.map((cell) => cell.toLowerCase().replace(/\s+/g, " "))), ["480 devusdc log", "45 devusdc chain"]);
    await text("These fills add up to 450 devTEST for 525 devUSDC. The mandate account on Solana: 450 devTEST sold for 525 devUSDC.");
    const [download] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Download 2 logged fills (CSV)" }).click()]);
    const csv = readFileSync(await download.path(), "utf8").split("\r\n");
    assert.equal(csv[0], "time_utc,kind,tokens,devusdc,transaction");
    assert.equal(csv.length, 4);
    assert(csv[1].endsWith(`,auction,400,480,${sig("Settle")}`), csv[1]);
    await scene("report");

    // The same sale on a mandate its owner has closed, with the slice's proceeds logged as 0: the report is still
    // drawn from the account's totals, says which two figures disagree and by how much, and promises nothing.
    world.report = "disputed";
    await page.goto(`${site}/m/report?id=${MANDATE}`);
    await text("The mandate account on Solana has received 525 devUSDC. The fills in the seller agent’s log add up to 480 devUSDC, which is 45 devUSDC less. The chain’s figure is the one that counts: the totals and the price comparison on this page come from the mandate account. The fills are listed as the agent logged them, and their prices are left off the chart.");
    await text("+21.69%");
    await text("450 devTEST sold", { exact: true });
    await page.locator("svg polyline").waitFor({ state: "attached" });
    assert.equal(await page.locator("svg circle").count(), 0, "no fill price is drawn from amounts that do not add up");
    assert.equal(await page.locator("section[aria-labelledby='fills'] tbody tr").count(), 2);
    assert.deepEqual(await page.locator("section[aria-labelledby='fills'] td[data-label='Received']").allInnerTexts().then((cells) => cells.map((cell) => cell.toLowerCase().replace(/\s+/g, " "))), ["480 devusdc log", "0 devusdc log"]);
    await text("These fills add up to 450 devTEST for 480 devUSDC. The mandate account on Solana: 450 devTEST sold for 525 devUSDC.");
    await page.locator("table.trail tbody tr").nth(14).waitFor();
    assert.equal(await page.getByText("Checking again").count(), 0);
    await scene("report-disputed");
    // Its mandate page: closed, so no button for anyone, and it says so.
    await page.goto(`${site}/m?id=${MANDATE}`);
    await text("Closed: the vault was paid out to the owner’s wallet. Nothing is left to cancel or close.");
    assert.equal(await page.getByRole("button", { name: /Cancel the mandate|Close and pay out/ }).count(), 0);

    // An open mandate whose report was built before the last slice: held back, with both sets of totals and a promise
    // to check again. The promise ends: 50 seconds on (a fake clock), the page says which figures count instead.
    world.report = "behind";
    await page.clock.install();
    await page.goto(`${site}/m/report?id=${MANDATE}`);
    await page.getByRole("status").filter({ hasText: "The seller agent’s report and the mandate account give different totals. The report: 400 of 1,000 devTEST sold for 480 devUSDC. The account on Solana: 450 of 1,000 devTEST sold for 525 devUSDC. The mandate is still being worked and the report can be a step behind, so it is not shown yet. Checking again every 15 seconds. The totals below are read from the mandate account on Solana." }).waitFor();
    await text("450 of 1,000 devTEST", { exact: true });
    assert.equal(await page.locator(".figures").count(), 0);
    await page.locator("table.trail tbody tr").nth(14).waitFor();
    await scene("report-behind");
    await page.clock.fastForward(50_000);
    await page.getByRole("note").filter({ hasText: "The chain’s figures are the ones that count. The agent’s price comparison was worked out from its own totals, so it is not shown." }).waitFor();
    assert.equal(await page.getByText("Checking again").count(), 0);
    assert.equal(await page.locator(".figures").count(), 0);
    await scene("report-outlasted");
    world.report = "agrees";

    await context.close();
  }

  // Once, at full width: an empty wallet takes the starter kit, then signs create, cancel and close.
  // The canned RPC verifies each signature and decodes each instruction; nothing leaves this machine.
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, reducedMotion: "reduce" });
  const page = await context.newPage();
  page.setDefaultTimeout(15_000);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.route("**/*", (route) => new URL(route.request().url()).hostname === "127.0.0.1" ? route.continue() : route.abort());
  await page.exposeFunction("signWire", async (bytes) => Array.from(await wallet.signTransaction(Uint8Array.from(bytes))));
  await page.addInitScript((address) => {
    const account = { address, publicKey: new Uint8Array(32), chains: ["solana:devnet"], features: ["solana:signTransaction"] };
    window.addEventListener("wallet-standard:app-ready", ({ detail }) => detail.register({
      version: "1.0.0", name: "Disposable signer", icon: "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciLz4=", chains: ["solana:devnet"], accounts: [],
      features: {
        "standard:connect": { version: "1.0.0", connect: async () => ({ accounts: [account] }) },
        "solana:signTransaction": { version: "1.0.0", signTransaction: async ({ transaction }) => [{ signedTransaction: Uint8Array.from(await window.signWire(Array.from(transaction))) }] },
      },
    }));
  }, signer.address);
  const text = (value, options) => page.getByText(value, options).first().waitFor();
  Object.assign(world, { seller: "live", auction: "settled", funded: false, kits: 1 });

  await page.goto(`${site}/new`);
  await text("No devnet SOL or devTEST? Connect a wallet", { exact: false });
  await page.getByRole("button", { name: "Connect wallet" }).first().click();
  await page.getByRole("button", { name: "Disposable signer" }).click();
  await text("This wallet holds 0 SOL, 0 devTEST and 0 devUSDC.");
  await text("One kit per wallet: 0.004 SOL, 5 devTEST and 0.08 devUSDC", { exact: false });
  await text("7 of 8 kits left today, at most 2 an hour.");
  await page.getByRole("button", { name: "Get a devnet starter kit" }).click();
  await text("The faucet sent a kit to this wallet", { exact: false });
  assert.equal(await page.locator(".kit a").getAttribute("href"), `https://explorer.solana.com/tx/${sig("FaucetKit")}?cluster=devnet`);
  await text("This wallet holds 0.004 SOL, 5 devTEST and 0.08 devUSDC.");

  // The remembered wallet reconnects without a click on the next visit.
  await page.reload();
  await text("This wallet holds 0.004 SOL, 5 devTEST and 0.08 devUSDC.");
  assert.equal(await page.locator(".kit").count(), 0, "a funded wallet is not offered a kit");

  // Too small for the hosted agent, then more than the wallet holds: each is refused with its reason before any signature.
  const sign = page.getByRole("button", { name: "Sign and fund the mandate" });
  await page.locator("#deadlineHours").fill("48");
  await page.locator("#quantity").fill("0.04");
  await text("The hosted agent leaves a mandate worth under 0.05 devUSDC at its floor alone. This one is worth 0.04484 devUSDC.", { exact: false });
  assert(await sign.isDisabled());
  await page.locator("#quantity").fill("6");
  await text("This wallet holds 5 devTEST: less than the quantity.");
  assert(await sign.isDisabled());
  await page.locator("#quantity").fill("5");
  await text(/Dumping 5 devTEST at once would return about 5\.87\d* devUSDC/);
  await text("Passes the slice rules");
  assert.equal(await page.locator("#minPrice").inputValue(), "1.121");
  await sign.click();
  // If the page did not move on, say what it showed and what the canned RPC refused.
  await page.waitForURL(/\/m\?id=/).catch(async (error) => { console.error("Not signed:", await page.getByRole("alert").allInnerTexts(), failures.map(String)); throw error; });
  assert.equal(new URL(page.url()).searchParams.get("id"), world.own.address);
  assert.equal(world.own.qty, 5_000_000_000n);
  assert.equal(world.own.minPx, 1_121_000n);
  await text("Waiting for the agent", { exact: true });
  await text("The agent has logged nothing for this mandate yet.");
  // Open, nothing sold, the owner connected: both buttons, each with what it does to the tokens and the proceeds.
  await text("“Cancel the mandate” stops the sale: the agent lists and slices nothing more, and an auction still running clears as unsold. The unsold tokens and the proceeds stay in the mandate’s vault until the mandate is closed.");
  await text("“Close and pay out” sends 5 devTEST unsold and 0 devUSDC of proceeds from the mandate’s vault to your wallet and ends the mandate. It cannot be reopened.");
  await page.getByRole("button", { name: "Cancel the mandate" }).click();
  await text("Cancelled", { exact: true });
  // Cancelled: not offered again; closing is what is left.
  await text("Cancelled: the agent lists and slices nothing more.");
  assert.equal(await page.getByRole("button", { name: "Cancel the mandate" }).count(), 0);
  await page.getByRole("button", { name: "Close and pay out" }).click();
  await text("Closed", { exact: true });
  await text("Closed: the vault was paid out to the owner’s wallet. Nothing is left to cancel or close.");
  assert.equal(await page.getByRole("button", { name: /Cancel the mandate|Close and pay out/ }).count(), 0);
  assert.deepEqual(world.sent, [Opcode.CREATE_MANDATE, Opcode.CANCEL_MANDATE, Opcode.CLOSE_MANDATE]);

  // The overview lists that wallet's mandate, read from the program's accounts.
  await page.goto(site);
  await text("Your mandates", { exact: true });
  await page.locator(`a.mandate[href='/m?id=${world.own.address}']`, { hasText: "Closed" }).waitFor();
  assert.equal(await page.locator("section[aria-labelledby='mine'] a.mandate").count(), 1);
  assert.deepEqual(errors, []);
  assert.deepEqual(failures.map(String), []);
  if (shots) await page.screenshot({ path: join(shots, "overview-connected-1280.png"), fullPage: true, animations: "disabled" });
  await context.close();

  // Sanity of the fixture itself: the addresses the pages derived are the ones served.
  assert.equal(await listingPda(PROGRAM, MANDATE, 0), LISTING);
  assert.equal(await bookPda(PROGRAM, LISTING), BOOK);
  assert.equal(ListingStatus.Open, 0);
  console.log(`Passed ${checked.length} scenes (${[...new Set(checked.map((name) => name.split("@")[0]))].join(", ")}) at 320, 768 and 1280 px, then starter kit, wallet picker, silent reconnect and signed create, cancel and close against canned replies.`);
} finally {
  await browser.close();
  server.close();
}
