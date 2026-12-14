//! The seller's loop: every 15 seconds, for each mandate that names this
//! agent, read the chain, measure the market, ask [`seller::decide`] for the
//! one next step, send it and log it.
//!
//! Where the market is read and where slices go is configuration
//! ([`MarketSource`], [`Venue`]): on devnet both are Orca's Whirlpool pools,
//! read and swapped on chain ([`orca`]); on a rollup the market is CoinGecko
//! and the venue Jupiter; the local test scripts use synthetic fixtures.
//!
//! **Unverified**: the loop has never run against a cluster, CoinGecko's
//! onchain endpoints, Jupiter or Privy. The decisions it executes and the
//! instructions it sends are tested in `seller.rs`, `rules.rs`, `chain.rs`
//! and `orca.rs`; the Whirlpool route is the one the program's LiteSVM test
//! runs against the real Whirlpool program.

use std::{sync::Arc, time::Duration};

use anyhow::{anyhow, bail, Result};
use broker::state::{custody_kind, Book, Listing, Mandate, COMMIT_RETRY_SECONDS, REF_MAX_AGE};
use feed_kit::{
    budget::Poll,
    cache::Cache,
    client::Client,
    now_s,
    rpc::Rpc,
    solana::{b58, set_compute_unit_limit, Instruction, Pubkey},
};
use rollup_kit::{account::Layout, magicblock::DELEGATION_PROGRAM_ID};
use serde_json::{json, Value};

use crate::{
    chain::{self, listing_view, mandate_view, read, Chain, Nonce},
    depth::{self, Measurement},
    jupiter::{self, Jupiter},
    llm::{self, LanguageModel},
    log::{Log, NewDecision},
    net, orca,
    privy::Wallet,
    rules,
    seller::{decide, Action, Market, View},
};

pub const TICK: Duration = Duration::from_secs(15);
/// How long one measurement of a token's pools is used.
const MARKET_TTL: Duration = Duration::from_secs(30);
/// How long a token's pool list (which pools exist) is used: it changes
/// rarely, while their composition and trades are asked every 30 seconds.
const POOL_LIST_TTL: Duration = Duration::from_secs(300);

/// The CoinGecko calls the seller makes for `tokens` live tokens, which the
/// call budget checks against the month and the minute before it starts.
pub fn polls(tokens: u32) -> [Poll; 3] {
    [
        Poll::new("token pools", POOL_LIST_TTL, tokens),
        Poll::new("pool composition", MARKET_TTL, tokens),
        Poll::new("pool trades", MARKET_TTL, tokens),
    ]
}
const COMPUTE_UNITS: u32 = 400_000;
const SLIPPAGE_BPS: u16 = 100;

/// Where the seller reads a token's price, depth and net buying.
pub enum MarketSource {
    /// The Whirlpool pool configured for the token, read on chain
    /// (`BROKER_VENUE=orca`, `BROKER_MARKETS_JSON`).
    Orca(Vec<orca::Market>),
    /// CoinGecko's onchain endpoints through the Worker (`/v1/cg`), for
    /// `network`: a rollup only, where the reference board is not kept.
    CoinGecko { client: Client, network: String },
    /// The local test server's synthetic prices in CoinGecko's shape
    /// (`/v1/fixtures`, `BROKER_VENUE=fixture`).
    Fixture { client: Client, network: String },
}

/// Where a slice is sold.
pub enum Venue {
    /// One Whirlpool `swap` in the token's configured pool.
    Orca,
    /// A Jupiter quote and swap instruction (mainnet; the local fixture
    /// server speaks the same API).
    Jupiter(Jupiter),
    /// Nowhere: the seller auctions and never slices.
    None,
}

/// What `BROKER_VENUE` selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VenueKind {
    Orca,
    Fixture,
    CoinGecko,
}

/// `BROKER_VENUE` as the seller reads it. On a single ledger it must be
/// set: the reference board there is permanent, so nothing is guessed about
/// where its prices come from. On a rollup, unset means CoinGecko and
/// Jupiter as before.
pub fn venue_kind(value: Option<&str>, rollup: bool) -> Result<VenueKind> {
    match (value.map(str::trim), rollup) {
        (Some("orca"), _) => Ok(VenueKind::Orca),
        (Some("fixture"), _) => Ok(VenueKind::Fixture),
        (Some(other), _) => bail!("BROKER_VENUE is {other:?}: orca or fixture"),
        (None, true) => Ok(VenueKind::CoinGecko),
        (None, false) => bail!(
            "BROKER_VENUE is not set. On a single ledger the seller needs it: orca (Whirlpool pools from \
             BROKER_MARKETS_JSON) or fixture (the local test server's synthetic prices)"
        ),
    }
}

