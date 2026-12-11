#![cfg(feature = "runtime-tests")]
//! The block sale against the built `broker.so` in local mode: listing, the
//! reference board, the hidden reserve, bids, clearing, settlement, refunds
//! and closing, for direct bids and for commit-and-reveal.

mod common;
use common::*;

const BLOCK: u64 = 400 * TOKEN;
/// `dump_px` of 400 tokens against the default quote: 10,000 tokens and
/// 10,000 dollars with a 0.30% fee.
const RESERVE: u64 = 958_653;

/// A local world with one mandate of 1,000 tokens.
fn setup() -> (World, Keypair, Address) {
    let mut world = World::local();
    let (owner, m) = world.owner_with_mandate(11, Terms::default());
    (world, owner, m)
}

/// The same with a block of 400 tokens listed for five minutes and the
/// auction open.
fn auction() -> (World, Keypair, Address, Address) {
    let (mut world, owner, m) = setup();
    let l = world.list(&m, BLOCK, 5);
    world.open(&m, &l);
    (world, owner, m, l)
}

fn stranger(world: &mut World) -> Keypair {
    world.env.funded(Keypair::new())
}

/// Moves the clock to the listing's clearing time.
fn to_clearing(world: &mut World, l: &Address) {
    let at = world.listing_state(l).reveal_until;
    world.env.set_time(at);
}

#[test]
fn list_block_moves_the_block_out_of_the_vault() {
    let (mut world, _owner, m) = setup();
    let deadline = world.now() + 5 * MINUTE;
    let l = world.list(&m, BLOCK, 5);

    let state = world.listing_state(&l);
    assert_eq!((state.mandate, state.n), (m.to_bytes(), 0));
    assert_eq!(
        (state.block_qty, state.min_px, state.min_bid_qty),
        (BLOCK, Terms::default().min_px, 25 * TOKEN)
    );
    assert_eq!((state.deadline, state.reveal_until), (deadline, deadline));
    assert_eq!(
        (state.status, state.mode, state.custody, state.delegated, state.withdrawn),
        (listing_status::OPEN, bid_mode::DIRECT, custody_kind::SPL, 0, 0)
    );
    assert_eq!((state.winner, state.clear_px, state.clear_qty, state.proceeds), ([0; 32], 0, 0, 0));
    assert_eq!(
        (state.block_t, state.proceeds_account),
        (block_t(&l).to_bytes(), proceeds(&l).to_bytes())
    );
    let b = world.book_state(&l);
    assert_eq!((b.listing, b.escrow), (l.to_bytes(), escrow(&l).to_bytes()));
    assert_eq!((b.count, b.phase, b.reserve_px, b.delegated), (0, 0, 0, 0));
    assert!(b.entries.iter().all(Entry::is_empty));

    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 600 * TOKEN);
    assert_eq!(world.env.token_balance(&block_t(&l)), BLOCK);
    assert_eq!(world.env.token_balance(&proceeds(&l)), 0);
    assert_eq!(world.env.token_balance(&escrow(&l)), 0);
    // The listing owns the block and the proceeds, the book owns the escrow.
    assert_eq!(world.token_authority(&block_t(&l)), l);
    assert_eq!(world.token_authority(&proceeds(&l)), l);
    assert_eq!(world.token_authority(&escrow(&l)), book(&l));

    let mandate = world.mandate_state(&m);
    assert_eq!(
        (mandate.status, mandate.live, mandate.listings, mandate.qty_sold),
        (mandate_status::LISTED, 1, 1, 0)
    );
}

#[test]
fn only_the_agent_lists_and_only_inside_the_mandate() {
    let (mut world, owner, m) = setup();
    let agent = world.agent.insecure_clone();
    let now = world.now();
    let deadline = now + 5 * MINUTE;
    // Not even the owner lists: the agent key is the one the policy names.
    assert_err(world.list_as(&owner, &m, BLOCK, deadline), Error::Unauthorized);
    let mallory = stranger(&mut world);
    assert_err(world.list_as(&mallory, &m, BLOCK, deadline), Error::Unauthorized);

    assert_err(world.list_as(&agent, &m, 0, deadline), Error::InvalidParameter);
    assert_err(
        world.list_as(&agent, &m, 1_000 * TOKEN + 1, deadline),
        Error::BlockTooLarge,
    );
    // A deadline that is not ahead, or an auction that could not clear
    // before the mandate expires.
    let expiry = world.mandate_state(&m).expiry;
    for bad in [now, now - 1, expiry, expiry + 1] {
        assert_err(world.list_as(&agent, &m, BLOCK, bad), Error::InvalidParameter);
    }
    // An auction runs for a day at most.
    assert_err(
        world.list_as(&agent, &m, BLOCK, now + MAX_AUCTION_SECONDS + 1),
        Error::InvalidParameter,
    );
    world.pause(1);
    assert_err(world.list_as(&agent, &m, BLOCK, deadline), Error::Paused);
    world.pause(0);
    assert_eq!(world.mandate_state(&m).listings, 0, "nothing was listed");
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 1_000 * TOKEN);

    // The whole mandate can be one block, for a whole day.
    world
        .list_as(&agent, &m, 1_000 * TOKEN, now + MAX_AUCTION_SECONDS)
        .unwrap();
    // One block at a time.
    assert_err(world.list_as(&agent, &m, TOKEN, deadline), Error::ListingLive);
}

#[test]
fn list_block_refuses_accounts_that_are_not_the_mandate_own() {
    let (mut world, _owner, m) = setup();
    let (_other, m2) = world.owner_with_mandate(12, Terms::default());
    let agent = world.agent.insecure_clone();
    let deadline = world.now() + 5 * MINUTE;
    let good = world.list_ix(&agent.pubkey(), &m, BLOCK, deadline);
    let l = listing(&m, 0);
    let l2 = listing(&m2, 0);
    for (index, wrong) in [
        (3, w(l2)),                    // another mandate's listing address
        (4, w(book(&l2))),             // another listing's book
        (5, w(vault(&m2, &MINT))),     // another mandate's vault
        (5, w(vault(&m, &USDC))),      // this mandate's other vault
        (6, w(block_t(&l2))),          // token accounts of another listing
        (7, w(proceeds(&l2))),
        (8, w(escrow(&l2))),
        (6, w(proceeds(&l))),          // or this one's in the wrong places
        (9, r(USDC)),                  // the wrong mint
        (10, r(MINT)),
        (11, r(SYSTEM)),               // not the token program
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send(bad, &[&agent]), KitError::InvalidAccount);
    }
    assert!(!world.env.exists(&l) && !world.env.exists(&book(&l)));
    world.env.send(good, &[&agent]).expect("list_block");
}

#[test]
fn an_auction_must_be_able_to_clear_before_the_mandate_expires() {
    let mut world = World::local();
    let short = Terms {
        lifetime: 2 * HOUR,
        ..Terms::default()
    };
    let (_owner, m) = world.owner_with_mandate(11, short);
    let agent = world.agent.insecure_clone();
    let expiry = world.mandate_state(&m).expiry;
    for bad in [expiry, expiry + 1] {
        assert_err(
            world.list_as(&agent, &m, BLOCK, bad),
            Error::InvalidParameter,
        );
    }
    // The last second before it is enough.
    world.list_as(&agent, &m, BLOCK, expiry - 1).unwrap();
}

#[test]
fn an_expired_mandate_takes_no_listing() {
    let (mut world, _owner, m) = setup();
    let agent = world.agent.insecure_clone();
    let expiry = world.mandate_state(&m).expiry;
    world.env.set_time(expiry);
    assert_err(
        world.list_as(&agent, &m, BLOCK, expiry + MINUTE),
        Error::MandateExpired,
    );
}

#[test]
fn delegating_is_only_a_check_in_local_mode() {
    let (mut world, owner, m) = setup();
    let l = world.list(&m, BLOCK, 5);
    assert_err(world.delegate_as(&owner, &m, &l), Error::Unauthorized);
    let agent = world.agent.insecure_clone();
    world.delegate_as(&agent, &m, &l).unwrap();
    assert_eq!(world.env.owner(&l), Some(ID), "nothing is delegated");
    assert_eq!(world.listing_state(&l).delegated, 0);
    assert_eq!(world.book_state(&l).delegated, 0);
}

