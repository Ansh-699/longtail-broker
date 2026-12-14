//! The program as the agent sees it: addresses, the instructions its roles
//! send, and the accounts it reads. The instruction bytes are checked
//! against the same fixture as the TypeScript client
//! (`clients/broker/fixtures/broker.json`), which a LiteSVM run writes.

use anyhow::{bail, Result};
use broker::{
    auction::RELEASE,
    opcode,
    state::{
        Book, Config, Listing, Mandate, Payer, RefBoard, BIDS_SEED, BLOCK_SEED, BOOK_SEED, CONFIG_SEED, CUSTODY_SEED,
        ESCROW_SEED, LISTING_SEED, MANDATE_SEED, PAYER_SEED, PROCEEDS_SEED, REF_SEED, VAULT_SEED,
    },
    token::ATA_PROGRAM_ID,
};
use feed_kit::solana::{b58, find_program_address, pubkey, AccountMeta, Instruction, Pubkey};
use rollup_kit::{
    account::Layout,
    magicblock::{
        fee_vault_address, DELEGATION_PROGRAM_ID, EPHEMERAL_VAULT_ID, MAGIC_CONTEXT_ID,
        MAGIC_PROGRAM_ID,
    },
};

use crate::seller::{ListingView, MandateView};

pub const SYSTEM_PROGRAM: Pubkey = [0; 32];

/// A creator's nonce (rollup-kit's): what the rollup makes is put at an
/// address nobody can know before the creating transaction runs.
pub type Nonce = [u8; 8];

/// The payer's board nonce and the board there, as `rpc` sees them; zeros
/// and `None` before the first board, `None` if the board is gone.
pub async fn ref_board(rpc: &feed_kit::rpc::Rpc, chain: &Chain) -> Result<(Nonce, Option<RefBoard>)> {
    let Some(payer) = rpc.account(&chain.payer()).await? else {
        bail!("no fee payer: the program is not initialised");
    };
    let nonce = read::<Payer>(&payer)?.ref_nonce;
    if nonce == [0; 8] {
        return Ok((nonce, None));
    }
    let board = rpc.account(&chain.ref_board(&nonce)).await?;
    Ok((nonce, board.map(|data| read::<RefBoard>(&data)).transpose()?))
}

/// A private listing's auction nonce, which its book keeps (the book is
/// readable: the bids are sealed in their own account); zeros before the
/// auction opened.
pub async fn book_nonce(rpc: &feed_kit::rpc::Rpc, chain: &Chain, listing: &Pubkey) -> Result<Nonce> {
    let Some(data) = rpc.account(&chain.book(listing)).await? else {
        bail!("no book for the listing");
    };
    Ok(read::<Book>(&data)?.nonce)
}

/// A fresh nonce: 8 random bytes, never all zeros (zeros mean "none yet").
pub fn new_nonce() -> Result<Nonce> {
    use std::io::Read;
    let mut nonce = [0u8; 8];
    let mut random = std::fs::File::open("/dev/urandom")?;
    while nonce == [0; 8] {
        random.read_exact(&mut nonce)?;
    }
    Ok(nonce)
}
/// `TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA`.
pub const TOKEN_PROGRAM: Pubkey = [
    6, 221, 246, 225, 215, 101, 161, 147, 217, 203, 225, 70, 206, 235, 121, 172, 28, 180, 133, 237,
    95, 91, 55, 145, 58, 140, 245, 133, 126, 255, 0, 169,
];

fn r(pubkey: Pubkey) -> AccountMeta {
    AccountMeta {
        pubkey,
        is_signer: false,
        is_writable: false,
    }
}
fn w(pubkey: Pubkey) -> AccountMeta {
    AccountMeta {
        pubkey,
        is_signer: false,
        is_writable: true,
    }
}
fn rs(pubkey: Pubkey) -> AccountMeta {
    AccountMeta {
        pubkey,
        is_signer: true,
        is_writable: false,
    }
}
fn ws(pubkey: Pubkey) -> AccountMeta {
    AccountMeta {
        pubkey,
        is_signer: true,
        is_writable: true,
    }
}

/// The owner's associated token account for `mint`.
pub fn ata(owner: &Pubkey, mint: &Pubkey) -> Pubkey {
    find_program_address(&[owner, &TOKEN_PROGRAM, mint], &ATA_PROGRAM_ID.to_bytes())
}

/// The Associated Token program's `CreateIdempotent`: `owner`'s token
/// account for `mint`, paid for by `payer`. It does nothing when the
/// account exists, and can only ever make the one at the canonical address.
pub fn create_ata(payer: &Pubkey, owner: &Pubkey, mint: &Pubkey) -> Instruction {
    Instruction {
        program_id: ATA_PROGRAM_ID.to_bytes(),
        accounts: vec![
            ws(*payer),
            w(ata(owner, mint)),
            r(*owner),
            r(*mint),
            r(SYSTEM_PROGRAM),
            r(TOKEN_PROGRAM),
        ],
        data: vec![1],
    }
}

fn id(text: &str) -> Pubkey {
    pubkey(text).expect("a constant address")
}
/// MagicBlock's ephemeral SPL token program, which takes a private listing's
/// tokens into the rollup.
pub fn espl_program() -> Pubkey {
    id("SPLxh1LVZzEkX99H6rqYizhytLWPZVV296zyYDPagv2")
}
fn permission_program() -> Pubkey {
    id("ACLseoPoyC3cBqoUtkbjZ4aDrkurZW86v19pXz2XQnp1")
}
fn hydra_program() -> Pubkey {
    id("eHyd5BU8QffvHi4GnXwxrK4WpS7pM2x9UGKHBWii7mf")
}
/// `owner`'s ephemeral token account (eata) for `mint`.
pub fn eata(owner: &Pubkey, mint: &Pubkey) -> Pubkey {
    find_program_address(&[owner, mint], &espl_program())
}
/// The ephemeral token program's vault for `mint`, and its token account.
pub fn global_vault(mint: &Pubkey) -> (Pubkey, Pubkey) {
    let vault = find_program_address(&[mint], &espl_program());
    (vault, ata(&vault, mint))
}

/// A private listing's accounts (ephemeral custody): the block and the
/// proceeds are associated accounts of the listing's custodian (`seller`),
/// the escrow the book's custodian's (`keeper`), each backed by an eata.
pub struct Private {
    pub book: Pubkey,
    pub seller: Pubkey,
    pub keeper: Pubkey,
    pub block_t: Pubkey,
    pub proceeds: Pubkey,
    pub escrow: Pubkey,
    pub block_eata: Pubkey,
    pub proceeds_eata: Pubkey,
    pub escrow_eata: Pubkey,
}

/// The quote token's symbol, for the two mints this build knows by address:
/// Orca's devnet test dollar and Circle's USDC. The program's config names
/// only the mint, and the agent's markets name only the tokens it sells, so
/// any other quote mint has no symbol here and the sentences say "quote
/// tokens".
// ponytail: two mints by address. A third needs an entry here, or a name in
// the agent's environment.
pub fn quote_symbol(mint: &Pubkey) -> Option<&'static str> {
    match b58(mint).as_str() {
        "BRjpCHtyQLNCo8gqRUr8jtdAj5AjPYQaoqbvcZiHok1k" => Some("devUSDC"),
        "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v" => Some("USDC"),
        _ => None,
    }
}

