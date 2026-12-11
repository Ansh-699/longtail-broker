/** The program's addresses. Seeds as in `programs/broker/src/state.rs`. */
import type { Address, ReadonlyUint8Array } from "@solana/kit";
import { NONCE_SIZE, addressBytes, pda, type Int } from "rollup-kit-web";

/** A creator's nonce (rollup-kit's): 8 bytes, or their hex, as account decoders and fixtures give it. */
export type Nonce = ReadonlyUint8Array | string;
export function nonceBytes(nonce: Nonce): Uint8Array {
  const bytes = typeof nonce === "string" ? Uint8Array.from(nonce.match(/../g) ?? [], (pair) => parseInt(pair, 16)) : Uint8Array.from(nonce);
  if (bytes.length !== NONCE_SIZE || (typeof nonce === "string" && nonce.length !== 2 * NONCE_SIZE)) throw new RangeError(`a nonce is ${NONCE_SIZE} bytes: ${String(nonce)}`);
  return bytes;
}

const le = (value: Int, size: number) => {
  let v = BigInt(value);
  if (v < 0n || v >= 1n << BigInt(8 * size)) throw new RangeError(`out of u${8 * size} range: ${value}`);
  const out = new Uint8Array(size);
  for (let i = 0; i < size; i++, v >>= 8n) out[i] = Number(v & 0xffn);
  return out;
};

export const configPda = (program: Address) => pda(program, ["config"]);
/** The program's fee payer in the rollup. */
export const payerPda = (program: Address) => pda(program, ["payer"]);
/** The reference board: `["ref", nonce]`, the nonce kept by the payer (`decodePayer(..).refNonce`). */
export const refPda = (program: Address, nonce: Nonce) => pda(program, ["ref", nonceBytes(nonce)]);
export const mandatePda = (program: Address, owner: Address, id: Int) => pda(program, ["mandate", addressBytes(owner), le(id, 8)]);
/** The mandate's token account for `mint` (the token being sold, or USDC). */
export const vaultPda = (program: Address, mandate: Address, mint: Address) => pda(program, ["vault", addressBytes(mandate), addressBytes(mint)]);
export const listingPda = (program: Address, mandate: Address, n: number) => pda(program, ["listing", addressBytes(mandate), le(n, 4)]);
export const bookPda = (program: Address, listing: Address) => pda(program, ["book", addressBytes(listing)]);
/** The block on sale (SPL custody). */
export const blockPda = (program: Address, listing: Address) => pda(program, ["block", addressBytes(listing)]);
/** Where the winner's payment lands (SPL custody). */
export const proceedsPda = (program: Address, listing: Address) => pda(program, ["proceeds", addressBytes(listing)]);
/** A private listing's sealed bids: `["bids", book, nonce]`, the nonce kept by the book (`decodeBook(..).nonce`). */
export const bidsPda = (program: Address, book: Address, nonce: Nonce) => pda(program, ["bids", addressBytes(book), nonceBytes(nonce)]);
/** Every bid's lock (SPL custody). */
export const escrowPda = (program: Address, listing: Address) => pda(program, ["escrow", addressBytes(listing)]);

/** Every account of one listing. */
export async function listingAccounts(program: Address, mandate: Address, n: number) {
  const listing = await listingPda(program, mandate, n);
  const [book, blockT, proceeds, escrow] = await Promise.all([bookPda(program, listing), blockPda(program, listing), proceedsPda(program, listing), escrowPda(program, listing)]);
  return { listing, book, blockT, proceeds, escrow };
}
