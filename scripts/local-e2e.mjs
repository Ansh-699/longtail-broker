// Broker end to end on a local PRIVATE rollup: fresh wallets to the final
// balances on mainnet-layer accounts, through the private path (a `per`
// build in rollup mode: sealed book, ephemeral token custody).
//
//   ID=$(solana-keygen pubkey <a throwaway keypair>); SWAP=$(solana-keygen pubkey <another>)
//   BROKER_PROGRAM_ID=$ID cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint,per --sbf-out-dir <dir>
//   cargo build-sbf --manifest-path programs/broker/tests/mock_swap/Cargo.toml --sbf-out-dir <dir>
//   LOCAL_ROLLUP_PRIVATE=1 ../rollup-kit/scripts/local-rollup.sh "$ID=<dir>/broker.so" "$SWAP=<dir>/mock_swap.so" -- \
//     node scripts/local-e2e.mjs --program $ID --swap $SWAP --send [--crank]
//
// Local services it needs beyond the two validators (L1 on 8899, the rollup
// on 7799, identity mAGicPQYBMvcYveUZA5F5UNNwyHvfYh5xkLS2Fr1mev):
//
//  * MagicBlock's query filtering service on 127.0.0.1:6699
//    (LOCAL_ROLLUP_PRIVATE=1). Every rollup transaction goes through it with
//    the sender's login token, and every check of what another wallet can
//    see is a read through it.
//  * A Hydra cranker: only with --crank, and even then optional. By default
//    open_auction schedules no crank and the script sends `clear` itself
//    after the deadline (it takes no signer). With --crank it waits 20 s
//    past the deadline for the crank, then clears by hand.
//  * No VRF oracle: Broker draws nothing.
//
// The rollup's own port 7799 is used only to check what no wallet may read
// (the sealed book). On MagicBlock's TEE endpoint that port is inside the
// enclave; this run cannot show that the operator cannot read the book.
//
// What this run is for: none of the private path has run outside LiteSVM
// with recorders. It assumes, from the official crate's builders, that
// (1) a delegated eata shows its balance at the owner's associated token
// account in the rollup, and ordinary token transfers move it there;
// (2) UndelegateEphemeralAta writes that balance back to the eata on
// mainnet, from where WithdrawSplTokens pays it out; (3) the vault's token
// account is the vault PDA's associated token account. A failure at one of
// these is the finding.
//
// There is no post-commit action on this path: withdraw_listing needs 17
// accounts and an action carries 12, so it is sent by hand on mainnet once
// the listing is back, and sent again to show a replay changes nothing.
//
// Exit code 1 if any check fails. Refuses anything but local endpoints.
// Without --send it builds every instruction for placeholder wallets and
// prints them.
import { address, generateKeyPairSigner, getBase58Decoder, getUtf8Encoder, lamports, signBytes } from "@solana/kit";
import { DELEGATION_PROGRAM_ID, Data, EPHEMERAL_SPL_PROGRAM_ID, SYSTEM_PROGRAM_ID, TOKEN_PROGRAM_ID, ataPda, createAtaInstruction, createMintInstructions, mintToInstruction, pda, r, topUp, topUpRentPoolPda, transferInstruction, w } from "rollup-kit-web";
import { accountBytes, banner, options, rpcFor, send } from "rollup-kit-web/scripts";
import * as broker from "../clients/broker/src/index.ts";

const TOKEN = 1_000_000_000n;
const USD = 1_000_000n;
const BLOCK = 400n * TOKEN;
const AUCTION_SECONDS = 40n;
const NOT_SEALED = 0x7019;