/// The name of a custom program error, for the codes this build knows: the
/// program's own (`0x7000..`, `programs/broker/src/error.rs`) and the kit's
/// (`0x6B00..`). One the program gained since is `None`, and stays a number.
pub fn error_name(code: u32) -> Option<String> {
    use broker::Error as B;
    use rollup_kit::Error as K;
    const OWN: [B; 29] = [
        B::InvalidInstruction,
        B::Unauthorized,
        B::Paused,
        B::InvalidParameter,
        B::WrongStatus,
        B::MandateExpired,
        B::MandateCancelled,
        B::BlockTooLarge,
        B::AuctionOpen,
        B::AuctionClosed,
        B::BelowMinimum,
        B::BookFull,
        B::NotCleared,
        B::SliceTooLarge,
        B::SliceTooSoon,
        B::BadSwapProgram,
        B::MinOutNotMet,
        B::StaleRef,
        B::NothingToRefund,
        B::ListingLive,
        B::DuplicateBid,
        B::BadReveal,
        B::SliceMismatch,
        B::VaultTampered,
        B::BookNotEmpty,
        B::NotSealed,
        B::OverLock,
        B::NeedsPrivateBuild,
        B::PrivateCustodyDisabled,
    ];
    const KIT: [K; 11] = [
        K::InvalidInstruction,
        K::InvalidAccount,
        K::AlreadyInitialized,
        K::ArithmeticOverflow,
        K::Unauthorized,
        K::MagicBlockInvalidAccount,
        K::InvalidValue,
        K::ConfidenceTooWide,
        K::StalePost,
        K::MoveTooLarge,
        K::AddressTaken,
    ];
    let own = OWN.iter().find(|error| **error as u32 == code).map(|error| format!("{error:?}"));
    own.or_else(|| KIT.iter().find(|error| **error as u32 == code).map(|error| format!("kit {error:?}")))
}

/// An account of the program, copied out of bytes an RPC returned.
pub fn read<T: Layout + Copy>(data: &[u8]) -> Result<T> {
    if data.len() < size_of::<T>() || data[..8] != T::DISC {
        bail!(
            "not a {} account",
            String::from_utf8_lossy(&T::DISC).trim_end_matches('_')
        );
    }
    // SAFETY: the length was checked, and every program account is a
    // `repr(C)` struct of integers and byte arrays, valid for any bytes.
    Ok(unsafe { std::ptr::read_unaligned(data.as_ptr().cast::<T>()) })
}

pub fn mandate_view(m: &Mandate) -> MandateView {
    MandateView {
        status: m.status,
        qty_total: m.qty_total,
        qty_sold: m.qty_sold,
        min_px: m.min_px,
        max_slice_qty: m.max_slice_qty,
        min_gap: m.min_gap,
        expiry: m.expiry,
        last_slice_at: m.last_slice_at,
        listings: m.listings,
    }
}

/// `on_mainnet`, `opened` and `book_open` are not in the listing's bytes:
/// the caller knows them from the account's owner, its own log and whether
/// the book account exists.
pub fn listing_view(l: &Listing, on_mainnet: bool, opened: bool, book_open: bool) -> ListingView {
    ListingView {
        status: l.status,
        withdrawn: l.withdrawn != 0,
        delegated: l.delegated != 0,
        on_mainnet,
        deadline: l.deadline,
        reveal_until: l.reveal_until,
        committed_at: l.committed_at,
        opened,
        book_open,
        sold: l.clear_qty > 0,
        // The agent schedules the clearing crank whenever it opens a private listing.
        cranked: l.custody == broker::state::custody_kind::EPHEMERAL,
        // Read from the rollup by the runner, for a private book.
        locks_left: false,
    }
}

/// The deployed program and how it is configured.
#[derive(Clone, Copy, Debug)]
pub struct Chain {
    pub program: Pubkey,
    /// The MagicBlock validator, or `None` in local mode.
    pub validator: Option<Pubkey>,
    pub usdc_mint: Pubkey,
}

impl Chain {
    /// From the program's config account.
    pub fn from_config(program: Pubkey, config: &Config) -> Self {
        Self {
            program,
            validator: config.rollup().then_some(config.validator),
            usdc_mint: config.usdc_mint,
        }
    }

    fn pda(&self, seeds: &[&[u8]]) -> Pubkey {
        find_program_address(seeds, &self.program)
    }
    pub fn config(&self) -> Pubkey {
        self.pda(&[CONFIG_SEED])
    }
    pub fn payer(&self) -> Pubkey {
        self.pda(&[PAYER_SEED])
    }
    /// A private listing's sealed bids: `["bids", book, nonce]`, the nonce
    /// kept by the book.
    pub fn bids(&self, book: &Pubkey, nonce: &Nonce) -> Pubkey {
        self.pda(&[BIDS_SEED, book, nonce])
    }
    /// The reference board at the payer's nonce (`Payer.ref_nonce`).
    pub fn ref_board(&self, nonce: &Nonce) -> Pubkey {
        self.pda(&[REF_SEED, nonce])
    }
    pub fn mandate(&self, owner: &Pubkey, id: u64) -> Pubkey {
        self.pda(&[MANDATE_SEED, owner, &id.to_le_bytes()])
    }
    pub fn vault(&self, mandate: &Pubkey, mint: &Pubkey) -> Pubkey {
        self.pda(&[VAULT_SEED, mandate, mint])
    }
    pub fn listing(&self, mandate: &Pubkey, n: u32) -> Pubkey {
        self.pda(&[LISTING_SEED, mandate, &n.to_le_bytes()])
    }
    pub fn book(&self, listing: &Pubkey) -> Pubkey {
        self.pda(&[BOOK_SEED, listing])
    }
    pub fn block_t(&self, listing: &Pubkey) -> Pubkey {
        self.pda(&[BLOCK_SEED, listing])
    }
    pub fn proceeds(&self, listing: &Pubkey) -> Pubkey {
        self.pda(&[PROCEEDS_SEED, listing])
    }
    pub fn escrow(&self, listing: &Pubkey) -> Pubkey {
        self.pda(&[ESCROW_SEED, listing])
    }
    /// `["custody", of, nonce]`: who owns a private listing's token
    /// accounts, the nonce being the listing's `custody_nonce`.
    pub fn custodian(&self, of: &Pubkey, nonce: &Nonce) -> Pubkey {
        self.pda(&[CUSTODY_SEED, of, nonce])
    }
    pub fn private(&self, listing: &Pubkey, mint: &Pubkey, custody: &Nonce) -> Private {
        let book = self.book(listing);
        let (seller, keeper) = (self.custodian(listing, custody), self.custodian(&book, custody));
        Private {
            book,
            seller,
            keeper,
            block_t: ata(&seller, mint),
            proceeds: ata(&seller, &self.usdc_mint),
            escrow: ata(&keeper, &self.usdc_mint),
            block_eata: eata(&seller, mint),
            proceeds_eata: eata(&seller, &self.usdc_mint),
            escrow_eata: eata(&keeper, &self.usdc_mint),
        }
    }

    fn ix(&self, data: Vec<u8>, accounts: Vec<AccountMeta>) -> Instruction {
        Instruction {
            program_id: self.program,
            accounts,
            data,
        }
    }

    /// `[buffer (w), record (w), metadata (w), delegation_program, program]`.
    fn delegation_tail(&self, account: &Pubkey) -> [AccountMeta; 5] {
        let dlp = DELEGATION_PROGRAM_ID.to_bytes();
        [
            w(self.pda(&[b"buffer", account])),
            w(find_program_address(&[b"delegation", account], &dlp)),
            w(find_program_address(&[b"delegation-metadata", account], &dlp)),
            r(dlp),
            r(self.program),
        ]
    }

