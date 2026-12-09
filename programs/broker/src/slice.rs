//! Slices: the agent swaps part of the remainder through the one allowed
//! swap program, and the program checks what came back.
//!
//! The route is the agent's: which accounts, what data. The mandate PDA
//! signs it, so the swap program can move the mandate's vaults. What it may
//! not do is checked afterwards, on the vaults themselves: exactly the
//! slice left the token vault, at least `qty * min_px` arrived in the USDC
//! vault, and nobody but the mandate can move or close either of them.

use core::{mem::MaybeUninit, slice::from_raw_parts};

use pinocchio::{
    cpi::{invoke_signed_with_bounds, Signer},
    error::ProgramError,
    instruction::{InstructionAccount, InstructionView},
    AccountView, Address, ProgramResult,
};
use rollup_kit::{account::now, seeds, Error as KitError, Reader};

use crate::{error::Error, state::*, token};

/// True when `out` USDC atoms for `qty` token atoms is at or above `min_px`.
pub fn meets_min(qty: u64, out: u64, min_px: u64) -> bool {
    u128::from(out) * u128::from(PX_SCALE) >= u128::from(qty) * u128::from(min_px)
}

/// 15 `slice_swap` (mainnet; the agent): `[agent (s), config, mandate (w),
/// vault_t (w), vault_usdc (w), swap_program, route accounts ..]`, data
/// `qty u64`, then the swap program's own instruction data.
///
/// The route accounts are passed to the swap program in order, at most
/// `MAX_ROUTE_ACCOUNTS`. The mandate account among them signs (read-only);
/// no other signature is passed on.
pub fn slice_swap(program_id: &Address, accounts: &[AccountView], data: &mut Reader) -> ProgramResult {
    let [agent, config, mandate, vault_t, vault_usdc, swap_program, route @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let qty = data.u64()?;
    let state = load_config(config, program_id)?;
    if state.pause != 0 {
        return Err(Error::Paused.into());
    }
    let m = load_mandate_mut(mandate, program_id)?;
    if !agent.is_signer() || agent.address().to_bytes() != m.agent {
        return Err(Error::Unauthorized.into());
    }
    match m.status {
        mandate_status::WORKING => {}
        mandate_status::CANCELLED => return Err(Error::MandateCancelled.into()),
        _ => return Err(Error::WrongStatus.into()),
    }
    let now = now()?;
    if now >= m.expiry {
        return Err(Error::MandateExpired.into());
    }
    if qty == 0 {
        return Err(Error::InvalidParameter.into());
    }
    if qty > m.max_slice_qty || qty > m.remaining() {
        return Err(Error::SliceTooLarge.into());
    }
    if now.saturating_sub(m.last_slice_at) < i64::from(m.min_gap) {
        return Err(Error::SliceTooSoon.into());
    }
    if state.swap_program == [0; 32] || swap_program.address().to_bytes() != state.swap_program {
        return Err(Error::BadSwapProgram.into());
    }
    if vault_t.address().to_bytes() != m.vault_t || vault_usdc.address().to_bytes() != m.vault_usdc
    {
        return Err(KitError::InvalidAccount.into());
    }
    let tokens_before = token::amount(vault_t)?;
    let usdc_before = token::amount(vault_usdc)?;

    let (owner_key, id, b) = (m.owner, m.id.to_le_bytes(), [m.bump]);
    let mandate_seeds = seeds!(MANDATE_SEED, &owner_key, &id, &b);
    call_route(
        swap_program.address(),
        mandate,
        route,
        data.0,
        &Signer::from(&mandate_seeds),
    )?;

    let taken = tokens_before.checked_sub(token::amount(vault_t)?);
    if taken != Some(qty) {
        return Err(Error::SliceMismatch.into());
    }
    let out = token::amount(vault_usdc)?
        .checked_sub(usdc_before)
        .ok_or(Error::MinOutNotMet)?;
    if !meets_min(qty, out, m.min_px) {
        return Err(Error::MinOutNotMet.into());
    }
    if !token::untouched(vault_t, mandate.address())?
        || !token::untouched(vault_usdc, mandate.address())?
    {
        return Err(Error::VaultTampered.into());
    }
    m.qty_sold = m
        .qty_sold
        .checked_add(qty)
        .ok_or(KitError::ArithmeticOverflow)?;
    m.proceeds = m
        .proceeds
        .checked_add(out)
        .ok_or(KitError::ArithmeticOverflow)?;
    m.last_slice_at = now;
    m.slices = m.slices.saturating_add(1);
    Ok(())
}

/// Calls the swap program with the route as given. Kept out of line: the
/// account arrays take most of a stack frame.
#[inline(never)]
fn call_route(
    swap_program: &Address,
    mandate: &AccountView,
    route: &[AccountView],
    data: &[u8],
    mandate_signer: &Signer,
) -> ProgramResult {
    if route.len() > MAX_ROUTE_ACCOUNTS {
        return Err(Error::InvalidParameter.into());
    }
    let mut metas = [const { MaybeUninit::<InstructionAccount>::uninit() }; MAX_ROUTE_ACCOUNTS];
    let mut views = [const { MaybeUninit::<&AccountView>::uninit() }; MAX_ROUTE_ACCOUNTS];
    for (index, account) in route.iter().enumerate() {
        let is_mandate = account.address() == mandate.address();
        metas[index].write(InstructionAccount::new(
            account.address(),
            account.is_writable() && !is_mandate,
            is_mandate,
        ));
        views[index].write(account);
    }
    // SAFETY: the first `route.len()` elements of both arrays were written
    // in the loop above.
    let (metas, views) = unsafe {
        (
            from_raw_parts(metas.as_ptr() as *const InstructionAccount, route.len()),
            from_raw_parts(views.as_ptr() as *const &AccountView, route.len()),
        )
    };
    invoke_signed_with_bounds::<MAX_ROUTE_ACCOUNTS, _>(
        &InstructionView {
            program_id: swap_program,
            accounts: metas,
            data,
        },
        views,
        core::slice::from_ref(mandate_signer),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_minimum_is_met_exactly_or_not_at_all() {
        // 2 tokens at a minimum of 1.5 USDC each: 3 USDC.
        assert!(meets_min(2_000_000_000, 3_000_000, 1_500_000));
        assert!(!meets_min(2_000_000_000, 2_999_999, 1_500_000));
        assert!(meets_min(2_000_000_000, 3_000_001, 1_500_000));
        // A slice whose minimum is a fraction of an atom needs the next
        // whole atom: 1,001 atoms at 1 USDC per token owe 1.001 atoms.
        assert!(!meets_min(1_001, 1, 1_000_000));
        assert!(meets_min(1_001, 2, 1_000_000));
        assert!(meets_min(1_000, 1, 1_000_000));
        // Nothing overflows at the extremes.
        assert!(!meets_min(u64::MAX, u64::MAX, u64::MAX));
        assert!(meets_min(u64::MAX, u64::MAX, PX_SCALE));
        assert!(meets_min(0, 0, u64::MAX));
    }
}