const o = options({ program: process.env.BROKER_PROGRAM_ID, swap: "", door: "http://127.0.0.1:6699" });
o.l1 = o.get("l1") ?? "http://127.0.0.1:8899";
o.er = o.get("er") ?? "http://127.0.0.1:7799";
o.validator ??= "mAGicPQYBMvcYveUZA5F5UNNwyHvfYh5xkLS2Fr1mev";
const crank = o.has("crank");
banner(o, `Broker end to end: local private rollup${crank ? ", with the Hydra crank" : ""}`);
if (!o.program) throw new Error("--program <broker id> (a per build; or BROKER_PROGRAM_ID)");
if (![o.l1, o.er, o.door].every((url) => /^http:\/\/(127\.0\.0\.1|localhost)[:/]/.test(url))) throw new Error("local endpoints only: this script airdrops and makes throwaway keys");
const program = address(o.program);
const swap = o.swap ? address(o.swap) : null;
const validator = address(o.validator);
const [l1, er] = [rpcFor(o.l1), rpcFor(o.er)];

// --- checks and waiting ------------------------------------------------------
const results = [];
function check(name, pass, detail = "") {
  results.push({ name, pass: !!pass });
  console.log(`${pass ? "PASS" : "FAIL"}  ${name}${detail ? `  (${String(detail).slice(0, 200)})` : ""}`);
  return !!pass;
}
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function until(probe, timeoutMs = 30_000) {
  const started = Date.now();
  for (;;) {
    const value = await probe().catch(() => null);
    if (value) return value;
    if (Date.now() - started > timeoutMs) return null;
    await wait(250);
  }
}
const u64 = (data, at) => new DataView(data.buffer, data.byteOffset, data.byteLength).getBigUint64(at, true);
/** A token account's balance where `rpc` sees it; null when it does not exist. */
const balance = async (rpc, account) => {
  const found = await accountBytes(rpc, account);
  return found && found.data.length >= 72 ? u64(found.data, 64) : null;
};
const owner = async (rpc, account) => (await accountBytes(rpc, account))?.owner ?? null;
const safely = (f) => {
  try {
    return f();
  } catch {
    return null;
  }
};
/** An account of the program, decoded where `rpc` sees it; null when absent or of another type. */
const decoded = async (rpc, account, decode) => {
  const found = await accountBytes(rpc, account);
  return found ? safely(() => decode(found.data)) : null;
};