    /// `[magic_context (w), fee_vault (w), magic_program]`, or nothing in
    /// local mode.
    fn commit_tail(&self) -> Vec<AccountMeta> {
        match &self.validator {
            Some(validator) => vec![
                w(MAGIC_CONTEXT_ID.to_bytes()),
                w(fee_vault_address(validator).to_bytes()),
                r(MAGIC_PROGRAM_ID.to_bytes()),
            ],
            None => vec![],
        }
    }

    /// 2 `create_mandate`: the house selling what it bought.
    #[allow(clippy::too_many_arguments)]
    pub fn create_mandate(
        &self,
        owner: &Pubkey,
        id: u64,
        agent: &Pubkey,
        mint: &Pubkey,
        qty_total: u64,
        min_px: u64,
        max_slice_qty: u64,
        min_gap: u32,
        expiry: i64,
    ) -> Instruction {
        let mandate = self.mandate(owner, id);
        let mut data = vec![opcode::CREATE_MANDATE];
        data.extend_from_slice(&id.to_le_bytes());
        data.extend_from_slice(agent);
        data.extend_from_slice(&qty_total.to_le_bytes());
        data.extend_from_slice(&min_px.to_le_bytes());
        data.extend_from_slice(&max_slice_qty.to_le_bytes());
        data.extend_from_slice(&min_gap.to_le_bytes());
        data.extend_from_slice(&expiry.to_le_bytes());
        self.ix(
            data,
            vec![
                ws(*owner),
                r(self.config()),
                w(mandate),
                r(*mint),
                r(self.usdc_mint),
                w(self.vault(&mandate, mint)),
                w(self.vault(&mandate, &self.usdc_mint)),
                w(ata(owner, mint)),
                r(TOKEN_PROGRAM),
                r(SYSTEM_PROGRAM),
            ],
        )
    }

    /// 5 `list_block`; `n` is the mandate's `listings`, `bid_lock` what
    /// every direct bid locks (0: its exact cost).
    #[allow(clippy::too_many_arguments)]
    pub fn list_block(
        &self,
        agent: &Pubkey,
        mandate: &Pubkey,
        n: u32,
        mint: &Pubkey,
        block_qty: u64,
        deadline: i64,
        bid_lock: u64,
        nonce: &Nonce,
    ) -> Instruction {
        let listing = self.listing(mandate, n);
        let mut data = vec![opcode::LIST_BLOCK];
        data.extend_from_slice(&block_qty.to_le_bytes());
        data.extend_from_slice(&deadline.to_le_bytes());
        data.extend_from_slice(&bid_lock.to_le_bytes());
        data.extend_from_slice(nonce);
        self.ix(
            data,
            vec![
                ws(*agent),
                r(self.config()),
                w(*mandate),
                w(listing),
                w(self.book(&listing)),
                w(self.vault(mandate, mint)),
                w(self.block_t(&listing)),
                w(self.proceeds(&listing)),
                w(self.escrow(&listing)),
                r(*mint),
                r(self.usdc_mint),
                r(TOKEN_PROGRAM),
                r(SYSTEM_PROGRAM),
            ],
        )
    }

    /// 6 `delegate_listing`: with both delegation tails in rollup mode.
    pub fn delegate_listing(&self, agent: &Pubkey, mandate: &Pubkey, listing: &Pubkey) -> Instruction {
        let book = self.book(listing);
        let mut accounts = vec![
            ws(*agent),
            r(self.config()),
            r(*mandate),
            w(*listing),
            w(book),
            r(SYSTEM_PROGRAM),
        ];
        if self.validator.is_some() {
            accounts.extend(self.delegation_tail(listing));
            accounts.extend(self.delegation_tail(&book));
        }
        self.ix(vec![opcode::DELEGATE_LISTING], accounts)
    }

    /// 7 `init_ref` at a fresh `nonce`; `kept` is the payer's nonce when it
    /// holds one (only a board that is gone is made again).
    pub fn init_ref(&self, reporter: &Pubkey, nonce: &Nonce, kept: Option<&Nonce>) -> Instruction {
        let mut accounts = vec![
            ws(*reporter),
            r(self.config()),
            w(self.payer()),
            w(self.ref_board(nonce)),
            r(SYSTEM_PROGRAM),
            w(EPHEMERAL_VAULT_ID.to_bytes()),
            r(MAGIC_PROGRAM_ID.to_bytes()),
        ];
        if let Some(kept) = kept.filter(|kept| **kept != [0; 8]) {
            accounts.push(r(self.ref_board(kept)));
        }
        let mut data = vec![opcode::INIT_REF];
        data.extend_from_slice(nonce);
        self.ix(data, accounts)
    }

    /// 8 `post_ref`.
    #[allow(clippy::too_many_arguments)]
    pub fn post_ref(
        &self,
        reporter: &Pubkey,
        index: u8,
        mint: &Pubkey,
        mid_px: u64,
        confidence: u64,
        r_token: u64,
        r_usdc: u64,
        fee_bps: u16,
        publish_time: i64,
        ref_nonce: &Nonce,
    ) -> Instruction {
        let mut data = vec![opcode::POST_REF, index];
        data.extend_from_slice(mint);
        data.extend_from_slice(&mid_px.to_le_bytes());
        data.extend_from_slice(&confidence.to_le_bytes());
        data.extend_from_slice(&r_token.to_le_bytes());
        data.extend_from_slice(&r_usdc.to_le_bytes());
        data.extend_from_slice(&fee_bps.to_le_bytes());
        data.extend_from_slice(&publish_time.to_le_bytes());
        self.ix(
            data,
            vec![rs(*reporter), r(self.config()), w(self.ref_board(ref_nonce)), r(self.payer())],
        )
    }

    /// 9 `open_auction` on the reference in slot `index`.
    pub fn open_auction(&self, agent: &Pubkey, mandate: &Pubkey, listing: &Pubkey, index: u8, ref_nonce: &Nonce) -> Instruction {
        self.ix(
            vec![opcode::OPEN_AUCTION, index],
            vec![
                rs(*agent),
                r(self.config()),
                r(*mandate),
                r(*listing),
                w(self.book(listing)),
                r(self.ref_board(ref_nonce)),
                r(self.payer()),
            ],
        )
    }

    fn bid(&self, bidder: &Pubkey, listing: &Pubkey, data: Vec<u8>) -> Instruction {
        self.ix(
            data,
            vec![
                rs(*bidder),
                r(self.config()),
                r(*listing),
                w(self.book(listing)),
                w(ata(bidder, &self.usdc_mint)),
                w(self.escrow(listing)),
                r(TOKEN_PROGRAM),
            ],
        )
    }

    /// 10 `place_bid` on a direct listing.
    pub fn place_bid(&self, bidder: &Pubkey, listing: &Pubkey, px: u64, qty: u64) -> Instruction {
        let mut data = vec![opcode::PLACE_BID];
        data.extend_from_slice(&px.to_le_bytes());
        data.extend_from_slice(&qty.to_le_bytes());
        self.bid(bidder, listing, data)
    }

