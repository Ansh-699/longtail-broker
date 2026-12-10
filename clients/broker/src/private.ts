/**
 * The program's instructions in ephemeral custody: a `per` build in rollup
 * mode, the private rollup. The block, the proceeds and the escrow are the
 * canonical associated token accounts of the listing and the book, backed
 * by eata accounts of the ephemeral token program (`espl.ts`). Each builder
 * is checked byte for byte against an instruction the program accepted in
 * `runtime_sealed.rs` (`fixtures/private.json`); none has run on a rollup.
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
  ataPda,
  commitTail,
  delegationPdas,
  delegationTail,
  instruction,
  pda,
  r,
  rs,
  w,
  ws,
  type Int,
} from "rollup-kit-web";
import { Opcode } from "./constants.ts";
import { eataPda, globalVaultPda, globalVaultTokenPda } from "./espl.ts";
import type { ListBlock } from "./instructions.ts";
import { bookPda, configPda, listingPda, payerPda, refPda, vaultPda } from "./pda.ts";

export const PERMISSION_PROGRAM_ID = address("ACLseoPoyC3cBqoUtkbjZ4aDrkurZW86v19pXz2XQnp1");
/** Hydra's ephemeral program, which runs scheduled instructions in the rollup. */
export const HYDRA_EPHEMERAL_PROGRAM_ID = address("eHyd5BU8QffvHi4GnXwxrK4WpS7pM2x9UGKHBWii7mf");

/** The ephemeral permission that seals `account`. */
export const permissionPda = (account: Address) => pda(PERMISSION_PROGRAM_ID, ["permission:", addressBytes(account)]);
/** The crank `open_auction` schedules for a listing: `["crank", payer, listing]` under Hydra. */
export const crankPda = async (program: Address, listing: Address) => pda(HYDRA_EPHEMERAL_PROGRAM_ID, ["crank", addressBytes(await payerPda(program)), addressBytes(listing)]);

/** Every account of one listing in ephemeral custody. */
export async function privateAccounts(program: Address, mandate: Address, n: number, mint: Address, usdcMint: Address) {
  const listing = await listingPda(program, mandate, n);
  const book = await bookPda(program, listing);
  const [blockT, proceeds, escrow, blockEata, proceedsEata, escrowEata] = await Promise.all([
    ataPda(listing, mint),
    ataPda(listing, usdcMint),
    ataPda(book, usdcMint),
    eataPda(listing, mint),
    eataPda(listing, usdcMint),
    eataPda(book, usdcMint),
  ]);
  return { listing, book, blockT, proceeds, escrow, blockEata, proceedsEata, escrowEata };
}

/** 5 `list_block` in ephemeral custody (mainnet; the agent): opens the three associated accounts and their eata accounts, and deposits the block. */
export async function listBlockPrivate(program: Address, a: ListBlock): Promise<Instruction> {
  const [config, vaultT, p, vault, vaultToken] = await Promise.all([
    configPda(program),
    vaultPda(program, a.mandate, a.mint),
    privateAccounts(program, a.mandate, a.n, a.mint, a.usdcMint),
    globalVaultPda(a.mint),
    globalVaultTokenPda(a.mint),
  ]);
  return instruction(program, new Data(Opcode.LIST_BLOCK).u64(a.blockQty).i64(a.deadline), [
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
    r(EPHEMERAL_SPL_PROGRAM_ID),
    r(ATA_PROGRAM_ID),
    w(p.blockEata),
    w(p.proceedsEata),
    w(p.escrowEata),
    r(vault),
    w(vaultToken),
  ]);
}

export interface DelegatePrivate {
  agent: Address;
  mandate: Address;
  n: number;
  mint: Address;
  usdcMint: Address;
}

/** 6 `delegate_listing` in ephemeral custody (mainnet; the agent): the three eata accounts, the listing and the book go to the rollup. */
export async function delegateListingPrivate(program: Address, a: DelegatePrivate): Promise<Instruction> {
  const [config, p] = await Promise.all([configPda(program), privateAccounts(program, a.mandate, a.n, a.mint, a.usdcMint)]);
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
    ...eatas,
    ...(await delegationTail(p.listing, program)),
    ...(await delegationTail(p.book, program)),
  ]);
}

/**
 * 9 `open_auction` in the private rollup (the agent): seals the book, then
 * sets the reserve. With `crank` it also schedules `clear` at the deadline on
 * Hydra; without, `clear` is sent by hand (it takes no signer).
 */
export async function openAuctionPrivate(program: Address, a: { agent: Address; mandate: Address; listing: Address; index: number; crank: boolean }): Promise<Instruction> {
  const [config, book, board, payer] = await Promise.all([configPda(program), bookPda(program, a.listing), refPda(program), payerPda(program)]);
  const accounts = [rs(a.agent), r(config), r(a.mandate), r(a.listing), w(book), r(board), w(payer), w(await permissionPda(book)), w(MAGIC_VAULT_ID), r(MAGIC_PROGRAM_ID), r(PERMISSION_PROGRAM_ID)];
  if (a.crank) accounts.push(w(await crankPda(program, a.listing)), r(HYDRA_EPHEMERAL_PROGRAM_ID));
  return instruction(program, new Data(Opcode.OPEN_AUCTION).u8(a.index), accounts);
}

