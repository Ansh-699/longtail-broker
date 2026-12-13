// The agent binary end to end on a LOCAL validator: the seller loop and two
// buyer agents run unattended against the built program, with the two
// outside services they need (CoinGecko's onchain endpoints and Jupiter)
// replaced by a small HTTP server in this script.
//
// It shows the loops work: the seller finds its mandate, measures, lists,
// posts the reference, opens the auction, clears, settles, withdraws,
// refunds, closes the book and slices; the buyers bid sealed, reveal and
// are refunded. It shows nothing about the real services: the data here is
// made up and says so.
//
//   pnpm build:program && pnpm build:mock-swap && (cd agent && cargo build)
//   solana-keygen new --no-bip39-passphrase -o target/e2e/authority-keypair.json   # throwaway
//   solana-test-validator --reset --ledger <dir> \
//     --upgradeable-program <broker id> target/deploy/broker.so target/e2e/authority-keypair.json \
//     --bpf-program <swap id> target/deploy/mock_swap.so
//   node scripts/agents-e2e.mjs --program <broker id> --swap <swap id> --l1 localnet \
//     --authority target/e2e/authority-keypair.json --agent-bin <target dir>/debug/broker-agent --data-dir <an empty directory>
//
// The authority is the program's upgrade authority, which init_config
// requires; it is the admin and the reporter here.
//
// For --private, use a disposable local build with BROKER_LOCAL_CUSTODY_TESTS=1.
// --private runs the same on a local PRIVATE rollup, with the program's
// `per` build in rollup mode: the seller lists in ephemeral custody with a
// fixed lock, delegates, opens a sealed book with a Hydra crank, and settles,
// withdraws (paying the winner on mainnet) and closes the book; every agent
// key logs in to the rollup's front door itself. The buyers' dollars are put
// into the rollup and taken out again by this script, as their owners would.
//
//   LOCAL_ROLLUP_PRIVATE=1 LOCAL_ROLLUP_CRANKER=1 LOCAL_ROLLUP_MINUTES=12 ../rollup-kit/scripts/local-rollup.sh \
//     "<id>=<per broker.so>@<authority file>" "<swap id>=<mock_swap.so>" -- \
//     node scripts/agents-e2e.mjs --private --program <id> --swap <swap id> --l1 localnet --authority <authority file> \
//       --agent-bin <...>/broker-agent --data-dir <an empty directory>
//
// Local only: it hands freshly generated keys to the agent processes in
// their environment, which is fine for throwaway keys on a ledger that is
// deleted afterwards and for nothing else. Takes about eight minutes (the
// shortest auction the agent's rules allow is five). Exit code 1 if a
// check fails.
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { address, createKeyPairSignerFromPrivateKeyBytes, lamports } from "@solana/kit";
import {
  ATA_PROGRAM_ID,
  Data,
  SYSTEM_PROGRAM_ID,
  TOKEN_PROGRAM_ID,
  addressBytes,
  ataPda,
  delegateEphemeralAta,
  depositSplTokens,
  eataPda,
  initializeEphemeralAta,
  initializeGlobalVault,
  instruction,
  pda,
  r,
  rs,
  topUp,
  topUpRentPoolPda,
  undelegateEphemeralAta,
  w,
  withdrawSplTokens,
  ws,
} from "rollup-kit-web";
import { accountBytes, login, options, rpcFor, send } from "rollup-kit-web/scripts";
import * as broker from "../clients/broker/src/index.ts";

const TOKEN = 1_000_000_000n;
const USD = 1_000_000n;
const SERVICE_TOKEN = "local-test-token";
const [DATA_PORT, API_PORT] = [18791, 18790];

