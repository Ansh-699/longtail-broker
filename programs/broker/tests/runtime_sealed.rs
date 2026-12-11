#![cfg(all(feature = "runtime-tests", feature = "per"))]
//! The private-rollup build (`per`) in rollup mode: `sealed.rs` executed in
//! LiteSVM for the first time. Run against the `per` build:
//!
//! ```text
//! cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint,per --sbf-out-dir target/deploy-per
//! cp target/deploy/mock_swap.so target/deploy-per/
//! SBF_OUT_DIR=$PWD/target/deploy-per cargo test -p broker --features runtime-tests,per --test runtime_sealed
//! ```
//!
//! The permission program, Hydra and the ephemeral SPL token program are
//! not at hand, so a recorder stands at each address. A recorder accepts
//! every call and moves nothing, so these tests show what leaves this
//! program (each call's bytes, accounts, signers and writable flags,
//! compared with the official crate's encoding where it has one) and that
//! the program's own checks refuse what they should. Where the ephemeral
//! token program would move tokens, the test writes the balances itself and
//! says so. What the real programs do with these calls is shown nowhere
//! yet: `scripts/local-e2e.mjs` is written for that and has not run.
//!
//! The delegation program is the mock (its test-only instruction makes the
//! undelegate callback), except in the one test that delegates against the
//! real binary.

mod common;
use common::*;
use rollup_kit::magicblock::DELEGATION_PROGRAM_ID;
use rollup_kit::per::{acl, crank, sdk, spl};
use rollup_kit_test::magic::args::{CommitAndUndelegateArgs, CommitTypeArgs, MagicIntentBundleArgs, UndelegateTypeArgs};

const BLOCK: u64 = 400 * TOKEN;
/// What every bid on a private listing locks: the whole block at 1.60.
const LOCK: u64 = 640 * USD;
const ESPL: Address = spl::ESPL_TOKEN_PROGRAM_ID;
const HYDRA: Address = crank::HYDRA_EPHEMERAL_PROGRAM_ID;
const PERMISSION: Address = acl::PERMISSION_PROGRAM_ID;
/// `SysvarC1ock11111111111111111111111111111111`.
const CLOCK: Address = Address::new_from_array([
    6, 167, 213, 23, 24, 199, 116, 201, 40, 86, 99, 152, 105, 29, 94, 182, 139, 94, 184, 163, 155,
    75, 109, 92, 115, 85, 91, 33, 0, 0, 0, 0,
]);

fn eata(user: &Address, mint: &Address) -> Address {
    spl::EphemeralAta::find_pda(user, mint).0
}
fn global_vault(mint: &Address) -> Address {
    spl::GlobalVault::find_pda(mint).0
}
fn permission_of(account: &Address) -> Address {
    acl::permission_pda_from_permissioned_account(account)
}
/// The custodian of a listing or a book: `["custody", of, nonce]`, at the
/// nonce the helpers list with.
fn custodian(of: &Address) -> Address {
    Address::find_program_address(&[CUSTODY_SEED, of.as_ref(), &LIST_NONCE], &ID).0
}
/// The auction nonce the tests open with.
const OPEN_NONCE: [u8; 8] = [5; 8];
/// The clearing crank of `listing` at `nonce`: `crank::nonce_seed` of the
/// listing's address under the payer.
fn crank_at(listing: &Address, nonce: &[u8; 8]) -> Address {
    crank::crank_address(&payer_pda(), &crank::nonce_seed(listing.to_bytes(), nonce))
}
fn crank_of(listing: &Address) -> Address {
    crank_at(listing, &OPEN_NONCE)
}

fn seen(call: &MagicCall) -> Vec<(Address, bool, bool)> {
    call.accounts
        .iter()
        .map(|a| (a.address, a.is_signer, a.is_writable))
        .collect()
}

/// The world in rollup mode on the `per` build: the payer delegated and
/// shown as the rollup shows it, a reference board with a fresh quote, a
/// recorder at every MagicBlock program the private path calls.
fn private_world(real_dlp: bool) -> Option<World> {
    let mut world = World::new();
    if real_dlp {
        if !world.env.load_delegation_program() {
            eprintln!("skipped: no delegation program binary (set DLP_SO, see rollup-kit README)");
            return None;
        }
    } else {
        world.env.load_mock_delegation_program();
    }
    world.env.load_mock_magic_program();
    for program in [ESPL, PERMISSION, HYDRA] {
        world.env.load_recorder(program);
    }
    world.init(VALIDATOR, bid_mode::DIRECT, 0).expect("init_config in rollup mode");
    world.bid_lock = LOCK;
    world.env.enter_rollup(&[payer_pda()]);
    world.init_ref().expect("init_ref");
    world.post(Quote::new());
    Some(world)
}

/// The listing's token accounts in ephemeral custody: the associated token
/// accounts of the listing's custodian (`seller`: block, proceeds) and of
/// the book's (`keeper`: escrow).
struct Custody {
    listing: Address,
    book: Address,
    seller: Address,
    keeper: Address,
    block_t: Address,
    proceeds: Address,
    escrow: Address,
}

fn custody(world: &World, mandate: &Address, n: u32) -> Custody {
    let l = listing(mandate, n);
    let bk = book(&l);
    let (seller, keeper) = (custodian(&l), custodian(&bk));
    Custody {
        listing: l,
        book: bk,
        seller,
        keeper,
        block_t: world.env.ata(&seller, &MINT),
        proceeds: world.env.ata(&seller, &USDC),
        escrow: world.env.ata(&keeper, &USDC),
    }
}

fn list_ix(world: &World, mandate: &Address, block: u64, deadline: i64) -> Instruction {
    let c = custody(world, mandate, world.mandate_state(mandate).listings);
    let mut data = vec![LIST_BLOCK];
    data.extend_from_slice(&block.to_le_bytes());
    data.extend_from_slice(&deadline.to_le_bytes());
    data.extend_from_slice(&world.bid_lock.to_le_bytes());
    data.extend_from_slice(&LIST_NONCE);
    let accounts = vec![
        ws(world.agent.pubkey()),
        r(config()),
        w(*mandate),
        w(c.listing),
        w(c.book),
        w(vault(mandate, &MINT)),
        w(c.block_t),
        w(c.proceeds),
        w(c.escrow),
        r(MINT),
        r(USDC),
        r(TOKEN_PROGRAM),
        r(SYSTEM),
        // Ephemeral custody.
        r(c.seller),
        r(c.keeper),
        r(ESPL),
        r(ATA_PROGRAM),
        w(eata(&c.seller, &MINT)),
        w(eata(&c.seller, &USDC)),
        w(eata(&c.keeper, &USDC)),
    ];
    world.env.ix(data, accounts)
}

/// What the ephemeral token program's delegation needs for one `eata`.
fn eata_delegation(e: &Address) -> [AccountMeta; 4] {
    let dlp = |tag: &[u8]| Address::find_program_address(&[tag, e.as_ref()], &DELEGATION_PROGRAM_ID).0;
    [
        w(*e),
        w(Address::find_program_address(&[b"buffer", e.as_ref()], &ESPL).0),
        w(dlp(b"delegation")),
        w(dlp(b"delegation-metadata")),
    ]
}

fn delegate_ix(world: &World, mandate: &Address, c: &Custody) -> Instruction {
    let mut accounts = vec![
        ws(world.agent.pubkey()),
        r(config()),
        r(*mandate),
        w(c.listing),
        w(c.book),
        r(SYSTEM),
        r(ESPL),
        // The deposit: the mandate's vault, the token, the ephemeral token
        // program's vault for it and that vault's token account.
        w(vault(mandate, &MINT)),
        r(MINT),
        r(global_vault(&MINT)),
        w(world.env.ata(&global_vault(&MINT), &MINT)),
        r(TOKEN_PROGRAM),
    ];
    for e in [eata(&c.seller, &MINT), eata(&c.seller, &USDC), eata(&c.keeper, &USDC)] {
        accounts.extend(eata_delegation(&e));
    }
    accounts.extend(world.env.delegation_tail(&c.listing));
    accounts.extend(world.env.delegation_tail(&c.book));
    world.env.ix(vec![DELEGATE_LISTING], accounts)
}

fn open_ix(world: &World, mandate: &Address, c: &Custody, with_crank: bool) -> Instruction {
    open_ix_at(world, mandate, c, with_crank, OPEN_NONCE)
}

/// The sealed bids `open_auction` makes at `nonce`, staged for the mock
/// Magic program to hand over.
fn stage_bids(world: &mut World, c: &Custody, nonce: &[u8; 8]) {
    world.env.stage_ephemeral(bids_at(&c.book, nonce), size_of::<Bids>());
}

/// The listing's sealed bids at the book's nonce (zeros before the auction opened).
fn bids_of(world: &World, c: &Custody) -> Address {
    bids_at(&c.book, &world.book_state(&c.listing).nonce)
}

fn open_ix_at(world: &World, mandate: &Address, c: &Custody, with_crank: bool, nonce: [u8; 8]) -> Instruction {
    let bids = bids_at(&c.book, &nonce);
    let mut accounts = vec![
        rs(world.agent.pubkey()),
        r(config()),
        r(*mandate),
        r(c.listing),
        w(c.book),
        r(ref_board()),
        w(payer_pda()),
        w(bids),
        w(permission_of(&bids)),
        w(MAGIC_VAULT),
        r(MAGIC_PROGRAM),
        r(PERMISSION),
    ];
    if with_crank {
        accounts.extend([w(crank_at(&c.listing, &nonce)), r(HYDRA)]);
    }
    let mut data = vec![OPEN_AUCTION, 0];
    data.extend_from_slice(&nonce);
    world.env.ix(data, accounts)
}

fn bid_ix(world: &World, bidder: &Address, c: &Custody, px: u64, qty: u64) -> Instruction {
    let mut data = vec![PLACE_BID];
    data.extend_from_slice(&px.to_le_bytes());
    data.extend_from_slice(&qty.to_le_bytes());
    let accounts = vec![
        rs(*bidder),
        r(config()),
        r(c.listing),
        w(c.book),
        w(world.env.ata(bidder, &USDC)),
        w(c.escrow),
        r(TOKEN_PROGRAM),
        w(bids_of(world, c)),
    ];
    world.env.ix(data, accounts)
}

fn settle_ix(world: &World, mandate: &Address, c: &Custody, winner: &Address) -> Instruction {
    let mut accounts = vec![
        r(config()),
        w(payer_pda()),
        r(*mandate),
        w(c.listing),
        w(c.book),
        w(c.block_t),
        w(c.proceeds),
        w(c.escrow),
        // Named and checked, never written: the winner is paid on mainnet.
        r(world.env.ata(winner, &MINT)),
        r(world.env.ata(winner, &USDC)),
        r(TOKEN_PROGRAM),
        r(c.seller),
        r(c.keeper),
        w(bids_of(world, c)),
        r(ESPL),
        r(eata(&c.seller, &MINT)),
        r(eata(&c.seller, &USDC)),
    ];
    accounts.extend(commit_tail(&VALIDATOR));
    world.env.ix(vec![SETTLE], accounts)
}

fn refund_ix(world: &World, c: &Custody, bidder: &Address) -> Instruction {
    let mut data = vec![CLAIM_REFUND];
    data.extend_from_slice(bidder.as_ref());
    let accounts = vec![
        w(c.book),
        w(c.escrow),
        w(world.env.ata(bidder, &USDC)),
        r(TOKEN_PROGRAM),
        r(c.keeper),
        w(bids_of(world, c)),
    ];
    world.env.ix(data, accounts)
}

fn withdraw_ix(world: &World, mandate: &Address, c: &Custody) -> Instruction {
    let winner = Address::new_from_array(world.listing_state(&c.listing).winner);
    let (gv_t, gv_usdc) = (global_vault(&MINT), global_vault(&USDC));
    let accounts = vec![
        w(*mandate),
        w(c.listing),
        w(vault(mandate, &MINT)),
        w(vault(mandate, &USDC)),
        w(c.block_t),
        w(c.proceeds),
        w(world.agent.pubkey()),
        r(TOKEN_PROGRAM),
        r(c.seller),
        r(ESPL),
        r(MINT),
        r(USDC),
        w(eata(&c.seller, &MINT)),
        r(gv_t),
        w(world.env.ata(&gv_t, &MINT)),
        w(eata(&c.seller, &USDC)),
        r(gv_usdc),
        w(world.env.ata(&gv_usdc, &USDC)),
        w(world.env.ata(&winner, &MINT)),
        w(world.env.ata(&winner, &USDC)),
    ];
    world.env.ix(vec![WITHDRAW_LISTING], accounts)
}