#[test]
fn only_the_reporter_creates_and_posts_the_reference() {
    let mut world = World::new();
    world.init(LOCAL, bid_mode::DIRECT, 0).unwrap();
    let mallory = stranger(&mut world);
    assert_err(world.init_ref_as(&mallory), Error::Unauthorized);
    world.init_ref().unwrap();
    assert_err(world.init_ref(), KitError::AlreadyInitialized);
    assert_eq!(world.env.data(&ref_board()).len(), size_of::<RefBoard>());

    let now = world.now();
    assert_err(world.post_as(&mallory, Quote::new(), now), Error::Unauthorized);
    let agent = world.agent.insecure_clone();
    assert_err(world.post_as(&agent, Quote::new(), now), Error::Unauthorized);

    let quote = Quote { confidence: 1_000, ..Quote::new() };
    let reporter = world.reporter.insecure_clone();
    world.post_as(&reporter, quote, now).unwrap();
    let board = world.env.get::<RefBoard>(&ref_board());
    let slot = board.slots[0];
    assert_eq!(slot.mint, MINT.to_bytes());
    assert_eq!(
        slot.slot,
        Slot { value: PX as i64, confidence: 1_000, publish_time: now, sequence: 1 }
    );
    assert_eq!(
        (slot.r_token, slot.r_usdc, slot.fee_bps),
        (10_000 * TOKEN, 10_000 * USD, 30)
    );
    assert!(board.slots[1..].iter().all(|s| s.mint == [0; 32]));
}

/// One board at a time: a second `init_ref` is refused while the board at
/// the payer's nonce exists, whatever nonce it asks for, and the board it
/// names must be that one. Only a board that is gone (a rollup restart may
/// drop an ephemeral account; none was seen to locally) is made again, at a
/// fresh nonce, since the old one is public. Readers follow the payer.
#[test]
fn a_lost_board_is_made_again_at_a_fresh_nonce() {
    let mut world = World::local();
    let reporter = world.reporter.insecure_clone();
    let fresh = [2; 8];
    assert_err(world.init_ref_at(&reporter, fresh), KitError::AlreadyInitialized);
    let mut wrong = world.init_ref_ix(&reporter.pubkey(), fresh);
    wrong.accounts[7] = r(ref_at(&[3; 8]));
    assert_err(world.env.send(wrong, &[&reporter]), KitError::InvalidAccount);
    let mut short = world.init_ref_ix(&reporter.pubkey(), fresh);
    short.accounts.truncate(7);
    assert_err(world.env.send(short, &[&reporter]), ProgramError::NotEnoughAccountKeys);

    world.env.svm.set_account(ref_board(), Default::default()).unwrap();
    world.init_ref_at(&reporter, fresh).expect("made again at a fresh nonce");
    assert_eq!(world.env.get::<Payer>(&payer_pda()).ref_nonce, fresh);
    world.advance(1);
    let now = world.now();
    let to = |board: Address| vec![rs(reporter.pubkey()), r(config()), w(board), r(payer_pda())];
    let post = World::post_data(&Quote::new(), now);
    world.env.send(world.env.ix(post.clone(), to(ref_at(&fresh))), &[&reporter]).expect("a post to the new board");
    assert_err(world.env.send(world.env.ix(post, to(ref_board())), &[&reporter]), KitError::InvalidAccount);
}

#[test]
fn a_reference_post_is_held_to_the_caps() {
    let mut world = World::local();
    let reporter = world.reporter.insecure_clone();
    world.advance(1);
    let now = world.now();
    let post = |world: &mut World, quote: Quote, at: i64| world.post_as(&reporter, quote, at);
    // One second after the last post the price may move 1.2%.
    assert_err(
        post(&mut world, Quote { mid_px: 1_012_001, ..Quote::new() }, now),
        KitError::MoveTooLarge,
    );
    assert_err(
        post(&mut world, Quote { mid_px: 987_999, ..Quote::new() }, now),
        KitError::MoveTooLarge,
    );
    // Confidence up to 5% of the price.
    assert_err(
        post(&mut world, Quote { confidence: 50_001, ..Quote::new() }, now),
        KitError::ConfidenceTooWide,
    );
    // Not after the previous post, or more than two seconds ahead.
    assert_err(post(&mut world, Quote::new(), now - 1), KitError::StalePost);
    assert_err(post(&mut world, Quote::new(), now + 3), KitError::StalePost);
    assert_err(
        post(&mut world, Quote { mid_px: 0, ..Quote::new() }, now),
        KitError::InvalidValue,
    );
    for bad in [
        Quote { mid_px: u64::MAX, ..Quote::new() },
        Quote { index: REF_SLOTS as u8, ..Quote::new() },
        Quote { mint: SYSTEM, ..Quote::new() },
        Quote { r_token: 0, ..Quote::new() },
        Quote { r_usdc: 0, ..Quote::new() },
        Quote { fee_bps: 10_000, ..Quote::new() },
    ] {
        assert_err(post(&mut world, bad, now), Error::InvalidParameter);
    }
    assert_eq!(world.env.get::<RefBoard>(&ref_board()).slots[0].slot.sequence, 1);

    let edge = Quote { mid_px: 1_012_000, confidence: 50_600, r_usdc: 9_000 * USD, ..Quote::new() };
    post(&mut world, edge, now).unwrap();
    let slot = world.env.get::<RefBoard>(&ref_board()).slots[0];
    assert_eq!((slot.slot.value, slot.slot.sequence, slot.r_usdc), (1_012_000, 2, 9_000 * USD));
}

#[test]
fn a_slot_takes_another_token_only_once_its_value_is_stale() {
    let mut world = World::local();
    let reporter = world.reporter.insecure_clone();
    let other = Address::new_from_array([77; 32]);
    // Fifty times the price: far beyond any move cap.
    let quote = Quote { mint: other, mid_px: 50 * PX, ..Quote::new() };
    world.advance(1);
    assert_err(
        world.post_as(&reporter, quote, world.now()),
        Error::InvalidParameter,
    );
    // Another slot is free at once.
    world
        .post_as(&reporter, Quote { index: 1, ..quote }, world.now())
        .unwrap();
    // Slot 0 can change hands once its value can no longer open an auction.
    let published = world.env.get::<RefBoard>(&ref_board()).slots[0].slot.publish_time;
    world.env.set_time(published + REF_MAX_AGE);
    assert_err(
        world.post_as(&reporter, quote, world.now()),
        Error::InvalidParameter,
    );
    world.env.set_time(published + REF_MAX_AGE + 1);
    world.post_as(&reporter, quote, world.now()).unwrap();
    let slot = world.env.get::<RefBoard>(&ref_board()).slots[0];
    assert_eq!(
        (slot.mint, slot.slot.value, slot.slot.sequence),
        (other.to_bytes(), 50 * PX as i64, 1)
    );
}

#[test]
fn open_auction_sets_the_hidden_reserve_from_the_reference() {
    let (mut world, _owner, m) = setup();
    let l = world.list(&m, BLOCK, 5);
    world.open(&m, &l);
    let b = world.book_state(&l);
    assert_eq!(
        dump_px(BLOCK, 10_000 * TOKEN, 10_000 * USD, 30),
        Some(RESERVE),
        "what the pool would pay for the block"
    );
    assert_eq!((b.reserve_px, b.opened_at), (RESERVE, world.now()));

    // A mandate whose minimum is above the dump price keeps its minimum.
    let (_other, m2) = world.owner_with_mandate(12, Terms { min_px: PX, ..Terms::default() });
    let l2 = world.list(&m2, BLOCK, 5);
    world.open(&m2, &l2);
    assert_eq!(world.book_state(&l2).reserve_px, PX);
}

