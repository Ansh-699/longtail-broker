/**
 * Decoders for the program's accounts. `LAYOUTS` is the byte offset of every
 * field, with the Rust field names; `test/fixtures.test.ts` compares it with
 * what the Rust compiler laid out.
 */
import { decodeSlot, view, type View } from "rollup-kit-web";
import { MAX_BIDS, REF_SLOTS } from "./constants.ts";

export const LAYOUTS = {
  Config: {
    size: 256,
    disc: "BRKCONFG",
    fields: { pause: 10, bid_mode: 11, reveal_secs: 12, admin: 16, reporter: 48, validator: 80, usdc_mint: 112, swap_program: 144 },
  },
  Payer: { size: 32, disc: "BRKPAYER", fields: { commits: 16, ref_nonce: 24 } },
  Mandate: {
    size: 256,
    disc: "BRKMANDT",
    fields: {
      status: 10,
      live: 11,
      min_gap: 12,
      owner: 16,
      agent: 48,
      mint: 80,
      vault_t: 112,
      vault_usdc: 144,
      id: 176,
      qty_total: 184,
      qty_sold: 192,
      proceeds: 200,
      min_px: 208,
      max_slice_qty: 216,
      expiry: 224,
      last_slice_at: 232,
      listings: 240,
      slices: 244,
      created_at: 248,
    },
  },
  Listing: {
    size: 240,
    disc: "BRKLISTG",
    fields: {
      status: 10,
      withdrawn: 11,
      mode: 12,
      custody: 13,
      delegated: 14,
      delivered: 15,
      mandate: 16,
      winner: 48,
      block_t: 80,
      proceeds_account: 112,
      block_qty: 144,
      min_px: 152,
      clear_px: 160,
      clear_qty: 168,
      proceeds: 176,
      min_bid_qty: 184,
      deadline: 192,
      reveal_until: 200,
      n: 208,
      committed_at: 216,
      bid_lock: 224,
      custody_nonce: 232,
    },
  },
  Book: {
    size: 1688,
    disc: "BRKBOOK_",
    fields: { count: 10, phase: 11, delegated: 12, released: 13, sealed: 14, listing: 16, escrow: 48, winner: 80, reserve_px: 112, opened_at: 120, released_at: 128, nonce: 136, custody_nonce: 144, entries: 152 },
  },
  Entry: { size: 96, fields: { bidder: 0, px: 32, qty: 40, locked: 48, at: 56, commitment: 64 } },
  Bids: { size: 1592, disc: "BRKBIDS_", fields: { book: 16, reserve_px: 48, entries: 56 } },
  RefBoard: { size: 1424, disc: "BRKREFBD", fields: { slots: 16 } },
  RefSlot: { size: 88, fields: { mint: 0, slot: 32, r_token: 64, r_usdc: 72, fee_bps: 80 } },
} as const;

const ZERO = "11111111111111111111111111111111";
const hex = (bytes: Uint8Array) => Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");

export function decodeConfig(bytes: Uint8Array) {
  const { size, disc, fields: f } = LAYOUTS.Config;
  const v = view(bytes, size, disc);
  return {
    pause: v.u8(f.pause),
    bidMode: v.u8(f.bid_mode),
    revealSecs: v.u32(f.reveal_secs),
    admin: v.key(f.admin),
    reporter: v.key(f.reporter),
    /** All zeros (the system program's address) in local mode. */
    validator: v.key(f.validator),
    usdcMint: v.key(f.usdc_mint),
    swapProgram: v.key(f.swap_program),
  };
}
export type Config = ReturnType<typeof decodeConfig>;

export function decodePayer(bytes: Uint8Array) {
  const { size, disc, fields: f } = LAYOUTS.Payer;
  const v = view(bytes, size, disc);
  return { commits: v.u64(f.commits), refNonce: hex(v.slice(f.ref_nonce, 8)) };
}

export function decodeMandate(bytes: Uint8Array) {
  const { size, disc, fields: f } = LAYOUTS.Mandate;
  const v = view(bytes, size, disc);
  return {
    status: v.u8(f.status),
    /** 1 while a block is out of the vault. */
    live: v.u8(f.live),
    minGap: v.u32(f.min_gap),
    owner: v.key(f.owner),
    agent: v.key(f.agent),
    mint: v.key(f.mint),
    vaultT: v.key(f.vault_t),
    vaultUsdc: v.key(f.vault_usdc),
    id: v.u64(f.id),
    qtyTotal: v.u64(f.qty_total),
    qtySold: v.u64(f.qty_sold),
    proceeds: v.u64(f.proceeds),
    minPx: v.u64(f.min_px),
    maxSliceQty: v.u64(f.max_slice_qty),
    expiry: v.i64(f.expiry),
    lastSliceAt: v.i64(f.last_slice_at),
    listings: v.u32(f.listings),
    slices: v.u32(f.slices),
    createdAt: v.i64(f.created_at),
  };
}
export type Mandate = ReturnType<typeof decodeMandate>;