const o = options({ program: process.env.BROKER_PROGRAM_ID, swap: "", "agent-bin": "", "data-dir": "", authority: "", door: "http://127.0.0.1:6699" });
const priv = o.has("private");
const browser = o.has("browser");
if (browser && (priv || o.l1 !== "http://127.0.0.1:19999")) throw new Error("Use scripts/browser-validator.sh for Chrome");
o.er = o.get("er") ?? "http://127.0.0.1:7799";
const VALIDATOR = "mAGicPQYBMvcYveUZA5F5UNNwyHvfYh5xkLS2Fr1mev";
if (![o.l1, ...(priv ? [o.er, o.door] : [])].every(url => ["127.0.0.1", "localhost", "[::1]"].includes(new URL(url).hostname))) throw new Error("this script is for a local validator only: --l1 localnet");
if (!o.program || !o.swap || !o["agent-bin"] || !o["data-dir"] || !o.authority) throw new Error("--program, --swap, --authority, --agent-bin and --data-dir are all required");
o.send = true;
const [program, swap] = [address(o.program), address(o.swap)];
const rpc = rpcFor(o.l1);
const er = rpcFor(o.er);
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const results = [];
function check(name, pass, detail = "") {
  results.push({ name, pass: !!pass });
  console.log(`${pass ? "PASS" : "FAIL"}  ${name}${detail ? `  (${detail})` : ""}`);
}
const step = (label, instructions, payer, extra = []) => send(o, rpc, label, instructions, payer, extra, () => console.log(`  ${label}`));

/** A signer whose secret can be handed to a child process as the 64-byte JSON `solana-keygen` writes. */
async function wallet(seed = crypto.getRandomValues(new Uint8Array(32))) {
  const signer = await createKeyPairSignerFromPrivateKeyBytes(seed);
  return { signer, address: signer.address, json: JSON.stringify([...seed, ...addressBytes(signer.address)]) };
}
// The upgrade authority's throwaway keypair file: its first 32 bytes are the seed.
const admin = await wallet(Uint8Array.from(JSON.parse(readFileSync(o.authority, "utf8")).slice(0, 32)));
const [owner, keen, cautious] = await Promise.all([wallet(), wallet(), wallet()]);
const [agent, tokenMint, usdcMint] = await Promise.all(["agent", "tokenMint", "usdcMint"].map(role =>
  browser ? wallet(Uint8Array.from(JSON.parse(readFileSync(`${o["data-dir"]}/${role}.json`, "utf8")).slice(0, 32))) : wallet()
));
const [T, U] = [tokenMint.address, usdcMint.address];
const pool = await pda(swap, ["pool"]);

