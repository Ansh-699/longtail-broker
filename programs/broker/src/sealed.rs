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
//! The winner is paid on mainnet, not in the rollup: `settle` moves its whole
//! lock to the proceeds and leaves the block where it is, and
//! `withdraw_listing` pays the winner its tokens and its change at its
//! associated token accounts there. In the rollup a winner's account is
//! writable only while its eata is delegated, and a winner that took its
//! token eata out after bidding made a `settle` that paid it there fail for
//! everyone (local rollup, 11 Dec 2026).
//!
//! What the sender of a transaction has to add around this program's
//! instructions, because only the sender can:
//!
//! * `withdraw_listing` is not scheduled as an action for this custody: it
//!   needs more accounts than an action carries. Send it on mainnet once
//!   the listing and its two eatas are back. It pays the winner once both
//!   of the winner's associated token accounts are open; anyone may open
//!   them first.
//!
//! The custodians' eatas are closed once they are back and emptied
//! (`withdraw_listing`, `close_book` on mainnet), their rent to the agent;
//! what a stranger sent the escrow in the rollup comes home with it. Not
//! done here: closing the book's permission and the crank in the rollup,
//! whose ephemeral rent stays there.

use pinocchio::{
    cpi::{invoke_signed, Seed, Signer},
    error::ProgramError,
    instruction::{InstructionAccount, InstructionView},
    sysvars::{clock::Clock, Sysvar},
    AccountView, Address, ProgramResult,
};
use rollup_kit::{
    account::{bytes, bytes_mut, init_header, Layout},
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
/// Lamports of ephemeral rent the payer needs for one auction: the sealed
/// bids, their permission and the crank.
pub const AUCTION_RENT: u64 = magicblock::ephemeral_rent(Bids::LEN)
    + magicblock::ephemeral_rent(acl::EphemeralPermission::size_of(0))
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
///
/// Its address ends with `nonce`, which the agent picks in `list_block` and
/// the listing and the book keep (`custody_nonce`): with `["custody", of]`
/// alone anyone could work out the eatas of a listing not yet made (its
/// address follows from the mandate and its count), delegate them to a
/// validator nobody runs, and no listing of the mandate could ever reach the
/// rollup (`runtime_espl.rs`, `a_stranger_blocks_a_listing_before_it_is_listed`).
pub fn custodian(program_id: &Address, of: &Address, nonce: &[u8; 8]) -> (Address, u8) {
    Address::find_program_address(&[CUSTODY_SEED, of.as_ref(), nonce], program_id)
}

/// A custodian among an instruction's accounts, checked against its seeds.
pub struct Custodian<'a> {
    pub account: &'a AccountView,
    of: [u8; 32],
    nonce: [u8; 8],
    bump: [u8; 1],
}

impl<'a> Custodian<'a> {
    pub fn check(program_id: &Address, account: &'a AccountView, of: &Address, nonce: &[u8; 8]) -> Result<Self, ProgramError> {
        let (expected, bump) = custodian(program_id, of, nonce);
        if *account.address() != expected {
            return Err(KitError::InvalidAccount.into());
        }
        Ok(Self {
            account,
            of: of.to_bytes(),
            nonce: *nonce,
            bump: [bump],
        })
    }

