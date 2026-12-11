/**
 * The program's instructions in ephemeral custody: a `per` build in rollup
 * mode, the private rollup. The block and the proceeds are the associated
 * token accounts of the listing's custodian, the escrow the book's
 * custodian's (`custodianPda`), backed by eatas of the ephemeral token
 * program (rollup-kit-web's `espl` builders). The custodians are never created or delegated: the
 * token program lets only an eata's owner undelegate it, and an owner the
 * rollup holds as delegated could not (seen on the local rollup). Each
 * builder is checked byte for byte against an instruction the program
 * accepted in `runtime_sealed.rs` (`fixtures/private.json`), and
 * `scripts/local-e2e.mjs` runs them on a local private rollup.
 *
 * `clear` and the reference board are the same as in SPL custody: use
 * `clear`, `initRef` and `postRef` from `instructions.ts`.
 */
import { address, type Address, type Instruction } from "@solana/kit";
import {
  ATA_PROGRAM_ID,
  Data,
  EPHEMERAL_SPL_PROGRAM_ID,
  MAGIC_PROGRAM_ID,
  MAGIC_VAULT_ID,
  SYSTEM_PROGRAM_ID,
  TOKEN_PROGRAM_ID,
  addressBytes,
  HYDRA_EPHEMERAL_PROGRAM_ID,
  ataPda,
  commitTail,
  crankPda,
  crankSeed,
  delegationPdas,
  delegationTail,
  eataPda,
  globalVaultPda,
  globalVaultTokenPda,
  instruction,
  pda,
  r,
  rs,
  w,
  ws,
  type Int,
} from "rollup-kit-web";
import { Opcode, RELEASE, RETRY } from "./constants.ts";
import type { ListBlock } from "./instructions.ts";
import { bidsPda, bookPda, configPda, listingPda, nonceBytes, payerPda, refPda, vaultPda, type Nonce } from "./pda.ts";

export const PERMISSION_PROGRAM_ID = address("ACLseoPoyC3cBqoUtkbjZ4aDrkurZW86v19pXz2XQnp1");

/** Who owns a private listing's token accounts: `["custody", listing, nonce]` (block, proceeds) or `["custody", book, nonce]` (escrow), the nonce from `list_block` (`decodeListing(..).custodyNonce`). */
export const custodianPda = (program: Address, of: Address, nonce: Nonce) => pda(program, ["custody", addressBytes(of), nonceBytes(nonce)]);

/** The ephemeral permission that seals `account`. */
export const permissionPda = (account: Address) => pda(PERMISSION_PROGRAM_ID, ["permission:", addressBytes(account)]);
/** The crank `open_auction` schedules for a listing: the kit's `crankPda` of the program's payer and the listing's address ending with the auction's nonce (`decodeBook(..).nonce`). */
export const clearCrankPda = async (program: Address, listing: Address, nonce: Nonce) => crankPda(await payerPda(program), crankSeed(addressBytes(listing), nonceBytes(nonce)));

/** Every account of one listing in ephemeral custody. */
export async function privateAccounts(program: Address, mandate: Address, n: number, mint: Address, usdcMint: Address, custodyNonce: Nonce) {
  const listing = await listingPda(program, mandate, n);
  const book = await bookPda(program, listing);
  const [seller, keeper] = await Promise.all([custodianPda(program, listing, custodyNonce), custodianPda(program, book, custodyNonce)]);
  const [blockT, proceeds, escrow, blockEata, proceedsEata, escrowEata] = await Promise.all([
    ataPda(seller, mint),
    ataPda(seller, usdcMint),
    ataPda(keeper, usdcMint),
    eataPda(seller, mint),
    eataPda(seller, usdcMint),
    eataPda(keeper, usdcMint),
  ]);
  return { listing, book, seller, keeper, blockT, proceeds, escrow, blockEata, proceedsEata, escrowEata };
}

