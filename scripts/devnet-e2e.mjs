// End to end against a real validator, in local mode with commit-and-reveal
// bids: the configuration that needs nothing from the private rollup. Fresh
// wallets, a mandate, a sealed-bid auction with two bidders, settlement,
// the loser's refund, a slice through the swap venue, a slice the program
// must refuse, and the payout, with every balance checked to the atom.
//
// Local (fresh keys and a local airdrop; nothing leaves this machine). The
// program is loaded upgradeable, its upgrade authority a throwaway keypair
// that becomes the admin: init_config takes only that key.
//
//   pnpm build:program && pnpm build:mock-swap
//   solana-keygen new --no-bip39-passphrase -o target/e2e/authority-keypair.json
//   solana-test-validator --reset --ledger <dir> \
//     --upgradeable-program <broker id> target/deploy/broker.so target/e2e/authority-keypair.json \
//     --bpf-program <swap id> target/deploy/mock_swap.so
//   node scripts/devnet-e2e.mjs --program <broker id> --swap <swap id> --l1 localnet \
//     --keypair target/e2e/authority-keypair.json --send
//
// Add --restart-buyer <broker-agent binary> to test reveal recovery on a disposable local ledger.
//
// Devnet (spends SOL from --keypair, the program's upgrade authority, which
// becomes the admin; the program must be deployed and not yet initialised):
//
//   node scripts/devnet-e2e.mjs --program <id> --swap <mock swap id> --keypair <file> --send
//
// Without --send it prints the plan and sends nothing. Exit code 1 if a
// check fails. `--swap` is the test venue in programs/broker/tests/mock_swap;
// without it the slices are skipped.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { address, createKeyPairSignerFromPrivateKeyBytes, generateKeyPairSigner, lamports } from "@solana/kit";
import { ATA_PROGRAM_ID, addressBytes, Data, SYSTEM_PROGRAM_ID, TOKEN_PROGRAM_ID, ZERO_ADDRESS, ataPda, instruction, newNonce, pda, r, rs, w, ws } from "rollup-kit-web";
import { accountBytes, banner, devnetOnly, loadSigner, options, rpcFor, send } from "rollup-kit-web/scripts";
import * as broker from "../clients/broker/src/index.ts";

const TOKEN = 1_000_000_000n;
const USD = 1_000_000n;
const REVEAL_SECONDS = 15;
const AUCTION_SECONDS = 25;

const o = options({ program: process.env.BROKER_PROGRAM_ID, swap: "" });
const local = ["127.0.0.1", "localhost", "[::1]"].includes(new URL(o.l1).hostname);
banner(o, "Broker end to end: local mode, commit and reveal");
if (!o.program) throw new Error("--program <broker program id> (or BROKER_PROGRAM_ID)");
const program = address(o.program);
const swap = o.swap ? address(o.swap) : null;
const rpc = rpcFor(o.l1);
if (!local) await devnetOnly(o, rpc);

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const results = [];
function check(name, pass, detail = "") {
  results.push({ name, pass: !!pass });
  console.log(`${pass ? "PASS" : "FAIL"}  ${name}${detail ? `  (${detail})` : ""}`);
}
const step = (label, instructions, payer, extra = []) => send(o, rpc, label, instructions, payer, extra);

/** The chain's own clock, which is what the program reads. */
async function chainTime() {
  if (!o.send) return BigInt(Math.floor(Date.now() / 1000));
  const slot = await rpc.getSlot({ commitment: "confirmed" }).send();
  return BigInt(await rpc.getBlockTime(slot).send());
}
async function waitUntil(time, what) {
  if (!o.send) return console.log(`[dry-run] wait until ${what}`);
  for (;;) {
    const left = Number(time - (await chainTime()));
    if (left < 0) return;
    console.log(`waiting ${left + 1} s for ${what}`);
    await wait((left + 1) * 1000);
  }
}
async function balance(account) {
  if (!o.send) return 0n;
  const found = await accountBytes(rpc, account);
  return found ? new DataView(found.data.buffer, found.data.byteOffset).getBigUint64(64, true) : 0n;
}
/** Sends something the program must refuse, and checks that it did, with `code`. */
async function refused(label, instructions, payer, code) {
  if (!o.send) return console.log(`[dry-run] ${label}: must be refused with 0x${code.toString(16)}`);
  try {
    await send(o, rpc, label, instructions, payer);
    check(label, false, "the program accepted it");
  } catch (error) {
    check(label, error.code === code, broker.explain(error.message) ?? "refused");
  }
}