    /// What it signs with.
    pub fn seeds(&self) -> [Seed<'_>; 4] {
        seeds!(CUSTODY_SEED, &self.of, &self.nonce, &self.bump)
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

/// `list_block` with ephemeral custody (mainnet). After the fixed accounts:
/// `[listing_custodian, book_custodian, espl_program, ata_program,
/// block_eata (w), proceeds_eata (w), escrow_eata (w)]`.
///
/// Opens the custodians' three associated token accounts and their eatas,
/// all empty. The block stays in the mandate's vault: `delegate_listing`
/// deposits it in the instruction that delegates the eatas. Anyone may
/// delegate an eata on Solana that is not delegated yet, balance and all,
/// to a validator nobody runs (MagicBlock's ephemeral token program takes
/// any payer); a block deposited here would sit in one until
/// `delegate_listing`, a transaction later.
pub fn open_custody(program_id: &Address, a: &Open) -> ProgramResult {
    let [listing_custodian, book_custodian, espl_program, ata_program, block_eata, proceeds_eata, escrow_eata, ..] = a.rest
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    Custodian::check(program_id, listing_custodian, a.listing.address(), &a.custody_nonce)?;
    Custodian::check(program_id, book_custodian, a.book.address(), &a.custody_nonce)?;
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
    Ok(())
}

/// The mandate's side of the deposit `delegate_listing` makes.
pub struct Deposit<'a> {
    pub mandate: &'a AccountView,
    pub mandate_signer: Signer<'a, 'a>,
    pub vault_t: [u8; 32],
    pub mint: [u8; 32],
    pub block_qty: u64,
}

/// `delegate_listing` with ephemeral custody (mainnet). Before the two
/// delegation tails: `[espl_program, vault_t (w), mint, global_vault,
/// global_vault_token (w), token_program]`, the middle two being the
/// ephemeral token program's vault for the token, then for the block, the
/// proceeds and the escrow `[eata (w), buffer (w), delegation_record (w),
/// delegation_metadata (w)]`; `owners` is each one's `(owner, mint)`.
/// Returns the accounts that follow.
///
/// Deposits the block from the mandate's vault into the listing custodian's
/// eata, then delegates the three eatas, in this one instruction: an eata
/// that is delegated cannot be delegated again, so no stranger can send the
/// block to a validator nobody runs (the deployed token program lets anyone
/// delegate an eata that is not; with `list_block` and this in two
/// transactions the block waited in an undelegated eata between them). The
/// two do not fit one transaction: 1,473 bytes against Solana's 1,232
/// (`clients/broker/test/size.test.ts`).
pub fn delegate_custody<'a>(
    agent: &AccountView,
    system_program: &AccountView,
    validator: &[u8; 32],
    deposit: &Deposit,
    owners: [(&Address, &Address); 3],
    accounts: &'a [AccountView],
) -> Result<&'a [AccountView], ProgramError> {
    let (head, tails) = accounts
        .split_at_checked(6 + 4 * owners.len())
        .ok_or(ProgramError::NotEnoughAccountKeys)?;
    let [espl_program, vault_t, mint, global_vault, global_vault_token, token_program, eatas @ ..] = head else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    check_espl(espl_program)?;
    token::check_program(token_program)?;
    if vault_t.address().to_bytes() != deposit.vault_t || mint.address().to_bytes() != deposit.mint {
        return Err(KitError::InvalidAccount.into());
    }
    let [block_eata, ..] = eatas else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    // The mandate signs: only the listing custodian's eata for the token may
    // receive it, which the delegation below checks before this instruction
    // can succeed (it is the first eata delegated).
    spl::DepositSplTokens {
        authority: deposit.mandate,
        eata: block_eata,
        vault: global_vault,
        mint,
        user_source_token_acc: vault_t,
        vault_token_acc: global_vault_token,
        token_program,
        amount: deposit.block_qty,
    }
    .invoke_signed(core::slice::from_ref(&deposit.mandate_signer))?;
    // The listing's own delegation tail carries the delegation program.
    let delegation_program = DelegationTail::parse(tails)?.delegation_program;
    for (group, (owner, mint)) in eatas.as_chunks::<4>().0.iter().zip(owners) {
        let [eata, buffer, record, metadata] = group;
        check_eata(eata, owner, mint)?;
        spl::DelegateEphemeralAta {
            payer: agent,
            eata,
            espl_token_program: espl_program,
            delegation_buffer: buffer,
            delegation_record: record,
            delegation_metadata: metadata,
            delegation_program,
            system_program,
            validator: Some(Address::new_from_array(*validator)),
        }
        .invoke()?;
    }
    Ok(tails)
}

