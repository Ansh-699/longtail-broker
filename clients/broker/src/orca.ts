/**
 * Orca Whirlpools as the swap venue: the pool as it is read on chain, the
 * constant-product pool it behaves as at its current price, and Whirlpool's
 * `swap`, either for a wallet (`orcaSwap`) or as the route of `sliceSwap`
 * with the mandate as the token authority (`orcaRoute`).
 *
 * The mirror of `agent/src/orca.rs`, byte for byte: `test/orca.test.ts`
 * reads the instruction `programs/broker/tests/runtime_orca.rs` sent through
 * Broker's `slice_swap` in LiteSVM, against the Whirlpool program dumped from
 * devnet and the devSAMO/devUSDC pool captured there
 * (`programs/broker/tests/fixtures/orca`), and must build the same one.
 */
import { address, getAddressDecoder, type AccountMeta, type Address, type Instruction } from "@solana/kit";
import { Data, TOKEN_PROGRAM_ID, addressBytes, ataPda, createAtaInstruction, instruction, pda, r, rs, transferInstruction, w, type Int } from "rollup-kit-web";
import { PX_SCALE } from "./constants.ts";
import { dumpOut } from "./math.ts";

/** Orca's Whirlpool program, on devnet and mainnet. */
export const WHIRLPOOL_PROGRAM_ID = address("whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc");
/** What the user interface calls the venue. */
export const ORCA_VENUE_NAME = "Orca Whirlpools";
/** A Whirlpool account: its size and Anchor discriminator. */
export const WHIRLPOOL_SIZE = 653;
export const WHIRLPOOL_DISC = Uint8Array.of(63, 149, 209, 12, 225, 128, 99, 9);
/** Anchor's `global:swap`. */
export const ORCA_SWAP_DISC = Uint8Array.of(0xf8, 0xc6, 0x9e, 0x91, 0xe1, 0x75, 0x87, 0xc8);
/** Ticks in one tick array. */
export const TICK_ARRAY_SIZE = 88;
/**
 * The square-root price limits that leave a swap bounded only by its
 * threshold: the lowest when mint A is sold, the highest when mint B is.
 */
export const MIN_SQRT_PRICE = 4_295_048_016n;
export const MAX_SQRT_PRICE = 79_226_673_515_401_279_992_447_579_055n;
/** What the agent lets a quote slip before the swap is refused, in bps. */
export const ORCA_SLIPPAGE_BPS = 100n;
/** Wrapped SOL: what a pool holds when one of its sides is SOL. */
export const WSOL_MINT = address("So11111111111111111111111111111111111111112");

const U64_MAX = (1n << 64n) - 1n;
const [I32_MIN, I32_MAX] = [-(2 ** 31), 2 ** 31 - 1];

/** What the client reads of a Whirlpool account. */
export interface Whirlpool {
  tickSpacing: number;
  /** Millionths of the input. */
  feeRate: number;
  liquidity: bigint;
  /** Q64.64: the square root of mint B atoms per mint A atom. */
  sqrtPrice: bigint;
  tick: number;
  mintA: Address;
  vaultA: Address;
  mintB: Address;
  vaultB: Address;
}

/** A Whirlpool account's bytes. Refuses anything that is not 653 bytes starting with the Whirlpool discriminator. */
export function decodeWhirlpool(bytes: Uint8Array): Whirlpool {
  if (bytes.length !== WHIRLPOOL_SIZE || WHIRLPOOL_DISC.some((byte, at) => bytes[at] !== byte)) throw new RangeError(`not a Whirlpool account (${bytes.length} bytes)`);
  const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const wide = (at: number) => v.getBigUint64(at, true) | (v.getBigUint64(at + 8, true) << 64n);
  const key = (at: number) => getAddressDecoder().decode(bytes.subarray(at, at + 32));
  return {
    tickSpacing: v.getUint16(41, true),
    feeRate: v.getUint16(45, true),
    liquidity: wide(49),
    sqrtPrice: wide(65),
    tick: v.getInt32(81, true),
    mintA: key(101),
    vaultA: key(133),
    mintB: key(181),
    vaultB: key(213),
  };
}

