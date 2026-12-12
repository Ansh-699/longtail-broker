// Broker end to end on a local PRIVATE rollup: fresh wallets to the final
// balances on mainnet-layer accounts, through the private path (a `per`
// build in rollup mode: sealed book, ephemeral token custody).
//
//   ID=$(solana-keygen pubkey <a throwaway keypair>); SWAP=$(solana-keygen pubkey <another>)
//   AUTHORITY=<a third throwaway keypair file>   # the upgrade authority, which init_config requires
//   BROKER_LOCAL_CUSTODY_TESTS=1 BROKER_PROGRAM_ID=$ID cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint,per --sbf-out-dir <dir>
//   cargo build-sbf --manifest-path programs/broker/tests/mock_swap/Cargo.toml --sbf-out-dir <dir>
//   LOCAL_ROLLUP_PRIVATE=1 ../rollup-kit/scripts/local-rollup.sh "$ID=<dir>/broker.so@$AUTHORITY" "$SWAP=<dir>/mock_swap.so" -- \
//     node scripts/local-e2e.mjs --program $ID --swap $SWAP --authority $AUTHORITY --send [--crank]
//
// With --stranger-permission it stops after the two bids to show an outsider
// freezing the auction (section 8x) and exits.
//
// With --squat a stranger first funds, on Solana, every address Broker had
// the rollup create before round 5 (the board ["ref"], the book's
// permission, the clearing crank ["crank", payer, listing]), opens and
// delegates to a validator nobody runs the eatas of the custodians'
// round-4 addresses ["custody", listing] and ["custody", book], and funds
// the board's and the sealed bids' addresses at the first nonce the client
// will try: those two are refused with AddressTaken and withFreshNonce takes
// the next. Everything else must pass as without it.
//
// With --strand a stranger sends the custodian's proceeds eata, home with the
// winner's lock, and later the escrow's, back into the rollup (any payer may
// delegate any eata): an eata delegated on L1 whose associated account the
// rollup holds as settle (or close_book) left it, as an undelegation that did
// not land would leave it. withdraw_listing and close_book on L1 wait for
// them; the run checks whether the release forms of settle and close_book
// bring them home, and ends where one does not.
//
// The program is loaded upgradeable with that authority, which signs
// init_config as the admin: loaded without one ("$ID=<dir>/broker.so"),
// upgrades are disabled and init_config is refused.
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
// The rollup's own port 7799 is used to check what no wallet may read (the
// sealed book), to read the program payer's balance, and for a failed
// transaction's logs, which the door gives nobody. On MagicBlock's TEE
// endpoint that port is inside the enclave; this run cannot show that the
// operator cannot read the book.
//
// What it showed (10 and 11 Dec 2026, MagicBlock's validators 2.0.3;
// docs/cost.md has the numbers): (1) a delegated eata shows its balance at
// the owner's associated token account in the rollup, if that account
// exists on mainnet when the rollup first loads it, and ordinary token
// transfers move it there; (2) UndelegateEphemeralAta, signed by the eata's
// owner and by nobody else, writes that balance back to the eata on
// mainnet, from where WithdrawSplTokens (the owner first) pays it out; (3)
// the vault's token account is the vault PDA's associated one. The
// listing's token accounts belong to custodian PDAs the rollup never holds:
// with the delegated listing as their owner, the undelegation failed in the
// Magic program.
//
// Since round 4: every bid locks the listing's fixed amount, so the escrow's
// balance, which anyone reads through the door, counts bids and shows no
// price; and the winner is paid on mainnet by withdraw_listing, so carol
// takes her accounts out of the rollup after bidding and settle still goes
// through (it failed for everyone when it paid her in the rollup).
//
// There is no post-commit action on this path: withdraw_listing needs 20
// accounts and an action carries 12, so it is sent by hand on mainnet once
// the listing is back, and sent again to show a replay changes nothing.
//
// Exit code 1 if any check fails. Refuses anything but local endpoints.
// Without --send it builds every instruction for placeholder wallets and
// prints them.
import { address, generateKeyPairSigner, lamports } from "@solana/kit";
import {
  ADDRESS_TAKEN,
  DELEGATION_PROGRAM_ID,
  Data,
  EPHEMERAL_SPL_PROGRAM_ID,
  HYDRA_EPHEMERAL_PROGRAM_ID,
  SYSTEM_PROGRAM_ID,
  TOKEN_PROGRAM_ID,
  addressBytes,
  ataPda,
  closeEphemeralAta,
  createAtaInstruction,
  createMintInstructions,
  crankPda,
  delegateEphemeralAta,
  delegationPdas,
  depositSplTokens,
  instruction,
  eataPda,
  feeVaultPda,
  globalVaultPda,
  globalVaultTokenPda,
  initializeEphemeralAta,
  initializeGlobalVault,
  mintToInstruction,
  newNonce,
  pda,
  r,
  rs,
  topUp,
  topUpRentPoolPda,
  transferInstruction,
  undelegateEphemeralAta,
  w,
  withFreshNonce,
  withdrawSplTokens,
  ws,
} from "rollup-kit-web";
import { accountBytes, banner, loadSigner, login, options, rpcFor, send } from "rollup-kit-web/scripts";
import * as broker from "../clients/broker/src/index.ts";

const TOKEN = 1_000_000_000n;
const USD = 1_000_000n;
const BLOCK = 400n * TOKEN;
/** What every bid on the listing locks, whatever its price and size: the whole block at 1.60. */
const LOCK = 640n * USD;
const AUCTION_SECONDS = 40n;
const NOT_SEALED = 0x7019;