    /// 10 `place_bid` on a commit-and-reveal listing.
    pub fn place_sealed_bid(
        &self,
        bidder: &Pubkey,
        listing: &Pubkey,
        commitment: &[u8; 32],
        locked: u64,
    ) -> Instruction {
        let mut data = vec![opcode::PLACE_BID];
        data.extend_from_slice(commitment);
        data.extend_from_slice(&locked.to_le_bytes());
        self.bid(bidder, listing, data)
    }

    /// 17 `reveal_bid`.
    pub fn reveal_bid(&self, listing: &Pubkey, bidder: &Pubkey, px: u64, qty: u64, salt: &[u8; 32]) -> Instruction {
        let mut data = vec![opcode::REVEAL_BID];
        data.extend_from_slice(bidder);
        data.extend_from_slice(&px.to_le_bytes());
        data.extend_from_slice(&qty.to_le_bytes());
        data.extend_from_slice(salt);
        self.ix(data, vec![r(*listing), w(self.book(listing))])
    }

    /// 11 `clear`.
    /// 11 `clear`; `nonce` is a private listing's auction nonce once it
    /// opened, for its sealed bids.
    pub fn clear(&self, mandate: &Pubkey, listing: &Pubkey, nonce: Option<&Nonce>) -> Instruction {
        let book = self.book(listing);
        let mut accounts = vec![r(*mandate), w(*listing), w(book)];
        if let Some(nonce) = nonce.filter(|nonce| **nonce != [0; 8]) {
            accounts.push(w(self.bids(&book, nonce)));
        }
        self.ix(vec![opcode::CLEAR], accounts)
    }

    /// 12 `settle`; `delegated` is the listing's flag and adds the commit
    /// tail. `winner` is all zeros for an unsold listing.
    pub fn settle(
        &self,
        mandate: &Pubkey,
        listing: &Pubkey,
        winner: &Pubkey,
        mint: &Pubkey,
        delegated: bool,
    ) -> Instruction {
        let mut accounts = vec![
            r(self.config()),
            w(self.payer()),
            r(*mandate),
            w(*listing),
            w(self.book(listing)),
            w(self.block_t(listing)),
            w(self.proceeds(listing)),
            w(self.escrow(listing)),
            w(ata(winner, mint)),
            w(ata(winner, &self.usdc_mint)),
            r(TOKEN_PROGRAM),
        ];
        if delegated {
            accounts.extend(self.commit_tail());
        }
        self.ix(vec![opcode::SETTLE], accounts)
    }

    /// The settle transaction on the base ledger in SPL custody: `settle`
    /// refuses when the winner's token account or USDC account is missing
    /// (`auction.rs:458-459`), so both are created first if they are, paid
    /// for by `payer` (the agent). Only ever for the winner: an unsold
    /// listing has none and gets `settle` alone, and a loser's refund never
    /// creates anything.
    pub fn settle_paying_winner(
        &self,
        payer: &Pubkey,
        mandate: &Pubkey,
        listing: &Pubkey,
        winner: &Pubkey,
        mint: &Pubkey,
        delegated: bool,
    ) -> Vec<Instruction> {
        let settle = self.settle(mandate, listing, winner, mint, delegated);
        if *winner == [0; 32] {
            return vec![settle];
        }
        vec![create_ata(payer, winner, mint), create_ata(payer, winner, &self.usdc_mint), settle]
    }

    /// 13 `claim_refund`, paid to the bidder whoever sends it.
    pub fn claim_refund(&self, listing: &Pubkey, bidder: &Pubkey) -> Instruction {
        let mut data = vec![opcode::CLAIM_REFUND];
        data.extend_from_slice(bidder);
        self.ix(
            data,
            vec![
                w(self.book(listing)),
                w(self.escrow(listing)),
                w(ata(bidder, &self.usdc_mint)),
                r(TOKEN_PROGRAM),
            ],
        )
    }

    /// 14 `withdraw_listing`.
    pub fn withdraw_listing(&self, mandate: &Pubkey, listing: &Pubkey, mint: &Pubkey, agent: &Pubkey) -> Instruction {
        self.ix(
            vec![opcode::WITHDRAW_LISTING],
            vec![
                w(*mandate),
                w(*listing),
                w(self.vault(mandate, mint)),
                w(self.vault(mandate, &self.usdc_mint)),
                w(self.block_t(listing)),
                w(self.proceeds(listing)),
                w(*agent),
                r(TOKEN_PROGRAM),
            ],
        )
    }

    /// 16 `close_book`; `in_rollup` is the first call on a delegated book
    /// and adds the commit tail.
    pub fn close_book(
        &self,
        mandate: &Pubkey,
        listing: &Pubkey,
        sink: &Pubkey,
        agent: &Pubkey,
        in_rollup: bool,
    ) -> Instruction {
        let mut accounts = vec![
            r(self.config()),
            w(self.payer()),
            r(*mandate),
            r(*listing),
            w(self.book(listing)),
            w(self.escrow(listing)),
            w(*sink),
            w(*agent),
            r(TOKEN_PROGRAM),
        ];
        if in_rollup {
            accounts.extend(self.commit_tail());
        }
        self.ix(vec![opcode::CLOSE_BOOK], accounts)
    }

    // --- The private path (a `per` build in rollup mode), the same accounts
    // as `clients/broker/src/private.ts`, checked against the fixture the
    // `per` build's LiteSVM run writes (`fixtures/private.json`).

    /// 5 `list_block` in ephemeral custody: opens the custodians' accounts
    /// and eatas and deposits the block. `bid_lock` is what every bid locks.
    #[allow(clippy::too_many_arguments)]
    pub fn list_block_private(
        &self,
        agent: &Pubkey,
        mandate: &Pubkey,
        n: u32,
        mint: &Pubkey,
        block_qty: u64,
        deadline: i64,
        bid_lock: u64,
        nonce: &Nonce,
    ) -> Instruction {
        let listing = self.listing(mandate, n);
        let p = self.private(&listing, mint, nonce);
        let mut data = vec![opcode::LIST_BLOCK];
        data.extend_from_slice(&block_qty.to_le_bytes());
        data.extend_from_slice(&deadline.to_le_bytes());
        data.extend_from_slice(&bid_lock.to_le_bytes());
        data.extend_from_slice(nonce);
        self.ix(
            data,
            vec![
                ws(*agent),
                r(self.config()),
                w(*mandate),
                w(listing),
                w(p.book),
                w(self.vault(mandate, mint)),
                w(p.block_t),
                w(p.proceeds),
                w(p.escrow),
                r(*mint),
                r(self.usdc_mint),
                r(TOKEN_PROGRAM),
                r(SYSTEM_PROGRAM),
                r(p.seller),
                r(p.keeper),
                r(espl_program()),
                r(ATA_PROGRAM_ID.to_bytes()),
                w(p.block_eata),
                w(p.proceeds_eata),
                w(p.escrow_eata),
            ],
        )
    }