#[test]
fn open_auction_refusals() {
    let (mut world, owner, m) = setup();
    let (_other, m2) = world.owner_with_mandate(12, Terms::default());
    let l = world.list(&m, BLOCK, 5);
    let l2 = world.list(&m2, BLOCK, 5);
    let agent = world.agent.insecure_clone();
    world.post(Quote::new());
    assert_err(world.open_as(&owner, &m, &l, 0), Error::Unauthorized);
    // An empty slot, a slot of another token, a slot that does not exist.
    world.post(Quote { index: 2, mint: Address::new_from_array([77; 32]), ..Quote::new() });
    assert_err(world.open_as(&agent, &m, &l, 1), KitError::InvalidAccount);
    assert_err(world.open_as(&agent, &m, &l, 2), KitError::InvalidAccount);
    assert_err(
        world.open_as(&agent, &m, &l, REF_SLOTS as u8),
        Error::InvalidParameter,
    );
    // A listing with the wrong mandate, or with another listing's book.
    assert_err(world.open_as(&agent, &m2, &l, 0), KitError::InvalidAccount);
    let crossed = world.env.ix(
        vec![OPEN_AUCTION, 0],
        vec![rs(agent.pubkey()), r(config()), r(m), r(l), w(book(&l2)), r(ref_board()), r(payer_pda())],
    );
    assert_err(world.env.send(crossed, &[&agent]), KitError::InvalidAccount);
    // Something that is not the reference board.
    let no_board = world.env.ix(
        vec![OPEN_AUCTION, 0],
        vec![rs(agent.pubkey()), r(config()), r(m), r(l), w(book(&l)), r(config()), r(payer_pda())],
    );
    assert_err(world.env.send(no_board, &[&agent]), KitError::InvalidAccount);

    // The reference is good for 120 seconds and not one more.
    let published = world.env.get::<RefBoard>(&ref_board()).slots[0].slot.publish_time;
    world.env.set_time(published + REF_MAX_AGE + 1);
    assert_err(world.open_as(&agent, &m, &l, 0), Error::StaleRef);
    assert_eq!(world.book_state(&l).reserve_px, 0);
    world.env.set_time(published + REF_MAX_AGE);
    world.open_as(&agent, &m, &l, 0).unwrap();
    // Once only: the reserve cannot be moved under the bidders.
    assert_err(world.open_as(&agent, &m, &l, 0), Error::AuctionOpen);

    // Not after the deadline.
    world.env.set_time(world.listing_state(&l2).deadline);
    world.post(Quote::new());
    assert_err(world.open_as(&agent, &m2, &l2, 0), Error::AuctionClosed);
}

#[test]
fn a_bid_locks_its_whole_cost_in_the_escrow() {
    let (mut world, _owner, _m, l) = auction();
    let bob = world.wallet(21, 0, 1_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    world.bid(&bob, &l, 1_100_000, 100 * TOKEN).unwrap();
    assert_eq!(world.usdc(&bob.pubkey()), 890 * USD);
    assert_eq!(world.env.token_balance(&escrow(&l)), 110 * USD);
    // Below the hidden reserve but at the mandate's minimum: accepted, so a
    // refusal never tells a bidder where the reserve is.
    world.advance(3);
    world.bid(&carol, &l, 800_000, 25 * TOKEN).unwrap();
    assert_eq!(world.env.token_balance(&escrow(&l)), 130 * USD);

    let b = world.book_state(&l);
    assert_eq!(b.count, 2);
    assert_eq!(
        b.entries[0],
        Entry {
            bidder: bob.pubkey().to_bytes(),
            px: 1_100_000,
            qty: 100 * TOKEN,
            locked: 110 * USD,
            at: world.now() - 3,
            commitment: [0; 32],
        }
    );
    assert_eq!(
        (b.entries[1].bidder, b.entries[1].locked, b.entries[1].at),
        (carol.pubkey().to_bytes(), 20 * USD, world.now())
    );
}

#[test]
fn bid_refusals() {
    let (mut world, _owner, m) = setup();
    let l = world.list(&m, BLOCK, 5);
    let bob = world.wallet(21, 0, 1_000 * USD);
    let b = bob.pubkey();
    // The auction is not open yet: there is no reserve.
    assert_err(world.bid(&bob, &l, PX, 100 * TOKEN), Error::AuctionClosed);
    world.open(&m, &l);

    assert_err(world.bid(&bob, &l, 799_999, 100 * TOKEN), Error::BelowMinimum);
    assert_err(world.bid(&bob, &l, PX, 25 * TOKEN - 1), Error::BelowMinimum);
    assert_err(world.bid(&bob, &l, PX, 0), Error::BelowMinimum);
    // More than the wallet holds: the token program refuses the lock.
    assert_err(world.bid(&bob, &l, PX, 1_001 * TOKEN), ProgramError::Custom(1));
    assert_err(
        world.bid(&bob, &l, u64::MAX, u64::MAX),
        KitError::ArithmeticOverflow,
    );
    world.pause(1);
    assert_err(world.bid(&bob, &l, PX, 100 * TOKEN), Error::Paused);
    world.pause(0);

    let mut data = vec![PLACE_BID];
    data.extend_from_slice(&PX.to_le_bytes());
    data.extend_from_slice(&(100 * TOKEN).to_le_bytes());
    let good = world.bid_ix(&b, &l, data.clone());
    // Another listing's book or escrow, the mandate's vault as the escrow,
    // a program that is not the token program.
    let (_other, m2) = world.owner_with_mandate(12, Terms::default());
    let l2 = world.list(&m2, BLOCK, 5);
    world.open(&m2, &l2);
    for (index, wrong) in [
        (3, w(book(&l2))),
        (5, w(escrow(&l2))),
        (5, w(vault(&m, &USDC))),
        (2, r(l2)),
        (6, r(SYSTEM)),
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send(bad, &[&bob]), KitError::InvalidAccount);
    }
    // A bidder who is named but did not sign.
    let mallory = stranger(&mut world);
    let mut unsigned = good.clone();
    unsigned.accounts[0] = r(b);
    assert_err(
        world.env.send(unsigned, &[&mallory]),
        ProgramError::MissingRequiredSignature,
    );
    // Data in the commit-and-reveal format, or cut short.
    let mut sealed = vec![PLACE_BID];
    sealed.extend_from_slice(&[9; 32]);
    sealed.extend_from_slice(&(100 * USD).to_le_bytes());
    let wrong_format = world.bid_ix(&b, &l, sealed);
    assert_err(world.env.send(wrong_format, &[&bob]), KitError::InvalidInstruction);
    let short = world.bid_ix(&b, &l, data[..12].to_vec());
    assert_err(world.env.send(short, &[&bob]), KitError::InvalidInstruction);

    assert_eq!(world.book_state(&l).count, 0);
    assert_eq!(world.usdc(&b), 1_000 * USD, "no refused bid cost anything");
    world.env.send(good, &[&bob]).expect("place_bid");
    // One bid per bidder.
    assert_err(world.bid(&bob, &l, 2 * PX, 100 * TOKEN), Error::DuplicateBid);

    // The last second before the deadline is the last chance.
    let deadline = world.listing_state(&l).deadline;
    let carol = world.wallet(22, 0, 1_000 * USD);
    let dave = world.wallet(23, 0, 1_000 * USD);
    world.env.set_time(deadline - 1);
    world.bid(&carol, &l, PX, 100 * TOKEN).unwrap();
    world.env.set_time(deadline);
    assert_err(world.bid(&dave, &l, PX, 100 * TOKEN), Error::AuctionClosed);
}

#[test]
fn the_seventeenth_bid_finds_the_book_full() {
    let (mut world, _owner, _m, l) = auction();
    for seed in 0..MAX_BIDS as u8 {
        let bidder = world.wallet(40 + seed, 0, 100 * USD);
        world.bid(&bidder, &l, 800_000, 25 * TOKEN).unwrap();
    }
    assert_eq!(world.book_state(&l).count as usize, MAX_BIDS);
    assert_eq!(world.env.token_balance(&escrow(&l)), 16 * 20 * USD);
    let late = world.wallet(90, 0, 100 * USD);
    assert_err(world.bid(&late, &l, 2 * PX, BLOCK), Error::BookFull);
    assert_eq!(world.usdc(&late.pubkey()), 100 * USD);
}