// --- wallets -------------------------------------------------------------
if (o.send && !o.get("keypair")) throw new Error("--keypair <the program's upgrade authority>: only that key may send init_config");
const admin = o.send ? await loadSigner(o.get("keypair")) : await generateKeyPairSigner();
const [owner, agent, carol, tokenMint, usdcMint] = await Promise.all([1, 2, 3, 4, 5].map(() => generateKeyPairSigner()));
const buyerBin = o.get("restart-buyer");
if (buyerBin && (!local || !o.send)) throw new Error("--restart-buyer needs a disposable local validator and --send");
const seed = crypto.getRandomValues(new Uint8Array(32));
const bob = await createKeyPairSignerFromPrivateKeyBytes(seed);
if (!o.send) console.log("(dry run: instructions are built for placeholder wallets)");
if (o.send && local) {
  const signature = await rpc.requestAirdrop(admin.address, lamports(20_000_000_000n)).send();
  for (let i = 0; i < 100 && !(await rpc.getSignatureStatuses([signature]).send()).value[0]?.confirmationStatus; i++) await wait(200);
}
const transfer = (to, amount, from = admin.address) => instruction(SYSTEM_PROGRAM_ID, new Data().u32(2).u64(amount), [ws(from), w(to)]);
await step("fund the owner, the agent and two bidders", [owner, agent, bob, carol].map((k) => transfer(k.address, 200_000_000n)), admin);

// --- mints and balances ----------------------------------------------------
const mintRent = o.send ? await rpc.getMinimumBalanceForRentExemption(82n).send() : 1_461_600n;
const createMint = (mint, decimals) => [
  instruction(SYSTEM_PROGRAM_ID, new Data().u32(0).u64(mintRent).u64(82).key(TOKEN_PROGRAM_ID), [ws(admin.address), ws(mint.address)]),
  instruction(TOKEN_PROGRAM_ID, new Data(20).u8(decimals).key(admin.address).u8(0), [w(mint.address)]),
];
const tokenAccount = async (wallet, mint) => instruction(ATA_PROGRAM_ID, new Data(1), [ws(admin.address), w(await ataPda(wallet, mint)), r(wallet), r(mint), r(SYSTEM_PROGRAM_ID), r(TOKEN_PROGRAM_ID)]);
const mintTo = async (wallet, mint, amount) => instruction(TOKEN_PROGRAM_ID, new Data(7).u64(amount), [w(mint), w(await ataPda(wallet, mint)), rs(admin.address)]);
const [T, U] = [tokenMint.address, usdcMint.address];
const pool = swap ? await pda(swap, ["pool"]) : null;

await step("create the token (9 decimals) and a test dollar (6 decimals)", [...createMint(tokenMint, 9), ...createMint(usdcMint, 6)], admin, [tokenMint, usdcMint]);
const holders = [owner.address, bob.address, carol.address, ...(pool ? [pool] : [])];
for (const holder of holders) {
  await step(`token accounts of ${holder.slice(0, 8)}`, [await tokenAccount(holder, T), await tokenAccount(holder, U)], admin);
}
await step(
  "mint 1,000 tokens to the owner and 1,000 dollars to each bidder",
  [await mintTo(owner.address, T, 1_000n * TOKEN), await mintTo(bob.address, U, 1_000n * USD), await mintTo(carol.address, U, 1_000n * USD), ...(pool ? [await mintTo(pool, U, 1_000n * USD)] : [])],
  admin,
);