// --- the door: login tokens and what another wallet can read -------------------
async function login(signer) {
  const challenge = await (await fetch(`${o.door}/auth/challenge?pubkey=${signer.address}`)).json();
  const signature = getBase58Decoder().decode(await signBytes(signer.keyPair.privateKey, getUtf8Encoder().encode(challenge.challenge)));
  const response = await fetch(`${o.door}/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ pubkey: signer.address, challenge: challenge.challenge, signature }) });
  const body = await response.json().catch(() => ({}));
  if (!body.token) throw new Error(`login refused for ${signer.address}: ${response.status} ${JSON.stringify(body)}`);
  return body.token;
}
async function door(method, params, token) {
  const response = await fetch(token ? `${o.door}/?token=${token}` : o.door, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }) });
  const text = await response.text();
  return safely(() => JSON.parse(text)) ?? { error: `${response.status} ${text.slice(0, 120)}` };
}
/** `{ data }`, `{ missing }` or `{ refused }`: an account as a wallet holding `token` sees it. */
async function readAs(account, token) {
  const answer = await door("getAccountInfo", [account, { encoding: "base64" }], token);
  if (answer.error) return { refused: JSON.stringify(answer.error) };
  return answer.result?.value ? { data: new Uint8Array(Buffer.from(answer.result.value.data[0], "base64")) } : { missing: true };
}
const shown = (read) => (read.data ? `${read.data.length} bytes returned` : read.missing ? "answered as if it did not exist" : `refused: ${read.refused}`);

// --- wallets ---------------------------------------------------------------------
const [admin, ownerKey, agent, bob, carol, outsider, tokenMint, usdcMint] = await Promise.all(Array.from({ length: 8 }, () => generateKeyPairSigner()));
if (!o.send) console.log("(dry run: every instruction is built for placeholder wallets and printed)");
const T = tokenMint.address;
const U = usdcMint.address;
const P = (builder, args) => builder(program, args);
const tokens = {};
/** A rollup transaction, through the door with the sender's token. */
const viaDoor = (signer) => (o.send ? rpcFor(`${o.door}/?token=${tokens[signer.address]}`) : er);
const onL1 = (label, instructions, payer, extra) => send(o, l1, `L1 ${label}`, instructions, payer, extra);
const inRollup = (label, instructions, payer, extra = []) => send(o, viaDoor(payer), `ER ${label}`, instructions, payer, extra);
async function refused(label, sendIt, code) {
  if (!o.send) return console.log(`[dry-run] ${label}: must be refused with 0x${code.toString(16)}`);
  try {
    await sendIt();
    return check(label, false, "it was accepted");
  } catch (error) {
    const text = String(error.message);
    return check(label, text.includes(`"Custom":${code}`) || text.includes(`0x${code.toString(16)}`), broker.explain(text) ?? text.split("\n")[0]);
  }
}

if (o.send) {
  if (await accountBytes(l1, await broker.configPda(program))) throw new Error(`${program} is already initialised: this run wants a fresh deployment`);
  for (const wallet of [admin, ownerKey, agent, bob, carol, outsider]) {
    const signature = await l1.requestAirdrop(wallet.address, lamports(5_000_000_000n)).send();
    await until(async () => (await l1.getSignatureStatuses([signature]).send()).value[0]?.confirmationStatus);
  }
  check("six fresh wallets funded on L1", (await l1.getBalance(outsider.address).send()).value >= 5_000_000_000n);
}

// --- 1. mints, balances, the ephemeral token program's vaults --------------------
const rent = o.send ? await l1.getMinimumBalanceForRentExemption(82n).send() : 1_461_600n;
await onL1("create the token (9 decimals) and a test dollar (6 decimals)", [
  ...createMintInstructions({ payer: admin.address, mint: T, decimals: 9, authority: admin.address, lamports: rent }),
  ...createMintInstructions({ payer: admin.address, mint: U, decimals: 6, authority: admin.address, lamports: rent }),
], admin, [tokenMint, usdcMint]);
const pool = swap ? await pda(swap, ["pool"]) : null;
await onL1("1,000 tokens to the owner, 1,000 dollars to each bidder", [
  await createAtaInstruction(admin.address, ownerKey.address, T),
  await mintToInstruction(T, ownerKey.address, admin.address, 1_000n * TOKEN),
  await createAtaInstruction(admin.address, ownerKey.address, U),
  ...(await Promise.all([bob, carol].flatMap((b) => [createAtaInstruction(admin.address, b.address, U), mintToInstruction(U, b.address, admin.address, 1_000n * USD)]))),
], admin);
if (pool) {
  await onL1("the mock venue's pool: 1,000 dollars", [await createAtaInstruction(admin.address, pool, T), await createAtaInstruction(admin.address, pool, U), await mintToInstruction(U, pool, admin.address, 1_000n * USD)], admin);
}
await onL1("the ephemeral token program's vaults for both mints", [await broker.initializeGlobalVault({ payer: admin.address, mint: T }), await broker.initializeGlobalVault({ payer: admin.address, mint: U })], admin);
if (o.send) check("both vaults exist on L1, owned by the ephemeral token program", (await owner(l1, await broker.globalVaultPda(T))) === EPHEMERAL_SPL_PROGRAM_ID && (await owner(l1, await broker.globalVaultPda(U))) === EPHEMERAL_SPL_PROGRAM_ID);

// --- 2. the program in rollup mode, its payer funded ------------------------------
const payer = await broker.payerPda(program);
await onL1("init_config: rollup mode, direct bids into a sealed book", [
  await P(broker.initConfig, { admin: admin.address, validator, reporter: admin.address, usdcMint: U, swapProgram: swap ?? SYSTEM_PROGRAM_ID, bidMode: broker.BidMode.Direct, revealSecs: 0 }),
], admin);
if (o.send) {
  check("the fee payer is delegated on L1", (await owner(l1, payer)) === DELEGATION_PROGRAM_ID);
  check("the rollup shows the payer as the program's", await until(async () => (await owner(er, payer)) === program));
}
const payerBefore = o.send ? ((await accountBytes(er, payer))?.lamports ?? 0n) : 0n;
await onL1("fund the local ephemeral SPL rent pool (a fresh validator has none)", [transferInstruction(admin.address, await topUpRentPoolPda(), 50_000_000)], admin);
await onL1("first top-up of the fee payer: 0.05 SOL", [await topUp(admin.address, payer, 50_000_000n)], admin);
if (o.send) check("the top-up reached the payer in the rollup", await until(async () => BigInt((await accountBytes(er, payer))?.lamports ?? 0) >= BigInt(payerBefore) + 50_000_000n), "a payer with only its rent cannot commit");

if (o.send) for (const wallet of [admin, agent, bob, carol, outsider]) tokens[wallet.address] = await login(wallet);
if (o.send) check("five wallets logged in to the door with a signed challenge", Object.keys(tokens).length === 5);

const board = await broker.refPda(program);
const post = async () => P(broker.postRef, { reporter: admin.address, index: 0, mint: T, midPx: USD, confidence: 0, rToken: 10_000n * TOKEN, rUsdc: 10_000n * USD, feeBps: 30, publishTime: BigInt(Math.floor(Date.now() / 1000) - 1) });
await inRollup("init_ref and post_ref: 1.00 in a pool of 10,000 against 10,000", [await P(broker.initRef, { reporter: admin.address }), await post()], admin);
if (o.send) {
  check("the reference board exists in the rollup only", (await owner(er, board)) === program && (await accountBytes(l1, board)) === null);
}

// --- 3. a mandate --------------------------------------------------------------------
const mandate = await broker.mandatePda(program, ownerKey.address, 0);
const now = () => BigInt(Math.floor(Date.now() / 1000));
await onL1("create_mandate: 1,000 tokens, at least 0.80, slices of at most 50", [
  await P(broker.createMandate, { owner: ownerKey.address, id: 0, agent: agent.address, mint: T, usdcMint: U, qtyTotal: 1_000n * TOKEN, minPx: 800_000, maxSliceQty: 50n * TOKEN, minGap: 1, expiry: now() + 3600n }),
], ownerKey);
const [vaultT, vaultU] = await Promise.all([broker.vaultPda(program, mandate, T), broker.vaultPda(program, mandate, U)]);
if (o.send) check("the vault holds the 1,000 tokens on L1", (await balance(l1, vaultT)) === 1_000n * TOKEN);

// --- 4. bidders bring their dollars into the rollup ----------------------------------
for (const b of [bob, carol]) {
  await onL1(`${b === bob ? "bob" : "carol"}: dollars into the rollup, and a token account there to be paid in`, [
    await broker.initializeEphemeralAta({ payer: b.address, user: b.address, mint: U }),
    await broker.depositSplTokens({ authority: b.address, user: b.address, mint: U, source: await ataPda(b.address, U), amount: 1_000n * USD }),
    await broker.delegateEphemeralAta({ payer: b.address, user: b.address, mint: U, validator }),
    await broker.initializeEphemeralAta({ payer: b.address, user: b.address, mint: T }),
    await broker.delegateEphemeralAta({ payer: b.address, user: b.address, mint: T, validator }),
  ], b);
}
if (o.send) {
  const seen = await until(async () => (await balance(er, await ataPda(bob.address, U))) === 1_000n * USD);
  check("the rollup shows bob's 1,000 dollars at his token account (assumption 1)", seen, `L1 now ${await balance(l1, await ataPda(bob.address, U))}`);
}

// --- 5. list and delegate the block ----------------------------------------------------
const p = await broker.privateAccounts(program, mandate, 0, T, U);
const deadline = now() + AUCTION_SECONDS + 30n;
await onL1("list_block: 400 tokens in ephemeral custody", [await P(broker.listBlockPrivate, { agent: agent.address, mandate, n: 0, mint: T, usdcMint: U, blockQty: BLOCK, deadline })], agent);
if (o.send) {
  const listing = await decoded(l1, p.listing, broker.decodeListing);
  check("the listing holds the block in ephemeral custody", listing?.custody === broker.Custody.Ephemeral && listing?.blockQty === BLOCK);
  check("400 left the mandate's vault", (await balance(l1, vaultT)) === 600n * TOKEN);
}
await onL1("delegate_listing: the listing, the book and three eata accounts", [await P(broker.delegateListingPrivate, { agent: agent.address, mandate, n: 0, mint: T, usdcMint: U })], agent);
if (o.send) {
  check("listing and book are delegated on L1", (await owner(l1, p.listing)) === DELEGATION_PROGRAM_ID && (await owner(l1, p.book)) === DELEGATION_PROGRAM_ID);
  check("the rollup shows the block at the listing's token account (assumption 1)", await until(async () => (await balance(er, p.blockT)) === BLOCK));
}

// --- 6. the refusal: no bid before the book is sealed -----------------------------------
const bid = (b, px, qty) => P(broker.placeBidPrivate, { bidder: b.address, listing: p.listing, usdcMint: U, px, qty });
await refused("a bid before open_auction (the book is not sealed) is refused", async () => inRollup("place_bid before the seal", [await bid(bob, 1_100_000n, 300n * TOKEN)], bob), NOT_SEALED);

// --- 7. open: seal, then the reserve ------------------------------------------------------
await inRollup(`post_ref and open_auction${crank ? " with the clearing crank" : ""}`, [await post(), await P(broker.openAuctionPrivate, { agent: agent.address, mandate, listing: p.listing, index: 0, crank })], agent, [admin]);
if (o.send) {
  check("the book's permission exists in the rollup", (await owner(er, await broker.permissionPda(p.book))) === broker.PERMISSION_PROGRAM_ID);
  const book = await decoded(er, p.book, broker.decodeBook);
  check("sealed, with a reserve (read on the rollup's own port)", book?.sealed === 1 && book?.reservePx > 0n, `reserve ${book?.reservePx}`);
  for (const [who, token] of [["an outsider", tokens[outsider.address]], ["the agent that opened it", tokens[agent.address]], ["a caller with no token", null]]) {
    const read = await readAs(p.book, token);
    check(`${who} cannot read the book (reserve and bids)`, !read.data, shown(read));
  }
}

// --- 8. sealed bids ---------------------------------------------------------------------------
await inRollup("place_bid: bob, 300 at 1.10", [await bid(bob, 1_100_000n, 300n * TOKEN)], bob);
const carolBid = await inRollup("place_bid: carol, 400 at 1.20", [await bid(carol, 1_200_000n, BLOCK)], carol);
if (o.send) {
  const book = await decoded(er, p.book, broker.decodeBook);
  check("two bids in the book (rollup's own port)", book?.count === 2, `count ${book?.count}`);
  for (const [who, token] of [["bob, another bidder", tokens[bob.address]], ["an outsider", tokens[outsider.address]]]) {
    const read = await readAs(p.book, token);
    check(`${who} cannot read the bids`, !read.data, shown(read));
    const tx = await door("getTransaction", [carolBid.signature, { encoding: "json", maxSupportedTransactionVersion: 0 }], token);
    const instructions = tx.result?.transaction?.message?.instructions ?? [];
    check(`${who} cannot read carol's bid from her transaction`, !instructions.some((ix) => ix.data && ix.data.length > 2), `${instructions.length} instructions returned`);
  }
  // Not a promise this product makes: what a watcher learns from token balances and signature lists.
  console.log(`      observed: the escrow's balance to an outsider: ${shown(await readAs(p.escrow, tokens[outsider.address]))}`);
  console.log(`      observed: bob's dollar account to an outsider: ${shown(await readAs(await ataPda(bob.address, U), tokens[outsider.address]))}`);
  const history = await door("getSignaturesForAddress", [bob.address], tokens[outsider.address]);
  console.log(`      observed: bob's rollup signatures to an outsider: ${history.result ? `${history.result.length} listed` : JSON.stringify(history.error ?? null)}`);
}

