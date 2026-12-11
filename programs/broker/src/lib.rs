//! Broker: an agent sells a block of a thin token for its owner through a
//! sealed-bid sale, then works the remainder in bounded slices.
//!
//! The owner moves tokens into a mandate vault and names an agent key. The
//! agent can list a block for auction and swap slices through one allowed
//! program, and nothing else: every sale is at or above the owner's minimum
//! price, proceeds only ever land in the mandate's vaults, and only
//! `close_mandate` pays out, to the owner.
//!
//! | Account | Seeds | Where | Holds |
//! | --- | --- | --- | --- |
//! | `Config` | `"config"` | mainnet | roles, USDC mint, allowed swap program, bid mode, pause |
//! | `Payer` | `"payer"` | delegated | pays commit fees, sponsors the reference board and keeps its nonce |
//! | `Mandate` | `"mandate", owner, id u64` | mainnet, never delegated | the owner's limits and the running totals |
//! | vaults | `"vault", mandate, mint` | mainnet | token accounts owned by the mandate |
//! | `Listing` | `"listing", mandate, n u32` | delegated | one block sale and its outcome |
//! | `Book` | `"book", listing` | delegated, sealed | the reserve and up to 16 bids |
//! | block, proceeds, escrow | `"block" / "proceeds" / "escrow", listing` | with the listing | token accounts owned by the listing and the book |
//! | `RefBoard` | `"ref", nonce` | rollup only | per token: mid price, pool reserves, fee |
//!
//! **Modes.** `Config.validator` picks the mode at `init_config`. All zeros
//! is local mode: nothing is delegated, the reference board is an ordinary
//! account and nothing is committed, so one ledger (and LiteSVM) runs every
//! instruction. Anything else is rollup mode. Every check runs in both.
//!
//! **Bids.** In the private rollup the book is sealed, so a bid is a price
//! and a quantity in the clear (`bid_mode::DIRECT`). On a ledger everyone
//! reads, a bid is a hash that is opened after the deadline
//! (`bid_mode::COMMIT_REVEAL`).
#![no_std]

pinocchio::nostd_panic_handler!();

pub mod auction;
pub mod config;
pub mod error;
pub mod listing;
pub mod mandate;
pub mod reference;
#[cfg(feature = "per")]
pub mod sealed;
pub mod slice;
pub mod state;
pub mod token;

use pinocchio::{error::ProgramError, AccountView, Address, ProgramResult};
use rollup_kit::{magicblock, Reader};

pub use error::Error;

include!(concat!(env!("OUT_DIR"), "/program_id.rs"));

/// First data byte. Opcodes stay below 196: the undelegate callback's
/// discriminator starts with that byte and is routed before dispatch.
pub mod opcode {
    pub const INIT_CONFIG: u8 = 0;
    pub const SET_CONFIG: u8 = 1;
    pub const CREATE_MANDATE: u8 = 2;
    pub const CANCEL_MANDATE: u8 = 3;
    pub const CLOSE_MANDATE: u8 = 4;
    pub const LIST_BLOCK: u8 = 5;
    pub const DELEGATE_LISTING: u8 = 6;
    pub const INIT_REF: u8 = 7;
    pub const POST_REF: u8 = 8;
    pub const OPEN_AUCTION: u8 = 9;
    pub const PLACE_BID: u8 = 10;
    pub const CLEAR: u8 = 11;
    pub const SETTLE: u8 = 12;
    pub const CLAIM_REFUND: u8 = 13;
    pub const WITHDRAW_LISTING: u8 = 14;
    pub const SLICE_SWAP: u8 = 15;
    pub const CLOSE_BOOK: u8 = 16;
    pub const REVEAL_BID: u8 = 17;
}

pub fn process_instruction(
    program_id: &Address,
    accounts: &mut [AccountView],
    data: &[u8],
) -> ProgramResult {
    if program_id != &ID {
        return Err(ProgramError::IncorrectProgramId);
    }
    let accounts: &[AccountView] = accounts;
    if data.starts_with(&magicblock::EXTERNAL_UNDELEGATE_DISCRIMINATOR) {
        return magicblock::external_undelegate(program_id, accounts, data);
    }
    let (&tag, rest) = data.split_first().ok_or(Error::InvalidInstruction)?;
    let data = &mut Reader(rest);
    use opcode::*;
    match tag {
        INIT_CONFIG => config::init_config(program_id, accounts, data),
        SET_CONFIG => config::set_config(program_id, accounts, data),
        CREATE_MANDATE => mandate::create_mandate(program_id, accounts, data),
        CANCEL_MANDATE => mandate::cancel_mandate(program_id, accounts),
        CLOSE_MANDATE => mandate::close_mandate(program_id, accounts),
        LIST_BLOCK => listing::list_block(program_id, accounts, data),
        DELEGATE_LISTING => listing::delegate_listing(program_id, accounts),
        INIT_REF => reference::init_ref(program_id, accounts, data),
        POST_REF => reference::post_ref(program_id, accounts, data),
        OPEN_AUCTION => auction::open_auction(program_id, accounts, data),
        PLACE_BID => auction::place_bid(program_id, accounts, data),
        CLEAR => auction::clear(program_id, accounts, data),
        SETTLE => auction::settle(program_id, accounts, data),
        CLAIM_REFUND => auction::claim_refund(program_id, accounts, data),
        WITHDRAW_LISTING => listing::withdraw_listing(program_id, accounts),
        SLICE_SWAP => slice::slice_swap(program_id, accounts, data),
        CLOSE_BOOK => auction::close_book(program_id, accounts, data),
        REVEAL_BID => auction::reveal_bid(program_id, accounts, data),
        _ => Err(Error::InvalidInstruction.into()),
    }
}

#[cfg(feature = "bpf-entrypoint")]
mod entrypoint {
    use pinocchio::{no_allocator, program_entrypoint, AccountView, Address, ProgramResult};

    program_entrypoint!(process_instruction);
    // Nothing allocates, with or without the `per` feature.
    no_allocator!();

    fn process_instruction(
        program_id: &Address,
        accounts: &mut [AccountView],
        data: &[u8],
    ) -> ProgramResult {
        crate::process_instruction(program_id, accounts, data)
    }
}
