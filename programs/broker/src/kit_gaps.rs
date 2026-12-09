//! What rollup-kit does not have yet. Listed in the build report as kit
//! gaps; move it into the kit and delete this file once it is there.
//!
//! * A commit-and-undelegate intent that carries an action to run on mainnet
//!   after the account is handed back. The kit has commit-with-action and
//!   commit-and-undelegate, but not the two together.
//!
//! The bytes are checked against `magicblock-magic-program-api` 0.10.1 in
//! `tests/encodings.rs`.

use pinocchio::{
    cpi::{invoke_signed_with_bounds, Signer},
    error::ProgramError,
    instruction::{InstructionAccount, InstructionView},
    AccountView, Address, ProgramResult,
};
use rollup_kit::{
    magicblock::{
        Commit, ACTION_COMPUTE_UNITS, ACTION_ESCROW_INDEX, MAGIC_PROGRAM_ID, MAX_ACTION_ACCOUNTS,
        MAX_ACTION_DATA,
    },
    Error as KitError,
};

/// `MagicBlockInstruction::ScheduleIntentBundle` bincode variant tag.
const SCHEDULE_INTENT_BUNDLE: u32 = 11;

pub const UNDELEGATE_ACTION_DATA_MAX: usize = 4
    + 2
    + 4
    + 8
    + 1
    + 4
    + 8
    + (1 + 8 + MAX_ACTION_DATA + 4 + 1 + 32 + 8 + MAX_ACTION_ACCOUNTS * 33)
    + 2
    + 8;

/// `ScheduleIntentBundle(MagicIntentBundleArgs { commit_and_undelegate:
/// Some(CommitAndUndelegateArgs { commit_type: Standalone([3]),
/// undelegate_type: WithBaseActions { base_actions: [BaseActionArgs { args:
/// ActionArgs { escrow_index, data }, compute_units, escrow_authority: 0,
/// destination_program, accounts }] } }), .. })`.
///
/// The action is attached to the undelegation, not the commit: its target
/// writes the account, so it must run after the account is back with its
/// program.
pub fn encode_commit_and_undelegate_with_action(
    destination: &Address,
    action_data: &[u8],
    action_accounts: &[(&Address, bool)],
    out: &mut [u8; UNDELEGATE_ACTION_DATA_MAX],
) -> Result<usize, ProgramError> {
    if action_data.len() > MAX_ACTION_DATA || action_accounts.len() > MAX_ACTION_ACCOUNTS {
        return Err(KitError::MagicBlockInvalidAccount.into());
    }
    out.fill(0);
    let mut at = 0;
    let mut put = |bytes: &[u8]| {
        out[at..at + bytes.len()].copy_from_slice(bytes);
        at += bytes.len();
    };
    put(&SCHEDULE_INTENT_BUNDLE.to_le_bytes());
    put(&[0, 1]); // commit: None, commit_and_undelegate: Some
    put(&0u32.to_le_bytes()); // CommitTypeArgs::Standalone
    put(&1u64.to_le_bytes());
    put(&[3]); // committed account index
    put(&1u32.to_le_bytes()); // UndelegateTypeArgs::WithBaseActions
    put(&1u64.to_le_bytes()); // one base action
    put(&[ACTION_ESCROW_INDEX]);
    put(&(action_data.len() as u64).to_le_bytes());
    put(action_data);
    put(&ACTION_COMPUTE_UNITS.to_le_bytes());
    put(&[0]); // escrow_authority: the payer
    put(destination.as_ref());
    put(&(action_accounts.len() as u64).to_le_bytes());
    for (address, writable) in action_accounts {
        put(address.as_ref());
        put(&[*writable as u8]);
    }
    put(&[0, 0]); // commit_finalize, commit_finalize_and_undelegate: None
    put(&0u64.to_le_bytes()); // standalone_actions: empty
    Ok(at)
}

/// Schedules a commit of `member` that hands it back to this program on
/// mainnet and then calls `destination` there with `action_data` over
/// `action_accounts` (`(address, writable)`).
///
/// The action is not atomic with the commit or the undelegation: its target
/// must be permissionless and idempotent, so anyone can send it again.
pub fn commit_and_undelegate_with_action(
    commit: &Commit,
    member: &AccountView,
    payer_signer: &Signer,
    destination: &Address,
    action_data: &[u8],
    action_accounts: &[(&Address, bool)],
) -> ProgramResult {
    let mut data = [0u8; UNDELEGATE_ACTION_DATA_MAX];
    let len = encode_commit_and_undelegate_with_action(
        destination,
        action_data,
        action_accounts,
        &mut data,
    )?;
    let metas = [
        InstructionAccount::writable_signer(commit.payer.address()),
        InstructionAccount::writable(commit.magic_context.address()),
        InstructionAccount::writable(commit.fee_vault.address()),
        InstructionAccount::writable(member.address()),
    ];
    invoke_signed_with_bounds::<4, _>(
        &InstructionView {
            program_id: &MAGIC_PROGRAM_ID,
            accounts: &metas,
            data: &data[..len],
        },
        &[commit.payer, commit.magic_context, commit.fee_vault, member],
        core::slice::from_ref(payer_signer),
    )
}