// --- the program -----------------------------------------------------------
const P = (builder, args) => builder(program, args);
await step(
  "init_config: local mode, commit and reveal",
  [await P(broker.initConfig, { admin: admin.address, validator: null, reporter: admin.address, usdcMint: U, swapProgram: swap ?? ZERO_ADDRESS, bidMode: broker.BidMode.CommitReveal, revealSecs: REVEAL_SECONDS })],
  admin,
);
// The reference board at a fresh nonce, which the payer keeps.
const refNonce = newNonce();
await step("init_ref", [await P(broker.initRef, { reporter: admin.address, nonce: refNonce })], admin);
const post = async () => P(broker.postRef, { reporter: admin.address, index: 0, mint: T, midPx: USD, confidence: 0, rToken: 10_000n * TOKEN, rUsdc: 10_000n * USD, feeBps: 30, publishTime: await chainTime(), refNonce });
await step("post_ref: 1.00 in a pool of 10,000 against 10,000", [await post()], admin);

const now = await chainTime();
const mandate = await broker.mandatePda(program, owner.address, 0);
await step(
  "create_mandate: 1,000 tokens, at least 0.80, slices of at most 50",
  [await P(broker.createMandate, { owner: owner.address, id: 0, agent: agent.address, mint: T, usdcMint: U, qtyTotal: 1_000n * TOKEN, minPx: 800_000, maxSliceQty: 50n * TOKEN, minGap: 1, expiry: now + 3600n })],
  owner,
);
const deadline = (await chainTime()) + BigInt(AUCTION_SECONDS);
const { listing } = await broker.listingAccounts(program, mandate, 0);
await step("list_block: 400 tokens", [await P(broker.listBlock, { agent: agent.address, mandate, n: 0, mint: T, usdcMint: U, blockQty: 400n * TOKEN, deadline, nonce: newNonce() })], agent);
await step("delegate_listing: a check only in local mode", [await P(broker.delegateListing, { agent: agent.address, mandate, listing, rollup: false })], agent);
await step("post_ref and open_auction", [await post()], admin);
await step("open_auction", [await P(broker.openAuction, { agent: agent.address, mandate, listing, index: 0, refNonce })], agent);

