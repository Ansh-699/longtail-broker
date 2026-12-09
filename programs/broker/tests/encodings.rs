//! The one MagicBlock call this program encodes itself
//! (`src/kit_gaps.rs`), byte for byte against the official crate's own
//! serialisation. Every other call goes through rollup-kit, which checks
//! its own.

use broker::kit_gaps::{encode_commit_and_undelegate_with_action, UNDELEGATE_ACTION_DATA_MAX};
use magic::args::{
    ActionArgs, BaseActionArgs, CommitAndUndelegateArgs, CommitTypeArgs, MagicIntentBundleArgs,
    ShortAccountMeta, UndelegateTypeArgs,
};
use magic::instruction::MagicBlockInstruction;
use magicblock_magic_program_api as magic;
use rollup_kit::magicblock::{
    ACTION_COMPUTE_UNITS, ACTION_ESCROW_INDEX, MAX_ACTION_ACCOUNTS, MAX_ACTION_DATA,
};
use rollup_kit::pinocchio::Address;

fn pk(address: &Address) -> magic::Pubkey {
    magic::Pubkey::new_from_array(address.to_bytes())
}

/// What the official crate writes for a commit of account 3 that hands it
/// back and then runs one action on mainnet.
fn official(destination: &Address, data: &[u8], accounts: &[(Address, bool)]) -> Vec<u8> {
    let bundle = MagicIntentBundleArgs {
        commit_and_undelegate: Some(CommitAndUndelegateArgs {
            commit_type: CommitTypeArgs::Standalone(vec![3]),
            undelegate_type: UndelegateTypeArgs::WithBaseActions {
                base_actions: vec![BaseActionArgs {
                    args: ActionArgs {
                        escrow_index: ACTION_ESCROW_INDEX,
                        data: data.to_vec(),
                    },
                    compute_units: ACTION_COMPUTE_UNITS,
                    escrow_authority: 0,
                    destination_program: pk(destination),
                    accounts: accounts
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
    };
    bincode::serialize(&MagicBlockInstruction::ScheduleIntentBundle(bundle)).unwrap()
}

fn ours(destination: &Address, data: &[u8], accounts: &[(Address, bool)]) -> Vec<u8> {
    let refs: Vec<(&Address, bool)> = accounts.iter().map(|(a, w)| (a, *w)).collect();
    let mut out = [0xAAu8; UNDELEGATE_ACTION_DATA_MAX];
    let len = encode_commit_and_undelegate_with_action(destination, data, &refs, &mut out)
        .expect("encodes");
    out[..len].to_vec()
}

fn addresses(count: usize) -> Vec<(Address, bool)> {
    (0..count)
        .map(|i| (Address::new_from_array([10 + i as u8; 32]), i % 2 == 0))
        .collect()
}

#[test]
fn commit_and_undelegate_with_an_action_matches_the_official_bytes() {
    let destination = Address::new_from_array([7; 32]);
    // What `settle` schedules: one opcode byte over eight accounts.
    let accounts = addresses(8);
    assert_eq!(
        ours(&destination, &[14], &accounts),
        official(&destination, &[14], &accounts)
    );
    // No data and no accounts, and the largest of both the kit allows.
    assert_eq!(
        ours(&destination, &[], &[]),
        official(&destination, &[], &[])
    );
    let most = addresses(MAX_ACTION_ACCOUNTS);
    let data = vec![0x5A; MAX_ACTION_DATA];
    let encoded = ours(&destination, &data, &most);
    assert_eq!(encoded, official(&destination, &data, &most));
    assert_eq!(
        encoded.len(),
        UNDELEGATE_ACTION_DATA_MAX,
        "the buffer is sized for exactly the largest call"
    );
}

#[test]
fn the_official_crate_reads_it_back_as_an_action_after_the_undelegation() {
    let destination = Address::new_from_array([7; 32]);
    let accounts = addresses(3);
    let decoded: MagicBlockInstruction =
        bincode::deserialize(&ours(&destination, &[14, 1, 2], &accounts)).unwrap();
    let MagicBlockInstruction::ScheduleIntentBundle(bundle) = decoded else {
        panic!("not a ScheduleIntentBundle");
    };
    assert!(bundle.commit.is_none() && bundle.commit_finalize.is_none());
    assert!(bundle.commit_finalize_and_undelegate.is_none());
    assert!(bundle.standalone_actions.is_empty());
    let both = bundle.commit_and_undelegate.expect("commit and undelegate");
    // The account is committed with nothing attached; the action hangs on
    // the undelegation, so it runs once the account is back with its
    // program.
    assert_eq!(both.commit_type, CommitTypeArgs::Standalone(vec![3]));
    let UndelegateTypeArgs::WithBaseActions { base_actions } = both.undelegate_type else {
        panic!("the undelegation carries no action");
    };
    assert_eq!(base_actions.len(), 1);
    assert_eq!(base_actions[0].args.data, [14, 1, 2]);
    assert_eq!(base_actions[0].destination_program, pk(&destination));
    assert_eq!(base_actions[0].accounts.len(), 3);
    assert!(base_actions[0].accounts[0].is_writable && !base_actions[0].accounts[1].is_writable);
}

#[test]
fn too_much_data_or_too_many_accounts_is_refused() {
    let destination = Address::new_from_array([7; 32]);
    let mut out = [0u8; UNDELEGATE_ACTION_DATA_MAX];
    let too_many = addresses(MAX_ACTION_ACCOUNTS + 1);
    let refs: Vec<(&Address, bool)> = too_many.iter().map(|(a, w)| (a, *w)).collect();
    assert!(encode_commit_and_undelegate_with_action(&destination, &[], &refs, &mut out).is_err());
    let data = vec![0; MAX_ACTION_DATA + 1];
    assert!(encode_commit_and_undelegate_with_action(&destination, &data, &[], &mut out).is_err());
}
