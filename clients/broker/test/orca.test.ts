import { readFileSync } from "node:fs";
import { AccountRole, address, compileTransaction, createTransactionMessage, appendTransactionMessageInstructions, getBase64EncodedWireTransaction, pipe, setTransactionMessageFeePayer, setTransactionMessageLifetimeUsingBlockhash, type AccountMeta, type Address, type Blockhash, type Instruction } from "@solana/kit";
import { ATA_PROGRAM_ID, SYSTEM_PROGRAM_ID, TOKEN_PROGRAM_ID, ataPda, createAtaInstruction } from "rollup-kit-web";
import { describe, expect, it } from "vitest";

import * as broker from "../src/index.ts";

// What `programs/broker/tests/runtime_orca.rs` recorded of the slice it sold
// through Broker's `slice_swap` in LiteSVM, against the Whirlpool program
// dumped from devnet, and the pool account it ran on. Read where the Rust
// tests read them: there is one copy.
const ORCA = new URL("../../../programs/broker/tests/fixtures/orca/", import.meta.url);
const fixture = JSON.parse(readFileSync(new URL("slice.json", ORCA), "utf8"));
const pool = address(fixture.pool);
const captured = new Uint8Array(readFileSync(new URL(`accounts/${pool}.bin`, ORCA)));
// The address the committed fixtures are written for (`clients/broker/fixtures/broker.json`).
const program = address(JSON.parse(readFileSync(new URL("../fixtures/broker.json", import.meta.url), "utf8")).programId);

const hex = (bytes: ArrayLike<number>) => Buffer.from(Uint8Array.from(bytes)).toString("hex");
const signer = (m: AccountMeta) => m.role === AccountRole.READONLY_SIGNER || m.role === AccountRole.WRITABLE_SIGNER;
const writable = (m: AccountMeta) => m.role === AccountRole.WRITABLE || m.role === AccountRole.WRITABLE_SIGNER;
/** Accounts in `slice.json`'s form. */
const plain = (metas: readonly AccountMeta[]) => metas.map((m) => ({ pubkey: m.address, writable: writable(m), signer: signer(m) }));

const state = broker.decodeWhirlpool(captured);
const slice = fixture.slice;
const [mint, usdcMint, mandate] = [address(fixture.measure.mint), address(fixture.measure.usdc_mint), address(slice.mandate)];

