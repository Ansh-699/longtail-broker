//! The demo buyers and the house buyer: local keys that watch for open
//! auctions, bid by rule, reveal when the auction is commit-and-reveal, and
//! claim their refund when they lose. The house bids only on listings of
//! mandates that name its own seller agent (`HOUSE_AGENT`), and either keeps
//! what it wins or opens a mandate of its own for it (`HOUSE_RESALE`).
//!
//! A step that fails is not sent again every tick: it waits 15 seconds, then
//! twice as long each time, per listing and kind of step ([`Backoff`]).

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    io::Read,
    sync::{
        atomic::{AtomicI64, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use anyhow::{anyhow, Result};
use broker::{
    auction::commitment,
    state::{
        bid_mode, custody_kind, listing_status, mandate_status, Book, Listing, Mandate, REF_MAX_AGE,
    },
};
use feed_kit::{
    now_s,
    rpc::Rpc,
    solana::{b58, set_compute_unit_limit, sign_transaction, Instruction, Keypair, Pubkey},
};
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305},
    digest,
};
use rollup_kit::account::Layout;
use rusqlite::{params, Connection};

use crate::{
    backoff::{Backoff, LONGEST},
    chain::{self, ata, create_ata, read, Chain},
    net, rules,
};

pub enum Kind {
    /// Bids `discount_bps` under the board's mid price for up to `want`.
    Buyer { discount_bps: u64, want: u64 },
    /// Bids the dump price plus 50 bps while it holds less than
    /// `inventory_cap`, only on listings of mandates whose agent is `agent`.
    /// With `resale` it then has `agent` sell what it won; without, it
    /// keeps it.
    House { inventory_cap: u64, agent: Pubkey, resale: bool },
}

/// Whether the house bids on a listing of a mandate owned by `owner` and
/// run by `mandate_agent`: never on its own resale, and only where the
/// seller is the hosted agent it is paired with. Anyone can list through an
/// agent of their own; the house's dollars are not for those.
pub fn house_bids_on(owner: &Pubkey, mandate_agent: &Pubkey, house: &Pubkey, house_agent: &Pubkey) -> bool {
    owner != house && mandate_agent == house_agent
}

/// How often a reveal that failed is tried again: its window is short.
const REVEAL_RETRY: i64 = 5;

/// What the loop last did, for `/status`.
#[derive(Default)]
pub struct BidderStatus {
    /// Unix time the last tick finished; 0 before the first.
    pub last_tick_at: AtomicI64,
    /// Bids placed and not finished.
    pub bids_open: AtomicU64,
}

#[derive(Clone, Copy)]
struct Placed {
    mint: Pubkey,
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
    openings: Mutex<Connection>,
    cipher: LessSafeKey,
    placed: Mutex<HashMap<Pubkey, Placed>>,
    /// Listings the house does not bid on, so their mandate is read once.
    ignored: Mutex<HashSet<Pubkey>>,
    backoff: Backoff,
    /// Time between two looks at the listings (`BROKER_BIDDER_TICK_SECS`).
    pub tick: Duration,
    pub status: Arc<BidderStatus>,
}

fn bid_nonce(hash: &Pubkey) -> Nonce {
    Nonce::assume_unique_for_key(hash[..12].try_into().expect("commitment prefix"))
}

fn random_salt() -> Result<[u8; 32]> {
    let mut salt = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut salt)?;
    Ok(salt)
}


impl Bidder {
    pub fn new(
        chain: Chain,
        l1: std::sync::Arc<Rpc>,
        rollup: std::sync::Arc<Rpc>,
        key: Keypair,
        kind: Kind,
        db: &str,
    ) -> Result<Self> {
        let openings = Connection::open(if chain.validator.is_some() {
            ":memory:"
        } else {
            db
        })?;
        openings.execute_batch(
            "CREATE TABLE IF NOT EXISTS openings (
            commitment BLOB PRIMARY KEY, ciphertext BLOB NOT NULL, expires INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS resale_queue (
            bidder BLOB NOT NULL, listing BLOB NOT NULL, PRIMARY KEY (bidder, listing)
        )",
        )?;
        // Only this local bidder signs this fixed domain. No key or plaintext opening goes to SQLite.
        let secret = digest::digest(
            &digest::SHA256,
            &key.sign_message(b"broker/local-bid-recovery/v1"),
        );
        let cipher = LessSafeKey::new(
            UnboundKey::new(&CHACHA20_POLY1305, secret.as_ref())
                .map_err(|_| anyhow!("invalid bid recovery key"))?,
        );
        Ok(Self {
            cipher,
            openings: Mutex::new(openings),
            chain,
            l1,
            rollup,
            key,
            kind,
            placed: Mutex::new(HashMap::new()),
            ignored: Mutex::new(HashSet::new()),
            backoff: Backoff::new(),
            tick: Duration::from_secs(5),
            status: Arc::new(BidderStatus::default()),
        })
    }