fn close_book_ix(world: &World, mandate: &Address, c: &Custody, in_rollup: bool) -> Instruction {
    // In the rollup the sink and the agent are not used and go read-only:
    // the local rollup refused a writable sink it does not hold.
    let mainnet: fn(Address) -> AccountMeta = if in_rollup { r } else { w };
    let mut accounts = vec![
        r(config()),
        w(payer_pda()),
        r(*mandate),
        r(c.listing),
        w(c.book),
        w(c.escrow),
        mainnet(vault(mandate, &USDC)),
        mainnet(world.agent.pubkey()),
        r(TOKEN_PROGRAM),
        r(c.keeper),
    ];
    if in_rollup {
        accounts.extend([r(ESPL), r(eata(&c.keeper, &USDC))]);
        accounts.extend(commit_tail(&VALIDATOR));
    } else {
        let gv = global_vault(&USDC);
        accounts.extend([r(ESPL), r(USDC), w(eata(&c.keeper, &USDC)), r(gv), w(world.env.ata(&gv, &USDC))]);
    }
    world.env.ix(vec![CLOSE_BOOK], accounts)
}

/// `settle`'s release form: the settle accounts, all read-only but the
/// token accounts `mask` sends back again (1: the block's, 2: the
/// proceeds').
fn release_listing_ix(world: &World, mandate: &Address, c: &Custody, mask: u8) -> Instruction {
    let mut ix = settle_ix(world, mandate, c, &SYSTEM);
    for (index, meta) in ix.accounts.iter_mut().enumerate() {
        let sent = (index == 5 && mask & 1 != 0) || (index == 6 && mask & 2 != 0) || index >= 17;
        meta.is_writable = meta.is_writable && sent;
    }
    ix.data = vec![SETTLE, broker::auction::RELEASE, mask];
    ix
}

/// `close_book`'s call in the rollup with a data byte: its retry form
/// (`RETRY`) or its release form (`RELEASE`, all read-only but the escrow).
fn close_book_again_ix(world: &World, mandate: &Address, c: &Custody, flag: u8) -> Instruction {
    let mut ix = close_book_ix(world, mandate, c, true);
    if flag == broker::auction::RELEASE {
        for (index, meta) in ix.accounts.iter_mut().enumerate() {
            meta.is_writable = meta.is_writable && (index == 5 || index >= 12);
        }
    }
    ix.data = vec![CLOSE_BOOK, flag];
    ix
}

/// Rewrites a token account's balance: what the ephemeral token program
/// would have moved, done by hand because a recorder stands in for it.
fn set_balance(world: &mut World, account: &Address, amount: u64) {
    let mut data = world.env.data(account);
    data[64..72].copy_from_slice(&amount.to_le_bytes());
    world.env.set_data(*account, data);
}

/// An ephemeral token account as the deployed ephemeral token program keeps
/// it on mainnet (80 bytes, read on the local rollup): `owner [32], mint
/// [32], amount u64`, its bump, seven zero bytes.
fn install_eata(world: &mut World, user: &Address, mint: &Address, amount: u64) {
    let mut data = user.to_bytes().to_vec();
    data.extend_from_slice(mint.as_ref());
    data.extend_from_slice(&amount.to_le_bytes());
    data.push(spl::EphemeralAta::find_pda(user, mint).1);
    data.extend_from_slice(&[0; 7]);
    world.env.install(eata(user, mint), data, ESPL);
}

/// What the ephemeral token program's close does, done by hand: a recorder
/// stands in for it.
fn remove(world: &mut World, address: &Address) {
    world.env.svm.set_account(*address, Default::default()).unwrap();
}

const CLOSE: u8 = spl::EphemeralSplDiscriminator::CloseEphemeralAta as u8;

/// `CloseEphemeralAta` as the program sends it to the deployed token
/// program: the eata's owner signs, the rent goes to the recipient.
fn closing(owner: Address, e: Address, recipient: Address) -> Vec<(Address, bool, bool)> {
    vec![(owner, true, false), (e, false, true), (recipient, false, true)]
}

fn send_agent(world: &mut World, ix: Instruction) -> Sent {
    let agent = world.agent.insecure_clone();
    world.env.send(ix, &[&agent])
}

fn clock_slot(world: &World) -> u64 {
    u64::from_le_bytes(world.env.data(&CLOCK)[..8].try_into().unwrap())
}

/// A mandate of 1,000 tokens with a block of 400 listed in ephemeral
/// custody for five minutes: the block is still in the vault.
fn listed(world: &mut World) -> (Keypair, Address, Custody) {
    let (owner, m) = world.owner_with_mandate(11, Terms::default());
    let c = custody(world, &m, 0);
    let deadline = world.now() + 5 * MINUTE;
    let ix = list_ix(world, &m, BLOCK, deadline);
    send_agent(world, ix).expect("list_block in ephemeral custody");
    (owner, m, c)
}

/// The same, delegated and shown as the rollup shows it, with a fresh quote.
/// The test plays the ephemeral token program's deposit: 400 leave the
/// vault and the rollup shows them in the block's token account.
fn delegated(world: &mut World) -> (Keypair, Address, Custody) {
    let (owner, m, c) = listed(world);
    let ix = delegate_ix(world, &m, &c);
    send_agent(world, ix).expect("delegate_listing in ephemeral custody");
    set_balance(world, &vault(&m, &MINT), 1_000 * TOKEN - BLOCK);
    set_balance(world, &c.block_t, BLOCK);
    world.env.enter_rollup(&[c.listing, c.book]);
    stage_bids(world, &c, &OPEN_NONCE);
    world.post(Quote::new());
    (owner, m, c)
}

#[test]
fn listing_opens_three_associated_accounts_and_their_eatas_and_leaves_the_block() {
    let mut world = private_world(false).unwrap();
    let (_owner, m) = world.owner_with_mandate(11, Terms::default());
    let c = custody(&world, &m, 0);
    let deadline = world.now() + 5 * MINUTE;

    // The SPL custody accounts (this program's PDAs) are not what a private
    // listing takes: it wants the canonical associated accounts and the
    // ephemeral token program's accounts after them.
    let agent = world.agent.insecure_clone();
    assert_err(world.list_as(&agent, &m, BLOCK, deadline), ProgramError::NotEnoughAccountKeys);
    let good = list_ix(&world, &m, BLOCK, deadline);
    for (index, wrong, error) in [
        // block_t, proceeds and escrow must be the canonical accounts.
        (6, w(block_t(&c.listing)), KitError::InvalidAccount),
        (7, w(c.escrow), KitError::InvalidAccount),
        (8, w(c.proceeds), KitError::InvalidAccount),
        // Not the custodians: the listing and the book themselves.
        (13, r(c.listing), KitError::InvalidAccount),
        (14, r(c.book), KitError::InvalidAccount),
        // Not the ephemeral token program, not the associated token program.
        (15, r(SWAP), KitError::InvalidAccount),
        (16, r(TOKEN_PROGRAM), KitError::InvalidAccount),
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(send_agent(&mut world, bad), error);
    }
    let mut short = good.clone();
    short.accounts.truncate(19);
    assert_err(send_agent(&mut world, short), ProgramError::NotEnoughAccountKeys);
    assert!(!world.env.exists(&c.listing), "nothing was created by a refused listing");

    let meta = send_agent(&mut world, good).expect("list_block");
    let state = world.listing_state(&c.listing);
    assert_eq!((state.custody, state.block_qty), (custody_kind::EPHEMERAL, BLOCK));
    assert_eq!(state.block_t, c.block_t.to_bytes());
    assert_eq!(state.proceeds_account, c.proceeds.to_bytes());
    assert_eq!(world.book_state(&c.listing).escrow, c.escrow.to_bytes());
    // The associated token program really ran: three token accounts, each
    // owned by the right custodian.
    for (account, authority) in [(c.block_t, c.seller), (c.proceeds, c.seller), (c.escrow, c.keeper)] {
        assert_eq!(world.env.owner(&account), Some(TOKEN_PROGRAM));
        assert_eq!(world.token_authority(&account), authority);
    }

    let calls = recorded_calls(&meta, &ESPL);
    assert_eq!(calls.len(), 3, "three InitializeEphemeralAta, no deposit: the block waits for the delegation");
    let agent = world.agent.pubkey();
    for (call, (user, mint)) in calls.iter().zip([(c.seller, MINT), (c.seller, USDC), (c.keeper, USDC)]) {
        assert_eq!(call.data, [spl::EphemeralSplDiscriminator::InitializeEphemeralAta as u8]);
        assert_eq!(
            seen(call),
            [
                (eata(&user, &mint), false, true),
                (agent, true, true),
                (user, false, false),
                (mint, false, false),
                (SYSTEM, false, false),
            ]
        );
    }
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 1_000 * TOKEN, "the block is still in the vault");
}

fn delegation_hands_over_the_listing_book_and_token_accounts(real_dlp: bool) {
    let Some(mut world) = private_world(real_dlp) else { return };
    let (_owner, m, c) = listed(&mut world);
    let good = delegate_ix(&world, &m, &c);

    // The ephemeral token program, the mandate's vault, its token, the token
    // program, and the block's eata for the deposit.
    for (index, wrong) in [(6, r(SWAP)), (7, w(world.env.ata(&world.agent.pubkey(), &MINT))), (8, r(USDC)), (11, r(SWAP)), (12, w(eata(&c.seller, &USDC)))] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(send_agent(&mut world, bad), KitError::InvalidAccount);
    }
    let mut short = good.clone();
    short.accounts.truncate(12 + 12 + 5);
    assert_err(send_agent(&mut world, short), ProgramError::NotEnoughAccountKeys);
    assert_eq!(world.env.owner(&c.listing), Some(ID), "a refused delegation changes nothing");

    let meta = send_agent(&mut world, good).expect("delegate_listing");
    assert!(world.env.is_delegated(&c.listing) && world.env.is_delegated(&c.book));
    let state = world.listing_state(&c.listing);
    assert_eq!((state.delegated, world.book_state(&c.listing).delegated), (1, 1));

    let calls = recorded_calls(&meta, &ESPL);
    assert_eq!(calls.len(), 4, "the deposit, then one DelegateEphemeralAta per token account");
    // The block goes into the listing custodian's eata in the instruction
    // that delegates it: no transaction leaves it undelegated with a balance.
    let mut deposit = vec![spl::EphemeralSplDiscriminator::DepositSplTokens as u8];
    deposit.extend_from_slice(&BLOCK.to_le_bytes());
    assert_eq!(calls[0].data, deposit);
    let gv = global_vault(&MINT);
    assert_eq!(
        seen(&calls[0]),
        [
            (eata(&c.seller, &MINT), false, true),
            (gv, false, false),
            (MINT, false, false),
            (vault(&m, &MINT), false, true),
            (world.env.ata(&gv, &MINT), false, true),
            // The mandate signs for its vault with its seeds.
            (m, true, false),
            (TOKEN_PROGRAM, false, false),
        ]
    );
    let mut data = vec![spl::EphemeralSplDiscriminator::DelegateEphemeralAta as u8];
    data.extend_from_slice(&VALIDATOR);
    for (call, e) in calls[1..].iter().zip([eata(&c.seller, &MINT), eata(&c.seller, &USDC), eata(&c.keeper, &USDC)]) {
        assert_eq!(call.data, data, "to the program's validator");
        let [_, buffer, record, metadata] = eata_delegation(&e).map(|meta| meta.pubkey);
        assert_eq!(
            seen(call),
            [
                // Writable: the deployed program pays the delegation
                // record's rent from it (the official builder's read-only
                // payer failed on the local rollup).
                (world.agent.pubkey(), true, true),
                (e, false, true),
                (ESPL, false, false),
                (buffer, false, true),
                (record, false, true),
                (metadata, false, true),
                (DELEGATION_PROGRAM_ID, false, false),
                (SYSTEM, false, false),
            ]
        );
    }
}

