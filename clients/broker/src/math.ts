/**
 * The program's price arithmetic, mirrored for display and for building
 * bids. The program decides; these only predict what it will decide. Checked
 * against the Rust functions through `fixtures/broker.json`.
 */
import type { Address } from "@solana/kit";
import { addressBytes, type Int } from "rollup-kit-web";
import { COMMITMENT_TAG, MIN_BID_DIVISOR, PX_SCALE } from "./constants.ts";

const U64_MAX = (1n << 64n) - 1n;
const u64 = (value: bigint) => (value <= U64_MAX ? value : null);

/** What `qty` token atoms cost at `px`, in USDC atoms, rounded up. `null` when it does not fit in a u64. */
export function cost(qty: Int, px: Int): bigint | null {
  const product = BigInt(qty) * BigInt(px);
  return u64((product + PX_SCALE - 1n) / PX_SCALE);
}

/** The smallest quantity a bid on a block of `blockQty` may be for. */
export function minBidQty(blockQty: Int): bigint {
  const min = BigInt(blockQty) / MIN_BID_DIVISOR;
  return min > 1n ? min : 1n;
}

/**
 * USDC atoms a constant-product pool holding `rToken` and `rUsdc` pays for
 * `q` token atoms after its fee. `null` for an empty sale or pool.
 */
export function dumpOut(q: Int, rToken: Int, rUsdc: Int, feeBps: number): bigint | null {
  const [qty, token, usdc] = [BigInt(q), BigInt(rToken), BigInt(rUsdc)];
  if (qty === 0n || token === 0n || feeBps > 10_000) return null;
  const gross = (usdc * qty) / (token + qty);
  return (gross * BigInt(10_000 - feeBps)) / 10_000n;
}

/**
 * The same as a price, in USDC atoms per `PX_SCALE` token atoms. It assumes
 * one constant-product pool, so it understates what concentrated liquidity
 * would pay.
 */
export function dumpPx(q: Int, rToken: Int, rUsdc: Int, feeBps: number): bigint | null {
  const out = dumpOut(q, rToken, rUsdc, feeBps);
  return out === null ? null : u64((out * PX_SCALE) / BigInt(q));
}

/** True when `out` USDC atoms for `qty` token atoms is at or above `minPx`. */
export const meetsMin = (qty: Int, out: Int, minPx: Int) => BigInt(out) * PX_SCALE >= BigInt(qty) * BigInt(minPx);

const le64 = (value: Int) => {
  const out = new Uint8Array(8);
  new DataView(out.buffer).setBigUint64(0, BigInt(value), true);
  return out;
};

/**
 * What a commit-and-reveal bidder places instead of its price and quantity:
 * `sha256(tag || listing || bidder || px LE || qty LE || salt)`. Keep the
 * salt: without it the bid cannot be revealed and cannot win.
 */
export async function commitment(listing: Address, bidder: Address, px: Int, qty: Int, salt: Uint8Array): Promise<Uint8Array> {
  if (salt.length !== 32) throw new RangeError("the salt is 32 bytes");
  const parts = [new TextEncoder().encode(COMMITMENT_TAG), addressBytes(listing), addressBytes(bidder), le64(px), le64(qty), salt];
  const data = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const part of parts) {
    data.set(part, at);
    at += part.length;
  }
  return new Uint8Array(await crypto.subtle.digest("SHA-256", data));
}