#[test]
fn the_highest_bid_wins_and_everything_is_paid_to_the_atom() {
    let (mut world, _owner, m, l) = auction();
    let bob = world.wallet(21, 0, 1_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    let dave = world.wallet(23, 0, 1_000 * USD);
    let (b, c, d) = (bob.pubkey(), carol.pubkey(), dave.pubkey());
    world.bid(&bob, &l, 1_100_000, 300 * TOKEN).unwrap(); // locks 330
    world.bid(&carol, &l, 1_200_000, 500 * TOKEN).unwrap(); // locks 600
    world.advance(10);
    world.bid(&dave, &l, 1_200_000, 100 * TOKEN).unwrap(); // the same price, later: locks 120
    assert_eq!(world.env.token_balance(&escrow(&l)), 1_050 * USD);

    // Not before the deadline.
    assert_err(world.clear(&m, &l), Error::AuctionOpen);
    assert_err(world.settle(&m, &l), Error::NotCleared);
    to_clearing(&mut world, &l);
    world.clear(&m, &l).unwrap();
    let state = world.listing_state(&l);
    assert_eq!(
        (state.status, state.winner, state.clear_px, state.clear_qty),
        (listing_status::CLEARED, c.to_bytes(), 1_200_000, BLOCK),
        "carol bid for 500 and gets the whole block of 400"
    );
    let book_state = world.book_state(&l);
    assert_eq!((book_state.phase, book_state.winner), (1, c.to_bytes()));
    assert_eq!(book_state.reserve_px, 0, "the reserve is not kept once it was used");
    // Clearing moves nothing.
    assert_eq!(world.env.token_balance(&escrow(&l)), 1_050 * USD);
    assert_eq!(world.env.token_balance(&block_t(&l)), BLOCK);

    world.settle(&m, &l).unwrap();
    assert_eq!(world.tokens(&c), BLOCK);
    assert_eq!(world.env.token_balance(&block_t(&l)), 0);
    assert_eq!(world.env.token_balance(&proceeds(&l)), 480 * USD);
    assert_eq!(world.usdc(&c), 520 * USD, "600 locked, 480 paid, 120 back");
    assert_eq!(world.env.token_balance(&escrow(&l)), 450 * USD, "bob's and dave's locks");
    let state = world.listing_state(&l);
    assert_eq!((state.status, state.proceeds), (listing_status::SETTLED, 480 * USD));
    assert_eq!(world.book_state(&l).count, 2);

    world.refund(&l, &b).unwrap();
    world.refund(&l, &d).unwrap();
    assert_eq!((world.usdc(&b), world.usdc(&d)), (1_000 * USD, 1_000 * USD));
    assert_eq!(world.env.token_balance(&escrow(&l)), 0);
    assert_eq!(world.book_state(&l).count, 0);

    // Nothing reaches the mandate until the listing is withdrawn.
    let before = world.mandate_state(&m);
    assert_eq!((before.qty_sold, before.proceeds, before.status), (0, 0, mandate_status::LISTED));
    let agent = world.agent.pubkey();
    let rent = world.env.lamports(&block_t(&l)) + world.env.lamports(&proceeds(&l));
    let lamports = world.env.lamports(&agent);
    world.withdraw(&m, &l).unwrap();
    let after = world.mandate_state(&m);
    assert_eq!(
        (after.qty_sold, after.proceeds, after.status, after.live),
        (BLOCK, 480 * USD, mandate_status::WORKING, 0)
    );
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 600 * TOKEN);
    assert_eq!(world.env.token_balance(&vault(&m, &USDC)), 480 * USD);
    assert!(!world.env.exists(&block_t(&l)) && !world.env.exists(&proceeds(&l)));
    assert_eq!(world.env.lamports(&agent), lamports + rent, "the agent's rent comes back");
    assert_eq!(world.listing_state(&l).withdrawn, 1);

    let rent = world.env.lamports(&book(&l)) + world.env.lamports(&escrow(&l));
    let lamports = world.env.lamports(&agent);
    world.close_book(&m, &l).unwrap();
    assert!(!world.env.exists(&book(&l)) && !world.env.exists(&escrow(&l)));
    assert_eq!(world.env.lamports(&agent), lamports + rent);
}

#[test]
fn a_bid_for_part_of_the_block_leaves_the_rest_for_the_vault() {
    let (mut world, owner, m, l) = auction();
    let bob = world.wallet(21, 0, 1_000 * USD);
    world.bid(&bob, &l, PX, 100 * TOKEN).unwrap();
    to_clearing(&mut world, &l);
    world.clear(&m, &l).unwrap();
    assert_eq!(world.listing_state(&l).clear_qty, 100 * TOKEN);
    world.settle(&m, &l).unwrap();
    assert_eq!(world.tokens(&bob.pubkey()), 100 * TOKEN);
    assert_eq!(world.usdc(&bob.pubkey()), 900 * USD, "the lock was the price: no change");
    assert_eq!(world.env.token_balance(&block_t(&l)), 300 * TOKEN);
    world.withdraw(&m, &l).unwrap();
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 900 * TOKEN);
    let state = world.mandate_state(&m);
    assert_eq!((state.qty_sold, state.proceeds), (100 * TOKEN, 100 * USD));
    assert_eq!(state.remaining(), 900 * TOKEN);

    // The rest can be listed again, as listing 1, but no more than the rest.
    let agent = world.agent.insecure_clone();
    let deadline = world.now() + 5 * MINUTE;
    assert_err(
        world.list_as(&agent, &m, 900 * TOKEN + 1, deadline),
        Error::BlockTooLarge,
    );
    let second = world.list(&m, 900 * TOKEN, 5);
    assert_eq!(second, listing(&m, 1));
    assert_eq!(world.listing_state(&second).n, 1);

    // And at the end the owner holds the unsold tokens and the proceeds.
    to_clearing(&mut world, &second);
    world.clear(&m, &second).unwrap();
    world.withdraw(&m, &second).unwrap();
    world.close(&owner, &m).unwrap();
    assert_eq!(world.tokens(&owner.pubkey()), 900 * TOKEN);
    assert_eq!(world.usdc(&owner.pubkey()), 100 * USD);
}

#[test]
fn rounding_goes_to_the_seller() {
    let (mut world, _owner, m) = setup();
    let block = BLOCK + 7;
    let l = world.list(&m, block, 5);
    world.open(&m, &l);
    let bob = world.wallet(21, 0, 1_000 * USD);
    let (px, qty) = (1_234_567, 500 * TOKEN + 3);
    world.bid(&bob, &l, px, qty).unwrap();
    // 617,283,500.0037 rounds up.
    assert_eq!(cost(qty, px), Some(617_283_501));
    assert_eq!(world.env.token_balance(&escrow(&l)), 617_283_501);
    to_clearing(&mut world, &l);
    world.clear(&m, &l).unwrap();
    world.settle(&m, &l).unwrap();
    // 493,826,800.0086 rounds up too.
    let paid = world.listing_state(&l).proceeds;
    assert_eq!(paid, 493_826_801);
    assert!(u128::from(paid) * u128::from(PX_SCALE) >= u128::from(block) * u128::from(px));
    assert_eq!(world.env.token_balance(&proceeds(&l)), paid);
    assert_eq!(world.usdc(&bob.pubkey()), 1_000 * USD - paid);
    assert_eq!(world.tokens(&bob.pubkey()), block);
    assert_eq!(world.env.token_balance(&escrow(&l)), 0);
}

#[test]
fn a_bid_exactly_at_the_reserve_wins_and_one_below_does_not() {
    for (px, sold) in [(RESERVE, true), (RESERVE - 1, false)] {
        let (mut world, _owner, m, l) = auction();
        let bob = world.wallet(21, 0, 1_000 * USD);
        world.bid(&bob, &l, px, 100 * TOKEN).unwrap();
        to_clearing(&mut world, &l);
        world.clear(&m, &l).unwrap();
        let state = world.listing_state(&l);
        if sold {
            assert_eq!((state.status, state.clear_px), (listing_status::CLEARED, RESERVE));
        } else {
            assert_eq!(
                (state.status, state.winner, state.clear_qty),
                (listing_status::UNSOLD, [0; 32], 0)
            );
        }
    }
}