// --- 9. clearing: the crank, or anyone by hand -----------------------------------------------------
const listingState = async (rpc) => decoded(rpc, p.listing, broker.decodeListing);
if (o.send) {
  while (now() <= deadline + 1n) await wait(1000);
  let cleared = crank ? await until(async () => (await listingState(er))?.status === broker.ListingStatus.Cleared, 20_000) : null;
  if (crank) check("the Hydra crank cleared the auction at the deadline", cleared, "if not, clear is sent by hand below");
  if (!cleared) await inRollup("clear, by an outsider (it takes no signer)", [await P(broker.clear, { mandate, listing: p.listing })], outsider);
  const l = await listingState(er);
  check("carol won 400 at 1.20", l?.status === broker.ListingStatus.Cleared && l?.winner === carol.address && l?.clearPx === 1_200_000n && l?.clearQty === BLOCK);
  check("the reserve is gone from the book", (await decoded(er, p.book, broker.decodeBook))?.reservePx === 0n);
} else {
  await inRollup("clear", [await P(broker.clear, { mandate, listing: p.listing })], outsider);
}

// --- 10. settlement in the rollup, the listing back on L1 ---------------------------------------------
await inRollup("settle, by an outsider", [await P(broker.settlePrivate, { mandate, listing: p.listing, winner: carol.address, mint: T, usdcMint: U, validator })], outsider);
await inRollup("claim_refund for bob, by an outsider (paid to bob)", [await P(broker.claimRefundPrivate, { listing: p.listing, bidder: bob.address, usdcMint: U })], outsider);
if (o.send) {
  check("in the rollup carol holds 400 tokens and 520 dollars", (await balance(er, await ataPda(carol.address, T))) === BLOCK && (await balance(er, await ataPda(carol.address, U))) === 520n * USD);
  check("in the rollup bob has every dollar back", (await balance(er, await ataPda(bob.address, U))) === 1_000n * USD);
  const back = await until(async () => (await owner(l1, p.listing)) === program && (await listingState(l1))?.status === broker.ListingStatus.Settled);
  check("the listing is back on L1, settled (commit and undelegate)", back);
  const eatas = await until(async () => (await owner(l1, p.proceedsEata)) === EPHEMERAL_SPL_PROGRAM_ID && (await accountBytes(l1, p.proceedsEata)).data.length === 72 && u64((await accountBytes(l1, p.proceedsEata)).data, 64) === 480n * USD);
  check("the proceeds' eata holds 480 dollars on L1 (assumption 2)", eatas);
}