/** True when selling `mint` is a swap from A to B; throws when the pool does not hold it. */
export function sellsA(pool: Whirlpool, mint: Address): boolean {
  if (mint === pool.mintA) return true;
  if (mint === pool.mintB) return false;
  throw new RangeError(`the pool does not hold ${mint}`);
}

/**
 * The pool as the constant-product pool it behaves as at its current price:
 * `L * 2^64 / sqrt(P)` atoms of mint A against `L * sqrt(P) / 2^64` of mint
 * B. Inside the current tick's liquidity a Whirlpool swap pays what such a
 * pool would, to rounding; beyond it, less or more.
 *
 * Throws for a pool with no liquidity in range, or whose reserves do not fit 64 bits.
 */
export function virtualReserves(pool: Whirlpool): { reserveA: bigint; reserveB: bigint } {
  if (pool.liquidity === 0n || pool.sqrtPrice === 0n) throw new RangeError("the pool has no liquidity at its current price");
  const reserveA = (pool.liquidity << 64n) / pool.sqrtPrice;
  const reserveB = (pool.liquidity * pool.sqrtPrice) >> 64n;
  for (const reserve of [reserveA, reserveB]) if (reserve === 0n || reserve > U64_MAX) throw new RangeError("the pool's virtual reserves do not fit");
  return { reserveA, reserveB };
}

/** The pool's fee in bps, rounded up: never quote a lower fee than the pool takes. */
export const orcaFeeBps = (pool: Whirlpool) => Math.ceil(pool.feeRate / 100);

/** A pool measured as a market of `mint` against USDC, as the agent posts it to the reference board. */
export interface OrcaMeasurement {
  rToken: bigint;
  rUsdc: bigint;
  /** USDC atoms per `PX_SCALE` token atoms. */
  midPx: bigint;
  feeBps: number;
}

/** `virtualReserves` as a market: refuses a pool that does not hold `mint` against `usdcMint`. */
export function orcaMeasure(pool: Whirlpool, mint: Address, usdcMint: Address): OrcaMeasurement {
  const aToB = sellsA(pool, mint);
  const other = aToB ? pool.mintB : pool.mintA;
  if (other !== usdcMint) throw new RangeError(`the pool's other side is ${other}, not the config's USDC mint`);
  const { reserveA, reserveB } = virtualReserves(pool);
  const [rToken, rUsdc] = aToB ? [reserveA, reserveB] : [reserveB, reserveA];
  const midPx = (rUsdc * PX_SCALE) / rToken;
  if (midPx > U64_MAX) throw new RangeError("the pool's price does not fit");
  return { rToken, rUsdc, midPx, feeBps: orcaFeeBps(pool) };
}

/**
 * What the pool pays for exactly `amountIn` atoms of `mintIn`, in atoms of
 * its other mint: the constant-product output on its virtual reserves after
 * the fee. `null` for an empty swap. An estimate: exact to an atom or two
 * while the swap stays inside the current tick's liquidity.
 */
export function orcaQuote(pool: Whirlpool, mintIn: Address, amountIn: Int): bigint | null {
  const { reserveA, reserveB } = virtualReserves(pool);
  const [reserveIn, reserveOut] = sellsA(pool, mintIn) ? [reserveA, reserveB] : [reserveB, reserveA];
  return dumpOut(amountIn, reserveIn, reserveOut, orcaFeeBps(pool));
}

/** A quote less `slippageBps` (the agent's `ORCA_SLIPPAGE_BPS` unless given): the least a swap is told to pay. */
export function afterSlippage(quote: Int, slippageBps: Int = ORCA_SLIPPAGE_BPS): bigint {
  const bps = BigInt(slippageBps);
  if (bps < 0n || bps > 10_000n) throw new RangeError(`slippage is 0 to 10,000 bps: ${slippageBps}`);
  return (BigInt(quote) * (10_000n - bps)) / 10_000n;
}

