//! The private-rollup build (cargo feature `per`): a sealed book, a crank
//! that clears at the deadline, and tokens that enter the rollup.
//!
//! It runs in LiteSVM against recorders (`tests/runtime_sealed.rs`, every
//! call compared with the official encoding where it matches the deployed
//! programs) and end to end on a local private rollup of MagicBlock's own
//! validators (`scripts/local-e2e.mjs`). The devnet TEE endpoint has not
//! run it.
//!
//! A `per` build in local mode never comes here: it keeps ordinary SPL
//! custody, so the whole local test suite runs against it unchanged.
//!
//! Ephemeral tokens, as the local rollup showed them (10 Dec 2026):
//!
//! * An owner has, per mint, an ephemeral token account (`eata`, the token
//!   program's PDA of `[owner, mint]`, 80 bytes) holding a balance backed by
//!   that program's vault for the mint on mainnet, whose token account is
//!   the vault PDA's associated one (the program takes no other).
//! * Once the eata is delegated, the rollup shows its balance as an
//!   ordinary token account at the owner's associated token address, if
//!   that account exists on mainnet when the rollup first loads it, and
//!   tokens move there with ordinary SPL Token transfers. The eata itself
//!   keeps its old balance in the rollup.
//! * Only the owner may undelegate an eata, and only an owner the rollup
//!   does not hold as delegated (see [`custodian`]). Undelegating writes the
//!   rollup balance into the eata on mainnet, from where the owner
//!   withdraws it.
//!
//! So a private listing's token accounts belong to two PDAs of this program
//! that are never created and never delegated: the block and the proceeds
//! to the listing's custodian, the escrow to the book's. The listing and
//! the book record those addresses, so every instruction after `list_block`
//! compares addresses as in SPL custody, and the custodians sign where the
//! listing and the book sign in SPL custody.
//!
//! What the sender of a transaction has to add around this program's
//! instructions, because only the sender can:
//!
//! * `settle` pays the winner at its associated token accounts, which must
//!   show in the rollup: a bidder opens both on mainnet before its eatas go
//!   in.
//! * `withdraw_listing` is not scheduled as an action for this custody: it
//!   needs more accounts than an action carries. Send it on mainnet once
//!   the listing and its two eatas are back.
//!
//! Not done here: closing the book's permission, the crank and the three
//! eatas, so their rent stays behind; and tokens a stranger sends to the
//! escrow in the rollup end in its eata on mainnet, which nothing
//! withdraws.

use pinocchio::{
    cpi::{invoke_signed, Seed, Signer},
    error::ProgramError,
    instruction::{InstructionAccount, InstructionView},
    sysvars::{clock::Clock, Sysvar},
    AccountView, Address, ProgramResult,
};
use rollup_kit::{
    account::bytes,
    magicblock::{self, DelegationTail},
    per::{acl, crank, spl},
    seeds, Error as KitError,
};

use crate::{listing::custody::Open, opcode, state::*, token};

/// Rollup slots in a second (50 ms each).
pub const SLOTS_PER_SECOND: u64 = 20;
/// The crank tries `clear` this many times, this many slots apart, in case
/// the rollup's clock and its slots disagree about when the deadline is.
pub const CLEAR_ATTEMPTS: u64 = 5;
pub const CLEAR_RETRY_SLOTS: u64 = 2 * SLOTS_PER_SECOND;
/// Lamports of ephemeral rent the payer needs for one auction: the book's
/// permission and its crank.
pub const AUCTION_RENT: u64 = magicblock::ephemeral_rent(acl::EphemeralPermission::size_of(0))
    + magicblock::ephemeral_rent(crank::SCHEDULE_DATA_MAX);

/// The PDA that owns a private listing's token accounts: `of` is the
/// listing (for the block and the proceeds) or the book (for the escrow).
/// It is never created and never delegated. The ephemeral token program
/// lets only an eata's owner undelegate it, and with an owner the rollup
/// holds as delegated, such as the listing or the book, the Magic program
/// takes the undelegation for a paid commit and wants a fee vault the token
/// program does not pass: on the local rollup it failed with "An account
/// required by the instruction is missing". An owner the rollup does not
/// hold is sponsored, as a wallet is.
pub fn custodian(program_id: &Address, of: &Address) -> (Address, u8) {
    Address::find_program_address(&[CUSTODY_SEED, of.as_ref()], program_id)
}

