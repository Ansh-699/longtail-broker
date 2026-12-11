/**
 * One builder per instruction. Each derives the program's own accounts, so a
 * caller passes wallets, mints and amounts. Account order and data are
 * checked byte for byte against instructions the program accepted
 * (`fixtures/broker.json`).
 */
import type { AccountMeta, Address, Instruction } from "@solana/kit";
import {
  Data,
  MAGIC_PROGRAM_ID,
  MAGIC_VAULT_ID,
  SYSTEM_PROGRAM_ID,
  TOKEN_PROGRAM_ID,
  ZERO_ADDRESS,
  ataPda,
  commitTail,
  delegationTail,
  instruction,
  programDataPda,
  r,
  rs,
  w,
  ws,
  type Int,
} from "rollup-kit-web";
import { Opcode, RETRY } from "./constants.ts";
import { bidsPda, bookPda, blockPda, configPda, escrowPda, listingAccounts, mandatePda, nonceBytes, payerPda, proceedsPda, refPda, vaultPda, type Nonce } from "./pda.ts";

const rollup = (validator?: Address | null): validator is Address => !!validator && validator !== ZERO_ADDRESS;

export interface InitConfig {
  admin: Address;
  /** The MagicBlock validator; omit or pass zeros for local mode. */
  validator?: Address | null;
  reporter: Address;
  usdcMint: Address;
  swapProgram: Address;
  bidMode: number;
  revealSecs: number;
}

/** 0 `init_config` (mainnet; once, signed by the program's upgrade authority as `admin`). */
export async function initConfig(program: Address, a: InitConfig): Promise<Instruction> {
  const [config, payer, programData] = await Promise.all([configPda(program), payerPda(program), programDataPda(program)]);
  const validator = a.validator ?? ZERO_ADDRESS;
  const data = new Data(Opcode.INIT_CONFIG).key(validator).key(a.reporter).key(a.usdcMint).key(a.swapProgram).u8(a.bidMode).u32(a.revealSecs);
  const tail = rollup(validator) ? await delegationTail(payer, program) : [];
  return instruction(program, data, [ws(a.admin), w(config), w(payer), r(SYSTEM_PROGRAM_ID), r(programData), ...tail]);
}

export interface SetConfig {
  admin: Address;
  /** Omit to keep the admin. */
  newAdmin?: Address | null;
  reporter: Address;
  swapProgram: Address;
  pause: number;
  bidMode: number;
  revealSecs: number;
}

/** 1 `set_config` (mainnet; the admin). */
export async function setConfig(program: Address, a: SetConfig): Promise<Instruction> {
  const data = new Data(Opcode.SET_CONFIG)
    .key(a.newAdmin ?? ZERO_ADDRESS)
    .key(a.reporter)
    .key(a.swapProgram)
    .u8(a.pause)
    .u8(a.bidMode)
    .u32(a.revealSecs);
  return instruction(program, data, [rs(a.admin), w(await configPda(program))]);
}

export interface CreateMandate {
  owner: Address;
  id: Int;
  /** The only key that may list blocks and slice. */
  agent: Address;
  mint: Address;
  usdcMint: Address;
  qtyTotal: Int;
  /** USDC atoms per `PX_SCALE` token atoms. */
  minPx: Int;
  maxSliceQty: Int;
  /** Seconds between two slices. */
  minGap: number;
  /** Unix seconds, at most 30 days ahead. */
  expiry: Int;
}

/** 2 `create_mandate` (mainnet; the owner): moves `qtyTotal` from the owner's token account into the mandate's vault. */
export async function createMandate(program: Address, a: CreateMandate): Promise<Instruction> {
  const mandate = await mandatePda(program, a.owner, a.id);
  const [config, vaultT, vaultUsdc, ownerToken] = await Promise.all([configPda(program), vaultPda(program, mandate, a.mint), vaultPda(program, mandate, a.usdcMint), ataPda(a.owner, a.mint)]);
  const data = new Data(Opcode.CREATE_MANDATE).u64(a.id).key(a.agent).u64(a.qtyTotal).u64(a.minPx).u64(a.maxSliceQty).u32(a.minGap).i64(a.expiry);
  return instruction(program, data, [ws(a.owner), r(config), w(mandate), r(a.mint), r(a.usdcMint), w(vaultT), w(vaultUsdc), w(ownerToken), r(TOKEN_PROGRAM_ID), r(SYSTEM_PROGRAM_ID)]);
}

