#![cfg(all(feature = "runtime-tests", feature = "per"))]
//! The private path against the ephemeral token program MagicBlock ships,
//! not a recorder: its binary from the validator package
//! (`@magicblock-labs/ephemeral-validator` 2.0.3, `bin/local-dumps`, loaded by
//! rollup-kit-test's `load_espl_programs` with the permission program), run in
//! LiteSVM with the real delegation program, on its mainnet side. Skipped
//! when a binary is not found (`ESPL_SO`, `PERMISSION_SO`, `DLP_SO` name
//! others); `REQUIRE_REAL_DLP=1` makes a missing binary a failure.
//!
//! ```text
//! SBF_OUT_DIR=$PWD/target/deploy-per REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests,per --test runtime_espl -- --include-ignored
//! ```

mod common;
use common::*;
use rollup_kit::magicblock::DELEGATION_PROGRAM_ID;
use rollup_kit::per::spl;

const ESPL: Address = spl::ESPL_TOKEN_PROGRAM_ID;
const ATA: Address = Address::new_from_array(broker::token::ATA_PROGRAM_ID.to_bytes());
const TOKENS: Address = Address::new_from_array(spl::TOKEN_PROGRAM_ID.to_bytes());
/// A validator nobody runs.
const NOBODY: [u8; 32] = [0xAB; 32];

/// Rollup mode on the `per` build with the real delegation and ephemeral
/// token programs, and the token program's vault for both mints.
fn world() -> Option<World> {
    let mut world = World::new();
    // The kit's loader also brings the permission program; REQUIRE_REAL_DLP
    // makes a missing binary a failure.
    if !world.env.load_delegation_program() || !world.env.load_espl_programs() {
        eprintln!("skipped: no delegation, ephemeral token or permission program binary (DLP_SO, ESPL_SO, PERMISSION_SO)");
        return None;
    }
    world.env.load_mock_magic_program();
    world.init(VALIDATOR, bid_mode::DIRECT, 0).expect("init_config in rollup mode");
    world.bid_lock = 640 * USD;
    for mint in [MINT, USDC] {
        let vault = gv(&mint);
        let ix = espl(
            vec![spl::EphemeralSplDiscriminator::InitializeGlobalVault as u8],
            vec![w(vault), ws(world.admin()), r(mint), w(eata(&vault, &mint)), w(world.env.ata(&vault, &mint)), r(TOKENS), r(ATA), r(SYSTEM)],
        );
        world.env.send_payer(ix).expect("the token program's vault for the mint");
    }
    Some(world)
}

fn eata(user: &Address, mint: &Address) -> Address {
    spl::EphemeralAta::find_pda(user, mint).0
}
fn gv(mint: &Address) -> Address {
    spl::GlobalVault::find_pda(mint).0
}
/// The custodian of a listing or a book at the nonce the helpers list with.
fn custodian(of: &Address) -> Address {
    Address::find_program_address(&[CUSTODY_SEED, of.as_ref(), &LIST_NONCE], &ID).0
}
fn espl(data: Vec<u8>, accounts: Vec<AccountMeta>) -> Instruction {
    Instruction { program_id: ESPL, accounts, data }
}

/// `DelegateEphemeralAta` of `e`, paid by `payer`, to `validator`.
fn delegate(payer: &Address, e: &Address, validator: [u8; 32]) -> Instruction {
    let dlp = |tag: &[u8]| Address::find_program_address(&[tag, e.as_ref()], &DELEGATION_PROGRAM_ID).0;
    let mut data = vec![spl::EphemeralSplDiscriminator::DelegateEphemeralAta as u8];
    data.extend_from_slice(&validator);
    let buffer = Address::find_program_address(&[b"buffer", e.as_ref()], &ESPL).0;
    espl(data, vec![ws(*payer), w(*e), r(ESPL), w(buffer), w(dlp(b"delegation")), w(dlp(b"delegation-metadata")), r(DELEGATION_PROGRAM_ID), r(SYSTEM)])
}