/// A custodian among an instruction's accounts, checked against its seeds.
pub struct Custodian<'a> {
    pub account: &'a AccountView,
    of: [u8; 32],
    bump: [u8; 1],
}

impl<'a> Custodian<'a> {
    pub fn check(program_id: &Address, account: &'a AccountView, of: &Address) -> Result<Self, ProgramError> {
        let (expected, bump) = custodian(program_id, of);
        if *account.address() != expected {
            return Err(KitError::InvalidAccount.into());
        }
        Ok(Self {
            account,
            of: of.to_bytes(),
            bump: [bump],
        })
    }

    /// What it signs with.
    pub fn seeds(&self) -> [Seed<'_>; 3] {
        seeds!(CUSTODY_SEED, &self.of, &self.bump)
    }
}

fn check_espl(program: &AccountView) -> ProgramResult {
    if *program.address() != spl::ESPL_TOKEN_PROGRAM_ID {
        return Err(KitError::InvalidAccount.into());
    }
    Ok(())
}

/// `eata` is `owner`'s ephemeral token account for `mint`.
fn check_eata(eata: &AccountView, owner: &Address, mint: &Address) -> ProgramResult {
    if *eata.address() != spl::EphemeralAta::find_pda(owner, mint).0 {
        return Err(KitError::InvalidAccount.into());
    }
    Ok(())
}

/// The Associated Token program's `CreateIdempotent`.
fn create_associated(
    payer: &AccountView,
    account: &AccountView,
    wallet: &AccountView,
    mint: &AccountView,
    system_program: &AccountView,
    token_program: &AccountView,
) -> ProgramResult {
    let metas = [
        InstructionAccount::writable_signer(payer.address()),
        InstructionAccount::writable(account.address()),
        InstructionAccount::readonly(wallet.address()),
        InstructionAccount::readonly(mint.address()),
        InstructionAccount::readonly(system_program.address()),
        InstructionAccount::readonly(token_program.address()),
    ];
    invoke_signed(
        &InstructionView {
            program_id: &token::ATA_PROGRAM_ID,
            accounts: &metas,
            data: &[1],
        },
        &[payer, account, wallet, mint, system_program, token_program],
        &[],
    )
}

/// The ephemeral token calls whose official builders (`ephemeral-rollups-
/// pinocchio` 0.18.2, unchanged in 0.20.1) do not match the program
/// MagicBlock ships (`SPLxh1…` in `@magicblock-labs/ephemeral-validator`
/// 2.0.3), as the local rollup showed on 10 Dec 2026. A kit gap: the kit
/// re-exports those builders.
pub mod deployed {
    use super::*;

    /// `DelegateEphemeralAta` with its payer writable: the program pays the
    /// delegation record's rent from it. The official builder passes the
    /// payer read-only, and the delegation CPI inside fails with "writable
    /// privilege escalated".
    #[allow(clippy::too_many_arguments)]
    pub fn delegate_eata(
        payer: &AccountView,
        eata: &AccountView,
        espl_program: &AccountView,
        buffer: &AccountView,
        record: &AccountView,
        metadata: &AccountView,
        delegation_program: &AccountView,
        system_program: &AccountView,
        validator: &[u8; 32],
    ) -> ProgramResult {
        let metas = [
            InstructionAccount::writable_signer(payer.address()),
            InstructionAccount::writable(eata.address()),
            InstructionAccount::readonly(espl_program.address()),
            InstructionAccount::writable(buffer.address()),
            InstructionAccount::writable(record.address()),
            InstructionAccount::writable(metadata.address()),
            InstructionAccount::readonly(delegation_program.address()),
            InstructionAccount::readonly(system_program.address()),
        ];
        let mut data = [0u8; 33];
        data[0] = spl::EphemeralSplDiscriminator::DelegateEphemeralAta as u8;
        data[1..].copy_from_slice(validator);
        invoke_signed(
            &InstructionView {
                program_id: &spl::ESPL_TOKEN_PROGRAM_ID,
                accounts: &metas,
                data: &data,
            },
            &[payer, eata, espl_program, buffer, record, metadata, delegation_program, system_program],
            &[],
        )
    }