const o = options({ program: process.env.BROKER_PROGRAM_ID, swap: "", door: "http://127.0.0.1:6699" });
o.l1 = o.get("l1") ?? "http://127.0.0.1:8899";
o.er = o.get("er") ?? "http://127.0.0.1:7799";
o.validator ??= "mAGicPQYBMvcYveUZA5F5UNNwyHvfYh5xkLS2Fr1mev";
const crank = o.has("crank");
const squat = o.has("squat");
const strand = o.has("strand");
banner(o, `Broker end to end: local private rollup${crank ? ", with the Hydra crank" : ""}${squat ? ", a stranger funding the old addresses first" : ""}${strand ? ", eatas sent back into the rollup" : ""}`);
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
const lamportsOf = async (rpc, account) => BigInt((await accountBytes(rpc, account))?.lamports ?? 0);
/** What the run measured, printed as it goes and again at the end. */
const measured = [];
function measure(what, value) {
  measured.push(`${what}: ${value}`);
  console.log(`      measured: ${what}: ${value}`);
}
const since = (started) => `${Date.now() - started} ms`;
function finish() {
  const failed = results.filter((x) => !x.pass);
  console.log(`\nmeasured (local rollup, not devnet):\n${measured.map((line) => `  ${line}`).join("\n")}`);
  console.log(`\n${results.length - failed.length} of ${results.length} checks passed`);
  process.exit(failed.length ? 1 : 0);
}
/** The newest transaction on L1 that touched `account`: what undelegated it, once it is back. */
const lastTx = async (account) => (await l1.getSignaturesForAddress(account, { limit: 1 }).send())[0] ?? null;
/** Which Solana transactions carried the undelegations of `named` accounts, as a measurement line, and the latest slot among them. */
async function landedIn(named) {
  const found = await Promise.all(named.map(async ([name, account]) => [name, await lastTx(account)]));
  const signatures = new Set(found.map(([, tx]) => tx?.signature));
  const where = found.map(([name, tx]) => `${name} in slot ${tx?.slot} (${String(tx?.signature).slice(0, 8)})`).join(", ");
  return { line: `${where}: ${signatures.size === 1 ? "one Solana transaction" : `${signatures.size} Solana transactions`}`, slot: Math.max(...found.map(([, tx]) => Number(tx?.slot ?? 0))), one: signatures.size === 1 };
}
/** Compute units a rollup transaction used, read on the rollup's own port. */
async function unitsOf(sent) {
  if (!sent) return "unknown";
  const tx = await er.getTransaction(sent.signature, { encoding: "json", maxSupportedTransactionVersion: 0, commitment: "confirmed" }).send().catch(() => null);
  return tx?.meta?.computeUnitsConsumed ?? "unknown";
}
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
if (o.send && !o.get("authority")) throw new Error("--authority <keypair file>: the upgrade authority the program was loaded with, which signs init_config");
const admin = o.send ? await loadSigner(o.get("authority")) : await generateKeyPairSigner();
const [ownerKey, agent, bob, carol, outsider, tokenMint, usdcMint] = await Promise.all(Array.from({ length: 7 }, () => generateKeyPairSigner()));
if (!o.send) console.log("(dry run: every instruction is built for placeholder wallets and printed)");
const T = tokenMint.address;
const U = usdcMint.address;
const P = (builder, args) => builder(program, args);
const tokens = {};
/** A rollup transaction, through the door with the sender's token. */
const viaDoor = (signer) => (o.send ? rpcFor(`${o.door}/?token=${tokens[signer.address]}`) : er);
const onL1 = (label, instructions, payer, extra) => send(o, l1, `L1 ${label}`, instructions, payer, extra);
/** A rollup transaction through the door; a failure's logs are read on the rollup's own port, since the door gives every caller none. */
const inRollup = (label, instructions, payer, extra = []) => send(o, viaDoor(payer), `ER ${label}`, instructions, payer, extra, console.log, er);
async function refused(label, sendIt, code) {
  if (!o.send) return console.log(`[dry-run] ${label}: must be refused with 0x${code.toString(16)}`);
  try {
    await sendIt();
    return check(label, false, "it was accepted");
  } catch (error) {
    return check(label, error.code === code, broker.explain(String(error.message)) ?? String(error.message).split("\n")[0]);
  }
}

// --squat: the outsider plays the stranger. What it sends a target on Solana,
// about the cost of blocking an address for good before round 5.
const SQUAT = 1_000_000;
const NOBODY = (await generateKeyPairSigner()).address;
const fund = (target) => transferInstruction(outsider.address, target, SQUAT);
/** withFreshNonce whose first try is `first` (a nonce a stranger funded the address of), recording each refusal's code. */
async function freshAfter(first, attempt) {
  const codes = [];
  let tried = false;
  const result = await withFreshNonce(async (fresh) => {
    const nonce = !tried && first ? first : fresh;
    tried = true;
    try {
      return await attempt(nonce);
    } catch (error) {
      codes.push(error.code);
      throw error;
    }
  });
  return { result, codes };
}