describe("the Orca client against the slice the program test sold", () => {
  it("names the Whirlpool program", () => {
    expect(broker.WHIRLPOOL_PROGRAM_ID).toBe(fixture.whirlpool_program);
  });

  it("decodes the captured pool to what the program test read", () => {
    expect({
      tick_spacing: state.tickSpacing,
      fee_rate: state.feeRate,
      liquidity: state.liquidity.toString(),
      sqrt_price: state.sqrtPrice.toString(),
      tick: state.tick,
      mint_a: state.mintA,
      vault_a: state.vaultA,
      mint_b: state.mintB,
      vault_b: state.vaultB,
    }).toEqual(fixture.state);
    // The tick is the one the square-root price implies, to the width of one tick.
    const price = (Number(state.sqrtPrice) / 2 ** 64) ** 2;
    expect(Math.abs(Math.log(price) / Math.log(1.0001) - state.tick)).toBeLessThan(1);
  });

  it("refuses anything but a Whirlpool account", () => {
    expect(() => broker.decodeWhirlpool(captured.subarray(0, 652))).toThrow(/not a Whirlpool/);
    expect(() => broker.decodeWhirlpool(Uint8Array.of(...captured, 0))).toThrow(/not a Whirlpool/);
    const other = Uint8Array.from(captured);
    other[0] ^= 1;
    expect(() => broker.decodeWhirlpool(other)).toThrow(/not a Whirlpool/);
    expect(() => broker.decodeWhirlpool(new Uint8Array(0))).toThrow();
    // A token account is not a pool.
    expect(() => broker.decodeWhirlpool(new Uint8Array(165))).toThrow();
    // A view into a larger buffer decodes the same.
    const padded = new Uint8Array(700);
    padded.set(captured, 17);
    expect(broker.decodeWhirlpool(padded.subarray(17, 17 + captured.length))).toEqual(state);
  });

  it("measures the virtual reserves, the price and the fee the agent posts", () => {
    const measured = broker.orcaMeasure(state, mint, usdcMint);
    expect({ mint, usdc_mint: usdcMint, r_token: measured.rToken.toString(), r_usdc: measured.rUsdc.toString(), mid_px: measured.midPx.toString(), fee_bps: measured.feeBps }).toEqual(fixture.measure);
    expect(broker.virtualReserves(state)).toEqual({ reserveA: measured.rToken, reserveB: measured.rUsdc });
    // The same pool read as "USDC sold for the token": the reserves swap.
    const mirrored = broker.orcaMeasure(state, usdcMint, mint);
    expect([mirrored.rToken, mirrored.rUsdc]).toEqual([measured.rUsdc, measured.rToken]);
    // Not this pool's token, or not against the config's USDC.
    expect(() => broker.orcaMeasure(state, SYSTEM_PROGRAM_ID, usdcMint)).toThrow(/does not hold/);
    expect(() => broker.orcaMeasure(state, mint, SYSTEM_PROGRAM_ID)).toThrow(/USDC mint/);
    expect(() => broker.orcaMeasure(state, mint, mint)).toThrow(/USDC mint/);
    // No liquidity in range, and reserves beyond 64 bits.
    expect(() => broker.virtualReserves({ ...state, liquidity: 0n })).toThrow(/no liquidity/);
    expect(() => broker.virtualReserves({ ...state, liquidity: (1n << 128n) - 1n })).toThrow(/do not fit/);
    expect(() => broker.virtualReserves({ ...state, sqrtPrice: 1n })).toThrow(/do not fit/);
    expect(() => broker.virtualReserves({ ...state, sqrtPrice: broker.MAX_SQRT_PRICE })).toThrow(/do not fit/);
    // The fee is rounded up to whole bps.
    expect(broker.orcaFeeBps({ ...state, feeRate: 2_001 })).toBe(21);
  });

  it("quotes what the Whirlpool program paid, and bounds it as the agent does", () => {
    const [qty, out, minPx] = [BigInt(slice.qty), BigInt(slice.out), BigInt(slice.min_px)];
    const quoted = broker.orcaQuote(state, mint, qty)!;
    expect(quoted.toString()).toBe(slice.constant_product_out);
    expect(quoted > out ? quoted - out : out - quoted).toBeLessThanOrEqual(2n);
    expect(Number(broker.ORCA_SLIPPAGE_BPS)).toBe(slice.slippage_bps);
    const least = broker.orcaThreshold(broker.afterSlippage(quoted), qty, minPx);
    expect(least.toString()).toBe(slice.threshold);
    expect(out >= least && broker.meetsMin(qty, out, minPx)).toBe(true);
    // The quote is the measured pool's dump: the two agree for the token.
    const measured = broker.orcaMeasure(state, mint, usdcMint);
    expect(broker.dumpOut(qty, measured.rToken, measured.rUsdc, measured.feeBps)).toBe(quoted);
    expect(broker.orcaQuote(state, mint, 0)).toBeNull();
    expect(() => broker.orcaQuote(state, SYSTEM_PROGRAM_ID, 1)).toThrow(/does not hold/);

    // The agent's own cases (`agent/src/orca.rs`).
    expect(broker.afterSlippage(500_903)).toBe(495_893n);
    expect(broker.afterSlippage(0)).toBe(0n);
    expect(broker.afterSlippage(1_000_000, 50)).toBe(995_000n);
    expect(() => broker.afterSlippage(1, 10_001)).toThrow();
    expect(broker.orcaThreshold(495_893, 50_000_000_000n, 9_536)).toBe(495_893n);
    expect(broker.orcaThreshold(400_000, 50_000_000_000n, 9_536)).toBe(476_800n);
    expect(broker.orcaThreshold(0, 1_001, 1_000_000)).toBe(2n);
    expect(broker.orcaThreshold(0, (1n << 64n) - 1n, (1n << 64n) - 1n)).toBe((1n << 64n) - 1n);
  });

  it("derives the tick arrays and the oracle the program test named", async () => {
    const aToB = broker.sellsA(state, mint);
    expect(aToB).toBe(slice.a_to_b);
    expect(await broker.tickArrays(pool, state, aToB)).toEqual(slice.tick_arrays);
    expect(await broker.orcaOraclePda(pool)).toBe(slice.oracle);

    const span = state.tickSpacing * broker.TICK_ARRAY_SIZE;
    const [down, up] = [broker.tickArrayStarts(state, true), broker.tickArrayStarts(state, false)];
    expect(down).toEqual([up[0], up[0] - span, up[0] - 2 * span]);
    expect(up).toEqual([up[0], up[0] + span, up[0] + 2 * span]);
    // The start is floored, also below zero: the captured tick is negative.
    expect(state.tick < 0 && up[0] <= state.tick && state.tick < up[0] + span).toBe(true);
    expect(((up[0] % span) + span) % span).toBe(0);
    expect(broker.tickArrayStarts({ ...state, tick: -1 }, true)[0]).toBe(-span);
    expect(broker.tickArrayStarts({ ...state, tick: 0 }, true)[0]).toBe(0);
    expect(broker.tickArrayStarts({ ...state, tick: span }, false)[0]).toBe(span);
    // Going up, only the first array is shared with the way down.
    const other = await broker.tickArrays(pool, state, false);
    expect(other[0]).toBe(slice.tick_arrays[0]);
    expect(new Set([...other, ...slice.tick_arrays]).size).toBe(5);
  });

  it("repeats the last tick array for a missing later one and refuses a missing first", () => {
    const arrays = slice.tick_arrays as [Address, Address, Address];
    const [a, b, c] = arrays;
    expect(broker.usableTickArrays(arrays, [true, true, true])).toEqual([a, b, c]);
    expect(broker.usableTickArrays(arrays, [true, true, false])).toEqual([a, b, b]);
    expect(broker.usableTickArrays(arrays, [true, false, true])).toEqual([a, a, c]);
    expect(broker.usableTickArrays(arrays, [true, false, false])).toEqual([a, a, a]);
    expect(() => broker.usableTickArrays(arrays, [false, true, true])).toThrow(/does not exist/);
  });

  it("builds the route and the data the program test sent, byte for byte", async () => {
    const arrays = await broker.tickArrays(pool, state, true);
    const built = await broker.orcaRoute({ pool, state, mint, mandate, vaultT: address(slice.vault_t), vaultUsdc: address(slice.vault_usdc), tickArrays: arrays, qty: slice.qty, threshold: slice.threshold });
    expect(built.swapProgram).toBe(fixture.whirlpool_program);
    expect(plain(built.route)).toEqual(slice.route);
    expect(hex(built.routeData)).toBe(slice.data);
    expect(built.route).toHaveLength(11);
    // No account signs in the agent's transaction: the mandate is read-only.
    expect(built.route.every((m) => !signer(m))).toBe(true);
    expect(built.route[1]).toEqual({ address: mandate, role: AccountRole.READONLY });

    // Inside `sliceSwap`: the vaults it derives are the route's owner accounts, and the data follows the quantity.
    const agent = address("8SFqwqnq4whPhs8icwHA2hQg3hUoN1qrCLK1SBx3WKwe");
    const ix = await broker.sliceSwap(program, { agent, mandate, mint, usdcMint, qty: slice.qty, ...built });
    const [vaultT, vaultUsdc] = await Promise.all([broker.vaultPda(program, mandate, mint), broker.vaultPda(program, mandate, usdcMint)]);
    expect([vaultT, vaultUsdc]).toEqual([slice.vault_t, slice.vault_usdc]);
    const accounts = ix.accounts ?? [];
    expect(accounts.slice(0, 6).map((m) => m.address)).toEqual([agent, await broker.configPda(program), mandate, vaultT, vaultUsdc, fixture.whirlpool_program]);
    expect(plain(accounts.slice(6))).toEqual(slice.route);
    expect(accounts.length - 6).toBeLessThanOrEqual(broker.MAX_ROUTE_ACCOUNTS);
    const data = ix.data ?? new Uint8Array();
    expect(data[0]).toBe(broker.Opcode.SLICE_SWAP);
    expect(new DataView(data.buffer, data.byteOffset).getBigUint64(1, true).toString()).toBe(slice.qty);
    expect(hex(data.subarray(9))).toBe(slice.data);
  });

  it("swaps the owner accounts, the limit and the direction when mint B is sold", async () => {
    const arrays = await broker.tickArrays(pool, state, false);
    const [vaultT, vaultUsdc] = [address("8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR"), address("CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8")];
    const built = await broker.orcaRoute({ pool, state, mint: state.mintB, mandate, vaultT, vaultUsdc, tickArrays: arrays, qty: 7, threshold: 3 });
    expect([built.route[3].address, built.route[5].address]).toEqual([vaultUsdc, vaultT]);
    expect(built.route.slice(7, 10).map((m) => m.address)).toEqual(arrays);
    const data = built.routeData;
    const v = new DataView(data.buffer, data.byteOffset);
    expect(hex(data.subarray(0, 8))).toBe(hex(broker.ORCA_SWAP_DISC));
    expect([v.getBigUint64(8, true), v.getBigUint64(16, true)]).toEqual([7n, 3n]);
    expect(v.getBigUint64(24, true) | (v.getBigUint64(32, true) << 64n)).toBe(broker.MAX_SQRT_PRICE);
    expect([...data.subarray(40)]).toEqual([1, 0]);
    expect(data).toHaveLength(42);
    // A token the pool does not hold has no route.
    await expect(broker.orcaRoute({ pool, state, mint: SYSTEM_PROGRAM_ID, mandate, vaultT, vaultUsdc, tickArrays: arrays, qty: 7, threshold: 3 })).rejects.toThrow(/does not hold/);
  });

  it("builds a wallet's own swap: the route with the wallet signing for its own accounts", async () => {
    const wallet = address("8SFqwqnq4whPhs8icwHA2hQg3hUoN1qrCLK1SBx3WKwe");
    const [walletA, walletB] = await Promise.all([ataPda(wallet, state.mintA), ataPda(wallet, state.mintB)]);
    const down = await broker.tickArrays(pool, state, true);
    const sell = await broker.orcaSwap({ wallet, pool, state, mintIn: state.mintA, amountIn: slice.qty, minOut: slice.threshold, tickArrays: down });
    expect(sell.programAddress).toBe(fixture.whirlpool_program);
    // The slice's instruction, with the wallet and its accounts in place of the mandate and its vaults.
    expect(hex(sell.data ?? [])).toBe(slice.data);
    const expected = (slice.route as { pubkey: string; writable: boolean; signer: boolean }[]).map((meta, index) => (index === 1 ? { pubkey: wallet, writable: false, signer: true } : index === 3 ? { ...meta, pubkey: walletA } : index === 5 ? { ...meta, pubkey: walletB } : meta));
    expect(plain(sell.accounts ?? [])).toEqual(expected);

    // Buying mint A with mint B: the other tick arrays, limit and direction, the same account order.
    const up = await broker.tickArrays(pool, state, false);
    const buy = await broker.orcaSwap({ wallet, pool, state, mintIn: state.mintB, amountIn: 80_000, minOut: 1, tickArrays: up });
    const accounts = buy.accounts ?? [];
    expect(accounts.map((m) => m.address)).toEqual([TOKEN_PROGRAM_ID, wallet, pool, walletA, state.vaultA, walletB, state.vaultB, ...up, slice.oracle]);
    expect(accounts.map((m) => m.role)).toEqual([AccountRole.READONLY, AccountRole.READONLY_SIGNER, ...Array(8).fill(AccountRole.WRITABLE), AccountRole.READONLY]);
    const data = buy.data ?? new Uint8Array();
    expect([...data.subarray(40)]).toEqual([1, 0]);
    expect(new DataView(data.buffer, data.byteOffset).getBigUint64(8, true)).toBe(80_000n);
    // Token accounts other than the associated ones can be named.
    const custom = await broker.orcaSwap({ wallet, pool, state, mintIn: state.mintB, amountIn: 1, minOut: 0, tickArrays: up, ownerA: mandate, ownerB: pool });
    expect([custom.accounts?.[3].address, custom.accounts?.[5].address]).toEqual([mandate, pool]);
    await expect(broker.orcaSwap({ wallet, pool, state, mintIn: SYSTEM_PROGRAM_ID, amountIn: 1, minOut: 0, tickArrays: up })).rejects.toThrow(/does not hold/);
  });

  it("wraps SOL before a swap that pays in it and unwraps what is left", async () => {
    const wallet = address("8SFqwqnq4whPhs8icwHA2hQg3hUoN1qrCLK1SBx3WKwe");
    const account = await ataPda(wallet, broker.WSOL_MINT);
    const [create, move, sync] = await broker.wrapSol(wallet, 100_000_000);
    expect(create.programAddress).toBe(ATA_PROGRAM_ID);
    expect(create.accounts?.[1].address).toBe(account);
    expect(move.programAddress).toBe(SYSTEM_PROGRAM_ID);
    expect(hex(move.data ?? [])).toBe("0200000000e1f50500000000");
    expect(plain(move.accounts ?? [])).toEqual([{ pubkey: wallet, writable: true, signer: true }, { pubkey: account, writable: true, signer: false }]);
    // SPL Token's SyncNative (17) and CloseAccount (9).
    expect([sync.programAddress, hex(sync.data ?? []), plain(sync.accounts ?? [])]).toEqual([TOKEN_PROGRAM_ID, "11", [{ pubkey: account, writable: true, signer: false }]]);
    const close = await broker.unwrapSol(wallet);
    expect([close.programAddress, hex(close.data ?? [])]).toEqual([TOKEN_PROGRAM_ID, "09"]);
    expect(plain(close.accounts ?? [])).toEqual([
      { pubkey: account, writable: true, signer: false },
      { pubkey: wallet, writable: true, signer: false },
      { pubkey: wallet, writable: false, signer: true },
    ]);
  });
});

