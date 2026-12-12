//! Listings: a block leaves the token vault for an auction and comes back,
//! with the proceeds, when the auction is over.
//!
//! Where the listing's tokens sit is decided once, in `list_block`, by
//! [`custody`], and recorded in the listing and the book as the addresses of
//! the three token accounts. Every later instruction only compares
//! addresses and moves tokens between token accounts, so it does not care
//! which kind of custody the listing has.

use pinocchio::{
    cpi::{Seed, Signer},
    error::ProgramError,
    AccountView, Address, ProgramResult,
};
use rollup_kit::{
    account::{bytes_mut, create_pda, init_header, now, Layout},
    magicblock::{self, DelegationTail},
    seeds, Error as KitError, Reader,
};

use crate::{auction, error::Error, state::*, token};

/// The token accounts of a listing: the block (`block_t`) and the winner's
/// payment (`proceeds`), both owned by the listing PDA, and the bidders'
/// locks (`escrow`), owned by the book PDA.
///
/// Two implementations. Ordinary SPL token accounts at this program's PDAs
/// are used in local mode, in every test but `runtime_sealed`, and whenever
/// the program is built without the `per` feature. Ephemeral token accounts, which can enter the
/// private rollup, are used by a `per` build in rollup mode; that path is in
/// `sealed.rs` and has run only in LiteSVM, against recorders.
pub mod custody {
    use super::*;

    /// The accounts `list_block` hands to custody.
    pub struct Open<'a> {
        pub payer: &'a AccountView,
        pub mandate: &'a AccountView,
        pub listing: &'a AccountView,
        pub book: &'a AccountView,
        pub vault_t: &'a AccountView,
        pub block_t: &'a AccountView,
        pub proceeds: &'a AccountView,
        pub escrow: &'a AccountView,
        pub mint: &'a AccountView,
        pub usdc_mint: &'a AccountView,
        pub token_program: &'a AccountView,
        pub system_program: &'a AccountView,
        /// Whatever follows the fixed accounts of `list_block`.
        pub rest: &'a [AccountView],
        /// The listing's custody nonce (ephemeral custody's custodians).
        pub custody_nonce: [u8; 8],
    }

    /// Which custody a new listing gets.
    pub fn kind(config: &Config) -> u8 {
        if cfg!(feature = "per") && config.rollup() {
            custody_kind::EPHEMERAL
        } else {
            custody_kind::SPL
        }
    }

    /// Creates the three token accounts and, in SPL custody, moves
    /// `block_qty` out of the vault into `block_t`, signed by the mandate
    /// PDA. Ephemeral custody leaves the block in the vault until
    /// `delegate_listing` (`sealed::open_custody`).
    pub fn open(
        program_id: &Address,
        kind: u8,
        accounts: &Open,
        block_qty: u64,
        mandate_signer: &Signer,
    ) -> ProgramResult {
        #[cfg(feature = "per")]
        if kind == custody_kind::EPHEMERAL {
            return crate::sealed::open_custody(program_id, accounts);
        }
        let _ = kind;
        open_spl(program_id, accounts, block_qty, mandate_signer)
    }

    fn open_spl(
        program_id: &Address,
        a: &Open,
        block_qty: u64,
        mandate_signer: &Signer,
    ) -> ProgramResult {
        let listing_key = a.listing.address().to_bytes();
        for (seed, account, mint, authority) in [
            (BLOCK_SEED, a.block_t, a.mint, a.listing),
            (PROCEEDS_SEED, a.proceeds, a.usdc_mint, a.listing),
            (ESCROW_SEED, a.escrow, a.usdc_mint, a.book),
        ] {
            let (address, bump) =
                Address::find_program_address(&[seed, &listing_key], program_id);
            if *account.address() != address {
                return Err(KitError::InvalidAccount.into());
            }
            let b = [bump];
            token::create(
                a.payer,
                account,
                mint,
                authority.address(),
                &[Signer::from(&seeds!(seed, &listing_key, &b))],
            )?;
        }
        token::transfer(
            a.vault_t,
            a.block_t,
            a.mandate,
            block_qty,
            core::slice::from_ref(mandate_signer),
        )
    }
}