/// `list_block` of the whole 1,000 in ephemeral custody: the custodians'
/// accounts and eatas opened by the real program, the block still in the
/// mandate's vault.
fn listed(world: &mut World) -> (Keypair, Address, Address) {
    let (owner, m) = world.owner_with_mandate(11, Terms::default());
    let agent = world.agent.insecure_clone();
    world.env.send(list_ix(world, &m), &[&agent]).expect("list_block");
    (owner, m, listing(&m, 0))
}

/// `list_block` of the whole 1,000 as the mandate's next listing, for five minutes.
fn list_ix(world: &World, m: &Address) -> Instruction {
    let m = *m;
    let l = listing(&m, world.mandate_state(&m).listings);
    let (seller, keeper) = (custodian(&l), custodian(&book(&l)));
    let deadline = world.now() + 5 * MINUTE;
    let mut data = vec![LIST_BLOCK];
    data.extend_from_slice(&(1_000 * TOKEN).to_le_bytes());
    data.extend_from_slice(&deadline.to_le_bytes());
    data.extend_from_slice(&world.bid_lock.to_le_bytes());
    data.extend_from_slice(&LIST_NONCE);
    let accounts = vec![
        ws(world.agent.pubkey()),
        r(config()),
        w(m),
        w(l),
        w(book(&l)),
        w(vault(&m, &MINT)),
        w(world.env.ata(&seller, &MINT)),
        w(world.env.ata(&seller, &USDC)),
        w(world.env.ata(&keeper, &USDC)),
        r(MINT),
        r(USDC),
        r(TOKENS),
        r(SYSTEM),
        r(seller),
        r(keeper),
        r(ESPL),
        r(ATA),
        w(eata(&seller, &MINT)),
        w(eata(&seller, &USDC)),
        w(eata(&keeper, &USDC)),
    ];
    world.env.ix(data, accounts)
}

/// `delegate_listing` of a private listing: the real program's deposit and
/// eata delegations, the real delegation program's for the listing and the
/// book.
fn delegate_ix(world: &World, m: &Address, l: &Address) -> Instruction {
    let (seller, keeper) = (custodian(l), custodian(&book(l)));
    let token_vault = gv(&MINT);
    let mut accounts = vec![
        ws(world.agent.pubkey()),
        r(config()),
        r(*m),
        w(*l),
        w(book(l)),
        r(SYSTEM),
        r(ESPL),
        w(vault(m, &MINT)),
        r(MINT),
        r(token_vault),
        w(world.env.ata(&token_vault, &MINT)),
        r(TOKENS),
    ];
    for e in [eata(&seller, &MINT), eata(&seller, &USDC), eata(&keeper, &USDC)] {
        let dlp = |tag: &[u8]| Address::find_program_address(&[tag, e.as_ref()], &DELEGATION_PROGRAM_ID).0;
        let buffer = Address::find_program_address(&[b"buffer", e.as_ref()], &ESPL).0;
        accounts.extend([w(e), w(buffer), w(dlp(b"delegation")), w(dlp(b"delegation-metadata"))]);
    }
    accounts.extend(world.env.delegation_tail(l));
    accounts.extend(world.env.delegation_tail(&book(l)));
    world.env.ix(vec![DELEGATE_LISTING], accounts)
}

