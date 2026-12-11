#![cfg(all(feature = "runtime-tests", not(feature = "per")))]
//! Rollup mode in LiteSVM: the payer, a listing and its book are delegated,
//! the reference board is an ephemeral account, `settle` commits the listing
//! back with `withdraw_listing` as the action that follows, and a book
//! leaves in two steps.
//!
//! LiteSVM has neither a rollup nor the Magic program, so:
//!
//! * Delegation runs against the REAL delegation program when its binary is
//!   found (`DLP_SO`, or `target/deploy/dlp.so` here or in rollup-kit), and
//!   those tests print a notice and pass when it is not. The same checks
//!   run against rollup-kit's mock delegation program, always.
//! * Commits and the ephemeral board go to rollup-kit's mock Magic program,
//!   which records what it was sent. Each recorded call is compared with
//!   the official crate's own serialisation.
//! * The test moves accounts between the rollup's view and mainnet's
//!   (`enter_rollup`, `leave_rollup`), has the mock delegation program make
//!   the undelegate callback, and runs the scheduled action itself.
//!
//! What this does not show: anything a real rollup does with a scheduled
//! intent. And one thing it cannot show at all: these tests keep the
//! listing's tokens in ordinary SPL token accounts, which one ledger lets
//! every instruction write. A real rollup writes only delegated accounts,
//! so there the tokens must be in the rollup too: the `per` build's
//! ephemeral token accounts (`runtime_sealed.rs`, against recorders).

mod common;
use common::*;
use rollup_kit::magicblock::{
    ephemeral_rent, fee_vault_address, ACTION_COMPUTE_UNITS, ACTION_ESCROW_INDEX,
};
use rollup_kit_test::magic::args::{
    ActionArgs, BaseActionArgs, CommitAndUndelegateArgs, CommitTypeArgs, MagicIntentBundleArgs,
    ShortAccountMeta, UndelegateTypeArgs,
};

const BLOCK: u64 = 400 * TOKEN;

#[derive(Clone, Copy, PartialEq)]
enum Dlp {
    Real,
    Mock,
}

/// The program, a delegation program and the mock Magic program; nothing
/// initialised. `None` when the real binary is asked for and missing.
fn world(dlp: Dlp) -> Option<World> {
    let mut world = World::new();
    match dlp {
        Dlp::Real => {
            if !world.env.load_delegation_program() {
                eprintln!(
                    "skipped: no delegation program binary (set DLP_SO, see rollup-kit README)"
                );
                return None;
            }
        }
        Dlp::Mock => world.env.load_mock_delegation_program(),
    }
    world.env.load_mock_magic_program();
    Some(world)
}

fn buffer_of(account: &Address) -> Address {
    pda(&[b"buffer", account.as_ref()])
}

fn pk(address: &Address) -> magic::Pubkey {
    magic::Pubkey::new_from_array(address.to_bytes())
}

fn schedule(bundle: MagicIntentBundleArgs) -> Vec<u8> {
    bincode::serialize(&MagicBlockInstruction::ScheduleIntentBundle(bundle)).unwrap()
}

fn seen(call: &MagicCall) -> Vec<(Address, bool, bool)> {
    call.accounts
        .iter()
        .map(|a| (a.address, a.is_signer, a.is_writable))
        .collect()
}

/// What the Magic program must see as accounts 0..3 of every commit.
fn assert_commit_accounts(call: &MagicCall) {
    let [payer, context, vault, ..] = &call.accounts[..] else {
        panic!("a commit has at least three accounts");
    };
    assert_eq!(
        (payer.address, payer.is_signer, payer.is_writable, payer.owner),
        (payer_pda(), true, true, ID),
        "the program's payer signs and pays, as the rollup shows it"
    );
    assert_eq!((context.address, context.is_writable), (MAGIC_CONTEXT, true));
    assert_eq!(
        (vault.address, vault.is_writable),
        (fee_vault_address(&VALIDATOR), true)
    );
}