    /// `WithdrawSplTokens` in the deployed program's order, the eata's
    /// owner first and signing: `[owner (s), eata (w), vault, mint,
    /// vault_token (w), destination (w), token_program]`. The official
    /// builder puts the owner sixth and the program refused it: "require!
    /// (owner.is_signer()) failed, token_vault.rs:98". It pays `amount` of
    /// the eata's balance from the program's vault into `destination`.
    #[allow(clippy::too_many_arguments)]
    pub fn withdraw(
        owner: &AccountView,
        eata: &AccountView,
        vault: &AccountView,
        mint: &AccountView,
        vault_token: &AccountView,
        destination: &AccountView,
        token_program: &AccountView,
        amount: u64,
        signers: &[Signer],
    ) -> ProgramResult {
        let metas = [
            InstructionAccount::readonly_signer(owner.address()),
            InstructionAccount::writable(eata.address()),
            InstructionAccount::readonly(vault.address()),
            InstructionAccount::readonly(mint.address()),
            InstructionAccount::writable(vault_token.address()),
            InstructionAccount::writable(destination.address()),
            InstructionAccount::readonly(token_program.address()),
        ];
        let mut data = [0u8; 9];
        data[0] = spl::EphemeralSplDiscriminator::WithdrawSplTokens as u8;
        data[1..].copy_from_slice(&amount.to_le_bytes());
        invoke_signed(
            &InstructionView {
                program_id: &spl::ESPL_TOKEN_PROGRAM_ID,
                accounts: &metas,
                data: &data,
            },
            &[owner, eata, vault, mint, vault_token, destination, token_program],
            signers,
        )
    }
}

/// `list_block` with ephemeral custody (mainnet). After the fixed accounts:
/// `[listing_custodian, book_custodian, espl_program, ata_program,
/// block_eata (w), proceeds_eata (w), escrow_eata (w), global_vault,
/// global_vault_token (w)]`, the last two being the ephemeral token
/// program's vault for the token being sold.
///
/// Opens the custodians' three associated token accounts and their eatas,
/// and deposits the block from the mandate's vault into the listing
/// custodian's.
pub fn open_custody(program_id: &Address, a: &Open, block_qty: u64, mandate_signer: &Signer) -> ProgramResult {
    let [listing_custodian, book_custodian, espl_program, ata_program, block_eata, proceeds_eata, escrow_eata, global_vault, global_vault_token, ..] =
        a.rest
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    Custodian::check(program_id, listing_custodian, a.listing.address())?;
    Custodian::check(program_id, book_custodian, a.book.address())?;
    check_espl(espl_program)?;
    let (mint_key, usdc_key) = (a.mint.address().to_bytes(), a.usdc_mint.address().to_bytes());
    let (listing_side, book_side) = (
        listing_custodian.address().to_bytes(),
        book_custodian.address().to_bytes(),
    );
    if *ata_program.address() != token::ATA_PROGRAM_ID
        || *a.block_t.address() != token::canonical(&listing_side, &mint_key)
        || *a.proceeds.address() != token::canonical(&listing_side, &usdc_key)
        || *a.escrow.address() != token::canonical(&book_side, &usdc_key)
    {
        return Err(KitError::InvalidAccount.into());
    }
    for (account, eata, user, mint) in [
        (a.block_t, block_eata, listing_custodian, a.mint),
        (a.proceeds, proceeds_eata, listing_custodian, a.usdc_mint),
        (a.escrow, escrow_eata, book_custodian, a.usdc_mint),
    ] {
        // The mandate signs the deposit into `block_eata`: only the
        // listing custodian's may receive it.
        check_eata(eata, user.address(), mint.address())?;
        create_associated(
            a.payer,
            account,
            user,
            mint,
            a.system_program,
            a.token_program,
        )?;
        spl::InitializeEphemeralAta {
            payer: a.payer,
            eata,
            user,
            mint,
            system_program: a.system_program,
        }
        .invoke()?;
    }
    spl::DepositSplTokens {
        authority: a.mandate,
        eata: block_eata,
        vault: global_vault,
        mint: a.mint,
        user_source_token_acc: a.vault_t,
        vault_token_acc: global_vault_token,
        token_program: a.token_program,
        amount: block_qty,
    }
    .invoke_signed(core::slice::from_ref(mandate_signer))
}