// --- 11. the withdrawal by hand, then its replay ------------------------------------------------------
const withdraw = async () => P(broker.withdrawListingPrivate, { mandate, listing: p.listing, mint: T, usdcMint: U, agent: agent.address });
await onL1("withdraw_listing, by hand (no action carries it on this path)", [await withdraw()], outsider);
const settledState = async () => (o.send ? decoded(l1, mandate, broker.decodeMandate) : null);
if (o.send) {
  const m = await settledState();
  check("the mandate counts the auction: 400 sold for 480", m?.qtySold === BLOCK && m?.proceeds === 480n * USD && m?.status === broker.MandateStatus.Working);
  check("the vaults hold 600 tokens and 480 dollars on L1 (assumptions 2 and 3)", (await balance(l1, vaultT)) === 600n * TOKEN && (await balance(l1, vaultU)) === 480n * USD);
}
await onL1("withdraw_listing again: a replay", [await withdraw()], outsider);
if (o.send) {
  const m = await settledState();
  check("the replay changed nothing", m?.qtySold === BLOCK && m?.proceeds === 480n * USD && (await balance(l1, vaultU)) === 480n * USD);
}

// --- 12. the book: out of the rollup, then closed ---------------------------------------------------------
const sink = vaultU;
await inRollup("close_book in the rollup: the book and its escrow go back", [await P(broker.closeBookPrivate, { mandate, listing: p.listing, usdcMint: U, sink, agent: agent.address, validator })], outsider);
if (o.send) check("the book is back on L1", await until(async () => (await owner(l1, p.book)) === program));
await onL1("close_book on L1", [await P(broker.closeBookPrivate, { mandate, listing: p.listing, usdcMint: U, sink, agent: agent.address })], outsider);
if (o.send) check("book and escrow are closed on L1", (await accountBytes(l1, p.book)) === null && (await accountBytes(l1, p.escrow)) === null);