/** 5 `list_block` in ephemeral custody (mainnet; the agent): opens the three associated accounts and their eata accounts. The block stays in the vault until `delegateListingPrivate`. */
export async function listBlockPrivate(program: Address, a: ListBlock): Promise<Instruction> {
  const [config, vaultT, p] = await Promise.all([configPda(program), vaultPda(program, a.mandate, a.mint), privateAccounts(program, a.mandate, a.n, a.mint, a.usdcMint, a.nonce)]);
  return instruction(program, new Data(Opcode.LIST_BLOCK).u64(a.blockQty).i64(a.deadline).u64(a.bidLock ?? 0).raw(nonceBytes(a.nonce)), [
    ws(a.agent),
    r(config),
    w(a.mandate),
    w(p.listing),
    w(p.book),
    w(vaultT),
    w(p.blockT),
    w(p.proceeds),
    w(p.escrow),
    r(a.mint),
    r(a.usdcMint),
    r(TOKEN_PROGRAM_ID),
    r(SYSTEM_PROGRAM_ID),
    r(p.seller),
    r(p.keeper),
    r(EPHEMERAL_SPL_PROGRAM_ID),
    r(ATA_PROGRAM_ID),
    w(p.blockEata),
    w(p.proceedsEata),
    w(p.escrowEata),
  ]);
}

export interface DelegatePrivate {
  agent: Address;
  mandate: Address;
  n: number;
  mint: Address;
  usdcMint: Address;
  /** The listing's `custodyNonce`. */
  custodyNonce: Nonce;
}

/**
 * 6 `delegate_listing` in ephemeral custody (mainnet; the agent): deposits the
 * block from the mandate's vault into the listing custodian's eata, then the
 * three eata accounts, the listing and the book go to the rollup, all in this
 * one instruction (no eata is left on Solana with a balance a stranger could
 * delegate elsewhere).
 */
export async function delegateListingPrivate(program: Address, a: DelegatePrivate): Promise<Instruction> {
  const [config, p, vaultT, vault, vaultToken] = await Promise.all([
    configPda(program),
    privateAccounts(program, a.mandate, a.n, a.mint, a.usdcMint, a.custodyNonce),
    vaultPda(program, a.mandate, a.mint),
    globalVaultPda(a.mint),
    globalVaultTokenPda(a.mint),
  ]);
  const eatas = [];
  for (const eata of [p.blockEata, p.proceedsEata, p.escrowEata]) {
    const { buffer, record, metadata } = await delegationPdas(eata, EPHEMERAL_SPL_PROGRAM_ID);
    eatas.push(w(eata), w(buffer), w(record), w(metadata));
  }
  return instruction(program, new Data(Opcode.DELEGATE_LISTING), [
    ws(a.agent),
    r(config),
    r(a.mandate),
    w(p.listing),
    w(p.book),
    r(SYSTEM_PROGRAM_ID),
    r(EPHEMERAL_SPL_PROGRAM_ID),
    w(vaultT),
    r(a.mint),
    r(vault),
    w(vaultToken),
    r(TOKEN_PROGRAM_ID),
    ...eatas,
    ...(await delegationTail(p.listing, program)),
    ...(await delegationTail(p.book, program)),
  ]);
}

/**
 * 9 `open_auction` in the private rollup (the agent): makes the listing's
 * sealed bids (`bidsPda`) and seals them, then sets the reserve there. With
 * `crank` it also schedules `clear` at the deadline on Hydra; without,
 * `clear` is sent by hand (it takes no signer). `nonce` is fresh
 * (rollup-kit-web's `newNonce`; `withFreshNonce` retries while the program
 * answers `AddressTaken`) and the book keeps it.
 */
export async function openAuctionPrivate(program: Address, a: { agent: Address; mandate: Address; listing: Address; index: number; crank: boolean; refNonce: Nonce; nonce: Nonce }): Promise<Instruction> {
  const [config, book, board, payer] = await Promise.all([configPda(program), bookPda(program, a.listing), refPda(program, a.refNonce), payerPda(program)]);
  const bids = await bidsPda(program, book, a.nonce);
  const accounts = [rs(a.agent), r(config), r(a.mandate), r(a.listing), w(book), r(board), w(payer), w(bids), w(await permissionPda(bids)), w(MAGIC_VAULT_ID), r(MAGIC_PROGRAM_ID), r(PERMISSION_PROGRAM_ID)];
  if (a.crank) accounts.push(w(await clearCrankPda(program, a.listing, a.nonce)), r(HYDRA_EPHEMERAL_PROGRAM_ID));
  return instruction(program, new Data(Opcode.OPEN_AUCTION).u8(a.index).raw(nonceBytes(a.nonce)), accounts);
}