/// 5 `list_block` (mainnet; the agent): `[agent (s,w), config, mandate (w),
/// listing (w), book (w), vault_t (w), block_t (w), proceeds (w), escrow
/// (w), mint, usdc_mint, token_program, system_program]`, data `block_qty
/// u64, deadline i64, bid_lock u64, nonce [8]` (random, not all zeros; the
/// listing and the book keep it: in ephemeral custody the custodians'
/// addresses end with it).
///
/// Creates the listing, its book and its token accounts and moves the block
/// out of the vault. One listing at a time; it must be able to clear before
/// the mandate expires.
///
/// `bid_lock` is what every direct bid locks (`Listing.bid_lock`): at least
/// the cost of the smallest bid at the minimum price, and required in the
/// private rollup, where balances are not hidden and a lock of the exact
/// cost would show every bid's `px * qty`. Zero elsewhere means the exact
/// cost; a commit-and-reveal listing takes none (its bidders choose), so
/// the private rollup takes none of those.
pub fn list_block(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [agent, config, mandate, listing, book, vault_t, block_t, proceeds, escrow, mint, usdc_mint, token_program, system_program, rest @ ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let block_qty = data.u64()?;
    let deadline = data.i64()?;
    let bid_lock = data.u64()?;
    let custody_nonce = magicblock::read_nonce(data)?;
    let state = load_config(config, program_id)?;
    if state.pause != 0 {
        return Err(Error::Paused.into());
    }
    crate::config::require_custody(state.rollup())?;
    token::check_program(token_program)?;
    let m = load_mandate_mut(mandate, program_id)?;
    if !agent.is_signer() || agent.address().to_bytes() != m.agent {
        return Err(Error::Unauthorized.into());
    }
    match m.status {
        mandate_status::OPEN | mandate_status::WORKING => {}
        mandate_status::LISTED => return Err(Error::ListingLive.into()),
        mandate_status::CANCELLED => return Err(Error::MandateCancelled.into()),
        _ => return Err(Error::WrongStatus.into()),
    }
    let now = now()?;
    if now >= m.expiry {
        return Err(Error::MandateExpired.into());
    }
    if block_qty == 0 {
        return Err(Error::InvalidParameter.into());
    }
    if block_qty > m.remaining() {
        return Err(Error::BlockTooLarge.into());
    }
    let mode = state.bid_mode;
    let reveal = if mode == bid_mode::COMMIT_REVEAL {
        i64::from(state.reveal_secs)
    } else {
        0
    };
    let reveal_until = deadline
        .checked_add(reveal)
        .ok_or(Error::InvalidParameter)?;
    // Clearing after the mandate expired sells nothing, so the auction must
    // be able to clear before that, and within a day.
    if deadline <= now
        || reveal_until >= m.expiry
        || reveal_until.saturating_sub(now) > MAX_AUCTION_SECONDS
    {
        return Err(Error::InvalidParameter.into());
    }
    if vault_t.address().to_bytes() != m.vault_t
        || mint.address().to_bytes() != m.mint
        || usdc_mint.address().to_bytes() != state.usdc_mint
    {
        return Err(KitError::InvalidAccount.into());
    }
    let kind = custody::kind(state);
    let min_bid_qty = auction::min_bid_qty(block_qty);
    let smallest = auction::cost(min_bid_qty, m.min_px).ok_or(KitError::ArithmeticOverflow)?;
    let lock_ok = match (mode, bid_lock) {
        // Its bidders choose their locks, which the private rollup's
        // balances would show: commit and reveal is for a ledger everyone reads.
        (bid_mode::COMMIT_REVEAL, 0) => kind != custody_kind::EPHEMERAL,
        (bid_mode::COMMIT_REVEAL, _) => false,
        // The private rollup shows balances: the exact cost would give the bids away.
        (_, 0) => kind != custody_kind::EPHEMERAL,
        _ => bid_lock >= smallest,
    };
    if !lock_ok {
        return Err(Error::InvalidParameter.into());
    }

    let mandate_key = mandate.address().to_bytes();
    let n = m.listings;
    let n_bytes = n.to_le_bytes();
    let (listing_address, listing_bump) =
        Address::find_program_address(&[LISTING_SEED, &mandate_key, &n_bytes], program_id);
    let listing_key = listing_address.to_bytes();
    let (book_address, book_bump) =
        Address::find_program_address(&[BOOK_SEED, &listing_key], program_id);
    if *listing.address() != listing_address || *book.address() != book_address {
        return Err(KitError::InvalidAccount.into());
    }
    let lb = [listing_bump];
    create_pda(
        agent,
        listing,
        Listing::LEN,
        program_id,
        &[Signer::from(&seeds!(
            LISTING_SEED,
            &mandate_key,
            &n_bytes,
            &lb
        ))],
    )?;
    let bb = [book_bump];
    create_pda(
        agent,
        book,
        Book::LEN,
        program_id,
        &[Signer::from(&seeds!(BOOK_SEED, &listing_key, &bb))],
    )?;

    let (owner_key, id, mb) = (m.owner, m.id.to_le_bytes(), [m.bump]);
    let mandate_seeds = seeds!(MANDATE_SEED, &owner_key, &id, &mb);
    custody::open(
        program_id,
        kind,
        &custody::Open {
            payer: agent,
            mandate,
            listing,
            book,
            vault_t,
            block_t,
            proceeds,
            escrow,
            mint,
            usdc_mint,
            token_program,
            system_program,
            rest,
            custody_nonce,
        },
        block_qty,
        &Signer::from(&mandate_seeds),
    )?;

    let l = init_header::<Listing>(bytes_mut(listing), listing_bump)?;
    l.status = listing_status::OPEN;
    l.mode = mode;
    l.custody = kind;
    l.mandate = mandate_key;
    l.block_t = block_t.address().to_bytes();
    l.proceeds_account = proceeds.address().to_bytes();
    l.block_qty = block_qty;
    l.min_px = m.min_px;
    l.min_bid_qty = min_bid_qty;
    l.bid_lock = bid_lock;
    l.custody_nonce = custody_nonce;
    l.deadline = deadline;
    l.reveal_until = reveal_until;
    l.n = n;
    let b = init_header::<Book>(bytes_mut(book), book_bump)?;
    b.listing = listing_key;
    b.escrow = escrow.address().to_bytes();
    b.custody_nonce = custody_nonce;

    m.status = mandate_status::LISTED;
    m.live = 1;
    m.listings = n.checked_add(1).ok_or(KitError::ArithmeticOverflow)?;
    Ok(())
}

/// 6 `delegate_listing` (mainnet; the agent): `[agent (s,w), config,
/// mandate, listing (w), book (w), system_program]`, then in rollup mode a
/// delegation tail for the listing and one for the book.
///
/// Hands the listing and its book to the rollup, before the auction opens.
/// Only a check in local mode. A listing that is never delegated can still
/// be cleared (unsold) and withdrawn on mainnet.
pub fn delegate_listing(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [agent, config, mandate, listing, book, system, tails @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_config(config, program_id)?;
    let m = load_mandate(mandate, program_id)?;
    if !agent.is_signer() || agent.address().to_bytes() != m.agent {
        return Err(Error::Unauthorized.into());
    }
    let mandate_key = mandate.address().to_bytes();
    let listing_key = listing.address().to_bytes();
    let l = load_listing_mut(listing, program_id)?;
    let b = load_book_mut(book, program_id)?;
    if l.mandate != mandate_key || b.listing != listing_key {
        return Err(KitError::InvalidAccount.into());
    }
    if l.status != listing_status::OPEN || b.phase != 0 || b.reserve_px != 0 {
        return Err(Error::AuctionClosed.into());
    }
    if !state.rollup() {
        return Ok(());
    }
    crate::config::require_custody(true)?;
    // Written before the accounts are handed over, so the flags travel with
    // them: an account that was delegated is the one that commits back.
    l.delegated = 1;
    b.delegated = 1;
    let (n, lb, bb) = (l.n.to_le_bytes(), [l.bump], [b.bump]);
    #[cfg(feature = "per")]
    let tails = if l.custody == custody_kind::EPHEMERAL {
        let (mint, usdc) = (Address::new_from_array(m.mint), Address::new_from_array(state.usdc_mint));
        let (seller, keeper) = (
            crate::sealed::custodian(program_id, listing.address(), &l.custody_nonce).0,
            crate::sealed::custodian(program_id, book.address(), &l.custody_nonce).0,
        );
        let owners = [(&seller, &mint), (&seller, &usdc), (&keeper, &usdc)];
        let (owner_key, id, mb) = (m.owner, m.id.to_le_bytes(), [m.bump]);
        let mandate_seeds = seeds!(MANDATE_SEED, &owner_key, &id, &mb);
        let deposit = crate::sealed::Deposit {
            mandate,
            mandate_signer: Signer::from(&mandate_seeds),
            vault_t: m.vault_t,
            mint: m.mint,
            block_qty: l.block_qty,
        };
        crate::sealed::delegate_custody(agent, system, &state.validator, &deposit, owners, tails)?
    } else {
        tails
    };
    let validator = Address::new_from_array(state.validator);
    let listing_seeds = seeds!(LISTING_SEED, &mandate_key, &n, &lb);
    magicblock::delegate(
        program_id,
        listing,
        &[LISTING_SEED, &mandate_key, &n],
        &Signer::from(&listing_seeds),
        agent,
        system,
        &DelegationTail::parse(tails)?,
        &validator,
    )?;
    let book_seeds = seeds!(BOOK_SEED, &listing_key, &bb);
    magicblock::delegate(
        program_id,
        book,
        &[BOOK_SEED, &listing_key],
        &Signer::from(&book_seeds),
        agent,
        system,
        &DelegationTail::parse(tails.get(DelegationTail::LEN..).unwrap_or(&[]))?,
        &validator,
    )
}

/// 14 `withdraw_listing` (mainnet; anyone; also the action `settle`
/// schedules): `[mandate (w), listing (w), vault_t (w), vault_usdc (w),
/// block_t (w), proceeds (w), agent (w), token_program]`; trailing accounts
/// the delegation program appends to an action are ignored. In ephemeral
/// custody the listing's custodian follows, then the accounts
/// `sealed::exit_custody` takes, then the winner's associated token
/// accounts `[winner_t (w), winner_usdc (w)]`.
///
/// For a listing that is settled, or unsold and still on mainnet: returns
/// what is left of the block and the winner's payment to the vaults, adds
/// the sale to the mandate's totals and closes the two token accounts,
/// whose rent goes back to the agent that paid it.
///
/// In ephemeral custody it also pays the winner, which `settle` leaves to
/// mainnet: the block's sold tokens and the rest of the winner's lock (its
/// change) go to its token accounts, if both are open (initialized and not
/// frozen). If not, they wait in the listing's two accounts, which stay
/// open, and the next call pays them; the seller's part is never held up.
///
/// It reads only committed state and does nothing once everything is paid,
/// so anyone can send it again when the action was dropped.
pub fn withdraw_listing(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [mandate, listing, vault_t, vault_usdc, block_t, proceeds, agent, token_program, rest @ ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    token::check_program(token_program)?;
    let mandate_key = mandate.address().to_bytes();
    // Owned by this program again: a listing the rollup still holds fails here.
    let l = load_listing_mut(listing, program_id)?;
    if l.mandate != mandate_key {
        return Err(KitError::InvalidAccount.into());
    }
    // SPL custody pays the winner in `settle`, which sets `delivered`.
    let owed = l.winner != [0; 32] && l.delivered == 0;
    if l.withdrawn != 0 && !owed {
        return Ok(());
    }
    if !matches!(l.status, listing_status::SETTLED | listing_status::UNSOLD) {
        return Err(Error::NotCleared.into());
    }
    let m = load_mandate_mut(mandate, program_id)?;
    if vault_t.address().to_bytes() != m.vault_t
        || vault_usdc.address().to_bytes() != m.vault_usdc
        || block_t.address().to_bytes() != l.block_t
        || proceeds.address().to_bytes() != l.proceeds_account
        || agent.address().to_bytes() != m.agent
    {
        return Err(KitError::InvalidAccount.into());
    }
    let first = l.withdrawn == 0;
    if first {
        l.withdrawn = 1;
        m.qty_sold = m
            .qty_sold
            .checked_add(l.clear_qty)
            .ok_or(KitError::ArithmeticOverflow)?;
        m.proceeds = m
            .proceeds
            .checked_add(l.proceeds)
            .ok_or(KitError::ArithmeticOverflow)?;
        m.live = 0;
        if m.status == mandate_status::LISTED {
            m.status = mandate_status::WORKING;
        }
    }

    let (n, lb) = (l.n.to_le_bytes(), [l.bump]);
    let listing_seeds = seeds!(LISTING_SEED, &mandate_key, &n, &lb);
    let (owner, seeds): (&AccountView, &[Seed]) = (listing, &listing_seeds);
    // In ephemeral custody the token accounts are the listing custodian's,
    // which comes first after the fixed accounts; its eatas pay out first.
    #[cfg(feature = "per")]
    let (custodian, winners) = match (l.custody, rest) {
        (custody_kind::EPHEMERAL, [custody, rest @ ..]) => {
            let c = crate::sealed::Custodian::check(program_id, custody, listing.address(), &l.custody_nonce)?;
            // A listing that never went to the rollup has none of its tokens
            // in eatas: the block is deposited as they are delegated.
            let after = crate::sealed::exit_custody(&c, block_t, proceeds, token_program, agent, first, l.delegated != 0, rest)?;
            (Some(c), after)
        }
        (custody_kind::EPHEMERAL, []) => return Err(ProgramError::NotEnoughAccountKeys),
        _ => (None, rest),
    };
    #[cfg(feature = "per")]
    let custodian_seeds = custodian.as_ref().map(|c| c.seeds());
    #[cfg(feature = "per")]
    let (owner, seeds): (&AccountView, &[Seed]) = match (&custodian, &custodian_seeds) {
        (Some(c), Some(s)) => (c.account, s),
        _ => (owner, seeds),
    };
    #[cfg(not(feature = "per"))]
    let winners = rest;
    let signer = [Signer::from(seeds)];
    if first {
        // The winner's tokens and change stay; whatever else the accounts
        // hold goes to the vaults, so they can always be closed: a
        // stranger's deposit ends up with the owner, not stuck.
        let (owed_t, owed_u) = if owed {
            let lock = token::amount(proceeds)?;
            (l.clear_qty, lock.saturating_sub(l.proceeds))
        } else {
            (0, 0)
        };
        let overflow = || ProgramError::from(KitError::ArithmeticOverflow);
        let back = token::amount(block_t)?.checked_sub(owed_t).ok_or_else(overflow)?;
        let paid = token::amount(proceeds)?.checked_sub(owed_u).ok_or_else(overflow)?;
        token::transfer(block_t, vault_t, owner, back, &signer)?;
        token::transfer(proceeds, vault_usdc, owner, paid, &signer)?;
    }
    if owed {
        let [winner_t, winner_usdc, ..] = winners else {
            return Err(ProgramError::NotEnoughAccountKeys);
        };
        if *winner_t.address() != token::canonical(&l.winner, &m.mint)
            || *winner_usdc.address() != token::canonical(&l.winner, &token::mint_of(proceeds)?)
        {
            return Err(KitError::InvalidAccount.into());
        }
        if !token::is_open(winner_t) || !token::is_open(winner_usdc) {
            // Paid by a later call, once the winner has both accounts open.
            return Ok(());
        }
        token::transfer(block_t, winner_t, owner, token::amount(block_t)?, &signer)?;
        token::transfer(proceeds, winner_usdc, owner, token::amount(proceeds)?, &signer)?;
        l.delivered = 1;
    }
    token::close(block_t, agent, owner, &signer)?;
    token::close(proceeds, agent, owner, &signer)
}
