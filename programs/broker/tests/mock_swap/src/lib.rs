//! Test stand-in for a swap venue, loaded in LiteSVM as the mandate's
//! allowed swap program. It is NOT a swap program: it moves exactly what
//! its instruction data says, so a test decides the price, and it can
//! misbehave on request to show what `slice_swap` refuses.
//!
//! Accounts: `[authority (s), source (w), destination (w), pool_t (w),
//! pool_usdc (w), pool_authority, token_program, extra]`. `pool_authority`
//! is this program's PDA `["pool"]`, the owner of both pool token accounts.
//! `extra` is only read by the misbehaving modes.
//!
//! Data: `amount_in u64, amount_out u64, mode u8`:
//! * 0: take `amount_in` from `source` into `pool_t`, pay `amount_out` from
//!   `pool_usdc` into `destination`.
//! * 1: the same, then approve `extra` as a delegate over `source`.
//! * 2: the same, then make `extra` the close authority of `destination`.
//! * 3: the same, then make `extra` the owner of `source`.
//! * 4: the same, with `source` and `destination` the other way round for
//!   the payment: it pays `amount_out` out of `destination` to `extra`
//!   (drains the USDC vault instead of filling it).
#![cfg_attr(target_os = "solana", no_std)]

use pinocchio::{
    cpi::{Seed, Signer},
    error::ProgramError,
    AccountView, Address, ProgramResult,
};
use pinocchio_token::instructions::{Approve, AuthorityType, SetAuthority, Transfer};

pinocchio::program_entrypoint!(process_instruction);
pinocchio::no_allocator!();
pinocchio::nostd_panic_handler!();

pub const POOL_SEED: &[u8] = b"pool";

fn process_instruction(
    program_id: &Address,
    accounts: &mut [AccountView],
    data: &[u8],
) -> ProgramResult {
    let accounts: &[AccountView] = accounts;
    let [authority, source, destination, pool_t, pool_usdc, pool_authority, _token, extra, ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let (Some(amount_in), Some(amount_out), Some(&mode)) = (
        data.get(0..8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes),
        data.get(8..16).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes),
        data.get(16),
    ) else {
        return Err(ProgramError::InvalidInstructionData);
    };
    if !authority.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let (expected, bump) = Address::find_program_address(&[POOL_SEED], program_id);
    if *pool_authority.address() != expected {
        return Err(ProgramError::InvalidSeeds);
    }
    let bump = [bump];
    let seeds = [Seed::from(POOL_SEED), Seed::from(&bump[..])];
    let pool_signer = [Signer::from(&seeds)];

    Transfer::<&AccountView>::new(source, pool_t, authority, amount_in).invoke()?;
    if mode == 4 {
        return Transfer::<&AccountView>::new(destination, extra, authority, amount_out).invoke();
    }
    Transfer::<&AccountView>::new(pool_usdc, destination, pool_authority, amount_out)
        .invoke_signed(&pool_signer)?;
    match mode {
        0 => Ok(()),
        1 => Approve::<&AccountView>::new(source, extra, authority, u64::MAX).invoke(),
        2 => SetAuthority::<&AccountView>::new(
            destination,
            authority,
            AuthorityType::CloseAccount,
            Some(extra.address()),
        )
        .invoke(),
        3 => SetAuthority::<&AccountView>::new(
            source,
            authority,
            AuthorityType::AccountOwner,
            Some(extra.address()),
        )
        .invoke(),
        _ => Err(ProgramError::InvalidInstructionData),
    }
}