// Two sealed bids: bob 300 at 1.10, carol the whole block at 1.20.
const bids = [
  { who: bob, px: 1_100_000n, qty: 300n * TOKEN },
  { who: carol, px: 1_200_000n, qty: 400n * TOKEN },
].map((bid) => ({ ...bid, salt: crypto.getRandomValues(new Uint8Array(32)), locked: broker.cost(bid.qty, bid.px) }));
let buyer;
if (buyerBin) {
  const dir = mkdtempSync(`${tmpdir()}/broker-buyer-`);
  process.on("exit", () => { buyer?.kill(); rmSync(dir, {recursive:true, force:true}); });
  const start = () => spawn(buyerBin, ["--role","buyer"], {stdio: "inherit", env: {
    PATH: process.env.PATH, L1_RPC_URL:o.l1, RUST_LOG:"info", BROKER_PROGRAM_ID:program,
    BROKER_DB:`${dir}/bids.sqlite`, BUYER_KEYPAIRS_JSON: JSON.stringify([[...seed,...addressBytes(bob.address)]]),
  }});
  buyer = start();
  const book = await broker.bookPda(program, listing);
  const entry = async () => broker.decodeBook((await accountBytes(rpc, book)).data).entries.find(e => e.bidder === bob.address);
  for (let n = 0; n < 80 && !await entry(); n++) await wait(200);
  if ((await entry())?.px !== 0n) throw Error("buyer did not commit an unrevealed bid");
  buyer.kill("SIGKILL");
  await once(buyer,"exit");
  buyer = start();
  bids.shift();
}
for (const bid of bids) {
  const commitment = await broker.commitment(listing, bid.who.address, bid.px, bid.qty, bid.salt);
  await step(`place_bid (sealed) by ${bid.who.address.slice(0, 8)}`, [await P(broker.placeSealedBid, { bidder: bid.who.address, listing, usdcMint: U, commitment, locked: bid.locked })], bid.who);
}
const withdraw = await P(broker.withdrawListing, { mandate, listing, mint: T, usdcMint: U, agent: agent.address });
await refused("withdraw before settlement", [withdraw], admin, 0x700c);
await refused("the agent cannot cancel for the owner", [broker.cancelMandate(program, {owner: agent.address, mandate})], agent, 0x7001);
await refused("clear before the deadline", [await P(broker.clear, { mandate, listing })], admin, 0x7008);
await waitUntil(deadline, "the bidding deadline");
await refused("a reveal that changes the price", [await P(broker.revealBid, {listing, bidder: bids[0].who.address, px: bids[0].px + 1n, qty: bids[0].qty, salt: bids[0].salt})], admin, 0x7015);
for (const bid of bids) {
  await step(`reveal_bid of ${bid.who.address.slice(0, 8)}`, [await P(broker.revealBid, { listing, bidder: bid.who.address, px: bid.px, qty: bid.qty, salt: bid.salt })], admin);
}
if (buyer) {
  const book = await broker.bookPda(program, listing);
  const opened = async () => broker.decodeBook((await accountBytes(rpc, book)).data).entries.find(e => e.bidder === bob.address && e.px !== 0n);
  for (let i = 0; i < 50 && !await opened(); i++) await wait(200);
  const entry = await opened();
  check("restarted Rust buyer opened its original commitment", entry?.px === 990_000n && entry.qty === 400n * TOKEN);
  buyer.kill();
  await once(buyer, "exit");
}
await waitUntil(deadline + BigInt(REVEAL_SECONDS), "the end of the reveal window");
await step("clear", [await P(broker.clear, { mandate, listing })], admin);
await step("settle", [await tokenAccount(carol.address, T), await P(broker.settle, { mandate, listing, winner: carol.address, mint: T, usdcMint: U })], admin);
await step("claim_refund for the loser", [await P(broker.claimRefund, { listing, bidder: bob.address, usdcMint: U })], admin);
await refused("the loser cannot collect twice", [await P(broker.claimRefund, { listing, bidder: bob.address, usdcMint: U })], agent, 0x7012);
await step("withdraw_listing after the early attempt failed", [withdraw], admin);
await step("withdraw_listing by another payer preserves the outcome", [withdraw], bob);
await step("close_book", [await P(broker.closeBook, { mandate, listing, sink: await broker.vaultPda(program, mandate, U), agent: agent.address })], admin);

let sliced = 0n;
let sliceUsdc = 0n;
if (swap) {
  const [vaultT, vaultUsdc, poolT, poolUsdc] = await Promise.all([broker.vaultPda(program, mandate, T), broker.vaultPda(program, mandate, U), ataPda(pool, T), ataPda(pool, U)]);
  const route = [r(mandate), w(vaultT), w(vaultUsdc), w(poolT), w(poolUsdc), r(pool), r(TOKEN_PROGRAM_ID), w(poolUsdc)];
  const slice = (qty, out, swapProgram = swap) => P(broker.sliceSwap, { agent: agent.address, mandate, mint: T, usdcMint: U, qty, swapProgram, route, routeData: new Data().u64(qty).u64(out).u8(0).done() });
  // 50 tokens at a minimum of 0.80 need 40 dollars.
  await refused("a route outside the configured swap program", [await slice(50n * TOKEN, 45n * USD, SYSTEM_PROGRAM_ID)], agent, 0x700f);
  await refused("a slice that pays under the minimum price", [await slice(50n * TOKEN, 40n * USD - 1n)], agent, 0x7010);
  await refused("a slice larger than the owner allowed", [await slice(51n * TOKEN, 51n * USD)], agent, 0x700d);
  await step("slice_swap: 50 tokens for 45 dollars", [await slice(50n * TOKEN, 45n * USD)], agent);
  [sliced, sliceUsdc] = [50n * TOKEN, 45n * USD];
}

await refused("close_mandate by a stranger before expiry", [await P(broker.closeMandate, { caller: bob.address, mandate, owner: owner.address, mint: T, usdcMint: U })], bob, 0x7001);
if (o.send) {
  const state = broker.decodeMandate((await accountBytes(rpc, mandate)).data);
  check("the mandate counts the auction and the slice", state.qtySold === 400n * TOKEN + sliced && state.proceeds === 480n * USD + sliceUsdc, `sold ${state.qtySold}, proceeds ${state.proceeds}`);
}
await step("close_mandate by the owner", [await P(broker.closeMandate, { caller: owner.address, mandate, owner: owner.address, mint: T, usdcMint: U })], owner);