if (o.send) {
  console.log(`      admin ${admin.address}, owner ${ownerKey.address}, agent ${agent.address}\n      bob ${bob.address}, carol ${carol.address}, outsider ${outsider.address}`);
  if (await accountBytes(l1, await broker.configPda(program))) throw new Error(`${program} is already initialised: this run wants a fresh deployment`);
  for (const wallet of [admin, ownerKey, agent, bob, carol, outsider]) {
    const signature = await l1.requestAirdrop(wallet.address, lamports(5_000_000_000n)).send();
    await until(async () => (await l1.getSignatureStatuses([signature]).send()).value[0]?.confirmationStatus);
  }
  // The airdrop's status shows at "processed"; the balance is read once confirmed.
  const funded = async (wallet) => (await l1.getBalance(wallet.address, { commitment: "confirmed" }).send()).value >= 5_000_000_000n;
  check("six fresh wallets funded on L1", await until(async () => (await Promise.all([admin, ownerKey, agent, bob, carol, outsider].map(funded))).every(Boolean)));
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
await onL1("the ephemeral token program's vaults for both mints", [await initializeGlobalVault({ payer: admin.address, mint: T }), await initializeGlobalVault({ payer: admin.address, mint: U })], admin);
if (o.send) {
  check("both vaults exist on L1, owned by the ephemeral token program", (await owner(l1, await globalVaultPda(T))) === EPHEMERAL_SPL_PROGRAM_ID && (await owner(l1, await globalVaultPda(U))) === EPHEMERAL_SPL_PROGRAM_ID);
  // A vault is 65 bytes: its mint, its token account, its bump.
  const records = async (mint) => {
    const vault = await accountBytes(l1, await globalVaultPda(mint));
    const account = addressBytes(await globalVaultTokenPda(mint));
    return vault?.data.length === 65 && account.every((byte, i) => vault.data[32 + i] === byte);
  };
  check("each vault's token account is the vault PDA's associated one (assumption 3)", (await records(T)) && (await records(U)));
}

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
const toppedUp = await onL1("first top-up of the fee payer: 0.05 SOL", [await topUp(admin.address, payer, 50_000_000n)], admin);
if (o.send) {
  const started = Date.now();
  check("the top-up reached the payer in the rollup", await until(async () => (await lamportsOf(er, payer)) >= BigInt(payerBefore) + 50_000_000n), "a payer with only its rent cannot commit");
  measure("top-up of the fee payer", `${toppedUp.ms} ms to confirm on L1, in the rollup ${since(started)} later`);
}

if (o.send) for (const wallet of [admin, agent, bob, carol, outsider]) tokens[wallet.address] = await login(o.door, wallet);
if (o.send) check("five wallets logged in to the door with a signed challenge", Object.keys(tokens).length === 5);

// The board is made at a fresh nonce, which the payer keeps; a nonce whose
// address someone funded is refused with AddressTaken and the next is tried.
const takenRef = squat ? newNonce() : null;
if (squat) {
  await onL1("a stranger funds the board's old address [\"ref\"] and its address at the nonce the client tries first", [fund(await pda(program, ["ref"])), fund(await broker.refPda(program, takenRef))], outsider);
}
const { result: refNonce, codes: refRefusals } = await freshAfter(takenRef, async (nonce) => {
  await inRollup("init_ref at a fresh nonce", [await P(broker.initRef, { reporter: admin.address, nonce })], admin);
  return nonce;
});
if (o.send && squat) check("init_ref at a nonce whose address a stranger funded is refused with AddressTaken, and the next nonce makes the board", refRefusals.length === 1 && refRefusals[0] === ADDRESS_TAKEN && Buffer.from(refNonce).toString("hex") !== Buffer.from(takenRef).toString("hex"), `refusals ${JSON.stringify(refRefusals)}`);
const board = await broker.refPda(program, refNonce);
const post = async () => P(broker.postRef, { reporter: admin.address, index: 0, mint: T, midPx: USD, confidence: 0, rToken: 10_000n * TOKEN, rUsdc: 10_000n * USD, feeBps: 30, publishTime: BigInt(Math.floor(Date.now() / 1000) - 1), refNonce });
await inRollup("post_ref: 1.00 in a pool of 10,000 against 10,000", [await post()], admin);
if (o.send) {
  check("the reference board exists in the rollup only", (await owner(er, board)) === program && (await accountBytes(l1, board)) === null);
  check("the payer keeps the board's nonce", broker.decodePayer((await accountBytes(er, payer)).data).refNonce === Buffer.from(refNonce).toString("hex"));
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
// A bidder needs only its dollars there: the winner is paid on mainnet.
// Carol also puts a token account in, as a winner had to before round 4,
// and takes both out after bidding (section 8b). The rollup shows a
// delegated eata's balance at its owner's associated token account only
// when that account exists on mainnet as the rollup first loads it, so the
// token account is opened before its eata goes in.
for (const b of [bob, carol]) {
  await onL1(`${b === bob ? "bob" : "carol"}: dollars into the rollup`, [
    await initializeEphemeralAta({ payer: b.address, owner: b.address, mint: U }),
    await depositSplTokens({ authority: b.address, owner: b.address, mint: U, source: await ataPda(b.address, U), amount: 1_000n * USD }),
    await delegateEphemeralAta({ payer: b.address, owner: b.address, mint: U, validator }),
  ], b);
}
await onL1("carol: a token account into the rollup too", [
  await createAtaInstruction(carol.address, carol.address, T),
  await initializeEphemeralAta({ payer: carol.address, owner: carol.address, mint: T }),
  await delegateEphemeralAta({ payer: carol.address, owner: carol.address, mint: T, validator }),
], carol);
if (o.send) {
  const seen = await until(async () => (await balance(er, await ataPda(bob.address, U))) === 1_000n * USD);
  check("the rollup shows bob's 1,000 dollars at his token account (assumption 1)", seen, `L1 now ${await balance(l1, await ataPda(bob.address, U))}`);
  const shown = await until(async () => (await balance(er, await ataPda(carol.address, T))) === 0n);
  check("and carol's empty token account for the token", shown);
}

// --- 5. list and delegate the block ----------------------------------------------------
// The listing's custody nonce: the custodians' addresses end with it, so
// nobody can prepare their eatas before the listing exists.
const custodyNonce = newNonce();
const p = await broker.privateAccounts(program, mandate, 0, T, U, custodyNonce);
const deadline = now() + AUCTION_SECONDS + 30n;
if (squat) {
  // Round 4's custodians, which anyone could work out before the listing existed.
  const old = (of) => pda(program, ["custody", addressBytes(of)]);
  const [oldSeller, oldKeeper] = await Promise.all([old(p.listing), old(p.book)]);
  for (const [owner, mint] of [[oldSeller, T], [oldSeller, U], [oldKeeper, U]]) {
    await onL1("a stranger opens an eata of a round-4 custodian address and delegates it to a validator nobody runs", [await initializeEphemeralAta({ payer: outsider.address, owner, mint }), await delegateEphemeralAta({ payer: outsider.address, owner, mint, validator: NOBODY })], outsider);
  }
  if (o.send) check("the stranger's eatas at the old custodians' addresses are delegated on L1", (await owner(l1, await eataPda(oldSeller, T))) === DELEGATION_PROGRAM_ID);
}
const agentAtStart = o.send ? (await l1.getBalance(agent.address, { commitment: "confirmed" }).send()).value : 0n;
const agentNow = async () => (await l1.getBalance(agent.address, { commitment: "confirmed" }).send()).value;
await onL1("list_block: 400 tokens in ephemeral custody, every bid locking 640 dollars", [await P(broker.listBlockPrivate, { agent: agent.address, mandate, n: 0, mint: T, usdcMint: U, blockQty: BLOCK, deadline, bidLock: LOCK, nonce: custodyNonce })], agent);
if (o.send) {
  const listing = await decoded(l1, p.listing, broker.decodeListing);
  check("the listing holds the block in ephemeral custody, with the fixed lock", listing?.custody === broker.Custody.Ephemeral && listing?.blockQty === BLOCK && listing?.bidLock === LOCK);
  check("the block is still in the mandate's vault: no eata holds a balance before it is delegated", (await balance(l1, vaultT)) === 1_000n * TOKEN && u64((await accountBytes(l1, p.blockEata)).data, 64) === 0n);
  check("the listing's token accounts belong to its custodians, never created", (await accountBytes(l1, p.seller)) === null && (await accountBytes(l1, p.keeper)) === null);
}
const agentListed = o.send ? await agentNow() : 0n;
if (o.send) measure("list_block, from the agent on L1", `${agentAtStart - agentListed} lamports (the listing, the book, three token accounts and three eatas, and the fee)`);
// Where delegate_listing's lamports go, and which come back: every account
// they could reach, read before the delegation, after it, and once the book
// is closed (section 12).
const ledgerAccounts = async () => {
  const named = [["agent", agent.address]];
  for (const [name, account, ownerProgram] of [["listing", p.listing, program], ["book", p.book, program], ["block eata", p.blockEata, EPHEMERAL_SPL_PROGRAM_ID], ["proceeds eata", p.proceedsEata, EPHEMERAL_SPL_PROGRAM_ID], ["escrow eata", p.escrowEata, EPHEMERAL_SPL_PROGRAM_ID]]) {
    const { record, metadata } = await delegationPdas(account, ownerProgram);
    named.push([name, account], [`${name}'s delegation record`, record], [`${name}'s delegation metadata`, metadata]);
  }
  named.push(
    ["delegation program's fees vault", await pda(DELEGATION_PROGRAM_ID, ["fees-vault"])],
    ["validator's fees vault", await pda(DELEGATION_PROGRAM_ID, ["v-fees-vault", addressBytes(validator)])],
    ["validator's magic fee vault", await feeVaultPda(validator)],
    ["ephemeral token program's rent pool", await topUpRentPoolPda()],
    ["validator identity", validator],
  );
  return named;
};
const ledger = async () => new Map(await Promise.all((await ledgerAccounts()).map(async ([name, account]) => [name, await lamportsOf(l1, account)])));
const ledgerBefore = o.send ? await ledger() : null;
let eatasLanded = null;
const delegated = await onL1("delegate_listing: the block deposited, the listing, the book and three eata accounts delegated, one instruction", [await P(broker.delegateListingPrivate, { agent: agent.address, mandate, n: 0, mint: T, usdcMint: U, custodyNonce })], agent);
if (o.send) {
  measure("delegate_listing, from the agent on L1", `${agentListed - (await agentNow())} lamports (five accounts delegated, and the fee)`);
  const tx = await l1.getTransaction(delegated.signature, { encoding: "base64", maxSupportedTransactionVersion: 0, commitment: "confirmed" }).send().catch(() => null);
  measure("delegate_listing's transaction", `${tx ? Buffer.from(tx.transaction[0], "base64").length : "?"} bytes of 1,232; ${tx?.meta?.computeUnitsConsumed ?? "?"} compute units`);
  const after = await ledger();
  measure("delegate_listing moved lamports to", [...after].filter(([name, value]) => value !== ledgerBefore.get(name)).map(([name, value]) => `${name} ${value - ledgerBefore.get(name)}`).join("; "));
  check("listing and book are delegated on L1", (await owner(l1, p.listing)) === DELEGATION_PROGRAM_ID && (await owner(l1, p.book)) === DELEGATION_PROGRAM_ID);
  check("400 left the mandate's vault in the instruction that delegated the eatas", (await balance(l1, vaultT)) === 600n * TOKEN && (await owner(l1, p.blockEata)) === DELEGATION_PROGRAM_ID);
  check("and sit in the ephemeral token program's vault token account (assumption 3)", (await balance(l1, await globalVaultTokenPda(T))) === BLOCK);
  check("the rollup shows the block at the listing's token account (assumption 1)", await until(async () => (await balance(er, p.blockT)) === BLOCK));
}

// --- 6. the refusal: no bid before the book is sealed -----------------------------------
// The auction's nonce: the book keeps it from open_auction on, and the sealed
// bids are at ["bids", book, nonce]; zeros before (no bids account yet).
let auctionNonce = "0000000000000000";
const bid = (b, px, qty) => P(broker.placeBidPrivate, { bidder: b.address, listing: p.listing, usdcMint: U, px, qty, nonce: auctionNonce, custodyNonce });
await refused("a bid before open_auction (the book is not sealed) is refused", async () => inRollup("place_bid before the seal", [await bid(bob, 1_100_000n, 300n * TOKEN)], bob), NOT_SEALED);

// --- 7. open: the sealed bids made and sealed, then the reserve ------------------------------
const payerBeforeOpen = o.send ? await lamportsOf(er, payer) : 0n;
// A fresh auction nonce, which the book keeps: the sealed bids' address ends
// with it and so does the crank's seed. One someone funded is refused
// (AddressTaken) and the next is tried.
const takenAuction = squat ? newNonce() : null;
if (squat) {
  await onL1("a stranger funds the book's permission, the old crank address and the sealed bids' address at the nonce the client tries first", [
    fund(await broker.permissionPda(p.book)),
    fund(await crankPda(payer, addressBytes(p.listing))),
    fund(await broker.bidsPda(program, p.book, takenAuction)),
  ], outsider);
}
const { result: opened, codes: openRefusals } = await freshAfter(takenAuction, async (nonce) => {
  const sent = await inRollup(`post_ref and open_auction${crank ? " with the clearing crank" : ""}`, [await post(), await P(broker.openAuctionPrivate, { agent: agent.address, mandate, listing: p.listing, index: 0, crank, refNonce, nonce })], agent, [admin]);
  auctionNonce = Buffer.from(nonce).toString("hex");
  return sent;
});
if (o.send && squat) check("open_auction at a nonce whose sealed bids' address a stranger funded is refused with AddressTaken, and the next nonce opens it", openRefusals.length === 1 && openRefusals[0] === ADDRESS_TAKEN && auctionNonce !== Buffer.from(takenAuction).toString("hex"), `refusals ${JSON.stringify(openRefusals)}`);
const bids = await broker.bidsPda(program, p.book, auctionNonce);
if (o.send) {
  check("the book keeps the auction's nonce", (await decoded(er, p.book, broker.decodeBook))?.nonce === auctionNonce);
  const made = await accountBytes(er, bids);
  check("the sealed bids exist in the rollup only", made?.owner === program && (await accountBytes(l1, bids)) === null);
  const permission = await accountBytes(er, await broker.permissionPda(bids));
  check("the sealed bids' permission exists in the rollup", permission?.owner === broker.PERMISSION_PROGRAM_ID);
  // (With --squat the address holds the stranger's lamports: a system account, no permission.)
  check("the book has no permission: nothing in it is secret", (await owner(er, await broker.permissionPda(p.book))) !== broker.PERMISSION_PROGRAM_ID);
  const crankAccount = crank ? await accountBytes(er, await broker.clearCrankPda(program, p.listing, auctionNonce)) : null;
  if (crank) check("the clearing crank exists in the rollup, owned by Hydra", crankAccount?.owner === HYDRA_EPHEMERAL_PROGRAM_ID);
  measure(
    "open_auction's ephemeral rent, paid by the program's payer",
    `${payerBeforeOpen - (await lamportsOf(er, payer))} lamports (sealed bids ${made?.data.length} bytes, ${made?.lamports} lamports; permission ${permission?.data.length} bytes, ${permission?.lamports} lamports${crankAccount ? `; crank ${crankAccount.data.length} bytes, ${crankAccount.lamports} lamports` : ""})`,
  );
  measure("post_ref and open_auction, compute units", await unitsOf(opened));
  const sealed = await decoded(er, bids, broker.decodeBids);
  check("the reserve is in the sealed bids (read on the rollup's own port)", (await decoded(er, p.book, broker.decodeBook))?.sealed === 1 && sealed?.reservePx > 0n, `reserve ${sealed?.reservePx}`);
  for (const [who, token] of [["an outsider", tokens[outsider.address]], ["the agent that opened it", tokens[agent.address]], ["a caller with no token", null]]) {
    const read = await readAs(bids, token);
    check(`${who} cannot read the sealed bids (reserve and bids)`, !read.data, shown(read));
  }
  const open = await readAs(p.book, tokens[outsider.address]);
  const shownBook = open.data ? safely(() => broker.decodeBook(open.data)) : null;
  check("an outsider reads the book, which holds no reserve and no bid", shownBook?.reservePx === 0n && shownBook?.entries.length === 0, shown(open));
}

// --- 8. sealed bids ---------------------------------------------------------------------------
await inRollup("place_bid: bob, 300 at 1.10", [await bid(bob, 1_100_000n, 300n * TOKEN)], bob);
const carolBid = await inRollup("place_bid: carol, 400 at 1.20", [await bid(carol, 1_200_000n, BLOCK)], carol);
if (o.send) {
  const book = await decoded(er, p.book, broker.decodeBook);
  const sealed = await decoded(er, bids, broker.decodeBids);
  check("two bids in the sealed bids (rollup's own port), the book counting them", book?.count === 2 && sealed?.entries.length === 2 && book?.entries.length === 0, `count ${book?.count}`);
  for (const [who, token] of [["bob, another bidder", tokens[bob.address]], ["an outsider", tokens[outsider.address]]]) {
    const read = await readAs(bids, token);
    check(`${who} cannot read the bids`, !read.data, shown(read));
    const tx = await door("getTransaction", [carolBid.signature, { encoding: "json", maxSupportedTransactionVersion: 0 }], token);
    const instructions = tx.result?.transaction?.message?.instructions ?? [];
    check(`${who} cannot read carol's bid from her transaction`, !instructions.some((ix) => ix.data && ix.data.length > 2), `${instructions.length} instructions returned`);
  }
  // What a watcher of balances learns: token balances are not hidden, and
  // every bid locks the same, so the escrow counts bids and a bidder's
  // account shows that it bid, not at what price or for how much.
  const amountAs = async (account, token) => {
    const read = await readAs(account, token);
    return read.data?.length >= 72 ? u64(read.data, 64) : shown(read);
  };
  const escrowSeen = await amountAs(p.escrow, tokens[outsider.address]);
  check("an outsider reads the escrow at 2 x 640 dollars: two bids, not their prices (330 and 480)", escrowSeen === 2n * LOCK, `${escrowSeen} atoms`);
  check("a caller with no token reads the same", (await amountAs(p.escrow, null)) === 2n * LOCK);
  const accountsSeen = await Promise.all([bob, carol].map(async (b) => amountAs(await ataPda(b.address, U), tokens[outsider.address])));
  check("an outsider reads bob's and carol's dollar accounts at 1,000 less the same 640", accountsSeen.every((seen) => seen === 1_000n * USD - LOCK), accountsSeen.join(", "));
  const history = await door("getSignaturesForAddress", [bob.address], tokens[outsider.address]);
  measure("an outsider lists bob's rollup signatures", history.result ? `${history.result.length} listed` : JSON.stringify(history.error ?? null));
}

// --- 8x. with --stranger-permission: an outsider freezes the auction, then exit -------------
// The deployed token program takes any payer for CreateEphemeralAtaPermission
// with flag 0 and for DelegateEphemeralAtaPermission, on an eata that is
// delegated too (runtime_espl.rs). Once the escrow's eata has a permission
// the door hides the escrow and answers 403 to anything that touches it
// through this program: the refunds and settle. On the rollup's own port,
// which a TEE endpoint does not expose, the program still takes both.
if (o.has("stranger-permission")) {
  const permission = await broker.permissionPda(p.escrowEata);
  const pd = await delegationPdas(permission, broker.PERMISSION_PROGRAM_ID);
  const attempt = async (run) => {
    try {
      await run();
      return "accepted";
    } catch (error) {
      return `refused: ${String(error.message).split("\n")[0].slice(0, 240)}`;
    }
  };
  const taken = await attempt(() =>
    onL1("an outsider puts a permission (flag 0) on the escrow's eata and delegates it", [
      instruction(EPHEMERAL_SPL_PROGRAM_ID, new Uint8Array([6, 0]), [w(p.escrowEata), w(permission), ws(outsider.address), r(SYSTEM_PROGRAM_ID), r(broker.PERMISSION_PROGRAM_ID)]),
      instruction(EPHEMERAL_SPL_PROGRAM_ID, new Uint8Array([7]), [rs(outsider.address), w(p.escrowEata), r(broker.PERMISSION_PROGRAM_ID), w(permission), r(SYSTEM_PROGRAM_ID), w(pd.buffer), w(pd.record), w(pd.metadata), r(DELEGATION_PROGRAM_ID), r(validator)]),
    ], outsider),
  );
  if (o.send) {
    check("an outsider's permission on the delegated escrow's eata is taken on L1", taken === "accepted", taken);
    check("the permission is delegated on L1", await until(async () => (await owner(l1, permission)) === DELEGATION_PROGRAM_ID, 20_000));
    const seen = async () => {
      const read = await readAs(p.escrow, tokens[outsider.address]);
      return read.data?.length >= 72 ? u64(read.data, 64) : shown(read);
    };
    check("the door no longer shows the escrow's 2 x 640 to an outsider", await until(async () => (await seen()) !== 2n * LOCK, 30_000), String(await seen()));
    while (now() <= deadline + 1n) await wait(1000);
    const cleared = await attempt(async () => inRollup("clear, by an outsider", [await P(broker.clear, { mandate, listing: p.listing, nonce: auctionNonce })], outsider));
    check("clear goes through the door (it does not touch the escrow)", cleared === "accepted", cleared);
    const refund = async () => [await P(broker.claimRefundPrivate, { listing: p.listing, bidder: bob.address, usdcMint: U, nonce: auctionNonce, custodyNonce })];
    const settle = async () => [await P(broker.settlePrivate, { mandate, listing: p.listing, winner: carol.address, mint: T, usdcMint: U, validator, nonce: auctionNonce, custodyNonce })];
    const doorRefund = await attempt(async () => inRollup("claim_refund for bob through the door", await refund(), outsider));
    check("the door refuses bob's refund: his 640 are held", doorRefund.includes("403"), doorRefund);
    const doorSettle = await attempt(async () => inRollup("settle through the door", await settle(), outsider));
    check("the door refuses settle: the block and carol's lock are held", doorSettle.includes("403"), doorSettle);
    const ownRefund = await attempt(async () => send(o, er, "ER claim_refund on the rollup's own port", await refund(), outsider));
    check("on the rollup's own port the program takes bob's refund", ownRefund === "accepted", ownRefund);
    const ownSettle = await attempt(async () => send(o, er, "ER settle on the rollup's own port", await settle(), outsider));
    check("on the rollup's own port the program takes settle", ownSettle === "accepted", ownSettle);
    const failed = results.filter((x) => !x.pass);
    console.log(`\n${results.length - failed.length} of ${results.length} checks passed`);
    process.exit(failed.length ? 1 : 0);
  }
}

// --- 8b. the winner-to-be takes everything out of the rollup ---------------------------------
// Settle used to pay the winner at these accounts in the rollup, where they
// are read-only once undelegated: it failed for everyone, holding the block
// and every lock. Now the winner is paid on mainnet (section 11).
const [carolDollars, carolTokens] = await Promise.all([eataPda(carol.address, U), eataPda(carol.address, T)]);
for (const [what, mint] of [["her token account", T], ["her dollars", U]]) {
  await inRollup(`carol takes ${what} out of the rollup after bidding`, [await undelegateEphemeralAta({ owner: carol.address, mint })], carol);
}
if (o.send) {
  const out = await until(async () => (await owner(l1, carolDollars)) === EPHEMERAL_SPL_PROGRAM_ID && (await owner(l1, carolTokens)) === EPHEMERAL_SPL_PROGRAM_ID && u64((await accountBytes(l1, carolDollars)).data, 64) === 1_000n * USD - LOCK);
  check("carol's eatas are back on L1: 360 dollars, no tokens", out);
}

// --- 9. clearing: the crank, or anyone by hand -----------------------------------------------------
const listingState = async (rpc) => decoded(rpc, p.listing, broker.decodeListing);
if (o.send) {
  let cleared = null;
  if (crank) {
    // Watched from the deadline, every 250 ms, to time the crank.
    while (Date.now() < Number(deadline) * 1000) await wait(50);
    cleared = await until(async () => (await listingState(er))?.status === broker.ListingStatus.Cleared, 20_000);
    check("the Hydra crank cleared the auction at the deadline", cleared, "if not, clear is sent by hand below");
    if (cleared) measure("the crank's clear", `seen ${(Date.now() / 1000 - Number(deadline)).toFixed(2)} s after the deadline ${new Date(Number(deadline) * 1000).toISOString()} (scheduled for 1 s after it)`);
  }
  while (now() <= deadline + 1n) await wait(1000);
  if (!cleared) await inRollup("clear, by an outsider (it takes no signer)", [await P(broker.clear, { mandate, listing: p.listing, nonce: auctionNonce })], outsider);
  const l = await listingState(er);
  check("carol won 400 at 1.20", l?.status === broker.ListingStatus.Cleared && l?.winner === carol.address && l?.clearPx === 1_200_000n && l?.clearQty === BLOCK);
  check("the reserve is gone from the sealed bids", (await decoded(er, bids, broker.decodeBids))?.reservePx === 0n);
} else {
  await inRollup("clear", [await P(broker.clear, { mandate, listing: p.listing, nonce: auctionNonce })], outsider);
}

// --- 10. settlement in the rollup, the listing back on L1 ---------------------------------------------
const payerBeforeSettle = o.send ? await lamportsOf(er, payer) : 0n;
const settledAt = Date.now();
const settled = await inRollup("settle, by an outsider, the winner out of the rollup", [await P(broker.settlePrivate, { mandate, listing: p.listing, winner: carol.address, mint: T, usdcMint: U, validator, nonce: auctionNonce, custodyNonce })], outsider);
await inRollup("claim_refund for bob, by an outsider (paid to bob)", [await P(broker.claimRefundPrivate, { listing: p.listing, bidder: bob.address, usdcMint: U, nonce: auctionNonce, custodyNonce })], outsider);
if (o.send) {
  check("in the rollup bob has every dollar back", (await balance(er, await ataPda(bob.address, U))) === 1_000n * USD);
  const back = await until(async () => (await owner(l1, p.listing)) === program && (await listingState(l1))?.status === broker.ListingStatus.Settled);
  check("the listing is back on L1, settled (commit and undelegate)", back);
  measure("settle to the listing back on L1", since(settledAt));
  measure("settle, compute units (one transfer, two undelegations, the commit)", await unitsOf(settled));
  const eatas = await until(async () => (await owner(l1, p.proceedsEata)) === EPHEMERAL_SPL_PROGRAM_ID && (await accountBytes(l1, p.proceedsEata)).data.length === 80 && u64((await accountBytes(l1, p.proceedsEata)).data, 64) === LOCK);
  check("the proceeds' eata holds carol's whole lock, 640 dollars, on L1 (assumption 2)", eatas);
  const blockHome = await until(async () => (await owner(l1, p.blockEata)) === EPHEMERAL_SPL_PROGRAM_ID && u64((await accountBytes(l1, p.blockEata)).data, 64) === BLOCK);
  check("the block's eata holds the block on L1: nothing was paid to carol in the rollup", blockHome);
  measure("settle to both eatas back on L1", since(settledAt));
  // (b) Could an action on the listing's commit withdraw the eatas as they
  // land? Only if they land in the same Solana transaction.
  const settledOnL1 = await landedIn([["listing", p.listing], ["block eata", p.blockEata], ["proceeds eata", p.proceedsEata]]);
  measure("settle's undelegations on Solana", settledOnL1.line);
  eatasLanded = { slot: settledOnL1.slot, at: Date.now() };
  measure("settle's commit and undelegate of the listing, from the program's payer", `${payerBeforeSettle - (await lamportsOf(er, payer))} lamports in the rollup (the custodian's two undelegations are sponsored)`);
}

// --- 11. the withdrawal by hand, then its replay ------------------------------------------------------
const withdraw = async () => P(broker.withdrawListingPrivate, { mandate, listing: p.listing, mint: T, usdcMint: U, agent: agent.address, winner: carol.address, custodyNonce });
/** A release form, sent until the rollup takes it or for 20 s (it may need a moment to see a delegation): what it answered. */
async function release(label, build) {
  const first = Date.now();
  for (;;) {
    const outcome = await inRollup(label, [await build()], outsider).then(
      () => "accepted",
      (error) => `refused: ${[String(error.message).split("\n")[0], ...(error.logs ?? []).filter((line) => /ERR|failed/.test(line))].join(" | ").slice(0, 400)}`,
    );
    if (outcome === "accepted" || !o.send || Date.now() - first > 20_000) return `${outcome} (${since(first)} after the first try)`;
    await wait(2_000);
  }
}
/** The rollup shows a delegated eata's balance at its owner's associated token account: what it holds there. */
const heldAt = async (account) => `owner ${await owner(er, account)}, ${await balance(er, account)} atoms`;
if (strand) {
  await onL1("a stranger delegates the custodian's proceeds eata, home with carol's lock, back to the rollup", [await delegateEphemeralAta({ payer: outsider.address, owner: p.seller, mint: U, validator })], outsider);
  if (o.send) {
    check("the proceeds' eata is delegated again on L1", (await owner(l1, p.proceedsEata)) === DELEGATION_PROGRAM_ID);
    await refused("withdraw_listing waits for it: refused while the eata is delegated", async () => onL1("withdraw_listing with the eata delegated", [await withdraw()], outsider), 0x6b01);
    measure("the custodian's proceeds token account in the rollup, after the stranger's delegation", await heldAt(p.proceeds));
  }
  const answer = await release("settle's release form: the proceeds' eata sent home again", () => P(broker.settlePrivate, { mandate, listing: p.listing, winner: carol.address, mint: T, usdcMint: U, validator, nonce: auctionNonce, custodyNonce, release: 2 }));
  measure("settle's release form, for the eata the stranger delegated again", answer);
  if (o.send && !check("the proceeds' eata is home again with carol's lock", answer.startsWith("accepted") && (await until(async () => (await owner(l1, p.proceedsEata)) === EPHEMERAL_SPL_PROGRAM_ID && u64((await accountBytes(l1, p.proceedsEata)).data, 64) === LOCK)))) {
    measure("the custodian's proceeds token account in the rollup, at the end", await heldAt(p.proceeds));
    console.log("\nThe proceeds' eata stays delegated, so withdraw_listing waits for it and the mandate stays live: the run ends here.");
    finish();
  }
  eatasLanded = null;
}
const withdrawn = await onL1("withdraw_listing, by hand (no action carries it on this path)", [await withdraw()], outsider);
if (o.send && eatasLanded) {
  const at = await l1.getSignatureStatuses([withdrawn.signature]).send();
  measure("the window: the custodian's eatas undelegated on Solana, holding the block and the lock, until withdraw_listing emptied them", `${Number(at.value[0]?.slot ?? 0) - eatasLanded.slot} slots; ${since(eatasLanded.at)} from this script seeing them back to the withdrawal confirmed`);
}
const settledState = async () => (o.send ? decoded(l1, mandate, broker.decodeMandate) : null);
if (o.send) {
  const m = await settledState();
  check("the mandate counts the auction: 400 sold for 480", m?.qtySold === BLOCK && m?.proceeds === 480n * USD && m?.status === broker.MandateStatus.Working);
  check("the vaults hold 600 tokens and 480 dollars on L1 (assumptions 2 and 3)", (await balance(l1, vaultT)) === 600n * TOKEN && (await balance(l1, vaultU)) === 480n * USD);
  check("carol is paid on L1: 400 tokens and her 160 dollars of change", (await balance(l1, await ataPda(carol.address, T))) === BLOCK && (await balance(l1, await ataPda(carol.address, U))) === LOCK - 480n * USD);
  check("the listing records the delivery and its two token accounts are closed", (await decoded(l1, p.listing, broker.decodeListing))?.delivered === 1 && (await accountBytes(l1, p.blockT)) === null && (await accountBytes(l1, p.proceeds)) === null);
  check("the custodian's two eatas are closed on L1, their rent back to the agent", (await accountBytes(l1, p.blockEata)) === null && (await accountBytes(l1, p.proceedsEata)) === null);
}
await onL1("withdraw_listing again: a replay", [await withdraw()], outsider);
if (o.send) {
  const m = await settledState();
  check("the replay changed nothing", m?.qtySold === BLOCK && m?.proceeds === 480n * USD && (await balance(l1, vaultU)) === 480n * USD && (await balance(l1, await ataPda(carol.address, T))) === BLOCK);
}

// --- 12. the book: out of the rollup, then closed ---------------------------------------------------------
const sink = vaultU;
const payerBeforeClose = o.send ? await lamportsOf(er, payer) : 0n;
const closedAt = Date.now();
const closeInRollup = async () => [await P(broker.closeBookPrivate, { mandate, listing: p.listing, usdcMint: U, sink, agent: agent.address, validator, custodyNonce })];
const released = await inRollup("close_book in the rollup: the book and its escrow go back", await closeInRollup(), outsider);
if (o.send) {
  // Round 4's review: the first call sets `released` before its commit
  // lands, so a later call cannot schedule the commit again. What a second
  // call does while the first's commit is under way:
  const again = await send(o, er, "ER close_book in the rollup again, straight after", await closeInRollup(), outsider, [], () => {}).then(() => "accepted", (error) => `refused: ${String(error.message).split("\n")[0].slice(0, 160)} | ${(error.logs ?? []).filter((line) => /failed|Error|error/.test(line)).join(" | ").slice(0, 300)}`);
  measure("a second close_book in the rollup, sent as soon as the first was confirmed there", again);
  check("the book is back on L1", await until(async () => (await owner(l1, p.book)) === program && (await owner(l1, p.escrowEata)) === EPHEMERAL_SPL_PROGRAM_ID));
  measure("close_book to the book and the escrow's eata back on L1", `${since(closedAt)}; ${payerBeforeClose - (await lamportsOf(er, payer))} lamports from the program's payer; ${await unitsOf(released)} compute units`);
  measure("close_book's undelegations on Solana", (await landedIn([["book", p.book], ["escrow eata", p.escrowEata]])).line);
  const retried = await send(o, er, "ER close_book's retry form, the book home", [await P(broker.closeBookPrivate, { mandate, listing: p.listing, usdcMint: U, sink, agent: agent.address, validator, custodyNonce, retry: true })], outsider, [], () => {}).then(() => "accepted", (error) => `refused: ${String(error.message).split("\n")[0].slice(0, 160)}`);
  measure("close_book's retry form once the book is home", retried);
}
if (strand) {
  await onL1("a stranger delegates the escrow's eata, home and empty, back to the rollup", [await delegateEphemeralAta({ payer: outsider.address, owner: p.keeper, mint: U, validator })], outsider);
  if (o.send) {
    await refused("close_book on L1 waits for it: refused while the escrow's eata is delegated", async () => onL1("close_book on L1 with the eata delegated", [await P(broker.closeBookPrivate, { mandate, listing: p.listing, usdcMint: U, sink, agent: agent.address, custodyNonce })], outsider), 0x6b01);
    measure("the book custodian's escrow token account in the rollup, after the stranger's delegation", await heldAt(p.escrow));
  }
  const answer = await release("close_book's release form: the escrow's eata sent home again", () => P(broker.closeBookPrivate, { mandate, listing: p.listing, usdcMint: U, sink, agent: agent.address, validator, custodyNonce, release: true }));
  measure("close_book's release form, for the eata the stranger delegated again", answer);
  if (o.send && !check("the escrow's eata is home again", answer.startsWith("accepted") && (await until(async () => (await owner(l1, p.escrowEata)) === EPHEMERAL_SPL_PROGRAM_ID)))) {
    console.log("\nThe escrow's eata stays delegated, so close_book on L1 waits for it: the run ends here.");
    finish();
  }
}
await onL1("close_book on L1", [await P(broker.closeBookPrivate, { mandate, listing: p.listing, usdcMint: U, sink, agent: agent.address, custodyNonce })], outsider);
if (o.send) {
  check("the escrow's eata is closed on L1 too", (await accountBytes(l1, p.escrowEata)) === null);
  measure("the agent's net cost on L1 for the listing, once withdrawn and its book closed", `${agentAtStart - (await agentNow())} lamports (the listing's record, the delegation program's fees, two transaction fees)`);
  const end = await ledger();
  measure("from before delegate_listing to the book closed, lamports moved", [...end].filter(([name, value]) => value !== ledgerBefore.get(name)).map(([name, value]) => `${name} ${value - ledgerBefore.get(name)}`).join("; "));
}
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
// (a) Only an eata's owner may undelegate it: the token program derives the eata from the signer.
if (o.send) {
  const ix = await undelegateEphemeralAta({ owner: bob.address, mint: U });
  const forged = { ...ix, accounts: [rs(outsider.address), ...ix.accounts.slice(1)] };
  const error = await inRollup("bob's dollars undelegated by the outsider", [forged], outsider).then(() => null, (e) => String(e.message));
  check("an undelegation signed by anyone but the eata's owner is refused", /InvalidSeeds/.test(error ?? ""), error ? error.split("\n")[0] : "it was accepted");
}
await inRollup("bob's dollars: back to L1", [await undelegateEphemeralAta({ owner: bob.address, mint: U })], bob);
if (o.send) {
  const sent = Date.now();
  const eata = await eataPda(bob.address, U);
  await until(async () => (await owner(l1, eata)) === EPHEMERAL_SPL_PROGRAM_ID && u64((await accountBytes(l1, eata)).data, 64) === 1_000n * USD);
  measure("bob's dollars: undelegation to the eata on L1 holding them", since(sent));
  // Round 4's review: settle's retry undelegates the custodian's eatas
  // again. What the rollup does with an undelegation of an eata already
  // back on L1 (its owner signing, on the rollup's own port for the logs):
  const again = await send(o, er, "ER bob's dollars undelegated again, once back on L1", [await undelegateEphemeralAta({ owner: bob.address, mint: U })], bob, [], () => {}).then(() => "accepted", (error) => `refused: ${String(error.message).split("\n")[0].slice(0, 160)} | ${(error.logs ?? []).filter((line) => /failed|Error|error/.test(line)).join(" | ").slice(0, 300)}`);
  measure("an UndelegateEphemeralAta of an eata already back on L1", again);
}
// Carol's eatas came back in section 8b: only her unlocked dollars are left to withdraw.
for (const [who, b, amount] of [["bob's dollars", bob, 1_000n * USD], ["carol's unlocked dollars", carol, 1_000n * USD - LOCK]]) {
  await onL1(`${who}: withdrawn to the wallet`, [await withdrawSplTokens({ owner: b.address, mint: U, amount })], b);
}
// Their emptied eatas closed, the rent back to each owner: CloseEphemeralAta
// with the owner first and signing (rollup-kit-web's builder).
const eatasOf = [[bob, U], [carol, U], [carol, T]];
await onL1("bob and carol close their three empty eatas", await Promise.all(eatasOf.map(([b, mint]) => closeEphemeralAta({ owner: b.address, mint, recipient: b.address }))), carol, [bob]);
if (o.send) {
  const left = await Promise.all(eatasOf.map(async ([b, mint]) => accountBytes(l1, await eataPda(b.address, mint))));
  check("the bidders' emptied eatas are closed", left.every((account) => account === null));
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
  finish();
}