/// `delegate_listing` with ephemeral custody (mainnet). Before the two
/// delegation tails: `[espl_program]`, then for the block, the proceeds and
/// the escrow `[eata (w), buffer (w), delegation_record (w),
/// delegation_metadata (w)]`; `owners` is each one's `(owner, mint)`.
/// Returns the accounts that follow.
pub fn delegate_custody<'a>(
    agent: &AccountView,
    system_program: &AccountView,
    validator: &[u8; 32],
    owners: [(&Address, &Address); 3],
    accounts: &'a [AccountView],
) -> Result<&'a [AccountView], ProgramError> {
    let (head, tails) = accounts
        .split_at_checked(1 + 4 * owners.len())
        .ok_or(ProgramError::NotEnoughAccountKeys)?;
    let espl_program = &head[0];
    check_espl(espl_program)?;
    // The listing's own delegation tail carries the delegation program.
    let delegation_program = DelegationTail::parse(tails)?.delegation_program;
    for (group, (owner, mint)) in head[1..].as_chunks::<4>().0.iter().zip(owners) {
        let [eata, buffer, record, metadata] = group;
        check_eata(eata, owner, mint)?;
        deployed::delegate_eata(
            agent,
            eata,
            espl_program,
            buffer,
            record,
            metadata,
            delegation_program,
            system_program,
            validator,
        )?;
    }
    Ok(tails)
}

/// `open_auction` in the private rollup. After the fixed accounts: `[payer
/// (w), permission (w), magic_vault (w), magic_program,
/// permission_program]`, then optionally `[crank (w), hydra_program]`.
///
/// Seals the book (a private permission with no members, so only this
/// program reads it), paid by the program's payer. With the two crank
/// accounts it also schedules `clear` from `clear_at` on a Hydra crank,
/// which the payer pays for too (`AUCTION_RENT` covers both). Without them
/// nothing is scheduled: `clear` takes no signer, so the agent, or anyone,
/// sends it after the deadline instead. The crank only saves that call.
#[allow(clippy::too_many_arguments)]
pub fn open_auction(
    program_id: &Address,
    mandate: &AccountView,
    listing: &AccountView,
    book: &AccountView,
    book_bump: u8,
    clear_at: i64,
    rest: &[AccountView],
) -> ProgramResult {
    let [payer, permission, magic_vault, magic_program, permission_program, cranks @ ..] = rest
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let pb = [load_payer(payer, program_id)?.bump];
    let payer_seeds = seeds!(PAYER_SEED, &pb);
    let listing_key = listing.address().to_bytes();
    let crank_accounts = match cranks {
        [crank_account, hydra_program, ..] => {
            if *hydra_program.address() != crank::HYDRA_EPHEMERAL_PROGRAM_ID
                || *crank_account.address() != crank::crank_address(payer.address(), &listing_key)
            {
                return Err(KitError::MagicBlockInvalidAccount.into());
            }
            Some(crank_account)
        }
        [_] => return Err(ProgramError::NotEnoughAccountKeys),
        [] => None,
    };
    if *permission.address() != acl::permission_pda_from_permissioned_account(book.address()) {
        return Err(KitError::InvalidAccount.into());
    }
    let bb = [book_bump];
    let book_seeds = seeds!(BOOK_SEED, &listing_key, &bb);
    // `seal` checks the vault, the Magic program and the permission program.
    acl::seal(
        book,
        permission,
        payer,
        magic_vault,
        magic_program,
        permission_program,
        &[Signer::from(&payer_seeds), Signer::from(&book_seeds)],
    )?;
    let Some(crank_account) = crank_accounts else {
        return Ok(());
    };
    let clock = Clock::get()?;
    let wait = clear_at.saturating_sub(clock.unix_timestamp).max(0) as u64;
    // Exactly what Hydra will send: `clear` over the mandate, the listing
    // and the book. No signer, and neither the crank nor the cranker.
    let metas = [
        crank::SchedMeta::readonly(mandate.address().to_bytes()),
        crank::SchedMeta::writable(listing_key),
        crank::SchedMeta::writable(book.address().to_bytes()),
    ];
    crank::ephemeral::create::<{ crank::SCHEDULE_DATA_MAX }>(
        payer,
        crank_account,
        magic_vault,
        magic_program,
        &crank::CreateArgs {
            seed: listing_key,
            authority: [0; 32],
            // One second late rather than one slot early.
            start_slot: clock
                .slot
                .saturating_add(wait.saturating_add(1).saturating_mul(SLOTS_PER_SECOND)),
            interval_slots: CLEAR_RETRY_SLOTS,
            remaining: CLEAR_ATTEMPTS,
            priority_tip: 0,
            cu_limit: 0,
            scheduled: &[crank::ScheduledIx {
                program_id: program_id.to_bytes(),
                metas: &metas,
                data: &[opcode::CLEAR],
            }],
        },
        &[Signer::from(&payer_seeds)],
    )
}