    /// 6 `delegate_listing` in ephemeral custody: the block deposited from
    /// the mandate's vault, then the three eatas, the listing and the book
    /// to the rollup, in one instruction.
    pub fn delegate_listing_private(&self, agent: &Pubkey, mandate: &Pubkey, listing: &Pubkey, mint: &Pubkey, custody: &Nonce) -> Instruction {
        let p = self.private(listing, mint, custody);
        let dlp = DELEGATION_PROGRAM_ID.to_bytes();
        let (vault, vault_token) = global_vault(mint);
        let mut accounts = vec![
            ws(*agent),
            r(self.config()),
            r(*mandate),
            w(*listing),
            w(p.book),
            r(SYSTEM_PROGRAM),
            r(espl_program()),
            w(self.vault(mandate, mint)),
            r(*mint),
            r(vault),
            w(vault_token),
            r(TOKEN_PROGRAM),
        ];
        for e in [p.block_eata, p.proceeds_eata, p.escrow_eata] {
            accounts.extend([
                w(e),
                w(find_program_address(&[b"buffer", &e], &espl_program())),
                w(find_program_address(&[b"delegation", &e], &dlp)),
                w(find_program_address(&[b"delegation-metadata", &e], &dlp)),
            ]);
        }
        accounts.extend(self.delegation_tail(listing));
        accounts.extend(self.delegation_tail(&p.book));
        self.ix(vec![opcode::DELEGATE_LISTING], accounts)
    }

    /// 9 `open_auction` in the private rollup: seals the book, then the
    /// reserve; with `crank`, `clear` is scheduled on Hydra at the deadline.
    /// `nonce` is fresh: the clearing crank's seed ends with it (rollup-kit's
    /// `crank::nonce_seed`) and the book keeps it.
    #[allow(clippy::too_many_arguments)]
    pub fn open_auction_private(&self, agent: &Pubkey, mandate: &Pubkey, listing: &Pubkey, index: u8, crank: bool, ref_nonce: &Nonce, nonce: &Nonce) -> Instruction {
        let book = self.book(listing);
        let bids = self.bids(&book, nonce);
        let mut accounts = vec![
            rs(*agent),
            r(self.config()),
            r(*mandate),
            r(*listing),
            w(book),
            r(self.ref_board(ref_nonce)),
            w(self.payer()),
            w(bids),
            w(find_program_address(&[b"permission:", &bids], &permission_program())),
            w(EPHEMERAL_VAULT_ID.to_bytes()),
            r(MAGIC_PROGRAM_ID.to_bytes()),
            r(permission_program()),
        ];
        if crank {
            accounts.extend([w(self.clear_crank(listing, nonce)), r(hydra_program())]);
        }
        let mut data = vec![opcode::OPEN_AUCTION, index];
        data.extend_from_slice(nonce);
        self.ix(data, accounts)
    }

    /// The crank that clears `listing`: `["crank", payer, seed]` under
    /// Hydra, the seed being the listing's address with the auction's nonce
    /// in its last 8 bytes.
    pub fn clear_crank(&self, listing: &Pubkey, nonce: &Nonce) -> Pubkey {
        let mut seed = *listing;
        seed[24..].copy_from_slice(nonce);
        find_program_address(&[b"crank", &self.payer(), &seed], &hydra_program())
    }

    /// 10 `place_bid` on a sealed book, from the bidder's dollars in the rollup.
    pub fn place_bid_private(&self, bidder: &Pubkey, listing: &Pubkey, px: u64, qty: u64, nonce: &Nonce, custody: &Nonce) -> Instruction {
        let book = self.book(listing);
        let mut data = vec![opcode::PLACE_BID];
        data.extend_from_slice(&px.to_le_bytes());
        data.extend_from_slice(&qty.to_le_bytes());
        self.ix(
            data,
            vec![
                rs(*bidder),
                r(self.config()),
                r(*listing),
                w(book),
                w(ata(bidder, &self.usdc_mint)),
                w(ata(&self.custodian(&book, custody), &self.usdc_mint)),
                r(TOKEN_PROGRAM),
                w(self.bids(&book, nonce)),
            ],
        )
    }

    /// 12 `settle` in the private rollup. The winner's accounts are only
    /// named (read-only): it is paid on mainnet, by `withdraw_listing`.
    /// `release` other than 0 is settle's release form: the eatas it names
    /// (1: the block's, 2: the proceeds', 3: both) of a settled listing sent
    /// back again, every other account read-only.
    #[allow(clippy::too_many_arguments)]
    pub fn settle_private(&self, mandate: &Pubkey, listing: &Pubkey, winner: &Pubkey, mint: &Pubkey, nonce: &Nonce, custody: &Nonce, release: u8) -> Instruction {
        let p = self.private(listing, mint, custody);
        let own = if release == 0 { w } else { r };
        let sends = |bit: u8| if release == 0 || release & bit != 0 { w } else { r };
        let mut accounts = vec![
            r(self.config()),
            own(self.payer()),
            r(*mandate),
            own(*listing),
            own(p.book),
            sends(1)(p.block_t),
            sends(2)(p.proceeds),
            own(p.escrow),
            r(ata(winner, mint)),
            r(ata(winner, &self.usdc_mint)),
            r(TOKEN_PROGRAM),
            r(p.seller),
            r(p.keeper),
            own(self.bids(&p.book, nonce)),
            r(espl_program()),
            r(p.block_eata),
            r(p.proceeds_eata),
        ];
        accounts.extend(self.commit_tail());
        let data = if release == 0 { vec![opcode::SETTLE] } else { vec![opcode::SETTLE, RELEASE, release] };
        self.ix(data, accounts)
    }

    /// 13 `claim_refund` in the private rollup, paid to the bidder.
    pub fn claim_refund_private(&self, listing: &Pubkey, bidder: &Pubkey, nonce: &Nonce, custody: &Nonce) -> Instruction {
        let book = self.book(listing);
        let keeper = self.custodian(&book, custody);
        let mut data = vec![opcode::CLAIM_REFUND];
        data.extend_from_slice(bidder);
        self.ix(
            data,
            vec![
                w(book),
                w(ata(&keeper, &self.usdc_mint)),
                w(ata(bidder, &self.usdc_mint)),
                r(TOKEN_PROGRAM),
                r(keeper),
                w(self.bids(&book, nonce)),
            ],
        )
    }

    /// 14 `withdraw_listing` in ephemeral custody (mainnet): the eatas'
    /// balances out, the rest to the vaults, and the `winner` (if any) paid
    /// at its associated token accounts.
    pub fn withdraw_listing_private(&self, mandate: &Pubkey, listing: &Pubkey, mint: &Pubkey, agent: &Pubkey, winner: Option<&Pubkey>, custody: &Nonce) -> Instruction {
        let p = self.private(listing, mint, custody);
        let ((vault, vault_token), (usdc_vault, usdc_vault_token)) = (global_vault(mint), global_vault(&self.usdc_mint));
        let mut accounts = vec![
            w(*mandate),
            w(*listing),
            w(self.vault(mandate, mint)),
            w(self.vault(mandate, &self.usdc_mint)),
            w(p.block_t),
            w(p.proceeds),
            w(*agent),
            r(TOKEN_PROGRAM),
            r(p.seller),
            r(espl_program()),
            r(*mint),
            r(self.usdc_mint),
            w(p.block_eata),
            r(vault),
            w(vault_token),
            w(p.proceeds_eata),
            r(usdc_vault),
            w(usdc_vault_token),
        ];
        if let Some(winner) = winner {
            accounts.extend([w(ata(winner, mint)), w(ata(winner, &self.usdc_mint))]);
        }
        self.ix(vec![opcode::WITHDRAW_LISTING], accounts)
    }