#[test]
fn delegation_hands_over_the_listing_book_and_token_accounts_with_the_real_delegation_program() {
    delegation_hands_over_the_listing_book_and_token_accounts(true);
}

#[test]
fn delegation_hands_over_the_listing_book_and_token_accounts_with_the_mock() {
    delegation_hands_over_the_listing_book_and_token_accounts(false);
}

#[test]
fn opening_makes_and_seals_the_bids_and_schedules_the_clearing_crank() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let good = open_ix(&world, &m, &c, true);
    let bids = bids_at(&c.book, &OPEN_NONCE);

    // Every account the bids, their seal and the crank need is checked, and
    // a refusal leaves the book as it was: not sealed, no nonce.
    for (index, wrong, error) in [
        (7, w(bids_at(&c.book, &[6; 8])), ProgramError::from(KitError::InvalidAccount)),
        (8, w(permission_of(&c.book)), KitError::InvalidAccount.into()),
        (9, w(config()), KitError::MagicBlockInvalidAccount.into()),
        (10, r(SYSTEM), KitError::MagicBlockInvalidAccount.into()),
        (11, r(SWAP), KitError::MagicBlockInvalidAccount.into()),
        (12, w(crank::crank_address(&payer_pda(), &[9; 32])), KitError::MagicBlockInvalidAccount.into()),
        (13, r(SWAP), KitError::MagicBlockInvalidAccount.into()),
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(send_agent(&mut world, bad), error);
    }
    // Bids at another nonce than the one sent, with their own permission.
    let elsewhere = bids_at(&c.book, &[6; 8]);
    stage_bids(&mut world, &c, &[6; 8]);
    let mut bad = good.clone();
    bad.accounts[7] = w(elsewhere);
    bad.accounts[8] = w(permission_of(&elsewhere));
    assert_err(send_agent(&mut world, bad), KitError::InvalidAccount);
    let mut lone = good.clone();
    lone.accounts.truncate(13);
    assert_err(send_agent(&mut world, lone), ProgramError::NotEnoughAccountKeys);
    let mut bare = good.clone();
    bare.accounts.truncate(6);
    assert_err(send_agent(&mut world, bare), ProgramError::NotEnoughAccountKeys);
    let book_state = world.book_state(&c.listing);
    assert_eq!((book_state.sealed, book_state.reserve_px, book_state.nonce), (0, 0, [0; 8]));

    let slot = clock_slot(&world);
    let wait = (world.listing_state(&c.listing).reveal_until - world.now()) as u64;
    let meta = send_agent(&mut world, good).expect("open_auction");
    let book_state = world.book_state(&c.listing);
    assert_eq!((book_state.sealed, book_state.nonce), (1, OPEN_NONCE), "the book keeps the auction's nonce");
    // The reserve is in the sealed bids, not in the book, which nothing seals now.
    assert_eq!(book_state.reserve_px, 0);
    let state = world.env.get::<Bids>(&bids);
    assert_eq!((world.env.owner(&bids), state.book), (Some(ID), c.book.to_bytes()));
    // max(0.80, dump price of 400 into 10,000 / 10,000 at 0.30%) = 0.958653.
    assert_eq!(state.reserve_px, 958_653);

    // The bids: an ephemeral account the payer sponsors, both signing.
    let made = magic_calls(&meta);
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].instruction(), MagicBlockInstruction::CreateEphemeralAccount { data_len: size_of::<Bids>() as u32 });
    assert_eq!(seen(&made[0]), [(payer_pda(), true, true), (bids, true, true), (MAGIC_VAULT, false, true)]);

    // The seal: a private permission with no members on the bids, the payer
    // paying and the bids signing with their seeds.
    let sealed = recorded_calls(&meta, &PERMISSION);
    assert_eq!(sealed.len(), 1);
    let mut expected = sdk::acl::CREATE_EPHEMERAL_PERMISSION_DISCRIMINATOR.to_le_bytes().to_vec();
    let mut args = [0u8; 64];
    let len = acl::EphemeralMembersArgs { is_private: true, members: &[] }
        .to_bytes(&mut args)
        .unwrap();
    expected.extend_from_slice(&args[..len]);
    assert_eq!(sealed[0].data, expected);
    assert_eq!(
        seen(&sealed[0]),
        [
            (payer_pda(), true, true),
            (bids, true, false),
            (permission_of(&bids), false, true),
            (MAGIC_VAULT, false, true),
            (MAGIC_PROGRAM, false, false),
        ]
    );

    // The crank: the quiet `clear` over the mandate, the listing, the book
    // and its bids, five tries two seconds apart from one second after the
    // deadline, no signer.
    let cranks = recorded_calls(&meta, &HYDRA);
    assert_eq!(cranks.len(), 1);
    let metas = [
        crank::SchedMeta::readonly(m.to_bytes()),
        crank::SchedMeta::writable(c.listing.to_bytes()),
        crank::SchedMeta::writable(c.book.to_bytes()),
        crank::SchedMeta::writable(bids.to_bytes()),
    ];
    let args = crank::CreateArgs {
        seed: crank::nonce_seed(c.listing.to_bytes(), &OPEN_NONCE),
        authority: [0; 32],
        start_slot: slot + (wait + 1) * broker::sealed::SLOTS_PER_SECOND,
        interval_slots: broker::sealed::CLEAR_RETRY_SLOTS,
        remaining: broker::sealed::CLEAR_ATTEMPTS,
        priority_tip: 0,
        cu_limit: 0,
        scheduled: &[crank::ScheduledIx {
            program_id: ID.to_bytes(),
            metas: &metas,
            data: &[CLEAR, broker::auction::QUIET],
        }],
    };
    let mut expected = [0u8; crank::SCHEDULE_DATA_MAX];
    let len = args.write_to(&mut expected);
    assert_eq!(cranks[0].data, &expected[..len], "the official crate's own Create");
    assert_eq!(
        seen(&cranks[0]),
        [
            (payer_pda(), true, true),
            (crank_of(&c.listing), false, true),
            (MAGIC_VAULT, false, true),
            (MAGIC_PROGRAM, false, false),
        ]
    );

    // Once open, never again, at any nonce.
    for nonce in [OPEN_NONCE, [6; 8]] {
        let again = open_ix_at(&world, &m, &c, true, nonce);
        assert_err(send_agent(&mut world, again), Error::AuctionOpen);
    }
}

/// A private listing's bids are sealed in an ephemeral account at `["bids",
/// book, nonce]`, made and sealed by `open_auction` in one instruction at a
/// nonce the agent picks, so neither their address nor their permission's
/// can be known before the auction opens. The book itself was sealed
/// before (ef7c158): its permission's address follows from the book's,
/// public since `list_block`, and a stranger who funded it on Solana kept
/// the auction from ever opening. Funding that address changes nothing
/// now. A nonce whose bids or permission address was funded (the test plays
/// a stranger who guessed it) is refused with `AddressTaken` and changes
/// nothing, and a fresh nonce opens the auction.
#[test]
fn the_sealed_bids_are_made_at_a_nonce_nobody_can_block() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    world.env.squat(permission_of(&c.book));
    let (bids_taken, seal_taken) = ([1; 8], [2; 8]);
    world.env.squat(bids_at(&c.book, &bids_taken));
    stage_bids(&mut world, &c, &seal_taken);
    world.env.squat(permission_of(&bids_at(&c.book, &seal_taken)));
    for nonce in [bids_taken, seal_taken] {
        let open = open_ix_at(&world, &m, &c, false, nonce);
        assert_err(send_agent(&mut world, open), KitError::AddressTaken);
    }
    let book_state = world.book_state(&c.listing);
    assert_eq!((book_state.sealed, book_state.nonce), (0, [0; 8]), "a refusal changes nothing");
    let open = open_ix(&world, &m, &c, false);
    let meta = send_agent(&mut world, open).expect("a fresh nonce");
    assert_eq!(recorded_calls(&meta, &PERMISSION)[0].accounts[1].address, bids_at(&c.book, &OPEN_NONCE), "the bids are sealed");
    assert_eq!(world.book_state(&c.listing).sealed, 1);
}

/// The clearing crank's seed ends with a nonce the agent picks in
/// `open_auction` and the book keeps, so its address is unknown until the
/// auction opens. With the listing's address alone as its seed (ef7c158) a
/// stranger could fund it on Solana first and the auction could never open.
/// Funding that old address changes nothing now; a nonce whose address was
/// funded (the test plays a stranger who guessed it) is refused with
/// `AddressTaken` and changes nothing, and a fresh nonce opens the auction.
#[test]
fn the_clearing_crank_is_made_at_a_nonce_nobody_can_block() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    world.env.squat(crank::crank_address(&payer_pda(), &c.listing.to_bytes()));
    let taken = [1; 8];
    stage_bids(&mut world, &c, &taken);
    world.env.squat(crank_at(&c.listing, &taken));
    let open = open_ix_at(&world, &m, &c, true, taken);
    assert_err(send_agent(&mut world, open), KitError::AddressTaken);
    let book_state = world.book_state(&c.listing);
    assert_eq!((book_state.sealed, book_state.reserve_px, book_state.nonce), (0, 0, [0; 8]), "a refusal changes nothing");
    let zero = open_ix_at(&world, &m, &c, true, [0; 8]);
    assert_err(send_agent(&mut world, zero), KitError::InvalidValue);
    let open = open_ix(&world, &m, &c, true);
    let meta = send_agent(&mut world, open).expect("a fresh nonce");
    assert_eq!(recorded_calls(&meta, &HYDRA).len(), 1, "the crank is scheduled");
    assert_eq!(world.book_state(&c.listing).nonce, OPEN_NONCE);
}

#[test]
fn opening_without_the_crank_seals_and_leaves_clearing_to_anyone() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let open = open_ix(&world, &m, &c, false);
    let meta = send_agent(&mut world, open).expect("open_auction without a crank");
    assert_eq!(recorded_calls(&meta, &PERMISSION).len(), 1, "sealed");
    assert!(recorded_calls(&meta, &HYDRA).is_empty(), "nothing scheduled");
    assert_eq!(world.book_state(&c.listing).sealed, 1);

    let bob = world.wallet(21, 0, 1_000 * USD);
    world.env.send(bid_ix(&world, &bob.pubkey(), &c, 1_100_000, 300 * TOKEN), &[&bob]).unwrap();
    world.env.set_time(world.listing_state(&c.listing).deadline);
    // Any wallet clears it, with no signer at all in the instruction.
    let stranger = world.env.funded(Keypair::new());
    world.env.send(world.clear_ix(&m, &c.listing), &[&stranger]).expect("clear by a stranger");
    assert_eq!(world.listing_state(&c.listing).status, listing_status::CLEARED);
}

#[test]
fn a_private_book_takes_no_bid_until_it_is_sealed() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let bob = world.wallet(21, 0, 1_000 * USD);
    // Before open_auction: the book is not sealed.
    assert_err(
        world.env.send(bid_ix(&world, &bob.pubkey(), &c, 1_100_000, 300 * TOKEN), &[&bob]),
        Error::NotSealed,
    );
    assert_eq!(world.usdc(&bob.pubkey()), 1_000 * USD, "nothing was locked");

    let open = open_ix(&world, &m, &c, true);
    send_agent(&mut world, open).unwrap();
    // A book with a reserve that is not sealed cannot come out of this
    // program; write one by hand and the bid is still refused.
    let mut data = world.env.data(&c.book);
    let at = core::mem::offset_of!(Book, sealed);
    data[at] = 0;
    world.env.set_data(c.book, data);
    assert_err(
        world.env.send(bid_ix(&world, &bob.pubkey(), &c, 1_100_000, 300 * TOKEN), &[&bob]),
        Error::NotSealed,
    );
    let mut data = world.env.data(&c.book);
    data[at] = 1;
    world.env.set_data(c.book, data);
    world
        .env
        .send(bid_ix(&world, &bob.pubkey(), &c, 1_100_000, 300 * TOKEN), &[&bob])
        .expect("a bid on the sealed book");
    // The listing's fixed lock, not the bid's 330.
    assert_eq!(world.env.token_balance(&c.escrow), LOCK);
}