pub struct Seller {
    pub chain: Chain,
    pub l1: Arc<Rpc>,
    /// The rollup's RPC; the same as `l1` in local mode.
    pub rollup: Arc<Rpc>,
    pub wallet: Wallet,
    /// Posts the reference board, through the rollup as that key sees it
    /// (in the private rollup each key logs in to the door for itself).
    /// `None`: another process does.
    pub reporter: Option<(Wallet, Arc<Rpc>)>,
    pub market: MarketSource,
    pub venue: Venue,
    pub model: Option<Arc<LanguageModel>>,
    pub log: Arc<Log>,
    pub swap_program: Pubkey,
    pub reveal_secs: u32,
    /// The last measurement of each token, for [`MARKET_TTL`].
    pub measured: Cache<Pubkey, (Measurement, u64)>,
    pub decimals: Cache<Pubkey, u32>,
    /// The pools to ask `pools/multi` for, per token.
    pub pools: Cache<Pubkey, Vec<String>>,
}

/// What one step did, for the log.
struct Outcome {
    kind: &'static str,
    rule: &'static str,
    output: Value,
    facts: Vec<(&'static str, String)>,
    signature: Option<String>,
}

impl Seller {
    #[allow(clippy::type_complexity)]
    pub fn new_caches() -> (Cache<Pubkey, (Measurement, u64)>, Cache<Pubkey, u32>, Cache<Pubkey, Vec<String>>) {
        (Cache::new(MARKET_TTL), Cache::new(Duration::from_secs(24 * 3600)), Cache::new(POOL_LIST_TTL))
    }

    /// Runs until the process ends. One failing mandate does not stop the others.
    pub async fn run(&self) -> ! {
        loop {
            if let Err(error) = self.tick().await {
                tracing::warn!("seller tick: {error:#}");
            }
            tokio::time::sleep(TICK).await;
        }
    }

    pub async fn tick(&self) -> Result<()> {
        self.log.purge(now_s() as i64)?;
        self.measured.purge();
        self.pools.purge();
        self.decimals.purge();
        let agent = self.wallet.pubkey();
        let offset = core::mem::offset_of!(Mandate, agent);
        let mandates = net::scan(&self.l1, &self.chain.program, &Mandate::DISC, Mandate::LEN, Some((offset, &agent))).await?;
        for (key, data) in mandates {
            let step = async { self.step(&key, &read::<Mandate>(&data)?).await };
            if let Err(error) = step.await {
                tracing::warn!("mandate {}: {error:#}", b58(&key));
            }
        }
        Ok(())
    }

    async fn token_decimals(&self, mint: &Pubkey) -> Result<u32> {
        if let Some(decimals) = self.decimals.get(mint) {
            return Ok(decimals);
        }
        let data = self.l1.account(mint).await?.ok_or_else(|| anyhow!("no such mint"))?;
        let decimals = u32::from(*data.get(44).ok_or_else(|| anyhow!("not a mint"))?);
        self.decimals.insert(*mint, decimals);
        Ok(decimals)
    }

    /// The token's market and its net buying, at most 30 seconds old.
    async fn measure(&self, mint: &Pubkey) -> Result<(Measurement, u64)> {
        if let Some(cached) = self.measured.get(mint) {
            return Ok(cached);
        }
        let found = match &self.market {
            MarketSource::Orca(markets) => {
                let market = orca::market_of(markets, mint)?;
                let state = self.pool_state(&market.pool).await?;
                let measurement = orca::measure(&state, mint, &self.chain.usdc_mint)?;
                let net_buy = orca::net_buy_qty(&self.l1, &market.pool, &state, mint, now_s() as i64).await?;
                (measurement, net_buy)
            }
            MarketSource::CoinGecko { client, network } | MarketSource::Fixture { client, network } => {
                self.measure_listed(client, network, mint).await?
            }
        };
        self.measured.insert(*mint, found);
        Ok(found)
    }

