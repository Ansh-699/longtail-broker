#![cfg(feature = "runtime-tests")]
//! Slices against the built `broker.so` in local mode, with the mock swap
//! program as the allowed venue. The mock moves what the test tells it to,
//! so each test decides the price, and it misbehaves on request.

mod common;
use common::*;

/// A mandate that has been through one (unsold) auction round, so it is
/// working, and a pool with 10,000 dollars to pay with.
fn setup_with(terms: Terms) -> (World, Keypair, Address) {
    let mut world = World::local();
    let (owner, m) = world.owner_with_mandate(11, terms);
    world.idle_round(&m);
    world.fund_pool(10_000 * USD);
    (world, owner, m)
}

fn setup() -> (World, Keypair, Address) {
    setup_with(Terms::default())
}

fn balances(world: &World, m: &Address) -> (u64, u64) {
    (
        world.env.token_balance(&vault(m, &MINT)),
        world.env.token_balance(&vault(m, &USDC)),
    )
}

#[test]
fn a_slice_goes_through_the_allowed_program_and_is_counted() {
    let (mut world, _owner, m) = setup();
    assert_eq!(world.mandate_state(&m).status, mandate_status::WORKING);
    world.slice(&m, 50 * TOKEN, 45 * USD).unwrap();
    assert_eq!(balances(&world, &m), (950 * TOKEN, 45 * USD));
    assert_eq!(world.tokens(&pool()), 50 * TOKEN);
    assert_eq!(world.usdc(&pool()), 9_955 * USD);
    let state = world.mandate_state(&m);
    assert_eq!(
        (state.qty_sold, state.proceeds, state.slices, state.last_slice_at),
        (50 * TOKEN, 45 * USD, 1, world.now())
    );
    assert_eq!(state.status, mandate_status::WORKING);
}

#[test]
fn only_the_agent_slices() {
    let (mut world, owner, m) = setup();
    assert_err(
        world.slice_as(&owner, &m, 50 * TOKEN, 50 * TOKEN, 45 * USD, 0),
        Error::Unauthorized,
    );
    let mallory = world.env.funded(Keypair::new());
    assert_err(
        world.slice_as(&mallory, &m, 50 * TOKEN, 50 * TOKEN, 45 * USD, 0),
        Error::Unauthorized,
    );
    // The agent named but not signing.
    let extra = world.env.ata(&pool(), &USDC);
    let mut unsigned = world.slice_ix(
        &world.agent.pubkey(),
        &m,
        50 * TOKEN,
        &SWAP,
        world.route(&m, &extra),
        &World::swap_data(50 * TOKEN, 45 * USD, 0),
    );
    unsigned.accounts[0] = r(world.agent.pubkey());
    assert_err(world.env.send(unsigned, &[&mallory]), Error::Unauthorized);
    assert_eq!(balances(&world, &m), (1_000 * TOKEN, 0));
}

#[test]
fn a_slice_is_never_larger_than_the_owner_allowed() {
    let (mut world, _owner, m) = setup();
    assert_err(world.slice(&m, 50 * TOKEN + 1, 100 * USD), Error::SliceTooLarge);
    assert_err(world.slice(&m, 0, 0), Error::InvalidParameter);
    world.slice(&m, 50 * TOKEN, 100 * USD).unwrap();
}

#[test]
fn a_slice_is_never_more_than_what_is_left() {
    // 30 tokens in total, slices of up to 50.
    let terms = Terms { qty_total: 30 * TOKEN, min_gap: 0, ..Terms::default() };
    let (mut world, owner, m) = setup_with(terms);
    assert_err(world.slice(&m, 30 * TOKEN + 1, 100 * USD), Error::SliceTooLarge);
    world.slice(&m, 20 * TOKEN, 20 * USD).unwrap();
    assert_err(world.slice(&m, 10 * TOKEN + 1, 100 * USD), Error::SliceTooLarge);
    world.slice(&m, 10 * TOKEN, 10 * USD).unwrap();
    assert_eq!(world.mandate_state(&m).remaining(), 0);
    assert_err(world.slice(&m, 1, 1), Error::SliceTooLarge);
    // Sold out: nothing is left to list either.
    let agent = world.agent.insecure_clone();
    let deadline = world.now() + 5 * MINUTE;
    assert_err(world.list_as(&agent, &m, 1, deadline), Error::BlockTooLarge);
    world.close(&owner, &m).unwrap();
    assert_eq!(world.tokens(&owner.pubkey()), 0);
    assert_eq!(world.usdc(&owner.pubkey()), 30 * USD);
}