    /// Runs `step` for `listing` unless the same kind of step failed there
    /// and its wait is not over; a failure makes the next wait longer, up
    /// to `longest` seconds.
    async fn guarded(&self, listing: &Pubkey, kind: &'static str, now: i64, longest: i64, step: impl Future<Output = Result<()>>) -> Result<()> {
        let subject = b58(listing);
        if !self.backoff.ready(&subject, kind, now) {
            return Ok(());
        }
        match step.await {
            Ok(()) => {
                self.backoff.succeeded(&subject, kind);
                Ok(())
            }
            Err(error) => {
                let wait = self.backoff.failed_within(&subject, kind, now, longest);
                Err(error.context(format!("{kind} failed; next try in {wait} s")))
            }
        }
    }

    // Each commitment contains 256 random salt bits. Its first 96 bits give
    // a fresh nonce. Store before sending in case the RPC response is lost.
    fn save(&self, hash: &Pubkey, p: Placed, expires: i64) -> Result<()> {
        let mut bytes = [p.px.to_le_bytes().as_slice(), &p.qty.to_le_bytes(), &p.salt].concat();
        self.cipher
            .seal_in_place_append_tag(bid_nonce(hash), Aad::from(hash), &mut bytes)
            .map_err(|_| anyhow!("could not protect the bid opening"))?;
        self.openings.lock().expect("openings").execute(
            "INSERT INTO openings VALUES (?, ?, ?)",
            params![hash, bytes, expires],
        )?;
        Ok(())
    }

    async fn recover(&self, listing: &Pubkey, l: &Listing) -> Result<Option<Placed>> {
        let Some((owner, bytes)) = net::info(&self.rollup, &self.chain.book(listing)).await? else {
            return Ok(None);
        };
        let book = read::<Book>(&bytes)?;
        if owner != self.chain.program || book.listing != *listing {
            return Err(anyhow!("unexpected bid book"));
        }
        let me = self.key.pubkey();
        let Some(entry) = book.entries.iter().find(|e| e.bidder == me) else {
            return Ok(None);
        };
        let m: Mandate = read(
            &self
                .l1
                .account(&l.mandate)
                .await?
                .ok_or_else(|| anyhow!("no mandate"))?,
        )?;
        if entry.px != 0 {
            // Already revealed. The published quantity counts against the
            // house limit even after the sealed opening has expired.
            return Ok(Some(Placed {
                mint: m.mint,
                px: entry.px,
                qty: entry.qty,
                salt: [0; 32],
                sealed: true,
                revealed: true,
                finished: false,
            }));
        }
        if now_s() as i64 >= l.reveal_until {
            return Ok(None);
        }
        let hash = &entry.commitment;
        let mut bytes: Vec<u8> = self.openings.lock().expect("openings").query_row(
            "SELECT ciphertext FROM openings WHERE commitment = ?",
            [hash],
            |row| row.get(0),
        )?;
        let data = self
            .cipher
            .open_in_place(bid_nonce(hash), Aad::from(hash), &mut bytes)
            .map_err(|_| anyhow!("could not authenticate the bid opening"))?;
        let mut input = rollup_kit::Reader(data);
        let px = input.u64().map_err(|_| anyhow!("missing bid price"))?;
        let qty = input.u64().map_err(|_| anyhow!("missing bid quantity"))?;
        let salt = input.key().map_err(|_| anyhow!("missing bid salt"))?;
        if commitment(listing, &me, px, qty, &salt) != *hash {
            return Err(anyhow!("saved opening does not match this listing"));
        }
        Ok(Some(Placed {
            mint: m.mint,
            px,
            qty,
            salt,
            sealed: true,
            revealed: false,
            finished: false,
        }))
    }

    fn placed(&self, listing: &Pubkey) -> Option<Placed> {
        self.placed.lock().expect("bids lock").get(listing).copied()
    }

    fn remember(&self, listing: Pubkey, placed: Placed) {
        self.placed.lock().expect("bids lock").insert(listing, placed);
    }