// Read-only, against Solana devnet: `ORCA_LIVE=1 pnpm vitest run clients/broker/test/orca.test.ts`.
// A wallet's swap of SOL for devUSDC in Orca's SOL/devUSDC pool is simulated
// (`sigVerify: false`: nothing is signed or sent) for a wallet that traded in
// the pool recently, and what the simulation paid is compared with the
// estimate. `ORCA_RPC` names another endpoint; `ORCA_LIVE_WALLET` another wallet.
describe.skipIf(process.env.ORCA_LIVE !== "1")("the Orca client against Solana devnet (read-only)", () => {
  const SOL_USDC_POOL = address("3KBZiL2g8C7tiJ32hTv5v3KM7aK9htpqTw4cTXz1HvPt");
  const DEV_USDC = address("BRjpCHtyQLNCo8gqRUr8jtdAj5AjPYQaoqbvcZiHok1k");
  const DEVNET_GENESIS = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
  const endpoints = [process.env.ORCA_RPC, "https://api.devnet.solana.com", "https://rpc.magicblock.app/devnet"].filter((url): url is string => !!url);
  const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

  /** One JSON-RPC call, spaced, moving to the next endpoint when one answers 429 or fails. */
  async function rpc(method: string, params: unknown[]): Promise<any> {
    let last: unknown;
    for (let attempt = 0; attempt < 6; attempt++) {
      const url = endpoints[attempt % endpoints.length];
      await wait(attempt < endpoints.length ? 250 : 1500);
      try {
        const response = await fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }) });
        if (!response.ok) throw new Error(`${method}: HTTP ${response.status} from ${new URL(url).host}`);
        const body = await response.json();
        if (body.error) throw new Error(`${method}: ${JSON.stringify(body.error)}`);
        return body.result;
      } catch (error) {
        last = error;
      }
    }
    throw last;
  }
  const data = (account: { data: [string, string] } | null) => (account ? new Uint8Array(Buffer.from(account.data[0], "base64")) : null);
  const tokens = (bytes: Uint8Array | null) => (bytes ? new DataView(bytes.buffer, bytes.byteOffset).getBigUint64(64, true) : 0n);

  it("estimates what a simulated swap of SOL for devUSDC pays", { timeout: 120_000 }, async () => {
    expect(await rpc("getGenesisHash", [])).toBe(DEVNET_GENESIS);
    const AMOUNT = 10_000_000n; // 0.01 SOL
    // A wallet that can pay for it: the given one, or the fee payer of a recent successful transaction of the pool.
    const candidates: Address[] = process.env.ORCA_LIVE_WALLET ? [address(process.env.ORCA_LIVE_WALLET)] : [];
    if (!candidates.length) {
      const recent = (await rpc("getSignaturesForAddress", [SOL_USDC_POOL, { limit: 20, commitment: "confirmed" }])) as { signature: string; err: unknown }[];
      for (const { signature } of recent.filter((entry) => entry.err === null).slice(0, 4)) {
        const tx = await rpc("getTransaction", [signature, { encoding: "json", commitment: "confirmed", maxSupportedTransactionVersion: 0 }]);
        const payer = tx?.transaction?.message?.accountKeys?.[0];
        if (payer && !candidates.includes(payer)) candidates.push(address(payer));
      }
    }
    const balances = (await rpc("getMultipleAccounts", [candidates, { encoding: "base64", commitment: "confirmed" }])).value as ({ lamports: number; owner: string } | null)[];
    const wallet = candidates.find((_, index) => balances[index]?.owner === SYSTEM_PROGRAM_ID && BigInt(balances[index]!.lamports) > AMOUNT + 10_000_000n);
    expect(wallet, `a funded wallet among ${candidates.join(", ") || "none"}`).toBeDefined();

    // The pool, its tick arrays for this direction and the wallet's devUSDC, in one read.
    const pooled = (await rpc("getAccountInfo", [SOL_USDC_POOL, { encoding: "base64", commitment: "confirmed" }])).value;
    expect(pooled.owner).toBe(broker.WHIRLPOOL_PROGRAM_ID);
    const live = broker.decodeWhirlpool(data(pooled)!);
    expect([live.mintA, live.mintB].sort()).toEqual([DEV_USDC, broker.WSOL_MINT].sort());
    const aToB = broker.sellsA(live, broker.WSOL_MINT);
    const candidatesArrays = await broker.tickArrays(SOL_USDC_POOL, live, aToB);
    const usdcAccount = await ataPda(wallet!, DEV_USDC);
    const read = (await rpc("getMultipleAccounts", [[...candidatesArrays, usdcAccount], { encoding: "base64", commitment: "confirmed" }])).value as ({ data: [string, string] } | null)[];
    const arrays = broker.usableTickArrays(candidatesArrays, [!!read[0], !!read[1], !!read[2]]);
    const before = tokens(data(read[3]));

    const estimate = broker.orcaQuote(live, broker.WSOL_MINT, AMOUNT)!;
    const minOut = broker.afterSlippage(estimate);
    const instructions: Instruction[] = [
      ...(await broker.wrapSol(wallet!, AMOUNT)),
      await createAtaInstruction(wallet!, wallet!, DEV_USDC),
      await broker.orcaSwap({ wallet: wallet!, pool: SOL_USDC_POOL, state: live, mintIn: broker.WSOL_MINT, amountIn: AMOUNT, minOut, tickArrays: arrays }),
      await broker.unwrapSol(wallet!),
    ];
    const message = pipe(
      createTransactionMessage({ version: 0 }),
      (m) => setTransactionMessageFeePayer(wallet!, m),
      (m) => setTransactionMessageLifetimeUsingBlockhash({ blockhash: SYSTEM_PROGRAM_ID as string as Blockhash, lastValidBlockHeight: 0n }, m),
      (m) => appendTransactionMessageInstructions(instructions, m),
    );
    const wire = getBase64EncodedWireTransaction(compileTransaction(message));
    const simulated = (await rpc("simulateTransaction", [wire, { encoding: "base64", sigVerify: false, replaceRecentBlockhash: true, commitment: "confirmed", accounts: { encoding: "base64", addresses: [usdcAccount] } }])).value;
    expect(simulated.err, (simulated.logs ?? []).join("\n")).toBeNull();
    expect((simulated.logs as string[]).some((line) => line === `Program ${broker.WHIRLPOOL_PROGRAM_ID} success`)).toBe(true);
    const out = tokens(data(simulated.accounts[0])) - before;
    const off = out > estimate ? out - estimate : estimate - out;
    console.log(`simulated on devnet for ${wallet}: ${AMOUNT} lamports paid ${out} devUSDC atoms; estimate ${estimate}, bound ${minOut}, ${simulated.unitsConsumed} compute units`);
    // The pool may have moved between the read and the simulation, and a
    // swap that leaves the current tick's liquidity pays less: two atoms
    // and one bps of room, far inside the slippage bound.
    expect(out).toBeGreaterThanOrEqual(minOut);
    expect(off).toBeLessThanOrEqual(2n + estimate / 10_000n);
  });
});