#[test]
fn slices_keep_their_distance() {
    let (mut world, _owner, m) = setup();
    world.slice(&m, 10 * TOKEN, 10 * USD).unwrap();
    assert_err(world.slice(&m, 10 * TOKEN, 10 * USD), Error::SliceTooSoon);
    world.advance(59);
    assert_err(world.slice(&m, 10 * TOKEN, 10 * USD), Error::SliceTooSoon);
    world.advance(1);
    world.slice(&m, 10 * TOKEN, 10 * USD).unwrap();
    assert_eq!(world.mandate_state(&m).slices, 2);
}

#[test]
fn every_slice_meets_the_minimum_price() {
    let (mut world, _owner, m) = setup();
    // 50 tokens at a minimum of 0.80 must bring in at least 40.
    assert_err(world.slice(&m, 50 * TOKEN, 40 * USD - 1), Error::MinOutNotMet);
    assert_err(world.slice(&m, 50 * TOKEN, 0), Error::MinOutNotMet);
    assert_eq!(balances(&world, &m), (1_000 * TOKEN, 0), "a refused slice moved nothing");
    world.slice(&m, 50 * TOKEN, 40 * USD).unwrap();
    let state = world.mandate_state(&m);
    assert!(meets_min(state.qty_sold, state.proceeds, state.min_px));
}

#[test]
fn a_fraction_of_an_atom_is_rounded_against_the_route() {
    // A minimum of 1.000001 per token: 1,001 atoms owe 1.001001001 atoms of
    // USDC, so one atom is not enough.
    let terms = Terms { min_px: 1_000_001, min_gap: 0, ..Terms::default() };
    let (mut world, _owner, m) = setup_with(terms);
    assert_err(world.slice(&m, 1_001, 1), Error::MinOutNotMet);
    world.slice(&m, 1_001, 2).unwrap();
}

#[test]
fn the_route_must_take_exactly_the_slice() {
    let (mut world, _owner, m) = setup();
    let agent = world.agent.insecure_clone();
    // One atom less or one more than declared, at any price.
    for taken in [50 * TOKEN - 1, 50 * TOKEN + 1, 0, 51 * TOKEN] {
        assert_err(
            world.slice_as(&agent, &m, 50 * TOKEN, taken, 1_000 * USD, 0),
            Error::SliceMismatch,
        );
    }
    assert_eq!(balances(&world, &m), (1_000 * TOKEN, 0));
    assert_eq!(world.mandate_state(&m).slices, 0);
}

#[test]
fn only_the_configured_swap_program_is_called() {
    let (mut world, _owner, m) = setup();
    let agent = world.agent.insecure_clone();
    // The same code at another address is another program.
    let other = Address::new_from_array([10; 32]);
    world.env.add_program(other, program_so!("mock_swap"));
    let extra = world.env.ata(&pool(), &USDC);
    let route = world.route(&m, &extra);
    let data = World::swap_data(50 * TOKEN, 45 * USD, 0);
    let ix = world.slice_ix(&agent.pubkey(), &m, 50 * TOKEN, &other, route.clone(), &data);
    assert_err(world.env.send(ix, &[&agent]), Error::BadSwapProgram);
    // The token program itself is not a swap venue either.
    let ix = world.slice_ix(&agent.pubkey(), &m, 50 * TOKEN, &TOKEN_PROGRAM, route.clone(), &data);
    assert_err(world.env.send(ix, &[&agent]), Error::BadSwapProgram);

    // With no swap program configured, nothing can be sliced at all.
    world.set_swap(SYSTEM);
    let ix = world.slice_ix(&agent.pubkey(), &m, 50 * TOKEN, &SYSTEM, route.clone(), &data);
    assert_err(world.env.send(ix, &[&agent]), Error::BadSwapProgram);
    let ix = world.slice_ix(&agent.pubkey(), &m, 50 * TOKEN, &SWAP, route.clone(), &data);
    assert_err(world.env.send(ix, &[&agent]), Error::BadSwapProgram);

    // The admin allows the other program: now it is the only one.
    world.set_swap(other);
    let ix = world.slice_ix(&agent.pubkey(), &m, 50 * TOKEN, &SWAP, route, &data);
    assert_err(world.env.send(ix, &[&agent]), Error::BadSwapProgram);
    assert_eq!(balances(&world, &m), (1_000 * TOKEN, 0));
}