// --- the made-up market --------------------------------------------------
// One pool of 100,000 tokens against 100,000 dollars at 0.30%, and steady
// buying of 300 tokens in the last minute. The swap venue pays 0.95.
const POOL = "MockPool1111111111111111111111111111111111";
const marketPath = priv ? "/v1/cg" : "/v1/fixtures";
const requests = { pools: 0, trades: 0, quote: 0, swap: 0, unauthorised: 0 };
const server = createServer(async (request, response) => {
  const url = new URL(request.url, "http://local");
  const reply = (body, status = 200) => response.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(body));
  if (url.pathname.startsWith(`${marketPath}/`)) {
    // What the Worker checks: the agent's CoinGecko client carries the service token as its key.
    if (request.headers["x-cg-pro-api-key"] !== SERVICE_TOKEN) return (requests.unauthorised++, reply({ error: "unauthorised" }, 401));
    // As the real API answers (checked live on 10 Dec 2026): the token's pool
    // list has no composition and no fee, pools/multi has both.
    const relationships = { base_token: { data: { id: `solana_${T}` } }, quote_token: { data: { id: `solana_${U}` } }, dex: { data: { id: "made-up" } } };
    const listed = { address: POOL, name: "TEST / USDC (made up)", base_token_price_usd: "1.0", quote_token_price_usd: "1.0", reserve_in_usd: "200000" };
    if (url.pathname === `${marketPath}/onchain/networks/solana/tokens/${T}`) {
      return reply({ data: { attributes: { name: "Local test token", symbol: "TEST", decimals: 9, price_usd: "1.0" } } });
    }
    if (url.pathname === `${marketPath}/onchain/networks/solana/pools/${POOL}/ohlcv/minute`) {
      const stamp = Math.floor(Date.now() / 1000);
      return reply({ data: { attributes: { ohlcv_list: [[stamp,1,1,1,1,200], [stamp - 900,1,1,1,1,100]] } } });
    }
    if (url.pathname === `${marketPath}/onchain/networks/solana/tokens/${T}/pools`) {
      requests.pools++;
      return reply({ data: [{ id: `solana_${POOL}`, type: "pool", attributes: listed, relationships }] });
    }
    if (url.pathname === `${marketPath}/onchain/networks/solana/pools/multi/${POOL}` && url.searchParams.get("include_composition") === "true") {
      requests.pools++;
      const composition = { base_token_liquidity_usd: "100000", quote_token_liquidity_usd: "100000", base_token_balance: "100000", quote_token_balance: "100000", pool_fee_percentage: "0.3" };
      return reply({ data: [{ id: `solana_${POOL}`, type: "pool", attributes: { ...listed, ...composition }, relationships }] });
    }
    if (url.pathname === `${marketPath}/onchain/networks/solana/pools/${POOL}/trades`) {
      requests.trades++;
      const at = (secondsAgo) => new Date(Date.now() - secondsAgo * 1000).toISOString().replace(/\.\d+Z$/, "Z");
      const buy = (secondsAgo, tokens) => ({ type: "trade", attributes: { block_timestamp: at(secondsAgo), kind: "buy", from_token_address: U, from_token_amount: String(tokens), to_token_address: T, to_token_amount: String(tokens), volume_in_usd: String(tokens) } });
      return reply({ data: [buy(10, 120), buy(25, 100), buy(40, 80)] });
    }
    return reply({ error: "not proxied" }, 403);
  }
  if (url.pathname === "/jup/quote") {
    requests.quote++;
    const amount = BigInt(url.searchParams.get("amount"));
    const out = ((amount * 950_000n) / TOKEN).toString();
    return reply({ inputMint: url.searchParams.get("inputMint"), outputMint: url.searchParams.get("outputMint"), inAmount: amount.toString(), outAmount: out, otherAmountThreshold: out, slippageBps: 100 });
  }
  if (url.pathname === "/jup/swap-instructions" && request.method === "POST") {
    requests.swap++;
    let text = "";
    for await (const chunk of request) text += chunk;
    const { quoteResponse, userPublicKey } = JSON.parse(text);
    const user = address(userPublicKey);
    // Built the way Jupiter builds for a wallet: its associated token accounts, which the agent swaps for the vaults.
    const account = (pubkey, isSigner, isWritable) => ({ pubkey, isSigner, isWritable });
    const poolUsdc = await ataPda(pool, U);
    const data = new Data().u64(quoteResponse.inAmount).u64(quoteResponse.outAmount).u8(0).done();
    return reply({
      swapInstruction: {
        programId: swap,
        accounts: [account(user, true, false), account(await ataPda(user, T), false, true), account(await ataPda(user, U), false, true), account(await ataPda(pool, T), false, true), account(poolUsdc, false, true), account(pool, false, false), account(TOKEN_PROGRAM_ID, false, false), account(poolUsdc, false, true)],
        data: Buffer.from(data).toString("base64"),
      },
    });
  }
  reply({ error: "not found" }, 404);
});
await new Promise((resolve) => server.listen(DATA_PORT, "127.0.0.1", resolve));

let ui;
const children = [];
function run(role, env) {
  const child = spawn(o["agent-bin"], ["--role", role], { env: { PATH: process.env.PATH, RUST_LOG: "info", BROKER_PROGRAM_ID: program, L1_RPC_URL: o.l1, ...env }, stdio: ["ignore", "pipe", "pipe"] });
  const print = (chunk) => String(chunk).split("\n").filter(Boolean).forEach((line) => console.log(`    [${role}] ${line.replace(/\u001b\[[0-9;]*m/g, "")}`));
  child.stdout.on("data", print);
  child.stderr.on("data", print);
  children.push(child);
  return child;
}
const stop = () => {
  for (const child of children) child.kill("SIGTERM");
  server.close();
};
process.on("exit", stop);