    /// 16 `close_book` in ephemeral custody: `in_rollup` is the first call,
    /// which sends the escrow's eata and the book back (the sink and the
    /// agent go read-only there: the rollup refuses a writable account it
    /// does not hold that stays unchanged); then the call on mainnet, which
    /// also empties and closes the escrow's eata.
    /// `flag`: 0, or in the rollup `RETRY` (the book's commit scheduled
    /// again) or `RELEASE` (the escrow's eata sent back again, every account
    /// but the escrow and the commit tail read-only).
    #[allow(clippy::too_many_arguments)]
    pub fn close_book_private(&self, mandate: &Pubkey, listing: &Pubkey, sink: &Pubkey, agent: &Pubkey, in_rollup: bool, custody: &Nonce, flag: u8) -> Instruction {
        let book = self.book(listing);
        let keeper = self.custodian(&book, custody);
        let mainnet = if in_rollup { r } else { w };
        let own = if flag == RELEASE { r } else { w };
        let mut accounts = vec![
            r(self.config()),
            own(self.payer()),
            r(*mandate),
            r(*listing),
            own(book),
            w(ata(&keeper, &self.usdc_mint)),
            mainnet(*sink),
            mainnet(*agent),
            r(TOKEN_PROGRAM),
            r(keeper),
        ];
        if in_rollup {
            accounts.extend([r(espl_program()), r(eata(&keeper, &self.usdc_mint))]);
            accounts.extend(self.commit_tail());
        } else {
            let (vault, vault_token) = global_vault(&self.usdc_mint);
            accounts.extend([r(espl_program()), r(self.usdc_mint), w(eata(&keeper, &self.usdc_mint)), r(vault), w(vault_token)]);
        }
        let data = if flag == 0 { vec![opcode::CLOSE_BOOK] } else { vec![opcode::CLOSE_BOOK, flag] };
        self.ix(data, accounts)
    }

    /// 15 `slice_swap` through `swap_program` with the route as given.
    #[allow(clippy::too_many_arguments)]
    pub fn slice_swap(
        &self,
        agent: &Pubkey,
        mandate: &Pubkey,
        mint: &Pubkey,
        qty: u64,
        swap_program: &Pubkey,
        route: Vec<AccountMeta>,
        route_data: &[u8],
    ) -> Instruction {
        let mut data = vec![opcode::SLICE_SWAP];
        data.extend_from_slice(&qty.to_le_bytes());
        data.extend_from_slice(route_data);
        let mut accounts = vec![
            rs(*agent),
            r(self.config()),
            w(*mandate),
            w(self.vault(mandate, mint)),
            w(self.vault(mandate, &self.usdc_mint)),
            r(*swap_program),
        ];
        accounts.extend(route);
        self.ix(data, accounts)
    }
}

/// The reference the board holds for `mint`, with its slot index.
pub fn ref_slot(board: &RefBoard, mint: &Pubkey) -> Option<(u8, broker::state::RefSlot)> {
    board
        .slots
        .iter()
        .position(|slot| slot.mint == *mint)
        .map(|index| (index as u8, board.slots[index]))
}

/// The first free slot of the board, for a token it does not hold yet.
pub fn free_slot(board: &RefBoard) -> Option<u8> {
    board
        .slots
        .iter()
        .position(|slot| slot.mint == [0; 32])
        .map(|index| index as u8)
}