#[test]
fn a_private_listing_needs_a_fixed_lock() {
    let mut world = private_world(false).unwrap();
    let (_owner, m) = world.owner_with_mandate(11, Terms::default());
    let deadline = world.now() + 5 * MINUTE;
    // Bids that locked their exact cost would show it in the escrow's
    // balance, which the private rollup does not hide.
    world.bid_lock = 0;
    let ix = list_ix(&world, &m, BLOCK, deadline);
    assert_err(send_agent(&mut world, ix), Error::InvalidParameter);
    world.bid_lock = LOCK;
    let ix = list_ix(&world, &m, BLOCK, deadline);
    send_agent(&mut world, ix).expect("list_block with a fixed lock");
    assert_eq!(world.listing_state(&listing(&m, 0)).bid_lock, LOCK);
}

#[test]
fn the_whole_private_sale_from_listing_to_closed_book() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let open = open_ix(&world, &m, &c, true);
    send_agent(&mut world, open).unwrap();
    let bob = world.wallet(21, 0, 1_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    world.env.send(bid_ix(&world, &bob.pubkey(), &c, 1_100_000, 300 * TOKEN), &[&bob]).unwrap();
    world.env.send(bid_ix(&world, &carol.pubkey(), &c, 1_200_000, BLOCK), &[&carol]).unwrap();
    // Both bids locked the same: the escrow shows two bids, not their prices.
    assert_eq!(world.env.token_balance(&c.escrow), 2 * LOCK);
    world.env.set_time(world.listing_state(&c.listing).deadline);
    world.clear(&m, &c.listing).expect("clear");
    assert_eq!(world.env.get::<Bids>(&bids_at(&c.book, &OPEN_NONCE)).reserve_px, 0, "the reserve is gone once cleared");

    // Settlement: real token transfers in the rollup, then the two token
    // accounts and the listing are sent back to mainnet.
    let mut wrong = settle_ix(&world, &m, &c, &carol.pubkey());
    wrong.accounts[13] = r(SWAP);
    assert_err(world.env.send_payer(wrong), KitError::InvalidAccount);
    // The listing and the book in place of their custodians.
    for (index, wrong) in [(11, r(c.listing)), (12, r(c.book))] {
        let mut bad = settle_ix(&world, &m, &c, &carol.pubkey());
        bad.accounts[index] = wrong;
        assert_err(world.env.send_payer(bad), KitError::InvalidAccount);
    }
    let meta = world
        .env
        .send_payer(settle_ix(&world, &m, &c, &carol.pubkey()))
        .expect("settle in ephemeral custody");
    // Nothing is paid to the winner in the rollup: its whole lock moves to
    // the proceeds and the block stays, both for mainnet.
    assert_eq!(world.tokens(&carol.pubkey()), 0);
    assert_eq!(world.usdc(&carol.pubkey()), 1_000 * USD - LOCK);
    assert_eq!(world.env.token_balance(&c.proceeds), LOCK);
    assert_eq!(world.env.token_balance(&c.block_t), BLOCK);
    let l = world.listing_state(&c.listing);
    assert_eq!((l.status, l.proceeds, l.delivered), (listing_status::SETTLED, 480 * USD, 0));
    let released = recorded_calls(&meta, &ESPL);
    assert_eq!(released.len(), 2, "UndelegateEphemeralAta for the block and the proceeds");
    for (call, (user_ata, e)) in released
        .iter()
        .zip([(c.block_t, eata(&c.seller, &MINT)), (c.proceeds, eata(&c.seller, &USDC))])
    {
        assert_eq!(call.data, [spl::EphemeralSplDiscriminator::UndelegateEphemeralAta as u8]);
        assert_eq!(
            seen(call),
            [
                // The eata's owner signs: the listing's custodian. The
                // deployed token program refused any other signer, and the
                // listing itself, delegated, made a paid commit on the
                // local rollup.
                (c.seller, true, false),
                (user_ata, false, true),
                (e, false, false),
                (MAGIC_CONTEXT, false, true),
                (MAGIC_PROGRAM, false, false),
            ]
        );
    }
    let commits = magic_calls(&meta);
    assert_eq!(commits.len(), 1);
    let undelegate = |index| {
        bincode::serialize(&MagicBlockInstruction::ScheduleIntentBundle(MagicIntentBundleArgs {
            commit_and_undelegate: Some(CommitAndUndelegateArgs {
                commit_type: CommitTypeArgs::Standalone(vec![index]),
                undelegate_type: UndelegateTypeArgs::Standalone,
            }),
            ..Default::default()
        }))
        .unwrap()
    };
    assert_eq!(commits[0].data, undelegate(3), "commit and undelegate, no action");
    assert_eq!(commits[0].undelegated(), [c.listing]);
    assert!(commits[0].actions().is_empty(), "the withdrawal needs more accounts than an action carries");

    // The loser's lock comes back in the rollup, signed by the book's
    // custodian, which must be the one given.
    let mut short = refund_ix(&world, &c, &bob.pubkey());
    short.accounts.truncate(4);
    assert_err(world.env.send_payer(short), ProgramError::NotEnoughAccountKeys);
    let mut wrong = refund_ix(&world, &c, &bob.pubkey());
    wrong.accounts[4] = r(c.book);
    assert_err(world.env.send_payer(wrong), KitError::InvalidAccount);
    world.env.send_payer(refund_ix(&world, &c, &bob.pubkey())).expect("claim_refund");
    assert_eq!(world.usdc(&bob.pubkey()), 1_000 * USD);
    assert_eq!(world.env.token_balance(&c.escrow), 0);

    // Mainnet takes the listing back; the ephemeral token program holds the
    // rollup balances in the two eata accounts (written here by hand).
    world.env.leave_rollup(&[c.listing]);
    let n = 0u32.to_le_bytes();
    world
        .env
        .mock_undelegate(&c.listing, &[LISTING_SEED, m.as_ref(), &n])
        .expect("the undelegate callback");
    install_eata(&mut world, &c.seller, &MINT, BLOCK);
    install_eata(&mut world, &c.seller, &USDC, LOCK);

    // An eata that is not the listing's, not the ephemeral token program's,
    // or not the right size is refused.
    let good = withdraw_ix(&world, &m, &c);
    let mut wrong = good.clone();
    wrong.accounts[12] = w(eata(&c.keeper, &USDC));
    assert_err(world.env.send_payer(wrong), KitError::InvalidAccount);
    // The listing in place of its custodian.
    let mut wrong = good.clone();
    wrong.accounts[8] = r(c.listing);
    assert_err(world.env.send_payer(wrong), KitError::InvalidAccount);
    // Another real eata of the ephemeral token program, the right size,
    // holding a balance: still not the listing's, so not read.
    install_eata(&mut world, &c.keeper, &USDC, 480 * USD);
    let mut wrong = good.clone();
    wrong.accounts[15] = w(eata(&c.keeper, &USDC));
    assert_err(world.env.send_payer(wrong), KitError::InvalidAccount);
    // The winner's accounts are its own associated ones.
    for (index, other) in [(18, world.env.ata(&bob.pubkey(), &MINT)), (19, world.env.ata(&bob.pubkey(), &USDC))] {
        let mut wrong = good.clone();
        wrong.accounts[index] = w(other);
        assert_err(world.env.send_payer(wrong), KitError::InvalidAccount);
    }
    let mut short = good.clone();
    short.accounts.truncate(19);
    assert_err(world.env.send_payer(short), ProgramError::NotEnoughAccountKeys);
    let owner_before = world.env.owner(&eata(&c.seller, &USDC));
    world.env.set_owner(eata(&c.seller, &USDC), SWAP);
    assert_err(world.env.send_payer(good.clone()), KitError::InvalidAccount);
    world.env.set_owner(eata(&c.seller, &USDC), owner_before.unwrap());
    // Too short to hold an amount.
    let full = world.env.data(&eata(&c.seller, &USDC));
    world.env.install(eata(&c.seller, &USDC), full[..64].to_vec(), ESPL);
    assert_err(world.env.send_payer(good.clone()), KitError::InvalidAccount);
    world.env.install(eata(&c.seller, &USDC), full, ESPL);
    assert_eq!(world.mandate_state(&m).qty_sold, 0, "a refused withdrawal changes nothing");

    let meta = world.env.send_payer(good).expect("withdraw_listing in ephemeral custody");
    let withdrawals = recorded_calls(&meta, &ESPL);
    assert_eq!(withdrawals.len(), 4, "each eata is withdrawn (both hold something: the block and the winner's lock) and closed");
    let agent = world.agent.pubkey();
    for (call, e) in [(&withdrawals[1], eata(&c.seller, &MINT)), (&withdrawals[3], eata(&c.seller, &USDC))] {
        assert_eq!(call.data, [CLOSE]);
        assert_eq!(seen(call), closing(c.seller, e, agent), "the custodian closes its empty eata, the rent to the agent");
    }
    let mut data = vec![spl::EphemeralSplDiscriminator::WithdrawSplTokens as u8];
    data.extend_from_slice(&LOCK.to_le_bytes());
    assert_eq!(withdrawals[2].data, data);
    let gv = global_vault(&USDC);
    assert_eq!(
        seen(&withdrawals[2]),
        [
            // The listing's custodian signs with its seeds, first: the
            // deployed program's order, not the official builder's.
            (c.seller, true, false),
            (eata(&c.seller, &USDC), false, true),
            (gv, false, false),
            (USDC, false, false),
            (world.env.ata(&gv, &USDC), false, true),
            (c.proceeds, false, true),
            (TOKEN_PROGRAM, false, false),
        ]
    );
    let state = world.mandate_state(&m);
    assert_eq!(
        (state.qty_sold, state.proceeds, state.status, state.live),
        (BLOCK, 480 * USD, mandate_status::WORKING, 0)
    );
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 600 * TOKEN);
    assert_eq!(world.env.token_balance(&vault(&m, &USDC)), 480 * USD);
    // The winner is paid on mainnet: the block, and its lock less the price.
    assert_eq!(world.tokens(&carol.pubkey()), BLOCK);
    assert_eq!(world.usdc(&carol.pubkey()), 520 * USD);
    assert_eq!(world.listing_state(&c.listing).delivered, 1);
    assert!(!world.env.exists(&c.block_t) && !world.env.exists(&c.proceeds));
    // Tokens: 600 in the vault, none out, 400 sold.
    assert_eq!(600 * TOKEN + state.qty_sold, state.qty_total);

    // The book: first call in the rollup sends the escrow and the book back,
    // the second on mainnet closes them.
    let meta = world
        .env
        .send_payer(close_book_ix(&world, &m, &c, true))
        .expect("close_book in the rollup");
    let released = recorded_calls(&meta, &ESPL);
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].data, [spl::EphemeralSplDiscriminator::UndelegateEphemeralAta as u8]);
    assert_eq!((released[0].accounts[0].address, released[0].accounts[0].is_signer), (c.keeper, true), "the book's custodian signs for its escrow");
    assert_eq!(released[0].accounts[1].address, c.escrow);
    assert_eq!(released[0].accounts[2].address, eata(&c.keeper, &USDC));
    let commits = magic_calls(&meta);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].data, undelegate(3));
    assert_eq!(commits[0].undelegated(), [c.book]);
    let book_state = world.book_state(&c.listing);
    assert_eq!((book_state.released, book_state.count, book_state.reserve_px), (1, 0, 0));

    world.env.leave_rollup(&[c.book]);
    world
        .env
        .mock_undelegate(&c.book, &[BOOK_SEED, c.listing.as_ref()])
        .expect("the undelegate callback");
    // The escrow's eata is back, empty: every lock has left it.
    install_eata(&mut world, &c.keeper, &USDC, 0);
    let meta = world
        .env
        .send_payer(close_book_ix(&world, &m, &c, false))
        .expect("close_book on mainnet");
    assert!(magic_calls(&meta).is_empty());
    let closed = recorded_calls(&meta, &ESPL);
    assert_eq!(closed.len(), 1, "nothing to withdraw: the escrow's eata is only closed");
    assert_eq!((closed[0].data.as_slice(), seen(&closed[0])), ([CLOSE].as_slice(), closing(c.keeper, eata(&c.keeper, &USDC), world.agent.pubkey())));
    assert!(!world.env.exists(&c.book) && !world.env.exists(&c.escrow));
    assert_eq!(world.env.get::<Payer>(&payer_pda()).commits, 2);
}