/**
 * The threshold of a slice: the quote after slippage, and never under the
 * owner's minimum for it, `ceil(qty * minPx / PX_SCALE)`. Saturates at
 * u64: a threshold nobody can meet refuses the swap.
 */
export function orcaThreshold(minOut: Int, qty: Int, minPx: Int): bigint {
  const floor = (BigInt(qty) * BigInt(minPx) + PX_SCALE - 1n) / PX_SCALE;
  const least = BigInt(minOut) > floor ? BigInt(minOut) : floor;
  return least > U64_MAX ? U64_MAX : least;
}

/**
 * The start ticks of the three tick arrays a swap walks: the one holding the
 * current tick, then down when mint A is sold and up when B is.
 */
export function tickArrayStarts(pool: Whirlpool, aToB: boolean): [number, number, number] {
  const span = Math.max(pool.tickSpacing, 1) * TICK_ARRAY_SIZE;
  const start = Math.floor(pool.tick / span) * span;
  const step = aToB ? -span : span;
  const clamp = (tick: number) => Math.min(I32_MAX, Math.max(I32_MIN, tick));
  return [start, clamp(start + step), clamp(start + 2 * step)];
}

/** `["tick_array", pool, decimal string of the start tick]`. */
export const tickArrayPda = (pool: Address, start: number) => pda(WHIRLPOOL_PROGRAM_ID, ["tick_array", addressBytes(pool), String(start)]);

/** `["oracle", pool]`. Named by every swap; not an account on devnet. */
export const orcaOraclePda = (pool: Address) => pda(WHIRLPOOL_PROGRAM_ID, ["oracle", addressBytes(pool)]);

export type TickArrays = readonly [Address, Address, Address];

/**
 * The addresses of the three tick arrays a swap of `pool` in its current
 * state walks. They are candidates: ask the chain which exist and pass the
 * answer to `usableTickArrays`.
 */
export async function tickArrays(pool: Address, state: Whirlpool, aToB: boolean): Promise<[Address, Address, Address]> {
  const [first, second, third] = await Promise.all(tickArrayStarts(state, aToB).map((start) => tickArrayPda(pool, start)));
  return [first, second, third];
}

/**
 * The three tick arrays to name, given which of the candidates exist: a
 * missing later array is replaced by the last one that exists, and a missing
 * first array is an error (the swap cannot start).
 */
export function usableTickArrays(candidates: TickArrays, exists: readonly [boolean, boolean, boolean]): [Address, Address, Address] {
  if (!exists[0]) throw new RangeError(`the pool's current tick array ${candidates[0]} does not exist`);
  const arrays: [Address, Address, Address] = [...candidates];
  for (const index of [1, 2]) if (!exists[index]) arrays[index] = arrays[index - 1];
  return arrays;
}

/** Whirlpool's `swap` data: exactly `amount` in, at least `threshold` out, bounded by nothing else. */
function swapData(amount: Int, threshold: Int, aToB: boolean): Uint8Array {
  const limit = aToB ? MIN_SQRT_PRICE : MAX_SQRT_PRICE;
  return (
    new Data()
      .raw(ORCA_SWAP_DISC)
      .u64(amount)
      .u64(threshold)
      // The square-root price limit, a u128.
      .u64(limit & U64_MAX)
      .u64(limit >> 64n)
      // The amount is the input; the direction.
      .u8(1)
      .u8(aToB ? 1 : 0)
      .done()
  );
}

/**
 * Whirlpool's accounts, in its order: token program, token authority, pool,
 * owner account A, pool vault A, owner account B, pool vault B, three tick
 * arrays, oracle.
 */
async function swapAccounts(authority: AccountMeta, pool: Address, state: Whirlpool, ownerA: Address, ownerB: Address, arrays: TickArrays): Promise<AccountMeta[]> {
  return [r(TOKEN_PROGRAM_ID), authority, w(pool), w(ownerA), w(state.vaultA), w(ownerB), w(state.vaultB), w(arrays[0]), w(arrays[1]), w(arrays[2]), r(await orcaOraclePda(pool))];
}