/// The live bids of a book the agent can read (commit and reveal, or local
/// mode). In the private rollup the book is sealed and this is never called.
pub fn bidders(book: &Book) -> Vec<Pubkey> {
    book.entries
        .iter()
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.bidder)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use broker::state::{listing_status, mandate_status};
    use feed_kit::solana::{b58, pubkey};
    use serde_json::Value;

    const FIXTURE: &str = include_str!("../../clients/broker/fixtures/broker.json");

    fn fixture() -> Value {
        serde_json::from_str(FIXTURE).unwrap()
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn settling_creates_the_winner_accounts_first_and_nothing_for_an_unsold_listing() {
        let c = Chain {
            program: [7; 32],
            validator: None,
            usdc_mint: [6; 32],
        };
        let (agent, mandate, listing, winner, mint) = ([1; 32], [2; 32], [3; 32], [4; 32], [5; 32]);
        let sent = c.settle_paying_winner(&agent, &mandate, &listing, &winner, &mint, false);
        assert_eq!(sent.len(), 3);
        // CreateIdempotent for the winner's token account and its USDC
        // account, each paid by the agent.
        for (create, of) in [(&sent[0], mint), (&sent[1], c.usdc_mint)] {
            assert_eq!(create.program_id, ATA_PROGRAM_ID.to_bytes());
            assert_eq!(create.data, [1]);
            let payer = &create.accounts[0];
            assert_eq!((payer.pubkey, payer.is_signer, payer.is_writable), (agent, true, true));
            let keys: Vec<Pubkey> = create.accounts.iter().map(|meta| meta.pubkey).collect();
            assert_eq!(keys, [agent, ata(&winner, &of), winner, of, SYSTEM_PROGRAM, TOKEN_PROGRAM]);
            assert!(create.accounts[1].is_writable && !create.accounts[2].is_signer);
        }
        // Then `settle` as it always was, paying into exactly those two accounts.
        let settle = c.settle(&mandate, &listing, &winner, &mint, false);
        assert_eq!(sent[2].data, [opcode::SETTLE]);
        assert_eq!(sent[2].program_id, c.program);
        let keys = |ix: &Instruction| ix.accounts.iter().map(|meta| meta.pubkey).collect::<Vec<_>>();
        assert_eq!(keys(&sent[2]), keys(&settle));
        assert_eq!(sent[2].accounts[8].pubkey, sent[0].accounts[1].pubkey);
        assert_eq!(sent[2].accounts[9].pubkey, sent[1].accounts[1].pubkey);
        // Nothing sold: no winner, so nothing is created for anybody.
        let unsold = c.settle_paying_winner(&agent, &mandate, &listing, &[0; 32], &mint, false);
        assert_eq!(unsold.len(), 1);
        assert_eq!((unsold[0].program_id, unsold[0].data.clone()), (c.program, vec![opcode::SETTLE]));
    }

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    /// Reads a recorded instruction's arguments.
    struct Args<'a>(&'a Value);
    impl Args<'_> {
        fn key(&self, name: &str) -> Pubkey {
            pubkey(self.0[name].as_str().unwrap_or_else(|| panic!("{name}"))).unwrap()
        }
        fn u64(&self, name: &str) -> u64 {
            match &self.0[name] {
                Value::String(text) => text.parse().unwrap(),
                other => other.as_u64().unwrap_or_else(|| panic!("{name}")),
            }
        }
        fn bytes32(&self, name: &str) -> [u8; 32] {
            unhex(self.0[name].as_str().unwrap()).try_into().unwrap()
        }
        fn nonce(&self, name: &str) -> Nonce {
            unhex(self.0[name].as_str().unwrap()).try_into().unwrap()
        }
    }

    fn chain(f: &Value, rollup: bool) -> Chain {
        Chain {
            program: pubkey(f["programId"].as_str().unwrap()).unwrap(),
            validator: rollup.then(|| pubkey(f["inputs"]["validator"].as_str().unwrap()).unwrap()),
            usdc_mint: pubkey(f["inputs"]["usdcMint"].as_str().unwrap()).unwrap(),
        }
    }

    /// The agent's builder for a recorded instruction, or `None` for the
    /// ones only an admin or an owner sends.
    fn build(f: &Value, name: &str, a: &Args) -> Option<Instruction> {
        let (rollup, local) = (chain(f, true), chain(f, false));
        Some(match name {
            "createMandate" => rollup.create_mandate(
                &a.key("owner"),
                a.u64("id"),
                &a.key("agent"),
                &a.key("mint"),
                a.u64("qtyTotal"),
                a.u64("minPx"),
                a.u64("maxSliceQty"),
                a.u64("minGap") as u32,
                a.u64("expiry") as i64,
            ),
            "listBlock" => rollup.list_block(
                &a.key("agent"),
                &a.key("mandate"),
                a.u64("n") as u32,
                &a.key("mint"),
                a.u64("blockQty"),
                a.u64("deadline") as i64,
                0,
                &a.nonce("nonce"),
            ),
            "delegateListing" => rollup.delegate_listing(&a.key("agent"), &a.key("mandate"), &a.key("listing")),
            "delegateListingLocal" => local.delegate_listing(&a.key("agent"), &a.key("mandate"), &a.key("listing")),
            "initRef" => rollup.init_ref(&a.key("reporter"), &a.nonce("nonce"), None),
            "postRef" => rollup.post_ref(
                &a.key("reporter"),
                a.u64("index") as u8,
                &a.key("mint"),
                a.u64("midPx"),
                a.u64("confidence"),
                a.u64("rToken"),
                a.u64("rUsdc"),
                a.u64("feeBps") as u16,
                a.u64("publishTime") as i64,
                &a.nonce("refNonce"),
            ),
            "openAuction" => rollup.open_auction(&a.key("agent"), &a.key("mandate"), &a.key("listing"), a.u64("index") as u8, &a.nonce("refNonce")),
            "placeBid" => rollup.place_bid(&a.key("bidder"), &a.key("listing"), a.u64("px"), a.u64("qty")),
            "placeSealedBid" => {
                let (listing, bidder) = (a.key("listing"), a.key("bidder"));
                let hash = broker::auction::commitment(&listing, &bidder, a.u64("px"), a.u64("qty"), &a.bytes32("salt"));
                local.place_sealed_bid(&bidder, &listing, &hash, a.u64("locked"))
            }
            "revealBid" => local.reveal_bid(&a.key("listing"), &a.key("bidder"), a.u64("px"), a.u64("qty"), &a.bytes32("salt")),
            "clear" => rollup.clear(&a.key("mandate"), &a.key("listing"), None),
            "settle" => rollup.settle(&a.key("mandate"), &a.key("listing"), &a.key("winner"), &a.key("mint"), true),
            "settleLocal" => local.settle(&a.key("mandate"), &a.key("listing"), &a.key("winner"), &a.key("mint"), false),
            "claimRefund" => rollup.claim_refund(&a.key("listing"), &a.key("bidder")),
            "withdrawListing" => rollup.withdraw_listing(&a.key("mandate"), &a.key("listing"), &a.key("mint"), &a.key("agent")),
            "closeBookInRollup" => rollup.close_book(&a.key("mandate"), &a.key("listing"), &a.key("sink"), &a.key("agent"), true),
            "closeBook" => rollup.close_book(&a.key("mandate"), &a.key("listing"), &a.key("sink"), &a.key("agent"), false),
            "sliceSwap" => {
                // The mock swap venue's own account list (`tests/mock_swap`).
                let (mandate, mint, pool) = (a.key("mandate"), a.key("mint"), a.key("pool"));
                let pool_usdc = ata(&pool, &rollup.usdc_mint);
                let route = vec![
                    r(mandate),
                    w(rollup.vault(&mandate, &mint)),
                    w(rollup.vault(&mandate, &rollup.usdc_mint)),
                    w(ata(&pool, &mint)),
                    w(pool_usdc),
                    r(pool),
                    r(TOKEN_PROGRAM),
                    w(pool_usdc),
                ];
                rollup.slice_swap(
                    &a.key("agent"),
                    &mandate,
                    &mint,
                    a.u64("qty"),
                    &a.key("swapProgram"),
                    route,
                    &unhex(a.0["routeData"].as_str().unwrap()),
                )
            }
            _ => return None,
        })
    }

    #[test]
    fn every_instruction_the_agent_sends_matches_what_the_program_accepted() {
        let f = fixture();
        let mut built = vec![];
        for recorded in f["instructions"].as_array().unwrap() {
            let name = recorded["name"].as_str().unwrap();
            let Some(ix) = build(&f, name, &Args(&recorded["args"])) else {
                continue;
            };
            assert_eq!(hex(&ix.data), recorded["data"].as_str().unwrap(), "{name}: data");
            let accounts: Vec<Value> = ix
                .accounts
                .iter()
                .map(|m| serde_json::json!([b58(&m.pubkey), m.is_signer, m.is_writable]))
                .collect();
            assert_eq!(Value::Array(accounts), recorded["accounts"], "{name}: accounts");
            built.push(name.to_string());
        }
        // Everything but what only the admin or the owner sends.
        let skipped: Vec<&str> = f["instructions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|ix| ix["name"].as_str().unwrap())
            .filter(|name| !built.iter().any(|b| b == name))
            .collect();
        assert_eq!(skipped, ["initConfig", "setConfig", "cancelMandate", "closeMandate"]);
        assert_eq!(built.len(), 18);
    }

    /// Every private-path instruction the `per` build accepted in LiteSVM
    /// (`fixtures/private.json`), rebuilt by the agent byte for byte.
    #[test]
    fn every_private_instruction_matches_what_the_per_build_accepted() {
        let f: Value = serde_json::from_str(include_str!("../../clients/broker/fixtures/private.json")).unwrap();
        let recorded = f["instructions"].as_array().unwrap();
        let settle = recorded.iter().find(|ix| ix["name"] == "settlePrivate").unwrap();
        let c = Chain {
            program: pubkey(f["programId"].as_str().unwrap()).unwrap(),
            validator: Some(pubkey(settle["args"]["validator"].as_str().unwrap()).unwrap()),
            usdc_mint: pubkey(settle["args"]["usdcMint"].as_str().unwrap()).unwrap(),
        };
        for ix in recorded {
            let (name, a) = (ix["name"].as_str().unwrap(), Args(&ix["args"]));
            let built = match name {
                "listBlockPrivate" => c.list_block_private(&a.key("agent"), &a.key("mandate"), a.u64("n") as u32, &a.key("mint"), a.u64("blockQty"), a.u64("deadline") as i64, a.u64("bidLock"), &a.nonce("nonce")),
                "delegateListingPrivate" => {
                    let mandate = a.key("mandate");
                    c.delegate_listing_private(&a.key("agent"), &mandate, &c.listing(&mandate, a.u64("n") as u32), &a.key("mint"), &a.nonce("custodyNonce"))
                }
                "openAuctionPrivate" => c.open_auction_private(&a.key("agent"), &a.key("mandate"), &a.key("listing"), a.u64("index") as u8, a.0["crank"].as_bool().unwrap(), &a.nonce("refNonce"), &a.nonce("nonce")),
                "placeBidPrivate" => c.place_bid_private(&a.key("bidder"), &a.key("listing"), a.u64("px"), a.u64("qty"), &a.nonce("nonce"), &a.nonce("custodyNonce")),
                "clearPrivate" => c.clear(&a.key("mandate"), &a.key("listing"), Some(&a.nonce("nonce"))),
                "settlePrivate" => c.settle_private(&a.key("mandate"), &a.key("listing"), &a.key("winner"), &a.key("mint"), &a.nonce("nonce"), &a.nonce("custodyNonce"), a.0["release"].as_u64().unwrap_or(0) as u8),
                "claimRefundPrivate" => c.claim_refund_private(&a.key("listing"), &a.key("bidder"), &a.nonce("nonce"), &a.nonce("custodyNonce")),
                "withdrawListingPrivate" => c.withdraw_listing_private(&a.key("mandate"), &a.key("listing"), &a.key("mint"), &a.key("agent"), Some(&a.key("winner")), &a.nonce("custodyNonce")),
                "closeBookPrivate" => {
                    let flag = if a.0["release"] == true { RELEASE } else if a.0["retry"] == true { broker::auction::RETRY } else { 0 };
                    c.close_book_private(&a.key("mandate"), &a.key("listing"), &a.key("sink"), &a.key("agent"), !a.0["validator"].is_null(), &a.nonce("custodyNonce"), flag)
                }
                other => panic!("no builder for {other}"),
            };
            assert_eq!(hex(&built.data), ix["data"].as_str().unwrap(), "{name}: data");
            let accounts: Vec<Value> = built.accounts.iter().map(|m| serde_json::json!([b58(&m.pubkey), m.is_signer, m.is_writable])).collect();
            assert_eq!(Value::Array(accounts), ix["accounts"], "{name}: accounts");
        }
        assert_eq!(recorded.len(), 14);
    }

    #[test]
    fn the_agent_derives_the_program_addresses() {
        let f = fixture();
        let c = chain(&f, true);
        let key = |name: &str| pubkey(f["pdas"][name].as_str().unwrap()).unwrap();
        let owner = pubkey(f["inputs"]["owner"].as_str().unwrap()).unwrap();
        let mint = pubkey(f["inputs"]["mint"].as_str().unwrap()).unwrap();
        let mandate = c.mandate(&owner, 0);
        let listing = c.listing(&mandate, 0);
        assert_eq!(c.config(), key("config"));
        assert_eq!(c.payer(), key("payer"));
        let ref_nonce: Nonce = unhex(f["inputs"]["refNonce"].as_str().unwrap()).try_into().unwrap();
        assert_eq!(c.ref_board(&ref_nonce), key("ref"));
        assert_eq!(mandate, key("mandate"));
        assert_eq!(c.vault(&mandate, &mint), key("vaultT"));
        assert_eq!(c.vault(&mandate, &c.usdc_mint), key("vaultUsdc"));
        assert_eq!(listing, key("listing"));
        assert_eq!(c.book(&listing), key("book"));
        assert_eq!(c.block_t(&listing), key("blockT"));
        assert_eq!(c.proceeds(&listing), key("proceeds"));
        assert_eq!(c.escrow(&listing), key("escrow"));
        assert_eq!(ata(&owner, &mint), key("ownerToken"));
        assert_eq!(b58(&TOKEN_PROGRAM), "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
    }

    #[test]
    fn the_agent_reads_live_accounts() {
        let f = fixture();
        let sample = |name: &str| unhex(f["samples"][name]["hex"].as_str().unwrap());
        let values = |name: &str| f["samples"][name]["values"].clone();
        let num = |v: &Value| v.as_str().unwrap().parse::<u64>().unwrap();

        let config: Config = read(&sample("config")).unwrap();
        let c = Chain::from_config(chain(&f, true).program, &config);
        assert_eq!(c.validator, chain(&f, true).validator);
        assert_eq!(c.usdc_mint, chain(&f, true).usdc_mint);

        let m = mandate_view(&read::<Mandate>(&sample("mandate")).unwrap());
        let v = values("mandate");
        assert_eq!(m.status, mandate_status::WORKING);
        assert_eq!((m.qty_total, m.qty_sold), (num(&v["qtyTotal"]), num(&v["qtySold"])));
        assert_eq!((m.min_px, m.max_slice_qty), (num(&v["minPx"]), num(&v["maxSliceQty"])));
        assert_eq!(m.expiry as u64, num(&v["expiry"]));
        assert_eq!(m.last_slice_at as u64, num(&v["lastSliceAt"]));
        assert_eq!(m.remaining(), num(&v["qtyTotal"]) - num(&v["qtySold"]));

        let listing: Listing = read(&sample("listingSettled")).unwrap();
        let l = listing_view(&listing, false, true, true);
        assert_eq!(l.status, listing_status::SETTLED);
        assert!(l.delegated && !l.withdrawn);
        assert_eq!(l.committed_at as u64, num(&values("listingSettled")["committedAt"]));

        let book: Book = read(&sample("book")).unwrap();
        let listed: Vec<String> = values("book")["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["bidder"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(bidders(&book).iter().map(|b| b58(b)).collect::<Vec<_>>(), listed);

        let board: RefBoard = read(&sample("refBoard")).unwrap();
        let mint = pubkey(f["inputs"]["mint"].as_str().unwrap()).unwrap();
        let (index, slot) = ref_slot(&board, &mint).unwrap();
        let recorded = &values("refBoard")["slots"][0];
        assert_eq!(u64::from(index), recorded["index"].as_u64().unwrap());
        assert_eq!(slot.slot.value as u64, num(&recorded["midPx"]));
        assert_eq!((slot.r_token, slot.r_usdc), (num(&recorded["rToken"]), num(&recorded["rUsdc"])));
        assert_eq!(free_slot(&board), Some(1));
        assert!(ref_slot(&board, &[9; 32]).is_none());
    }

    #[test]
    fn a_custom_error_code_has_its_name_and_an_unknown_one_none() {
        assert_eq!(error_name(0x7011).as_deref(), Some("StaleRef"));
        assert_eq!(error_name(broker::Error::MinOutNotMet as u32).as_deref(), Some("MinOutNotMet"));
        assert_eq!(error_name(0x6B0A).as_deref(), Some("kit AddressTaken"));
        // Both ranges are covered without a gap, and nothing outside them is named.
        assert!((0x7000..=broker::Error::PrivateCustodyDisabled as u32).all(|code| error_name(code).is_some()));
        assert!((0x6B00..=rollup_kit::Error::AddressTaken as u32).all(|code| error_name(code).is_some()));
        for unknown in [0, 1, 0x1773, 0x6AFF, 0x6B0B, 0x6FFF, 0x701D] {
            assert_eq!(error_name(unknown), None, "{unknown:#x}");
        }
        // Every error the program's own fixture lists, under the same name.
        let listed = fixture()["errors"].as_object().unwrap().clone();
        assert!(listed.len() >= 29);
        for (name, code) in listed {
            assert_eq!(error_name(code.as_u64().unwrap() as u32), Some(name));
        }
    }

    #[test]
    fn the_quote_token_is_named_only_where_its_mint_is_known() {
        let mint = |text: &str| pubkey(text).unwrap();
        // Orca's devnet test dollar is never called USDC.
        assert_eq!(quote_symbol(&mint("BRjpCHtyQLNCo8gqRUr8jtdAj5AjPYQaoqbvcZiHok1k")), Some("devUSDC"));
        assert_eq!(quote_symbol(&mint("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v")), Some("USDC"));
        assert_eq!(quote_symbol(&[6; 32]), None);
    }

    #[test]
    fn an_account_of_another_type_is_refused() {
        let f = fixture();
        let config = unhex(f["samples"]["config"]["hex"].as_str().unwrap());
        let refused = read::<Mandate>(&config).err().expect("a config is not a mandate");
        assert!(refused.to_string().contains("BRKMANDT"));
        assert!(read::<Config>(&config[..100]).is_err());
        assert!(read::<Book>(&[]).is_err());
    }
}