fn init_delegates_the_payer(dlp: Dlp) {
    let Some(mut world) = world(dlp) else { return };
    world
        .init(VALIDATOR, bid_mode::DIRECT, 0)
        .expect("init_config in rollup mode");
    assert!(world.env.is_delegated(&payer_pda()), "the payer is delegated");
    assert_eq!(world.env.owner(&config()), Some(ID), "the config stays on mainnet");
    assert!(!world.env.exists(&buffer_of(&payer_pda())));
    let state = world.env.get::<Config>(&config());
    assert!(state.rollup() && state.validator == VALIDATOR);
    // Delegation keeps the account's bytes, and the payer carries what the
    // reference board will cost it in the rollup.
    let payer = world.env.get::<Payer>(&payer_pda());
    assert_eq!((payer.disc, payer.commits), (*b"BRKPAYER", 0));
    let rent = world
        .env
        .svm
        .minimum_balance_for_rent_exemption(size_of::<Payer>());
    assert_eq!(
        world.env.lamports(&payer_pda()),
        rent + ephemeral_rent(size_of::<RefBoard>())
    );
}

#[test]
fn init_delegates_the_payer_to_the_real_delegation_program() {
    init_delegates_the_payer(Dlp::Real);
}

#[test]
fn init_delegates_the_payer_to_the_mock_delegation_program() {
    init_delegates_the_payer(Dlp::Mock);
}

#[test]
fn init_in_rollup_mode_needs_the_delegation_tail() {
    let Some(mut world) = world(Dlp::Mock) else { return };
    let data = World::init_data(VALIDATOR, &world.reporter.pubkey(), bid_mode::DIRECT, 0);
    let head = world.init_accounts();
    assert_err(
        world.env.send_payer(world.env.ix(data.clone(), head.clone())),
        ProgramError::NotEnoughAccountKeys,
    );
    let tail = world.env.delegation_tail(&payer_pda());
    for (index, wrong) in [(0, w(config())), (3, r(SYSTEM)), (4, r(SYSTEM))] {
        let mut bad = tail.clone();
        bad[index] = wrong;
        let accounts = head.iter().cloned().chain(bad).collect();
        assert_err(
            world.env.send_payer(world.env.ix(data.clone(), accounts)),
            KitError::MagicBlockInvalidAccount,
        );
    }
    assert!(!world.env.exists(&config()), "nothing was left behind");
}

/// Rollup mode with the payer shown as the rollup shows it, the reference
/// board created there, a fresh quote, and a mandate with a listed block.
fn listed(dlp: Dlp) -> Option<(World, Keypair, Address, Address)> {
    let mut world = world(dlp)?;
    world.init(VALIDATOR, bid_mode::DIRECT, 0).unwrap();
    world.env.enter_rollup(&[payer_pda()]);
    world.init_ref().expect("init_ref in rollup mode");
    world.post(Quote::new());
    let (owner, m) = world.owner_with_mandate(11, Terms::default());
    let l = world.list(&m, BLOCK, 5);
    Some((world, owner, m, l))
}

/// The same with the listing and its book delegated and shown as the rollup
/// shows them, and the auction open.
fn in_rollup(dlp: Dlp) -> Option<(World, Keypair, Address, Address)> {
    let (mut world, owner, m, l) = listed(dlp)?;
    let agent = world.agent.insecure_clone();
    world
        .delegate_as(&agent, &m, &l)
        .expect("delegate_listing");
    world.env.enter_rollup(&[l, book(&l)]);
    world.open(&m, &l);
    Some((world, owner, m, l))
}

#[test]
fn the_reference_board_is_an_ephemeral_account_in_rollup_mode() {
    let Some(mut world) = world(Dlp::Mock) else { return };
    world.init(VALIDATOR, bid_mode::DIRECT, 0).unwrap();
    world.env.enter_rollup(&[payer_pda()]);

    // Only with the real vault and the Magic program.
    let reporter = world.reporter.insecure_clone();
    world.env.stage_ephemeral(ref_board(), size_of::<RefBoard>());
    let good = world.init_ref_ix(&reporter.pubkey(), REF_NONCE);
    for (index, wrong) in [(5, w(config())), (6, r(SYSTEM))] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send(bad, &[&reporter]), KitError::MagicBlockInvalidAccount);
    }

    let meta = world.env.send(good, &[&reporter]).expect("init_ref in rollup mode");
    let calls = magic_calls(&meta);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].instruction(),
        MagicBlockInstruction::CreateEphemeralAccount {
            data_len: size_of::<RefBoard>() as u32
        }
    );
    // The payer sponsors it; both sign with their seeds.
    assert_eq!(
        seen(&calls[0]),
        [
            (payer_pda(), true, true),
            (ref_board(), true, true),
            (MAGIC_VAULT, false, true)
        ]
    );
    assert_eq!(world.env.owner(&ref_board()), Some(ID));
    assert_eq!(world.env.get::<Payer>(&payer_pda()).ref_nonce, REF_NONCE, "the payer keeps the board's nonce");
    world.post(Quote::new());
    assert_eq!(
        world.env.get::<RefBoard>(&ref_board()).slots[0].slot.value,
        PX as i64
    );
}