    /// A Whirlpool pool as the chain holds it now.
    async fn pool_state(&self, pool: &Pubkey) -> Result<orca::PoolState> {
        let data = self.l1.account(pool).await?.ok_or_else(|| anyhow!("no account at pool {}", b58(pool)))?;
        orca::decode(&data)
    }

    /// CoinGecko's view (or the fixture server's, in its shape): the pool
    /// list, the composition of the deepest candidates, and the trades of
    /// the deepest one.
    async fn measure_listed(&self, coingecko: &Client, network: &str, mint: &Pubkey) -> Result<(Measurement, u64)> {
        let (address, decimals) = (b58(mint), self.token_decimals(mint).await?);
        let addresses = match self.pools.get(mint) {
            Some(addresses) => addresses,
            None => {
                let listed = coingecko.onchain_token_pools(network, &address, 1, &[]).await?;
                let addresses: Vec<String> = depth::candidates(&listed).into_iter().map(String::from).collect();
                self.pools.insert(*mint, addresses.clone());
                addresses
            }
        };
        if addresses.is_empty() {
            bail!("CoinGecko lists no pool of this token");
        }
        let addresses: Vec<&str> = addresses.iter().map(String::as_str).collect();
        let pools = coingecko.onchain_pools_multi(network, &addresses, &[("include_composition", "true")]).await?;
        let measurement = depth::measure(&pools, &address, decimals).ok_or_else(|| anyhow!("no pool has both sides"))?;
        // The flow of the deepest pool stands for the token's.
        let deepest = pools
            .iter()
            .max_by(|a, b| a.reserve_usd.unwrap_or(0.0).total_cmp(&b.reserve_usd.unwrap_or(0.0)))
            .ok_or_else(|| anyhow!("no pools"))?;
        let trades = coingecko.onchain_pool_trades(network, &deepest.address, &[]).await?;
        let net_buy = depth::net_buy_qty(&trades, &address, decimals, now_s() as i64);
        Ok((measurement, net_buy))
    }

    async fn submit(&self, rpc: &Rpc, wallet: &Wallet, instruction: Instruction) -> Result<String> {
        let instructions = [set_compute_unit_limit(COMPUTE_UNITS), instruction];
        let wire = wallet.sign(&self.chain.program, &instructions, &rpc.latest_blockhash().await?).await?;
        net::send(rpc, &wire).await
    }

    /// Makes sure the board holds a reference for `mint` young enough to
    /// open an auction on, and returns its slot and the board's nonce.
    async fn reference(&self, mint: &Pubkey, m: &Measurement) -> Result<(u8, Nonce)> {
        let now = now_s() as i64;
        let (kept, board) = chain::ref_board(&self.rollup, &self.chain).await?;
        if let Some((index, slot)) = board.as_ref().and_then(|b| chain::ref_slot(b, mint)) {
            if slot.slot.is_fresh(now, REF_MAX_AGE / 2) {
                return Ok((index, kept));
            }
        }
        let (wallet, rollup) = self.reporter.as_ref().ok_or_else(|| anyhow!("the reference is stale and this process has no reporter key"))?;
        let reporter = wallet.pubkey();
        if !m.postable() {
            bail!("the pools disagree too much to post a reference");
        }
        let (index, nonce) = match &board {
            // No board yet, or the one at the payer's nonce is gone: made at
            // a fresh nonce. One someone funded is refused (AddressTaken)
            // and the next tick tries another.
            None => {
                let nonce = chain::new_nonce()?;
                self.submit(rollup, wallet, self.chain.init_ref(&reporter, &nonce, Some(&kept))).await?;
                (0, nonce)
            }
            Some(b) => (
                chain::ref_slot(b, mint)
                    .map(|(index, _)| index)
                    .or_else(|| chain::free_slot(b))
                    .ok_or_else(|| anyhow!("the reference board is full"))?,
                kept,
            ),
        };
        // ponytail: posts the measured price as it is. A move beyond the
        // program's cap is refused and tried again next tick, when the cap
        // is wider; feed-kit's `next_price` walks it in if that is too slow.
        let post = self.chain.post_ref(
            &reporter,
            index,
            mint,
            m.mid_px,
            m.confidence,
            m.pool.r_token,
            m.pool.r_usdc,
            m.pool.fee_bps,
            now,
            &nonce,
        );
        self.submit(rollup, wallet, post).await?;
        Ok((index, nonce))
    }