if (o.send) {
  const of = async (wallet, mint) => balance(await ataPda(wallet, mint));
  const expectations = [
    ["the owner holds every unsold token", await of(owner.address, T), 1_000n * TOKEN - 400n * TOKEN - sliced],
    ["the owner holds the proceeds", await of(owner.address, U), 480n * USD + sliceUsdc],
    ["the winner holds the block", await of(carol.address, T), 400n * TOKEN],
    ["the winner paid exactly 400 at 1.20", await of(carol.address, U), 1_000n * USD - 480n * USD],
    ["the loser has every dollar back", await of(bob.address, U), 1_000n * USD],
  ];
  for (const [name, actual, expected] of expectations) check(name, actual === expected, `${actual} of ${expected}`);
  const { book, blockT, proceeds, escrow } = await broker.listingAccounts(program, mandate, 0);
  const left = await Promise.all([book, blockT, proceeds, escrow, await broker.vaultPda(program, mandate, T), await broker.vaultPda(program, mandate, U)].map((account) => accountBytes(rpc, account)));
  check("no token account or book of the program is left open", left.every((account) => account === null));
  if (buyerBin) await houseSale();
  if (!local) {
    // These four test keys disappear at exit. The admin pays the fee so
    // each can return its full remaining devnet balance in one transaction.
    const wallets = [owner, agent, bob, carol];
    const balances = async () => (await rpc.getMultipleAccounts(wallets.map(k => k.address), { commitment: "confirmed", encoding: "base64" }).send()).value.map(a => a?.lamports ?? 0n);
    const amounts = await balances();
    await step("return unused devnet SOL", wallets.map((k, i) => transfer(admin.address, amounts[i], k.address)), admin, wallets);
    check("disposable wallets returned all unused SOL", (await balances()).every(n => n === 0n));
  }
  const failed = results.filter((result) => !result.pass);
  console.log(`\n${results.length - failed.length} of ${results.length} checks passed`);
  process.exit(failed.length ? 1 : 0);
}