/// The board is at `["ref", nonce]`, a nonce the reporter picks and the
/// payer keeps, so nobody knows its address before `init_ref` runs: the
/// fixed `["ref"]` it had could be blocked for good by funding it on Solana
/// (ef7c158). Funding that old address now changes nothing. An address
/// someone did fund (the test plays a stranger who guessed the nonce) is
/// refused with `AddressTaken` and nothing is kept, and the next nonce makes
/// the board.
#[test]
fn the_board_is_made_at_a_nonce_nobody_can_block() {
    let Some(mut world) = world(Dlp::Mock) else { return };
    world.init(VALIDATOR, bid_mode::DIRECT, 0).unwrap();
    world.env.enter_rollup(&[payer_pda()]);
    world.env.squat(pda(&[REF_SEED]));
    let (taken, reporter) = ([1; 8], world.reporter.insecure_clone());
    world.env.squat(ref_at(&taken));
    assert_err(world.init_ref_at(&reporter, taken), KitError::AddressTaken);
    assert_eq!(world.env.get::<Payer>(&payer_pda()).ref_nonce, [0; 8], "a refusal keeps nothing");
    assert_eq!(world.env.owner(&ref_at(&taken)), Some(SYSTEM), "nothing was created there");
    // All zeros means "no board yet", so it is no nonce.
    assert_err(world.init_ref_at(&reporter, [0; 8]), KitError::InvalidValue);
    world.init_ref().expect("the board at a fresh nonce");
    assert_eq!(world.env.get::<Payer>(&payer_pda()).ref_nonce, REF_NONCE);
    world.post(Quote::new());
    let (owner, m) = world.owner_with_mandate(11, Terms::default());
    let l = world.list(&m, BLOCK, 5);
    let agent = world.agent.insecure_clone();
    world.delegate_as(&agent, &m, &l).unwrap();
    world.env.enter_rollup(&[l, book(&l)]);
    world.open(&m, &l);
    assert!(world.book_state(&l).reserve_px > 0, "the auction opened on it");
    let _ = owner;
}

fn a_listing_and_its_book_are_delegated(dlp: Dlp) {
    let Some((mut world, owner, m, l)) = listed(dlp) else { return };
    let agent = world.agent.insecure_clone();
    assert_err(world.delegate_as(&owner, &m, &l), Error::Unauthorized);
    let before = (world.env.data(&l), world.env.data(&book(&l)));
    world.delegate_as(&agent, &m, &l).expect("delegate_listing");
    assert!(world.env.is_delegated(&l) && world.env.is_delegated(&book(&l)));
    assert!(!world.env.exists(&buffer_of(&l)) && !world.env.exists(&buffer_of(&book(&l))));
    // The same bytes, with the delegated flag set.
    let (listing_state, book_state) = (world.listing_state(&l), world.book_state(&l));
    assert_eq!((listing_state.delegated, book_state.delegated), (1, 1));
    assert_eq!(listing_state.block_qty, BLOCK);
    assert_eq!(world.env.data(&l).len(), before.0.len());
    assert_eq!(world.env.data(&book(&l)).len(), before.1.len());
    // The mandate and its vaults never leave mainnet.
    assert_eq!(world.env.owner(&m), Some(ID));
    assert_eq!(world.env.owner(&vault(&m, &MINT)), Some(TOKEN_PROGRAM));
    // Mainnet cannot write what the rollup holds.
    assert_err(world.delegate_as(&agent, &m, &l), KitError::InvalidAccount);
    world.env.set_time(world.listing_state(&l).deadline);
    assert_err(world.clear(&m, &l), KitError::InvalidAccount);
    let bob = world.wallet(21, 0, 1_000 * USD);
    assert_err(world.bid(&bob, &l, PX, 100 * TOKEN), KitError::InvalidAccount);
    assert_err(world.withdraw(&m, &l), KitError::InvalidAccount);
}

