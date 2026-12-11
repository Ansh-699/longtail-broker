//! Account layouts, seeds and limits. Every program account starts with
//! `disc [8], version u8, bump u8` (the kit's `Layout`), is `repr(C)`, at
//! most 8-byte aligned and padded by hand, so the bytes are the same on the
//! host and on SBF. Sizes are asserted at compile time.

use pinocchio::{error::ProgramError, AccountView, Address};
use rollup_kit::{
    account::{bytes, cast, load, load_mut, Layout},
    reference::{Caps, Slot},
};

/// Prices are USDC atoms per `PX_SCALE` token atoms.
pub const PX_SCALE: u64 = 1_000_000_000;
/// Bid entries in one book.
pub const MAX_BIDS: usize = 16;
/// A bid is for at least `block_qty / MIN_BID_DIVISOR` (and at least one
/// atom), so sixteen entries cannot be stuffed with dust and the highest
/// price cannot win with a sliver.
pub const MIN_BID_DIVISOR: u64 = 16;
/// Tokens the reference board can describe at once.
pub const REF_SLOTS: usize = 16;
/// `open_auction` needs a reference at most this old, in seconds.
pub const REF_MAX_AGE: i64 = 120;
/// A mandate expires at most this far ahead, in seconds.
pub const MAX_MANDATE_SECONDS: i64 = 30 * 24 * 3600;
/// An auction clears at most this long after it is listed, in seconds. The
/// reserve it runs on is derived from the reference board, and derived data
/// is not kept for more than a day.
pub const MAX_AUCTION_SECONDS: i64 = 24 * 3600;
/// A delegated listing that is settled and still in the rollup may have the
/// commit that hands it back scheduled again this many seconds later.
pub const COMMIT_RETRY_SECONDS: i64 = 60;
/// Longest reveal window of a commit-and-reveal auction, in seconds.
pub const MAX_REVEAL_SECONDS: u32 = 3600;
/// Accounts a swap route may carry.
pub const MAX_ROUTE_ACCOUNTS: usize = 32;

/// What a reference post may do. Wider than the kit's default: thin tokens
/// have wide confidence intervals and move fast. 5% confidence, 2 s of clock
/// skew, 1% plus 0.2% a second, at most 20% in one post.
pub const REF_CAPS: Caps = Caps {
    max_confidence_bps: 500,
    max_future_seconds: 2,
    move_base_bps: 100,
    move_bps_per_second: 20,
    move_max_bps: 2_000,
};

pub const CONFIG_SEED: &[u8] = b"config";
pub const PAYER_SEED: &[u8] = b"payer";
pub const MANDATE_SEED: &[u8] = b"mandate";
pub const VAULT_SEED: &[u8] = b"vault";
pub const LISTING_SEED: &[u8] = b"listing";
pub const BOOK_SEED: &[u8] = b"book";
pub const BLOCK_SEED: &[u8] = b"block";
pub const PROCEEDS_SEED: &[u8] = b"proceeds";
pub const ESCROW_SEED: &[u8] = b"escrow";
pub const REF_SEED: &[u8] = b"ref";
/// `["custody", listing]` and `["custody", book]`: who owns a private
/// listing's token accounts (`sealed::custodian`).
pub const CUSTODY_SEED: &[u8] = b"custody";
/// `["bids", book, nonce]`: a private listing's sealed bids ([`Bids`]).
pub const BIDS_SEED: &[u8] = b"bids";

/// `Mandate.status`.
pub mod mandate_status {
    /// Funded, nothing listed yet.
    pub const OPEN: u8 = 0;
    /// A block is out of the vault, in an auction.
    pub const LISTED: u8 = 1;
    /// At least one auction is over: the agent may slice or list again.
    pub const WORKING: u8 = 2;
    /// The owner stopped the mandate: nothing new starts.
    pub const CANCELLED: u8 = 3;
    /// Paid out to the owner.
    pub const CLOSED: u8 = 4;
}