/// Tokens a stranger sends the escrow in the rollup end in its eata when the
/// book leaves. `close_book` on mainnet withdraws them into the escrow,
/// sweeps them to the mandate's USDC vault and closes the eata.
#[test]
fn a_strangers_deposit_into_the_escrow_comes_home_with_the_book() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let open = open_ix(&world, &m, &c, false);
    send_agent(&mut world, open).unwrap();
    world.env.set_time(world.listing_state(&c.listing).deadline);
    world.clear(&m, &c.listing).unwrap();
    let stranger = world.wallet(70, 0, 10 * USD);
    world.give(&stranger, &USDC, &c.escrow, 7 * USD);
    world.env.send_payer(close_book_ix(&world, &m, &c, true)).expect("close_book in the rollup");
    world.env.leave_rollup(&[c.book]);
    world.env.mock_undelegate(&c.book, &[BOOK_SEED, c.listing.as_ref()]).unwrap();
    // The undelegation wrote the escrow's balance into its eata (one ledger
    // here: the escrow keeps it too, as the withdrawal would put it there).
    install_eata(&mut world, &c.keeper, &USDC, 7 * USD);
    let sink = vault(&m, &USDC);
    let before = world.env.token_balance(&sink);
    let meta = world.env.send_payer(close_book_ix(&world, &m, &c, false)).expect("close_book on mainnet");
    let calls = recorded_calls(&meta, &ESPL);
    assert_eq!(calls.len(), 2, "withdrawn, then closed");
    let mut data = vec![spl::EphemeralSplDiscriminator::WithdrawSplTokens as u8];
    data.extend_from_slice(&(7 * USD).to_le_bytes());
    assert_eq!(calls[0].data, data);
    assert_eq!((calls[0].accounts[0].address, calls[0].accounts[5].address), (c.keeper, c.escrow), "into the escrow, the custodian signing");
    assert_eq!(seen(&calls[1]), closing(c.keeper, eata(&c.keeper, &USDC), world.agent.pubkey()));
    assert_eq!(world.env.token_balance(&sink), before + 7 * USD, "swept to the mandate's USDC vault");
    assert!(!world.env.exists(&c.book) && !world.env.exists(&c.escrow));
}

#[test]
fn a_winner_without_its_accounts_holds_up_nothing() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let open = open_ix(&world, &m, &c, false);
    send_agent(&mut world, open).unwrap();
    // Carol never opens a token account for the token (on the local rollup
    // a winner that undelegated its own made settle fail for everyone).
    let carol = world.env.funded(Keypair::new_from_array([22; 32]));
    world.env.mint_to(&USDC, &carol.pubkey(), 1_000 * USD);
    world.env.send(bid_ix(&world, &carol.pubkey(), &c, 1_200_000, BLOCK), &[&carol]).unwrap();
    world.env.set_time(world.listing_state(&c.listing).deadline);
    world.clear(&m, &c.listing).unwrap();
    assert!(!world.env.exists(&world.env.ata(&carol.pubkey(), &MINT)));
    world.env.send_payer(settle_ix(&world, &m, &c, &carol.pubkey())).expect("settle without the winner's token account");

    world.env.leave_rollup(&[c.listing]);
    let n = 0u32.to_le_bytes();
    world.env.mock_undelegate(&c.listing, &[LISTING_SEED, m.as_ref(), &n]).unwrap();
    install_eata(&mut world, &c.seller, &MINT, BLOCK);
    install_eata(&mut world, &c.seller, &USDC, LOCK);
    // The seller's part goes home; the winner's waits in the listing's accounts.
    let meta = world.env.send_payer(withdraw_ix(&world, &m, &c)).expect("withdraw_listing");
    assert_eq!(recorded_calls(&meta, &ESPL).iter().filter(|call| call.data == [CLOSE]).count(), 2, "both eatas closed already");
    remove(&mut world, &eata(&c.seller, &MINT));
    remove(&mut world, &eata(&c.seller, &USDC));
    let state = world.mandate_state(&m);
    assert_eq!((state.qty_sold, state.proceeds, state.live), (BLOCK, 480 * USD, 0));
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 600 * TOKEN);
    assert_eq!(world.env.token_balance(&vault(&m, &USDC)), 480 * USD);
    assert_eq!((world.env.token_balance(&c.block_t), world.env.token_balance(&c.proceeds)), (BLOCK, LOCK - 480 * USD));
    assert_eq!(world.listing_state(&c.listing).delivered, 0);
    // The owner can close the mandate meanwhile.
    assert_eq!(world.mandate_state(&m).live, 0);
    // A repeat changes nothing until the winner has an open account (the
    // closed eatas are passed over).
    let meta = world.env.send_payer(withdraw_ix(&world, &m, &c)).expect("a repeat");
    assert!(recorded_calls(&meta, &ESPL).is_empty());
    assert_eq!(world.env.token_balance(&vault(&m, &USDC)), 480 * USD);
    assert_eq!(world.env.token_balance(&c.block_t), BLOCK);
    world.env.mint_to(&MINT, &carol.pubkey(), 0);
    world.env.send_payer(withdraw_ix(&world, &m, &c)).expect("the winner is paid");
    assert_eq!((world.tokens(&carol.pubkey()), world.usdc(&carol.pubkey())), (BLOCK, 520 * USD));
    assert!(!world.env.exists(&c.block_t) && !world.env.exists(&c.proceeds));
    assert_eq!(world.listing_state(&c.listing).delivered, 1);
    world.env.send_payer(withdraw_ix(&world, &m, &c)).expect("nothing left to do");
    assert_eq!(world.mandate_state(&m).qty_sold, BLOCK, "counted once");
}

#[test]
fn an_unsold_private_listing_comes_home_and_can_be_listed_again() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let open = open_ix(&world, &m, &c, false);
    send_agent(&mut world, open).unwrap();
    let bob = world.wallet(21, 0, 1_000 * USD);
    // Below the reserve: accepted, and loses.
    world.env.send(bid_ix(&world, &bob.pubkey(), &c, 900_000, 100 * TOKEN), &[&bob]).unwrap();
    world.env.set_time(world.listing_state(&c.listing).deadline);
    world.clear(&m, &c.listing).unwrap();
    assert_eq!(world.listing_state(&c.listing).status, listing_status::UNSOLD);
    world.env.send_payer(settle_ix(&world, &m, &c, &SYSTEM)).expect("settle an unsold listing");
    world.env.send_payer(refund_ix(&world, &c, &bob.pubkey())).unwrap();
    world.env.leave_rollup(&[c.listing]);
    let n = 0u32.to_le_bytes();
    world.env.mock_undelegate(&c.listing, &[LISTING_SEED, m.as_ref(), &n]).unwrap();
    install_eata(&mut world, &c.seller, &MINT, BLOCK);
    install_eata(&mut world, &c.seller, &USDC, 0);
    let meta = world.env.send_payer(withdraw_ix(&world, &m, &c)).unwrap();
    let withdrawals = recorded_calls(&meta, &ESPL);
    assert_eq!(withdrawals.len(), 3, "the block's eata withdrawn and closed, the empty proceeds' closed");
    assert_eq!(withdrawals[0].accounts[1].address, eata(&c.seller, &MINT));
    assert_eq!(seen(&withdrawals[2]), closing(c.seller, eata(&c.seller, &USDC), world.agent.pubkey()));
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 1_000 * TOKEN);
    let state = world.mandate_state(&m);
    assert_eq!((state.status, state.qty_sold, state.listings), (mandate_status::WORKING, 0, 1));

    // The book goes, then the agent lists what is left again: listing 1.
    world.env.send_payer(close_book_ix(&world, &m, &c, true)).unwrap();
    world.env.leave_rollup(&[c.book]);
    world.env.mock_undelegate(&c.book, &[BOOK_SEED, c.listing.as_ref()]).unwrap();
    world.env.send_payer(close_book_ix(&world, &m, &c, false)).unwrap();
    let again = custody(&world, &m, 1);
    let deadline = world.now() + 15 * MINUTE;
    let relist = list_ix(&world, &m, 1_000 * TOKEN, deadline);
    send_agent(&mut world, relist).expect("relist");
    assert_eq!(world.listing_state(&again.listing).block_qty, 1_000 * TOKEN);
    assert_eq!(world.mandate_state(&m).status, mandate_status::LISTED);
}

/// Round 4's review suspected settle's retry in ephemeral custody, and the
/// local rollup showed it (11 Dec 2026): settle's three undelegations land
/// in separate Solana transactions, so the eatas can be home while the
/// listing's commit is not, and the rollup refuses to undelegate an eata
/// that is home ("instruction modified data of a read-only account"); the
/// retry sent both eata undelegations again with the commit (b91bfc1), so
/// it could never re-commit such a listing. Now the retry schedules only the
/// listing's commit, and an eata whose own undelegation did not land is sent
/// again by settle's release form.
#[test]
fn settles_retry_schedules_only_the_listings_commit() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let open = open_ix(&world, &m, &c, false);
    send_agent(&mut world, open).unwrap();
    world.env.set_time(world.listing_state(&c.listing).deadline);
    world.clear(&m, &c.listing).unwrap();
    let first = world.env.send_payer(settle_ix(&world, &m, &c, &SYSTEM)).unwrap();
    assert_eq!(recorded_calls(&first, &ESPL).len(), 2, "the first settle sends both eatas home");
    world.advance(COMMIT_RETRY_SECONDS);
    let meta = world.env.send_payer(settle_ix(&world, &m, &c, &SYSTEM)).expect("the retry");
    assert!(recorded_calls(&meta, &ESPL).is_empty(), "no eata is undelegated again");
    assert_eq!(magic_calls(&meta)[0].undelegated(), [c.listing], "only the listing's commit");
    // Unknown data is refused.
    let mut odd = settle_ix(&world, &m, &c, &SYSTEM);
    odd.data = vec![SETTLE, 9];
    assert_err(world.env.send_payer(odd), Error::InvalidParameter);
}

/// settle's release form sends again one or both of a settled listing's
/// eatas, reading the listing only: it works with the listing still in the
/// rollup or home again, and changes nothing else.
#[test]
fn settles_release_form_sends_a_settled_listings_eatas_back_again() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let open = open_ix(&world, &m, &c, false);
    send_agent(&mut world, open).unwrap();
    world.env.set_time(world.listing_state(&c.listing).deadline);
    world.clear(&m, &c.listing).unwrap();
    // Not before the listing is settled.
    assert_err(world.env.send_payer(release_listing_ix(&world, &m, &c, 3)), Error::NotCleared);
    world.env.send_payer(settle_ix(&world, &m, &c, &SYSTEM)).unwrap();
    for mask in [0, 4] {
        assert_err(world.env.send_payer(release_listing_ix(&world, &m, &c, mask)), Error::InvalidParameter);
    }
    // Another custodian, or another eata, is refused.
    let mut wrong = release_listing_ix(&world, &m, &c, 2);
    wrong.accounts[11] = r(c.keeper);
    assert_err(world.env.send_payer(wrong), KitError::InvalidAccount);
    let mut wrong = release_listing_ix(&world, &m, &c, 2);
    wrong.accounts[16] = r(eata(&c.keeper, &USDC));
    assert_err(world.env.send_payer(wrong), KitError::InvalidAccount);
    let commits = world.env.get::<Payer>(&payer_pda()).commits;
    for (mask, sent) in [(1, vec![(c.block_t, eata(&c.seller, &MINT))]), (2, vec![(c.proceeds, eata(&c.seller, &USDC))]), (3, vec![(c.block_t, eata(&c.seller, &MINT)), (c.proceeds, eata(&c.seller, &USDC))])] {
        let meta = world.env.send_payer(release_listing_ix(&world, &m, &c, mask)).expect("the release form");
        let calls = recorded_calls(&meta, &ESPL);
        let got: Vec<(Address, Address)> = calls.iter().map(|call| (call.accounts[1].address, call.accounts[2].address)).collect();
        assert_eq!(got, sent, "mask {mask}");
        assert!(calls.iter().all(|call| call.accounts[0].address == c.seller && call.accounts[0].is_signer));
        assert!(magic_calls(&meta).is_empty(), "no commit");
    }
    assert_eq!(world.env.get::<Payer>(&payer_pda()).commits, commits, "nothing written");
    // The listing home again: the release form only reads it.
    world.env.leave_rollup(&[c.listing]);
    let n = 0u32.to_le_bytes();
    world.env.mock_undelegate(&c.listing, &[LISTING_SEED, m.as_ref(), &n]).unwrap();
    world.env.send_payer(release_listing_ix(&world, &m, &c, 2)).expect("with the listing home");
}

