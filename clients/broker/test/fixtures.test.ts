import { readFileSync } from "node:fs";
import { AccountRole, address, type AccountMeta, type Address, type Instruction } from "@solana/kit";
import { KIT_ERRORS, TOKEN_PROGRAM_ID, ataPda, feeVaultPda, r, tryDecode, w } from "rollup-kit-web";
import { describe, expect, it } from "vitest";

import * as broker from "../src/index.ts";

// Written by `programs/broker/tests/abi_fixtures.rs` from LiteSVM runs in
// which every recorded instruction succeeded.
const fixture = JSON.parse(readFileSync(new URL("../fixtures/broker.json", import.meta.url), "utf8"));
const hex = (bytes: ArrayLike<number>) => Buffer.from(Uint8Array.from(bytes)).toString("hex");
const bytes = (h: string) => new Uint8Array(Buffer.from(h, "hex"));

const program = address(fixture.programId);
const pdas = fixture.pdas as Record<string, Address>;
const inputs = fixture.inputs as { owner: Address; mandateId: string; listingN: number; mint: Address; usdcMint: Address; validator: Address; refNonce: string };

/** An instruction in the fixture's form: hex data and `[address, signer, writable]` accounts. */
function plain(ix: Instruction) {
  const signer = (m: AccountMeta) => m.role === AccountRole.READONLY_SIGNER || m.role === AccountRole.WRITABLE_SIGNER;
  const writable = (m: AccountMeta) => m.role === AccountRole.WRITABLE || m.role === AccountRole.WRITABLE_SIGNER;
  return { data: hex(ix.data ?? []), accounts: (ix.accounts ?? []).map((m) => [m.address, signer(m), writable(m)]) };
}

/** bigint fields as strings, the way the fixture writes 64-bit values. */
const strings = (value: unknown): unknown => JSON.parse(JSON.stringify(value, (_, v) => (typeof v === "bigint" ? v.toString() : v)));

type Args = Record<string, any>;

/** The client's builder for each recorded instruction, given the fixture's arguments. */
const builders: Record<string, (a: Args) => Promise<Instruction> | Instruction> = {
  initConfig: (a) => broker.initConfig(program, a as broker.InitConfig),
  setConfig: (a) => broker.setConfig(program, a as broker.SetConfig),
  createMandate: (a) => broker.createMandate(program, a as broker.CreateMandate),
  cancelMandate: (a) => broker.cancelMandate(program, a as { owner: Address; mandate: Address }),
  closeMandate: (a) => broker.closeMandate(program, a as broker.CloseMandate),
  listBlock: (a) => broker.listBlock(program, a as broker.ListBlock),
  delegateListing: (a) => broker.delegateListing(program, a as Parameters<typeof broker.delegateListing>[1]),
  delegateListingLocal: (a) => broker.delegateListing(program, a as Parameters<typeof broker.delegateListing>[1]),
  initRef: (a) => broker.initRef(program, a as Parameters<typeof broker.initRef>[1]),
  postRef: (a) => broker.postRef(program, a as broker.PostRef),
  openAuction: (a) => broker.openAuction(program, a as Parameters<typeof broker.openAuction>[1]),
  placeBid: (a) => broker.placeBid(program, a as Parameters<typeof broker.placeBid>[1]),
  placeSealedBid: async (a) =>
    broker.placeSealedBid(program, {
      bidder: a.bidder,
      listing: a.listing,
      usdcMint: a.usdcMint,
      commitment: await broker.commitment(a.listing, a.bidder, a.px, a.qty, bytes(a.salt)),
      locked: a.locked,
    }),
  revealBid: (a) => broker.revealBid(program, { listing: a.listing, bidder: a.bidder, px: a.px, qty: a.qty, salt: bytes(a.salt) }),
  clear: (a) => broker.clear(program, a as { mandate: Address; listing: Address }),
  settle: (a) => broker.settle(program, a as broker.Settle),
  settleLocal: (a) => broker.settle(program, a as broker.Settle),
  claimRefund: (a) => broker.claimRefund(program, a as Parameters<typeof broker.claimRefund>[1]),
  withdrawListing: (a) => broker.withdrawListing(program, a as Parameters<typeof broker.withdrawListing>[1]),
  closeBookInRollup: (a) => broker.closeBook(program, a as broker.CloseBook),
  closeBook: (a) => broker.closeBook(program, a as broker.CloseBook),
  sliceSwap: async (a) => {
    // The mock swap venue's own account list (`tests/mock_swap`).
    const [vaultT, vaultUsdc, poolT, poolUsdc] = await Promise.all([
      broker.vaultPda(program, a.mandate, a.mint),
      broker.vaultPda(program, a.mandate, a.usdcMint),
      ataPda(a.pool, a.mint),
      ataPda(a.pool, a.usdcMint),
    ]);
    const route = [r(a.mandate), w(vaultT), w(vaultUsdc), w(poolT), w(poolUsdc), r(a.pool), r(TOKEN_PROGRAM_ID), w(poolUsdc)];
    return broker.sliceSwap(program, { agent: a.agent, mandate: a.mandate, mint: a.mint, usdcMint: a.usdcMint, qty: a.qty, swapProgram: a.swapProgram, route, routeData: bytes(a.routeData) });
  },
};