/// `Listing.status`.
pub mod listing_status {
    pub const OPEN: u8 = 0;
    /// A winner is set; `settle` swaps tokens and USDC.
    pub const CLEARED: u8 = 1;
    /// No bid at or above the reserve, or the mandate ended first.
    pub const UNSOLD: u8 = 2;
    /// The swap is done (or there was none); `withdraw_listing` returns
    /// what is left to the vaults.
    pub const SETTLED: u8 = 3;
}

/// `Config.bid_mode` and `Listing.mode`.
pub mod bid_mode {
    /// Price and quantity in the clear, for a book only the program reads
    /// (the private rollup).
    pub const DIRECT: u8 = 0;
    /// A hash before the deadline, the price and quantity after it: the
    /// fallback on a ledger everyone reads.
    pub const COMMIT_REVEAL: u8 = 1;
}

/// `Listing.custody`: where the listing's tokens sit.
pub mod custody_kind {
    /// Ordinary SPL token accounts at this program's PDAs.
    pub const SPL: u8 = 0;
    /// Ephemeral token accounts of the Listing and Book PDAs (`per`
    /// feature, rollup mode).
    pub const EPHEMERAL: u8 = 1;
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Config {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    /// Non-zero stops what adds exposure: new mandates, listings, bids and
    /// slices. Cancelling, clearing, settling, refunds and payouts go on.
    pub pause: u8,
    /// `bid_mode` of new listings.
    pub bid_mode: u8,
    /// Reveal window of new commit-and-reveal listings, in seconds.
    pub reveal_secs: u32,
    pub admin: [u8; 32],
    /// May create and post the reference board.
    pub reporter: [u8; 32],
    /// MagicBlock validator listings are delegated to. All zero = local mode.
    pub validator: [u8; 32],
    pub usdc_mint: [u8; 32],
    /// The only program `slice_swap` may call.
    pub swap_program: [u8; 32],
    pub _reserved: [u8; 80],
}

impl Config {
    pub fn rollup(&self) -> bool {
        self.validator != [0; 32]
    }
}

/// The program's fee payer in the rollup: signs commits, pays their fees
/// and sponsors the reference board. Delegated in rollup mode.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Payer {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub _pad: [u8; 6],
    /// Commit intents scheduled.
    pub commits: u64,
    /// The reference board is `["ref", ref_nonce]`: a nonce the reporter
    /// picks in `init_ref`, so nobody can know the board's address before
    /// the rollup makes it (a funded address blocks an ephemeral account
    /// for good). Zero until the first board.
    pub ref_nonce: [u8; 8],
}

/// What the owner agreed to sell and the limits the agent works inside.
/// Mainnet only, never delegated.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Mandate {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub status: u8,
    /// 1 while a block is out of the vault (listed and not yet withdrawn).
    pub live: u8,
    /// Seconds that must pass between two slices.
    pub min_gap: u32,
    pub owner: [u8; 32],
    /// The only key that may list blocks and slice.
    pub agent: [u8; 32],
    /// The token being sold.
    pub mint: [u8; 32],
    /// Token account of `mint`, authority this PDA.
    pub vault_t: [u8; 32],
    /// Token account of USDC, authority this PDA.
    pub vault_usdc: [u8; 32],
    pub id: u64,
    pub qty_total: u64,
    /// Sold in auctions and slices, in token atoms.
    pub qty_sold: u64,
    /// USDC atoms those sales brought into the vault.
    pub proceeds: u64,
    /// Lowest price any sale may make, in USDC atoms per `PX_SCALE` atoms.
    pub min_px: u64,
    /// Largest slice, in token atoms. Zero: no slices.
    pub max_slice_qty: u64,
    pub expiry: i64,
    pub last_slice_at: i64,
    /// Listings created so far: the `n` of the next one.
    pub listings: u32,
    pub slices: u32,
    pub created_at: i64,
}

impl Mandate {
    pub fn remaining(&self) -> u64 {
        self.qty_total.saturating_sub(self.qty_sold)
    }
}