#[test]
fn a_listing_and_its_book_are_delegated_to_the_real_delegation_program() {
    a_listing_and_its_book_are_delegated(Dlp::Real);
}

#[test]
fn a_listing_and_its_book_are_delegated_to_the_mock_delegation_program() {
    a_listing_and_its_book_are_delegated(Dlp::Mock);
}

#[test]
fn delegating_needs_both_tails_and_an_auction_that_has_not_started() {
    let Some((mut world, _owner, m, l)) = listed(Dlp::Mock) else { return };
    let agent = world.agent.insecure_clone();
    let head = [
        ws(agent.pubkey()),
        r(config()),
        r(m),
        w(l),
        w(book(&l)),
        r(SYSTEM),
    ];
    let first = world.env.delegation_tail(&l);
    let second = world.env.delegation_tail(&book(&l));
    let send = |world: &mut World, tails: Vec<AccountMeta>| {
        let accounts = head.iter().cloned().chain(tails).collect();
        world
            .env
            .send(world.env.ix(vec![DELEGATE_LISTING], accounts), &[&agent])
    };
    assert_err(send(&mut world, vec![]), ProgramError::NotEnoughAccountKeys);
    assert_err(
        send(&mut world, first.clone()),
        ProgramError::NotEnoughAccountKeys,
    );
    // The two tails the wrong way round: each buffer belongs to the other.
    let swapped = second.iter().cloned().chain(first.clone()).collect();
    assert_err(send(&mut world, swapped), KitError::MagicBlockInvalidAccount);
    assert_eq!(world.env.owner(&l), Some(ID), "a refused delegation changes nothing");
    assert_eq!(world.listing_state(&l).delegated, 0);

    // Once the auction is open (one ledger lets the test do that here) the
    // listing stays where it is.
    world.open(&m, &l);
    let both = first.into_iter().chain(second).collect();
    assert_err(send(&mut world, both), Error::AuctionClosed);
}

