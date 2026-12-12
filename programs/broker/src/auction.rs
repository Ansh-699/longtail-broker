//! The block sale: open with a reserve, take bids, clear, settle,
//! refund, close.
//!
//! One winner: the highest price at or above the reserve takes up to its
//! quantity of the block, the earliest bid winning a tie. Every bid locks
//! its full cost in the escrow when it is placed, so settlement never waits
//! for a buyer, and every lock leaves the escrow exactly once: to the
//! seller's proceeds and back to the winner as change, or back to a loser.

use pinocchio::{
    cpi::{Seed, Signer},
    error::ProgramError,
    AccountView, Address, ProgramResult,
};
use rollup_kit::{
    account::{close_account, now},
    magicblock::Commit,
    seeds, Error as KitError, Reader,
};

use crate::{error::Error, opcode, reference::dump_px, state::*, token};

/// What `qty` token atoms cost at `px`, in USDC atoms, rounded up: the
/// seller is never paid less than the price. `None` when it does not fit.
pub fn cost(qty: u64, px: u64) -> Option<u64> {
    let product = u128::from(qty) * u128::from(px);
    u64::try_from(product.div_ceil(u128::from(PX_SCALE))).ok()
}

/// The smallest quantity a bid on a block of `block_qty` may be for.
pub fn min_bid_qty(block_qty: u64) -> u64 {
    (block_qty / MIN_BID_DIVISOR).max(1)
}

/// The winning entry: the highest price at or above `reserve_px` among bids
/// that have a price (a commit-and-reveal bid that was never revealed has
/// none). Entries are filled in arrival order and none leaves before
/// clearing, so the lowest index is the earliest bid and wins a tie.
pub fn best_bid(entries: &[Entry], reserve_px: u64) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (index, entry) in entries.iter().enumerate() {
        if entry.is_empty() || entry.px == 0 || entry.px < reserve_px {
            continue;
        }
        if best.is_none_or(|b| entry.px > entries[b].px) {
            best = Some(index);
        }
    }
    best
}

/// Domain tag of a bid commitment.
pub const COMMITMENT_TAG: &[u8] = b"broker-bid-v1";

/// What a commit-and-reveal bidder places instead of its price and
/// quantity: `sha256(tag || listing || bidder || px LE || qty LE || salt)`.
/// The listing and the bidder are part of it, so a commitment cannot be
/// copied to another auction or another bidder.
pub fn commitment(
    listing: &[u8; 32],
    bidder: &[u8; 32],
    px: u64,
    qty: u64,
    salt: &[u8; 32],
) -> [u8; 32] {
    sha256(&[
        COMMITMENT_TAG,
        listing,
        bidder,
        &px.to_le_bytes(),
        &qty.to_le_bytes(),
        salt,
    ])
}

#[cfg(target_os = "solana")]
fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut out = [0u8; 32];
    // SAFETY: `parts` is a valid slice of byte slices and `out` holds the
    // 32 bytes the syscall writes.
    unsafe {
        pinocchio::syscalls::sol_sha256(
            parts.as_ptr() as *const u8,
            parts.len() as u64,
            out.as_mut_ptr(),
        );
    }
    out
}

#[cfg(not(target_os = "solana"))]
fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

