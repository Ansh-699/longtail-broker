#![cfg(feature = "runtime-tests")]
//! The config and the mandate against the built `broker.so` in local mode:
//! who may create, cancel and close, and where the tokens go.

mod common;
use common::*;

fn stranger(world: &mut World) -> Keypair {
    world.env.funded(Keypair::new())
}

#[test]
fn init_config_writes_the_config_and_runs_once() {
    let mut world = World::new();
    world.init(LOCAL, bid_mode::DIRECT, 0).unwrap();
    let state = world.env.get::<Config>(&config());
    assert_eq!(state.admin, world.admin().to_bytes());
    assert_eq!(state.reporter, world.reporter.pubkey().to_bytes());
    assert_eq!(state.usdc_mint, USDC.to_bytes());
    assert_eq!(state.swap_program, SWAP.to_bytes());
    assert_eq!((state.pause, state.bid_mode, state.reveal_secs), (0, 0, 0));
    assert!(!state.rollup());
    assert_eq!(world.env.owner(&payer_pda()), Some(ID), "nothing is delegated");
    assert_eq!(world.env.get::<Payer>(&payer_pda()).commits, 0);
    assert_err(
        world.init(LOCAL, bid_mode::DIRECT, 0),
        KitError::AlreadyInitialized,
    );
}

#[test]
fn init_config_refuses_bad_settings_addresses_and_short_data() {
    let mut world = World::new();
    let admin = world.admin();
    let reporter = world.reporter.pubkey();
    let accounts = world.init_accounts();
    // An unknown bid mode, and commit-and-reveal without a usable window.
    for (mode, reveal) in [
        (2u8, 60u32),
        (bid_mode::COMMIT_REVEAL, 0),
        (bid_mode::COMMIT_REVEAL, MAX_REVEAL_SECONDS + 1),
    ] {
        let data = World::init_data(LOCAL, &reporter, mode, reveal);
        assert_err(
            world.env.send_payer(world.env.ix(data, accounts.clone())),
            Error::InvalidParameter,
        );
    }
    // No USDC mint.
    let mut data = World::init_data(LOCAL, &reporter, bid_mode::DIRECT, 0);
    data[65..97].fill(0);
    assert_err(
        world.env.send_payer(world.env.ix(data, accounts.clone())),
        Error::InvalidParameter,
    );
    // The two accounts the other way round.
    let data = World::init_data(LOCAL, &reporter, bid_mode::DIRECT, 0);
    let swapped = vec![ws(admin), w(payer_pda()), w(config()), r(SYSTEM), r(world.env.program_data())];
    assert_err(
        world.env.send_payer(world.env.ix(data.clone(), swapped)),
        KitError::InvalidAccount,
    );
    assert_err(
        world
            .env
            .send_payer(world.env.ix(data[..100].to_vec(), accounts.clone())),
        KitError::InvalidInstruction,
    );
    // An admin who is named but did not sign.
    let other = stranger(&mut world);
    let mut unsigned = accounts.clone();
    unsigned[0] = w(admin);
    assert_err(
        world.env.send(world.env.ix(data.clone(), unsigned), &[&other]),
        ProgramError::MissingRequiredSignature,
    );
    assert!(!world.env.exists(&config()));
    world
        .env
        .send_payer(world.env.ix(data, accounts))
        .expect("init_config");
}