#[test]
fn an_unsold_block_goes_back_whole_and_every_lock_is_returned() {
    let (mut world, _owner, m, l) = auction();
    let bob = world.wallet(21, 0, 1_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    world.bid(&bob, &l, 900_000, 100 * TOKEN).unwrap();
    world.bid(&carol, &l, 950_000, 400 * TOKEN).unwrap();
    to_clearing(&mut world, &l);
    world.clear(&m, &l).unwrap();
    assert_eq!(world.listing_state(&l).status, listing_status::UNSOLD);
    assert_eq!(world.book_state(&l).phase, 1);

    // Settling an unsold listing moves nothing.
    world.settle(&m, &l).unwrap();
    assert_eq!(world.listing_state(&l).status, listing_status::SETTLED);
    assert_eq!(world.env.token_balance(&block_t(&l)), BLOCK);
    assert_eq!(world.env.token_balance(&escrow(&l)), 470 * USD);

    world.refund(&l, &bob.pubkey()).unwrap();
    world.refund(&l, &carol.pubkey()).unwrap();
    assert_eq!(world.usdc(&bob.pubkey()), 1_000 * USD);
    assert_eq!(world.usdc(&carol.pubkey()), 1_000 * USD);
    world.withdraw(&m, &l).unwrap();
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 1_000 * TOKEN);
    let state = world.mandate_state(&m);
    assert_eq!((state.qty_sold, state.proceeds, state.status), (0, 0, mandate_status::WORKING));
}

#[test]
fn an_unsold_listing_can_be_withdrawn_without_settling() {
    let (mut world, _owner, m, l) = auction();
    to_clearing(&mut world, &l);
    world.clear(&m, &l).unwrap();
    world.withdraw(&m, &l).unwrap();
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 1_000 * TOKEN);
    assert_eq!(world.mandate_state(&m).status, mandate_status::WORKING);
}

#[test]
fn cancelling_the_mandate_voids_the_auction_at_once() {
    let (mut world, owner, m, l) = auction();
    let bob = world.wallet(21, 0, 1_000 * USD);
    world.bid(&bob, &l, 2 * PX, BLOCK).unwrap();
    world.cancel(&owner, &m).unwrap();
    // No waiting for the deadline, and the best bid does not win.
    world.clear(&m, &l).unwrap();
    assert_eq!(world.listing_state(&l).status, listing_status::UNSOLD);
    world.refund(&l, &bob.pubkey()).unwrap();
    assert_eq!(world.usdc(&bob.pubkey()), 1_000 * USD);
    world.withdraw(&m, &l).unwrap();
    assert_eq!(
        world.mandate_state(&m).status,
        mandate_status::CANCELLED,
        "a cancelled mandate stays cancelled"
    );
    world.close(&owner, &m).unwrap();
    assert_eq!(world.tokens(&owner.pubkey()), 1_000 * TOKEN);
    assert_eq!(world.tokens(&bob.pubkey()), 0);
}

#[test]
fn an_auction_nobody_cleared_before_expiry_sells_nothing() {
    let (mut world, owner, m, l) = auction();
    let bob = world.wallet(21, 0, 1_000 * USD);
    world.bid(&bob, &l, 2 * PX, BLOCK).unwrap();
    let expiry = world.mandate_state(&m).expiry;
    world.env.set_time(expiry);
    world.clear(&m, &l).unwrap();
    assert_eq!(world.listing_state(&l).status, listing_status::UNSOLD);
    world.withdraw(&m, &l).unwrap();
    world.refund(&l, &bob.pubkey()).unwrap();
    let mallory = stranger(&mut world);
    world.close(&mallory, &m).unwrap();
    assert_eq!(world.tokens(&owner.pubkey()), 1_000 * TOKEN);
    assert_eq!(world.usdc(&bob.pubkey()), 1_000 * USD);
}

#[test]
fn clear_refusals() {
    let (mut world, _owner, m, l) = auction();
    let (_other, m2) = world.owner_with_mandate(12, Terms::default());
    let l2 = world.list(&m2, BLOCK, 5);
    to_clearing(&mut world, &l);
    world.advance(-1);
    assert_err(world.clear(&m, &l), Error::AuctionOpen);
    world.advance(MINUTE);
    // The wrong mandate, or another listing's book.
    assert_err(world.clear(&m2, &l), KitError::InvalidAccount);
    let crossed = world.env.ix(vec![CLEAR], vec![r(m), w(l), w(book(&l2))]);
    assert_err(world.env.send_payer(crossed), KitError::InvalidAccount);
    let read_only = world.env.ix(vec![CLEAR], vec![r(m), r(l), w(book(&l))]);
    assert_err(world.env.send_payer(read_only), KitError::InvalidAccount);
    world.clear(&m, &l).unwrap();
    assert_err(world.clear(&m, &l), Error::AuctionClosed);
    // A cleared auction takes no bid.
    let bob = world.wallet(21, 0, 1_000 * USD);
    assert_err(world.bid(&bob, &l, PX, 100 * TOKEN), Error::AuctionClosed);
}

