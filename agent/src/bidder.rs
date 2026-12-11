//! The demo buyers and the house buyer: local keys that watch for open
//! auctions, bid by rule, reveal when the auction is commit-and-reveal, and
//! claim their refund when they lose. The house then opens its own mandate
//! for what it won.
//!
//! **Unverified**: this loop has never run against a cluster. The bids it
//! places come from `rules::buyer_bid` and `rules::house_bid`, which are
//! tested.

use std::{collections::HashMap, io::Read, sync::Mutex};

use anyhow::{anyhow, Result};
use broker::{
    auction::commitment,
    state::{bid_mode, custody_kind, listing_status, Listing, Mandate, REF_MAX_AGE},
    token::ATA_PROGRAM_ID,
};
use feed_kit::{
    now_s,
    rpc::Rpc,
    solana::{b58, set_compute_unit_limit, sign_transaction, AccountMeta, Instruction, Keypair, Pubkey},
};
use rollup_kit::account::Layout;

use crate::{
    chain::{self, ata, read, Chain, SYSTEM_PROGRAM, TOKEN_PROGRAM},
    net, rules,
};

pub enum Kind {
    /// Bids `discount_bps` under the board's mid price for up to `want`.
    Buyer { discount_bps: u64, want: u64 },
    /// Bids the dump price plus 50 bps while it holds less than
    /// `inventory_cap`, then has `agent` sell what it won.
    House { inventory_cap: u64, agent: Pubkey },
}

#[derive(Clone, Copy)]
struct Placed {
    px: u64,
    qty: u64,
    salt: [u8; 32],
    sealed: bool,
    revealed: bool,
    finished: bool,
}

pub struct Bidder {
    pub chain: Chain,
    pub l1: std::sync::Arc<Rpc>,
    pub rollup: std::sync::Arc<Rpc>,
    pub key: Keypair,
    pub kind: Kind,
    // ponytail: bids are remembered in memory. A restart between a sealed
    // bid and its reveal forfeits that bid (the lock is still refundable by
    // anyone); persist the salts if the buyers must survive restarts.
    placed: Mutex<HashMap<Pubkey, Placed>>,
}

fn random_salt() -> Result<[u8; 32]> {
    let mut salt = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut salt)?;
    Ok(salt)
}

/// The Associated Token program's `CreateIdempotent` for the wallet's own
/// account: the winner's token account must exist when `settle` runs.
fn create_token_account(wallet: &Pubkey, mint: &Pubkey) -> Instruction {
    let meta = |pubkey, is_signer, is_writable| AccountMeta { pubkey, is_signer, is_writable };
    Instruction {
        program_id: ATA_PROGRAM_ID.to_bytes(),
        accounts: vec![
            meta(*wallet, true, true),
            meta(ata(wallet, mint), false, true),
            meta(*wallet, false, false),
            meta(*mint, false, false),
            meta(SYSTEM_PROGRAM, false, false),
            meta(TOKEN_PROGRAM, false, false),
        ],
        data: vec![1],
    }
}

impl Bidder {
    pub fn new(chain: Chain, l1: std::sync::Arc<Rpc>, rollup: std::sync::Arc<Rpc>, key: Keypair, kind: Kind) -> Self {
        Self {
            chain,
            l1,
            rollup,
            key,
            kind,
            placed: Mutex::new(HashMap::new()),
        }
    }

    fn placed(&self, listing: &Pubkey) -> Option<Placed> {
        self.placed.lock().expect("bids lock").get(listing).copied()
    }

    fn remember(&self, listing: Pubkey, placed: Placed) {
        self.placed.lock().expect("bids lock").insert(listing, placed);
    }

    async fn submit(&self, rpc: &Rpc, instruction: Instruction) -> Result<String> {
        let instructions = [set_compute_unit_limit(200_000), instruction];
        let (wire, _) = sign_transaction(&self.key, &instructions, &rpc.latest_blockhash().await?)?;
        net::send(rpc, &wire).await
    }