/// One block sale. Delegated; its mainnet copy is the record of the outcome.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Listing {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub status: u8,
    /// 1 once `withdraw_listing` returned tokens and proceeds to the vaults.
    pub withdrawn: u8,
    /// `bid_mode`.
    pub mode: u8,
    /// `custody_kind`.
    pub custody: u8,
    /// 1 once `delegate_listing` handed the account to the rollup: `settle`
    /// then commits it back.
    pub delegated: u8,
    /// 1 once the winner holds its tokens and its change. In SPL custody
    /// `settle` pays it; in ephemeral custody `withdraw_listing` does, on
    /// mainnet, as soon as the winner's two token accounts there are open.
    pub delivered: u8,
    pub mandate: [u8; 32],
    /// Zero until cleared with a winner.
    pub winner: [u8; 32],
    /// Token account holding the block, authority this PDA.
    pub block_t: [u8; 32],
    /// USDC token account the winner's payment lands in, authority this PDA.
    pub proceeds_account: [u8; 32],
    pub block_qty: u64,
    /// The mandate's minimum price when the block was listed.
    pub min_px: u64,
    pub clear_px: u64,
    pub clear_qty: u64,
    /// USDC atoms the winner paid.
    pub proceeds: u64,
    pub min_bid_qty: u64,
    /// Bids are taken before this time.
    pub deadline: i64,
    /// Clearing is allowed from this time: the deadline, or the end of the
    /// reveal window of a commit-and-reveal auction.
    pub reveal_until: i64,
    pub n: u32,
    pub _pad2: [u8; 4],
    /// When `settle` last scheduled the commit that hands a delegated
    /// listing back to mainnet.
    pub committed_at: i64,
    /// USDC atoms every direct bid locks, whatever its price and quantity,
    /// so the escrow's balance, which the private rollup does not hide,
    /// moves by the same amount for every bid. Zero: a bid locks its exact
    /// cost (local mode and commit-and-reveal, where it is the bidder's).
    pub bid_lock: u64,
    /// The agent's nonce from `list_block`: in ephemeral custody the
    /// custodians are `["custody", listing, nonce]` and `["custody", book,
    /// nonce]`, so nobody can know their eatas before the listing exists.
    pub custody_nonce: [u8; 8],
}

impl Listing {
    /// The listing runs in the private rollup (ephemeral custody, a `per`
    /// build): its book must be sealed before it takes a bid.
    pub fn needs_seal(&self) -> bool {
        self.custody == custody_kind::EPHEMERAL
    }
}

/// One bid. `px` and `qty` are zero while a commit-and-reveal bid is not
/// revealed.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Entry {
    /// All zero = empty slot.
    pub bidder: [u8; 32],
    pub px: u64,
    pub qty: u64,
    /// USDC atoms this bid holds in the escrow.
    pub locked: u64,
    pub at: i64,
    /// `auction::commitment` of a commit-and-reveal bid.
    pub commitment: [u8; 32],
}

impl Entry {
    pub const EMPTY: Self = Self {
        bidder: [0; 32],
        px: 0,
        qty: 0,
        locked: 0,
        at: 0,
        commitment: [0; 32],
    };

    pub fn is_empty(&self) -> bool {
        self.bidder == [0; 32]
    }
}

/// The bids of one listing and its reserve. Delegated; in the private
/// rollup it is sealed (a private permission with no members), so only this
/// program reads it. It is committed to mainnet once, empty, to be closed.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Book {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    /// Live entries.
    pub count: u8,
    /// 0 while bids are taken, 1 once `clear` ran.
    pub phase: u8,
    /// 1 once `delegate_listing` handed the account to the rollup.
    pub delegated: u8,
    /// 1 once `close_book` scheduled the commit that brings it back.
    pub released: u8,
    /// 1 once `open_auction` made the listing's sealed [`Bids`] account in
    /// the private rollup: its bids and reserve are there, not here. A
    /// listing in ephemeral custody takes no bid before that
    /// (`Listing::needs_seal`).
    pub sealed: u8,
    pub _pad: [u8; 1],
    pub listing: [u8; 32],
    /// USDC token account holding every bid's lock, authority this PDA.
    pub escrow: [u8; 32],
    /// Copy of the listing's winner, so refunds need only the book.
    pub winner: [u8; 32],
    /// `max(min_px, dump_px(block))` while bids are taken: set by
    /// `open_auction`, zero before it and again once `clear` has used it.
    /// It is derived from the reference board, so it lives no longer than
    /// the auction and is gone before the book is ever committed.
    pub reserve_px: u64,
    pub opened_at: i64,
    /// When `close_book` last scheduled the commit that hands a delegated
    /// book back to mainnet: its retry form may schedule it again
    /// `COMMIT_RETRY_SECONDS` later.
    pub released_at: i64,
    /// The private rollup's auction nonce, picked by the agent in
    /// `open_auction`: the sealed [`Bids`] account is `["bids", book,
    /// nonce]` and the clearing crank's seed ends with it, so nobody can
    /// know their addresses before they exist. Zero before then.
    pub nonce: [u8; 8],
    /// The listing's `custody_nonce` (the escrow's custodian's address ends
    /// with it), for the calls that take only the book.
    pub custody_nonce: [u8; 8],
    pub entries: [Entry; MAX_BIDS],
}