#[test]
fn a_fixed_lock_is_what_every_direct_bid_locks() {
    let (mut world, _owner, m) = {
        let mut world = World::local();
        let (owner, m) = world.owner_with_mandate(11, Terms::default());
        (world, owner, m)
    };
    // At least the smallest bid at the minimum price: 25 tokens at 0.80.
    let deadline = world.now() + 5 * MINUTE;
    let agent = world.agent.insecure_clone();
    world.bid_lock = 20 * USD - 1;
    assert_err(world.list_as(&agent, &m, BLOCK, deadline), Error::InvalidParameter);
    world.bid_lock = 640 * USD;
    let l = world.list(&m, BLOCK, 5);
    world.open(&m, &l);
    let bob = world.wallet(21, 0, 1_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    let dave = world.wallet(23, 0, 1_000 * USD);
    world.bid(&bob, &l, 1_100_000, 300 * TOKEN).unwrap();
    world.bid(&carol, &l, 1_200_000, BLOCK).unwrap();
    // 400 at 1.61 costs 644: more than the lock.
    assert_err(world.bid(&dave, &l, 1_610_000, BLOCK), Error::OverLock);
    assert_eq!(world.usdc(&dave.pubkey()), 1_000 * USD);
    // Each bid locked 640, whatever it costs.
    assert_eq!(world.env.token_balance(&escrow(&l)), 2 * 640 * USD);
    assert_eq!((world.usdc(&bob.pubkey()), world.usdc(&carol.pubkey())), (360 * USD, 360 * USD));
    let entries = world.book_state(&l).entries;
    assert!(entries[..2].iter().all(|e| e.locked == 640 * USD));
    to_clearing(&mut world, &l);
    world.clear(&m, &l).unwrap();
    // Carol pays 480 and gets the other 160 of her lock back; bob all of his.
    world.settle(&m, &l).unwrap();
    world.refund(&l, &bob.pubkey()).unwrap();
    assert_eq!(world.usdc(&carol.pubkey()), 520 * USD);
    assert_eq!(world.tokens(&carol.pubkey()), BLOCK);
    assert_eq!(world.usdc(&bob.pubkey()), 1_000 * USD);
    assert_eq!(world.env.token_balance(&proceeds(&l)), 480 * USD);
}

#[test]
fn a_commit_and_reveal_listing_takes_no_fixed_lock() {
    let mut world = World::new();
    world.init(LOCAL, bid_mode::COMMIT_REVEAL, 60).unwrap();
    world.init_ref().unwrap();
    world.post(Quote::new());
    let (_owner, m) = world.owner_with_mandate(11, Terms::default());
    let agent = world.agent.insecure_clone();
    let deadline = world.now() + 5 * MINUTE;
    world.bid_lock = 640 * USD;
    assert_err(world.list_as(&agent, &m, BLOCK, deadline), Error::InvalidParameter);
    world.bid_lock = 0;
    world.list_as(&agent, &m, BLOCK, deadline).expect("list_block");
}

#[test]
fn the_cranks_quiet_clear_does_nothing_when_nothing_is_due() {
    let (mut world, _owner, m, l) = auction();
    let quiet = |world: &World, flag: u8| {
        let mut ix = world.clear_ix(&m, &l);
        ix.data.push(flag);
        ix
    };
    let bob = world.wallet(21, 0, 1_000 * USD);
    world.bid(&bob, &l, 1_100_000, 300 * TOKEN).unwrap();
    to_clearing(&mut world, &l);
    // Early: the quiet form ends Ok and the auction is still open; the plain
    // form and any other flag are refused.
    world.advance(-1);
    let before = world.env.data(&l);
    world.env.send_payer(quiet(&world, QUIET)).expect("a quiet clear before the deadline");
    assert_eq!(world.env.data(&l), before, "nothing changed");
    assert_eq!(world.listing_state(&l).status, listing_status::OPEN);
    assert_err(world.env.send_payer(quiet(&world, 0)), Error::AuctionOpen);
    assert_err(world.clear(&m, &l), Error::AuctionOpen);
    // Due: the quiet form clears like the plain one.
    world.advance(MINUTE);
    world.env.send_payer(quiet(&world, QUIET)).expect("a quiet clear at the deadline");
    let cleared = world.listing_state(&l);
    assert_eq!((cleared.status, cleared.winner), (listing_status::CLEARED, bob.pubkey().to_bytes()));
    // Cleared: the later runs end Ok and change nothing; the plain form is refused.
    let before = world.env.data(&l);
    world.env.send_payer(quiet(&world, QUIET)).expect("a quiet clear after clearing");
    assert_eq!(world.env.data(&l), before);
    assert_err(world.clear(&m, &l), Error::AuctionClosed);
    // The account checks are not quiet.
    let mut crossed = quiet(&world, QUIET);
    crossed.accounts[0] = r(SYSTEM);
    assert!(world.env.send_payer(crossed).is_err());
}

/// An auction with bob (300 at 1.10) and carol (400 at 1.20), cleared.
fn cleared() -> (World, Address, Address, Keypair, Keypair) {
    let (mut world, _owner, m, l) = auction();
    let bob = world.wallet(21, 0, 1_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    world.bid(&bob, &l, 1_100_000, 300 * TOKEN).unwrap();
    world.bid(&carol, &l, 1_200_000, BLOCK).unwrap();
    to_clearing(&mut world, &l);
    world.clear(&m, &l).unwrap();
    (world, m, l, bob, carol)
}

#[test]
fn settle_pays_only_the_winner_own_accounts() {
    let (mut world, m, l, bob, carol) = cleared();
    let (_other, m2) = world.owner_with_mandate(12, Terms::default());
    let l2 = world.list(&m2, BLOCK, 5);
    let good = world.settle_ix(&m, &l);
    let b = bob.pubkey();
    for (index, wrong) in [
        (8, w(world.env.ata(&b, &MINT))),  // someone else's token account
        (9, w(world.env.ata(&b, &USDC))),  // someone else's change
        (9, w(vault(&m, &USDC))),
        (5, w(block_t(&l2))),
        (6, w(proceeds(&l2))),
        (6, w(vault(&m, &USDC))),
        (7, w(escrow(&l2))),
        (4, w(book(&l2))),
        (2, r(m2)),
        (10, r(SYSTEM)),
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send_payer(bad), KitError::InvalidAccount);
    }
    assert_eq!(world.listing_state(&l).status, listing_status::CLEARED);
    assert_eq!(world.tokens(&b), 0);
    // Anyone may send it.
    let mallory = stranger(&mut world);
    world.env.send(good, &[&mallory]).expect("settle");
    assert_eq!(world.tokens(&carol.pubkey()), BLOCK);
    // Once.
    assert_err(world.settle(&m, &l), Error::NotCleared);
    assert_eq!(world.tokens(&carol.pubkey()), BLOCK);
    assert_eq!(world.usdc(&carol.pubkey()), 520 * USD);
}

#[test]
fn settle_waits_for_the_winner_token_account() {
    let (mut world, _owner, m, l) = auction();
    // A buyer with USDC and no account for the token yet.
    let erin = world.env.funded(Keypair::new_from_array([24; 32]));
    world.env.mint_to(&USDC, &erin.pubkey(), 1_000 * USD);
    world.bid(&erin, &l, 1_200_000, BLOCK).unwrap();
    to_clearing(&mut world, &l);
    world.clear(&m, &l).unwrap();
    assert!(world.settle(&m, &l).is_err());
    assert_eq!(world.listing_state(&l).status, listing_status::CLEARED);
    assert_eq!(world.env.token_balance(&escrow(&l)), 480 * USD, "nothing moved");
    // Anyone can open it; then settlement goes through.
    world.env.mint_to(&MINT, &erin.pubkey(), 0);
    world.settle(&m, &l).unwrap();
    assert_eq!(world.tokens(&erin.pubkey()), BLOCK);
}

#[test]
fn refunds_go_to_the_bidder_whoever_asks() {
    let (mut world, m, l, bob, carol) = cleared();
    let (b, c) = (bob.pubkey(), carol.pubkey());
    // The winner's lock is spent by settle, not refunded.
    assert_err(world.refund(&l, &c), Error::NothingToRefund);
    // Somebody who never bid.
    let mallory = world.wallet(30, 0, 0);
    assert_err(world.refund(&l, &mallory.pubkey()), Error::NothingToRefund);
    // Bob's refund into another wallet's account, or out of another escrow.
    let good = world.refund_ix(&l, &b);
    let mut stolen = good.clone();
    stolen.accounts[2] = w(world.env.ata(&mallory.pubkey(), &USDC));
    assert_err(world.env.send(stolen, &[&mallory]), KitError::InvalidAccount);
    let mut wrong_escrow = good.clone();
    wrong_escrow.accounts[1] = w(vault(&m, &USDC));
    assert_err(world.env.send(wrong_escrow, &[&mallory]), KitError::InvalidAccount);
    let mut wrong_program = good.clone();
    wrong_program.accounts[3] = r(SYSTEM);
    assert_err(world.env.send(wrong_program, &[&mallory]), KitError::InvalidAccount);

    // Before settlement, sent by a stranger: bob is who gets paid.
    world.env.send(good, &[&mallory]).expect("claim_refund");
    assert_eq!(world.usdc(&b), 1_000 * USD);
    assert_eq!(world.usdc(&mallory.pubkey()), 0);
    assert_err(world.refund(&l, &b), Error::NothingToRefund);
    // The winner's lock is still there for settlement.
    assert_eq!(world.env.token_balance(&escrow(&l)), 480 * USD);
    world.settle(&m, &l).unwrap();
    assert_err(world.refund(&l, &c), Error::NothingToRefund);
    assert_eq!(world.env.token_balance(&escrow(&l)), 0);
}

#[test]
fn no_refund_while_bids_are_still_being_taken() {
    let (mut world, _owner, _m, l) = auction();
    let bob = world.wallet(21, 0, 1_000 * USD);
    world.bid(&bob, &l, PX, 100 * TOKEN).unwrap();
    assert_err(world.refund(&l, &bob.pubkey()), Error::NotCleared);
    to_clearing(&mut world, &l);
    // The deadline passing is not enough: the auction must be cleared.
    assert_err(world.refund(&l, &bob.pubkey()), Error::NotCleared);
    assert_eq!(world.usdc(&bob.pubkey()), 900 * USD);
}

#[test]
fn withdraw_listing_is_permissionless_and_runs_once() {
    let (mut world, m, l, _bob, _carol) = cleared();
    let (_other, m2) = world.owner_with_mandate(12, Terms::default());
    // Cleared but not settled.
    assert_err(world.withdraw(&m, &l), Error::NotCleared);
    world.settle(&m, &l).unwrap();
    let good = world.withdraw_ix(&m, &l);
    let mallory = stranger(&mut world);
    for (index, wrong) in [
        (0, w(m2)),                       // another mandate
        (2, w(vault(&m2, &MINT))),        // another mandate's vaults
        (3, w(vault(&m2, &USDC))),
        (2, w(vault(&m, &USDC))),
        (4, w(proceeds(&l))),
        (5, w(block_t(&l))),
        (6, w(mallory.pubkey())),         // rent to somebody who is not the agent
        (7, r(SYSTEM)),
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send(bad, &[&mallory]), KitError::InvalidAccount);
    }
    world.env.send(good.clone(), &[&mallory]).expect("withdraw_listing");
    let state = world.mandate_state(&m);
    assert_eq!((state.qty_sold, state.proceeds), (BLOCK, 480 * USD));
    // Sent again, by the action or by anyone: nothing changes.
    world.env.send(good, &[&mallory]).expect("a second withdraw_listing");
    let again = world.mandate_state(&m);
    assert_eq!((again.qty_sold, again.proceeds), (BLOCK, 480 * USD));
    assert_eq!(world.env.token_balance(&vault(&m, &USDC)), 480 * USD);
}