/// Round 4's review suspected close_book's call in the rollup: it marked the
/// book released before its commit landed, and every later call took the
/// path for mainnet, so if that commit was dropped the book stayed in the
/// rollup for good; the local rollup refused a second call (0x6b01,
/// b418405). Now the retry form schedules the book's commit again a minute
/// after the last, and only the book's: the escrow's eata lands on its own
/// and is sent again by the release form.
#[test]
fn close_books_retry_form_schedules_the_books_commit_again() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let open = open_ix(&world, &m, &c, false);
    send_agent(&mut world, open).unwrap();
    world.env.set_time(world.listing_state(&c.listing).deadline);
    world.clear(&m, &c.listing).unwrap();
    world.env.send_payer(settle_ix(&world, &m, &c, &SYSTEM)).unwrap();
    world.env.send_payer(close_book_ix(&world, &m, &c, true)).expect("close_book in the rollup");
    let released_at = world.book_state(&c.listing).released_at;
    assert_eq!((world.book_state(&c.listing).released, released_at), (1, world.now()));
    // Without the retry form a second call still takes the path for mainnet.
    assert!(world.env.send_payer(close_book_ix(&world, &m, &c, true)).is_err());
    let retry = broker::auction::RETRY;
    world.advance(COMMIT_RETRY_SECONDS - 1);
    assert_err(world.env.send_payer(close_book_again_ix(&world, &m, &c, retry)), Error::NotCleared);
    world.advance(1);
    let meta = world.env.send_payer(close_book_again_ix(&world, &m, &c, retry)).expect("the book's commit, scheduled again");
    assert!(recorded_calls(&meta, &ESPL).is_empty(), "the escrow's eata is left alone");
    assert_eq!(magic_calls(&meta)[0].undelegated(), [c.book]);
    assert_eq!(world.book_state(&c.listing).released_at, world.now());
    assert_eq!(world.env.get::<Payer>(&payer_pda()).commits, 3, "settle's, the first close_book's and the retry");
    assert_err(world.env.send_payer(close_book_again_ix(&world, &m, &c, retry)), Error::NotCleared);
    let mut odd = close_book_again_ix(&world, &m, &c, retry);
    odd.data = vec![CLOSE_BOOK, 9];
    assert_err(world.env.send_payer(odd), Error::InvalidParameter);
}

/// close_book's release form sends the escrow's eata back again once the
/// book is released, reading the book only.
#[test]
fn close_books_release_form_sends_the_escrow_back_again() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let open = open_ix(&world, &m, &c, false);
    send_agent(&mut world, open).unwrap();
    world.env.set_time(world.listing_state(&c.listing).deadline);
    world.clear(&m, &c.listing).unwrap();
    world.env.send_payer(settle_ix(&world, &m, &c, &SYSTEM)).unwrap();
    let release = broker::auction::RELEASE;
    assert_err(world.env.send_payer(close_book_again_ix(&world, &m, &c, release)), Error::NotCleared);
    world.env.send_payer(close_book_ix(&world, &m, &c, true)).unwrap();
    let mut wrong = close_book_again_ix(&world, &m, &c, release);
    wrong.accounts[9] = r(c.seller);
    assert_err(world.env.send_payer(wrong), KitError::InvalidAccount);
    let meta = world.env.send_payer(close_book_again_ix(&world, &m, &c, release)).expect("the release form");
    let calls = recorded_calls(&meta, &ESPL);
    assert_eq!(calls.len(), 1);
    assert_eq!((calls[0].accounts[0].address, calls[0].accounts[1].address, calls[0].accounts[2].address), (c.keeper, c.escrow, eata(&c.keeper, &USDC)));
    assert!(magic_calls(&meta).is_empty(), "no commit");
    // The book home again: the release form only reads it.
    world.env.leave_rollup(&[c.book]);
    world.env.mock_undelegate(&c.book, &[BOOK_SEED, c.listing.as_ref()]).unwrap();
    world.env.send_payer(close_book_again_ix(&world, &m, &c, release)).expect("with the book home");
}

/// `settle` and the first `close_book` have the listing and the book sign the
/// undelegation of their own token accounts, and
/// anyone may send both. Only the listing's own associated accounts and
/// their own eata accounts may be handed over: with a stranger's in their
/// place, the real ones would stay in the rollup once the listing has left
/// it, and `withdraw_listing` can never read them back.
#[test]
fn only_the_listings_own_token_accounts_are_sent_back_to_mainnet() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let open = open_ix(&world, &m, &c, false);
    send_agent(&mut world, open).unwrap();
    let bob = world.wallet(21, 0, 1_000 * USD);
    // Under the reserve: the auction sells nothing.
    world.env.send(bid_ix(&world, &bob.pubkey(), &c, 900_000, 100 * TOKEN), &[&bob]).unwrap();
    world.env.set_time(world.listing_state(&c.listing).deadline);
    world.clear(&m, &c.listing).unwrap();
    assert_eq!(world.listing_state(&c.listing).status, listing_status::UNSOLD);

    let strangers = (world.env.ata(&bob.pubkey(), &USDC), eata(&bob.pubkey(), &USDC));
    let good = settle_ix(&world, &m, &c, &SYSTEM);
    for (index, wrong) in [
        // Another token account in place of the block's or the proceeds'.
        (5, w(strangers.0)),
        (6, w(c.escrow)),
        // Another eata in place of the block's or the proceeds'.
        (14, r(eata(&bob.pubkey(), &MINT))),
        (15, r(strangers.1)),
        (15, r(eata(&c.keeper, &USDC))),
        // Another custodian, or the listing itself.
        (11, r(c.keeper)),
        (11, r(c.listing)),
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send_payer(bad), KitError::InvalidAccount);
    }
    assert_eq!(world.listing_state(&c.listing).status, listing_status::UNSOLD, "a refused settle changes nothing");
    world.env.send_payer(good.clone()).expect("settle with the listing's own accounts");

    // The commit did not land: a minute later anyone may schedule it again,
    // still only for the listing's own accounts.
    world.advance(COMMIT_RETRY_SECONDS);
    let mut bad = good.clone();
    bad.accounts[5] = w(strangers.0);
    assert_err(world.env.send_payer(bad), KitError::InvalidAccount);
    world.env.send_payer(good).expect("the commit scheduled again");

    world.env.send_payer(refund_ix(&world, &c, &bob.pubkey())).unwrap();
    let good = close_book_ix(&world, &m, &c, true);
    for (index, wrong) in [(5, w(strangers.0)), (11, r(strangers.1)), (11, r(eata(&c.seller, &USDC))), (9, r(c.seller)), (9, r(c.book))] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send_payer(bad), KitError::InvalidAccount);
    }
    assert_eq!(world.book_state(&c.listing).released, 0, "a refused close changes nothing");
    let meta = world.env.send_payer(good).expect("close_book with the book's own escrow");
    let released = recorded_calls(&meta, &ESPL);
    assert_eq!((released[0].accounts[1].address, released[0].accounts[2].address), (c.escrow, eata(&c.keeper, &USDC)));
}

/// `list_block` opens the eata accounts it is given, and `delegate_listing`
/// deposits the block into the first eata it is given, the mandate signing,
/// and hands them to the rollup. Both come from the agent, which may move
/// the owner's tokens nowhere but the listing: only the listing's and the
/// book's own eata accounts are taken.
#[test]
fn listing_and_delegation_take_only_the_listings_own_eatas() {
    let mut world = private_world(false).unwrap();
    let (_owner, m) = world.owner_with_mandate(11, Terms::default());
    let c = custody(&world, &m, 0);
    let deadline = world.now() + 5 * MINUTE;
    let agent = world.agent.pubkey();
    let good = list_ix(&world, &m, BLOCK, deadline);
    for (index, wrong) in [
        // The agent's own eata in place of the block's.
        (17, w(eata(&agent, &MINT))),
        (18, w(eata(&agent, &USDC))),
        (19, w(eata(&c.seller, &USDC))),
        // The listing's and the book's own eatas: they are not the owners.
        (17, w(eata(&c.listing, &MINT))),
        (19, w(eata(&c.book, &USDC))),
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(send_agent(&mut world, bad), KitError::InvalidAccount);
    }
    assert!(!world.env.exists(&c.listing), "nothing was listed");
    send_agent(&mut world, good).expect("list_block with the listing's own eatas");

    let good = delegate_ix(&world, &m, &c);
    for (index, wrong) in [(12, eata(&agent, &MINT)), (16, eata(&c.keeper, &USDC)), (20, eata(&c.seller, &USDC))] {
        let mut bad = good.clone();
        bad.accounts[index] = w(wrong);
        assert_err(send_agent(&mut world, bad), KitError::InvalidAccount);
    }
    assert_eq!(world.env.owner(&c.listing), Some(ID), "nothing was delegated");
    send_agent(&mut world, good).expect("delegate_listing with the listing's own eatas");
}

/// `withdraw_listing` is the only way the listing's eata balances come home,
/// runs once, and anyone may send it. The mints it is given decide which
/// eata it reads, and an empty one is skipped: with the wrong mints it
/// would mark the listing withdrawn without touching the real balances,
/// leaving the proceeds (or the unsold block) where nothing can reach them.
#[test]
fn withdrawal_reads_the_listings_own_mints() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let open = open_ix(&world, &m, &c, false);
    send_agent(&mut world, open).unwrap();
    let carol = world.wallet(22, 0, 1_000 * USD);
    world.env.mint_to(&MINT, &carol.pubkey(), 0);
    world.env.send(bid_ix(&world, &carol.pubkey(), &c, 1_200_000, BLOCK), &[&carol]).unwrap();
    world.env.set_time(world.listing_state(&c.listing).deadline);
    world.clear(&m, &c.listing).unwrap();
    world.env.send_payer(settle_ix(&world, &m, &c, &carol.pubkey())).unwrap();
    world.env.leave_rollup(&[c.listing]);
    let n = 0u32.to_le_bytes();
    world.env.mock_undelegate(&c.listing, &[LISTING_SEED, m.as_ref(), &n]).unwrap();
    // The block waits for the winner on mainnet; the proceeds' eata holds its lock.
    install_eata(&mut world, &c.seller, &MINT, BLOCK);
    install_eata(&mut world, &c.seller, &USDC, LOCK);

    let good = withdraw_ix(&world, &m, &c);
    // The token's mint in the USDC slot points both reads at the block's
    // eata; the USDC mint in the token slot reads the proceeds' eata for the
    // block.
    for swaps in [[(11, r(MINT)), (15, w(eata(&c.seller, &MINT)))], [(10, r(USDC)), (12, w(eata(&c.seller, &USDC)))]] {
        let mut bad = good.clone();
        for (index, wrong) in swaps {
            bad.accounts[index] = wrong;
        }
        assert_err(world.env.send_payer(bad), KitError::InvalidAccount);
        assert_eq!(world.listing_state(&c.listing).withdrawn, 0, "not marked withdrawn");
    }
    let meta = world.env.send_payer(good).expect("withdraw_listing with the listing's own mints");
    assert_eq!(recorded_calls(&meta, &ESPL).len(), 4, "both eatas are paid out and closed");
}

/// An eata closed, in [`espl_effects`]: its rent to the account named.
const CLOSED: u64 = u64::MAX;