/// The custodians were `["custody", listing]` and `["custody", book]`, and
/// a listing's address follows from its mandate and count, so anyone could
/// work out the eatas of every future listing of a mandate, open them and
/// delegate them to a validator nobody runs: `list_block` took such an eata
/// as opened, `delegate_listing` was refused, and no listing could ever
/// reach the rollup (aed5004). Now the custodians' addresses end with a
/// nonce the agent picks in `list_block`: eatas a stranger prepared at the
/// old addresses change nothing.
#[test]
fn a_stranger_cannot_block_a_listing_before_it_is_listed() {
    let Some(mut world) = world() else { return };
    let (_owner, m) = world.owner_with_mandate(11, Terms::default());
    let mallory = world.wallet(41, 0, 0);
    let old = |of: &Address| Address::find_program_address(&[CUSTODY_SEED, of.as_ref()], &ID).0;
    for n in [0, 1] {
        let l = listing(&m, n);
        for (owner, mint) in [(old(&l), MINT), (old(&l), USDC), (old(&book(&l)), USDC)] {
            let e = eata(&owner, &mint);
            let open = espl(vec![spl::EphemeralSplDiscriminator::InitializeEphemeralAta as u8], vec![w(e), ws(mallory.pubkey()), r(owner), r(mint), r(SYSTEM)]);
            world.env.send(open, &[&mallory]).expect("a stranger opens an eata at an old custodian's address");
            world.env.send(delegate(&mallory.pubkey(), &e, NOBODY), &[&mallory]).expect("and delegates it to a validator nobody runs");
        }
    }
    let agent = world.agent.insecure_clone();
    world.env.send(list_ix(&world, &m), &[&agent]).expect("list_block at a nonce");
    let l = listing(&m, 0);
    assert_eq!(world.listing_state(&l).custody_nonce, LIST_NONCE, "the listing keeps the nonce");
    assert_eq!(world.book_state(&l).custody_nonce, LIST_NONCE, "and the book");
    world.env.send(delegate_ix(&world, &m, &l), &[&agent]).expect("delegate_listing: the block deposited and delegated");
    assert!(world.env.is_delegated(&eata(&custodian(&l), &MINT)));
}

/// The block enters the listing custodian's eata in the instruction that
/// delegates it, so no transaction leaves it undelegated with a balance, and
/// a delegated eata cannot be delegated again: the stranger who could send
/// a listed block to a validator nobody runs before (the ignored test this
/// replaces, e1270fa) has no moment to.
#[test]
fn the_block_is_deposited_and_delegated_in_one_instruction() {
    let Some(mut world) = world() else { return };
    let (_owner, m, l) = listed(&mut world);
    let e = eata(&custodian(&l), &MINT);
    let agent = world.agent.insecure_clone();
    let meta = world.env.send(delegate_ix(&world, &m, &l), &[&agent]).expect("delegate_listing: deposit and delegations");
    println!("delegate_listing: {} compute units", meta.compute_units_consumed);
    assert!(world.env.is_delegated(&e) && world.env.is_delegated(&l) && world.env.is_delegated(&book(&l)));
    assert_eq!(u64::from_le_bytes(world.env.data(&e)[64..72].try_into().unwrap()), 1_000 * TOKEN, "the block went in with it");
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 0);
    let mallory = world.wallet(41, 0, 0);
    assert!(world.env.send(delegate(&mallory.pubkey(), &e, NOBODY), &[&mallory]).is_err(), "a delegated eata is not delegated again");
}

/// What a stranger may do to another owner's eata, in the deployed
/// program: open it, and hand it to the delegation program for any
/// validator, balance and all. (Its deposit does check the vault's token
/// account.) `withdraw_listing` relies on this when it pays a winner later
/// (`a_reopened_eata_holds_up_no_winner` in `runtime_sealed.rs`).
#[test]
fn a_stranger_may_open_and_delegate_anyones_eata() {
    let Some(mut world) = world() else { return };
    let alice = world.wallet(40, 100 * TOKEN, 0);
    let mallory = world.wallet(41, 5 * TOKEN, 0);
    let (a, m) = (alice.pubkey(), mallory.pubkey());
    let e = eata(&a, &MINT);
    let open = |payer: &Address| espl(vec![spl::EphemeralSplDiscriminator::InitializeEphemeralAta as u8], vec![w(e), ws(*payer), r(a), r(MINT), r(SYSTEM)]);
    world.env.send(open(&m), &[&mallory]).expect("a stranger opens alice's eata");
    world.env.send(open(&a), &[&alice]).expect("opening it again is not refused");
    let source = world.env.ata(&a, &MINT);
    let deposit = |to: Address| {
        let mut data = vec![spl::EphemeralSplDiscriminator::DepositSplTokens as u8];
        data.extend_from_slice(&(10 * TOKEN).to_le_bytes());
        espl(data, vec![w(e), r(gv(&MINT)), r(MINT), w(source), w(to), rs(a), r(TOKENS)])
    };
    let wrong = deposit(world.env.ata(&m, &MINT));
    assert!(world.env.send(wrong, &[&alice]).is_err(), "a deposit into another token account than the vault's");
    let right = deposit(world.env.ata(&gv(&MINT), &MINT));
    world.env.send(right, &[&alice]).expect("alice's deposit");
    world.env.send(delegate(&m, &e, NOBODY), &[&mallory]).expect("a stranger delegates alice's eata to a validator nobody runs");
    assert!(world.env.is_delegated(&e));
}