try {
  // --- the ledger ----------------------------------------------------------
  console.log("setting up the ledger");
  const airdrop = await rpc.requestAirdrop(admin.address, lamports(20_000_000_000n)).send();
  for (let i = 0; i < 100 && !(await rpc.getSignatureStatuses([airdrop]).send()).value[0]?.confirmationStatus; i++) await wait(200);
  const transfer = (to, amount) => instruction(SYSTEM_PROGRAM_ID, new Data().u32(2).u64(amount), [ws(admin.address), w(to)]);
  await step("fund the owner, the agent and two buyers", [owner, agent, keen, cautious].map((k) => transfer(k.address, 500_000_000n)), admin.signer);
  const mintRent = await rpc.getMinimumBalanceForRentExemption(82n).send();
  const createMint = (mint, decimals) => [
    instruction(SYSTEM_PROGRAM_ID, new Data().u32(0).u64(mintRent).u64(82).key(TOKEN_PROGRAM_ID), [ws(admin.address), ws(mint.address)]),
    instruction(TOKEN_PROGRAM_ID, new Data(20).u8(decimals).key(admin.address).u8(0), [w(mint.address)]),
  ];
  const tokenAccount = async (holder, mint) => instruction(ATA_PROGRAM_ID, new Data(1), [ws(admin.address), w(await ataPda(holder, mint)), r(holder), r(mint), r(SYSTEM_PROGRAM_ID), r(TOKEN_PROGRAM_ID)]);
  const mintTo = async (holder, mint, amount) => instruction(TOKEN_PROGRAM_ID, new Data(7).u64(amount), [w(mint), w(await ataPda(holder, mint)), rs(admin.address)]);
  await step("create the token and a test dollar", [...createMint(tokenMint, 9), ...createMint(usdcMint, 6)], admin.signer, [tokenMint.signer, usdcMint.signer]);
  // The buyers get a dollar account only: each creates its own token account before it bids.
  // In the private rollup every bid locks the whole block at the market price, 1,000 dollars here.
  const funds = priv ? 1_200n * USD : 500n * USD;
  await step("token accounts", [await tokenAccount(owner.address, T), await tokenAccount(owner.address, U), await tokenAccount(pool, T), await tokenAccount(pool, U), await tokenAccount(keen.address, U), await tokenAccount(cautious.address, U)], admin.signer);
  await step("balances", [await mintTo(owner.address, T, 1_000n * TOKEN), await mintTo(keen.address, U, funds), await mintTo(cautious.address, U, funds), await mintTo(pool, U, 1_000n * USD)], admin.signer);
  if (priv) {
    // Once per mint and cluster, and for a fresh local validator's empty rent pool.
    await step("the ephemeral token program's vaults for both mints, and its rent pool", [await initializeGlobalVault({ payer: admin.address, mint: T }), await initializeGlobalVault({ payer: admin.address, mint: U }), transfer(await topUpRentPoolPda(), 50_000_000n)], admin.signer);
    await step("init_config: rollup mode, direct bids into a sealed book", [await broker.initConfig(program, { admin: admin.address, validator: VALIDATOR, reporter: admin.address, usdcMint: U, swapProgram: swap, bidMode: broker.BidMode.Direct, revealSecs: 0 })], admin.signer);
    const payer = await broker.payerPda(program);
    const before = (await accountBytes(er, payer))?.lamports ?? 0n;
    await step("first top-up of the program's fee payer: 0.05 SOL", [await topUp(admin.address, payer, 50_000_000n)], admin.signer);
    for (let i = 0; i < 120 && ((await accountBytes(er, payer))?.lamports ?? 0n) < BigInt(before) + 50_000_000n; i++) await wait(250);
    // The buyers' owners put their dollars into the rollup; the buyer agents only bid.
    for (const b of [keen, cautious]) {
      await step("a buyer's dollars into the rollup", [
        await initializeEphemeralAta({ payer: b.address, owner: b.address, mint: U }),
        await depositSplTokens({ authority: b.address, owner: b.address, mint: U, source: await ataPda(b.address, U), amount: funds }),
        await delegateEphemeralAta({ payer: b.address, owner: b.address, mint: U, validator: VALIDATOR }),
      ], b.signer);
    }
    const shown = async (b) => {
      const found = await accountBytes(er, await ataPda(b.address, U));
      return found ? new DataView(found.data.buffer, found.data.byteOffset).getBigUint64(64, true) : 0n;
    };
    for (let i = 0; i < 120 && !((await shown(keen)) === funds && (await shown(cautious)) === funds); i++) await wait(250);
  } else {
    await step("init_config", [await broker.initConfig(program, { admin: admin.address, validator: null, reporter: admin.address, usdcMint: U, swapProgram: swap, bidMode: broker.BidMode.CommitReveal, revealSecs: 15 })], admin.signer);
  }

  const slot = await rpc.getSlot({ commitment: "confirmed" }).send();
  const now = BigInt(await rpc.getBlockTime(slot).send());
  let mandate = await broker.mandatePda(program, owner.address, 0);
  // Ten minutes: the default 15-minute auction does not fit, so the rules pick the 5-minute one.
  if (!browser) await step("create_mandate", [await broker.createMandate(program, { owner: owner.address, id: 0, agent: agent.address, mint: T, usdcMint: U, qtyTotal: 1_000n * TOKEN, minPx: 800_000, maxSliceQty: 50n * TOKEN, minGap: 20, expiry: now + 600n })], owner.signer);

  // --- the agents ------------------------------------------------------------
  console.log("starting the seller and two buyers");
  const worker = `http://127.0.0.1:${DATA_PORT}`;
  const door = priv ? { TEE_RPC_URL: o.door } : {};
  run("seller", { ...door, AGENT_KEYPAIR_JSON: agent.json, REPORTER_KEYPAIR_JSON: admin.json, WORKER_URL: worker, WORKER_SERVICE_TOKEN: SERVICE_TOKEN, JUPITER_API_URL: `${worker}/jup`, BROKER_DB: `${o["data-dir"]}/decisions.sqlite`, BROKER_API_ADDR: `127.0.0.1:${API_PORT}` });
  run("buyer", { ...door, BROKER_DB: `${o["data-dir"]}/bids.sqlite`, BUYER_KEYPAIRS_JSON: `[${keen.json},${cautious.json}]` });

  if (browser) {
    const { validatorBrowser } = await import("./validator-browser.mjs");
    ui = await validatorBrowser({run: o["data-dir"], rpc: o.l1, signer: owner.signer, mint: T, program,
      market: worker, api: `http://127.0.0.1:${API_PORT}`, service: SERVICE_TOKEN });
    mandate = ui.mandate;
  }
  const { listing, book } = await broker.listingAccounts(program, mandate, 0);
  const read = async (account, decode) => {
    const found = await accountBytes(rpc, account);
    return found ? decode(found.data) : null;
  };
  const balance = async (holder, mint) => {
    const found = await accountBytes(rpc, await ataPda(holder, mint));
    return found ? new DataView(found.data.buffer, found.data.byteOffset).getBigUint64(64, true) : 0n;
  };
  let seen = "";
  let state;
  const started = Date.now();
  // Until two slices have landed (the private run sells the whole block in
  // the auction: until its book is closed), or nine minutes.
  for (;;) {
    state = await read(mandate, broker.decodeMandate);
    // A delegated listing is read where it is, in the rollup.
    const l = (await read(listing, broker.decodeListing).catch(() => null)) ?? (priv ? await accountBytes(er, listing).then((a) => a && broker.decodeListing(a.data)).catch(() => null) : null);
    const line = `mandate ${broker.MANDATE_STATUS_NAMES[state.status]}, sold ${state.qtySold}, slices ${state.slices}${l ? `, listing ${broker.LISTING_STATUS_NAMES[l.status]}${l.withdrawn ? " (withdrawn)" : ""}` : ""}`;
    if (line !== seen) console.log(`${Math.round((Date.now() - started) / 1000)} s: ${(seen = line)}`);
    const finished = priv ? l?.withdrawn === 1 && (await accountBytes(rpc, book)) === null : state.slices >= 2;
    if (finished || Date.now() - started > 9 * 60_000) break;
    await wait(3000);
  }
  // The agent's own account of it, through its API, while it is still running. The pause lets it
  // finish writing the row of the slice that has just landed.
  await wait(2500);
  if (ui) {
    const { finish } = await import("./validator-browser.mjs");
    await finish(ui, { program, agent, owner, T, U, step, rpc, read, balance });
  }
  const api = (path, token) => fetch(`http://127.0.0.1:${API_PORT}${path}`, { headers: token ? { "x-service-token": token } : {} });
  const refusals = [(await api(`/mandates/${mandate}/decisions`)).status, (await api(`/mandates/${mandate}/report`, "wrong")).status];
  const { decisions } = await (await api(`/mandates/${mandate}/decisions`, SERVICE_TOKEN)).json();
  const { report } = await (await api(`/mandates/${mandate}/report`, SERVICE_TOKEN)).json();
  for (const child of children) child.kill("SIGTERM");
  await wait(1500);

  // --- what happened -----------------------------------------------------------
  state = await read(mandate, broker.decodeMandate);
  const l = await read(listing, broker.decodeListing).catch(() => null);
  if (priv) {
  const lock = 1_000n * USD;
  const keenBid = { px: 990_000n, qty: 1_000n * TOKEN };
  const paid = broker.cost(keenBid.qty, keenBid.px);
  check("the seller listed everything in ephemeral custody, every bid locking the block at the market price", l?.blockQty === 1_000n * TOKEN && l.custody === broker.Custody.Ephemeral && l.bidLock === lock, `lock ${l?.bidLock}`);
  check("the keener buyer won the whole block at its own price", l?.winner === keen.address && l.clearPx === keenBid.px && l.clearQty === keenBid.qty, `${l?.clearQty} at ${l?.clearPx}`);
  check("the listing was settled, withdrawn and its winner paid on mainnet", l?.status === broker.ListingStatus.Settled && l.withdrawn === 1 && l.delivered === 1);
  const landed = decisions.filter((d) => d.tx_sig).map((d) => d.kind);
  check("the Hydra crank cleared the auction: the agent never sent clear", !landed.includes("clear"), landed.join(" "));
  check("the log has every step the agent sent, in order, each with its transaction", JSON.stringify(landed) === JSON.stringify(["list", "delegate", "open", "settle", "withdraw", "close_book", "close_book"]), landed.join(" "));
  check("the book is closed on mainnet", (await accountBytes(rpc, book)) === null);
  check("the mandate is sold out: 1,000 tokens for 990 dollars", state.qtySold === 1_000n * TOKEN && state.proceeds === paid, `${state.qtySold} for ${state.proceeds}`);
  check("the agent's API refuses a caller without the service token", refusals.every((status) => status === 401), refusals.join(" "));
  // Dumping 1,000 into 100,000/100,000 at 0.30%: 987,128 per token.
  check("the report sets the achieved price against the dump estimate", Number(report.dump_px) === 987_128 && Number(report.achieved_px) === 990_000 && BigInt(report.sold_in_auction) === keenBid.qty, `achieved ${report.achieved_px}, estimate ${report.dump_px}, ${report.difference_bps} bps`);
  // The buyers' owners take their dollars out of the rollup again.
  for (const b of [keen, cautious]) {
    await send(o, rpcFor(`${o.door}/?token=${await login(o.door, b.signer)}`), "a buyer's dollars back to mainnet", [await undelegateEphemeralAta({ owner: b.address, mint: U })], b.signer, [], () => console.log("  a buyer's dollars back to mainnet"), er);
  }
  const eataAmount = async (b) => {
    const found = await accountBytes(rpc, await eataPda(b.address, U));
    return found?.owner === "SPLxh1LVZzEkX99H6rqYizhytLWPZVV296zyYDPagv2" ? new DataView(found.data.buffer, found.data.byteOffset).getBigUint64(64, true) : null;
  };
  for (let i = 0; i < 120 && ((await eataAmount(keen)) !== funds - lock || (await eataAmount(cautious)) !== funds); i++) await wait(250);
  for (const [b, amount] of [[keen, funds - lock], [cautious, funds]]) {
    await step("a buyer's dollars withdrawn to its wallet", [await withdrawSplTokens({ owner: b.address, mint: U, amount })], b.signer);
  }
  check("the winner holds the block and paid exactly 990 on mainnet", (await balance(keen.address, T)) === keenBid.qty && (await balance(keen.address, U)) === funds - paid, `${await balance(keen.address, U)}`);
  check("the other buyer bid under the reserve, lost, and has every dollar back", (await balance(cautious.address, U)) === funds && (await balance(cautious.address, T)) === 0n);
  console.log("\nthe agent's reasons, as logged:");
  for (const d of decisions) console.log(`  ${d.kind.padEnd(10)} ${d.tx_sig ? "tx" : "  "} ${d.text.slice(0, 150)}`);
  const failed = results.filter((result) => !result.pass);
  console.log(`\n${results.length - failed.length} of ${results.length} checks passed`);
  process.exitCode = failed.length ? 1 : 0;
  } else {
  const keenBid = { px: 990_000n, qty: (500n * USD * broker.PX_SCALE) / 990_000n };
  check("the seller listed everything for five minutes", l?.blockQty === 1_000n * TOKEN && l.deadline - now > 280n && l.deadline - now < 420n, `block ${l?.blockQty}, ${l ? l.deadline - now : "?"} s after the mandate`);
  check("the keener buyer won at its own price", l?.winner === keen.address && l.clearPx === keenBid.px && l.clearQty === keenBid.qty, `${l?.clearQty} at ${l?.clearPx}`);
  check("the listing was settled and withdrawn", l?.status === broker.ListingStatus.Settled && l.withdrawn === 1);
  check("the winner holds the tokens and paid for them", (await balance(keen.address, T)) === keenBid.qty && (await balance(keen.address, U)) === 500n * USD - broker.cost(keenBid.qty, keenBid.px));
  check("the other buyer bid under the reserve, lost, and has every dollar back", (await balance(cautious.address, U)) === 500n * USD && (await balance(cautious.address, T)) === 0n);
  check("the book was closed", (await accountBytes(rpc, book)) === null);
  // A tenth of 300 tokens of buying is 30, at 0.95 from the venue.
  const slices = BigInt(state.slices);
  check("at least two slices of 30 tokens landed", slices >= 2n && state.qtySold === keenBid.qty + slices * 30n * TOKEN, `${state.slices} slices`);
  check("proceeds are the auction plus 28.5 dollars a slice", state.proceeds === broker.cost(keenBid.qty, keenBid.px) + slices * 28_500_000n, `${state.proceeds}`);
  check("the data source was asked with the service token only", requests.pools > 0 && requests.trades > 0 && requests.quote > 0 && requests.swap > 0 && requests.unauthorised === 0, JSON.stringify(requests));

  check("the agent's API refuses a caller without the service token", refusals.every((status) => status === 401), refusals.join(" "));
  const landed = decisions.filter((d) => d.tx_sig).map((d) => d.kind);
  const order = ["list", "open", "clear", "settle", "withdraw", "close_book", "slice"];
  check("the log has every step in order, each with its transaction", JSON.stringify([...new Set(landed)]) === JSON.stringify(order), landed.join(" "));
  const sliceTimes = decisions.filter((d) => d.kind === "slice" && d.tx_sig).map((d) => d.ts);
  check("slices in the log are at least 20 seconds apart", sliceTimes.length >= 2 && sliceTimes.every((ts, i) => i === 0 || ts - sliceTimes[i - 1] >= 20), sliceTimes.join(" "));
  // Dumping 1,000 into 100,000/100,000 at 0.30%: 987,128 per token.
  check("the report sets the achieved price against the dump estimate", Number(report.dump_px) === 987_128 && report.achieved_px > 0 && report.fills.length === sliceTimes.length + 1 && BigInt(report.sold_in_auction) === keenBid.qty, `achieved ${report.achieved_px}, estimate ${report.dump_px}, ${report.difference_bps} bps`);
  console.log("\nthe agent's reasons, as logged:");
  for (const d of decisions) console.log(`  ${d.kind.padEnd(10)} ${d.tx_sig ? "tx" : "  "} ${d.text.slice(0, 150)}`);

  const failed = results.filter((result) => !result.pass);
  console.log(`\n${results.length - failed.length} of ${results.length} checks passed`);
  process.exitCode = failed.length ? 1 : 0;
  }
} finally {
  stop();
  await ui?.stop();
}
