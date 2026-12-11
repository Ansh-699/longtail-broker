#![cfg(all(feature = "runtime-tests", feature = "per"))]
//! The private path against the ephemeral token program MagicBlock ships,
//! not a recorder: its binary from the validator package
//! (`@magicblock-labs/ephemeral-validator` 2.0.3, `bin/local-dumps`), run in
//! LiteSVM with the real delegation program, on its mainnet side. Skipped
//! when the binary is not found (set `ESPL_SO`); `REQUIRE_REAL_DLP=1` makes
//! a missing binary a failure.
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

fn espl_so() -> Option<std::path::PathBuf> {
    let dumps = "lib/node_modules/@magicblock-labs/ephemeral-validator/bin/local-dumps/SPLxh1LVZzEkX99H6rqYizhytLWPZVV296zyYDPagv2.so";
    std::env::var_os("ESPL_SO")
        .map(Into::into)
        .or_else(|| std::env::var_os("HOME").map(|home| std::path::Path::new(&home).join(".npm-global").join(dumps)))
        .filter(|path: &std::path::PathBuf| path.exists())
}

/// Rollup mode on the `per` build with the real delegation and ephemeral
/// token programs, and the token program's vault for both mints.
fn world() -> Option<World> {
    let mut world = World::new();
    let required = std::env::var_os("REQUIRE_REAL_DLP").is_some();
    let Some(so) = espl_so() else {
        assert!(!required, "REQUIRE_REAL_DLP is set and the ephemeral token program's binary was not found: set ESPL_SO");
        eprintln!("skipped: no ephemeral token program binary (set ESPL_SO)");
        return None;
    };
    if !world.env.load_delegation_program() {
        eprintln!("skipped: no delegation program binary");
        return None;
    }
    world.env.add_program(ESPL, so);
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
fn custodian(of: &Address) -> Address {
    Address::find_program_address(&[CUSTODY_SEED, of.as_ref()], &ID).0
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

/// `list_block` of the whole 1,000 in ephemeral custody, the deposit made
/// by the real program.
fn listed(world: &mut World) -> (Keypair, Address, Address) {
    let (owner, m) = world.owner_with_mandate(11, Terms::default());
    let l = listing(&m, 0);
    let (seller, keeper) = (custodian(&l), custodian(&book(&l)));
    let deadline = world.now() + 5 * MINUTE;
    let mut data = vec![LIST_BLOCK];
    data.extend_from_slice(&(1_000 * TOKEN).to_le_bytes());
    data.extend_from_slice(&deadline.to_le_bytes());
    data.extend_from_slice(&world.bid_lock.to_le_bytes());
    let token_vault = gv(&MINT);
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
        r(token_vault),
        w(world.env.ata(&token_vault, &MINT)),
    ];
    let agent = world.agent.insecure_clone();
    world.env.send(world.env.ix(data, accounts), &[&agent]).expect("list_block");
    (owner, m, l)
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

/// Known, not fixed: right after `list_block` the whole block sits in the
/// listing custodian's eata on mainnet, and anyone may delegate that eata to
/// a validator nobody runs (above). `delegate_listing` then fails, and
/// `withdraw_listing` can never read the eata back, so the listing stays out
/// and `close_mandate` is refused (`ListingLive`): the owner's tokens are
/// locked for good. The same holds between `settle`'s undelegation of the
/// custodian's eatas and `withdraw_listing`. Nothing in this program can
/// undelegate an eata delegated to another validator; the ephemeral token
/// program would have to take its owner's signature to delegate.
#[test]
#[ignore = "known: a stranger can lock a private listing through the ephemeral token program"]
fn a_stranger_cannot_lock_a_private_listing() {
    let Some(mut world) = world() else { return };
    let (owner, m, l) = listed(&mut world);
    let mallory = world.wallet(41, 0, 0);
    world
        .env
        .send(delegate(&mallory.pubkey(), &eata(&custodian(&l), &MINT), NOBODY), &[&mallory])
        .expect("the stranger's delegation");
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