/** 10 `place_bid` into the sealed bids at the book's `nonce` (the bidder, in the rollup): locks the listing's `bidLock`, which the bid may cost no more than, from the bidder's associated USDC account. */
export async function placeBidPrivate(program: Address, a: { bidder: Address; listing: Address; usdcMint: Address; px: Int; qty: Int; nonce: Nonce; custodyNonce: Nonce }): Promise<Instruction> {
  const book = await bookPda(program, a.listing);
  const [config, source, escrow, bids] = await Promise.all([configPda(program), ataPda(a.bidder, a.usdcMint), custodianPda(program, book, a.custodyNonce).then((keeper) => ataPda(keeper, a.usdcMint)), bidsPda(program, book, a.nonce)]);
  return instruction(program, new Data(Opcode.PLACE_BID).u64(a.px).u64(a.qty), [rs(a.bidder), r(config), r(a.listing), w(book), w(source), w(escrow), r(TOKEN_PROGRAM_ID), w(bids)]);
}

/**
 * 12 `settle` in the private rollup (anyone): the winner's whole lock moves to
 * the proceeds, then the block's and the proceeds' eata accounts and the
 * listing go back to mainnet. Nothing is paid to the winner in the rollup, so
 * its two token accounts are named read-only: a winner that took them out of
 * the rollup after bidding cannot hold this up. No action follows: send
 * `withdrawListingPrivate` on mainnet once they are back; it pays the winner.
 *
 * Sent again a minute later while the listing is still in the rollup, it
 * schedules only the listing's commit. With `release` (1: the block's eata,
 * 2: the proceeds', 3: both) it is the release form: those eatas of a settled
 * listing are sent back again, for an undelegation that did not land; it reads
 * the listing only, so every account but those token accounts goes read-only.
 */
export async function settlePrivate(program: Address, a: { mandate: Address; listing: Address; winner: Address; mint: Address; usdcMint: Address; validator: Address; nonce: Nonce; custodyNonce: Nonce; release?: number }): Promise<Instruction> {
  const book = await bookPda(program, a.listing);
  const bids = await bidsPda(program, book, a.nonce);
  const [seller, keeper] = await Promise.all([custodianPda(program, a.listing, a.custodyNonce), custodianPda(program, book, a.custodyNonce)]);
  const [config, payer, blockT, proceeds, escrow, winnerT, winnerUsdc, blockEata, proceedsEata, tail] = await Promise.all([
    configPda(program),
    payerPda(program),
    ataPda(seller, a.mint),
    ataPda(seller, a.usdcMint),
    ataPda(keeper, a.usdcMint),
    ataPda(a.winner, a.mint),
    ataPda(a.winner, a.usdcMint),
    eataPda(seller, a.mint),
    eataPda(seller, a.usdcMint),
    commitTail(a.validator),
  ]);
  const mask = a.release ?? 0;
  const own = mask ? r : w;
  const data = mask ? new Data(Opcode.SETTLE).u8(RELEASE).u8(mask) : new Data(Opcode.SETTLE);
  return instruction(program, data, [
    r(config),
    own(payer),
    r(a.mandate),
    own(a.listing),
    own(book),
    (!mask || mask & 1 ? w : r)(blockT),
    (!mask || mask & 2 ? w : r)(proceeds),
    own(escrow),
    r(winnerT),
    r(winnerUsdc),
    r(TOKEN_PROGRAM_ID),
    r(seller),
    r(keeper),
    own(bids),
    r(EPHEMERAL_SPL_PROGRAM_ID),
    r(blockEata),
    r(proceedsEata),
    ...tail,
  ]);
}

/** 13 `claim_refund` in the private rollup (anyone; paid to the bidder's associated USDC account, signed by the book's custodian), from the sealed bids at the book's `nonce`. */
export async function claimRefundPrivate(program: Address, a: { listing: Address; bidder: Address; usdcMint: Address; nonce: Nonce; custodyNonce: Nonce }): Promise<Instruction> {
  const book = await bookPda(program, a.listing);
  const keeper = await custodianPda(program, book, a.custodyNonce);
  const [escrow, destination, bids] = await Promise.all([ataPda(keeper, a.usdcMint), ataPda(a.bidder, a.usdcMint), bidsPda(program, book, a.nonce)]);
  return instruction(program, new Data(Opcode.CLAIM_REFUND).key(a.bidder), [w(book), w(escrow), w(destination), r(TOKEN_PROGRAM_ID), r(keeper), w(bids)]);
}