#[test]
fn a_route_cannot_leave_a_hold_on_the_vaults() {
    let (mut world, _owner, m) = setup();
    let agent = world.agent.insecure_clone();
    let mallory = world.wallet(30, 0, 0);
    // The mock sells honestly and then, with the mandate's signature it was
    // handed: approves a delegate over the token vault (1), makes itself
    // close authority of the USDC vault (2), takes over the token vault (3).
    for mode in [1, 2, 3] {
        let ix = world.slice_ix(
            &agent.pubkey(),
            &m,
            50 * TOKEN,
            &SWAP,
            world.route(&m, &mallory.pubkey()),
            &World::swap_data(50 * TOKEN, 100 * USD, mode),
        );
        assert_err(world.env.send(ix, &[&agent]), Error::VaultTampered);
    }
    assert_eq!(balances(&world, &m), (1_000 * TOKEN, 0));
    assert_eq!(world.token_authority(&vault(&m, &MINT)), m);
    // The vault data is byte for byte a plain token account of the mandate.
    for mint in [MINT, USDC] {
        let data = world.env.data(&vault(&m, &mint));
        assert_eq!(&data[72..76], &[0; 4], "no delegate");
        assert_eq!(&data[129..133], &[0; 4], "no close authority");
    }
}

#[test]
fn a_route_cannot_drain_the_proceeds() {
    let (mut world, _owner, m) = setup();
    let agent = world.agent.insecure_clone();
    world.slice(&m, 50 * TOKEN, 100 * USD).unwrap();
    world.advance(MINUTE);
    // Mode 4 takes the slice and then pays USDC out of the vault instead of
    // into it.
    let mallory = world.wallet(30, 0, 0);
    let sink = world.env.ata(&mallory.pubkey(), &USDC);
    for stolen in [100 * USD, 1] {
        let ix = world.slice_ix(
            &agent.pubkey(),
            &m,
            50 * TOKEN,
            &SWAP,
            world.route(&m, &sink),
            &World::swap_data(50 * TOKEN, stolen, 4),
        );
        assert_err(world.env.send(ix, &[&agent]), Error::MinOutNotMet);
    }
    assert_eq!(balances(&world, &m), (950 * TOKEN, 100 * USD));
    assert_eq!(world.usdc(&mallory.pubkey()), 0);
}

#[test]
fn the_slice_is_measured_on_the_mandate_own_vaults() {
    let (mut world, _owner, m) = setup();
    let (_other, m2) = world.owner_with_mandate(12, Terms::default());
    world.idle_round(&m2);
    let agent = world.agent.insecure_clone();
    let extra = world.env.ata(&pool(), &USDC);
    let data = World::swap_data(50 * TOKEN, 45 * USD, 0);
    // Another mandate's vaults where this mandate's are measured.
    let good = world.slice_ix(&agent.pubkey(), &m, 50 * TOKEN, &SWAP, world.route(&m, &extra), &data);
    for (index, wrong) in [(3, w(vault(&m2, &MINT))), (4, w(vault(&m2, &USDC))), (3, w(vault(&m, &USDC)))] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send(bad, &[&agent]), KitError::InvalidAccount);
    }
    // A route that reaches for the other mandate's vaults: this mandate's
    // signature does not move them.
    let mut route = world.route(&m, &extra);
    route[1] = w(vault(&m2, &MINT));
    route[2] = w(vault(&m2, &USDC));
    let reach = world.slice_ix(&agent.pubkey(), &m, 50 * TOKEN, &SWAP, route, &data);
    assert!(world.env.send(reach, &[&agent]).is_err());
    assert_eq!(balances(&world, &m2), (1_000 * TOKEN, 0));
    assert_eq!(balances(&world, &m), (1_000 * TOKEN, 0));
}

/// The agent signs the transaction, but only the mandate signs the route:
/// a route that names the agent as the swap's authority, to move the
/// agent's own tokens, is refused by the swap program for want of that
/// signature, before any vault check could matter.
#[test]
fn a_route_cannot_spend_the_agent_signature() {
    let (mut world, _owner, m) = setup();
    let agent = world.agent.insecure_clone();
    world.env.mint_to(&MINT, &agent.pubkey(), 100 * TOKEN);
    let extra = world.env.ata(&pool(), &USDC);
    let mut route = world.route(&m, &extra);
    route[0] = r(agent.pubkey());
    route[1] = w(world.env.ata(&agent.pubkey(), &MINT));
    let ix = world.slice_ix(&agent.pubkey(), &m, 50 * TOKEN, &SWAP, route, &World::swap_data(50 * TOKEN, 45 * USD, 0));
    assert_err(world.env.send(ix, &[&agent]), ProgramError::MissingRequiredSignature);
    assert_eq!(world.tokens(&agent.pubkey()), 100 * TOKEN);
    assert_eq!(balances(&world, &m), (1_000 * TOKEN, 0));
}