/// What the ephemeral token program was asked to do, as `(signer, eata,
/// token account, amount)`: the amount for a withdrawal, zero for an
/// undelegation, [`CLOSED`] for a close (with the rent's recipient).
fn espl_effects(meta: &TransactionMetadata) -> Vec<(Address, Address, Address, u64)> {
    recorded_calls(meta, &ESPL)
        .iter()
        .map(|call| match call.data[0] {
            d if d == spl::EphemeralSplDiscriminator::WithdrawSplTokens as u8 => (
                call.accounts[0].address,
                call.accounts[1].address,
                call.accounts[5].address,
                u64::from_le_bytes(call.data[1..9].try_into().unwrap()),
            ),
            d if d == spl::EphemeralSplDiscriminator::UndelegateEphemeralAta as u8 => {
                assert!(call.accounts[0].is_signer, "the eata's owner signs an undelegation");
                (call.accounts[0].address, call.accounts[2].address, call.accounts[1].address, 0)
            }
            CLOSE => {
                assert!(call.accounts[0].is_signer, "the eata's owner signs a close");
                (call.accounts[0].address, call.accounts[1].address, call.accounts[2].address, CLOSED)
            }
            other => panic!("unexpected call {other} to the ephemeral token program"),
        })
        .collect()
}

/// A sale of 300 of the 400 tokens, settled in the rollup, the listing
/// back on mainnet and its eata accounts holding the rest of the block and
/// the payment, as the ephemeral token program would leave them.
fn sold_and_home(world: &mut World) -> (Address, Custody) {
    let (_owner, m, c) = delegated(world);
    let open = open_ix(world, &m, &c, false);
    send_agent(world, open).unwrap();
    let carol = world.wallet(22, 0, 1_000 * USD);
    world.env.mint_to(&MINT, &carol.pubkey(), 0);
    world.env.send(bid_ix(world, &carol.pubkey(), &c, 1_200_000, 300 * TOKEN), &[&carol]).unwrap();
    world.env.set_time(world.listing_state(&c.listing).deadline);
    world.clear(&m, &c.listing).unwrap();
    world.env.send_payer(settle_ix(world, &m, &c, &carol.pubkey())).unwrap();
    world.env.leave_rollup(&[c.listing]);
    let n = 0u32.to_le_bytes();
    world.env.mock_undelegate(&c.listing, &[LISTING_SEED, m.as_ref(), &n]).unwrap();
    install_eata(world, &c.seller, &MINT, BLOCK);
    install_eata(world, &c.seller, &USDC, LOCK);
    (m, c)
}

/// Every account a stranger might put in any slot: the listing's, the
/// book's, the mandate's and the ephemeral token program's own accounts,
/// a stranger's, and an empty eata of the listing for a mint of nobody's.
const JUNK: Address = Address::new_from_array([66; 32]);

fn suspects(world: &mut World, m: &Address, c: &Custody) -> Vec<Address> {
    let junk = JUNK;
    world.env.create_mint(junk, 6);
    install_eata(world, &c.seller, &junk, 0);
    let stranger = world.wallet(70, 1, 1).pubkey();
    install_eata(world, &stranger, &MINT, 0);
    let (gv_t, gv_usdc) = (global_vault(&MINT), global_vault(&USDC));
    vec![
        *m,
        c.listing,
        c.book,
        vault(m, &MINT),
        vault(m, &USDC),
        c.block_t,
        c.proceeds,
        c.escrow,
        world.agent.pubkey(),
        payer_pda(),
        config(),
        MINT,
        USDC,
        junk,
        TOKEN_PROGRAM,
        ESPL,
        c.seller,
        c.keeper,
        eata(&c.seller, &MINT),
        eata(&c.seller, &USDC),
        eata(&c.keeper, &USDC),
        eata(&c.seller, &junk),
        eata(&c.listing, &MINT),
        eata(&c.book, &USDC),
        eata(&stranger, &MINT),
        gv_t,
        world.env.ata(&gv_t, &MINT),
        gv_usdc,
        world.env.ata(&gv_usdc, &USDC),
        stranger,
        world.env.ata(&stranger, &MINT),
        world.env.ata(&stranger, &USDC),
    ]
}

/// One world to sweep: the instruction as an honest caller sends it, the
/// suspects, and what it honestly asks of the ephemeral token program.
type Fresh = (World, Instruction, Vec<Address>, Vec<(Address, Address, Address, u64)>);

/// Sends `good` with each slot in turn holding each suspect. A substitute
/// the program takes must have exactly the honest effect on the ephemeral
/// token program; the world is then rebuilt and the sweep moves on to the
/// next slot (a slot that takes one substitute is one the program does not
/// read). Returns the slots that took a substitute.
fn sweep(mut fresh: impl FnMut() -> Fresh) -> std::collections::BTreeSet<usize> {
    let (mut world, good, pool, honest) = fresh();
    let mut loose = std::collections::BTreeSet::new();
    for index in 0..good.accounts.len() {
        for suspect in &pool {
            if *suspect == good.accounts[index].pubkey {
                continue;
            }
            let mut bad = good.clone();
            bad.accounts[index].pubkey = *suspect;
            if let Ok(meta) = world.env.send_payer(bad) {
                assert_eq!(espl_effects(&meta), honest, "slot {index} took {suspect}");
                loose.insert(index);
                world = fresh().0;
                break;
            }
        }
    }
    let meta = world.env.send_payer(good).expect("the honest call");
    assert_eq!(espl_effects(&meta), honest);
    loose
}

fn fresh_withdraw() -> Fresh {
    let mut world = private_world(false).unwrap();
    let (m, c) = sold_and_home(&mut world);
    let pool = suspects(&mut world, &m, &c);
    let good = withdraw_ix(&world, &m, &c);
    let agent = world.agent.pubkey();
    let honest = vec![
        (c.seller, eata(&c.seller, &MINT), c.block_t, BLOCK),
        (c.seller, eata(&c.seller, &MINT), agent, CLOSED),
        (c.seller, eata(&c.seller, &USDC), c.proceeds, LOCK),
        (c.seller, eata(&c.seller, &USDC), agent, CLOSED),
    ];
    (world, good, pool, honest)
}

/// The three permissionless instructions that move or release the
/// listing's balances in ephemeral custody, swept one account at a time:
/// whatever a stranger puts in one slot, the balances go nowhere but where
/// the honest call sends them. The slots that take anything are the ones
/// the instruction has no use for, and the ephemeral token program's own
/// vaults, which are its to check. `withdraw_listing` derives the eata it
/// reads from the mint beside it, so there a stranger changes the two
/// together: that pair is swept too.
#[test]
fn no_one_account_swap_sends_the_listings_balances_elsewhere() {
    let withdraw = sweep(fresh_withdraw);
    // The two global vaults and their token accounts.
    assert_eq!(withdraw.into_iter().collect::<Vec<_>>(), [13, 14, 16, 17]);
    let (mut world, good, _, honest) = fresh_withdraw();
    let seller = good.accounts[8].pubkey;
    for (mint_slot, eata_slot) in [(10, 12), (11, 15)] {
        for other in [MINT, USDC, JUNK] {
            if other == good.accounts[mint_slot].pubkey {
                continue;
            }
            let mut bad = good.clone();
            bad.accounts[mint_slot].pubkey = other;
            bad.accounts[eata_slot].pubkey = eata(&seller, &other);
            if let Ok(meta) = world.env.send_payer(bad) {
                assert_eq!(espl_effects(&meta), honest, "slots {mint_slot} and {eata_slot} took {other} and its eata");
                world = fresh_withdraw().0;
            }
        }
    }

    let settle = sweep(|| {
        let mut world = private_world(false).unwrap();
        let (_owner, m, c) = delegated(&mut world);
        let open = open_ix(&world, &m, &c, false);
        send_agent(&mut world, open).unwrap();
        world.env.set_time(world.listing_state(&c.listing).deadline);
        world.clear(&m, &c.listing).unwrap();
        let pool = suspects(&mut world, &m, &c);
        let good = settle_ix(&world, &m, &c, &SYSTEM);
        let honest = vec![(c.seller, eata(&c.seller, &MINT), c.block_t, 0), (c.seller, eata(&c.seller, &USDC), c.proceeds, 0)];
        (world, good, pool, honest)
    });
    // Unsold: the escrow, the winner's two accounts, the token program and
    // the sealed bids are not read (the book is, through its custodian's
    // address).
    assert_eq!(settle.into_iter().collect::<Vec<_>>(), [7, 8, 9, 10, 13]);

    let close = sweep(|| {
        let mut world = private_world(false).unwrap();
        let (_owner, m, c) = delegated(&mut world);
        let open = open_ix(&world, &m, &c, false);
        send_agent(&mut world, open).unwrap();
        world.env.set_time(world.listing_state(&c.listing).deadline);
        world.clear(&m, &c.listing).unwrap();
        let pool = suspects(&mut world, &m, &c);
        let good = close_book_ix(&world, &m, &c, true);
        let honest = vec![(c.keeper, eata(&c.keeper, &USDC), c.escrow, 0)];
        (world, good, pool, honest)
    });
    // In the rollup the mandate, the sink, the agent and the token program
    // are not read: they are for the second call, on mainnet.
    assert_eq!(close.into_iter().collect::<Vec<_>>(), [2, 6, 7, 8]);
}

/// The first `withdraw_listing` empties and closes the listing's eatas.
/// Anyone may open one again afterwards and hand it to the delegation
/// program: the deployed ephemeral token program takes any payer for
/// `InitializeEphemeralAta` and for `DelegateEphemeralAta`, to any
/// validator (its binary from the validator package, run in LiteSVM, 11 Dec
/// 2026). A winner whose token accounts were not open at that first call is
/// still paid by a later one.
#[test]
fn a_reopened_eata_holds_up_no_winner() {
    let mut world = private_world(false).unwrap();
    let (_owner, m, c) = delegated(&mut world);
    let open = open_ix(&world, &m, &c, false);
    send_agent(&mut world, open).unwrap();
    let carol = world.env.funded(Keypair::new_from_array([22; 32]));
    world.env.mint_to(&USDC, &carol.pubkey(), 1_000 * USD);
    world.env.send(bid_ix(&world, &carol.pubkey(), &c, 1_200_000, BLOCK), &[&carol]).unwrap();
    world.env.set_time(world.listing_state(&c.listing).deadline);
    world.clear(&m, &c.listing).unwrap();
    world.env.send_payer(settle_ix(&world, &m, &c, &carol.pubkey())).unwrap();
    world.env.leave_rollup(&[c.listing]);
    let n = 0u32.to_le_bytes();
    world.env.mock_undelegate(&c.listing, &[LISTING_SEED, m.as_ref(), &n]).unwrap();
    install_eata(&mut world, &c.seller, &MINT, BLOCK);
    install_eata(&mut world, &c.seller, &USDC, LOCK);
    world.env.send_payer(withdraw_ix(&world, &m, &c)).expect("the seller's part; the winner has no token account");
    remove(&mut world, &eata(&c.seller, &MINT));
    remove(&mut world, &eata(&c.seller, &USDC));
    // A stranger opens the block's eata again and delegates it.
    install_eata(&mut world, &c.seller, &MINT, 0);
    world.env.set_owner(eata(&c.seller, &MINT), DELEGATION_PROGRAM_ID);
    world.env.mint_to(&MINT, &carol.pubkey(), 0);
    world.env.send_payer(withdraw_ix(&world, &m, &c)).expect("the winner is paid");
    assert_eq!((world.tokens(&carol.pubkey()), world.usdc(&carol.pubkey())), (BLOCK, 520 * USD));
    assert_eq!(world.listing_state(&c.listing).delivered, 1);
    assert!(!world.env.exists(&c.block_t) && !world.env.exists(&c.proceeds));
}

