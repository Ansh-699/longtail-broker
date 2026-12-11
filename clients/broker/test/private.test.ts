import { readFileSync } from "node:fs";
import { AccountRole, address, type AccountMeta, type Address, type Instruction } from "@solana/kit";
import { EPHEMERAL_SPL_PROGRAM_ID, HYDRA_EPHEMERAL_PROGRAM_ID, addressBytes, closeEphemeralAta, delegateEphemeralAta, depositSplTokens, eataPda, initializeEphemeralAta, undelegateEphemeralAta, withdrawSplTokens } from "rollup-kit-web";
import { describe, expect, it } from "vitest";

import * as broker from "../src/index.ts";

// Written by `programs/broker/tests/runtime_sealed.rs` from a LiteSVM run of
// the `per` build in which every recorded instruction succeeded, with
// recorders standing in for MagicBlock's programs.
const fixture = JSON.parse(readFileSync(new URL("../fixtures/private.json", import.meta.url), "utf8"));
const program = address(fixture.programId);

type Args = Record<string, any>;
type Recorded = { name: string; args: Args; data: string; accounts: unknown[] };

const hex = (bytes: ArrayLike<number>) => Buffer.from(Uint8Array.from(bytes)).toString("hex");

/** An instruction as the fixture writes it: hex data and `[address, signer, writable]` accounts. */
function plain(ix: Instruction) {
  const signer = (m: AccountMeta) => m.role === AccountRole.READONLY_SIGNER || m.role === AccountRole.WRITABLE_SIGNER;
  const writable = (m: AccountMeta) => m.role === AccountRole.WRITABLE || m.role === AccountRole.WRITABLE_SIGNER;
  return { data: hex(ix.data ?? []), accounts: (ix.accounts ?? []).map((m) => [m.address, signer(m), writable(m)]) };
}

const programBuilders: Record<string, (a: Args) => Promise<Instruction>> = {
  listBlockPrivate: (a) => broker.listBlockPrivate(program, a as broker.ListBlock),
  delegateListingPrivate: (a) => broker.delegateListingPrivate(program, a as broker.DelegatePrivate),
  openAuctionPrivate: (a) => broker.openAuctionPrivate(program, a as Parameters<typeof broker.openAuctionPrivate>[1]),
  clearPrivate: (a) => broker.clear(program, a as Parameters<typeof broker.clear>[1]),
  placeBidPrivate: (a) => broker.placeBidPrivate(program, a as Parameters<typeof broker.placeBidPrivate>[1]),
  settlePrivate: (a) => broker.settlePrivate(program, a as Parameters<typeof broker.settlePrivate>[1]),
  claimRefundPrivate: (a) => broker.claimRefundPrivate(program, a as Parameters<typeof broker.claimRefundPrivate>[1]),
  withdrawListingPrivate: (a) => broker.withdrawListingPrivate(program, a as Parameters<typeof broker.withdrawListingPrivate>[1]),
  closeBookPrivate: (a) => broker.closeBookPrivate(program, a as Parameters<typeof broker.closeBookPrivate>[1]),
};

// The kit's builders: the program's calls must be the ones the kit's client makes.
const esplBuilders: Record<string, (a: Args) => Promise<Instruction>> = {
  initializeEphemeralAta: (a) => initializeEphemeralAta(a as Parameters<typeof initializeEphemeralAta>[0]),
  depositSplTokens: (a) => depositSplTokens(a as Parameters<typeof depositSplTokens>[0]),
  delegateEphemeralAta: (a) => delegateEphemeralAta(a as Parameters<typeof delegateEphemeralAta>[0]),
  undelegateEphemeralAta: (a) => undelegateEphemeralAta(a as Parameters<typeof undelegateEphemeralAta>[0]),
  withdrawSplTokens: (a) => withdrawSplTokens(a as Parameters<typeof withdrawSplTokens>[0]),
  closeEphemeralAta: (a) => closeEphemeralAta(a as Parameters<typeof closeEphemeralAta>[0]),
};

describe("the private path's client against the per build", () => {
  it("builds every instruction the program accepted, byte for byte", async () => {
    const recorded = fixture.instructions as Recorded[];
    expect(new Set(recorded.map((ix) => ix.name))).toEqual(new Set(Object.keys(programBuilders)));
    for (const { name, args, data, accounts } of recorded) {
      expect(plain(await programBuilders[name](args)), name).toEqual({ data, accounts });
    }
  });

  it("builds every call the program made to the ephemeral token program, byte for byte", async () => {
    const recorded = fixture.espl as Recorded[];
    expect(new Set(recorded.map((ix) => ix.name))).toEqual(new Set(Object.keys(esplBuilders)));
    for (const { name, args, data, accounts } of recorded) {
      const ix = await esplBuilders[name](args);
      expect(ix.programAddress, name).toBe(EPHEMERAL_SPL_PROGRAM_ID);
      expect(plain(ix), name).toEqual({ data, accounts });
    }
  });

  it("opens without the crank by leaving its two accounts off", async () => {
    const recorded = (fixture.instructions as Recorded[]).find((ix) => ix.name === "openAuctionPrivate")!;
    const bare = plain(await broker.openAuctionPrivate(program, { ...(recorded.args as Parameters<typeof broker.openAuctionPrivate>[1]), crank: false }));
    expect(bare).toEqual({ data: recorded.data, accounts: recorded.accounts.slice(0, -2) });
    expect((recorded.accounts.at(-1) as [Address])[0]).toBe(HYDRA_EPHEMERAL_PROGRAM_ID);
  });

  it("a bidder moves its own dollars in and out with the same builders", async () => {
    const [bidder, usdc, validator] = [address("8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR"), address("CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8"), address("GDgYcjcHU6KjJjwTGbwm8nhuB1FJ4nwfkGcFr3G9kaMZ")];
    const eata = await eataPda(bidder, usdc);
    const deposit = plain(await depositSplTokens({ authority: bidder, owner: bidder, mint: usdc, source: bidder, amount: 5n }));
    expect(deposit.data).toBe("020500000000000000");
    expect(deposit.accounts[0]).toEqual([eata, false, true]);
    expect(deposit.accounts[5]).toEqual([bidder, true, false]);
    const delegate = await delegateEphemeralAta({ payer: bidder, owner: bidder, mint: usdc, validator });
    expect(hex(delegate.data!)).toBe(`04${hex(addressBytes(validator))}`);
    // Without a validator the delegation names none.
    expect(hex((await delegateEphemeralAta({ payer: bidder, owner: bidder, mint: usdc })).data!)).toBe("04");
  });
});