#[test]
fn an_open_listing_cannot_be_withdrawn() {
    let (mut world, _owner, m, l) = auction();
    assert_err(world.withdraw(&m, &l), Error::NotCleared);
    assert_eq!(world.env.token_balance(&block_t(&l)), BLOCK);
}

#[test]
fn a_book_closes_only_when_every_lock_is_gone() {
    let (mut world, m, l, bob, _carol) = cleared();
    world.settle(&m, &l).unwrap();
    assert_err(world.close_book(&m, &l), Error::BookNotEmpty);
    world.refund(&l, &bob.pubkey()).unwrap();

    let good = world.close_book_ix(&m, &l, &vault(&m, &USDC));
    let (_other, m2) = world.owner_with_mandate(12, Terms::default());
    let l2 = world.list(&m2, BLOCK, 5);
    let mallory = stranger(&mut world);
    for (index, wrong) in [
        (2, r(m2)),
        (3, r(l2)),
        (5, w(escrow(&l2))),
        (7, w(mallory.pubkey())),
        (8, r(SYSTEM)),
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send(bad, &[&mallory]), KitError::InvalidAccount);
    }
    world.env.send(good, &[&mallory]).expect("close_book");
    assert!(!world.env.exists(&book(&l)));
}

#[test]
fn a_book_cannot_close_while_bids_are_taken() {
    let (mut world, _owner, m, l) = auction();
    assert_err(world.close_book(&m, &l), Error::NotCleared);
    to_clearing(&mut world, &l);
    assert_err(world.close_book(&m, &l), Error::NotCleared);
}

#[test]
fn what_a_stranger_left_in_the_escrow_goes_to_the_mandate() {
    let (mut world, _owner, m, l) = auction();
    let donor = world.wallet(30, 0, 50 * USD);
    world.give(&donor, &USDC, &escrow(&l), 5 * USD);
    to_clearing(&mut world, &l);
    world.clear(&m, &l).unwrap();
    world.withdraw(&m, &l).unwrap();
    // Not into the caller's pocket.
    let mallory = world.wallet(31, 0, 0);
    let stolen = world.close_book_ix(&m, &l, &world.env.ata(&mallory.pubkey(), &USDC));
    assert_err(world.env.send(stolen, &[&mallory]), KitError::InvalidAccount);
    world.close_book(&m, &l).unwrap();
    assert_eq!(world.env.token_balance(&vault(&m, &USDC)), 5 * USD);
    assert_eq!(world.mandate_state(&m).proceeds, 0, "a gift is not a sale");
}

#[test]
fn after_the_mandate_closed_the_escrow_dust_goes_to_the_owner() {
    let (mut world, owner, m, l) = auction();
    let donor = world.wallet(30, 0, 50 * USD);
    world.give(&donor, &USDC, &escrow(&l), 5 * USD);
    to_clearing(&mut world, &l);
    world.clear(&m, &l).unwrap();
    world.withdraw(&m, &l).unwrap();
    world.close(&owner, &m).unwrap();
    // The vault is gone; the only place left is the owner's own account.
    let vault_gone = world.close_book_ix(&m, &l, &vault(&m, &USDC));
    assert_err(world.env.send_payer(vault_gone), KitError::InvalidAccount);
    let sink = world.env.ata(&owner.pubkey(), &USDC);
    let ix = world.close_book_ix(&m, &l, &sink);
    world.env.send_payer(ix).expect("close_book");
    assert_eq!(world.usdc(&owner.pubkey()), 5 * USD);
}