/// The normal suites use a placeholder for LiteSVM. scripts/check-custody.sh
/// runs this test with a real ID in all three build configurations.
#[test]
fn a_deployable_build_needs_the_private_build_for_a_rollup() {
    let mut world = World::new();
    world.env.load_mock_delegation_program();
    let result = world.init(VALIDATOR, bid_mode::DIRECT, 0);
    let opt_in = std::env::var("BROKER_LOCAL_CUSTODY_TESTS").as_deref() == Ok("1");
    assert_eq!(broker::LOCAL_CUSTODY_TESTS, opt_in, "build flag is stale");
    if !broker::DEPLOYABLE || (cfg!(feature = "per") && opt_in) {
        result.expect("rollup mode");
        return;
    }
    let refusal = if cfg!(feature = "per") {
        Error::PrivateCustodyDisabled
    } else {
        Error::NeedsPrivateBuild
    };
    assert_err(result, refusal);
    assert!(!world.env.exists(&config()), "nothing is written");
    assert!(!world.env.exists(&payer_pda()), "no delegated payer");

    // Model an upgrade by restoring a nonzero validator after local setup.
    // New exposure is refused before any CPI. An existing seller keeps
    // the right to cancel and withdraw the portion still in a free vault.
    let mut world = World::local();
    let terms = Terms::default();
    let (alice, free) = world.owner_with_mandate(11, terms);
    let (_, live) = world.owner_with_mandate(12, terms);
    let listing = world.list(&live, 100 * TOKEN, 5);
    let bidder = world.wallet(13, 0, 100 * USD);
    let seller = world.wallet(14, terms.qty_total, 0);
    let agent = world.agent.insecure_clone();
    let mut data = world.env.data(&config());
    let at = core::mem::offset_of!(Config, validator);
    data[at..at + 32].copy_from_slice(&VALIDATOR);
    world.env.set_data(config(), data);
    assert_err(world.create_mandate(&seller, 0, terms), refusal);
    assert_eq!(world.tokens(&seller.pubkey()), terms.qty_total);
    assert_err(
        world.list_as(&agent, &free, TOKEN, world.now() + MINUTE),
        refusal,
    );
    assert_eq!(world.mandate_state(&free).live, 0);
    assert_err(world.delegate_as(&agent, &live, &listing), refusal);
    assert_eq!(world.listing_state(&listing).delegated, 0);
    assert_err(world.bid(&bidder, &listing, PX, 100 * TOKEN), refusal);
    assert_eq!(world.usdc(&bidder.pubkey()), 100 * USD);
    world.cancel(&alice, &free).unwrap();
    world.close(&alice, &free).unwrap();
    assert_eq!(world.tokens(&alice.pubkey()), terms.qty_total);
}

#[test]
fn only_the_upgrade_authority_inits() {
    let mut world = World::new();
    let data = World::init_data(LOCAL, &world.reporter.pubkey(), bid_mode::DIRECT, 0);
    let good = world.init_accounts();
    let admin = world.env.payer.insecure_clone();
    let send = |world: &mut World, accounts: Vec<AccountMeta>, signer: &Keypair| {
        let ix = world.env.ix(data.clone(), accounts);
        world.env.send(ix, &[signer])
    };

    // Not this program's ProgramData account: the program account itself,
    // another program's ProgramData, an account of another owner.
    for wrong in [ID, program_data_address(&SWAP), config()] {
        let mut accounts = good.clone();
        accounts[4] = r(wrong);
        assert_err(send(&mut world, accounts, &admin), KitError::InvalidAccount);
    }
    // Missing altogether.
    assert_err(
        send(&mut world, good[..4].to_vec(), &admin),
        ProgramError::NotEnoughAccountKeys,
    );
    // Another key that signs, and the authority named but not signing.
    let squatter = stranger(&mut world);
    let mut accounts = good.clone();
    accounts[0] = ws(squatter.pubkey());
    assert_err(send(&mut world, accounts, &squatter), KitError::Unauthorized);
    let mut accounts = good.clone();
    accounts[0] = w(admin.pubkey());
    assert_err(
        send(&mut world, accounts, &squatter),
        ProgramError::MissingRequiredSignature,
    );
    // A program whose upgrades are disabled: nobody inits it.
    world.env.set_upgrade_authority(None);
    assert_err(send(&mut world, good.clone(), &admin), KitError::Unauthorized);
    assert!(!world.env.exists(&config()), "nothing was created");

    world.env.set_upgrade_authority(Some(admin.pubkey()));
    send(&mut world, good, &admin).expect("init_config by the upgrade authority");
    assert_eq!(world.env.get::<Config>(&config()).admin, admin.pubkey().to_bytes());
}

