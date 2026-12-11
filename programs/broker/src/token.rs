//! Classic SPL Token plumbing: the program creates, fills, empties and
//! closes token accounts whose authority is one of its PDAs, and reads
//! balances from the raw account bytes.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};
use pinocchio_token::instructions::{CloseAccount, InitializeAccount3, Transfer};
use rollup_kit::{
    account::{bytes, create_pda},
    Error as KitError,
};

/// Size of a classic token account.
pub const ACCOUNT_LEN: usize = 165;
/// Size of a classic mint.
pub const MINT_LEN: usize = 82;

/// `ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL`.
pub const ATA_PROGRAM_ID: Address = Address::new_from_array([
    140, 151, 37, 143, 78, 36, 137, 241, 187, 61, 16, 41, 20, 142, 13, 131, 11, 90, 19, 153, 218,
    255, 16, 132, 4, 142, 123, 216, 219, 233, 248, 89,
]);

/// The classic token program and nothing else: Token-2022 mints can charge
/// transfer fees and run hooks, which the vault accounting does not model.
pub fn check_program(view: &AccountView) -> ProgramResult {
    if *view.address() != pinocchio_token::ID {
        return Err(KitError::InvalidAccount.into());
    }
    Ok(())
}

/// A mint of the classic token program.
pub fn check_mint(view: &AccountView) -> ProgramResult {
    if !view.owned_by(&pinocchio_token::ID) || view.data_len() != MINT_LEN {
        return Err(KitError::InvalidAccount.into());
    }
    Ok(())
}

fn data(view: &AccountView) -> Result<&[u8], ProgramError> {
    if !view.owned_by(&pinocchio_token::ID) || view.data_len() != ACCOUNT_LEN {
        return Err(KitError::InvalidAccount.into());
    }
    Ok(bytes(view))
}

/// The balance of a token account.
pub fn amount(view: &AccountView) -> Result<u64, ProgramError> {
    let mut raw = [0u8; 8];
    raw.copy_from_slice(&data(view)?[64..72]);
    Ok(u64::from_le_bytes(raw))
}

/// The mint of a token account.
pub fn mint_of(view: &AccountView) -> Result<[u8; 32], ProgramError> {
    let mut mint = [0u8; 32];
    mint.copy_from_slice(&data(view)?[0..32]);
    Ok(mint)
}

/// The owner (the authority) of a token account.
pub fn authority_of(view: &AccountView) -> Result<[u8; 32], ProgramError> {
    let mut owner = [0u8; 32];
    owner.copy_from_slice(&data(view)?[32..64]);
    Ok(owner)
}

/// An initialized classic token account that is not frozen: a transfer
/// into it goes through.
pub fn is_open(view: &AccountView) -> bool {
    data(view).is_ok_and(|data| data[108] == 1)
}

/// True when `authority` is the account's owner and it has neither a
/// delegate nor a close authority: nobody else can move or close it.
pub fn untouched(view: &AccountView, authority: &Address) -> Result<bool, ProgramError> {
    let data = data(view)?;
    Ok(data[32..64] == *authority.as_ref() && data[72..76] == [0; 4] && data[129..133] == [0; 4])
}

/// Creates the token account `account`, a PDA of this program signing with
/// `signer`, for `mint` with `authority` as its owner. `payer` pays the rent.
pub fn create(
    payer: &AccountView,
    account: &AccountView,
    mint: &AccountView,
    authority: &Address,
    signer: &[Signer],
) -> ProgramResult {
    create_pda(payer, account, ACCOUNT_LEN, &pinocchio_token::ID, signer)?;
    InitializeAccount3::new(account, mint, authority).invoke()
}

/// Moves `amount` atoms; nothing happens for zero.
pub fn transfer(
    from: &AccountView,
    to: &AccountView,
    authority: &AccountView,
    amount: u64,
    signers: &[Signer],
) -> ProgramResult {
    if amount == 0 {
        return Ok(());
    }
    Transfer::<&AccountView>::new(from, to, authority, amount).invoke_signed(signers)
}

/// Closes an empty token account; its rent goes to `destination`.
pub fn close(
    account: &AccountView,
    destination: &AccountView,
    authority: &AccountView,
    signers: &[Signer],
) -> ProgramResult {
    CloseAccount::<&AccountView>::new(account, destination, authority).invoke_signed(signers)
}

/// The owner's associated token account for `mint`: the one place the
/// program pays a wallet.
pub fn canonical(owner: &[u8; 32], mint: &[u8; 32]) -> Address {
    Address::find_program_address(
        &[owner, pinocchio_token::ID.as_ref(), mint],
        &ATA_PROGRAM_ID,
    )
    .0
}