// Use the refunded bidder as a house on a second sale. Its inventory cap
// must apply to both outstanding bids and tokens locked in resale vaults.
async function houseSale() {
  const qty = 200n * TOKEN;
  const cap = 100n * TOKEN;
  const dump = broker.dumpPx(qty, 10_000n * TOKEN, 10_000n * USD, 30);
  const px = dump + (dump * 50n + 9999n) / 10_000n;
  const price = broker.cost(cap, px);
  const mint = {mint: T, usdcMint: U};
  const open = async (id, seconds) => {
    const mandate = await broker.mandatePda(program, owner.address, id);
    const { listing, book } = await broker.listingAccounts(program, mandate, 0);
    const sale = { ...mint, mandate, listing, agent: agent.address };
    const deadline = (await chainTime()) + BigInt(seconds);
    await step("house scenario: fund mandate " + id, [await P(broker.createMandate, {
      ...sale, id, owner: owner.address, qtyTotal: qty, minPx: 800_000, maxSliceQty: TOKEN, minGap: 10, expiry: deadline + 3600n
    })], owner);
    await step("house scenario: list " + id, [await P(broker.listBlock, {
      ...sale, n: 0, blockQty: qty, deadline, nonce: newNonce()
    })], agent);
    await step("house scenario: refresh price", [await post()], admin);
    await step("house scenario: open " + id, [await P(broker.openAuction, {...sale, index: 0, refNonce})], agent);
    const entries = async () => broker.decodeBook((await accountBytes(rpc, book)).data).entries.filter(e => e.bidder === bob.address);
    return { sale, deadline, entries };
  };
  const settle = async sale => {
    await step("house scenario: clear", [await P(broker.clear, sale)], admin);
    await step("house scenario: settle", [await P(broker.settle, {...sale, winner: bob.address})], admin);
    await step("house scenario: withdraw", [await P(broker.withdrawListing, sale)], admin);
    await step("house scenario: close book", [await P(broker.closeBook, {...sale, sink: await broker.vaultPda(program, sale.mandate, U)})], admin);
    await close(sale.mandate, owner);
  };
  const close = async (mandate, who) => step("house scenario: close mandate", [
    await P(broker.closeMandate, { ...mint, mandate, owner: who.address, caller: who.address })
  ], who);
  const of = async (wallet, mint) => balance(await ataPda(wallet.address, mint));
  const tokens = await of(owner, T);
  const dollars = await of(owner, U);
  const first = await open(1, AUCTION_SECONDS);
  const dir = mkdtempSync(`${tmpdir()}/broker-house-`);
  const start = () => spawn(buyerBin, ["--role","house"], {stdio: "inherit", env: {
    PATH: process.env.PATH, L1_RPC_URL:o.l1, RUST_LOG:"info", BROKER_PROGRAM_ID:program,
    HOUSE_INVENTORY_CAP:String(cap), HOUSE_AGENT:agent.address, BROKER_DB:`${dir}/bids.sqlite`,
    HOUSE_KEYPAIR_JSON:JSON.stringify([...seed,...addressBytes(bob.address)]),
  }});
  let house = start();
  const stop = async () => {
    if (house.exitCode !== null || house.signalCode !== null) throw Error("house stopped unexpectedly");
    house.kill("SIGKILL");
    await once(house, "exit");
  };
  try {
    for (let i = 0; i < 60 && !(await first.entries()).length; i++) await wait(200);
    check("house committed without revealing", (await first.entries())[0]?.px === 0n);
    await stop();
    const other = await open(2, 100);
    house = start();
    await waitUntil(first.deadline + BigInt(REVEAL_SECONDS), "the house reveal");
    const entry = (await first.entries())[0];
    check("house recovered, priced at dump plus 50 bps and capped its bid", entry?.px === px && entry.qty === cap);
    check("another auction cannot spend reserved inventory", !(await other.entries()).length);
    await stop();
    await settle(first.sale);
    house = start();
    const resales = async () => rpc.getProgramAccounts(program, { encoding: "base64", commitment: "confirmed",
      filters: [{ dataSize: BigInt(broker.LAYOUTS.Mandate.size) }, { memcmp: {offset: BigInt(broker.LAYOUTS.Mandate.fields.owner), bytes: bob.address, encoding:"base58"} }]
    }).send();
    for (let i = 0; i < 65 && !(await resales()).length; i++) await wait(200);
    const accounts = await resales();
    if (accounts.length !== 1) throw Error("expected one funded house resale");
    const resale = broker.decodeMandate(Buffer.from(accounts[0].account.data[0], "base64"));
    check("after offline settlement the house listed only what it won, at cost",
      resale.id === Buffer.from(addressBytes(first.sale.listing)).readBigUInt64LE() &&
      resale.owner === bob.address && resale.agent === agent.address &&
      resale.mint === T && resale.qtyTotal === cap && resale.minPx === px && resale.minGap === 60 &&
      resale.maxSliceQty === cap / 20n && await balance(resale.vaultT) === cap && await of(bob, T) === 0n);
    await stop();
    await step("house scenario: refresh before restart", [await post()], admin);
    house = start();
    await wait(7000);
    check("unsold inventory in the resale vault still counts after restart", !(await other.entries()).length && (await chainTime()) < other.deadline);
    await stop();
    await step("owner cancels competing sale during bidding", [broker.cancelMandate(program, {owner: owner.address, mandate: other.sale.mandate})], owner);
    await settle(other.sale);
    await close(accounts[0].pubkey, bob);
    check("house and owner reconcile after the cancelled sale and resale close",
      await of(bob, T) === cap && await of(bob, U) === 1_000n * USD - price &&
      await of(owner, T) === tokens - cap && await of(owner, U) === dollars + price);
  } finally {
    house.kill();
    rmSync(dir, {recursive:true, force:true});
  }
}