/// An auction in the rollup with bob (300 at 1.10) and carol (400 at 1.20),
/// cleared and settled. Returns the world with the settle call recorded and
/// the listing shown as mainnet shows it: still held by the delegation
/// program.
fn settled(dlp: Dlp) -> Option<(World, Address, Address, Keypair, Keypair, MagicCall)> {
    let (mut world, _owner, m, l) = in_rollup(dlp)?;
    let bob = world.wallet(21, 0, 1_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    world.bid(&bob, &l, 1_100_000, 300 * TOKEN).unwrap();
    world.bid(&carol, &l, 1_200_000, BLOCK).unwrap();
    world.env.set_time(world.listing_state(&l).deadline);
    world.clear(&m, &l).unwrap();

    let meta = world.settle(&m, &l).expect("settle in rollup mode");
    let calls = magic_calls(&meta);
    assert_eq!(calls.len(), 1, "one intent");
    let call = calls[0].clone();
    assert_commit_accounts(&call);
    assert_eq!(call.accounts.len(), 4);
    let member = &call.accounts[3];
    assert_eq!(
        (member.address, member.is_writable, member.owner),
        (l, true, ID)
    );
    let action_accounts = [
        (m, true),
        (l, true),
        (vault(&m, &MINT), true),
        (vault(&m, &USDC), true),
        (block_t(&l), true),
        (proceeds(&l), true),
        (world.agent.pubkey(), true),
        (TOKEN_PROGRAM, false),
    ];
    let expected = schedule(MagicIntentBundleArgs {
        commit_and_undelegate: Some(CommitAndUndelegateArgs {
            commit_type: CommitTypeArgs::Standalone(vec![3]),
            undelegate_type: UndelegateTypeArgs::WithBaseActions {
                base_actions: vec![BaseActionArgs {
                    args: ActionArgs {
                        escrow_index: ACTION_ESCROW_INDEX,
                        data: vec![WITHDRAW_LISTING],
                    },
                    compute_units: ACTION_COMPUTE_UNITS,
                    escrow_authority: 0,
                    destination_program: pk(&ID),
                    accounts: action_accounts
                        .iter()
                        .map(|(address, is_writable)| ShortAccountMeta {
                            pubkey: pk(address),
                            is_writable: *is_writable,
                        })
                        .collect(),
                }],
            },
        }),
        ..Default::default()
    });
    assert_eq!(call.data, expected, "the bytes the official crate writes");
    assert_eq!(call.undelegated(), [l]);
    assert!(call.committed().is_empty());
    // The scheduled action is the instruction a client would build.
    assert_eq!(call.actions(), [world.withdraw_ix(&m, &l)]);

    let state = world.listing_state(&l);
    assert_eq!(
        (state.status, state.proceeds, state.committed_at),
        (listing_status::SETTLED, 480 * USD, world.now())
    );
    assert_eq!(world.env.get::<Payer>(&payer_pda()).commits, 1);
    assert_eq!(world.tokens(&carol.pubkey()), BLOCK);
    world.env.leave_rollup(&[l]);
    Some((world, m, l, bob, carol, call))
}

#[test]
fn settle_commits_the_listing_with_the_real_delegation_program_loaded() {
    settled(Dlp::Real);
}

#[test]
fn the_whole_life_of_a_block_sale_in_rollup_mode() {
    let Some((mut world, m, l, bob, _carol, call)) = settled(Dlp::Mock) else {
        return;
    };
    // The commit landed, but mainnet has not handed the listing back: the
    // action cannot run yet, and nothing has reached the mandate.
    assert!(world.env.run_actions(&call).is_err());
    assert_eq!(world.mandate_state(&m).qty_sold, 0);

    // The delegation program undelegates: it calls back into the program,
    // which takes the listing back with the committed bytes.
    let committed = world.env.data(&l);
    let n = 0u32.to_le_bytes();
    world
        .env
        .mock_undelegate(&l, &[LISTING_SEED, m.as_ref(), &n])
        .expect("the undelegate callback");
    assert_eq!(world.env.owner(&l), Some(ID));
    assert_eq!(world.env.data(&l), committed);

    world.env.run_actions(&call).expect("the scheduled action");
    let state = world.mandate_state(&m);
    assert_eq!(
        (state.qty_sold, state.proceeds, state.status, state.live),
        (BLOCK, 480 * USD, mandate_status::WORKING, 0)
    );
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 600 * TOKEN);
    assert_eq!(world.env.token_balance(&vault(&m, &USDC)), 480 * USD);
    // The action is not atomic with the commit: a second run, by the
    // validator or by anyone, changes nothing.
    world.env.run_actions(&call).unwrap();
    world.withdraw(&m, &l).unwrap();
    let again = world.mandate_state(&m);
    assert_eq!((again.qty_sold, again.proceeds), (BLOCK, 480 * USD));

    // The book is still in the rollup with the loser's lock in it.
    assert_err(world.close_book(&m, &l), Error::BookNotEmpty);
    world.refund(&l, &bob.pubkey()).unwrap();
    assert_eq!(world.usdc(&bob.pubkey()), 1_000 * USD);

    // First call, in the rollup: commit and hand the book back.
    let meta = world.close_book(&m, &l).expect("close_book in the rollup");
    let calls = magic_calls(&meta);
    assert_eq!(calls.len(), 1);
    assert_commit_accounts(&calls[0]);
    assert_eq!(
        calls[0].data,
        schedule(MagicIntentBundleArgs {
            commit_and_undelegate: Some(CommitAndUndelegateArgs {
                commit_type: CommitTypeArgs::Standalone(vec![3]),
                undelegate_type: UndelegateTypeArgs::Standalone,
            }),
            ..Default::default()
        })
    );
    assert_eq!(calls[0].undelegated(), [book(&l)]);
    assert!(calls[0].actions().is_empty());
    let book_state = world.book_state(&l);
    assert_eq!(
        (book_state.released, book_state.reserve_px, book_state.count),
        (1, 0, 0),
        "what reaches mainnet holds nothing derived from the reference"
    );
    assert_eq!(world.env.get::<Payer>(&payer_pda()).commits, 2);
    assert!(world.env.exists(&book(&l)), "nothing is closed in the rollup");

    // Second call, on mainnet, once the book is back.
    world.env.leave_rollup(&[book(&l)]);
    assert_err(world.close_book(&m, &l), KitError::InvalidAccount);
    world
        .env
        .mock_undelegate(&book(&l), &[BOOK_SEED, l.as_ref()])
        .expect("the undelegate callback");
    let meta = world.close_book(&m, &l).expect("close_book on mainnet");
    assert!(magic_calls(&meta).is_empty(), "no second commit");
    assert!(!world.env.exists(&book(&l)) && !world.env.exists(&escrow(&l)));
}