#[test]
fn only_the_admin_sets_the_config() {
    let mut world = World::local();
    let admin = world.env.payer.insecure_clone();
    let mallory = stranger(&mut world);
    assert_err(
        world.set_config_as(&mallory, mallory.pubkey(), 0, bid_mode::DIRECT, 0),
        Error::Unauthorized,
    );
    assert_err(
        world.set_config_as(&admin, SYSTEM, 0, 9, 0),
        Error::InvalidParameter,
    );
    assert_err(
        world.set_config_as(&admin, SYSTEM, 0, bid_mode::COMMIT_REVEAL, 0),
        Error::InvalidParameter,
    );
    world
        .set_config_as(&admin, SYSTEM, 1, bid_mode::COMMIT_REVEAL, 90)
        .unwrap();
    let state = world.env.get::<Config>(&config());
    assert_eq!(
        (state.pause, state.bid_mode, state.reveal_secs, state.admin),
        (1, bid_mode::COMMIT_REVEAL, 90, admin.pubkey().to_bytes()),
        "a zero admin keeps the admin"
    );
    assert_eq!(
        (state.validator, state.usdc_mint),
        (LOCAL, USDC.to_bytes()),
        "the validator and the mint cannot be changed"
    );

    // Handing over: the old admin is out, the new one is in.
    world
        .set_config_as(&admin, mallory.pubkey(), 0, bid_mode::DIRECT, 0)
        .unwrap();
    assert_err(
        world.set_config_as(&admin, SYSTEM, 1, bid_mode::DIRECT, 0),
        Error::Unauthorized,
    );
    world
        .set_config_as(&mallory, SYSTEM, 1, bid_mode::DIRECT, 0)
        .unwrap();
    assert_eq!(world.env.get::<Config>(&config()).pause, 1);
}

#[test]
fn create_mandate_moves_the_tokens_into_the_vault() {
    let mut world = World::local();
    let terms = Terms::default();
    let alice = world.wallet(11, terms.qty_total + 5 * TOKEN, 0);
    let a = alice.pubkey();
    let now = world.now();
    world.create_mandate(&alice, 7, terms).unwrap();

    let address = mandate(&a, 7);
    let m = world.mandate_state(&address);
    assert_eq!((m.owner, m.agent), (a.to_bytes(), world.agent.pubkey().to_bytes()));
    assert_eq!((m.mint, m.id), (MINT.to_bytes(), 7));
    assert_eq!(
        (m.vault_t, m.vault_usdc),
        (vault(&address, &MINT).to_bytes(), vault(&address, &USDC).to_bytes())
    );
    assert_eq!(
        (m.qty_total, m.qty_sold, m.proceeds, m.min_px),
        (terms.qty_total, 0, 0, terms.min_px)
    );
    assert_eq!(
        (m.max_slice_qty, m.min_gap, m.expiry, m.created_at),
        (terms.max_slice_qty, terms.min_gap, now + terms.lifetime, now)
    );
    assert_eq!(
        (m.status, m.live, m.listings, m.slices, m.last_slice_at),
        (mandate_status::OPEN, 0, 0, 0, 0)
    );
    assert_eq!(world.env.token_balance(&vault(&address, &MINT)), terms.qty_total);
    assert_eq!(world.env.token_balance(&vault(&address, &USDC)), 0);
    assert_eq!(world.tokens(&a), 5 * TOKEN, "only the mandate's quantity left");
    // Both vaults are token accounts whose authority is the mandate.
    for mint in [MINT, USDC] {
        let data = world.env.data(&vault(&address, &mint));
        assert_eq!(world.env.owner(&vault(&address, &mint)), Some(TOKEN_PROGRAM));
        assert_eq!((&data[0..32], &data[32..64]), (mint.as_ref(), address.as_ref()));
    }
    // The same id cannot be created twice; another id can.
    world.env.mint_to(&MINT, &a, terms.qty_total);
    assert_err(
        world.create_mandate(&alice, 7, terms),
        KitError::AlreadyInitialized,
    );
    world.create_mandate(&alice, 8, terms).unwrap();
}