/// 9 `open_auction` (rollup; the agent): `[agent (s), config, mandate,
/// listing, book (w), ref, payer]` (the payer names the board's nonce,
/// writable in the private rollup, where it pays), data `index u8` (the
/// token's slot on the reference board), then in the private rollup `nonce
/// [8]` (random, not all zeros), which the book keeps.
///
/// Sets the reserve to `max(min_px, dump_px(block))` from a
/// reference at most `REF_MAX_AGE` seconds old. Bids are taken from now to
/// the deadline. In the private rollup the reserve and the bids go into the
/// listing's sealed `Bids` account, which this same instruction makes and
/// seals, so nothing derived from the reference is ever readable: see
/// `sealed::open_auction` for the accounts it adds.
pub fn open_auction(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [agent, config, mandate, listing, book, board, payer, rest @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let index = usize::from(data.u8()?);
    load_config(config, program_id)?;
    let m = load_mandate(mandate, program_id)?;
    if !agent.is_signer() || agent.address().to_bytes() != m.agent {
        return Err(Error::Unauthorized.into());
    }
    let l = load_listing(listing, program_id, false)?;
    let b = load_book_mut(book, program_id)?;
    if l.mandate != mandate.address().to_bytes() || b.listing != listing.address().to_bytes() {
        return Err(KitError::InvalidAccount.into());
    }
    let now = now()?;
    if l.status != listing_status::OPEN || b.phase != 0 || now >= l.deadline {
        return Err(Error::AuctionClosed.into());
    }
    if b.reserve_px != 0 || b.sealed != 0 {
        return Err(Error::AuctionOpen.into());
    }
    let board = load_ref(board, payer, program_id)?;
    let slot = board.slots.get(index).ok_or(Error::InvalidParameter)?;
    if slot.mint != m.mint {
        return Err(KitError::InvalidAccount.into());
    }
    if !slot.slot.is_fresh(now, REF_MAX_AGE) {
        return Err(Error::StaleRef.into());
    }
    let dump = dump_px(l.block_qty, slot.r_token, slot.r_usdc, slot.fee_bps)
        .ok_or(KitError::ArithmeticOverflow)?;
    let reserve = l.min_px.max(dump);
    b.opened_at = now;
    #[cfg(feature = "per")]
    if l.needs_seal() {
        let nonce = rollup_kit::magicblock::read_nonce(data)?;
        crate::sealed::open_auction(program_id, mandate, listing, book, payer, &nonce, l.reveal_until, reserve, rest)?;
        b.nonce = nonce;
        b.sealed = 1;
        return Ok(());
    }
    #[cfg(not(feature = "per"))]
    let _ = rest;
    b.reserve_px = reserve;
    Ok(())
}

/// 10 `place_bid` (rollup; the bidder): `[bidder (s), config, listing, book
/// (w), bidder_usdc (w), escrow (w), token_program]`, then in the private
/// rollup the listing's sealed `bids (w)`. Data for a direct listing `px
/// u64, qty u64`; for a commit-and-reveal listing `commitment [32], locked
/// u64`.
///
/// Before the deadline, one bid per bidder, at or above the mandate's
/// minimum price and the listing's minimum quantity, and in the private
/// rollup only on a sealed book. A direct bid locks the listing's
/// `bid_lock`, the same for every bid, and may cost no more than that
/// (`OverLock`), or its exact cost where the listing has none. The lock
/// moves into the escrow now. The reserve is not checked here: a refusal
/// would tell the bidder where it is.
pub fn place_bid(program_id: &Address, accounts: &[AccountView], data: &mut Reader) -> ProgramResult {
    let [bidder, config, listing, book, source, escrow, token_program, rest @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !bidder.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let state = load_config(config, program_id)?;
    if state.pause != 0 {
        return Err(Error::Paused.into());
    }
    crate::config::require_custody(state.rollup())?;
    token::check_program(token_program)?;
    let l = load_listing(listing, program_id, false)?;
    let b = load_book_mut(book, program_id)?;
    if b.listing != listing.address().to_bytes() || escrow.address().to_bytes() != b.escrow {
        return Err(KitError::InvalidAccount.into());
    }
    // An unsealed book is readable by anyone, the bid in it included.
    if l.needs_seal() && b.sealed == 0 {
        return Err(Error::NotSealed.into());
    }
    let Book { count, phase, sealed, nonce, entries, reserve_px, .. } = b;
    let (entries, reserve_px) = ledger(program_id, book, *sealed, nonce, entries, reserve_px, rest.first())?;
    let now = now()?;
    if l.status != listing_status::OPEN || *phase != 0 || *reserve_px == 0 || now >= l.deadline {
        return Err(Error::AuctionClosed.into());
    }
    let key = bidder.address().to_bytes();
    let overflow = ProgramError::from(KitError::ArithmeticOverflow);
    let entry = if l.mode == bid_mode::COMMIT_REVEAL {
        let commitment = data.key()?;
        let locked = data.u64()?;
        // A bid in the other mode's format has bytes left over.
        data.end()?;
        if commitment == [0; 32] {
            return Err(Error::InvalidParameter.into());
        }
        // At least what the smallest acceptable bid costs.
        if locked < cost(l.min_bid_qty, l.min_px).ok_or(overflow)? {
            return Err(Error::BelowMinimum.into());
        }
        Entry {
            bidder: key,
            locked,
            at: now,
            commitment,
            ..Entry::EMPTY
        }
    } else {
        let px = data.u64()?;
        let qty = data.u64()?;
        data.end()?;
        if px < l.min_px || qty < l.min_bid_qty {
            return Err(Error::BelowMinimum.into());
        }
        let cost = cost(qty, px).ok_or(overflow)?;
        let locked = match l.bid_lock {
            0 => cost,
            lock if cost <= lock => lock,
            _ => return Err(Error::OverLock.into()),
        };
        Entry {
            bidder: key,
            px,
            qty,
            locked,
            at: now,
            ..Entry::EMPTY
        }
    };
    if find(entries, &key).is_some() {
        return Err(Error::DuplicateBid.into());
    }
    let free = entries
        .iter()
        .position(Entry::is_empty)
        .ok_or(Error::BookFull)?;
    entries[free] = entry;
    *count += 1;
    token::transfer(source, escrow, bidder, entry.locked, &[])
}

/// 17 `reveal_bid` (commit-and-reveal listings; anyone who holds the
/// opening): `[listing, book (w)]`, data `bidder [32], px u64, qty u64, salt
/// [32]`.
///
/// Between the deadline and the end of the reveal window. The opening must
/// hash to the commitment, meet the minimum price and quantity, and cost no
/// more than the bid locked. A bid that is not revealed cannot win and is
/// refunded like any other.
pub fn reveal_bid(program_id: &Address, accounts: &[AccountView], data: &mut Reader) -> ProgramResult {
    let [listing, book, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let bidder = data.key()?;
    let px = data.u64()?;
    let qty = data.u64()?;
    let salt = data.key()?;
    let listing_key = listing.address().to_bytes();
    let l = load_listing(listing, program_id, false)?;
    let b = load_book_mut(book, program_id)?;
    if b.listing != listing_key {
        return Err(KitError::InvalidAccount.into());
    }
    if l.mode != bid_mode::COMMIT_REVEAL {
        return Err(Error::InvalidParameter.into());
    }
    let now = now()?;
    if l.status != listing_status::OPEN || b.phase != 0 || now >= l.reveal_until {
        return Err(Error::AuctionClosed.into());
    }
    if now < l.deadline {
        return Err(Error::AuctionOpen.into());
    }
    let index = find(&b.entries, &bidder).ok_or(Error::BadReveal)?;
    let entry = &mut b.entries[index];
    if entry.px != 0 || commitment(&listing_key, &bidder, px, qty, &salt) != entry.commitment {
        return Err(Error::BadReveal.into());
    }
    if px < l.min_px || qty < l.min_bid_qty {
        return Err(Error::BelowMinimum.into());
    }
    if cost(qty, px).is_none_or(|cost| cost > entry.locked) {
        return Err(Error::BadReveal.into());
    }
    entry.px = px;
    entry.qty = qty;
    Ok(())
}

/// `clear`'s one data byte in the form Hydra's crank sends: nothing to do is
/// not an error.
pub const QUIET: u8 = 1;
/// `close_book`'s data byte for scheduling the book's commit again.
pub const RETRY: u8 = 1;
/// `settle`'s and `close_book`'s data byte for sending a private listing's
/// eatas back again (`sealed::release_listing`, `sealed::release_escrow`).
pub const RELEASE: u8 = 2;

/// 11 `clear` (rollup; anyone, normally the crank): `[mandate, listing (w),
/// book (w)]`, then once a private listing's auction opened its sealed
/// `bids (w)`; data empty or `[QUIET]`.
///
/// From the deadline (the end of the reveal window for commit-and-reveal):
/// the best bid at or above the reserve wins `min(its quantity, the block)`
/// at its own price. A mandate that was cancelled, at any time, or that
/// expired, clears as unsold whatever the bids were.
///
/// Too early, or already cleared, is `AuctionOpen` or `AuctionClosed`, except
/// in the quiet form, which ends `Ok` and changes nothing. The crank sends
/// that form: Hydra retries a run that fails and parks the crank after ten
/// failures in a row, and on the local rollup the runs after the one that
/// cleared all failed with `AuctionClosed` until it parked the crank.
pub fn clear(program_id: &Address, accounts: &[AccountView], data: &mut Reader) -> ProgramResult {
    let [mandate, listing, book, rest @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let quiet = data.u8().is_ok_and(|flag| flag == QUIET);
    let not_due = |error: Error| if quiet { Ok(()) } else { Err(error.into()) };
    let m = load_mandate(mandate, program_id)?;
    let l = load_listing_mut(listing, program_id)?;
    let b = load_book_mut(book, program_id)?;
    if l.mandate != mandate.address().to_bytes() || b.listing != listing.address().to_bytes() {
        return Err(KitError::InvalidAccount.into());
    }
    if l.status != listing_status::OPEN {
        return not_due(Error::AuctionClosed);
    }
    let now = now()?;
    let ended = m.status == mandate_status::CANCELLED || now >= m.expiry;
    if !ended && now < l.reveal_until {
        return not_due(Error::AuctionOpen);
    }
    let Book { phase, sealed, nonce, winner: book_winner, entries, reserve_px, .. } = b;
    let (entries, reserve_px) = ledger(program_id, book, *sealed, nonce, entries, reserve_px, rest.first())?;
    let winner = if ended {
        None
    } else {
        best_bid(entries, *reserve_px)
    };
    match winner {
        Some(index) => {
            let entry = entries[index];
            l.winner = entry.bidder;
            l.clear_px = entry.px;
            l.clear_qty = entry.qty.min(l.block_qty);
            l.status = listing_status::CLEARED;
            *book_winner = entry.bidder;
        }
        None => l.status = listing_status::UNSOLD,
    }
    *phase = 1;
    // The reserve has done its work. It came from the reference board, so
    // it is not kept.
    *reserve_px = 0;
    Ok(())
}

/// 12 `settle` (rollup; anyone): `[config, payer (w), mandate, listing (w),
/// book (w), block_t (w), proceeds (w), escrow (w), winner_t (w),
/// winner_usdc (w), token_program]`, then for a delegated listing
/// `[magic_context (w), fee_vault (w), magic_program]`. In ephemeral custody
/// `[listing_custodian, book_custodian, bids (w), espl_program, block_eata,
/// proceeds_eata]` come before those three, `bids` being the listing's
/// sealed bids (read only for a cleared listing).
///
/// For a cleared listing in SPL custody: the winner's tokens go to its
/// associated token account, `ceil(clear_qty * clear_px / PX_SCALE)` of its
/// lock goes to the listing's proceeds and the rest of the lock back to its
/// associated USDC account. In ephemeral custody nothing is paid to the
/// winner here: its whole lock moves to the proceeds and its tokens stay in
/// the block, and `withdraw_listing` pays both to its token accounts on
/// mainnet. In the rollup the winner's accounts can be taken out of reach
/// (an undelegated eata's account is read-only there), and on the local
/// rollup a winner that undelegated its token eata after bidding made this
/// call fail ("Immutable") for everyone. The two winner accounts are still
/// named and checked; send them read-only in the rollup. For an unsold
/// listing nothing moves. Either way the listing is settled, and a
/// delegated listing is committed and handed back to mainnet with
/// `withdraw_listing` as the action that follows.
///
/// A delegated listing that is settled and still in the rollup, because
/// that commit never landed, takes the call again `COMMIT_RETRY_SECONDS`
/// later: nothing moves and only the listing's commit is scheduled once
/// more. In ephemeral custody the eatas' undelegations land in their own
/// Solana transactions (local rollup), and the rollup refuses to undelegate
/// again an eata already home, so the retry leaves them alone; one whose
/// undelegation did not land is sent again by the release form, data
/// `[RELEASE, mask]` (`sealed::release_listing`).
pub fn settle(program_id: &Address, accounts: &[AccountView], data: &mut Reader) -> ProgramResult {
    match data.u8().ok() {
        None => {}
        #[cfg(feature = "per")]
        Some(RELEASE) => return crate::sealed::release_listing(program_id, accounts, data.u8()?),
        Some(_) => return Err(Error::InvalidParameter.into()),
    }
    let [config, payer, mandate, listing, book, block_t, proceeds, escrow, winner_t, winner_usdc, token_program, rest @ ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_config(config, program_id)?;
    let m = load_mandate(mandate, program_id)?;
    let mandate_key = mandate.address().to_bytes();
    let listing_key = listing.address().to_bytes();
    let l = load_listing_mut(listing, program_id)?;
    if l.mandate != mandate_key {
        return Err(KitError::InvalidAccount.into());
    }
    let now = now()?;
    // The first settle, not a retry of its commit.
    #[cfg(feature = "per")]
    let first = l.status != listing_status::SETTLED;
    // In ephemeral custody the token accounts are the custodians', which
    // lead the accounts that follow and sign where the listing and the book
    // sign in SPL custody.
    #[cfg(feature = "per")]
    let (custodians, bids, rest) = match (l.custody, rest) {
        (custody_kind::EPHEMERAL, [seller, keeper, bids, rest @ ..]) => (
            Some((
                crate::sealed::Custodian::check(program_id, seller, listing.address(), &l.custody_nonce)?,
                crate::sealed::Custodian::check(program_id, keeper, book.address(), &l.custody_nonce)?,
            )),
            Some(bids),
            rest,
        ),
        (custody_kind::EPHEMERAL, _) => return Err(ProgramError::NotEnoughAccountKeys),
        _ => (None, None, rest),
    };
    #[cfg(not(feature = "per"))]
    let bids = None;
    match l.status {
        listing_status::CLEARED => {
            token::check_program(token_program)?;
            let b = load_book_mut(book, program_id)?;
            if b.listing != listing_key
                || block_t.address().to_bytes() != l.block_t
                || proceeds.address().to_bytes() != l.proceeds_account
                || escrow.address().to_bytes() != b.escrow
                || *winner_t.address() != token::canonical(&l.winner, &m.mint)
                || *winner_usdc.address() != token::canonical(&l.winner, &state.usdc_mint)
            {
                return Err(KitError::InvalidAccount.into());
            }
            let bb = [b.bump];
            let Book { count, sealed, nonce, entries, reserve_px, .. } = b;
            let (entries, _) = ledger(program_id, book, *sealed, nonce, entries, reserve_px, bids)?;
            let index = find(entries, &l.winner).ok_or(KitError::InvalidAccount)?;
            let pay = cost(l.clear_qty, l.clear_px).ok_or(KitError::ArithmeticOverflow)?;
            let locked = entries[index].locked;
            let change = locked.checked_sub(pay).ok_or(KitError::ArithmeticOverflow)?;
            entries[index] = Entry::EMPTY;
            *count -= 1;
            l.proceeds = pay;
            l.status = listing_status::SETTLED;

            let (n, lb) = (l.n.to_le_bytes(), [l.bump]);
            let listing_seeds = seeds!(LISTING_SEED, &mandate_key, &n, &lb);
            let book_seeds = seeds!(BOOK_SEED, &listing_key, &bb);
            let (seller, seller_seeds): (&AccountView, &[Seed]) = (listing, &listing_seeds);
            let (keeper, keeper_seeds): (&AccountView, &[Seed]) = (book, &book_seeds);
            #[cfg(feature = "per")]
            let custodian_seeds = custodians.as_ref().map(|(s, k)| (s.seeds(), k.seeds()));
            #[cfg(feature = "per")]
            let ((seller, seller_seeds), (keeper, keeper_seeds)) = match (&custodians, &custodian_seeds) {
                (Some((s, k)), Some((ss, ks))) => ((s.account, &ss[..]), (k.account, &ks[..])),
                _ => ((seller, seller_seeds), (keeper, keeper_seeds)),
            };
            let keeper_signer = [Signer::from(keeper_seeds)];
            if l.custody == custody_kind::EPHEMERAL {
                // The winner is paid on mainnet, by `withdraw_listing`.
                token::transfer(escrow, proceeds, keeper, locked, &keeper_signer)?;
            } else {
                token::transfer(
                    block_t,
                    winner_t,
                    seller,
                    l.clear_qty,
                    &[Signer::from(seller_seeds)],
                )?;
                token::transfer(escrow, proceeds, keeper, pay, &keeper_signer)?;
                token::transfer(escrow, winner_usdc, keeper, change, &keeper_signer)?;
                l.delivered = 1;
            }
        }
        listing_status::UNSOLD => l.status = listing_status::SETTLED,
        // Settled and still in the rollup: the commit that hands the listing
        // back did not land. It may be scheduled again, a minute apart, so
        // nothing is stuck and nobody can run up the payer's fees.
        listing_status::SETTLED
            if l.delegated != 0
                && now.saturating_sub(l.committed_at) >= COMMIT_RETRY_SECONDS => {}
        _ => return Err(Error::NotCleared.into()),
    }
    if l.delegated == 0 {
        return Ok(());
    }
    l.committed_at = now;
    let p = load_payer(payer, program_id)?;
    p.commits += 1;
    let pb = [p.bump];
    let payer_seeds = seeds!(PAYER_SEED, &pb);
    let payer_signer = Signer::from(&payer_seeds);
    #[cfg(feature = "per")]
    if let Some((seller, _)) = &custodians {
        // The tokens leave the rollup with the listing. The withdrawal on
        // mainnet needs more accounts than an action carries, so it is not
        // scheduled here: see `sealed.rs`.
        let (mint, usdc) = (Address::new_from_array(m.mint), Address::new_from_array(state.usdc_mint));
        let rest = crate::sealed::release_custody(seller, &[(block_t, &mint, first), (proceeds, &usdc, first)], rest)?;
        return Commit::parse(rest, payer, &state.validator)?.commit_and_undelegate(
            listing,
            None,
            &payer_signer,
        );
    }
    let commit = Commit::parse(rest, payer, &state.validator)?;
    let (vault_t, vault_usdc, agent, block, paid) = (
        Address::new_from_array(m.vault_t),
        Address::new_from_array(m.vault_usdc),
        Address::new_from_array(m.agent),
        Address::new_from_array(l.block_t),
        Address::new_from_array(l.proceeds_account),
    );
    commit.commit_and_undelegate_with_action(
        listing,
        &payer_signer,
        program_id,
        &[opcode::WITHDRAW_LISTING],
        &[
            (mandate.address(), true),
            (listing.address(), true),
            (&vault_t, true),
            (&vault_usdc, true),
            (&block, true),
            (&paid, true),
            (&agent, true),
            (&pinocchio_token::ID, false),
        ],
    )
}

/// 13 `claim_refund` (rollup; anyone, paid to the bidder): `[book (w),
/// escrow (w), bidder_usdc (w), token_program]`, then in ephemeral custody
/// `[book_custodian, bids (w)]` (the listing's sealed bids); data `bidder
/// [32]`.
///
/// Once the auction is cleared, returns a losing bid's whole lock to the
/// bidder's associated USDC account and frees its entry. The winner's lock
/// is spent by `settle` instead.
pub fn claim_refund(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [book, escrow, destination, token_program, rest @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let bidder = data.key()?;
    token::check_program(token_program)?;
    let b = load_book_mut(book, program_id)?;
    if b.phase == 0 {
        return Err(Error::NotCleared.into());
    }
    let (listing_key, bb, winner) = (b.listing, [b.bump], b.winner);
    #[cfg(feature = "per")]
    let custody_nonce = b.custody_nonce;
    let Book { count, sealed, nonce, entries, reserve_px, escrow: escrow_key, .. } = b;
    let (entries, _) = ledger(program_id, book, *sealed, nonce, entries, reserve_px, rest.get(1))?;
    let index = find(entries, &bidder).ok_or(Error::NothingToRefund)?;
    if bidder == winner {
        return Err(Error::NothingToRefund.into());
    }
    if escrow.address().to_bytes() != *escrow_key
        || *destination.address() != token::canonical(&bidder, &token::mint_of(escrow)?)
    {
        return Err(KitError::InvalidAccount.into());
    }
    let locked = entries[index].locked;
    entries[index] = Entry::EMPTY;
    *count -= 1;
    let book_seeds = seeds!(BOOK_SEED, &listing_key, &bb);
    let (keeper, seeds): (&AccountView, &[Seed]) = (book, &book_seeds);
    // An escrow the book does not own is in ephemeral custody, its
    // custodian's: the book records no custody kind, the escrow's own
    // authority tells.
    #[cfg(feature = "per")]
    let custodian = match rest {
        _ if token::authority_of(escrow)? == book.address().to_bytes() => None,
        [custody, ..] => Some(crate::sealed::Custodian::check(program_id, custody, book.address(), &custody_nonce)?),
        [] => return Err(ProgramError::NotEnoughAccountKeys),
    };
    #[cfg(feature = "per")]
    let custodian_seeds = custodian.as_ref().map(|c| c.seeds());
    #[cfg(feature = "per")]
    let (keeper, seeds): (&AccountView, &[Seed]) = match (&custodian, &custodian_seeds) {
        (Some(c), Some(s)) => (c.account, s),
        _ => (keeper, seeds),
    };
    #[cfg(not(feature = "per"))]
    let _ = rest;
    token::transfer(escrow, destination, keeper, locked, &[Signer::from(seeds)])
}

/// 16 `close_book` (anyone): `[config, payer (w), mandate, listing, book
/// (w), escrow (w), sink (w), agent (w), token_program]`, then in ephemeral
/// custody `[book_custodian]`, then for a delegated book that is still in
/// the rollup `[espl_program, escrow_eata]` (ephemeral custody only) and
/// `[magic_context (w), fee_vault (w), magic_program]`, and on mainnet in
/// ephemeral custody the accounts `sealed::exit_escrow` takes. The call in the
/// rollup does not use the sink or the agent: send them read-only there,
/// because the rollup refuses a transaction that leaves a writable account
/// it does not hold changed, and refused a writable sink on the local
/// rollup ("Immutable account ... has been modified").
///
/// For a cleared book with no bid left. A delegated book takes two calls:
/// the first, in the rollup, schedules the commit that hands the book back
/// (it holds nothing derived from the reference board by then: `clear`
/// zeroed the reserve); the second, on mainnet, closes it. A book that
/// was never delegated closes in one. If the first call's commit does not
/// land, the retry form, data `[RETRY]`, schedules it again
/// `COMMIT_RETRY_SECONDS` after the last (without it every later call took
/// the path for mainnet and the book stayed in the rollup); in ephemeral
/// custody the escrow's eata lands on its own and, if its undelegation did
/// not, is sent again by the release form, data `[RELEASE]`
/// (`sealed::release_escrow`). Closing sweeps anything a stranger
/// left in the escrow to `sink` (the mandate's USDC vault, or the owner's
/// associated USDC account once the mandate is closed) and returns the rent
/// of the escrow and the book to the agent that paid it. In ephemeral
/// custody the escrow's eata is emptied into the escrow first and closed,
/// its rent to the agent too.
pub fn close_book(program_id: &Address, accounts: &[AccountView], data: &mut Reader) -> ProgramResult {
    let retry = match data.u8().ok() {
        None => false,
        Some(RETRY) => true,
        #[cfg(feature = "per")]
        Some(RELEASE) => return crate::sealed::release_escrow(program_id, accounts),
        Some(_) => return Err(Error::InvalidParameter.into()),
    };
    let [config, payer, mandate, listing, book, escrow, sink, agent, token_program, rest @ ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_config(config, program_id)?;
    let b = load_book_mut(book, program_id)?;
    if b.listing != listing.address().to_bytes() {
        return Err(KitError::InvalidAccount.into());
    }
    if b.phase == 0 {
        return Err(Error::NotCleared.into());
    }
    if b.count != 0 {
        return Err(Error::BookNotEmpty.into());
    }
    if b.delegated != 0 && (b.released == 0 || retry) {
        let now = now()?;
        let first = b.released == 0;
        if !first && now.saturating_sub(b.released_at) < COMMIT_RETRY_SECONDS {
            return Err(Error::NotCleared.into());
        }
        b.released = 1;
        b.released_at = now;
        let p = load_payer(payer, program_id)?;
        p.commits += 1;
        let pb = [p.bump];
        let payer_seeds = seeds!(PAYER_SEED, &pb);
        let payer_signer = Signer::from(&payer_seeds);
        #[cfg(feature = "per")]
        let rest = match (load_listing(listing, program_id, true)?.custody, rest) {
            (custody_kind::EPHEMERAL, [custody, rest @ ..]) => {
                let keeper = crate::sealed::Custodian::check(program_id, custody, book.address(), &b.custody_nonce)?;
                let usdc = Address::new_from_array(state.usdc_mint);
                crate::sealed::release_custody(&keeper, &[(escrow, &usdc, first)], rest)?
            }
            (custody_kind::EPHEMERAL, []) => return Err(ProgramError::NotEnoughAccountKeys),
            _ => rest,
        };
        return Commit::parse(rest, payer, &state.validator)?.commit_and_undelegate(
            book,
            None,
            &payer_signer,
        );
    }
    token::check_program(token_program)?;
    // The listing's mainnet copy names the mandate, whoever holds it now.
    let l = load_listing(listing, program_id, true)?;
    if l.mandate != mandate.address().to_bytes() {
        return Err(KitError::InvalidAccount.into());
    }
    let m = load_mandate(mandate, program_id)?;
    if escrow.address().to_bytes() != b.escrow || agent.address().to_bytes() != m.agent {
        return Err(KitError::InvalidAccount.into());
    }
    let (listing_key, bb) = (b.listing, [b.bump]);
    let book_seeds = seeds!(BOOK_SEED, &listing_key, &bb);
    let (keeper, seeds): (&AccountView, &[Seed]) = (book, &book_seeds);
    #[cfg(feature = "per")]
    let custodian = match (l.custody, rest) {
        (custody_kind::EPHEMERAL, [custody, rest @ ..]) => {
            let keeper = crate::sealed::Custodian::check(program_id, custody, book.address(), &b.custody_nonce)?;
            crate::sealed::exit_escrow(&keeper, escrow, token_program, agent, b.delegated != 0, rest)?;
            Some(keeper)
        }
        (custody_kind::EPHEMERAL, []) => return Err(ProgramError::NotEnoughAccountKeys),
        _ => None,
    };
    #[cfg(feature = "per")]
    let custodian_seeds = custodian.as_ref().map(|c| c.seeds());
    #[cfg(feature = "per")]
    let (keeper, seeds): (&AccountView, &[Seed]) = match (&custodian, &custodian_seeds) {
        (Some(c), Some(s)) => (c.account, s),
        _ => (keeper, seeds),
    };
    #[cfg(not(feature = "per"))]
    let _ = rest;
    let signer = [Signer::from(seeds)];
    let residual = token::amount(escrow)?;
    if residual > 0 {
        let expected = if m.status == mandate_status::CLOSED {
            token::canonical(&m.owner, &token::mint_of(escrow)?)
        } else {
            Address::new_from_array(m.vault_usdc)
        };
        if *sink.address() != expected {
            return Err(KitError::InvalidAccount.into());
        }
        token::transfer(escrow, sink, keeper, residual, &signer)?;
    }
    token::close(escrow, agent, keeper, &signer)?;
    close_account(book, agent)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    fn bid(tag: u8, px: u64, qty: u64) -> Entry {
        Entry {
            bidder: [tag; 32],
            px,
            qty,
            locked: cost(qty, px).unwrap(),
            at: 0,
            commitment: [0; 32],
        }
    }

    fn book(bids: &[Entry]) -> [Entry; MAX_BIDS] {
        let mut entries = [Entry::EMPTY; MAX_BIDS];
        entries[..bids.len()].copy_from_slice(bids);
        entries
    }

    #[test]
    fn cost_rounds_up_to_the_next_usdc_atom() {
        // 1 token (1e9 atoms) at 2.5 USDC.
        assert_eq!(cost(1_000_000_000, 2_500_000), Some(2_500_000));
        // One atom of a token priced at 1 USDC still costs one atom of USDC.
        assert_eq!(cost(1, 1_000_000), Some(1));
        assert_eq!(cost(1_000, 1_000_000), Some(1));
        assert_eq!(cost(1_001, 1_000_000), Some(2));
        // Exact multiples are not rounded.
        assert_eq!(cost(2_000, 1_000_000), Some(2));
        assert_eq!(cost(0, 1_000_000), Some(0));
        assert_eq!(cost(7, 0), Some(0));
    }

    #[test]
    fn cost_never_pays_the_seller_less_than_the_price() {
        for (qty, px) in [
            (1u64, 1u64),
            (3, 333_333_333),
            (999_999_999, 1),
            (123_456_789_012, 987_654),
            (u64::MAX / PX_SCALE, PX_SCALE),
        ] {
            let paid = u128::from(cost(qty, px).unwrap());
            let owed = u128::from(qty) * u128::from(px);
            assert!(paid * u128::from(PX_SCALE) >= owed, "{qty} at {px}");
            // And never a whole atom more than that takes.
            assert!(paid == 0 || (paid - 1) * u128::from(PX_SCALE) < owed);
        }
    }

    #[test]
    fn cost_refuses_what_does_not_fit() {
        assert_eq!(cost(u64::MAX, u64::MAX), None);
        assert_eq!(cost(u64::MAX, PX_SCALE), Some(u64::MAX));
        assert_eq!(cost(u64::MAX, PX_SCALE + 1), None);
    }

    #[test]
    fn a_partial_fill_costs_no_more_than_the_bid_locked() {
        // The lock is the cost of the whole bid; clearing fills at most that
        // quantity at the same price, so the change is never negative.
        for (qty, px, filled) in [(1_000u64, 1_500_001u64, 999u64), (7, 3, 7), (10, 1, 1)] {
            assert!(cost(filled, px).unwrap() <= cost(qty, px).unwrap());
        }
    }

    #[test]
    fn the_minimum_bid_is_a_sixteenth_of_the_block_and_never_zero() {
        assert_eq!(min_bid_qty(1_600), 100);
        assert_eq!(min_bid_qty(1_615), 100);
        assert_eq!(min_bid_qty(15), 1);
        assert_eq!(min_bid_qty(1), 1);
        assert_eq!(min_bid_qty(u64::MAX), u64::MAX / 16);
    }

    #[test]
    fn the_highest_price_at_or_above_the_reserve_wins() {
        let entries = book(&[bid(1, 900, 10), bid(2, 1_200, 10), bid(3, 1_100, 10)]);
        assert_eq!(best_bid(&entries, 1_000), Some(1));
        // Exactly at the reserve counts.
        assert_eq!(best_bid(&entries, 1_200), Some(1));
        assert_eq!(best_bid(&entries, 1_201), None);
        // Quantity plays no part.
        let entries = book(&[bid(1, 1_000, 1_000_000), bid(2, 1_001, 1)]);
        assert_eq!(best_bid(&entries, 1), Some(1));
    }

    #[test]
    fn the_earliest_bid_wins_a_tie() {
        let entries = book(&[bid(1, 1_000, 5), bid(2, 1_500, 5), bid(3, 1_500, 50)]);
        assert_eq!(best_bid(&entries, 1_000), Some(1));
    }

    #[test]
    fn empty_books_and_unrevealed_bids_do_not_win() {
        assert_eq!(best_bid(&book(&[]), 0), None);
        // A commit-and-reveal bid that was never opened has no price.
        let mut hidden = bid(1, 0, 0);
        hidden.locked = 1_000_000;
        hidden.commitment = [9; 32];
        let entries = book(&[hidden, bid(2, 1_000, 5)]);
        assert_eq!(best_bid(&entries, 0), Some(1));
        assert_eq!(best_bid(&book(&[hidden]), 0), None);
        // A freed slot between two bids is skipped.
        let mut entries = book(&[bid(1, 2_000, 5), bid(2, 1_000, 5), bid(3, 1_500, 5)]);
        entries[0] = Entry::EMPTY;
        assert_eq!(best_bid(&entries, 1_000), Some(2));
    }

    #[test]
    fn a_commitment_binds_every_field() {
        let (listing, bidder, salt) = ([1u8; 32], [2u8; 32], [3u8; 32]);
        let base = commitment(&listing, &bidder, 1_000, 50, &salt);
        let others: Vec<[u8; 32]> = [
            commitment(&[9; 32], &bidder, 1_000, 50, &salt),
            commitment(&listing, &[9; 32], 1_000, 50, &salt),
            commitment(&listing, &bidder, 1_001, 50, &salt),
            commitment(&listing, &bidder, 1_000, 51, &salt),
            commitment(&listing, &bidder, 1_000, 50, &[9; 32]),
            // Price and quantity are not interchangeable.
            commitment(&listing, &bidder, 50, 1_000, &salt),
        ]
        .into();
        assert!(others.iter().all(|other| *other != base));
        assert_eq!(base, commitment(&listing, &bidder, 1_000, 50, &salt));
        // sha256("broker-bid-v1" || 0x01*32 || 0x02*32 || 1000 LE || 50 LE
        // || 0x03*32), fixed here so the client and the agent can check
        // their own implementation against the same bytes.
        let hex: std::string::String = base.iter().map(|b| std::format!("{b:02x}")).collect();
        assert_eq!(hex, COMMITMENT_HEX);
    }

    const COMMITMENT_HEX: &str =
        "164e518674c974a6f0185bf13fb53024e229806c16aad86a48d8ca2103e13587";
}