/// The entry of `bidder` among `entries`.
pub fn find(entries: &[Entry], bidder: &[u8; 32]) -> Option<usize> {
    if *bidder == [0; 32] {
        return None;
    }
    entries.iter().position(|e| e.bidder == *bidder)
}

/// A private listing's bids and reserve: an ephemeral account at `["bids",
/// book, nonce]` (the nonce kept by the book), which `open_auction` makes
/// and seals (a private permission with no members, so only this program
/// reads it) in one instruction. Its address, and so its permission's, is
/// unknown until then, so nobody can block either by funding the address on
/// Solana first; the delegated book's own permission could be blocked that
/// way, its address following from the book's. It never reaches mainnet.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Bids {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub _pad: [u8; 6],
    pub book: [u8; 32],
    /// As `Book.reserve_px`.
    pub reserve_px: u64,
    pub entries: [Entry; MAX_BIDS],
}

/// One token of the reference board.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RefSlot {
    /// All zero = free.
    pub mint: [u8; 32],
    /// `value` is the mid price in USDC atoms per `PX_SCALE` token atoms.
    pub slot: Slot,
    /// Token atoms in the pools the estimate is made from.
    pub r_token: u64,
    /// USDC atoms on the other side.
    pub r_usdc: u64,
    pub fee_bps: u16,
    pub _pad: [u8; 6],
}

/// Reference values from the outside data source. A rollup-only (ephemeral)
/// account in rollup mode, so nothing in it ever reaches mainnet; an
/// ordinary account in local mode.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RefBoard {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub _pad: [u8; 6],
    pub slots: [RefSlot; REF_SLOTS],
}

unsafe impl Layout for Config {
    const DISC: [u8; 8] = *b"BRKCONFG";
}
unsafe impl Layout for Payer {
    const DISC: [u8; 8] = *b"BRKPAYER";
}
unsafe impl Layout for Mandate {
    const DISC: [u8; 8] = *b"BRKMANDT";
}
unsafe impl Layout for Listing {
    const DISC: [u8; 8] = *b"BRKLISTG";
}
unsafe impl Layout for Book {
    const DISC: [u8; 8] = *b"BRKBOOK_";
}
unsafe impl Layout for Bids {
    const DISC: [u8; 8] = *b"BRKBIDS_";
}
unsafe impl Layout for RefBoard {
    const DISC: [u8; 8] = *b"BRKREFBD";
}

const _: () = {
    assert!(size_of::<Config>() == 256);
    assert!(size_of::<Payer>() == 32);
    assert!(size_of::<Mandate>() == 256);
    assert!(size_of::<Listing>() == 240);
    assert!(size_of::<Entry>() == 96);
    assert!(size_of::<Book>() == 1688);
    assert!(size_of::<Bids>() == 1592);
    assert!(size_of::<RefSlot>() == 88);
    assert!(size_of::<RefBoard>() == 1424);
};

type Loaded<'a, T> = Result<&'a T, ProgramError>;
type LoadedMut<'a, T> = Result<&'a mut T, ProgramError>;

/// The config lives on mainnet and is never delegated.
pub fn load_config<'a>(view: &'a AccountView, program_id: &Address) -> Loaded<'a, Config> {
    load::<Config, 1>(view, &[CONFIG_SEED], program_id, false)
}