/** 3 `cancel_mandate` (mainnet; the owner, at any time). */
export const cancelMandate = (program: Address, a: { owner: Address; mandate: Address }): Instruction => instruction(program, new Data(Opcode.CANCEL_MANDATE), [rs(a.owner), w(a.mandate)]);

export interface CloseMandate {
  /** The owner, or anyone once the mandate expired. */
  caller: Address;
  mandate: Address;
  owner: Address;
  mint: Address;
  usdcMint: Address;
}

/** 4 `close_mandate` (mainnet): pays both vaults to the owner's associated token accounts, which must exist. */
export async function closeMandate(program: Address, a: CloseMandate): Promise<Instruction> {
  const [vaultT, vaultUsdc, ownerT, ownerUsdc] = await Promise.all([vaultPda(program, a.mandate, a.mint), vaultPda(program, a.mandate, a.usdcMint), ataPda(a.owner, a.mint), ataPda(a.owner, a.usdcMint)]);
  return instruction(program, new Data(Opcode.CLOSE_MANDATE), [rs(a.caller), w(a.mandate), w(a.owner), w(vaultT), w(vaultUsdc), w(ownerT), w(ownerUsdc), r(TOKEN_PROGRAM_ID)]);
}

export interface ListBlock {
  agent: Address;
  mandate: Address;
  /** `mandate.listings`: the number of the listing being created. */
  n: number;
  mint: Address;
  usdcMint: Address;
  blockQty: Int;
  /** Bids are taken before this time (unix seconds). */
  deadline: Int;
  /**
   * USDC atoms every direct bid locks, whatever its price and size (at least the cost of the smallest bid
   * at the minimum price). Required in the private rollup; omit (0) for the exact cost or commit and reveal.
   */
  bidLock?: Int;
  /**
   * A fresh nonce (rollup-kit-web's `newNonce`), which the listing and its book keep (`custodyNonce`): in
   * the private rollup the custodians' addresses end with it.
   */
  nonce: Nonce;
}

/** 5 `list_block` (mainnet; the agent). SPL custody. */
export async function listBlock(program: Address, a: ListBlock): Promise<Instruction> {
  const [config, vaultT, l] = await Promise.all([configPda(program), vaultPda(program, a.mandate, a.mint), listingAccounts(program, a.mandate, a.n)]);
  const data = new Data(Opcode.LIST_BLOCK).u64(a.blockQty).i64(a.deadline).u64(a.bidLock ?? 0).raw(nonceBytes(a.nonce));
  return instruction(program, data, [
    ws(a.agent),
    r(config),
    w(a.mandate),
    w(l.listing),
    w(l.book),
    w(vaultT),
    w(l.blockT),
    w(l.proceeds),
    w(l.escrow),
    r(a.mint),
    r(a.usdcMint),
    r(TOKEN_PROGRAM_ID),
    r(SYSTEM_PROGRAM_ID),
  ]);
}

/** 6 `delegate_listing` (mainnet; the agent). `rollup` is false in local mode, where it is only a check. */
export async function delegateListing(program: Address, a: { agent: Address; mandate: Address; listing: Address; rollup: boolean }): Promise<Instruction> {
  const [config, book] = await Promise.all([configPda(program), bookPda(program, a.listing)]);
  const tails = a.rollup ? [...(await delegationTail(a.listing, program)), ...(await delegationTail(book, program))] : [];
  return instruction(program, new Data(Opcode.DELEGATE_LISTING), [ws(a.agent), r(config), r(a.mandate), w(a.listing), w(book), r(SYSTEM_PROGRAM_ID), ...tails]);
}

/**
 * 7 `init_ref` (rollup; the reporter): the board at `["ref", nonce]`, `nonce`
 * fresh (rollup-kit-web's `newNonce`, retried with `withFreshNonce` while the
 * program answers `AddressTaken`). `kept` is the payer's nonce when it holds
 * one (`decodePayer(..).refNonce`): only a board that is gone is made again.
 */
export async function initRef(program: Address, a: { reporter: Address; nonce: Nonce; kept?: Nonce | null }): Promise<Instruction> {
  const [config, payer, board] = await Promise.all([configPda(program), payerPda(program), refPda(program, a.nonce)]);
  const kept = a.kept ? nonceBytes(a.kept) : null;
  const current = kept?.some((byte) => byte !== 0) ? [r(await refPda(program, kept))] : [];
  return instruction(program, new Data(Opcode.INIT_REF).raw(nonceBytes(a.nonce)), [ws(a.reporter), r(config), w(payer), w(board), r(SYSTEM_PROGRAM_ID), w(MAGIC_VAULT_ID), r(MAGIC_PROGRAM_ID), ...current]);
}