#[test]
fn a_dropped_action_is_recovered_by_anyone() {
    let Some((mut world, m, l, _bob, _carol, _call)) = settled(Dlp::Mock) else {
        return;
    };
    let n = 0u32.to_le_bytes();
    world
        .env
        .mock_undelegate(&l, &[LISTING_SEED, m.as_ref(), &n])
        .unwrap();
    // The listing is back and the action never ran.
    assert_eq!(world.mandate_state(&m).proceeds, 0);
    let stranger = world.env.funded(Keypair::new());
    let ix = world.withdraw_ix(&m, &l);
    world.env.send(ix, &[&stranger]).unwrap();
    assert_eq!(world.mandate_state(&m).proceeds, 480 * USD);
}

#[test]
fn a_commit_that_never_landed_can_be_scheduled_again_a_minute_later() {
    let Some((mut world, m, l, _bob, carol, _call)) = settled(Dlp::Mock) else {
        return;
    };
    // Still in the rollup: the commit did not land.
    world.env.enter_rollup(&[l]);
    assert_err(world.settle(&m, &l), Error::NotCleared);
    world.advance(COMMIT_RETRY_SECONDS - 1);
    assert_err(world.settle(&m, &l), Error::NotCleared);
    assert_eq!(world.env.get::<Payer>(&payer_pda()).commits, 1);

    world.advance(1);
    let meta = world.settle(&m, &l).expect("the commit, scheduled again");
    let calls = magic_calls(&meta);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].undelegated(), [l]);
    assert_eq!(calls[0].actions(), [world.withdraw_ix(&m, &l)]);
    assert_eq!(world.env.get::<Payer>(&payer_pda()).commits, 2);
    // Nothing moved a second time.
    assert_eq!(world.tokens(&carol.pubkey()), BLOCK);
    assert_eq!(world.usdc(&carol.pubkey()), 520 * USD);
    assert_eq!(world.env.token_balance(&proceeds(&l)), 480 * USD);
    // And not again straight away.
    assert_err(world.settle(&m, &l), Error::NotCleared);
}

/// The same for the book: close_book's first call in the rollup schedules
/// its commit, and its retry form schedules it again a minute after the
/// last if the book is still in the rollup. Without it every later call took
/// the path for mainnet and the book stayed in the rollup for good.
#[test]
fn a_books_commit_that_never_landed_can_be_scheduled_again_a_minute_later() {
    let Some((mut world, m, l, bob, _carol, _call)) = settled(Dlp::Mock) else {
        return;
    };
    world.refund(&l, &bob.pubkey()).unwrap();
    world.close_book(&m, &l).expect("close_book in the rollup");
    let retry = |world: &World| {
        let mut accounts = vec![
            r(config()),
            w(payer_pda()),
            r(m),
            r(l),
            w(book(&l)),
            w(escrow(&l)),
            r(vault(&m, &USDC)),
            r(world.agent.pubkey()),
            r(TOKEN_PROGRAM),
        ];
        accounts.extend(commit_tail(&VALIDATOR));
        world.env.ix(vec![CLOSE_BOOK, broker::auction::RETRY], accounts)
    };
    world.advance(COMMIT_RETRY_SECONDS - 1);
    assert_err(world.env.send_payer(retry(&world)), Error::NotCleared);
    world.advance(1);
    let meta = world.env.send_payer(retry(&world)).expect("the book's commit, scheduled again");
    assert_eq!(magic_calls(&meta)[0].undelegated(), [book(&l)]);
    assert_eq!(world.book_state(&l).released_at, world.now());
    assert_err(world.env.send_payer(retry(&world)), Error::NotCleared);
}

