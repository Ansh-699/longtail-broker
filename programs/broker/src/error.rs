//! The program's own errors. The kit's are `0x6B00..=0x6BFF` and cover the
//! generic cases (short data, a wrong account, overflow).

use pinocchio::error::ProgramError;

#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Unknown opcode or empty data.
    InvalidInstruction = 0x7000,
    /// The signer is not the admin, reporter, owner or agent this needs.
    Unauthorized = 0x7001,
    Paused = 0x7002,
    /// A quantity, price, time or setting outside what the program accepts.
    InvalidParameter = 0x7003,
    /// The mandate is not in a status that allows this.
    WrongStatus = 0x7004,
    MandateExpired = 0x7005,
    MandateCancelled = 0x7006,
    /// The block is larger than what is left to sell.
    BlockTooLarge = 0x7007,
    /// Too early: bids are still being taken (or revealed).
    AuctionOpen = 0x7008,
    /// Too late or not started: the auction takes no bid (or reveal) now.
    AuctionClosed = 0x7009,
    /// A bid below the mandate's minimum price or the minimum quantity.
    BelowMinimum = 0x700A,
    BookFull = 0x700B,
    /// The listing is not cleared (or not settled) yet.
    NotCleared = 0x700C,
    SliceTooLarge = 0x700D,
    SliceTooSoon = 0x700E,
    /// The route's program is not the configured swap program.
    BadSwapProgram = 0x700F,
    /// The slice brought in less than `qty * min_px`.
    MinOutNotMet = 0x7010,
    /// No reference for the token newer than `REF_MAX_AGE` seconds.
    StaleRef = 0x7011,
    NothingToRefund = 0x7012,
    /// A block is out of the vault: list, or close, later.
    ListingLive = 0x7013,
    /// One bid per bidder and listing.
    DuplicateBid = 0x7014,
    /// The reveal does not match the commitment, or its cost exceeds the lock.
    BadReveal = 0x7015,
    /// The route did not take exactly the slice from the token vault.
    SliceMismatch = 0x7016,
    /// The route left a delegate or a new authority on a vault.
    VaultTampered = 0x7017,
    /// The book still holds bids to refund.
    BookNotEmpty = 0x7018,
    /// A listing in the private rollup takes no bid before its book is
    /// sealed.
    NotSealed = 0x7019,
    /// A direct bid that costs more than the listing's fixed lock.
    OverLock = 0x701A,
    /// A deployable build without the `per` feature was given a rollup
    /// validator: its token accounts would stay on mainnet, which a rollup
    /// does not write.
    NeedsPrivateBuild = 0x701B,
    /// Ephemeral custody may strand tokens. New private exposure is disabled.
    PrivateCustodyDisabled = 0x701C,
}

impl From<Error> for ProgramError {
    fn from(error: Error) -> Self {
        ProgramError::Custom(error as u32)
    }
}