    pub async fn run(&self) -> ! {
        loop {
            if let Err(error) = self.tick().await {
                tracing::warn!("bidder {}: {error:#}", b58(&self.key.pubkey()));
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    }

    pub async fn tick(&self) -> Result<()> {
        // Listings live in the rollup once delegated; in local mode on mainnet.
        let listings = net::scan(&self.rollup, &self.chain.program, &Listing::DISC, Listing::LEN, None).await?;
        for (key, data) in listings {
            let step = async { self.on_listing(&key, &read::<Listing>(&data)?).await };
            if let Err(error) = step.await {
                tracing::debug!("listing {}: {error:#}", b58(&key));
            }
        }
        Ok(())
    }

    async fn on_listing(&self, key: &Pubkey, l: &Listing) -> Result<()> {
        let now = now_s() as i64;
        let me = self.key.pubkey();
        let c = &self.chain;
        // The private rollup: a sealed book, dollars in the rollup, the same
        // lock for every bid, and the winner paid on mainnet.
        let private = l.custody == custody_kind::EPHEMERAL;
        match (l.status, self.placed(key)) {
            (listing_status::OPEN, None) if now < l.deadline => {
                let mandate = self.l1.account(&l.mandate).await?.ok_or_else(|| anyhow!("no mandate"))?;
                let m: Mandate = read(&mandate)?;
                let board = chain::ref_board(&self.rollup, c).await?.1.ok_or_else(|| anyhow!("no reference board"))?;
                let (_, slot) = chain::ref_slot(&board, &m.mint).ok_or_else(|| anyhow!("no reference for the token"))?;
                if !slot.slot.is_fresh(now, REF_MAX_AGE) {
                    return Ok(());
                }
                let pool = rules::Pool { r_token: slot.r_token, r_usdc: slot.r_usdc, fee_bps: slot.fee_bps };
                let held = net::token_balance(&self.rollup, &ata(&me, &c.usdc_mint)).await?;
                // A private listing's bids all lock `bid_lock`: the bidder needs all of it.
                let Some(usdc) = rules::budget(held, l.bid_lock) else { return Ok(()) };
                let bid = match &self.kind {
                    Kind::Buyer { discount_bps, want } => rules::buyer_bid(slot.slot.value.max(0) as u64, *discount_bps, *want, l.block_qty, l.min_px, usdc),
                    Kind::House { inventory_cap, .. } => {
                        let held = net::token_balance(&self.l1, &ata(&me, &m.mint)).await?;
                        rules::house_bid(l.block_qty, l.min_px, &pool, inventory_cap.saturating_sub(held), usdc)
                    }
                };
                let Some(bid) = bid else { return Ok(()) };
                if self.l1.account(&ata(&me, &m.mint)).await?.is_none() {
                    self.submit(&self.l1, create_token_account(&me, &m.mint)).await?;
                }
                let sealed = l.mode == bid_mode::COMMIT_REVEAL;
                let salt = if sealed { random_salt()? } else { [0; 32] };
                let instruction = if sealed {
                    c.place_sealed_bid(&me, key, &commitment(key, &me, bid.px, bid.qty, &salt), bid.locked)
                } else if private {
                    c.place_bid_private(&me, key, bid.px, bid.qty, &chain::book_nonce(&self.rollup, c, key).await?, &l.custody_nonce)
                } else {
                    c.place_bid(&me, key, bid.px, bid.qty)
                };
                // Refused with AuctionClosed until the agent has opened it: tried again next tick.
                self.submit(&self.rollup, instruction).await?;
                self.remember(*key, Placed { px: bid.px, qty: bid.qty, salt, sealed, revealed: false, finished: false });
            }
            (listing_status::OPEN, Some(p)) if p.sealed && !p.revealed && now >= l.deadline && now < l.reveal_until => {
                self.submit(&self.rollup, c.reveal_bid(key, &me, p.px, p.qty, &p.salt)).await?;
                self.remember(*key, Placed { revealed: true, ..p });
            }
            (status, Some(p)) if status != listing_status::OPEN && !p.finished => {
                if l.winner != me {
                    // Anyone may have sent the refund already (the seller does
                    // before it closes a book it can read). Where the book is
                    // readable, claim only a lock that is still there; where
                    // it is sealed, just claim.
                    let still_locked = private
                        || match crate::runner::open_locks(&self.rollup, c, key).await {
                            Ok(bidders) => bidders.contains(&me),
                            Err(_) => true,
                        };
                    if still_locked {
                        let refund = if private { c.claim_refund_private(key, &me, &chain::book_nonce(&self.rollup, c, key).await?, &l.custody_nonce) } else { c.claim_refund(key, &me) };
                        self.submit(&self.rollup, refund).await?;
                    }
                } else if let (Kind::House { agent, .. }, listing_status::SETTLED) = (&self.kind, status) {
                    // Sell what was won, never below what it cost.
                    let m: Mandate = read(&self.l1.account(&l.mandate).await?.ok_or_else(|| anyhow!("no mandate"))?)?;
                    let create = c.create_mandate(&me, now as u64, agent, &m.mint, l.clear_qty, l.clear_px, (l.clear_qty / 20).max(1), 60, now + 7 * 86_400);
                    self.submit(&self.l1, create).await?;
                } else if status != listing_status::SETTLED {
                    // The winner waits for `settle`, which anyone may send.
                    return Ok(());
                }
                self.remember(*key, Placed { finished: true, ..p });
            }
            _ => {}
        }
        Ok(())
    }
}