export interface PostRef {
  reporter: Address;
  /** The token's slot on the board, below `REF_SLOTS`. */
  index: number;
  mint: Address;
  /** USDC atoms per `PX_SCALE` token atoms. */
  midPx: Int;
  confidence: Int;
  rToken: Int;
  rUsdc: Int;
  feeBps: number;
  publishTime: Int;
  /** The board's nonce, kept by the payer. */
  refNonce: Nonce;
}

/** 8 `post_ref` (rollup; the reporter). */
export async function postRef(program: Address, a: PostRef): Promise<Instruction> {
  const [config, board, payer] = await Promise.all([configPda(program), refPda(program, a.refNonce), payerPda(program)]);
  const data = new Data(Opcode.POST_REF).u8(a.index).key(a.mint).u64(a.midPx).u64(a.confidence).u64(a.rToken).u64(a.rUsdc).u16(a.feeBps).i64(a.publishTime);
  return instruction(program, data, [rs(a.reporter), r(config), w(board), r(payer)]);
}

/** 9 `open_auction` (rollup; the agent): sets the reserve from the reference in slot `index` of the board at `refNonce`. */
export async function openAuction(program: Address, a: { agent: Address; mandate: Address; listing: Address; index: number; refNonce: Nonce }): Promise<Instruction> {
  const [config, book, board, payer] = await Promise.all([configPda(program), bookPda(program, a.listing), refPda(program, a.refNonce), payerPda(program)]);
  return instruction(program, new Data(Opcode.OPEN_AUCTION).u8(a.index), [rs(a.agent), r(config), r(a.mandate), r(a.listing), w(book), r(board), r(payer)]);
}

async function bidAccounts(program: Address, bidder: Address, listing: Address, usdcMint: Address): Promise<AccountMeta[]> {
  const [config, book, source, escrow] = await Promise.all([configPda(program), bookPda(program, listing), ataPda(bidder, usdcMint), escrowPda(program, listing)]);
  return [rs(bidder), r(config), r(listing), w(book), w(source), w(escrow), r(TOKEN_PROGRAM_ID)];
}

/** 10 `place_bid` on a direct listing (a sealed book): locks `cost(qty, px)` USDC. */
export async function placeBid(program: Address, a: { bidder: Address; listing: Address; usdcMint: Address; px: Int; qty: Int }): Promise<Instruction> {
  return instruction(program, new Data(Opcode.PLACE_BID).u64(a.px).u64(a.qty), await bidAccounts(program, a.bidder, a.listing, a.usdcMint));
}

/** 10 `place_bid` on a commit-and-reveal listing: `commitment` from `math.commitment`, `locked` at least the bid's cost. */
export async function placeSealedBid(program: Address, a: { bidder: Address; listing: Address; usdcMint: Address; commitment: Uint8Array; locked: Int }): Promise<Instruction> {
  if (a.commitment.length !== 32) throw new RangeError("the commitment is 32 bytes");
  return instruction(program, new Data(Opcode.PLACE_BID).raw(a.commitment).u64(a.locked), await bidAccounts(program, a.bidder, a.listing, a.usdcMint));
}

/** 17 `reveal_bid` (anyone who holds the opening), between the deadline and the end of the reveal window. */
export async function revealBid(program: Address, a: { listing: Address; bidder: Address; px: Int; qty: Int; salt: Uint8Array }): Promise<Instruction> {
  if (a.salt.length !== 32) throw new RangeError("the salt is 32 bytes");
  const data = new Data(Opcode.REVEAL_BID).key(a.bidder).u64(a.px).u64(a.qty).raw(a.salt);
  return instruction(program, data, [r(a.listing), w(await bookPda(program, a.listing))]);
}

/** 11 `clear` (anyone; the crank). */
/** 11 `clear` (anyone). `nonce`: a private listing's auction nonce (`decodeBook(..).nonce`) once it opened, for its sealed bids. */
export async function clear(program: Address, a: { mandate: Address; listing: Address; nonce?: Nonce | null }): Promise<Instruction> {
  const book = await bookPda(program, a.listing);
  const nonce = a.nonce ? nonceBytes(a.nonce) : null;
  const bids = nonce?.some((byte) => byte !== 0) ? [w(await bidsPda(program, book, nonce))] : [];
  return instruction(program, new Data(Opcode.CLEAR), [r(a.mandate), w(a.listing), w(book), ...bids]);
}