pub fn load_payer<'a>(view: &'a AccountView, program_id: &Address) -> LoadedMut<'a, Payer> {
    load_mut::<Payer, 1>(view, &[PAYER_SEED], program_id)
}

/// A mandate names its own seeds, so it is read first and then checked
/// against the address they derive.
pub fn load_mandate<'a>(view: &'a AccountView, program_id: &Address) -> Loaded<'a, Mandate> {
    let (owner, id) = {
        let m = cast::<Mandate>(bytes(view))?;
        (m.owner, m.id.to_le_bytes())
    };
    load::<Mandate, 3>(view, &[MANDATE_SEED, &owner, &id], program_id, false)
}

pub fn load_mandate_mut<'a>(view: &'a AccountView, program_id: &Address) -> LoadedMut<'a, Mandate> {
    let (owner, id) = {
        let m = cast::<Mandate>(bytes(view))?;
        (m.owner, m.id.to_le_bytes())
    };
    load_mut::<Mandate, 3>(view, &[MANDATE_SEED, &owner, &id], program_id)
}

/// `delegated_ok` also accepts the mainnet copy of a delegated listing.
pub fn load_listing<'a>(
    view: &'a AccountView,
    program_id: &Address,
    delegated_ok: bool,
) -> Loaded<'a, Listing> {
    let (mandate, n) = {
        let l = cast::<Listing>(bytes(view))?;
        (l.mandate, l.n.to_le_bytes())
    };
    load::<Listing, 3>(view, &[LISTING_SEED, &mandate, &n], program_id, delegated_ok)
}

pub fn load_listing_mut<'a>(view: &'a AccountView, program_id: &Address) -> LoadedMut<'a, Listing> {
    let (mandate, n) = {
        let l = cast::<Listing>(bytes(view))?;
        (l.mandate, l.n.to_le_bytes())
    };
    load_mut::<Listing, 3>(view, &[LISTING_SEED, &mandate, &n], program_id)
}

pub fn load_book_mut<'a>(view: &'a AccountView, program_id: &Address) -> LoadedMut<'a, Book> {
    let listing = cast::<Book>(bytes(view))?.listing;
    load_mut::<Book, 2>(view, &[BOOK_SEED, &listing], program_id)
}

/// The bids and the reserve of `book`: its own `entries` and `reserve_px`,
/// or once `open_auction` sealed them (`sealed`, the private rollup) those of
/// its [`Bids`] account at `["bids", book, nonce]`, which `bids` must be.
pub fn ledger<'a>(
    program_id: &Address,
    book: &AccountView,
    sealed: u8,
    nonce: &[u8; 8],
    entries: &'a mut [Entry; MAX_BIDS],
    reserve_px: &'a mut u64,
    bids: Option<&'a AccountView>,
) -> Result<(&'a mut [Entry; MAX_BIDS], &'a mut u64), ProgramError> {
    if sealed == 0 {
        return Ok((entries, reserve_px));
    }
    let view = bids.ok_or(ProgramError::NotEnoughAccountKeys)?;
    let state = load_mut::<Bids, 3>(view, &[BIDS_SEED, book.address().as_ref(), nonce], program_id)?;
    Ok((&mut state.entries, &mut state.reserve_px))
}

/// The reference board at the nonce the payer keeps (`Payer.ref_nonce`).
pub fn load_ref<'a>(view: &'a AccountView, payer: &AccountView, program_id: &Address) -> Loaded<'a, RefBoard> {
    let nonce = load::<Payer, 1>(payer, &[PAYER_SEED], program_id, false)?.ref_nonce;
    load::<RefBoard, 2>(view, &[REF_SEED, &nonce], program_id, false)
}

/// The same, to write.
pub fn load_ref_mut<'a>(view: &'a AccountView, payer: &AccountView, program_id: &Address) -> LoadedMut<'a, RefBoard> {
    let nonce = load::<Payer, 1>(payer, &[PAYER_SEED], program_id, false)?.ref_nonce;
    load_mut::<RefBoard, 2>(view, &[REF_SEED, &nonce], program_id)
}