/// `open_auction` in the private rollup. After the fixed accounts (the
/// payer among them, writable here): `[bids (w), permission (w),
/// magic_vault (w), magic_program, permission_program]`, then optionally
/// `[crank (w), hydra_program]`.
///
/// Makes the listing's sealed bids: an ephemeral account at `["bids", book,
/// nonce]` that the program's payer sponsors, sealed in the same
/// instruction (a private permission with no members, so only this program
/// reads it), holding the `reserve`. With the two crank accounts it also
/// schedules `clear` from `clear_at` on a Hydra crank, which the payer pays
/// for too (`AUCTION_RENT` covers all three). Without them nothing is
/// scheduled: `clear` takes no signer, so the agent, or anyone, sends it
/// after the deadline instead. The crank only saves that call.
///
/// Nothing here is at an address anyone can know before this runs: the
/// bids' address ends with `nonce`, their permission's follows from it, and
/// the crank's seed is the listing's address with `nonce` in its last 8
/// bytes (`crank::nonce_seed`). The book's own permission, which sealed the
/// bids before, follows from the book's address, public since `list_block`:
/// anyone could fund it on Solana first, and the permission program would
/// never make it. An address someone did fund is refused (`AddressTaken`):
/// the agent sends again with a fresh nonce.
#[allow(clippy::too_many_arguments)]
pub fn open_auction(
    program_id: &Address,
    mandate: &AccountView,
    listing: &AccountView,
    book: &AccountView,
    payer: &AccountView,
    nonce: &magicblock::Nonce,
    clear_at: i64,
    reserve: u64,
    rest: &[AccountView],
) -> ProgramResult {
    let [bids, permission, magic_vault, magic_program, permission_program, cranks @ ..] = rest else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let pb = [load_payer(payer, program_id)?.bump];
    let payer_seeds = seeds!(PAYER_SEED, &pb);
    let (listing_key, book_key) = (listing.address().to_bytes(), book.address().to_bytes());
    let crank_accounts = match cranks {
        [crank_account, hydra_program, ..] => Some((crank_account, hydra_program)),
        [_] => return Err(ProgramError::NotEnoughAccountKeys),
        [] => None,
    };
    let (bids_address, bids_bump) = Address::find_program_address(&[BIDS_SEED, &book_key, nonce], program_id);
    if *bids.address() != bids_address
        || *permission.address() != acl::permission_pda_from_permissioned_account(bids.address())
    {
        return Err(KitError::InvalidAccount.into());
    }
    let bb = [bids_bump];
    let bids_seeds = seeds!(BIDS_SEED, &book_key, nonce, &bb);
    // `create_ephemeral` checks the vault and the Magic program, and refuses
    // an address someone funded.
    magicblock::create_ephemeral(
        payer,
        bids,
        magic_vault,
        magic_program,
        Bids::LEN as u32,
        &[Signer::from(&payer_seeds), Signer::from(&bids_seeds)],
    )?;
    let state = init_header::<Bids>(bytes_mut(bids), bids_bump)?;
    state.book = book_key;
    state.reserve_px = reserve;
    // Sealed in the instruction that makes it, which nobody can see into:
    // `seal` checks the vault, the Magic program and the permission program.
    acl::seal(
        bids,
        permission,
        payer,
        magic_vault,
        magic_program,
        permission_program,
        &[Signer::from(&payer_seeds), Signer::from(&bids_seeds)],
    )?;
    let Some((crank_account, hydra_program)) = crank_accounts else {
        return Ok(());
    };
    let clock = Clock::get()?;
    let wait = clear_at.saturating_sub(clock.unix_timestamp).max(0) as u64;
    // Exactly what Hydra will send: the quiet `clear` over the mandate, the
    // listing, the book and its bids. No signer, and neither the crank nor
    // the cranker. Quiet, because a run that fails is retried and ten
    // failures park the crank: its runs after the one that clears, or one
    // that comes early, end Ok with nothing done.
    let metas = [
        crank::SchedMeta::readonly(mandate.address().to_bytes()),
        crank::SchedMeta::writable(listing_key),
        crank::SchedMeta::writable(book_key),
        crank::SchedMeta::writable(bids_address.to_bytes()),
    ];
    // `schedule_at` checks the vault, the Magic and Hydra programs and the
    // crank's address. Its authority is zero: nobody can cancel it.
    crank::schedule_at(
        payer,
        crank_account,
        magic_vault,
        magic_program,
        hydra_program,
        crank::nonce_seed(listing_key, nonce),
        [0; 32],
        // One second late rather than one slot early.
        clock
            .slot
            .saturating_add(wait.saturating_add(1).saturating_mul(SLOTS_PER_SECOND)),
        CLEAR_RETRY_SLOTS,
        CLEAR_ATTEMPTS,
        crank::ScheduledIx {
            program_id: program_id.to_bytes(),
            metas: &metas,
            data: &[opcode::CLEAR, crate::auction::QUIET],
        },
        &[Signer::from(&payer_seeds)],
    )
}