#[test]
fn a_route_is_at_most_thirty_two_accounts() {
    let (mut world, _owner, m) = setup();
    let agent = world.agent.insecure_clone();
    let extra = world.env.ata(&pool(), &USDC);
    let data = World::swap_data(50 * TOKEN, 45 * USD, 0);
    let mut route = world.route(&m, &extra);
    while route.len() < MAX_ROUTE_ACCOUNTS {
        route.push(r(Address::new_from_array([100 + route.len() as u8; 32])));
    }
    let full = world.slice_ix(&agent.pubkey(), &m, 50 * TOKEN, &SWAP, route.clone(), &data);
    world.env.send(full, &[&agent]).expect("a route of 32 accounts");
    world.advance(MINUTE);
    route.push(r(Address::new_from_array([99; 32])));
    let over = world.slice_ix(&agent.pubkey(), &m, 50 * TOKEN, &SWAP, route, &data);
    assert_err(world.env.send(over, &[&agent]), Error::InvalidParameter);
}

#[test]
fn slices_wait_for_the_first_auction_and_stop_with_the_mandate() {
    let mut world = World::local();
    let terms = Terms::default();
    let (owner, m) = world.owner_with_mandate(11, terms);
    world.fund_pool(10_000 * USD);
    // Open: no auction has run yet.
    assert_err(world.slice(&m, 50 * TOKEN, 45 * USD), Error::WrongStatus);
    // Listed: a block is out.
    let l = world.list(&m, 400 * TOKEN, 5);
    assert_err(world.slice(&m, 50 * TOKEN, 45 * USD), Error::WrongStatus);
    world.advance(5 * MINUTE);
    world.clear(&m, &l).unwrap();
    world.withdraw(&m, &l).unwrap();
    world.slice(&m, 50 * TOKEN, 45 * USD).unwrap();

    world.pause(1);
    world.advance(MINUTE);
    assert_err(world.slice(&m, 50 * TOKEN, 45 * USD), Error::Paused);
    world.pause(0);
    // The last second of the mandate still works; the next does not.
    world.env.set_time(world.mandate_state(&m).expiry - 1);
    world.slice(&m, 50 * TOKEN, 45 * USD).unwrap();
    world.advance(MINUTE);
    assert_err(world.slice(&m, 50 * TOKEN, 45 * USD), Error::MandateExpired);
    world.close(&owner, &m).unwrap();
    assert_eq!(world.tokens(&owner.pubkey()), 900 * TOKEN);
    assert_eq!(world.usdc(&owner.pubkey()), 90 * USD);
}

#[test]
fn an_auction_and_slices_add_up_and_the_owner_is_paid_all_of_it() {
    let mut world = World::local();
    let (owner, m) = world.owner_with_mandate(11, Terms::default());
    world.fund_pool(10_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    let l = world.list(&m, 400 * TOKEN, 5);
    world.open(&m, &l);
    world.bid(&carol, &l, 1_200_000, 400 * TOKEN).unwrap();
    world.env.set_time(world.listing_state(&l).deadline);
    world.clear(&m, &l).unwrap();
    world.settle(&m, &l).unwrap();
    world.withdraw(&m, &l).unwrap();
    world.close_book(&m, &l).unwrap();

    world.slice(&m, 50 * TOKEN, 45 * USD).unwrap();
    world.advance(MINUTE);
    world.slice(&m, 50 * TOKEN, 50 * USD).unwrap();
    let state = world.mandate_state(&m);
    assert_eq!((state.qty_sold, state.proceeds), (500 * TOKEN, 575 * USD));
    assert_eq!(balances(&world, &m), (500 * TOKEN, 575 * USD));
    // vault + sold == total, and every sale was at or above the minimum.
    assert_eq!(500 * TOKEN + state.qty_sold, state.qty_total);
    assert!(meets_min(state.qty_sold, state.proceeds, state.min_px));

    world.close(&owner, &m).unwrap();
    assert_eq!(world.tokens(&owner.pubkey()), 500 * TOKEN);
    assert_eq!(world.usdc(&owner.pubkey()), 575 * USD);
    assert_eq!(world.tokens(&carol.pubkey()), 400 * TOKEN);
    assert_eq!(world.tokens(&pool()), 100 * TOKEN);
}