#[test]
fn a_paused_program_still_clears_settles_refunds_and_withdraws() {
    let (mut world, _owner, m, l) = auction();
    let bob = world.wallet(21, 0, 1_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    world.bid(&bob, &l, 1_100_000, 300 * TOKEN).unwrap();
    world.bid(&carol, &l, 1_200_000, BLOCK).unwrap();
    world.pause(1);
    to_clearing(&mut world, &l);
    world.clear(&m, &l).unwrap();
    world.settle(&m, &l).unwrap();
    world.refund(&l, &bob.pubkey()).unwrap();
    world.withdraw(&m, &l).unwrap();
    world.close_book(&m, &l).unwrap();
    assert_eq!(world.mandate_state(&m).proceeds, 480 * USD);
}

// ---- Commit and reveal: the fallback on a ledger everyone reads ----

const REVEAL: u32 = 120;

/// A commit-and-reveal world with a block of 400 listed and the auction open.
fn sealed_auction() -> (World, Keypair, Address, Address) {
    let mut world = World::new();
    world.init(LOCAL, bid_mode::COMMIT_REVEAL, REVEAL).unwrap();
    world.init_ref().unwrap();
    let (owner, m) = world.owner_with_mandate(11, Terms::default());
    let l = world.list(&m, BLOCK, 5);
    world.open(&m, &l);
    (world, owner, m, l)
}

fn seal(l: &Address, bidder: &Address, px: u64, qty: u64, salt: u8) -> [u8; 32] {
    commitment(&l.to_bytes(), &bidder.to_bytes(), px, qty, &[salt; 32])
}

#[test]
fn a_commit_and_reveal_auction_from_first_bid_to_payout() {
    let (mut world, owner, m, l) = sealed_auction();
    let state = world.listing_state(&l);
    assert_eq!(state.mode, bid_mode::COMMIT_REVEAL);
    assert_eq!(state.reveal_until, state.deadline + i64::from(REVEAL));

    let bob = world.wallet(21, 0, 1_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    let dave = world.wallet(23, 0, 1_000 * USD);
    let (b, c, d) = (bob.pubkey(), carol.pubkey(), dave.pubkey());
    world.bid_sealed(&bob, &l, seal(&l, &b, 1_100_000, 300 * TOKEN, 1), 330 * USD).unwrap();
    // Carol locks more than her bid costs, so the lock does not give it away.
    world.bid_sealed(&carol, &l, seal(&l, &c, 1_200_000, BLOCK, 2), 500 * USD).unwrap();
    // Dave bids the most and never opens it.
    world.bid_sealed(&dave, &l, seal(&l, &d, 5 * PX, BLOCK, 3), 900 * USD).unwrap();
    assert_eq!(world.env.token_balance(&escrow(&l)), 1_730 * USD);
    let entry = world.book_state(&l).entries[1];
    assert_eq!(
        (entry.px, entry.qty, entry.locked, entry.commitment),
        (0, 0, 500 * USD, seal(&l, &c, 1_200_000, BLOCK, 2)),
        "the ledger shows a hash and a lock, not a price"
    );

    // Nothing is opened before the deadline.
    assert_err(world.reveal(&l, &b, 1_100_000, 300 * TOKEN, [1; 32]), Error::AuctionOpen);
    world.env.set_time(state.deadline);
    // No new bid, and no clearing, during the reveal window.
    let erin = world.wallet(24, 0, 1_000 * USD);
    assert_err(
        world.bid_sealed(&erin, &l, seal(&l, &erin.pubkey(), PX, BLOCK, 4), 400 * USD),
        Error::AuctionClosed,
    );
    assert_err(world.clear(&m, &l), Error::AuctionOpen);

    world.reveal(&l, &b, 1_100_000, 300 * TOKEN, [1; 32]).unwrap();
    // A wrong salt, a wrong price, a wrong quantity.
    assert_err(world.reveal(&l, &c, 1_200_000, BLOCK, [9; 32]), Error::BadReveal);
    assert_err(world.reveal(&l, &c, 1_200_001, BLOCK, [2; 32]), Error::BadReveal);
    assert_err(world.reveal(&l, &c, 1_200_000, BLOCK - 1, [2; 32]), Error::BadReveal);
    world.reveal(&l, &c, 1_200_000, BLOCK, [2; 32]).unwrap();
    assert_err(world.reveal(&l, &c, 1_200_000, BLOCK, [2; 32]), Error::BadReveal);
    let entry = world.book_state(&l).entries[1];
    assert_eq!((entry.px, entry.qty, entry.locked), (1_200_000, BLOCK, 500 * USD));

    world.env.set_time(state.reveal_until - 1);
    assert_err(world.clear(&m, &l), Error::AuctionOpen);
    world.env.set_time(state.reveal_until);
    // Too late to open a bid.
    assert_err(world.reveal(&l, &d, 5 * PX, BLOCK, [3; 32]), Error::AuctionClosed);
    world.clear(&m, &l).unwrap();
    let cleared = world.listing_state(&l);
    assert_eq!(
        (cleared.status, cleared.winner, cleared.clear_px, cleared.clear_qty),
        (listing_status::CLEARED, c.to_bytes(), 1_200_000, BLOCK),
        "the bid that was never opened did not win"
    );
    world.settle(&m, &l).unwrap();
    assert_eq!(world.tokens(&c), BLOCK);
    assert_eq!(world.usdc(&c), 520 * USD, "500 locked, 480 paid, 20 back");
    world.refund(&l, &b).unwrap();
    world.refund(&l, &d).unwrap();
    assert_eq!((world.usdc(&b), world.usdc(&d)), (1_000 * USD, 1_000 * USD));
    world.withdraw(&m, &l).unwrap();
    world.close_book(&m, &l).unwrap();
    world.close(&owner, &m).unwrap();
    assert_eq!(world.tokens(&owner.pubkey()), 600 * TOKEN);
    assert_eq!(world.usdc(&owner.pubkey()), 480 * USD);
}

#[test]
fn sealed_bid_refusals() {
    let (mut world, _owner, _m, l) = sealed_auction();
    let bob = world.wallet(21, 0, 1_000 * USD);
    let b = bob.pubkey();
    // The lock must cover at least the smallest acceptable bid: 25 tokens
    // at the minimum of 0.80.
    let hash = seal(&l, &b, PX, 100 * TOKEN, 1);
    assert_err(world.bid_sealed(&bob, &l, hash, 20 * USD - 1), Error::BelowMinimum);
    assert_err(world.bid_sealed(&bob, &l, [0; 32], 100 * USD), Error::InvalidParameter);
    // A direct bid's data is the wrong format here.
    assert_err(world.bid(&bob, &l, PX, 100 * TOKEN), KitError::InvalidInstruction);
    world.bid_sealed(&bob, &l, hash, 20 * USD).unwrap();
    assert_err(world.bid_sealed(&bob, &l, hash, 100 * USD), Error::DuplicateBid);
}

#[test]
fn a_reveal_must_fit_the_lock_and_the_minimums() {
    let (mut world, _owner, m, l) = sealed_auction();
    let deadline = world.listing_state(&l).deadline;
    let bob = world.wallet(21, 0, 1_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    let dave = world.wallet(23, 0, 1_000 * USD);
    let erin = world.wallet(24, 0, 1_000 * USD);
    let (b, c, d, e) = (bob.pubkey(), carol.pubkey(), dave.pubkey(), erin.pubkey());
    // Bob's bid costs 200 and he locked 100.
    world.bid_sealed(&bob, &l, seal(&l, &b, 2 * PX, 100 * TOKEN, 1), 100 * USD).unwrap();
    // Carol's price is under the mandate's minimum, Dave's quantity under
    // the listing's.
    world.bid_sealed(&carol, &l, seal(&l, &c, 500_000, 100 * TOKEN, 2), 100 * USD).unwrap();
    world.bid_sealed(&dave, &l, seal(&l, &d, PX, 24 * TOKEN, 3), 100 * USD).unwrap();
    // Erin copies Bob's commitment byte for byte.
    world.bid_sealed(&erin, &l, seal(&l, &b, 2 * PX, 100 * TOKEN, 1), 400 * USD).unwrap();

    world.env.set_time(deadline);
    assert_err(world.reveal(&l, &b, 2 * PX, 100 * TOKEN, [1; 32]), Error::BadReveal);
    assert_err(world.reveal(&l, &c, 500_000, 100 * TOKEN, [2; 32]), Error::BelowMinimum);
    assert_err(world.reveal(&l, &d, PX, 24 * TOKEN, [3; 32]), Error::BelowMinimum);
    // The commitment names its bidder, so the copy cannot be opened.
    assert_err(world.reveal(&l, &e, 2 * PX, 100 * TOKEN, [1; 32]), Error::BadReveal);
    // Somebody who never bid.
    assert_err(world.reveal(&l, &m, PX, 100 * TOKEN, [1; 32]), Error::BadReveal);
    // A mandate where the listing belongs.
    let wrong = world.env.ix(
        {
            let mut data = vec![REVEAL_BID];
            data.extend_from_slice(b.as_ref());
            data.extend_from_slice(&[0; 48]);
            data
        },
        vec![r(m), w(book(&l))],
    );
    assert_err(world.env.send_payer(wrong), KitError::InvalidAccount);

    // Nothing was opened, so nothing is sold and everyone is refunded.
    to_clearing(&mut world, &l);
    world.clear(&m, &l).unwrap();
    assert_eq!(world.listing_state(&l).status, listing_status::UNSOLD);
    for bidder in [b, c, d, e] {
        world.refund(&l, &bidder).unwrap();
        assert_eq!(world.usdc(&bidder), 1_000 * USD);
    }
    assert_eq!(world.env.token_balance(&escrow(&l)), 0);
}

#[test]
fn a_direct_listing_has_nothing_to_reveal() {
    let (mut world, _owner, _m, l) = auction();
    let bob = world.wallet(21, 0, 1_000 * USD);
    world.bid(&bob, &l, PX, 100 * TOKEN).unwrap();
    to_clearing(&mut world, &l);
    assert_err(
        world.reveal(&l, &bob.pubkey(), PX, 100 * TOKEN, [0; 32]),
        Error::InvalidParameter,
    );
}

#[test]
fn a_listing_keeps_the_bid_mode_it_was_created_with() {
    let (mut world, _owner, m) = setup();
    let l = world.list(&m, BLOCK, 5);
    // The admin switches the program to commit-and-reveal afterwards.
    world.bid_mode(bid_mode::COMMIT_REVEAL, REVEAL);
    world.open(&m, &l);
    let bob = world.wallet(21, 0, 1_000 * USD);
    world.bid(&bob, &l, PX, 100 * TOKEN).unwrap();
    assert_eq!(world.listing_state(&l).mode, bid_mode::DIRECT);
    // A mandate listed now gets the new mode, and its reveal window must
    // still end before the mandate does.
    let short = Terms {
        lifetime: 2 * HOUR,
        ..Terms::default()
    };
    let (_other, m2) = world.owner_with_mandate(12, short);
    let agent = world.agent.insecure_clone();
    let expiry = world.mandate_state(&m2).expiry;
    assert_err(
        world.list_as(&agent, &m2, BLOCK, expiry - i64::from(REVEAL)),
        Error::InvalidParameter,
    );
    world
        .list_as(&agent, &m2, BLOCK, expiry - i64::from(REVEAL) - 1)
        .unwrap();
    assert_eq!(world.listing_state(&listing(&m2, 0)).mode, bid_mode::COMMIT_REVEAL);
}