/// Sends token accounts back to mainnet (rollup): each of `accounts` is
/// `(token account, its mint, send)`, all of them `owner`'s, which signs
/// for the ones to `send` (the rest are only checked). Before the commit
/// tail: `[espl_program]`, then the `eata` of each account in order.
/// Returns the commit tail, whose Magic accounts it also uses.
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
    accounts: &[(&AccountView, &Address, bool)],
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
    for (&(account, mint, send), eata) in accounts.iter().zip(&head[1..]) {
        if *account.address() != token::canonical(&owner_key, &mint.to_bytes()) {
            return Err(KitError::InvalidAccount.into());
        }
        check_eata(eata, owner.account.address(), mint)?;
        if !send {
            continue;
        }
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

/// `settle`'s release form (rollup; anyone): data `[RELEASE, mask]`, the
/// accounts as `settle`'s in ephemeral custody, all read-only but the
/// token accounts it sends back (`mask` 1: the block's, 2: the
/// proceeds', 3: both).
///
/// Sends again those of a settled listing's two eatas whose undelegation,
/// scheduled by `settle`, did not land: settle's three undelegations (the
/// listing and its two eatas) land in separate Solana transactions (local
/// rollup, 11 Dec 2026), so one can fail alone, and `withdraw_listing`
/// waits for both eatas. It reads the listing only, so it works whether the
/// listing went home or not. An eata already home is refused by the rollup
/// (the Magic program: "instruction modified data of a read-only account").
pub fn release_listing(program_id: &Address, accounts: &[AccountView], mask: u8) -> ProgramResult {
    let [config, _payer, mandate, listing, _book, block_t, proceeds, _escrow, _winner_t, _winner_usdc, _token_program, seller, _keeper, _bids, rest @ ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_config(config, program_id)?;
    let m = load_mandate(mandate, program_id)?;
    let l = load_listing(listing, program_id, true)?;
    if l.mandate != mandate.address().to_bytes() {
        return Err(KitError::InvalidAccount.into());
    }
    if l.custody != custody_kind::EPHEMERAL || !(1..=3).contains(&mask) {
        return Err(crate::Error::InvalidParameter.into());
    }
    if l.status != listing_status::SETTLED {
        return Err(crate::Error::NotCleared.into());
    }
    let custodian = Custodian::check(program_id, seller, listing.address(), &l.custody_nonce)?;
    let (mint, usdc) = (Address::new_from_array(m.mint), Address::new_from_array(state.usdc_mint));
    release_custody(&custodian, &[(block_t, &mint, mask & 1 != 0), (proceeds, &usdc, mask & 2 != 0)], rest)?;
    Ok(())
}

/// `close_book`'s release form (rollup; anyone): data `[RELEASE]`, the
/// accounts of its first call in the rollup, all read-only but the escrow.
///
/// Sends the escrow's eata back again once the book is released, if its
/// undelegation did not land (close_book's two undelegations land in
/// separate Solana transactions, local rollup): `close_book` on mainnet
/// waits for it. Reads the book only, so it works whether the book went
/// home or not.
pub fn release_escrow(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [config, _payer, _mandate, listing, book, escrow, _sink, _agent, _token_program, custody, rest @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_config(config, program_id)?;
    let l = load_listing(listing, program_id, true)?;
    let listing_key = listing.address().to_bytes();
    let b = rollup_kit::account::load::<Book, 2>(book, &[BOOK_SEED, &listing_key], program_id, true)?;
    if b.listing != listing_key || escrow.address().to_bytes() != b.escrow {
        return Err(KitError::InvalidAccount.into());
    }
    if l.custody != custody_kind::EPHEMERAL {
        return Err(crate::Error::InvalidParameter.into());
    }
    if b.released == 0 {
        return Err(crate::Error::NotCleared.into());
    }
    let keeper = Custodian::check(program_id, custody, book.address(), &b.custody_nonce)?;
    let usdc = Address::new_from_array(state.usdc_mint);
    release_custody(&keeper, &[(escrow, &usdc, true)], rest)?;
    Ok(())
}

/// One of a custodian's accounts on its way home (mainnet): whatever its
/// eata holds is withdrawn into `account` (the custodian's associated token
/// account for `mint`, checked by the caller), then the empty eata is
/// closed and its rent paid to `recipient`, the agent that opened it. An
/// eata at its own address that no longer exists was closed by an earlier
/// call: nothing to do. Unless `delegated` (the listing or the book went to
/// the rollup), the eata never held anything of the listing's, and one
/// that is no longer the token program's (a stranger delegated it to a
/// validator nobody runs) is left where it is.
#[allow(clippy::too_many_arguments)]
fn empty_eata(
    custodian: &Custodian,
    account: &AccountView,
    mint: &AccountView,
    eata: &AccountView,
    vault: &AccountView,
    vault_token: &AccountView,
    token_program: &AccountView,
    recipient: &AccountView,
    delegated: bool,
) -> ProgramResult {
    // The account's own mint: with another, the eata read below would be
    // the wrong one, and an empty one is skipped, so the real balance would
    // never come home.
    if token::mint_of(account)? != mint.address().to_bytes() {
        return Err(KitError::InvalidAccount.into());
    }
    if *eata.address() != spl::EphemeralAta::find_pda(custodian.account.address(), mint.address()).0 {
        return Err(KitError::InvalidAccount.into());
    }
    if eata.lamports() == 0 {
        return Ok(());
    }
    // The deployed program's eata is exactly 80 bytes.
    if !eata.owned_by(&spl::ESPL_TOKEN_PROGRAM_ID) || eata.data_len() != spl::EphemeralAta::LEN {
        if !delegated {
            return Ok(());
        }
        return Err(KitError::InvalidAccount.into());
    }
    let amount = spl::EphemeralAta::try_from_bytes(bytes(eata))?.amount;
    let seeds = custodian.seeds();
    if amount > 0 {
        spl::WithdrawSplTokens {
            owner: custodian.account,
            eata,
            vault,
            mint,
            vault_ata: vault_token,
            destination: account,
            token_program,
            amount,
        }
        .invoke_signed(&[Signer::from(&seeds)])?;
    }
    spl::CloseEphemeralAta {
        owner: custodian.account,
        eata,
        recipient,
    }
    .invoke_signed(&[Signer::from(&seeds)])
}

/// `withdraw_listing` with ephemeral custody (mainnet). After the fixed
/// accounts and the listing's custodian: `[espl_program, mint, usdc_mint]`,
/// then for the block and for the proceeds `[eata (w), global_vault,
/// global_vault_token (w)]`.
///
/// Pays whatever the custodian's two eatas hold into its associated token
/// accounts, from where the caller moves it on, and closes the eatas, their
/// rent to `recipient` (the agent). Only on the `first` withdrawal: a later
/// call (a winner paid once its accounts are open) leaves them alone, as
/// anyone may open such an eata again once it is closed and delegate it,
/// and a delegated one cannot be read. `delegated`: the listing went to the
/// rollup (see `empty_eata`). Returns the accounts that follow.
#[allow(clippy::too_many_arguments)]
pub fn exit_custody<'a>(
    custodian: &Custodian,
    block_t: &AccountView,
    proceeds: &AccountView,
    token_program: &AccountView,
    recipient: &AccountView,
    first: bool,
    delegated: bool,
    rest: &'a [AccountView],
) -> Result<&'a [AccountView], ProgramError> {
    let [espl_program, mint, usdc_mint, block_eata, block_vault, block_vault_token, proceeds_eata, proceeds_vault, proceeds_vault_token, after @ ..] =
        rest
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    check_espl(espl_program)?;
    if first {
        empty_eata(custodian, block_t, mint, block_eata, block_vault, block_vault_token, token_program, recipient, delegated)?;
        empty_eata(custodian, proceeds, usdc_mint, proceeds_eata, proceeds_vault, proceeds_vault_token, token_program, recipient, delegated)?;
    }
    Ok(after)
}

/// `close_book`'s call on mainnet with ephemeral custody. After the book's
/// custodian: `[espl_program, usdc_mint, escrow_eata (w), global_vault,
/// global_vault_token (w)]`.
///
/// Whatever the escrow's eata holds (only what a stranger sent the escrow
/// in the rollup: every lock has left it by now) comes into the escrow,
/// from where the caller sweeps it to the sink, and the eata is closed, its
/// rent to `recipient` (the agent). `delegated`: the book went to the
/// rollup (see `empty_eata`).
pub fn exit_escrow(
    keeper: &Custodian,
    escrow: &AccountView,
    token_program: &AccountView,
    recipient: &AccountView,
    delegated: bool,
    rest: &[AccountView],
) -> ProgramResult {
    let [espl_program, usdc_mint, escrow_eata, vault, vault_token, ..] = rest else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    check_espl(espl_program)?;
    empty_eata(keeper, escrow, usdc_mint, escrow_eata, vault, vault_token, token_program, recipient, delegated)
}
