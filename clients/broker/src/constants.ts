/** Opcodes, statuses and limits of the Broker program (`programs/broker/src/{lib,state}.rs`). */

/** Prices are USDC atoms per `PX_SCALE` token atoms. */
export const PX_SCALE = 1_000_000_000n;
/** Bid entries in one book. */
export const MAX_BIDS = 16;
/** A bid is for at least `blockQty / MIN_BID_DIVISOR` atoms. */
export const MIN_BID_DIVISOR = 16n;
/** Tokens the reference board describes at once. */
export const REF_SLOTS = 16;
/** `open_auction` needs a reference at most this old, in seconds. */
export const REF_MAX_AGE = 120;
export const MAX_MANDATE_SECONDS = 30 * 24 * 3600;
export const MAX_AUCTION_SECONDS = 24 * 3600;
export const COMMIT_RETRY_SECONDS = 60;
/** `close_book`'s data byte: schedule the book's commit again (`COMMIT_RETRY_SECONDS` after the last). */
export const RETRY = 1;
/** `settle`'s and `close_book`'s data byte: send a private listing's eatas back again. */
export const RELEASE = 2;
export const MAX_REVEAL_SECONDS = 3600;
/** Accounts a swap route may carry. */
export const MAX_ROUTE_ACCOUNTS = 32;
/** Domain tag of a bid commitment. */
export const COMMITMENT_TAG = "broker-bid-v1";

export const Opcode = {
  INIT_CONFIG: 0,
  SET_CONFIG: 1,
  CREATE_MANDATE: 2,
  CANCEL_MANDATE: 3,
  CLOSE_MANDATE: 4,
  LIST_BLOCK: 5,
  DELEGATE_LISTING: 6,
  INIT_REF: 7,
  POST_REF: 8,
  OPEN_AUCTION: 9,
  PLACE_BID: 10,
  CLEAR: 11,
  SETTLE: 12,
  CLAIM_REFUND: 13,
  WITHDRAW_LISTING: 14,
  SLICE_SWAP: 15,
  CLOSE_BOOK: 16,
  REVEAL_BID: 17,
} as const;

export const MandateStatus = { Open: 0, Listed: 1, Working: 2, Cancelled: 3, Closed: 4 } as const;
export const ListingStatus = { Open: 0, Cleared: 1, Unsold: 2, Settled: 3 } as const;
/** Direct bids need a book only the program reads; commit and reveal works on any ledger. */
export const BidMode = { Direct: 0, CommitReveal: 1 } as const;
export const Custody = { Spl: 0, Ephemeral: 1 } as const;

export const MANDATE_STATUS_NAMES = ["Open", "Listed", "Working", "Cancelled", "Closed"] as const;
export const LISTING_STATUS_NAMES = ["Open", "Cleared", "Unsold", "Settled"] as const;