/// A commit-and-reveal bid locks what its bidder chooses (the agent's own
/// buyers lock their exact cost), and the private rollup shows token
/// balances, so the escrow would show it. The private rollup takes direct
/// bids, each locking the listing's `bid_lock`; commit and reveal is for a
/// ledger everyone reads.
#[test]
fn a_private_listing_takes_only_direct_bids() {
    let mut world = private_world(false).unwrap();
    world.bid_mode(bid_mode::COMMIT_REVEAL, 60);
    let (_owner, m) = world.owner_with_mandate(11, Terms::default());
    let deadline = world.now() + 5 * MINUTE;
    for lock in [0, LOCK] {
        world.bid_lock = lock;
        let ix = list_ix(&world, &m, BLOCK, deadline);
        assert_err(send_agent(&mut world, ix), Error::InvalidParameter);
    }
    assert!(!world.env.exists(&listing(&m, 0)), "nothing was listed");
}

// --- the client fixture ------------------------------------------------
//
// `clients/broker/test/private.test.ts` rebuilds, byte for byte, every
// private-path instruction the program accepted below and every call it
// made to the ephemeral token program, from the arguments recorded with
// each. `GENERATE_FIXTURES=1` rewrites `clients/broker/fixtures/private.json`;
// without it the test fails when the committed file is stale.

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A JSON string; 64-bit integers are written this way too.
fn q(value: impl std::fmt::Display) -> String {
    format!("\"{value}\"")
}

fn obj(pairs: &[(&str, String)]) -> String {
    let pairs: Vec<String> = pairs.iter().map(|(k, v)| format!("\"{k}\": {v}")).collect();
    format!("{{{}}}", pairs.join(", "))
}

fn entry(name: &str, args: &[(&str, String)], data: &[u8], accounts: Vec<(Address, bool, bool)>) -> String {
    let accounts: Vec<String> = accounts
        .iter()
        .map(|(address, signer, writable)| format!("[\"{address}\", {signer}, {writable}]"))
        .collect();
    format!(
        "    {{\"name\": \"{name}\", \"args\": {}, \"data\": \"{}\", \"accounts\": [{}]}}",
        obj(args),
        hex(data),
        accounts.join(", ")
    )
}

#[derive(Default)]
struct Tape {
    instructions: Vec<String>,
    espl: Vec<String>,
}

impl Tape {
    /// The last instruction the world sent to the program.
    fn ix(&mut self, world: &World, name: &str, args: &[(&str, String)]) {
        let ix = world.env.sent.last().expect("an instruction was sent");
        let accounts = ix.accounts.iter().map(|m| (m.pubkey, m.is_signer, m.is_writable)).collect();
        self.instructions.push(entry(name, args, &ix.data, accounts));
    }

    /// Every call `meta` made to the ephemeral token program, in order, with
    /// what the client's builder is given to rebuild each.
    fn espl(&mut self, meta: &TransactionMetadata, calls: &[(&str, Vec<(&str, String)>)]) {
        let recorded = recorded_calls(meta, &ESPL);
        assert_eq!(recorded.len(), calls.len(), "one name per recorded call");
        for (call, (name, args)) in recorded.iter().zip(calls) {
            self.espl.push(entry(name, args, &call.data, seen(call)));
        }
    }
}

fn record_private_sale() -> String {
    let mut world = private_world(false).unwrap();
    let mut tape = Tape::default();
    let agent = world.agent.pubkey();
    let (_owner, m) = world.owner_with_mandate(11, Terms::default());
    let c = custody(&world, &m, 0);
    let deadline = world.now() + 5 * MINUTE;
    let validator = Address::new_from_array(VALIDATOR);
    let base = [("mint", q(MINT)), ("usdcMint", q(USDC))];
    let with = |more: &[(&'static str, String)]| -> Vec<(&'static str, String)> { more.iter().cloned().chain(base.iter().cloned()).collect() };

    let ix = list_ix(&world, &m, BLOCK, deadline);
    let meta = send_agent(&mut world, ix).unwrap();
    tape.ix(&world, "listBlockPrivate", &with(&[("agent", q(agent)), ("mandate", q(m)), ("n", "0".into()), ("blockQty", q(BLOCK)), ("deadline", q(deadline)), ("bidLock", q(LOCK)), ("nonce", q(hex(&LIST_NONCE)))]));
    let init = |owner: Address, mint: Address| ("initializeEphemeralAta", vec![("payer", q(agent)), ("owner", q(owner)), ("mint", q(mint))]);
    tape.espl(&meta, &[init(c.seller, MINT), init(c.seller, USDC), init(c.keeper, USDC)]);

    let ix = delegate_ix(&world, &m, &c);
    let meta = send_agent(&mut world, ix).unwrap();
    tape.ix(&world, "delegateListingPrivate", &with(&[("agent", q(agent)), ("mandate", q(m)), ("n", "0".into()), ("custodyNonce", q(hex(&LIST_NONCE)))]));
    let delegate = |owner: Address, mint: Address| ("delegateEphemeralAta", vec![("payer", q(agent)), ("owner", q(owner)), ("mint", q(mint)), ("validator", q(validator))]);
    let deposit = ("depositSplTokens", vec![("authority", q(m)), ("owner", q(c.seller)), ("mint", q(MINT)), ("source", q(vault(&m, &MINT))), ("amount", q(BLOCK))]);
    tape.espl(&meta, &[deposit, delegate(c.seller, MINT), delegate(c.seller, USDC), delegate(c.keeper, USDC)]);
    set_balance(&mut world, &vault(&m, &MINT), 1_000 * TOKEN - BLOCK);
    set_balance(&mut world, &c.block_t, BLOCK);
    world.env.enter_rollup(&[c.listing, c.book]);
    stage_bids(&mut world, &c, &OPEN_NONCE);
    world.post(Quote::new());

    let ix = open_ix(&world, &m, &c, true);
    send_agent(&mut world, ix).unwrap();
    tape.ix(&world, "openAuctionPrivate", &[("agent", q(agent)), ("mandate", q(m)), ("listing", q(c.listing)), ("index", "0".into()), ("crank", "true".into()), ("refNonce", q(hex(&REF_NONCE))), ("nonce", q(hex(&OPEN_NONCE)))]);
    let bob = world.wallet(21, 0, 1_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    world.env.mint_to(&MINT, &carol.pubkey(), 0);
    for (bidder, px, qty) in [(&bob, 1_100_000u64, 300 * TOKEN), (&carol, 1_200_000, BLOCK)] {
        world.env.send(bid_ix(&world, &bidder.pubkey(), &c, px, qty), &[bidder]).unwrap();
        tape.ix(&world, "placeBidPrivate", &[("bidder", q(bidder.pubkey())), ("listing", q(c.listing)), ("usdcMint", q(USDC)), ("px", q(px)), ("qty", q(qty)), ("nonce", q(hex(&OPEN_NONCE))), ("custodyNonce", q(hex(&LIST_NONCE)))]);
    }
    world.env.set_time(deadline);
    world.clear(&m, &c.listing).unwrap();
    tape.ix(&world, "clearPrivate", &[("mandate", q(m)), ("listing", q(c.listing)), ("nonce", q(hex(&OPEN_NONCE)))]);

    let meta = world.env.send_payer(settle_ix(&world, &m, &c, &carol.pubkey())).unwrap();
    tape.ix(&world, "settlePrivate", &with(&[("mandate", q(m)), ("listing", q(c.listing)), ("winner", q(carol.pubkey())), ("validator", q(validator)), ("nonce", q(hex(&OPEN_NONCE))), ("custodyNonce", q(hex(&LIST_NONCE)))]));
    let undelegate = |owner: Address, mint: Address| ("undelegateEphemeralAta", vec![("owner", q(owner)), ("mint", q(mint))]);
    tape.espl(&meta, &[undelegate(c.seller, MINT), undelegate(c.seller, USDC)]);
    // settle's release form, for the proceeds' eata.
    let meta = world.env.send_payer(release_listing_ix(&world, &m, &c, 2)).unwrap();
    tape.ix(&world, "settlePrivate", &with(&[("mandate", q(m)), ("listing", q(c.listing)), ("winner", q(SYSTEM)), ("validator", q(validator)), ("nonce", q(hex(&OPEN_NONCE))), ("custodyNonce", q(hex(&LIST_NONCE))), ("release", "2".into())]));
    tape.espl(&meta, &[undelegate(c.seller, USDC)]);
    world.env.send_payer(refund_ix(&world, &c, &bob.pubkey())).unwrap();
    tape.ix(&world, "claimRefundPrivate", &[("listing", q(c.listing)), ("bidder", q(bob.pubkey())), ("usdcMint", q(USDC)), ("nonce", q(hex(&OPEN_NONCE))), ("custodyNonce", q(hex(&LIST_NONCE)))]);

    world.env.leave_rollup(&[c.listing]);
    let n = 0u32.to_le_bytes();
    world.env.mock_undelegate(&c.listing, &[LISTING_SEED, m.as_ref(), &n]).unwrap();
    install_eata(&mut world, &c.seller, &MINT, BLOCK);
    install_eata(&mut world, &c.seller, &USDC, LOCK);
    let meta = world.env.send_payer(withdraw_ix(&world, &m, &c)).unwrap();
    tape.ix(&world, "withdrawListingPrivate", &with(&[("mandate", q(m)), ("listing", q(c.listing)), ("agent", q(agent)), ("winner", q(carol.pubkey())), ("custodyNonce", q(hex(&LIST_NONCE)))]));
    let withdrawal = |mint: Address, amount: u64| ("withdrawSplTokens", vec![("owner", q(c.seller)), ("mint", q(mint)), ("amount", q(amount))]);
    let close = |owner: Address, mint: Address| ("closeEphemeralAta", vec![("owner", q(owner)), ("mint", q(mint)), ("recipient", q(agent))]);
    tape.espl(&meta, &[withdrawal(MINT, BLOCK), close(c.seller, MINT), withdrawal(USDC, LOCK), close(c.seller, USDC)]);

    let sink = vault(&m, &USDC);
    let close_args = |validator: Option<Address>| {
        vec![
            ("mandate", q(m)),
            ("listing", q(c.listing)),
            ("usdcMint", q(USDC)),
            ("sink", q(sink)),
            ("agent", q(agent)),
            ("validator", validator.map(q).unwrap_or("null".into())),
            ("custodyNonce", q(hex(&LIST_NONCE))),
        ]
    };
    let meta = world.env.send_payer(close_book_ix(&world, &m, &c, true)).unwrap();
    tape.ix(&world, "closeBookPrivate", &close_args(Some(validator)));
    tape.espl(&meta, &[undelegate(c.keeper, USDC)]);
    // close_book's release form, then its retry form a minute later.
    let meta = world.env.send_payer(close_book_again_ix(&world, &m, &c, broker::auction::RELEASE)).unwrap();
    tape.ix(&world, "closeBookPrivate", &[close_args(Some(validator)), vec![("release", "true".into())]].concat());
    tape.espl(&meta, &[undelegate(c.keeper, USDC)]);
    world.advance(COMMIT_RETRY_SECONDS);
    world.env.send_payer(close_book_again_ix(&world, &m, &c, broker::auction::RETRY)).unwrap();
    tape.ix(&world, "closeBookPrivate", &[close_args(Some(validator)), vec![("retry", "true".into())]].concat());
    world.env.leave_rollup(&[c.book]);
    world.env.mock_undelegate(&c.book, &[BOOK_SEED, c.listing.as_ref()]).unwrap();
    install_eata(&mut world, &c.keeper, &USDC, 0);
    let meta = world.env.send_payer(close_book_ix(&world, &m, &c, false)).unwrap();
    tape.ix(&world, "closeBookPrivate", &close_args(None));
    tape.espl(&meta, &[close(c.keeper, USDC)]);

    format!(
        "{{\n  \"programId\": \"{ID}\",\n  \"instructions\": [\n{}\n  ],\n  \"espl\": [\n{}\n  ]\n}}\n",
        tape.instructions.join(",\n"),
        tape.espl.join(",\n")
    )
}

#[test]
fn private_client_fixture_is_current() {
    let json = record_private_sale();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../clients/broker/fixtures/private.json");
    if std::env::var("GENERATE_FIXTURES").is_ok() {
        std::fs::write(&path, json).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&path).expect("run with GENERATE_FIXTURES=1 first");
    assert!(committed == json, "clients/broker/fixtures/private.json is stale: rerun with GENERATE_FIXTURES=1");
}