/** 10 `place_bid` on a sealed book (the bidder, in the rollup): locks `cost(qty, px)` from the bidder's associated USDC account. */
export async function placeBidPrivate(program: Address, a: { bidder: Address; listing: Address; usdcMint: Address; px: Int; qty: Int }): Promise<Instruction> {
  const book = await bookPda(program, a.listing);
  const [config, source, escrow] = await Promise.all([configPda(program), ataPda(a.bidder, a.usdcMint), ataPda(book, a.usdcMint)]);
  return instruction(program, new Data(Opcode.PLACE_BID).u64(a.px).u64(a.qty), [rs(a.bidder), r(config), r(a.listing), w(book), w(source), w(escrow), r(TOKEN_PROGRAM_ID)]);
}

/** 12 `settle` in the private rollup (anyone): the swap, then the block's and the proceeds' eata accounts and the listing go back to mainnet. No action follows: send `withdrawListingPrivate` there once they are back. */
export async function settlePrivate(program: Address, a: { mandate: Address; listing: Address; winner: Address; mint: Address; usdcMint: Address; validator: Address }): Promise<Instruction> {
  const book = await bookPda(program, a.listing);
  const [config, payer, blockT, proceeds, escrow, winnerT, winnerUsdc, blockEata, proceedsEata, tail] = await Promise.all([
    configPda(program),
    payerPda(program),
    ataPda(a.listing, a.mint),
    ataPda(a.listing, a.usdcMint),
    ataPda(book, a.usdcMint),
    ataPda(a.winner, a.mint),
    ataPda(a.winner, a.usdcMint),
    eataPda(a.listing, a.mint),
    eataPda(a.listing, a.usdcMint),
    commitTail(a.validator),
  ]);
  return instruction(program, new Data(Opcode.SETTLE), [
    r(config),
    w(payer),
    r(a.mandate),
    w(a.listing),
    w(book),
    w(blockT),
    w(proceeds),
    w(escrow),
    w(winnerT),
    w(winnerUsdc),
    r(TOKEN_PROGRAM_ID),
    r(EPHEMERAL_SPL_PROGRAM_ID),
    r(blockEata),
    r(proceedsEata),
    ...tail,
  ]);
}

/** 13 `claim_refund` in the private rollup (anyone; paid to the bidder's associated USDC account). */
export async function claimRefundPrivate(program: Address, a: { listing: Address; bidder: Address; usdcMint: Address }): Promise<Instruction> {
  const book = await bookPda(program, a.listing);
  const [escrow, destination] = await Promise.all([ataPda(book, a.usdcMint), ataPda(a.bidder, a.usdcMint)]);
  return instruction(program, new Data(Opcode.CLAIM_REFUND).key(a.bidder), [w(book), w(escrow), w(destination), r(TOKEN_PROGRAM_ID)]);
}

/** 14 `withdraw_listing` in ephemeral custody (mainnet; anyone): withdraws the eata balances, then returns them to the vaults. Does nothing the second time. */
export async function withdrawListingPrivate(program: Address, a: { mandate: Address; listing: Address; mint: Address; usdcMint: Address; agent: Address }): Promise<Instruction> {
  const [vaultT, vaultUsdc, blockT, proceeds, blockEata, proceedsEata, vault, vaultToken, usdcVault, usdcVaultToken] = await Promise.all([
    vaultPda(program, a.mandate, a.mint),
    vaultPda(program, a.mandate, a.usdcMint),
    ataPda(a.listing, a.mint),
    ataPda(a.listing, a.usdcMint),
    eataPda(a.listing, a.mint),
    eataPda(a.listing, a.usdcMint),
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
    r(EPHEMERAL_SPL_PROGRAM_ID),
    r(a.mint),
    r(a.usdcMint),
    w(blockEata),
    r(vault),
    w(vaultToken),
    w(proceedsEata),
    r(usdcVault),
    w(usdcVaultToken),
  ]);
}

/**
 * 16 `close_book` in ephemeral custody (anyone). With `validator`: the first
 * call, in the rollup, which sends the escrow's eata and the book back.
 * Without: the second, on mainnet, which closes them.
 */
export async function closeBookPrivate(program: Address, a: { mandate: Address; listing: Address; usdcMint: Address; sink: Address; agent: Address; validator?: Address | null }): Promise<Instruction> {
  const book = await bookPda(program, a.listing);
  const [config, payer, escrow] = await Promise.all([configPda(program), payerPda(program), ataPda(book, a.usdcMint)]);
  const accounts = [r(config), w(payer), r(a.mandate), r(a.listing), w(book), w(escrow), w(a.sink), w(a.agent), r(TOKEN_PROGRAM_ID)];
  if (a.validator) accounts.push(r(EPHEMERAL_SPL_PROGRAM_ID), r(await eataPda(book, a.usdcMint)), ...(await commitTail(a.validator)));
  return instruction(program, new Data(Opcode.CLOSE_BOOK), accounts);
}