/**
 * 14 `withdraw_listing` in ephemeral custody (mainnet; anyone): withdraws the
 * eata balances, returns the unsold tokens and the price to the vaults, and
 * pays the `winner` of a sold listing its tokens and the rest of its lock at
 * its associated token accounts. If either of those is not open, the winner's
 * part waits in the listing's accounts and a later call pays it (anyone may
 * open them first: the associated token program takes any payer). Does
 * nothing once everything is paid. Leave `winner` out for an unsold listing.
 */
export async function withdrawListingPrivate(program: Address, a: { mandate: Address; listing: Address; mint: Address; usdcMint: Address; agent: Address; winner?: Address | null; custodyNonce: Nonce }): Promise<Instruction> {
  const seller = await custodianPda(program, a.listing, a.custodyNonce);
  const [vaultT, vaultUsdc, blockT, proceeds, blockEata, proceedsEata, vault, vaultToken, usdcVault, usdcVaultToken] = await Promise.all([
    vaultPda(program, a.mandate, a.mint),
    vaultPda(program, a.mandate, a.usdcMint),
    ataPda(seller, a.mint),
    ataPda(seller, a.usdcMint),
    eataPda(seller, a.mint),
    eataPda(seller, a.usdcMint),
    globalVaultPda(a.mint),
    globalVaultTokenPda(a.mint),
    globalVaultPda(a.usdcMint),
    globalVaultTokenPda(a.usdcMint),
  ]);
  return instruction(program, new Data(Opcode.WITHDRAW_LISTING), [
    w(a.mandate),
    w(a.listing),
    w(vaultT),
    w(vaultUsdc),
    w(blockT),
    w(proceeds),
    w(a.agent),
    r(TOKEN_PROGRAM_ID),
    r(seller),
    r(EPHEMERAL_SPL_PROGRAM_ID),
    r(a.mint),
    r(a.usdcMint),
    w(blockEata),
    r(vault),
    w(vaultToken),
    w(proceedsEata),
    r(usdcVault),
    w(usdcVaultToken),
    ...(a.winner ? [w(await ataPda(a.winner, a.mint)), w(await ataPda(a.winner, a.usdcMint))] : []),
  ]);
}

/**
 * 16 `close_book` in ephemeral custody (anyone). With `validator`: the first
 * call, in the rollup, which sends the escrow's eata and the book back.
 * Without: the second, on mainnet, which empties the escrow's eata into the
 * escrow (only what a stranger sent it), sweeps the escrow to the sink and
 * closes the eata, the escrow and the book, their rent to the agent.
 *
 * In the rollup, `retry`: the book's commit scheduled again, a minute after the
 * last, when it did not land; `release`: the escrow's eata sent back again,
 * once the book is released, when its own undelegation did not land.
 *
 * In the rollup the sink and the agent are not used and go read-only: the
 * local rollup refused the call with the sink, a mainnet account it does
 * not hold, writable ("Immutable account ... has been modified").
 */
export async function closeBookPrivate(program: Address, a: { mandate: Address; listing: Address; usdcMint: Address; sink: Address; agent: Address; validator?: Address | null; custodyNonce: Nonce; retry?: boolean; release?: boolean }): Promise<Instruction> {
  const book = await bookPda(program, a.listing);
  const keeper = await custodianPda(program, book, a.custodyNonce);
  const [config, payer, escrow] = await Promise.all([configPda(program), payerPda(program), ataPda(keeper, a.usdcMint)]);
  const mainnet = a.validator ? r : w;
  // The release form reads the book only: everything but the escrow and the commit tail is read-only.
  const own = a.release ? r : w;
  const accounts = [r(config), own(payer), r(a.mandate), r(a.listing), own(book), w(escrow), mainnet(a.sink), mainnet(a.agent), r(TOKEN_PROGRAM_ID), r(keeper)];
  if (a.validator) accounts.push(r(EPHEMERAL_SPL_PROGRAM_ID), r(await eataPda(keeper, a.usdcMint)), ...(await commitTail(a.validator)));
  else accounts.push(r(EPHEMERAL_SPL_PROGRAM_ID), r(a.usdcMint), w(await eataPda(keeper, a.usdcMint)), r(await globalVaultPda(a.usdcMint)), w(await globalVaultTokenPda(a.usdcMint)));
  const data = a.release ? new Data(Opcode.CLOSE_BOOK).u8(RELEASE) : a.retry ? new Data(Opcode.CLOSE_BOOK).u8(RETRY) : new Data(Opcode.CLOSE_BOOK);
  return instruction(program, data, accounts);
}