#[test]
fn create_mandate_refuses_bad_terms() {
    let mut world = World::local();
    let good = Terms::default();
    let alice = world.wallet(11, good.qty_total, 0);
    for (terms, why) in [
        (Terms { qty_total: 0, ..good }, "nothing to sell"),
        (Terms { min_px: 0, ..good }, "no minimum price"),
        (Terms { lifetime: 0, ..good }, "already expired"),
        (Terms { lifetime: -5, ..good }, "expired in the past"),
        (
            Terms { lifetime: MAX_MANDATE_SECONDS + 1, ..good },
            "longer than thirty days",
        ),
    ] {
        let result = world.create_mandate(&alice, 0, terms);
        assert!(result.is_err(), "{why}");
        assert_err(result, Error::InvalidParameter);
    }
    // Exactly thirty days is allowed.
    world
        .create_mandate(&alice, 0, Terms { lifetime: MAX_MANDATE_SECONDS, ..good })
        .unwrap();
}

#[test]
fn create_mandate_refuses_wrong_accounts_and_an_agent_of_zero() {
    let mut world = World::local();
    let terms = Terms::default();
    let alice = world.wallet(11, terms.qty_total, 0);
    let a = alice.pubkey();
    let good = world.create_mandate_ix(&a, 0, terms);

    // No agent: bytes 9..41 of the data.
    let mut no_agent = good.clone();
    no_agent.data[9..41].fill(0);
    assert_err(world.env.send(no_agent, &[&alice]), Error::InvalidParameter);

    // USDC as the token to sell, another mint as USDC, a mint that is not a
    // mint at all, a wrong vault, a mandate at someone else's address, a
    // program that is not the token program.
    let other_mint = Address::new_from_array([44; 32]);
    world.env.create_mint(other_mint, 6);
    let bob = world.wallet(12, 0, 0).pubkey();
    for (index, wrong) in [
        (3, r(USDC)),
        (4, r(other_mint)),
        (3, r(config())),
        (5, w(vault(&mandate(&a, 0), &USDC))),
        (6, w(vault(&mandate(&a, 0), &MINT))),
        (2, w(mandate(&bob, 0))),
        (8, r(SYSTEM)),
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send(bad, &[&alice]), KitError::InvalidAccount);
    }
    // USDC as the token with every account consistent with that (the two
    // vaults are then one address): refused by the rule itself, not because
    // an address happens not to match.
    let carol = world.wallet(13, 0, terms.qty_total);
    let c = carol.pubkey();
    let mut usdc_sale = world.create_mandate_ix(&c, 0, terms);
    usdc_sale.accounts[3] = r(USDC);
    usdc_sale.accounts[5] = w(vault(&mandate(&c, 0), &USDC));
    usdc_sale.accounts[7] = w(world.env.ata(&c, &USDC));
    assert_err(world.env.send(usdc_sale, &[&carol]), KitError::InvalidAccount);
    assert!(!world.env.exists(&mandate(&c, 0)));

    // The owner's balance does not cover the quantity: the token program
    // refuses the transfer and nothing is left behind.
    let mut too_much = good.clone();
    too_much.data[41..49].copy_from_slice(&(terms.qty_total + 1).to_le_bytes());
    assert_err(world.env.send(too_much, &[&alice]), ProgramError::Custom(1));
    assert!(!world.env.exists(&mandate(&a, 0)));

    // An owner who is named but did not sign.
    let mallory = stranger(&mut world);
    let mut unsigned = good.clone();
    unsigned.accounts[0] = w(a);
    assert_err(
        world.env.send(unsigned, &[&mallory]),
        ProgramError::MissingRequiredSignature,
    );
    world.env.send(good, &[&alice]).expect("create_mandate");
}