export interface Settle {
  mandate: Address;
  listing: Address;
  /** `listing.winner`; all zeros for an unsold listing. */
  winner: Address;
  mint: Address;
  usdcMint: Address;
  /** The validator, for a delegated listing: adds the commit tail. */
  validator?: Address | null;
}

/** 12 `settle` (anyone). The winner's associated token accounts must exist. */
export async function settle(program: Address, a: Settle): Promise<Instruction> {
  const [config, payer, book, blockT, proceeds, escrow, winnerT, winnerUsdc, tail] = await Promise.all([
    configPda(program),
    payerPda(program),
    bookPda(program, a.listing),
    blockPda(program, a.listing),
    proceedsPda(program, a.listing),
    escrowPda(program, a.listing),
    ataPda(a.winner, a.mint),
    ataPda(a.winner, a.usdcMint),
    commitTail(a.validator),
  ]);
  return instruction(program, new Data(Opcode.SETTLE), [r(config), w(payer), r(a.mandate), w(a.listing), w(book), w(blockT), w(proceeds), w(escrow), w(winnerT), w(winnerUsdc), r(TOKEN_PROGRAM_ID), ...tail]);
}

/** 13 `claim_refund` (anyone; paid to the bidder's associated USDC account). */
export async function claimRefund(program: Address, a: { listing: Address; bidder: Address; usdcMint: Address }): Promise<Instruction> {
  const [book, escrow, destination] = await Promise.all([bookPda(program, a.listing), escrowPda(program, a.listing), ataPda(a.bidder, a.usdcMint)]);
  return instruction(program, new Data(Opcode.CLAIM_REFUND).key(a.bidder), [w(book), w(escrow), w(destination), r(TOKEN_PROGRAM_ID)]);
}

/** 14 `withdraw_listing` (mainnet; anyone; also the action `settle` schedules). Does nothing the second time. */
export async function withdrawListing(program: Address, a: { mandate: Address; listing: Address; mint: Address; usdcMint: Address; agent: Address }): Promise<Instruction> {
  const [vaultT, vaultUsdc, blockT, proceeds] = await Promise.all([vaultPda(program, a.mandate, a.mint), vaultPda(program, a.mandate, a.usdcMint), blockPda(program, a.listing), proceedsPda(program, a.listing)]);
  return instruction(program, new Data(Opcode.WITHDRAW_LISTING), [w(a.mandate), w(a.listing), w(vaultT), w(vaultUsdc), w(blockT), w(proceeds), w(a.agent), r(TOKEN_PROGRAM_ID)]);
}

export interface SliceSwap {
  agent: Address;
  mandate: Address;
  mint: Address;
  usdcMint: Address;
  qty: Int;
  /** Must be the config's swap program. */
  swapProgram: Address;
  /** The swap program's own accounts, in its order. The mandate among them signs. */
  route: AccountMeta[];
  /** The swap program's own instruction data. */
  routeData: Uint8Array;
}

/** 15 `slice_swap` (mainnet; the agent). The program checks the vaults afterwards, whatever the route did. */
export async function sliceSwap(program: Address, a: SliceSwap): Promise<Instruction> {
  const [config, vaultT, vaultUsdc] = await Promise.all([configPda(program), vaultPda(program, a.mandate, a.mint), vaultPda(program, a.mandate, a.usdcMint)]);
  const data = new Data(Opcode.SLICE_SWAP).u64(a.qty).raw(a.routeData);
  return instruction(program, data, [rs(a.agent), r(config), w(a.mandate), w(vaultT), w(vaultUsdc), r(a.swapProgram), ...a.route]);
}

export interface CloseBook {
  mandate: Address;
  listing: Address;
  /** Where a stranger's deposit goes: the mandate's USDC vault, or the owner's associated USDC account once the mandate is closed. */
  sink: Address;
  agent: Address;
  /** The validator, for the first call on a delegated book (in the rollup): adds the commit tail. */
  validator?: Address | null;
}

/** 16 `close_book` (anyone). */
export async function closeBook(program: Address, a: CloseBook & { retry?: boolean }): Promise<Instruction> {
  const [config, payer, book, escrow, tail] = await Promise.all([configPda(program), payerPda(program), bookPda(program, a.listing), escrowPda(program, a.listing), commitTail(a.validator)]);
  const data = a.retry ? new Data(Opcode.CLOSE_BOOK).u8(RETRY) : new Data(Opcode.CLOSE_BOOK);
  return instruction(program, data, [r(config), w(payer), r(a.mandate), r(a.listing), w(book), w(escrow), w(a.sink), w(a.agent), r(TOKEN_PROGRAM_ID), ...tail]);
}