// --- 13. a slice through the mock venue ----------------------------------------------------------------------
let sliced = 0n;
let sliceUsdc = 0n;
if (swap) {
  const [poolT, poolU] = await Promise.all([ataPda(pool, T), ataPda(pool, U)]);
  const route = [r(mandate), w(vaultT), w(vaultU), w(poolT), w(poolU), r(pool), r(TOKEN_PROGRAM_ID), w(poolU)];
  await onL1("slice_swap: 50 tokens for 45 dollars", [await P(broker.sliceSwap, { agent: agent.address, mandate, mint: T, usdcMint: U, qty: 50n * TOKEN, swapProgram: swap, route, routeData: new Data().u64(50n * TOKEN).u64(45n * USD).u8(0).done() })], agent);
  [sliced, sliceUsdc] = [50n * TOKEN, 45n * USD];
  if (o.send) check("the slice left 550 tokens and brought 45 dollars", (await balance(l1, vaultT)) === 550n * TOKEN && (await balance(l1, vaultU)) === 525n * USD);
}

// --- 14. everyone takes their tokens out of the rollup ------------------------------------------------------------
for (const [who, b, mint, amount] of [["carol's tokens", carol, T, BLOCK], ["carol's change", carol, U, 520n * USD], ["bob's dollars", bob, U, 1_000n * USD]]) {
  await inRollup(`${who}: back to L1`, [await broker.undelegateEphemeralAta({ payer: b.address, user: b.address, mint })], b);
  const eata = await broker.eataPda(b.address, mint);
  if (o.send) await until(async () => (await owner(l1, eata)) === EPHEMERAL_SPL_PROGRAM_ID);
  await onL1(`${who}: withdrawn to the wallet`, [await createAtaInstruction(b.address, b.address, mint), await broker.withdrawSplTokens({ payer: b.address, user: b.address, mint, amount })], b);
}