    async fn step(&self, key: &Pubkey, m: &Mandate) -> Result<()> {
        let now = now_s() as i64;
        let id = b58(key);
        let agent = self.wallet.pubkey();
        let dlp = DELEGATION_PROGRAM_ID.to_bytes();

        // The mandate's latest listing, read where it lives.
        let mut listing: Option<(Pubkey, Listing, bool, Option<Pubkey>)> = None;
        if m.listings > 0 {
            let l_key = self.chain.listing(key, m.listings - 1);
            if let Some((owner, data)) = net::info(&self.l1, &l_key).await? {
                let on_mainnet = owner == self.chain.program;
                let data = if on_mainnet { data } else { self.rollup.account(&l_key).await?.unwrap_or(data) };
                let book_owner = net::info(&self.l1, &self.chain.book(&l_key)).await?.map(|(owner, _)| owner);
                listing = Some((l_key, read::<Listing>(&data)?, on_mainnet, book_owner));
            }
        }
        let listing_tag = |l_key: &Pubkey| json!({"action": "open", "listing": b58(l_key)});
        let listing_view = match &listing {
            Some((l_key, l, on_mainnet, book_owner)) => {
                let opened = self.log.landed(&id, "open", &listing_tag(l_key))?;
                let mut view = listing_view(l, *on_mainnet, opened, book_owner.is_some());
                if private(l) && view.withdrawn && view.book_open {
                    // Every lock is `bid_lock`, and the escrow's balance shows in the rollup.
                    let escrow = chain::ata(&self.chain.custodian(&self.chain.book(l_key), &l.custody_nonce), &self.chain.usdc_mint);
                    view.locks_left = net::token_balance(&self.rollup, &escrow).await? >= l.bid_lock.max(1);
                }
                Some(view)
            }
            None => None,
        };
        // Clearing, withdrawals and closed mandates never need a quote.
        let mut view = View {
            now,
            rollup: self.chain.validator.is_some(),
            reveal_secs: self.reveal_secs,
            mandate: mandate_view(m),
            listing: listing_view,
            market: None,
        };
        let market = if crate::seller::needs_market(&view) {
            match self.measure(&m.mint).await {
                Ok(found) => Some(found),
                Err(error) => {
                    tracing::warn!("mandate {id}: no market data: {error:#}");
                    None
                }
            }
        } else {
            None
        };
        view.market = market.map(|(measurement, net_buy_qty)| Market { pool: measurement.pool, net_buy_qty });
        let action = decide(&view);
        let inputs = json!({
            "view": view,
            "mid_px": market.map(|(measurement, _)| measurement.mid_px),
            "dump_px": market.and_then(|(measurement, _)| measurement.pool.dump_px(m.remaining())),
        });

        let outcome = match self.act(key, m, &listing, market, action, now, &agent, &dlp).await {
            Ok(outcome) => outcome,
            Err(error) => {
                tracing::warn!("mandate {id}: {action:?} failed: {error:#}");
                Outcome {
                    kind: "failed",
                    rule: "The step could not be completed; it is tried again",
                    output: json!({"attempted": action}),
                    facts: vec![],
                    signature: None,
                }
            }
        };
        // Repeated waits and completed mandates need neither a new row nor a billable model call.
        if outcome.signature.is_none() && self.log.last(&id)?.is_some_and(|d| d.kind == outcome.kind && d.output == outcome.output) {
            return Ok(());
        }
        let text = llm::reason(self.model.as_deref(), outcome.rule, &outcome.facts).await;
        let decision = NewDecision {
            mandate: &id,
            ts: now,
            kind: outcome.kind,
            inputs: &inputs,
            rule: outcome.rule,
            output: &outcome.output,
            text: &text,
        };
        // Steps that sent a transaction are always written; waiting for
        // the same reason is written once.
        match outcome.signature {
            Some(signature) => self.log.set_signature(self.log.record(&decision)?, &signature)?,
            None => {
                self.log.record(&decision)?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn act(
        &self,
        key: &Pubkey,
        m: &Mandate,
        listing: &Option<(Pubkey, Listing, bool, Option<Pubkey>)>,
        market: Option<(Measurement, u64)>,
        action: Action,
        now: i64,
        agent: &Pubkey,
        dlp: &Pubkey,
    ) -> Result<Outcome> {
        let c = &self.chain;
        let tokens = |atoms: u64| format!("{atoms} token atoms");
        let on_listing = || listing.as_ref().ok_or_else(|| anyhow!("the mandate has no listing"));
        // A listing the rollup holds is written there, anything else on mainnet.
        let venue = |on_mainnet: bool| if on_mainnet { &self.l1 } else { &self.rollup };
        let done = |kind, rule, output: Value, facts, signature: String| Outcome {
            kind,
            rule,
            output,
            facts,
            signature: Some(signature),
        };
        Ok(match action {
            Action::List { block_qty } => {
                let (measurement, _) = market.ok_or_else(|| anyhow!("no market data"))?;
                let dump = measurement.pool.dump_px(block_qty).unwrap_or(0);
                let facts = vec![
                    ("block", tokens(block_qty)),
                    ("pool depth", tokens(measurement.pool.r_token)),
                    ("estimated price if dumped at once", format!("{dump} USDC atoms per 1e9 token atoms")),
                    ("auction lengths in minutes", "5, 15 or 60".to_string()),
                ];
                let pick = match &self.model {
                    Some(model) => llm::pick_preset(model.as_ref(), &facts).await,
                    None => None,
                };
                let minutes = rules::choose_preset(pick, now, m.expiry, self.reveal_secs).ok_or_else(|| anyhow!("no auction length fits before the mandate expires"))?;
                let deadline = now + minutes * 60;
                // Rollup mode is the private rollup (only the `per` build
                // takes a validator), where balances show: every bid locks
                // the same, the block at the market price.
                let private = c.validator.is_some();
                let bid_lock = if private {
                    rules::bid_lock(block_qty, measurement.mid_px, m.min_px).ok_or_else(|| anyhow!("the block's value does not fit"))?
                } else {
                    0
                };
                // A fresh nonce: in the private rollup the custodians' addresses end with it.
                let nonce = chain::new_nonce()?;
                let list = if private {
                    c.list_block_private(agent, key, m.listings, &m.mint, block_qty, deadline, bid_lock, &nonce)
                } else {
                    c.list_block(agent, key, m.listings, &m.mint, block_qty, deadline, 0, &nonce)
                };
                let signature = self.submit(&self.l1, &self.wallet, list).await?;
                let mut facts = facts;
                facts.push(("chosen auction length in minutes", minutes.to_string()));
                if private {
                    facts.push(("every bid locks, whatever its price", format!("{bid_lock} USDC atoms: the block at the reference price")));
                }
                let rule = if m.listings == 0 {
                    "List the whole remainder as one block in a sealed-bid auction"
                } else {
                    "Relist the remainder: the last auction found no buyer at the reserve"
                };
                done("list", rule, json!({"action": "list", "block_qty": block_qty, "minutes": minutes, "deadline": deadline, "auction": m.listings + 1, "bid_lock": bid_lock}), facts, signature)
            }
            Action::Delegate => {
                let (l_key, l, ..) = on_listing()?;
                let delegate = if private(l) { c.delegate_listing_private(agent, key, l_key, &m.mint, &l.custody_nonce) } else { c.delegate_listing(agent, key, l_key) };
                let signature = self.submit(&self.l1, &self.wallet, delegate).await?;
                done("delegate", "Move the listing and its book into the rollup before bids are taken", json!({"action": "delegate", "listing": b58(l_key)}), vec![], signature)
            }
            Action::Open => {
                let (l_key, l, on_mainnet, _) = on_listing()?;
                let (measurement, _) = market.ok_or_else(|| anyhow!("no market data"))?;
                let (index, ref_nonce) = self.reference(&m.mint, &measurement).await?;
                // In the private rollup the book is sealed and a Hydra crank clears it at the deadline.
                // A fresh auction nonce each try: one whose crank address someone funded is refused (AddressTaken).
                let open = if private(l) { c.open_auction_private(agent, key, l_key, index, true, &ref_nonce, &chain::new_nonce()?) } else { c.open_auction(agent, key, l_key, index, &ref_nonce) };
                let signature = self.submit(venue(*on_mainnet), &self.wallet, open).await?;
                let facts = vec![("block", tokens(l.block_qty)), ("bids close at unix time", l.deadline.to_string())];
                done("open", "Open the auction; the program sets the reserve to the higher of the owner's minimum and the dump price", json!({"action": "open", "listing": b58(l_key)}), facts, signature)
            }
            Action::Clear => {
                let (l_key, l, on_mainnet, _) = on_listing()?;
                // A private listing's sealed bids, at the nonce its book keeps.
                let nonce = if private(l) { Some(chain::book_nonce(&self.rollup, c, l_key).await?) } else { None };
                let signature = self.submit(venue(*on_mainnet), &self.wallet, c.clear(key, l_key, nonce.as_ref())).await?;
                done("clear", "Clear the auction: the highest bid at or above the reserve wins", json!({"action": "clear", "listing": b58(l_key)}), vec![], signature)
            }
            Action::Settle => {
                let (l_key, l, on_mainnet, _) = on_listing()?;
                let settle = if private(l) {
                    c.settle_private(key, l_key, &l.winner, &m.mint, &chain::book_nonce(&self.rollup, c, l_key).await?, &l.custody_nonce, 0)
                } else {
                    c.settle(key, l_key, &l.winner, &m.mint, l.delegated != 0)
                };
                let signature = self.submit(venue(*on_mainnet), &self.wallet, settle).await?;
                let rule = if private(l) {
                    "Settle: the winner's lock pays for the block and the listing goes back to mainnet, where the winner is paid"
                } else {
                    "Settle: tokens to the winner and its payment to the listing; a listing in the rollup is sent back to mainnet"
                };
                done("settle", rule, json!({"action": "settle", "listing": b58(l_key)}), vec![], signature)
            }
            Action::Withdraw => {
                let (l_key, l, ..) = on_listing()?;
                if private(l) {
                    // Settle's three undelegations land in separate Solana
                    // transactions: an eata still delegated a minute after
                    // the listing came home did not land, and the withdrawal
                    // waits for it. Settle's release form sends it again.
                    let p = c.private(l_key, &m.mint, &l.custody_nonce);
                    let mut stranded = 0u8;
                    for (bit, eata) in [(1u8, p.block_eata), (2, p.proceeds_eata)] {
                        if net::info(&self.l1, &eata).await?.is_some_and(|(owner, _)| owner == *dlp) {
                            stranded |= bit;
                        }
                    }
                    if stranded != 0 && now.saturating_sub(l.committed_at) >= COMMIT_RETRY_SECONDS {
                        let nonce = chain::book_nonce(&self.rollup, c, l_key).await?;
                        let release = c.settle_private(key, l_key, &l.winner, &m.mint, &nonce, &l.custody_nonce, stranded);
                        let signature = self.submit(&self.rollup, &self.wallet, release).await?;
                        return Ok(done("release", "Send back again the listing's token accounts whose undelegation did not land", json!({"action": "release", "listing": b58(l_key), "mask": stranded}), vec![], signature));
                    }
                }
                // A private listing's winner is paid here, on mainnet.
                let withdraw = if private(l) {
                    c.withdraw_listing_private(key, l_key, &m.mint, agent, (l.winner != [0; 32]).then_some(&l.winner), &l.custody_nonce)
                } else {
                    c.withdraw_listing(key, l_key, &m.mint, agent)
                };
                let signature = self.submit(&self.l1, &self.wallet, withdraw).await?;
                let facts = vec![("sold in the auction", tokens(l.clear_qty)), ("received", format!("{} USDC atoms", l.proceeds))];
                let rule = if private(l) && l.winner != [0; 32] {
                    "Return the unsold tokens and the proceeds to the mandate's vaults, and pay the winner its tokens and the rest of its lock"
                } else {
                    "Return the unsold tokens and the proceeds to the mandate's vaults"
                };
                done("withdraw", rule, json!({"action": "withdraw", "listing": b58(l_key), "qty": l.clear_qty, "usdc": l.proceeds}), facts, signature)
            }
            Action::CloseBook => {
                let (l_key, l, _, book_owner) = on_listing()?;
                // A book the delegation program holds is still in the rollup:
                // the first call, there, schedules the commit that brings it back.
                let in_rollup = book_owner.as_ref() == Some(dlp);
                let sink = c.vault(key, &c.usdc_mint);
                let rpc = venue(!in_rollup);
                // Where the book can be read (anywhere but the private
                // rollup) the losers are refunded first; refunds are paid
                // to the bidder whoever sends them. A sealed book is closed
                // once its bidders have claimed theirs.
                let close = if private(l) {
                    // A first call whose commit did not land a minute later
                    // takes the retry form; an escrow eata still delegated
                    // a minute after the book came home, the release form.
                    let book = match self.rollup.account(&c.book(l_key)).await? {
                        Some(data) => Some(read::<Book>(&data)?),
                        None => None,
                    };
                    let late = |b: &Book| b.released != 0 && now.saturating_sub(b.released_at) >= COMMIT_RETRY_SECONDS;
                    let escrow_eata = c.private(l_key, &m.mint, &l.custody_nonce).escrow_eata;
                    let stranded = !in_rollup && net::info(&self.l1, &escrow_eata).await?.is_some_and(|(owner, _)| owner == *dlp);
                    match book.as_ref() {
                        Some(b) if in_rollup && b.released != 0 && !late(b) => bail!("the book's commit is on its way to mainnet"),
                        Some(b) if in_rollup && late(b) => c.close_book_private(key, l_key, &sink, agent, true, &l.custody_nonce, broker::auction::RETRY),
                        Some(b) if stranded && late(b) => {
                            let release = c.close_book_private(key, l_key, &sink, agent, true, &l.custody_nonce, broker::auction::RELEASE);
                            let signature = self.submit(&self.rollup, &self.wallet, release).await?;
                            return Ok(done("release", "Send the escrow's token account back again: its undelegation did not land", json!({"action": "release", "listing": b58(l_key), "escrow": true}), vec![], signature));
                        }
                        _ => c.close_book_private(key, l_key, &sink, agent, in_rollup, &l.custody_nonce, 0),
                    }
                } else {
                    for bidder in open_locks(rpc, c, l_key).await.unwrap_or_default() {
                        self.submit(rpc, &self.wallet, c.claim_refund(l_key, &bidder)).await?;
                    }
                    c.close_book(key, l_key, &sink, agent, in_rollup)
                };
                let signature = self.submit(rpc, &self.wallet, close).await?;
                done("close_book", "Close the empty book", json!({"action": "close_book", "listing": b58(l_key), "in_rollup": in_rollup}), vec![], signature)
            }
            Action::Slice { qty } => {
                let (measurement, net_buy) = market.ok_or_else(|| anyhow!("no market data"))?;
                // The least the venue promises for the slice, and what it
                // takes to build the route once the rules accept that.
                let (min_out, quoted) = match &self.venue {
                    Venue::None => bail!("no swap route is configured"),
                    Venue::Jupiter(jupiter) => {
                        let quote = jupiter.quote(&m.mint, &c.usdc_mint, qty, SLIPPAGE_BPS, key).await?;
                        let min_out = jupiter::quote_min_out(&quote).ok_or_else(|| anyhow!("the quote has no amount"))?;
                        (min_out, Quoted::Jupiter(quote))
                    }
                    Venue::Orca => {
                        let MarketSource::Orca(markets) = &self.market else {
                            bail!("the Orca venue needs the Orca market source");
                        };
                        // Read again, so the quote, the tick arrays and the
                        // swap all describe the pool as it is now.
                        let pool = orca::market_of(markets, &m.mint)?.pool;
                        let state = self.pool_state(&pool).await?;
                        let fresh = orca::measure(&state, &m.mint, &c.usdc_mint)?;
                        let min_out = orca::after_slippage(orca::quote(&fresh.pool, qty)?);
                        (min_out, Quoted::Orca { pool, state })
                    }
                };
                let mut facts = vec![
                    ("slice", tokens(qty)),
                    ("net buying in the last 5 minutes", tokens(net_buy)),
                    ("share of net buying sold", "10%".to_string()),
                    ("price impact in bps", rules::impact_bps(qty, measurement.pool.r_token).to_string()),
                    ("impact limit in bps", rules::MAX_IMPACT_BPS.to_string()),
                    ("quote after slippage", format!("{min_out} USDC atoms")),
                ];
                if let Quoted::Orca { pool, .. } = &quoted {
                    facts.push(("venue", orca::VENUE_NAME.to_string()));
                    facts.push(("pool", b58(pool)));
                }
                if let Err(skip) = rules::check_quote(qty, min_out, m.min_px) {
                    return Ok(Outcome {
                        kind: "wait",
                        rule: "No slice: the route would pay less than the owner's minimum price",
                        output: json!({"action": "wait", "why": skip}),
                        facts,
                        signature: None,
                    });
                }
                let (vault_t, vault_usdc) = (c.vault(key, &m.mint), c.vault(key, &c.usdc_mint));
                let route = match (&self.venue, quoted) {
                    (Venue::Jupiter(jupiter), Quoted::Jupiter(quote)) => {
                        let swap = jupiter.swap_instruction(&quote, key).await?;
                        jupiter::route(&swap, key, &m.mint, &c.usdc_mint, &vault_t, &vault_usdc)?
                    }
                    (_, Quoted::Orca { pool, state }) => {
                        let arrays = orca::live_tick_arrays(&self.l1, &pool, &state, state.sells_a(&m.mint)?).await?;
                        let threshold = orca::threshold(min_out, qty, m.min_px);
                        facts.push(("least the swap may pay", format!("{threshold} USDC atoms")));
                        orca::route(&pool, &state, &m.mint, key, &vault_t, &vault_usdc, &arrays, qty, threshold)?
                    }
                    _ => bail!("the quote does not belong to the configured venue"),
                };
                if route.program != self.swap_program {
                    bail!("the route goes through a program the config does not allow");
                }
                let before = net::token_balance(&self.l1, &vault_usdc).await?;
                let signature = self.submit(&self.l1, &self.wallet, c.slice_swap(agent, key, &m.mint, qty, &route.program, route.accounts, &route.data)).await?;
                let received = net::token_balance(&self.l1, &vault_usdc).await?.saturating_sub(before);
                facts.push(("received", format!("{received} USDC atoms")));
                done("slice", "Slice: a tenth of net buying, capped by the owner's maximum, only under 50 bps of impact and at or above the minimum price", json!({"action": "slice", "qty": qty, "usdc": received}), facts, signature)
            }
            Action::Wait(why) => Outcome {
                kind: "wait",
                rule: "Wait: no rule allows a step now",
                output: json!({"action": "wait", "why": why}),
                facts: vec![("because", why.describe())],
                signature: None,
            },
            Action::Done(why) => Outcome {
                kind: "done",
                rule: "Done: nothing is left for the agent to do on this mandate",
                output: json!({"action": "done", "why": why}),
                facts: vec![("sold", tokens(m.qty_sold)), ("of", tokens(m.qty_total)), ("proceeds", format!("{} USDC atoms", m.proceeds))],
                signature: None,
            },
        })
    }
}

/// A venue's answer for a slice, kept until the rules accept its price.
enum Quoted {
    Jupiter(Value),
    Orca { pool: Pubkey, state: orca::PoolState },
}

/// The listing is in the private rollup: ephemeral token custody.
fn private(l: &Listing) -> bool {
    l.custody == custody_kind::EPHEMERAL
}

/// The book is readable outside the private rollup (local mode, commit and
/// reveal): who still has a lock in it.
pub async fn open_locks(rpc: &Rpc, chain: &Chain, listing: &Pubkey) -> Result<Vec<Pubkey>> {
    Ok(match rpc.account(&chain.book(listing)).await? {
        Some(data) => chain::bidders(&read::<Book>(&data)?),
        None => vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use feed_kit::budget::Budget;

    #[test]
    fn a_single_ledger_must_name_its_venue() {
        assert_eq!(venue_kind(Some("orca"), false).unwrap(), VenueKind::Orca);
        assert_eq!(venue_kind(Some("orca"), true).unwrap(), VenueKind::Orca);
        assert_eq!(venue_kind(Some(" fixture\n"), false).unwrap(), VenueKind::Fixture);
        assert_eq!(venue_kind(None, true).unwrap(), VenueKind::CoinGecko);
        // Unset on a single ledger: the seller does not start, and says what to set.
        let refused = venue_kind(None, false).unwrap_err().to_string();
        assert!(refused.contains("BROKER_VENUE is not set") && refused.contains("orca") && refused.contains("fixture"));
        // Nothing is guessed from a value it does not know, CoinGecko included.
        for unknown in ["jupiter", "coingecko", "Orca", "mock", ""] {
            assert!(venue_kind(Some(unknown), false).is_err(), "{unknown}");
            assert!(venue_kind(Some(unknown), true).is_err(), "{unknown}");
        }
    }

    #[test]
    fn the_polling_plan_fits_the_paid_plan_for_two_tokens_and_no_more() {
        // CoinGecko's paid plan as feed-kit counts it: 500 calls a minute,
        // 500,000 a month. Two live tokens use 362,880 calls a month.
        assert!(Budget::new(500, 500_000).plan(&polls(2)).is_ok());
        assert!(Budget::new(500, 500_000).plan(&polls(3)).is_err());
    }
}