#[test]
fn a_paused_program_takes_no_new_mandate() {
    let mut world = World::local();
    let terms = Terms::default();
    let alice = world.wallet(11, terms.qty_total, 0);
    world.pause(1);
    assert_err(world.create_mandate(&alice, 0, terms), Error::Paused);
    world.pause(0);
    world.create_mandate(&alice, 0, terms).unwrap();
}

#[test]
fn the_owner_cancels_and_nobody_else_does() {
    let mut world = World::local();
    let (alice, m) = world.owner_with_mandate(11, Terms::default());
    let mallory = stranger(&mut world);
    assert_err(world.cancel(&mallory, &m), Error::Unauthorized);
    let agent = world.agent.insecure_clone();
    assert_err(world.cancel(&agent, &m), Error::Unauthorized);
    assert_eq!(world.mandate_state(&m).status, mandate_status::OPEN);

    world.cancel(&alice, &m).unwrap();
    assert_eq!(world.mandate_state(&m).status, mandate_status::CANCELLED);
    // Cancelling again changes nothing.
    world.cancel(&alice, &m).unwrap();
    // A cancelled mandate takes no listing and no slice.
    let deadline = world.now() + 5 * MINUTE;
    assert_err(
        world.list_as(&agent, &m, TOKEN, deadline),
        Error::MandateCancelled,
    );
    world.fund_pool(1_000 * USD);
    assert_err(world.slice(&m, TOKEN, USD), Error::MandateCancelled);
}

#[test]
fn cancelling_works_while_the_program_is_paused() {
    let mut world = World::local();
    let (alice, m) = world.owner_with_mandate(11, Terms::default());
    world.pause(1);
    world.cancel(&alice, &m).unwrap();
    world.close(&alice, &m).unwrap();
    assert_eq!(world.tokens(&alice.pubkey()), Terms::default().qty_total);
}

#[test]
fn the_owner_closes_and_gets_everything_back() {
    let mut world = World::local();
    let terms = Terms::default();
    let (alice, m) = world.owner_with_mandate(11, terms);
    let a = alice.pubkey();
    assert_eq!(world.tokens(&a), 0);
    let rent = world.env.lamports(&vault(&m, &MINT)) + world.env.lamports(&vault(&m, &USDC));
    let before = world.env.lamports(&a);

    world.close(&alice, &m).unwrap();
    assert_eq!(world.tokens(&a), terms.qty_total);
    assert_eq!(world.usdc(&a), 0);
    assert!(!world.env.exists(&vault(&m, &MINT)) && !world.env.exists(&vault(&m, &USDC)));
    // The owner paid the fee, so the vaults' rent comes back less one signature.
    assert_eq!(world.env.lamports(&a), before + rent - 5_000);
    let state = world.mandate_state(&m);
    assert_eq!((state.status, state.qty_sold, state.proceeds), (mandate_status::CLOSED, 0, 0));

    // Closed is final.
    assert_err(world.cancel(&alice, &m), Error::WrongStatus);
    assert_err(world.close(&alice, &m), Error::WrongStatus);
    let agent = world.agent.insecure_clone();
    let deadline = world.now() + 5 * MINUTE;
    assert_err(world.list_as(&agent, &m, TOKEN, deadline), Error::WrongStatus);
    world.fund_pool(1_000 * USD);
    assert_err(world.slice(&m, TOKEN, USD), Error::WrongStatus);
}

