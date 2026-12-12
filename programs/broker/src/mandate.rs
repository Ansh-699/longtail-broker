//! The mandate: what the owner agreed to sell, the limits the agent works
//! inside, and the two vaults. Mainnet only.
//!
//! Tokens enter the token vault in `create_mandate` and leave the vaults
//! for a wallet only in `close_mandate`, to the owner.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};
use rollup_kit::{
    account::{bytes_mut, create_pda, init_header, now, Layout},
    seeds, Error as KitError, Reader,
};

use crate::{error::Error, state::*, token};

/// 2 `create_mandate` (mainnet; the owner): `[owner (s,w), config, mandate
/// (w), mint, usdc_mint, vault_t (w), vault_usdc (w), owner_token (w),
/// token_program, system_program]`, data `id u64, agent [32], qty_total u64,
/// min_px u64, max_slice_qty u64, min_gap u32, expiry i64`.
///
/// Creates the mandate and its two vaults and moves `qty_total` from
/// `owner_token` into the token vault. Classic SPL mints only.
pub fn create_mandate(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [owner, config, mandate, mint, usdc_mint, vault_t, vault_usdc, owner_token, token_program, _system, ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let id = data.u64()?;
    let agent = data.key()?;
    let qty_total = data.u64()?;
    let min_px = data.u64()?;
    let max_slice_qty = data.u64()?;
    let min_gap = data.u32()?;
    let expiry = data.i64()?;
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let state = load_config(config, program_id)?;
    if state.pause != 0 {
        return Err(Error::Paused.into());
    }
    crate::config::require_custody(state.rollup())?;
    let now = now()?;
    if qty_total == 0
        || min_px == 0
        || agent == [0; 32]
        || expiry <= now
        || expiry > now.saturating_add(MAX_MANDATE_SECONDS)
    {
        return Err(Error::InvalidParameter.into());
    }
    token::check_program(token_program)?;
    token::check_mint(mint)?;
    token::check_mint(usdc_mint)?;
    let mint_key = mint.address().to_bytes();
    if usdc_mint.address().to_bytes() != state.usdc_mint || mint_key == state.usdc_mint {
        return Err(KitError::InvalidAccount.into());
    }

    let owner_key = owner.address().to_bytes();
    let id_bytes = id.to_le_bytes();
    let (mandate_address, bump) =
        Address::find_program_address(&[MANDATE_SEED, &owner_key, &id_bytes], program_id);
    let mandate_key = mandate_address.to_bytes();
    let (vault_t_address, vault_t_bump) =
        Address::find_program_address(&[VAULT_SEED, &mandate_key, &mint_key], program_id);
    let (vault_usdc_address, vault_usdc_bump) =
        Address::find_program_address(&[VAULT_SEED, &mandate_key, &state.usdc_mint], program_id);
    if *mandate.address() != mandate_address
        || *vault_t.address() != vault_t_address
        || *vault_usdc.address() != vault_usdc_address
    {
        return Err(KitError::InvalidAccount.into());
    }

    let b = [bump];
    create_pda(
        owner,
        mandate,
        Mandate::LEN,
        program_id,
        &[Signer::from(&seeds!(
            MANDATE_SEED,
            &owner_key,
            &id_bytes,
            &b
        ))],
    )?;
    let tb = [vault_t_bump];
    token::create(
        owner,
        vault_t,
        mint,
        &mandate_address,
        &[Signer::from(&seeds!(
            VAULT_SEED,
            &mandate_key,
            &mint_key,
            &tb
        ))],
    )?;
    let ub = [vault_usdc_bump];
    token::create(
        owner,
        vault_usdc,
        usdc_mint,
        &mandate_address,
        &[Signer::from(&seeds!(
            VAULT_SEED,
            &mandate_key,
            &state.usdc_mint,
            &ub
        ))],
    )?;

    let m = init_header::<Mandate>(bytes_mut(mandate), bump)?;
    m.status = mandate_status::OPEN;
    m.min_gap = min_gap;
    m.owner = owner_key;
    m.agent = agent;
    m.mint = mint_key;
    m.vault_t = vault_t_address.to_bytes();
    m.vault_usdc = vault_usdc_address.to_bytes();
    m.id = id;
    m.qty_total = qty_total;
    m.min_px = min_px;
    m.max_slice_qty = max_slice_qty;
    m.expiry = expiry;
    m.created_at = now;

    // The token program refuses a source of another mint than the vault's.
    token::transfer(owner_token, vault_t, owner, qty_total, &[])
}

/// 3 `cancel_mandate` (mainnet; the owner, at any time): `[owner (s),
/// mandate (w)]`. Nothing new starts: no listing, no slice, and an auction
/// in progress clears as unsold.
pub fn cancel_mandate(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [owner, mandate, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !owner.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let m = load_mandate_mut(mandate, program_id)?;
    if m.owner != owner.address().to_bytes() {
        return Err(Error::Unauthorized.into());
    }
    match m.status {
        mandate_status::CLOSED => Err(Error::WrongStatus.into()),
        _ => {
            m.status = mandate_status::CANCELLED;
            Ok(())
        }
    }
}

/// 4 `close_mandate` (mainnet; the owner, or anyone once the mandate
/// expired): `[caller (s), mandate (w), owner (w), vault_t (w), vault_usdc
/// (w), owner_t (w), owner_usdc (w), token_program]`.
///
/// Needs every block back in the vault. Pays both vaults to the owner's
/// associated token accounts, wherever the caller would like them to go,
/// and closes the vaults; their rent goes to the owner too.
pub fn close_mandate(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [caller, mandate, owner, vault_t, vault_usdc, owner_t, owner_usdc, token_program, ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if !caller.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    token::check_program(token_program)?;
    let m = load_mandate_mut(mandate, program_id)?;
    if m.status == mandate_status::CLOSED {
        return Err(Error::WrongStatus.into());
    }
    if caller.address().to_bytes() != m.owner && now()? < m.expiry {
        return Err(Error::Unauthorized.into());
    }
    if m.live != 0 {
        return Err(Error::ListingLive.into());
    }
    if owner.address().to_bytes() != m.owner
        || vault_t.address().to_bytes() != m.vault_t
        || vault_usdc.address().to_bytes() != m.vault_usdc
    {
        return Err(KitError::InvalidAccount.into());
    }
    let usdc_mint = token::mint_of(vault_usdc)?;
    if *owner_t.address() != token::canonical(&m.owner, &m.mint)
        || *owner_usdc.address() != token::canonical(&m.owner, &usdc_mint)
    {
        return Err(KitError::InvalidAccount.into());
    }
    let tokens = token::amount(vault_t)?;
    let usdc = token::amount(vault_usdc)?;
    m.status = mandate_status::CLOSED;

    let (owner_key, id, b) = (m.owner, m.id.to_le_bytes(), [m.bump]);
    let mandate_seeds = seeds!(MANDATE_SEED, &owner_key, &id, &b);
    let signer = [Signer::from(&mandate_seeds)];
    token::transfer(vault_t, owner_t, mandate, tokens, &signer)?;
    token::transfer(vault_usdc, owner_usdc, mandate, usdc, &signer)?;
    token::close(vault_t, owner, mandate, &signer)?;
    token::close(vault_usdc, owner, mandate, &signer)
}