export function decodeListing(bytes: Uint8Array) {
  const { size, disc, fields: f } = LAYOUTS.Listing;
  const v = view(bytes, size, disc);
  return {
    status: v.u8(f.status),
    withdrawn: v.u8(f.withdrawn),
    mode: v.u8(f.mode),
    custody: v.u8(f.custody),
    delegated: v.u8(f.delegated),
    /** 1 once the winner holds its tokens and change: paid by `settle` in SPL custody, by `withdraw_listing` on mainnet in ephemeral custody. */
    delivered: v.u8(f.delivered),
    mandate: v.key(f.mandate),
    /** All zeros until cleared with a winner. */
    winner: v.key(f.winner),
    blockT: v.key(f.block_t),
    proceedsAccount: v.key(f.proceeds_account),
    blockQty: v.u64(f.block_qty),
    minPx: v.u64(f.min_px),
    clearPx: v.u64(f.clear_px),
    clearQty: v.u64(f.clear_qty),
    proceeds: v.u64(f.proceeds),
    minBidQty: v.u64(f.min_bid_qty),
    deadline: v.i64(f.deadline),
    revealUntil: v.i64(f.reveal_until),
    n: v.u32(f.n),
    committedAt: v.i64(f.committed_at),
    /** What every direct bid locks; 0: its exact cost. */
    bidLock: v.u64(f.bid_lock),
    /** The nonce from `list_block`: in the private rollup the custodians' addresses end with it. */
    custodyNonce: hex(v.slice(f.custody_nonce, 8)),
  };
}
export type Listing = ReturnType<typeof decodeListing>;

function decodeEntry(v: View, at: number, index: number) {
  const f = LAYOUTS.Entry.fields;
  return {
    index,
    bidder: v.key(at + f.bidder),
    /** Zero while a commit-and-reveal bid is not revealed. */
    px: v.u64(at + f.px),
    qty: v.u64(at + f.qty),
    locked: v.u64(at + f.locked),
    at: v.i64(at + f.at),
    /** Hex; all zeros for a direct bid. */
    commitment: hex(v.slice(at + f.commitment, 32)),
  };
}
export type Entry = ReturnType<typeof decodeEntry>;

/**
 * A book. In the private rollup only the program can read this account; on
 * any other ledger everyone can, which is why bids there are commitments.
 * `entries` holds the live bids only.
 */
export function decodeBook(bytes: Uint8Array) {
  const { size, disc, fields: f } = LAYOUTS.Book;
  const v = view(bytes, size, disc);
  const entries: Entry[] = [];
  for (let i = 0; i < MAX_BIDS; i++) {
    const entry = decodeEntry(v, f.entries + i * LAYOUTS.Entry.size, i);
    if (entry.bidder !== ZERO) entries.push(entry);
  }
  return {
    count: v.u8(f.count),
    /** 0 while bids are taken, 1 once cleared. */
    phase: v.u8(f.phase),
    delegated: v.u8(f.delegated),
    released: v.u8(f.released),
    /** 1 once sealed in the private rollup; a listing in ephemeral custody takes no bid before. */
    sealed: v.u8(f.sealed),
    listing: v.key(f.listing),
    escrow: v.key(f.escrow),
    winner: v.key(f.winner),
    /** Zero before the auction opens and again once it is cleared. */
    reservePx: v.u64(f.reserve_px),
    openedAt: v.i64(f.opened_at),
    /** When `close_book` last scheduled the book's commit: its retry form may schedule it again a minute later. */
    releasedAt: v.i64(f.released_at),
    /** The private rollup's auction nonce (the clearing crank's seed ends with it); zeros before `open_auction`. */
    nonce: hex(v.slice(f.nonce, 8)),
    /** The listing's custody nonce (the escrow's custodian's address ends with it). */
    custodyNonce: hex(v.slice(f.custody_nonce, 8)),
    entries,
  };
}
export type Book = ReturnType<typeof decodeBook>;

/**
 * A private listing's sealed bids (ephemeral, `bidsPda`): its reserve and
 * bids. No wallet can read it through the private rollup's door; the
 * program, and a local rollup's own port, can.
 */
export function decodeBids(bytes: Uint8Array) {
  const { size, disc, fields: f } = LAYOUTS.Bids;
  const v = view(bytes, size, disc);
  const entries: Entry[] = [];
  for (let i = 0; i < MAX_BIDS; i++) {
    const entry = decodeEntry(v, f.entries + i * LAYOUTS.Entry.size, i);
    if (entry.bidder !== ZERO) entries.push(entry);
  }
  return { book: v.key(f.book), reservePx: v.u64(f.reserve_px), entries };
}

/** The reference board: the slots that hold a token. Rollup only; never on mainnet. */
export function decodeRefBoard(bytes: Uint8Array) {
  const { size, disc, fields } = LAYOUTS.RefBoard;
  const v = view(bytes, size, disc);
  const f = LAYOUTS.RefSlot.fields;
  const slots = [];
  for (let index = 0; index < REF_SLOTS; index++) {
    const at = fields.slots + index * LAYOUTS.RefSlot.size;
    const mint = v.key(at + f.mint);
    if (mint === ZERO) continue;
    const slot = decodeSlot(bytes, at + f.slot);
    slots.push({
      index,
      mint,
      /** USDC atoms per `PX_SCALE` token atoms. */
      midPx: slot.value,
      confidence: slot.confidence,
      publishTime: slot.publishTime,
      sequence: slot.sequence,
      rToken: v.u64(at + f.r_token),
      rUsdc: v.u64(at + f.r_usdc),
      feeBps: v.u16(at + f.fee_bps),
    });
  }
  return { slots };
}
export type RefBoard = ReturnType<typeof decodeRefBoard>;