// --- 15. the owner closes and is paid --------------------------------------------------------------------------------------
await onL1("close_mandate by the owner", [await P(broker.closeMandate, { caller: ownerKey.address, mandate, owner: ownerKey.address, mint: T, usdcMint: U })], ownerKey);

if (o.send) {
  const of = async (wallet, mint) => balance(l1, await ataPda(wallet, mint));
  for (const [name, actual, expected] of [
    ["the owner holds every unsold token", await of(ownerKey.address, T), 1_000n * TOKEN - BLOCK - sliced],
    ["the owner holds the proceeds", await of(ownerKey.address, U), 480n * USD + sliceUsdc],
    ["carol holds the block on L1", await of(carol.address, T), BLOCK],
    ["carol paid exactly 400 at 1.20", await of(carol.address, U), 520n * USD],
    ["bob has every dollar back on L1", await of(bob.address, U), 1_000n * USD],
  ]) check(name, actual === expected, `${actual} of ${expected}`);
  check("the mandate is closed", (await decoded(l1, mandate, broker.decodeMandate))?.status === broker.MandateStatus.Closed);
  const left = await Promise.all([vaultT, vaultU, p.blockT, p.proceeds, p.book, p.escrow].map((account) => accountBytes(l1, account)));
  check("no vault, token account or book of the program is left open", left.every((account) => account === null));
  const failed = results.filter((x) => !x.pass);
  console.log(`\n${results.length - failed.length} of ${results.length} checks passed`);
  process.exit(failed.length ? 1 : 0);
}