    fn pending_resales(&self) -> Result<HashSet<Pubkey>> {
        let db = self.openings.lock().expect("openings");
        let mut query = db.prepare("SELECT listing FROM resale_queue WHERE bidder = ?")?;
        let rows = query.query_map([self.key.pubkey()], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn done(&self, listing: &Pubkey) -> Result<()> {
        self.openings.lock().expect("openings").execute(
            "DELETE FROM resale_queue WHERE bidder = ? AND listing = ?",
            params![self.key.pubkey(), listing],
        )?;
        Ok(())
    }

    async fn inventory(&self, mint: &Pubkey) -> Result<u64> {
        let me = self.key.pubkey();
        let mut held = net::token_balance(&self.l1, &ata(&me, mint)).await?;
        // Listing a resale moves inventory out of the wallet but does not sell it.
        let owner = core::mem::offset_of!(Mandate, owner);
        for (_, data) in net::scan(
            &self.l1,
            &self.chain.program,
            &Mandate::DISC,
            Mandate::LEN,
            Some((owner, &me)),
        )
        .await?
        {
            let m = read::<Mandate>(&data)?;
            if m.mint == *mint && m.status != mandate_status::CLOSED {
                held = held.saturating_add(m.remaining());
            }
        }
        // A bid can win its entire quantity. Keep room for it until it
        // loses or the win has been moved to a resale mandate.
        for p in self.placed.lock().expect("bids lock").values() {
            if p.mint == *mint && !p.finished {
                held = held.saturating_add(p.qty);
            }
        }
        Ok(held)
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
            tokio::time::sleep(self.tick).await;
        }
    }

    pub async fn tick(&self) -> Result<()> {
        self.openings
            .lock()
            .expect("openings")
            .execute("DELETE FROM openings WHERE expires <= ?", [now_s() as i64])?;
        // Listings live in the rollup once delegated; in local mode on mainnet.
        let listings = net::scan(
            &self.rollup,
            &self.chain.program,
            &Listing::DISC,
            Listing::LEN,
            None,
        )
        .await?;
        // Restore commitments before considering any new bids. A restart
        // must not let a second auction spend the house's reserved inventory.
        let mut new_bids = true;
        let pending = if matches!(self.kind, Kind::House { .. }) {
            self.pending_resales()?
        } else {
            HashSet::new()
        };
        for (key, data) in &listings {
            let l = read::<Listing>(data)?;
            if pending.contains(key) && l.status != listing_status::OPEN {
                if l.winner != self.key.pubkey() {
                    self.done(key)?;
                } else if self.placed(key).is_none() {
                    // The book may have been closed during a restart. Only
                    // a confirmed win on a queued listing can start a resale.
                    let m = read::<Mandate>(
                        &self
                            .l1
                            .account(&l.mandate)
                            .await?
                            .ok_or_else(|| anyhow!("no mandate"))?,
                    )?;
                    self.remember(
                        *key,
                        Placed {
                            mint: m.mint,
                            px: l.clear_px,
                            qty: l.clear_qty,
                            salt: [0; 32],
                            sealed: true,
                            revealed: true,
                            finished: false,
                        },
                    );
                }
            }
            if l.mode != bid_mode::COMMIT_REVEAL || self.placed(key).is_some() {
                continue;
            }
            if l.status == listing_status::OPEN
                || (l.status == listing_status::CLEARED && l.winner == self.key.pubkey())
            {
                match self.recover(key, &l).await {
                    Ok(Some(p)) => {
                        self.remember(*key, p);
                        tracing::info!("recovered bid for {}", b58(key));
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!("listing {}: {error:#}", b58(key));
                        new_bids = false;
                    }
                }
            }
        }
        let seen: Vec<Pubkey> = listings.iter().map(|(key, _)| *key).collect();
        for (key, data) in listings {
            let l = read::<Listing>(&data)?;
            if !new_bids && self.placed(&key).is_none() {
                continue;
            }
            if let Err(error) = self.on_listing(&key, &l).await {
                tracing::debug!("listing {}: {error:#}", b58(&key));
            }
        }
        let open = {
            let mut placed = self.placed.lock().expect("bids lock");
            placed.retain(|_, p| !p.finished);
            placed.len() as u64
        };
        // Listings that are gone need no backoff and no memory.
        let seen: HashSet<String> = seen.iter().map(|key| b58(key)).collect();
        self.backoff.retain(|subject| seen.contains(subject));
        self.status.bids_open.store(open, Ordering::Relaxed);
        self.status.last_tick_at.store(now_s() as i64, Ordering::Relaxed);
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
                if self.ignored.lock().expect("ignored").contains(key) {
                    return Ok(());
                }
                // A book the seller has not opened yet takes no bid. Where it
                // can be read that is one look a tick and not a failure, so
                // the bid goes in as soon as the auction opens. (A sealed
                // book cannot be read: there the refused bid backs off.)
                if !private {
                    let opened = match self.rollup.account(&c.book(key)).await? {
                        Some(data) => read::<Book>(&data)?.opened_at != 0,
                        None => false,
                    };
                    if !opened {
                        return Ok(());
                    }
                }
                self.guarded(key, "bid", now, LONGEST, async {
                let mandate = self.l1.account(&l.mandate).await?.ok_or_else(|| anyhow!("no mandate"))?;
                let m: Mandate = read(&mandate)?;
                if let Kind::House { agent, .. } = &self.kind {
                    if !house_bids_on(&m.owner, &m.agent, &me, agent) {
                        self.ignored.lock().expect("ignored").insert(*key);
                        return Ok(());
                    }
                }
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
                        let held = self.inventory(&m.mint).await?;
                        rules::house_bid(l.block_qty, l.min_px, &pool, inventory_cap.saturating_sub(held), usdc)
                    }
                };
                let Some(bid) = bid else { return Ok(()) };
                if self.l1.account(&ata(&me, &m.mint)).await?.is_none() {
                    self.submit(&self.l1, create_ata(&me, &me, &m.mint)).await?;
                }
                let sealed = l.mode == bid_mode::COMMIT_REVEAL;
                let salt = if sealed { random_salt()? } else { [0; 32] };
                let placed = Placed {
                    mint: m.mint,
                    px: bid.px,
                    qty: bid.qty,
                    salt,
                    sealed,
                    revealed: false,
                    finished: false,
                };
                let instruction = if sealed {
                    let hash = commitment(key, &me, bid.px, bid.qty, &salt);
                    self.save(&hash, placed, l.reveal_until)?;
                    c.place_sealed_bid(&me, key, &hash, bid.locked)
                } else if private {
                    c.place_bid_private(
                        &me,
                        key,
                        bid.px,
                        bid.qty,
                        &chain::book_nonce(&self.rollup, c, key).await?,
                        &l.custody_nonce,
                    )
                } else {
                    c.place_bid(&me, key, bid.px, bid.qty)
                };
                // Refused in simulation with AuctionClosed until the agent has
                // opened it, at no cost: tried again after the wait.
                self.submit(&self.rollup, instruction).await?;
                self.remember(*key, placed);
                Ok(())
                })
                .await?;
            }
            (listing_status::OPEN, Some(p)) if p.sealed && !p.revealed && now >= l.deadline && now < l.reveal_until => {
                if matches!(self.kind, Kind::House { .. }) {
                    self.openings.lock().expect("openings").execute(
                        "INSERT OR IGNORE INTO resale_queue VALUES (?, ?)",
                        params![me, key],
                    )?;
                }
                // A bid that is not revealed in its window cannot win.
                self.guarded(key, "reveal", now, REVEAL_RETRY, async {
                    self.submit(&self.rollup, c.reveal_bid(key, &me, p.px, p.qty, &p.salt)).await?;
                    Ok(())
                })
                .await?;
                if self.backoff.ready(&b58(key), "reveal", now) {
                    self.remember(*key, Placed { revealed: true, ..p });
                }
            }
            (status, Some(p)) if status != listing_status::OPEN && !p.finished => {
                if !self.backoff.ready(&b58(key), "finish", now) {
                    return Ok(());
                }
                let finish = async {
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
                } else if let (Kind::House { resale: false, .. }, listing_status::SETTLED) = (&self.kind, status) {
                    // The house keeps what it won: the tokens are in its wallet.
                    self.done(key)?;
                } else if let (Kind::House { agent, .. }, listing_status::SETTLED) = (&self.kind, status) {
                    // Retrying after a lost RPC response targets the same
                    // mandate, even if the first attempt already landed.
                    let id = u64::from_le_bytes(key[..8].try_into().expect("listing prefix"));
                    if let Some(data) = self.l1.account(&c.mandate(&me, id)).await? {
                        let resale = read::<Mandate>(&data)?;
                        if resale.owner != me
                            || resale.mint != p.mint
                            || resale.qty_total != l.clear_qty
                            || resale.min_px != l.clear_px
                        {
                            return Err(anyhow!("conflicting resale mandate"));
                        }
                    } else {
                        let create = c.create_mandate(
                            &me,
                            id,
                            agent,
                            &p.mint,
                            l.clear_qty,
                            l.clear_px,
                            (l.clear_qty / 20).max(1),
                            60,
                            now + 7 * 86_400,
                        );
                        self.submit(&self.l1, create).await?;
                    }
                    self.done(key)?;
                } else if status != listing_status::SETTLED {
                    // The winner waits for `settle`, which anyone may send.
                    return Ok(false);
                }
                Ok(true)
                };
                match finish.await {
                    Ok(true) => {
                        self.backoff.succeeded(&b58(key), "finish");
                        self.remember(*key, Placed { finished: true, ..p });
                    }
                    Ok(false) => {}
                    Err(error) => {
                        let wait = self.backoff.failed(&b58(key), "finish", now);
                        return Err(error.context(format!("finishing failed; next try in {wait} s")));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_step_that_failed_on_a_listing_waits_before_it_is_tried_again() {
        let rpc = Arc::new(Rpc::new("http://127.0.0.1:9").unwrap());
        let chain = Chain {
            program: [7; 32],
            validator: None,
            usdc_mint: [6; 32],
        };
        let kind = Kind::Buyer { discount_bps: 100, want: 1 };
        let bidder = Bidder::new(chain, rpc.clone(), rpc, Keypair::from_seed(&[1; 32]), kind, ":memory:").unwrap();
        assert_eq!(bidder.tick, Duration::from_secs(5));
        let runs = AtomicU64::new(0);
        let refused = || async {
            runs.fetch_add(1, Ordering::SeqCst);
            Err(anyhow!("refused in simulation"))
        };
        let lands = || async {
            runs.fetch_add(1, Ordering::SeqCst);
            Ok(())
        };
        let (listing, other) = ([9; 32], [8; 32]);
        let ran = || runs.load(Ordering::SeqCst);

        let failed = bidder.guarded(&listing, "bid", 1_000, LONGEST, refused()).await.unwrap_err();
        assert!(format!("{failed:#}").contains("next try in 15 s"), "{failed:#}");
        // Every tick until then: not sent.
        for now in [1_001, 1_005, 1_014] {
            assert!(bidder.guarded(&listing, "bid", now, LONGEST, refused()).await.is_ok());
        }
        assert_eq!(ran(), 1);
        // Tried again at 15 s; refused again, the wait doubles.
        assert!(bidder.guarded(&listing, "bid", 1_015, LONGEST, refused()).await.is_err());
        assert!(bidder.guarded(&listing, "bid", 1_044, LONGEST, refused()).await.is_ok());
        assert_eq!(ran(), 2);
        // Another listing, and another kind of step on this one, are not held back.
        assert!(bidder.guarded(&other, "bid", 1_016, LONGEST, lands()).await.is_ok());
        assert!(bidder.guarded(&listing, "finish", 1_016, LONGEST, lands()).await.is_ok());
        assert_eq!(ran(), 4);
        // Once it lands the next failure starts from 15 s again.
        assert!(bidder.guarded(&listing, "bid", 1_045, LONGEST, lands()).await.is_ok());
        let failed = bidder.guarded(&listing, "bid", 1_046, LONGEST, refused()).await.unwrap_err();
        assert!(format!("{failed:#}").contains("next try in 15 s"));
        // A reveal has a short window: it is tried again every 5 seconds, never later.
        for (now, runs_after) in [(2_000, 7), (2_004, 7), (2_005, 8), (2_009, 8), (2_010, 9)] {
            let _ = bidder.guarded(&listing, "reveal", now, REVEAL_RETRY, refused()).await;
            assert_eq!(ran(), runs_after, "at {now}");
        }
    }

    #[test]
    fn the_house_bids_only_on_listings_of_the_agent_it_is_paired_with() {
        let (house, hosted_agent, owner, stranger_agent) = ([1; 32], [2; 32], [3; 32], [4; 32]);
        assert!(house_bids_on(&owner, &hosted_agent, &house, &hosted_agent));
        // Another agent's listing: anyone can make one, and the house leaves it alone.
        assert!(!house_bids_on(&owner, &stranger_agent, &house, &hosted_agent));
        // Its own resale, even through the hosted agent.
        assert!(!house_bids_on(&house, &hosted_agent, &house, &hosted_agent));
        assert!(!house_bids_on(&house, &stranger_agent, &house, &hosted_agent));
    }
}