#[test]
fn an_unsold_listing_in_the_rollup_comes_back_the_same_way() {
    let Some((mut world, _owner, m, l)) = in_rollup(Dlp::Mock) else {
        return;
    };
    let bob = world.wallet(21, 0, 1_000 * USD);
    world.bid(&bob, &l, 900_000, 100 * TOKEN).unwrap();
    world.env.set_time(world.listing_state(&l).deadline);
    world.clear(&m, &l).unwrap();
    assert_eq!(world.listing_state(&l).status, listing_status::UNSOLD);
    let meta = world.settle(&m, &l).unwrap();
    let call = magic_calls(&meta).remove(0);
    assert_eq!(call.undelegated(), [l]);
    world.env.leave_rollup(&[l]);
    let n = 0u32.to_le_bytes();
    world
        .env
        .mock_undelegate(&l, &[LISTING_SEED, m.as_ref(), &n])
        .unwrap();
    world.env.run_actions(&call).unwrap();
    assert_eq!(world.env.token_balance(&vault(&m, &MINT)), 1_000 * TOKEN);
    let state = world.mandate_state(&m);
    assert_eq!((state.qty_sold, state.status), (0, mandate_status::WORKING));
    world.refund(&l, &bob.pubkey()).unwrap();
    assert_eq!(world.usdc(&bob.pubkey()), 1_000 * USD);
}

#[test]
fn a_wrong_commit_tail_is_refused() {
    let Some((mut world, _owner, m, l)) = in_rollup(Dlp::Mock) else {
        return;
    };
    world.env.set_time(world.listing_state(&l).deadline);
    world.clear(&m, &l).unwrap();
    let good = world.settle_ix(&m, &l);
    let (head, tail) = good.accounts.split_at(good.accounts.len() - 3);
    let send = |world: &mut World, tail: Vec<AccountMeta>| {
        let accounts = head.iter().cloned().chain(tail).collect();
        world.env.send_payer(world.env.ix(vec![SETTLE], accounts))
    };
    assert_err(send(&mut world, vec![]), ProgramError::NotEnoughAccountKeys);
    assert_err(
        send(&mut world, tail[..2].to_vec()),
        ProgramError::NotEnoughAccountKeys,
    );
    let other_vault = commit_tail(&[8; 32])[1].clone();
    for (index, wrong) in [
        (0, w(MAGIC_VAULT)),   // not the magic context
        (0, r(MAGIC_CONTEXT)), // the context, but read-only
        (1, other_vault),      // another validator's fee vault
        (2, r(SYSTEM)),        // not the Magic program
    ] {
        let mut bad = tail.to_vec();
        bad[index] = wrong;
        assert_err(send(&mut world, bad), KitError::MagicBlockInvalidAccount);
    }
    assert_eq!(
        world.listing_state(&l).status,
        listing_status::UNSOLD,
        "a refused settle changes nothing"
    );
    assert_eq!(world.env.get::<Payer>(&payer_pda()).commits, 0);
    send(&mut world, tail.to_vec()).expect("settle with the right tail");
}

#[test]
fn a_listing_that_was_never_delegated_ends_on_mainnet() {
    let Some((mut world, owner, m, l)) = listed(Dlp::Mock) else {
        return;
    };
    // The agent listed and went away. After the deadline anyone clears it,
    // unsold, and the block goes back without a commit.
    world.env.set_time(world.listing_state(&l).deadline);
    world.clear(&m, &l).unwrap();
    let meta = world.settle(&m, &l).unwrap();
    assert!(magic_calls(&meta).is_empty());
    world.withdraw(&m, &l).unwrap();
    let meta = world.close_book(&m, &l).unwrap();
    assert!(magic_calls(&meta).is_empty());
    world.close(&owner, &m).unwrap();
    assert_eq!(world.tokens(&owner.pubkey()), 1_000 * TOKEN);
    assert_eq!(world.env.get::<Payer>(&payer_pda()).commits, 0);
}

#[test]
fn the_callback_refuses_seeds_of_another_account() {
    let Some((mut world, m, l, _bob, _carol, _call)) = settled(Dlp::Mock) else {
        return;
    };
    let n = 0u32.to_le_bytes();
    let one = 1u32.to_le_bytes();
    for seeds in [
        vec![LISTING_SEED, m.as_ref(), &one[..]],
        vec![BOOK_SEED, l.as_ref()],
        vec![LISTING_SEED, m.as_ref()],
    ] {
        assert_err(
            world.env.mock_undelegate(&l, &seeds),
            KitError::MagicBlockInvalidAccount,
        );
    }
    assert!(world.env.is_delegated(&l), "still delegated");
    world
        .env
        .mock_undelegate(&l, &[LISTING_SEED, m.as_ref(), &n])
        .unwrap();
}
