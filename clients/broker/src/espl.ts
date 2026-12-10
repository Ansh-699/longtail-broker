/**
 * MagicBlock's ephemeral SPL token program (`SPLxh1…`): tokens that enter a
 * rollup. A wallet's tokens are deposited into the program's vault for the
 * mint and credited to its `eata` (`[user, mint]` under the program); once
 * the eata is delegated, the rollup shows the balance at the wallet's
 * associated token account. Layouts follow the official
 * `ephemeral-rollups-pinocchio` 0.18.2 builders and are checked byte for
 * byte against the calls the program makes in `runtime_sealed.rs`
 * (`fixtures/private.json`). What the program does with them on a real
 * rollup has not been run.
 */
import type { Address, Instruction } from "@solana/kit";
import {
  ATA_PROGRAM_ID,
  DELEGATION_PROGRAM_ID,
  Data,
  EPHEMERAL_SPL_PROGRAM_ID,
  MAGIC_CONTEXT_ID,
  MAGIC_PROGRAM_ID,
  SYSTEM_PROGRAM_ID,
  TOKEN_PROGRAM_ID,
  addressBytes,
  ataPda,
  delegationPdas,
  instruction,
  pda,
  r,
  rs,
  w,
  ws,
  type Int,
} from "rollup-kit-web";

/** `EphemeralSplDiscriminator`. */
export const Espl = {
  INITIALIZE_EPHEMERAL_ATA: 0,
  INITIALIZE_GLOBAL_VAULT: 1,
  DEPOSIT_SPL_TOKENS: 2,
  WITHDRAW_SPL_TOKENS: 3,
  DELEGATE_EPHEMERAL_ATA: 4,
  UNDELEGATE_EPHEMERAL_ATA: 5,
} as const;

export const eataPda = (user: Address, mint: Address) => pda(EPHEMERAL_SPL_PROGRAM_ID, [addressBytes(user), addressBytes(mint)]);
export const globalVaultPda = (mint: Address) => pda(EPHEMERAL_SPL_PROGRAM_ID, [addressBytes(mint)]);
/**
 * The vault's token account. Assumed to be the vault's associated token
 * account, since `InitializeGlobalVault` takes the associated token program;
 * the program itself does not check it.
 */
export const globalVaultTokenPda = async (mint: Address) => ataPda(await globalVaultPda(mint), mint);

/** `user`'s eata for `mint`, paid by `payer`. */
export async function initializeEphemeralAta(a: { payer: Address; user: Address; mint: Address }): Promise<Instruction> {
  return instruction(EPHEMERAL_SPL_PROGRAM_ID, new Data(Espl.INITIALIZE_EPHEMERAL_ATA), [w(await eataPda(a.user, a.mint)), ws(a.payer), r(a.user), r(a.mint), r(SYSTEM_PROGRAM_ID)]);
}

/** The program's vault for `mint`: once per mint and cluster, before any deposit. */
export async function initializeGlobalVault(a: { payer: Address; mint: Address }): Promise<Instruction> {
  const vault = await globalVaultPda(a.mint);
  return instruction(EPHEMERAL_SPL_PROGRAM_ID, new Data(Espl.INITIALIZE_GLOBAL_VAULT), [
    w(vault),
    ws(a.payer),
    r(a.mint),
    w(await eataPda(vault, a.mint)),
    w(await ataPda(vault, a.mint)),
    r(TOKEN_PROGRAM_ID),
    r(ATA_PROGRAM_ID),
    r(SYSTEM_PROGRAM_ID),
  ]);
}

/** Moves `amount` from `source` (whose authority signs) into the vault, credited to `user`'s eata. */
export async function depositSplTokens(a: { authority: Address; user: Address; mint: Address; source: Address; amount: Int }): Promise<Instruction> {
  return instruction(EPHEMERAL_SPL_PROGRAM_ID, new Data(Espl.DEPOSIT_SPL_TOKENS).u64(a.amount), [
    w(await eataPda(a.user, a.mint)),
    r(await globalVaultPda(a.mint)),
    r(a.mint),
    w(a.source),
    w(await globalVaultTokenPda(a.mint)),
    rs(a.authority),
    r(TOKEN_PROGRAM_ID),
  ]);
}

/** Hands `user`'s eata to the rollup (to `validator` when given). The payer is writable: the program pays the delegation record's rent from it. */
export async function delegateEphemeralAta(a: { payer: Address; user: Address; mint: Address; validator?: Address | null }): Promise<Instruction> {
  const eata = await eataPda(a.user, a.mint);
  const { buffer, record, metadata } = await delegationPdas(eata, EPHEMERAL_SPL_PROGRAM_ID);
  const data = new Data(Espl.DELEGATE_EPHEMERAL_ATA);
  if (a.validator) data.key(a.validator);
  return instruction(EPHEMERAL_SPL_PROGRAM_ID, data, [ws(a.payer), w(eata), r(EPHEMERAL_SPL_PROGRAM_ID), w(buffer), w(record), w(metadata), r(DELEGATION_PROGRAM_ID), r(SYSTEM_PROGRAM_ID)]);
}

/**
 * Sent in the rollup: writes the balance at `owner`'s associated account back to its eata on mainnet.
 * Only the owner may sign: the program derives the eata from the signer (seen on the local rollup).
 */
export async function undelegateEphemeralAta(a: { owner: Address; mint: Address }): Promise<Instruction> {
  return instruction(EPHEMERAL_SPL_PROGRAM_ID, new Data(Espl.UNDELEGATE_EPHEMERAL_ATA), [
    rs(a.owner),
    w(await ataPda(a.owner, a.mint)),
    r(await eataPda(a.owner, a.mint)),
    w(MAGIC_CONTEXT_ID),
    r(MAGIC_PROGRAM_ID),
  ]);
}

/**
 * On mainnet, once the eata is back: pays `amount` of it from the vault to `owner`'s associated account.
 * The owner signs, first: the deployed program's order (the official Rust builder's, owner sixth, was refused on the local rollup).
 */
export async function withdrawSplTokens(a: { owner: Address; mint: Address; amount: Int }): Promise<Instruction> {
  return instruction(EPHEMERAL_SPL_PROGRAM_ID, new Data(Espl.WITHDRAW_SPL_TOKENS).u64(a.amount), [
    rs(a.owner),
    w(await eataPda(a.owner, a.mint)),
    r(await globalVaultPda(a.mint)),
    r(a.mint),
    w(await globalVaultTokenPda(a.mint)),
    w(await ataPda(a.owner, a.mint)),
    r(TOKEN_PROGRAM_ID),
  ]);
}