#[test]
fn anyone_closes_after_expiry_and_the_owner_is_still_who_gets_paid() {
    let mut world = World::local();
    let terms = Terms::default();
    let (alice, m) = world.owner_with_mandate(11, terms);
    let a = alice.pubkey();
    let mallory = stranger(&mut world);
    let agent = world.agent.insecure_clone();

    // Before expiry only the owner closes.
    world.advance(terms.lifetime - 1);
    assert_err(world.close(&mallory, &m), Error::Unauthorized);
    assert_err(world.close(&agent, &m), Error::Unauthorized);

    world.advance(1);
    // The caller cannot name its own accounts as the destination, nor
    // itself as the owner who gets the rent.
    let good = world.close_ix(&mallory.pubkey(), &m);
    let own_t = world.env.mint_to(&MINT, &mallory.pubkey(), 0);
    let own_usdc = world.env.mint_to(&USDC, &mallory.pubkey(), 0);
    for (index, wrong) in [
        (5, w(own_t)),
        (6, w(own_usdc)),
        (2, w(mallory.pubkey())),
        (3, w(vault(&m, &USDC))),
        (4, w(vault(&m, &MINT))),
        (7, r(SYSTEM)),
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send(bad, &[&mallory]), KitError::InvalidAccount);
    }
    let lamports = world.env.lamports(&a);
    let rent = world.env.lamports(&vault(&m, &MINT)) + world.env.lamports(&vault(&m, &USDC));
    world.env.send(good, &[&mallory]).expect("close after expiry");
    assert_eq!(world.tokens(&a), terms.qty_total);
    assert_eq!(world.tokens(&mallory.pubkey()), 0);
    assert_eq!(world.env.lamports(&a), lamports + rent, "the rent too");
}

#[test]
fn a_mandate_with_a_block_out_cannot_close() {
    let mut world = World::local();
    let terms = Terms::default();
    let (alice, m) = world.owner_with_mandate(11, terms);
    let l = world.list(&m, 400 * TOKEN, 5);
    assert_err(world.close(&alice, &m), Error::ListingLive);
    // Not even after it expired, by anyone.
    world.advance(terms.lifetime);
    let mallory = stranger(&mut world);
    assert_err(world.close(&mallory, &m), Error::ListingLive);
    assert_err(world.close(&alice, &m), Error::ListingLive);

    // Once the block is back, everything is paid out.
    world.clear(&m, &l).unwrap();
    world.withdraw(&m, &l).unwrap();
    world.close(&mallory, &m).unwrap();
    assert_eq!(world.tokens(&alice.pubkey()), terms.qty_total);
}

#[test]
fn closing_pays_out_what_strangers_sent_to_the_vaults_too() {
    let mut world = World::local();
    let terms = Terms::default();
    let (alice, m) = world.owner_with_mandate(11, terms);
    let donor = world.wallet(30, 3 * TOKEN, 7 * USD);
    world.give(&donor, &MINT, &vault(&m, &MINT), 3 * TOKEN);
    world.give(&donor, &USDC, &vault(&m, &USDC), 7 * USD);
    world.close(&alice, &m).unwrap();
    assert_eq!(world.tokens(&alice.pubkey()), terms.qty_total + 3 * TOKEN);
    assert_eq!(world.usdc(&alice.pubkey()), 7 * USD);
    // The totals record the mandate's own sales, not the gift.
    let state = world.mandate_state(&m);
    assert_eq!((state.qty_sold, state.proceeds), (0, 0));
}

#[test]
fn an_owner_who_did_not_sign_authorises_nothing() {
    let mut world = World::local();
    let (alice, m) = world.owner_with_mandate(11, Terms::default());
    let a = alice.pubkey();
    let mallory = stranger(&mut world);
    let cancel = world.env.ix(vec![CANCEL_MANDATE], vec![r(a), w(m)]);
    assert_err(
        world.env.send(cancel, &[&mallory]),
        ProgramError::MissingRequiredSignature,
    );
    let mut close = world.close_ix(&a, &m);
    close.accounts[0] = r(a);
    assert_err(
        world.env.send(close, &[&mallory]),
        ProgramError::MissingRequiredSignature,
    );
    assert_eq!(world.mandate_state(&m).status, mandate_status::OPEN);
}

