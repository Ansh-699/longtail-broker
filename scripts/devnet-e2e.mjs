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
// Devnet (spends SOL from --keypair, the program's upgrade authority, which
// becomes the admin; the program must be deployed and not yet initialised):
//
//   node scripts/devnet-e2e.mjs --program <id> --swap <mock swap id> --keypair <file> --send
//
// Without --send it prints the plan and sends nothing. Exit code 1 if a
// check fails. `--swap` is the test venue in programs/broker/tests/mock_swap;
// without it the slices are skipped.
import { address, generateKeyPairSigner, lamports } from "@solana/kit";
import { ATA_PROGRAM_ID, Data, SYSTEM_PROGRAM_ID, TOKEN_PROGRAM_ID, ZERO_ADDRESS, ataPda, instruction, newNonce, pda, r, rs, w, ws } from "rollup-kit-web";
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
const [owner, agent, bob, carol, tokenMint, usdcMint] = await Promise.all([1, 2, 3, 4, 5, 6].map(() => generateKeyPairSigner()));
if (!o.send) console.log("(dry run: instructions are built for placeholder wallets)");
if (o.send && local) {
  const signature = await rpc.requestAirdrop(admin.address, lamports(20_000_000_000n)).send();
  for (let i = 0; i < 100 && !(await rpc.getSignatureStatuses([signature]).send()).value[0]?.confirmationStatus; i++) await wait(200);
}
const transfer = (to, amount) => instruction(SYSTEM_PROGRAM_ID, new Data().u32(2).u64(amount), [ws(admin.address), w(to)]);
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
for (const bid of bids) {
  const commitment = await broker.commitment(listing, bid.who.address, bid.px, bid.qty, bid.salt);
  await step(`place_bid (sealed) by ${bid.who.address.slice(0, 8)}`, [await P(broker.placeSealedBid, { bidder: bid.who.address, listing, usdcMint: U, commitment, locked: bid.locked })], bid.who);
}
await refused("clear before the deadline", [await P(broker.clear, { mandate, listing })], admin, 0x7008);
await waitUntil(deadline, "the bidding deadline");
for (const bid of bids) {
  await step(`reveal_bid of ${bid.who.address.slice(0, 8)}`, [await P(broker.revealBid, { listing, bidder: bid.who.address, px: bid.px, qty: bid.qty, salt: bid.salt })], admin);
}
await waitUntil(deadline + BigInt(REVEAL_SECONDS), "the end of the reveal window");
await step("clear", [await P(broker.clear, { mandate, listing })], admin);
await step("settle", [await tokenAccount(carol.address, T), await P(broker.settle, { mandate, listing, winner: carol.address, mint: T, usdcMint: U })], admin);
await step("claim_refund for the loser", [await P(broker.claimRefund, { listing, bidder: bob.address, usdcMint: U })], admin);
await step("withdraw_listing", [await P(broker.withdrawListing, { mandate, listing, mint: T, usdcMint: U, agent: agent.address })], admin);
await step("close_book", [await P(broker.closeBook, { mandate, listing, sink: await broker.vaultPda(program, mandate, U), agent: agent.address })], admin);

let sliced = 0n;
let sliceUsdc = 0n;
if (swap) {
  const [vaultT, vaultUsdc, poolT, poolUsdc] = await Promise.all([broker.vaultPda(program, mandate, T), broker.vaultPda(program, mandate, U), ataPda(pool, T), ataPda(pool, U)]);
  const route = [r(mandate), w(vaultT), w(vaultUsdc), w(poolT), w(poolUsdc), r(pool), r(TOKEN_PROGRAM_ID), w(poolUsdc)];
  const slice = (qty, out) => P(broker.sliceSwap, { agent: agent.address, mandate, mint: T, usdcMint: U, qty, swapProgram: swap, route, routeData: new Data().u64(qty).u64(out).u8(0).done() });
  // 50 tokens at a minimum of 0.80 need 40 dollars.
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
  const failed = results.filter((result) => !result.pass);
  console.log(`\n${results.length - failed.length} of ${results.length} checks passed`);
  process.exit(failed.length ? 1 : 0);
}