/// Sends token accounts back to mainnet (rollup): each of `accounts` is
/// `(token account, its mint)`, all of them `owner`'s, which signs. Before
/// the commit tail: `[espl_program]`, then the `eata` of each account in
/// order. Returns the commit tail, whose Magic accounts it also uses.
///
/// Only the eata's owner may undelegate it: the deployed token program
/// derives the eata from its signer and refused anyone else on the local
/// rollup (`require_eq_keys!(&derived_pda, ephemeral_ata_info.address())
/// failed, undelegate_ephemeral_ata.rs:55`). Anyone may send the
/// instructions that come here, so each account must be `owner`'s
/// associated account and each `eata` its own: nobody chooses what is
/// undelegated in the listing's name.
pub fn release_custody<'a>(
    owner: &Custodian,
    accounts: &[(&AccountView, &Address)],
    rest: &'a [AccountView],
) -> Result<&'a [AccountView], ProgramError> {
    let (head, tail) = rest
        .split_at_checked(1 + accounts.len())
        .ok_or(ProgramError::NotEnoughAccountKeys)?;
    check_espl(&head[0])?;
    let [magic_context, _fee_vault, magic_program, ..] = tail else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let owner_key = owner.account.address().to_bytes();
    let seeds = owner.seeds();
    let signer = Signer::from(&seeds);
    for (&(account, mint), eata) in accounts.iter().zip(&head[1..]) {
        if *account.address() != token::canonical(&owner_key, &mint.to_bytes()) {
            return Err(KitError::InvalidAccount.into());
        }
        check_eata(eata, owner.account.address(), mint)?;
        spl::UndelegateEphemeralAta {
            payer: owner.account,
            user_ata: account,
            eata,
            magic_context,
            magic_program,
        }
        .invoke_signed(core::slice::from_ref(&signer))?;
    }
    Ok(tail)
}

/// `withdraw_listing` with ephemeral custody (mainnet). After the fixed
/// accounts and the listing's custodian: `[espl_program, mint, usdc_mint]`,
/// then for the block and for the proceeds `[eata (w), global_vault,
/// global_vault_token (w)]`.
///
/// Pays whatever the custodian's two eatas hold into its associated token
/// accounts, from where the caller moves it to the vaults.
pub fn exit_custody(
    custodian: &Custodian,
    block_t: &AccountView,
    proceeds: &AccountView,
    token_program: &AccountView,
    rest: &[AccountView],
) -> ProgramResult {
    let [espl_program, mint, usdc_mint, block_eata, block_vault, block_vault_token, proceeds_eata, proceeds_vault, proceeds_vault_token, ..] =
        rest
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    check_espl(espl_program)?;
    let seeds = custodian.seeds();
    let signer = [Signer::from(&seeds)];
    for (account, mint, eata, vault, vault_token) in [
        (block_t, mint, block_eata, block_vault, block_vault_token),
        (
            proceeds,
            usdc_mint,
            proceeds_eata,
            proceeds_vault,
            proceeds_vault_token,
        ),
    ] {
        // The account's own mint (the caller checked the account): with
        // another, the eata read below would be the wrong one, and an empty
        // one is skipped, so the real balance would never come home.
        if token::mint_of(account)? != mint.address().to_bytes() {
            return Err(KitError::InvalidAccount.into());
        }
        let expected = spl::EphemeralAta::find_pda(custodian.account.address(), mint.address()).0;
        // The deployed program's eata is 80 bytes (`owner, mint, amount`,
        // then its bump and padding), not the crate's 72: the amount is
        // what is read.
        if *eata.address() != expected
            || !eata.owned_by(&spl::ESPL_TOKEN_PROGRAM_ID)
            || eata.data_len() < spl::EphemeralAta::LEN
        {
            return Err(KitError::InvalidAccount.into());
        }
        let mut raw = [0u8; 8];
        raw.copy_from_slice(&bytes(eata)[64..72]);
        let amount = u64::from_le_bytes(raw);
        if amount == 0 {
            continue;
        }
        deployed::withdraw(
            custodian.account,
            eata,
            vault,
            mint,
            vault_token,
            account,
            token_program,
            amount,
            &signer,
        )?;
    }
    Ok(())
}