#[test]
fn accounts_of_the_wrong_kind_are_refused() {
    let mut world = World::local();
    let (alice, m) = world.owner_with_mandate(11, Terms::default());
    // The config where a mandate belongs, and a mandate that is read-only.
    let wrong = world
        .env
        .ix(vec![CANCEL_MANDATE], vec![rs(alice.pubkey()), w(config())]);
    assert_err(world.env.send(wrong, &[&alice]), KitError::InvalidAccount);
    let read_only = world
        .env
        .ix(vec![CANCEL_MANDATE], vec![rs(alice.pubkey()), r(m)]);
    assert_err(world.env.send(read_only, &[&alice]), KitError::InvalidAccount);
    // A token account is not a mandate either.
    let token = world
        .env
        .ix(vec![CANCEL_MANDATE], vec![rs(alice.pubkey()), w(vault(&m, &MINT))]);
    assert_err(world.env.send(token, &[&alice]), KitError::InvalidAccount);
}

#[test]
fn unknown_and_empty_instructions_are_refused() {
    let mut world = World::local();
    for data in [vec![], vec![18], vec![195], vec![255]] {
        let ix = world.env.ix(data, vec![r(config())]);
        assert_err(world.env.send_payer(ix), Error::InvalidInstruction);
    }
    // Too few accounts and too little data.
    let ix = world.env.ix(vec![CANCEL_MANDATE], vec![r(config())]);
    assert_err(world.env.send_payer(ix), ProgramError::NotEnoughAccountKeys);
    let (alice, _m) = world.owner_with_mandate(11, Terms::default());
    let mut short = world.create_mandate_ix(&alice.pubkey(), 1, Terms::default());
    short.data.truncate(60);
    assert_err(world.env.send(short, &[&alice]), KitError::InvalidInstruction);
}

#[test]
fn nobody_but_the_delegation_program_can_call_the_undelegate_callback() {
    let mut world = World::local();
    let (alice, m) = world.owner_with_mandate(11, Terms::default());
    let a = alice.pubkey();
    let admin = world.admin();
    // The callback creates an account from the buffer's bytes, so a forged
    // call could write any state: a mandate that does not exist yet (id 1),
    // or over one that does.
    for (target, id) in [(mandate(&a, 1), 1u64), (m, 0)] {
        let id = id.to_le_bytes();
        let mut data = rollup_kit::magicblock::EXTERNAL_UNDELEGATE_DISCRIMINATOR.to_vec();
        data.extend_from_slice(&3u32.to_le_bytes());
        for seed in [MANDATE_SEED, a.as_ref(), &id[..]] {
            data.extend_from_slice(&(seed.len() as u32).to_le_bytes());
            data.extend_from_slice(seed);
        }
        let buffer = Address::find_program_address(
            &[b"undelegate-buffer", target.as_ref()],
            &DELEGATION_PROGRAM,
        )
        .0;
        // The right buffer address, but nobody can sign for it.
        let unsigned = world.env.ix(
            data.clone(),
            vec![w(target), r(buffer), ws(admin), r(SYSTEM)],
        );
        assert_err(
            world.env.send_payer(unsigned),
            KitError::MagicBlockInvalidAccount,
        );
        // A buffer the caller can sign for is not the delegation program's.
        let forged = world
            .env
            .ix(data, vec![w(target), rs(admin), ws(admin), r(SYSTEM)]);
        assert_err(
            world.env.send_payer(forged),
            KitError::MagicBlockInvalidAccount,
        );
    }
    assert!(!world.env.exists(&mandate(&a, 1)), "nothing was created");
    assert_eq!(world.mandate_state(&m).owner, a.to_bytes());
}