export interface OrcaSwap {
  /** Owns both token accounts and signs. */
  wallet: Address;
  pool: Address;
  /** The pool as just read (`decodeWhirlpool`). */
  state: Whirlpool;
  /** The mint paid in; the pool's other mint is received. */
  mintIn: Address;
  /** Atoms of `mintIn`, exactly. */
  amountIn: Int;
  /** Atoms of the other mint, at least: the slippage bound (`afterSlippage(orcaQuote(..))`). */
  minOut: Int;
  /** From `tickArrays` for this direction, through `usableTickArrays`. */
  tickArrays: TickArrays;
  /** The wallet's token accounts for the pool's mints; its associated ones unless given. Both must exist. */
  ownerA?: Address;
  ownerB?: Address;
}

/** A wallet's own Whirlpool `swap`, in either direction. Classic SPL Token mints only (the `swap` instruction takes no other). */
export async function orcaSwap(a: OrcaSwap): Promise<Instruction> {
  const aToB = sellsA(a.state, a.mintIn);
  const [ownerA, ownerB] = await Promise.all([a.ownerA ?? ataPda(a.wallet, a.state.mintA), a.ownerB ?? ataPda(a.wallet, a.state.mintB)]);
  return instruction(WHIRLPOOL_PROGRAM_ID, swapData(a.amountIn, a.minOut, aToB), await swapAccounts(rs(a.wallet), a.pool, a.state, ownerA, ownerB, a.tickArrays));
}

export interface OrcaRoute {
  pool: Address;
  /** The pool as just read (`decodeWhirlpool`). */
  state: Whirlpool;
  /** The token being sold: the mandate's mint. */
  mint: Address;
  mandate: Address;
  /** The mandate's vaults (`vaultPda`), which are the swap's owner accounts. */
  vaultT: Address;
  vaultUsdc: Address;
  /** From `tickArrays` for this direction, through `usableTickArrays`. */
  tickArrays: TickArrays;
  /** Token atoms sold, exactly: `sliceSwap`'s `qty`. */
  qty: Int;
  /** USDC atoms, at least (`orcaThreshold`). */
  threshold: Int;
}

/**
 * Whirlpool's `swap` as the route of a slice: spread the result into
 * `sliceSwap`'s arguments. The mandate is the token authority and is passed
 * read-only: the program signs for it, the agent's transaction does not.
 */
export async function orcaRoute(a: OrcaRoute): Promise<{ swapProgram: Address; route: AccountMeta[]; routeData: Uint8Array }> {
  const aToB = sellsA(a.state, a.mint);
  const [ownerA, ownerB] = aToB ? [a.vaultT, a.vaultUsdc] : [a.vaultUsdc, a.vaultT];
  return { swapProgram: WHIRLPOOL_PROGRAM_ID, route: await swapAccounts(r(a.mandate), a.pool, a.state, ownerA, ownerB, a.tickArrays), routeData: swapData(a.qty, a.threshold, aToB) };
}

/**
 * What a wallet sends before an `orcaSwap` that pays in SOL: its wrapped SOL
 * account (created if missing), `lamports` moved into it, and `SyncNative`.
 */
export async function wrapSol(wallet: Address, lamports: Int): Promise<Instruction[]> {
  const account = await ataPda(wallet, WSOL_MINT);
  return [await createAtaInstruction(wallet, wallet, WSOL_MINT), transferInstruction(wallet, account, lamports), instruction(TOKEN_PROGRAM_ID, new Data(17), [w(account)])];
}

/**
 * Closes the wallet's wrapped SOL account, which returns every lamport in
 * it (what a swap left or paid out, and its rent) to the wallet as SOL.
 */
export async function unwrapSol(wallet: Address): Promise<Instruction> {
  return instruction(TOKEN_PROGRAM_ID, new Data(9), [w(await ataPda(wallet, WSOL_MINT)), w(wallet), rs(wallet)]);
}