/// Between `list_block` and `delegate_listing` the custodians' eatas are on
/// Solana, empty, and anyone may delegate one to a validator nobody runs
/// (above). Until this round the block was in the eata by then, and the
/// stranger locked it, the listing and with them the owner's whole mandate
/// for good (this test was ignored and failed). Now the block is still in
/// the mandate's vault: `delegate_listing` is refused, the listing clears
/// unsold on Solana, `withdraw_listing` leaves the stranger's eata alone
/// (it holds nothing of the listing's) and the owner closes the mandate
/// with every token.
#[test]
fn a_stranger_cannot_lock_a_private_listing() {
    let Some(mut world) = world() else { return };
    let (owner, m, l) = listed(&mut world);
    let mallory = world.wallet(41, 0, 0);
    world
        .env
        .send(delegate(&mallory.pubkey(), &eata(&custodian(&l), &MINT), NOBODY), &[&mallory])
        .expect("the stranger's delegation");
    let agent = world.agent.insecure_clone();
    let refused = world.env.send(delegate_ix(&world, &m, &l), &[&agent]).expect_err("delegate_listing over the stranger's delegation");
    println!("delegate_listing refused: {}", refused.lines().next().unwrap_or_default());
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 1_000 * TOKEN, "the block never left the vault");
    // The auction cannot go ahead; the block must still come home.
    world.env.set_time(world.listing_state(&l).deadline);
    world.clear(&m, &l).expect("clear, unsold, on mainnet");
    let (seller, keeper) = (custodian(&l), custodian(&book(&l)));
    let settle = vec![
        r(config()),
        w(payer_pda()),
        r(m),
        w(l),
        w(book(&l)),
        w(world.env.ata(&seller, &MINT)),
        w(world.env.ata(&seller, &USDC)),
        w(world.env.ata(&keeper, &USDC)),
        r(SYSTEM),
        r(SYSTEM),
        r(TOKENS),
        r(seller),
        r(keeper),
        // The sealed bids: none, the auction never opened (not read when unsold).
        r(SYSTEM),
    ];
    world.env.send_payer(world.env.ix(vec![SETTLE], settle)).expect("settle, unsold, on mainnet");
    let (vt, vu) = (gv(&MINT), gv(&USDC));
    let withdraw = vec![
        w(m),
        w(l),
        w(vault(&m, &MINT)),
        w(vault(&m, &USDC)),
        w(world.env.ata(&seller, &MINT)),
        w(world.env.ata(&seller, &USDC)),
        w(world.agent.pubkey()),
        r(TOKENS),
        r(seller),
        r(ESPL),
        r(MINT),
        r(USDC),
        w(eata(&seller, &MINT)),
        r(vt),
        w(world.env.ata(&vt, &MINT)),
        w(eata(&seller, &USDC)),
        r(vu),
        w(world.env.ata(&vu, &USDC)),
    ];
    world.env.send_payer(world.env.ix(vec![WITHDRAW_LISTING], withdraw)).expect("the block comes home");
    world.close(&owner, &m).expect("the owner closes the mandate");
    assert_eq!(world.tokens(&owner.pubkey()), 1_000 * TOKEN);
}