describe("the broker client against the Rust fixtures", () => {
  it("knows every program error by its code, apart from the kit's", () => {
    const ours = Object.fromEntries(Object.entries(broker.BROKER_ERRORS).map(([code, { name }]) => [name, Number(code)]));
    expect(ours).toEqual(fixture.errors);
    for (const code of Object.keys(broker.BROKER_ERRORS)) expect(KIT_ERRORS[Number(code)], code).toBeUndefined();
    for (const [name, code] of Object.entries(fixture.errors as Record<string, number>)) {
      const sentence = broker.explain({ InstructionError: [0, { Custom: code }] });
      expect(sentence, name).toBe(broker.BROKER_ERRORS[code].message);
      expect(broker.explain(`Program log: custom program error: 0x${code.toString(16)}`)).toBe(sentence);
    }
    // The kit's errors are explained too; anything else is left to the caller.
    expect(broker.explain({ InstructionError: [0, { Custom: 0x6b01 }] })).toBe(KIT_ERRORS[0x6b01].message);
    expect(broker.explain({ InstructionError: [0, { Custom: 1 }] })).toBeNull();
    expect(broker.explain("blockhash not found")).toBeNull();
  });

  it("uses the program's opcodes, statuses and limits", () => {
    expect(broker.Opcode).toEqual(fixture.opcodes);
    const ours = {
      PX_SCALE: broker.PX_SCALE.toString(),
      MAX_BIDS: broker.MAX_BIDS,
      MIN_BID_DIVISOR: broker.MIN_BID_DIVISOR.toString(),
      REF_SLOTS: broker.REF_SLOTS,
      REF_MAX_AGE: broker.REF_MAX_AGE,
      MAX_MANDATE_SECONDS: broker.MAX_MANDATE_SECONDS,
      MAX_AUCTION_SECONDS: broker.MAX_AUCTION_SECONDS,
      COMMIT_RETRY_SECONDS: broker.COMMIT_RETRY_SECONDS,
      MAX_REVEAL_SECONDS: broker.MAX_REVEAL_SECONDS,
      MAX_ROUTE_ACCOUNTS: broker.MAX_ROUTE_ACCOUNTS,
      COMMITMENT_TAG: broker.COMMITMENT_TAG,
      STATUS_OPEN: broker.MandateStatus.Open,
      STATUS_LISTED: broker.MandateStatus.Listed,
      STATUS_WORKING: broker.MandateStatus.Working,
      STATUS_CANCELLED: broker.MandateStatus.Cancelled,
      STATUS_CLOSED: broker.MandateStatus.Closed,
      LISTING_OPEN: broker.ListingStatus.Open,
      LISTING_CLEARED: broker.ListingStatus.Cleared,
      LISTING_UNSOLD: broker.ListingStatus.Unsold,
      LISTING_SETTLED: broker.ListingStatus.Settled,
      BID_DIRECT: broker.BidMode.Direct,
      BID_COMMIT_REVEAL: broker.BidMode.CommitReveal,
      CUSTODY_SPL: broker.Custody.Spl,
      CUSTODY_EPHEMERAL: broker.Custody.Ephemeral,
    };
    expect(ours).toEqual(fixture.constants);
    expect(broker.MANDATE_STATUS_NAMES.map((name) => broker.MandateStatus[name])).toEqual([0, 1, 2, 3, 4]);
    expect(broker.LISTING_STATUS_NAMES.map((name) => broker.ListingStatus[name])).toEqual([0, 1, 2, 3]);
  });

  it("has every field where the Rust compiler put it", () => {
    expect(broker.LAYOUTS).toEqual(fixture.layouts);
  });

  it("derives every address the program derives", async () => {
    const mandate = await broker.mandatePda(program, inputs.owner, inputs.mandateId);
    const listing = await broker.listingPda(program, mandate, inputs.listingN);
    const ours = {
      config: await broker.configPda(program),
      payer: await broker.payerPda(program),
      ref: await broker.refPda(program, inputs.refNonce),
      mandate,
      vaultT: await broker.vaultPda(program, mandate, inputs.mint),
      vaultUsdc: await broker.vaultPda(program, mandate, inputs.usdcMint),
      listing,
      book: await broker.bookPda(program, listing),
      blockT: await broker.blockPda(program, listing),
      proceeds: await broker.proceedsPda(program, listing),
      escrow: await broker.escrowPda(program, listing),
      feeVault: await feeVaultPda(inputs.validator),
      ownerToken: await ataPda(inputs.owner, inputs.mint),
    };
    expect(ours).toEqual(pdas);
    const all = await broker.listingAccounts(program, mandate, inputs.listingN);
    expect(all).toEqual({ listing, book: pdas.book, blockT: pdas.blockT, proceeds: pdas.proceeds, escrow: pdas.escrow });
    // Another listing of the same mandate is another address; so is another mandate.
    expect(await broker.listingPda(program, mandate, 1)).not.toBe(listing);
    expect(await broker.mandatePda(program, inputs.owner, 1)).not.toBe(mandate);
    expect(() => broker.mandatePda(program, inputs.owner, -1)).toThrow(RangeError);
  });

  it("decodes live accounts to the values the program wrote", () => {
    const s = fixture.samples;
    expect(strings(broker.decodeConfig(bytes(s.config.hex)))).toEqual(s.config.values);
    expect(strings(broker.decodePayer(bytes(s.payer.hex)))).toEqual(s.payer.values);
    expect(strings(broker.decodeMandate(bytes(s.mandate.hex)))).toEqual(s.mandate.values);
    expect(strings(broker.decodeListing(bytes(s.listingOpen.hex)))).toEqual(s.listingOpen.values);
    expect(strings(broker.decodeListing(bytes(s.listingSettled.hex)))).toEqual(s.listingSettled.values);
    expect(strings(broker.decodeBook(bytes(s.book.hex)))).toEqual(s.book.values);
    expect(strings(broker.decodeBook(bytes(s.bookSealed.hex)))).toEqual(s.bookSealed.values);
    expect(strings(broker.decodeRefBoard(bytes(s.refBoard.hex)))).toEqual(s.refBoard.values);

    // The samples say something: a sold block, two live bids, a revealed commitment, a priced token.
    const settled = broker.decodeListing(bytes(s.listingSettled.hex));
    expect(settled.status).toBe(broker.ListingStatus.Settled);
    expect(settled.proceeds).toBe(broker.cost(settled.clearQty, settled.clearPx));
    expect(broker.decodeBook(bytes(s.book.hex)).entries).toHaveLength(2);
    const sealed = broker.decodeBook(bytes(s.bookSealed.hex)).entries[0];
    expect(sealed.px > 0n && /^0+$/.test(sealed.commitment)).toBe(false);
    expect(broker.decodeRefBoard(bytes(s.refBoard.hex)).slots.map((slot) => slot.mint)).toEqual([inputs.mint]);
  });

  it("refuses an account of another type or a short one", () => {
    const s = fixture.samples;
    expect(() => broker.decodeMandate(bytes(s.config.hex))).toThrow("not a BRKMANDT account");
    expect(() => broker.decodeListing(bytes(s.mandate.hex))).toThrow("not a BRKLISTG account");
    expect(() => broker.decodeBook(bytes(s.book.hex).subarray(0, 1000))).toThrow("too short");
    expect(tryDecode(bytes(s.refBoard.hex), broker.decodeConfig)).toBeNull();
    expect(tryDecode(null, broker.decodeBook)).toBeNull();
  });

  it("builds every instruction byte for byte", async () => {
    const recorded = fixture.instructions as { name: string; args: Args; data: string; accounts: unknown[] }[];
    expect(recorded.length).toBeGreaterThanOrEqual(22);
    for (const { name, args, data, accounts } of recorded) {
      const build = builders[name];
      expect(build, `no builder for ${name}`).toBeDefined();
      expect(plain(await build(args)), name).toEqual({ data, accounts });
    }
    // Every opcode was recorded, so every builder above ran against the program's own bytes.
    const seen = new Set(recorded.map((ix) => Number.parseInt(ix.data.slice(0, 2), 16)));
    expect([...seen].sort((a, b) => a - b)).toEqual(Object.values(broker.Opcode));
  });

  it("refuses arguments the program could not read", async () => {
    const [a, b] = [pdas.mandate, pdas.listing];
    await expect(broker.placeSealedBid(program, { bidder: a, listing: b, usdcMint: inputs.usdcMint, commitment: new Uint8Array(31), locked: 1 })).rejects.toThrow("32 bytes");
    await expect(broker.revealBid(program, { listing: b, bidder: a, px: 1, qty: 1, salt: new Uint8Array(33) })).rejects.toThrow("32 bytes");
    await expect(broker.commitment(b, a, 1, 1, new Uint8Array(8))).rejects.toThrow("32 bytes");
    await expect(broker.placeBid(program, { bidder: a, listing: b, usdcMint: inputs.usdcMint, px: -1, qty: 1 })).rejects.toThrow(RangeError);
    await expect(broker.listBlock(program, { agent: a, mandate: a, n: 2 ** 32, mint: inputs.mint, usdcMint: inputs.usdcMint, blockQty: 1, deadline: 1, nonce: "0102030405060708" })).rejects.toThrow(RangeError);
    // A nonce is 8 bytes, as bytes or hex.
    for (const nonce of ["01020304050607", "010203040506070809", new Uint8Array(7)]) {
      await expect(broker.listBlock(program, { agent: a, mandate: a, n: 0, mint: inputs.mint, usdcMint: inputs.usdcMint, blockQty: 1, deadline: 1, nonce })).rejects.toThrow(RangeError);
    }
  });

  it("does the program's arithmetic", async () => {
    const v = fixture.vectors;
    const big = (value: string | null) => (value === null ? null : BigInt(value));
    for (const [qty, px, expected] of v.cost) expect(broker.cost(qty, px), `cost ${qty} at ${px}`).toBe(big(expected));
    for (const [qty, rToken, rUsdc, fee, out, px] of v.dump) {
      expect(broker.dumpOut(qty, rToken, rUsdc, fee), `dumpOut ${qty}`).toBe(big(out));
      expect(broker.dumpPx(qty, rToken, rUsdc, fee), `dumpPx ${qty}`).toBe(big(px));
    }
    for (const [qty, out, minPx, expected] of v.meetsMin) expect(broker.meetsMin(qty, out, minPx), `meetsMin ${qty} ${out}`).toBe(expected);
    for (const [blockQty, expected] of v.minBidQty) expect(broker.minBidQty(blockQty)).toBe(BigInt(expected));
    const c = v.commitment;
    expect(hex(await broker.commitment(c.listing, c.bidder, c.px, c.qty, bytes(c.salt)))).toBe(c.hash);
    // Every field is bound.
    expect(hex(await broker.commitment(c.listing, c.bidder, c.qty, c.px, bytes(c.salt)))).not.toBe(c.hash);
    expect(hex(await broker.commitment(c.bidder, c.listing, c.px, c.qty, bytes(c.salt)))).not.toBe(c.hash);
  });
});
