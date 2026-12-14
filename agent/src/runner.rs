//! The seller's loop: every 15 seconds, for each mandate that names this
//! agent, read the chain, measure the market, ask [`seller::decide`] for the
//! one next step, send it and log it.
//!
//! Where the market is read and where slices go is configuration
//! ([`MarketSource`], [`Venue`]): on devnet both are Orca's Whirlpool pools,
//! read and swapped on chain ([`orca`]); on a rollup the market is CoinGecko
//! and the venue Jupiter; the local test scripts use synthetic fixtures.
//!
//! Anyone can name the agent in a mandate, so what it will spend is bounded
//! ([`caps`]): listings out, listings a day, a least mandate size, and a
//! reserve of SOL that only winding down may touch. A step that fails waits
//! longer each time before it is tried again ([`Backoff`]), and every
//! transaction is simulated by the RPC before it is sent (`net::solana_rpc`).
//!
//! **Unverified**: the loop has never run against a cluster, CoinGecko's
//! onchain endpoints, Jupiter or Privy. The decisions it executes and the
//! instructions it sends are tested in `seller.rs`, `rules.rs`, `chain.rs`,
//! `caps.rs` and `orca.rs`; the Whirlpool route is the one the program's
//! LiteSVM test runs against the real Whirlpool program.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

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
    backoff::Backoff,
    caps::{self, SellerCaps, Usage},
    chain::{self, listing_view, mandate_view, read, Chain, Nonce},
    depth::{self, Measurement},
    jupiter::{self, Jupiter},
    llm::{self, LanguageModel},
    log::{Decision, Log, NewDecision},
    net, orca,
    privy::Wallet,
    rules,
    seller::{decide, Action, Market, Unit, Units, View, Wait},
    trail,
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

impl VenueKind {
    /// As `BROKER_VENUE` spells it, and `/status` reports it.
    pub fn name(self) -> &'static str {
        match self {
            VenueKind::Orca => "orca",
            VenueKind::Fixture => "fixture",
            VenueKind::CoinGecko => "coingecko",
        }
    }
}

/// One market as `/status` and `/markets` show it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MarketView {
    pub decimals: Option<u32>,
    /// The last measurement that succeeded: the pool, the net buying, when.
    pub last: Option<(Measurement, u64, i64)>,
    /// Why the latest attempt failed; `None` when it succeeded.
    pub error: Option<&'static str>,
}

/// What the loop last read, for the API: nothing here is asked of the RPC
/// when `/status` is.
#[derive(Debug, Default)]
pub struct SellerState {
    /// When the last tick that read the chain finished.
    pub last_tick_at: Option<i64>,
    pub agent_lamports: Option<u64>,
    pub reporter_lamports: Option<u64>,
    /// Mandates naming the agent that the last tick did not find finished.
    pub mandates_live: u64,
    pub markets: HashMap<Pubkey, MarketView>,
}

pub type SharedState = Arc<Mutex<SellerState>>;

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
    /// What each recent pool transaction did, so none is fetched twice.
    pub flow: Cache<String, i128>,
    pub caps: SellerCaps,
    pub backoff: Backoff,
    pub state: SharedState,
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

    fn with_state<T>(&self, change: impl FnOnce(&mut SellerState) -> T) -> T {
        change(&mut self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
    }

    pub async fn tick(&self) -> Result<()> {
        self.log.purge(now_s() as i64)?;
        self.measured.purge();
        self.pools.purge();
        self.decimals.purge();
        self.flow.purge();
        let agent = self.wallet.pubkey();
        // What the agent holds decides whether it may start anything new.
        let lamports = net::balance(&self.l1, &agent).await?;
        let reporter_lamports = match &self.reporter {
            Some((wallet, _)) => net::balance(&self.l1, &wallet.pubkey()).await.ok(),
            None => None,
        };
        // What the sentences write quote amounts with; kept for a day.
        if let Err(error) = self.token_decimals(&self.chain.usdc_mint).await {
            tracing::warn!("the quote mint's decimals: {error:#}");
        }
        // Every configured market is measured whether a mandate needs it or
        // not: `/status`, `/markets` and the report's price line read it.
        if let MarketSource::Orca(markets) = &self.market {
            for market in markets {
                if let Ok(decimals) = self.token_decimals(&market.mint).await {
                    self.with_state(|state| state.markets.entry(market.mint).or_default().decimals = Some(decimals));
                }
                if let Err(error) = self.measure(&market.mint).await {
                    tracing::warn!("market {}: {error:#}", market.symbol);
                }
            }
        }
        let offset = core::mem::offset_of!(Mandate, agent);
        let mandates = net::scan(&self.l1, &self.chain.program, &Mandate::DISC, Mandate::LEN, Some((offset, &agent))).await?;
        let (mut live, mut ids) = (0u64, HashSet::new());
        for (key, data) in mandates {
            ids.insert(b58(&key));
            let step = async { self.step(&key, &read::<Mandate>(&data)?, lamports).await };
            match step.await {
                Ok(true) => {}
                Ok(false) => live += 1,
                Err(error) => {
                    live += 1;
                    tracing::warn!("mandate {}: {error:#}", b58(&key));
                }
            }
        }
        // A backoff's subject starts with its mandate.
        self.backoff.retain(|subject| ids.contains(subject.split(':').next().unwrap_or(subject)));
        self.with_state(|state| {
            state.last_tick_at = Some(now_s() as i64);
            state.agent_lamports = Some(lamports);
            state.reporter_lamports = reporter_lamports;
            state.mandates_live = live;
        });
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

    /// How the sentences of a mandate selling `mint` write amounts, from what
    /// the agent already holds: the symbol its markets give the token, the
    /// quote token's by its mint, and the decimals the loop has read. Never
    /// an RPC call: what is not known yet is written in atoms.
    fn units(&self, mint: &Pubkey) -> Units {
        let symbol = match &self.market {
            MarketSource::Orca(markets) => orca::market_of(markets, mint).ok().map(|market| market.symbol.clone()),
            _ => None,
        };
        Units {
            token: Unit { symbol, decimals: self.decimals.get(mint) },
            quote: Unit {
                symbol: chain::quote_symbol(&self.chain.usdc_mint).map(str::to_string),
                decimals: self.decimals.get(&self.chain.usdc_mint),
            },
        }
    }

    /// The token's market and its net buying, at most 30 seconds old. While
    /// the RPC is rate limiting, the last measurement stands in for up to a
    /// minute ([`orca::usable_after`]); any other failure, or a longer one,
    /// is an error and the mandate waits.
    async fn measure(&self, mint: &Pubkey) -> Result<(Measurement, u64)> {
        if let Some(cached) = self.measured.get(mint) {
            return Ok(cached);
        }
        let now = now_s() as i64;
        match self.measure_now(mint, now).await {
            Ok(found) => {
                self.measured.insert(*mint, found);
                self.with_state(|state| {
                    let view = state.markets.entry(*mint).or_default();
                    (view.last, view.error) = (Some((found.0, found.1, now)), None);
                });
                // The report's price line.
                if let Err(error) = self.log.sample(&b58(mint), now, found.0.mid_px) {
                    tracing::warn!("price sample: {error:#}");
                }
                Ok(found)
            }
            Err(error) => {
                let last = self.with_state(|state| {
                    let view = state.markets.entry(*mint).or_default();
                    view.error = Some(orca::failure_note(&error));
                    view.last
                });
                match last {
                    Some((measurement, net_buy, at)) if orca::usable_after(&error, at, now) => {
                        tracing::warn!("{}: rate limited; using the measurement made {} s ago", b58(mint), now - at);
                        Ok((measurement, net_buy))
                    }
                    _ => Err(error),
                }
            }
        }
    }

    async fn measure_now(&self, mint: &Pubkey, now: i64) -> Result<(Measurement, u64)> {
        Ok(match &self.market {
            MarketSource::Orca(markets) => {
                let market = orca::market_of(markets, mint)?;
                let state = self.pool_state(&market.pool).await?;
                let measurement = orca::measure(&state, mint, &self.chain.usdc_mint)?;
                let net_buy = orca::net_buy_qty(&self.l1, &market.pool, &state, mint, now, &self.flow).await?;
                (measurement, net_buy)
            }
            MarketSource::CoinGecko { client, network } | MarketSource::Fixture { client, network } => {
                self.measure_listed(client, network, mint).await?
            }
        })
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
        self.submit_all(rpc, wallet, vec![instruction]).await
    }

    /// One transaction of `instructions`, in order, after the compute limit.
    async fn submit_all(&self, rpc: &Rpc, wallet: &Wallet, mut instructions: Vec<Instruction>) -> Result<String> {
        instructions.insert(0, set_compute_unit_limit(COMPUTE_UNITS));
        let wire = wallet.sign(&self.chain.program, &instructions, &rpc.latest_blockhash().await?).await?;
        net::send(rpc, &wire).await
    }

    /// Writes a row. One without a transaction that repeats the mandate's
    /// last row (the same wait, the same failure) is not written again; nor
    /// is a second `done`, whose reason alone can change (`sold`, then
    /// `closed` once the owner collects): the first one already said that
    /// nothing is left to do.
    async fn record(&self, id: &str, now: i64, inputs: &Value, outcome: Outcome, reasoned: bool) -> Result<()> {
        let repeats = |last: Decision| last.kind == outcome.kind && (last.kind == "done" || last.output == outcome.output);
        if outcome.signature.is_none() && self.log.last(id)?.is_some_and(repeats) {
            return Ok(());
        }
        // A step's reason may be the model's; a refund's is the rule's own sentence.
        let text = if reasoned {
            llm::reason(self.model.as_deref(), outcome.rule, &outcome.facts).await
        } else {
            llm::plain_reason(outcome.rule, &outcome.facts)
        };
        let row = self.log.record(&NewDecision {
            mandate: id,
            ts: now,
            kind: outcome.kind,
            inputs,
            rule: outcome.rule,
            output: &outcome.output,
            text: &text,
        })?;
        if let Some(signature) = outcome.signature {
            self.log.set_signature(row, &signature)?;
        }
        Ok(())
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

    /// The mandate's next step, with `lamports` in the agent's wallet.
    /// `Ok(true)` when nothing is left for the agent to do on it.
    async fn step(&self, key: &Pubkey, m: &Mandate, lamports: u64) -> Result<bool> {
        let now = now_s() as i64;
        let id = b58(key);
        let agent = self.wallet.pubkey();
        let dlp = DELEGATION_PROGRAM_ID.to_bytes();

        // What the hosted agent does not take on. Only before anything is
        // listed: a mandate with a block out is always wound down.
        if m.listings == 0 && m.status != broker::state::mandate_status::CLOSED {
            let no_market = matches!(&self.market, MarketSource::Orca(markets) if orca::market_of(markets, &m.mint).is_err());
            let held = if no_market {
                Some(Wait::NoMarket)
            } else {
                self.caps.too_small(m.qty_total, m.min_px).map(|usdc| Wait::BelowMinimumSize {
                    usdc,
                    minimum: self.caps.min_mandate_usdc_atoms,
                })
            };
            if let Some(why) = held {
                let inputs = json!({"mandate": mandate_view(m)});
                self.record(&id, now, &inputs, waiting(why, &self.units(&m.mint)), false).await?;
                return Ok(true);
            }
        }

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
        // What the listing caps count: a listing is out until its book is closed.
        if let Some((l_key, _, _, book_owner)) = &listing {
            if book_owner.is_some() {
                self.log.listing_seen(&b58(l_key), &id, now)?;
            } else {
                self.log.listing_closed(&b58(l_key))?;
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
        // Why there is no measurement, when there is none: the seller sees
        // it on the `wait` row.
        let mut unmeasured = None;
        let market = if crate::seller::needs_market(&view) {
            match self.measure(&m.mint).await {
                Ok(found) => Some(found),
                Err(error) => {
                    tracing::warn!("mandate {id}: no market data: {error:#}");
                    unmeasured = Some(orca::failure_note(&error));
                    None
                }
            }
        } else {
            None
        };
        view.market = market.map(|(measurement, net_buy_qty)| Market { pool: measurement.pool, net_buy_qty });
        let usage = Usage {
            live_listings: self.log.live_listings()?,
            listings_today: self.log.listings_since(caps::day_start(now))?,
            lamports,
        };
        // The rules' step, or the wait a spending limit puts in its place.
        let action = caps::gate(decide(&view), &self.caps, &usage);
        let finished = matches!(action, Action::Done(_));
        // A step that failed is not tried again until its wait is over.
        if !self.backoff.ready(&id, action.kind(), now) {
            return Ok(finished);
        }
        let inputs = json!({
            "view": view,
            "mid_px": market.map(|(measurement, _)| measurement.mid_px),
            "dump_px": market.and_then(|(measurement, _)| measurement.pool.dump_px(m.remaining())),
        });

        let outcome = match self.act(key, &id, m, &listing, market, action, now, &agent, &dlp).await {
            Ok(mut outcome) => {
                self.backoff.succeeded(&id, action.kind());
                if let (Action::Wait(Wait::NoMarketData), Some(note)) = (action, unmeasured) {
                    outcome.output["detail"] = json!(note);
                    outcome.facts.push(("the measurement failed because", note.to_string()));
                }
                outcome
            }
            Err(error) => {
                let retry_in = self.backoff.failed(&id, action.kind(), now);
                tracing::warn!("mandate {id}: {action:?} failed, next try in {retry_in} s: {error:#}");
                // The row says why: a refusal that passes is told from a defect by it.
                let cause = net::cause(&error);
                Outcome {
                    kind: "failed",
                    rule: "The step could not be completed; it is tried again after a wait that doubles each time",
                    output: json!({"attempted": action, "retry_in": retry_in, "error": cause}),
                    facts: vec![("because", cause), ("tried again in", format!("{retry_in} seconds"))],
                    signature: None,
                }
            }
        };
        self.record(&id, now, &inputs, outcome, true).await?;
        Ok(finished)
    }

    #[allow(clippy::too_many_arguments)]
    async fn act(
        &self,
        key: &Pubkey,
        id: &str,
        m: &Mandate,
        listing: &Option<(Pubkey, Listing, bool, Option<Pubkey>)>,
        market: Option<(Measurement, u64)>,
        action: Action,
        now: i64,
        agent: &Pubkey,
        dlp: &Pubkey,
    ) -> Result<Outcome> {
        let c = &self.chain;
        let units = self.units(&m.mint);
        let tokens = |atoms: u64| units.tokens(atoms);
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
                    ("estimated price if dumped at once", units.price(dump)),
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
                // Counted from the moment it exists.
                self.log.listing_seen(&b58(&c.listing(key, m.listings)), id, now)?;
                let mut facts = facts;
                facts.push(("chosen auction length in minutes", minutes.to_string()));
                if private {
                    facts.push(("every bid locks, whatever its price", format!("{}: the block at the reference price", units.quote(bid_lock))));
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
                // On the base ledger in SPL custody the same transaction
                // first makes sure the winner's two token accounts exist,
                // at the agent's cost. Never for a loser.
                let pays_winner = !private(l) && *on_mainnet && self.wallet.creates_accounts() && l.winner != [0; 32];
                let settle = if private(l) {
                    vec![c.settle_private(key, l_key, &l.winner, &m.mint, &chain::book_nonce(&self.rollup, c, l_key).await?, &l.custody_nonce, 0)]
                } else if pays_winner {
                    c.settle_paying_winner(agent, key, l_key, &l.winner, &m.mint, l.delegated != 0)
                } else {
                    vec![c.settle(key, l_key, &l.winner, &m.mint, l.delegated != 0)]
                };
                let signature = self.submit_all(venue(*on_mainnet), &self.wallet, settle).await?;
                let rule = if private(l) {
                    "Settle: the winner's lock pays for the block and the listing goes back to mainnet, where the winner is paid"
                } else if pays_winner {
                    "Settle: tokens to the winner and its payment to the listing; the winner's token accounts are created first if they are missing, paid by the agent"
                } else {
                    "Settle: tokens to the winner and its payment to the listing; a listing in the rollup is sent back to mainnet"
                };
                let winner = (l.winner != [0; 32]).then(|| b58(&l.winner));
                done("settle", rule, json!({"action": "settle", "listing": b58(l_key), "winner": winner}), vec![], signature)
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
                let facts = vec![("sold in the auction", tokens(l.clear_qty)), ("received", units.quote(l.proceeds))];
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
                    // Each refund is its own transaction and its own row. One
                    // that cannot be paid (the bidder closed its USDC
                    // account: auction.rs:593) is noted once and skipped, so
                    // the others are still paid; the agent never creates a
                    // loser's account.
                    let mut unpaid = 0u64;
                    for bidder in open_locks(rpc, c, l_key).await.unwrap_or_default() {
                        let (listing_id, who) = (b58(l_key), b58(&bidder));
                        let subject = format!("{id}:{listing_id}:{who}");
                        if !self.backoff.ready(&subject, "refund", now) {
                            unpaid += 1;
                            continue;
                        }
                        let mut facts = vec![("bidder", who.clone()), ("listing", listing_id.clone())];
                        let row = match self.submit(rpc, &self.wallet, c.claim_refund(l_key, &bidder)).await {
                            Ok(signature) => {
                                self.backoff.succeeded(&subject, "refund");
                                Outcome {
                                    kind: "refund",
                                    rule: "Refund: a bid that did not win gets its whole lock back",
                                    output: json!({"action": "refund", "listing": listing_id, "bidder": who}),
                                    facts,
                                    signature: Some(signature),
                                }
                            }
                            Err(error) => {
                                let retry_in = self.backoff.failed(&subject, "refund", now);
                                tracing::warn!("mandate {id}: refund to {who} failed, next try in {retry_in} s: {error:#}");
                                unpaid += 1;
                                // In the sentence only: the row is written once per bidder, by its output.
                                facts.push(("because", net::cause(&error)));
                                Outcome {
                                    kind: "refund_failed",
                                    rule: "A bidder's refund could not be paid, most likely because its account for the quote token is gone; the other refunds go on, and this one is tried again",
                                    output: json!({"action": "refund", "listing": listing_id, "bidder": who, "failed": true}),
                                    facts,
                                    signature: None,
                                }
                            }
                        };
                        // Written once per bidder, however often it is tried.
                        if row.signature.is_some() || !self.log.exists(id, row.kind, &row.output)? {
                            self.record(id, now, &json!({}), row, false).await?;
                        }
                    }
                    if unpaid > 0 {
                        return Ok(waiting(Wait::RefundUnpaid { unpaid }, &units));
                    }
                    c.close_book(key, l_key, &sink, agent, in_rollup)
                };
                let signature = self.submit(rpc, &self.wallet, close).await?;
                // A book closed on the base ledger is gone: the listing no longer counts as out.
                if !in_rollup {
                    self.log.listing_closed(&b58(l_key))?;
                }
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
                        // swap all describe the pool as it is now. The quote
                        // is the program's own arithmetic walked over those
                        // arrays: the constant-product estimate is too high
                        // once a slice crosses a tick where liquidity ends.
                        let pool = orca::market_of(markets, &m.mint)?.pool;
                        let state = self.pool_state(&pool).await?;
                        let arrays = orca::live_tick_arrays(&self.l1, &pool, &state, state.sells_a(&m.mint)?).await?;
                        let min_out = orca::after_slippage(orca::quote_walked(&state, &arrays, &m.mint, qty)?);
                        (min_out, Quoted::Orca { pool, state: Box::new(state), arrays })
                    }
                };
                let mut facts = vec![
                    ("slice", tokens(qty)),
                    ("net buying in the last 5 minutes", tokens(net_buy)),
                    ("share of net buying sold", "10%".to_string()),
                    ("price impact in bps", rules::impact_bps(qty, measurement.pool.r_token).to_string()),
                    ("impact limit in bps", rules::MAX_IMPACT_BPS.to_string()),
                    ("quote after slippage", units.quote(min_out)),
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
                    (_, Quoted::Orca { pool, state, arrays }) => {
                        let threshold = orca::threshold(min_out, qty, m.min_px);
                        facts.push(("least the swap may pay", units.quote(threshold)));
                        orca::route(&pool, &state, &m.mint, key, &vault_t, &vault_usdc, &arrays.keys, qty, threshold)?
                    }
                    _ => bail!("the quote does not belong to the configured venue"),
                };
                if route.program != self.swap_program {
                    bail!("the route goes through a program the config does not allow");
                }
                let signature = self.submit(&self.l1, &self.wallet, c.slice_swap(agent, key, &m.mint, qty, &route.program, route.accounts, &route.data)).await?;
                // What the swap paid is what its own transaction says the
                // vault gained, which is also what the program counted. A
                // balance read after the send can be answered from before it
                // (it was, on 14 Dec 2026, and the row said 0). When the
                // transaction cannot be read in time the row says so, and
                // the report takes the figure from the chain later.
                let received = match net::sent_transaction(&self.l1, &signature).await {
                    Some(transaction) => trail::token_change(&transaction, &b58(&vault_usdc)).and_then(|change| u64::try_from(change).ok()),
                    None => None,
                };
                facts.push(match received {
                    Some(usdc) => ("received", units.quote(usdc)),
                    None => ("proceeds", "not read yet".to_string()),
                });
                done("slice", "Slice: a tenth of net buying, capped by the owner's maximum, only under 50 bps of impact and at or above the minimum price", json!({"action": "slice", "qty": qty, "usdc": received}), facts, signature)
            }
            Action::Wait(why) => waiting(why, &units),
            Action::Done(why) => Outcome {
                kind: "done",
                rule: "Done: nothing is left for the agent to do on this mandate",
                output: json!({"action": "done", "why": why}),
                facts: vec![("sold", tokens(m.qty_sold)), ("of", tokens(m.qty_total)), ("proceeds", units.quote(m.proceeds))],
                signature: None,
            },
        })
    }
}

/// The row of a wait, with its reason in words.
fn waiting(why: Wait, units: &Units) -> Outcome {
    Outcome {
        kind: "wait",
        rule: "Wait: no rule allows a step now",
        output: json!({"action": "wait", "why": why}),
        facts: vec![("because", why.describe(units))],
        signature: None,
    }
}

/// A venue's answer for a slice, kept until the rules accept its price.
enum Quoted {
    Jupiter(Value),
    Orca { pool: Pubkey, state: Box<orca::PoolState>, arrays: orca::SwapArrays },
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

    const FIXTURE: &str = include_str!("../../clients/broker/fixtures/broker.json");
    const FUNDED: u64 = 1_000_000_000;

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
    }

    /// An account the program's own LiteSVM run wrote, as bytes.
    fn sample(name: &str) -> Vec<u8> {
        let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
        unhex(fixture["samples"][name]["hex"].as_str().unwrap())
    }

    /// The sample mandate as a fresh one: open, nothing listed or sold, a day to run.
    fn fresh_mandate() -> Mandate {
        let mut m: Mandate = read(&sample("mandate")).unwrap();
        (m.status, m.live, m.listings, m.qty_sold, m.proceeds) = (broker::state::mandate_status::OPEN, 0, 0, 0, 0);
        m.expiry = now_s() as i64 + 86_400;
        m
    }

    /// The sample book, cleared, holding one lock for each of `bidders`.
    fn book_with(bidders: &[Pubkey]) -> Vec<u8> {
        use broker::state::Entry;
        use core::mem::{offset_of, size_of};
        let mut data = sample("book");
        let entries = offset_of!(Book, entries);
        data[entries..].fill(0);
        for (slot, bidder) in bidders.iter().enumerate() {
            let at = entries + slot * size_of::<Entry>();
            data[at + offset_of!(Entry, bidder)..][..32].copy_from_slice(bidder);
            data[at + offset_of!(Entry, locked)..][..8].copy_from_slice(&1_000u64.to_le_bytes());
        }
        data[offset_of!(Book, count)] = bidders.len() as u8;
        data[offset_of!(Book, phase)] = 1;
        data
    }

    fn seller(url: &str, markets: Vec<orca::Market>, caps: SellerCaps) -> Seller {
        let l1 = Arc::new(net::solana_rpc(url, None).unwrap());
        let (measured, decimals, pools) = Seller::new_caches();
        Seller {
            chain: Chain {
                program: [7; 32],
                validator: None,
                usdc_mint: [6; 32],
            },
            l1: l1.clone(),
            rollup: l1,
            wallet: Wallet::Local(feed_kit::solana::Keypair::from_seed(&[5; 32])),
            reporter: None,
            market: MarketSource::Orca(markets),
            venue: Venue::Orca,
            model: None,
            log: Arc::new(Log::in_memory().unwrap()),
            swap_program: orca::WHIRLPOOL_PROGRAM,
            reveal_secs: 0,
            measured,
            decimals,
            pools,
            flow: orca::flow_memory(),
            caps,
            backoff: Backoff::new(),
            state: SharedState::default(),
        }
    }

    fn market(mint: Pubkey) -> orca::Market {
        orca::Market {
            mint,
            symbol: "devSAMO".into(),
            name: "Orca devnet SAMO".into(),
            pool: [4; 32],
        }
    }

    fn sends(seen: &Arc<Mutex<Vec<Value>>>) -> Vec<Vec<u8>> {
        use base64::{engine::general_purpose::STANDARD, Engine};
        seen.lock()
            .unwrap()
            .iter()
            .filter(|body| body["method"] == "sendTransaction")
            .map(|body| STANDARD.decode(body["params"][0].as_str().unwrap()).unwrap())
            .collect()
    }

    fn holds(wire: &[u8], needle: &[u8]) -> bool {
        wire.windows(needle.len()).any(|window| window == needle)
    }

    /// Two losing bidders, one of whom closed its USDC account: the first is
    /// refunded with a row of its own, the second is noted once and skipped,
    /// the book waits, and once the second can be paid the book closes.
    #[tokio::test]
    async fn each_refund_is_a_row_and_one_that_fails_is_skipped_until_it_can_be_paid() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        use std::sync::atomic::{AtomicBool, Ordering};
        let (paid, unpayable): (Pubkey, Pubkey) = ([21; 32], [22; 32]);
        let locked = Arc::new(Mutex::new(vec![paid, unpayable]));
        let payable = Arc::new(AtomicBool::new(false));
        let (book, can_pay) = (locked.clone(), payable.clone());
        let (url, seen) = net::tests::mock_rpc(move |method, params| match method {
            "getMultipleAccounts" => Ok(json!({"value": [{"data": [STANDARD.encode(book_with(&book.lock().unwrap())), "base64"]}]})),
            "getLatestBlockhash" => Ok(json!({"value": {"blockhash": b58(&[9; 32])}})),
            "sendTransaction" => {
                let wire = STANDARD.decode(params[0].as_str().unwrap()).unwrap();
                // A refund's data is the opcode, then the bidder.
                let refund = |bidder: &Pubkey| holds(&wire, &[&[broker::opcode::CLAIM_REFUND][..], &bidder[..]].concat());
                let mut book = book.lock().unwrap();
                match book.iter().position(refund) {
                    Some(slot) if book[slot] == unpayable && !can_pay.load(Ordering::SeqCst) => {
                        Err(json!({"code": -32002, "message": "Transaction simulation failed: InvalidAccountData"}))
                    }
                    Some(slot) => Ok(json!(format!("refund-{}", book.remove(slot)[0]))),
                    None => Ok(json!("close")),
                }
            }
            "getSignatureStatuses" => Ok(json!({"value": [{"err": null}]})),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let seller = seller(&url, vec![], SellerCaps::default());
        let (key, id): (Pubkey, &str) = ([2; 32], "mandate");
        let m = fresh_mandate();
        let l_key = seller.chain.listing(&key, 0);
        let l: Listing = read(&sample("listingSettled")).unwrap();
        assert!(!private(&l));
        let listing = Some((l_key, l, true, Some(seller.chain.program)));
        let (agent, dlp) = (seller.wallet.pubkey(), DELEGATION_PROGRAM_ID.to_bytes());
        seller.log.listing_seen(&b58(&l_key), id, 1_000).unwrap();
        let close = |now: i64| seller.act(&key, id, &m, &listing, None, Action::CloseBook, now, &agent, &dlp);
        let rows = || seller.log.for_mandate(id, 2_000).unwrap();
        let refund = |bidder: &Pubkey| json!({"action": "refund", "listing": b58(&l_key), "bidder": b58(bidder)});

        // The first refund lands; the second is refused; the book is not closed.
        let outcome = close(1_000).await.unwrap();
        assert_eq!((outcome.kind, outcome.signature.clone()), ("wait", None));
        assert_eq!(outcome.output, json!({"action": "wait", "why": {"why": "refund_unpaid", "unpaid": 1}}));
        assert_eq!(sends(&seen).len(), 2, "no close_book was sent");
        let written = rows();
        assert_eq!(written.len(), 2);
        assert_eq!((written[0].kind.as_str(), written[0].tx_sig.as_deref()), ("refund", Some("refund-21")));
        assert_eq!(written[0].output, refund(&paid));
        assert_eq!((written[1].kind.as_str(), written[1].tx_sig.as_deref()), ("refund_failed", None));
        assert_eq!(written[1].output, json!({"action": "refund", "listing": b58(&l_key), "bidder": b58(&unpayable), "failed": true}));
        assert!(written[1].text.contains("because sendTransaction: Transaction simulation failed: InvalidAccountData"), "{}", written[1].text);
        assert_eq!(seller.log.live_listings().unwrap(), 1, "the listing still counts as out");

        // Next tick: the failed refund is waiting, nothing is sent, nothing is written.
        assert_eq!(close(1_001).await.unwrap().kind, "wait");
        assert_eq!((sends(&seen).len(), rows().len()), (2, 2));
        // After its wait it is tried again, refused again, and not noted twice.
        assert_eq!(close(1_015).await.unwrap().kind, "wait");
        assert_eq!((sends(&seen).len(), rows().len()), (3, 2));
        // 30 seconds now: not yet at +29.
        assert_eq!(close(1_044).await.unwrap().kind, "wait");
        assert_eq!(sends(&seen).len(), 3);

        // The bidder has an account again: the refund lands, then the book closes.
        payable.store(true, Ordering::SeqCst);
        let outcome = close(1_045).await.unwrap();
        assert_eq!((outcome.kind, outcome.signature.as_deref()), ("close_book", Some("close")));
        let written = rows();
        assert_eq!(written.len(), 3);
        assert_eq!((written[2].kind.as_str(), written[2].tx_sig.as_deref(), &written[2].output), ("refund", Some("refund-22"), &refund(&unpayable)));
        let wires = sends(&seen);
        assert_eq!(wires.len(), 5);
        assert!(holds(&wires[4], &[broker::opcode::CLOSE_BOOK]) && !holds(&wires[4], &unpayable));
        assert_eq!(seller.log.live_listings().unwrap(), 0);
        // No transaction created an account for a loser.
        assert!(wires.iter().all(|wire| !holds(wire, &broker::token::ATA_PROGRAM_ID.to_bytes())));
    }

    /// The settle transaction pays for the winner's two accounts, and for
    /// nobody's when the listing sold nothing.
    #[tokio::test]
    async fn the_settle_transaction_creates_the_winner_accounts() {
        let (url, seen) = net::tests::mock_rpc(|method, _| match method {
            "getLatestBlockhash" => Ok(json!({"value": {"blockhash": b58(&[9; 32])}})),
            "sendTransaction" => Ok(json!("settled")),
            "getSignatureStatuses" => Ok(json!({"value": [{"err": null}]})),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let seller = seller(&url, vec![], SellerCaps::default());
        let (key, m) = ([2; 32], fresh_mandate());
        let l_key = seller.chain.listing(&key, 0);
        let mut l: Listing = read(&sample("listingSettled")).unwrap();
        (l.status, l.delegated) = (broker::state::listing_status::CLEARED, 0);
        let (agent, dlp, ata_program) = (seller.wallet.pubkey(), DELEGATION_PROGRAM_ID.to_bytes(), broker::token::ATA_PROGRAM_ID.to_bytes());

        let sold = Some((l_key, l, true, Some(seller.chain.program)));
        let outcome = seller.act(&key, "mandate", &m, &sold, None, Action::Settle, 1_000, &agent, &dlp).await.unwrap();
        assert_eq!((outcome.kind, outcome.signature.as_deref()), ("settle", Some("settled")));
        assert_eq!(outcome.output, json!({"action": "settle", "listing": b58(&l_key), "winner": b58(&l.winner)}));
        let wires = sends(&seen);
        let wire = &wires[0];
        assert!(holds(wire, &ata_program));
        assert!(holds(wire, &chain::ata(&l.winner, &m.mint)) && holds(wire, &chain::ata(&l.winner, &seller.chain.usdc_mint)));

        // Nothing sold: `settle` alone.
        l.winner = [0; 32];
        let unsold = Some((l_key, l, true, Some(seller.chain.program)));
        let outcome = seller.act(&key, "mandate", &m, &unsold, None, Action::Settle, 1_000, &agent, &dlp).await.unwrap();
        assert_eq!(outcome.output["winner"], Value::Null);
        assert!(!holds(&sends(&seen)[1], &ata_program));
    }

    /// The hosted agent's limits, as a seller meets them: one `wait` row and
    /// no transaction, nor even a read of the chain.
    #[tokio::test]
    async fn a_mandate_outside_the_limits_gets_one_wait_row_and_nothing_else() {
        let (url, seen) = net::tests::mock_rpc(|_, _| Err(json!({"code": -32601, "message": "nothing should be asked"}))).await;
        let m = fresh_mandate();
        let why = |seller: &Seller, id: &Pubkey| {
            let rows = seller.log.for_mandate(&b58(id), now_s() as i64).unwrap();
            assert_eq!(rows.len(), 1, "one row, however many ticks");
            assert_eq!((rows[0].kind.as_str(), rows[0].tx_sig.as_deref()), ("wait", None));
            (rows[0].output["why"].clone(), rows[0].text.clone())
        };

        // A token the agent has no market for.
        let unlisted = seller(&url, vec![market([99; 32])], SellerCaps::default());
        for _ in 0..3 {
            assert!(unlisted.step(&[1; 32], &m, FUNDED).await.unwrap(), "nothing for the agent to do");
        }
        let (code, text) = why(&unlisted, &[1; 32]);
        assert_eq!(code, json!({"why": "no_market"}));
        assert!(text.contains("no market is configured for this token"), "{text}");

        // A mandate worth less at its own floor than the agent's minimum.
        let worth = (u128::from(m.qty_total) * u128::from(m.min_px) / 1_000_000_000) as u64;
        let picky = seller(&url, vec![market(m.mint)], SellerCaps { min_mandate_usdc_atoms: worth + 1, ..SellerCaps::default() });
        for _ in 0..3 {
            assert!(picky.step(&[1; 32], &m, FUNDED).await.unwrap());
        }
        let (code, text) = why(&picky, &[1; 32]);
        assert_eq!(code, json!({"why": "below_minimum_size", "usdc": worth, "minimum": worth + 1}));
        assert!(text.contains("below the hosted agent's minimum size"), "{text}");
        assert_eq!(seen.lock().unwrap().len(), 0, "the chain was never asked");
    }

    /// A funded agent lists; a failed listing is not sent again every tick;
    /// at its reserve, or with six listings out, it starts nothing.
    #[tokio::test]
    async fn a_failed_step_backs_off_and_the_caps_and_the_reserve_hold_new_listings_back() {
        let (url, seen) = net::tests::mock_rpc(|method, _| match method {
            "getLatestBlockhash" => Ok(json!({"value": {"blockhash": b58(&[9; 32])}})),
            // As a real RPC refuses in simulation: the program's error in the message, its logs in `data`.
            "sendTransaction" => Err(json!({
                "code": -32002,
                "message": "Transaction simulation failed: Error processing Instruction 1: custom program error: 0x7003",
                "data": {"err": {"InstructionError": [1, {"Custom": 28675}]}, "logs": ["Program log: one", "Program log: two"]},
            })),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let m = fresh_mandate();
        let seller = seller(&url, vec![market(m.mint)], SellerCaps { min_mandate_usdc_atoms: 0, ..SellerCaps::default() });
        let measured = Measurement {
            pool: rules::Pool { r_token: 31_290_000_000_000_000, r_usdc: 268_110_000_000, fee_bps: 20 },
            mid_px: 10_038,
            confidence: 0,
            pools: 1,
        };
        seller.measured.insert(m.mint, (measured, 0));
        let (key, id) = ([1; 32], b58(&[1; 32]));
        let last = || seller.log.last(&id).unwrap().unwrap();

        // The listing is refused in simulation: one `failed` row, with the wait and the cause.
        assert!(!seller.step(&key, &m, FUNDED).await.unwrap());
        assert_eq!(sends(&seen).len(), 1);
        assert_eq!(last().kind, "failed");
        let cause = "sendTransaction: Transaction simulation failed: Error processing Instruction 1: custom program error: 0x7003 (InvalidParameter)";
        assert_eq!(last().output, json!({"attempted": {"action": "list", "block_qty": m.qty_total}, "retry_in": 15, "error": cause}));
        assert!(last().text.ends_with(&format!("because {cause}; tried again in 15 seconds.")), "{}", last().text);
        assert_eq!(seller.log.live_listings().unwrap(), 0, "a listing that was not made is not counted");
        // The next ticks do not send it again.
        let asked = seen.lock().unwrap().len();
        for _ in 0..3 {
            assert!(!seller.step(&key, &m, FUNDED).await.unwrap());
        }
        assert_eq!((seen.lock().unwrap().len(), seller.log.for_mandate(&id, now_s() as i64).unwrap().len()), (asked, 1));

        // At the reserve: a wait, whatever the backoff says, and nothing sent.
        let reserve = seller.caps.min_sol_lamports;
        assert!(!seller.step(&key, &m, reserve).await.unwrap());
        assert_eq!(last().output, json!({"action": "wait", "why": {"why": "sol_reserve", "lamports": reserve, "reserve": reserve}}));
        // Six listings out: the seventh mandate waits for a place.
        for n in 0..6 {
            seller.log.listing_seen(&format!("listing-{n}"), "other", now_s() as i64).unwrap();
        }
        assert!(!seller.step(&key, &m, FUNDED).await.unwrap());
        assert_eq!(last().output, json!({"action": "wait", "why": {"why": "listing_cap", "live": 6, "cap": 6}}));
        // A place frees up, but twenty were made today.
        for n in 0..6 {
            seller.log.listing_closed(&format!("listing-{n}")).unwrap();
        }
        for n in 6..20 {
            seller.log.listing_seen(&format!("listing-{n}"), "other", now_s() as i64).unwrap();
            seller.log.listing_closed(&format!("listing-{n}")).unwrap();
        }
        assert!(!seller.step(&key, &m, FUNDED).await.unwrap());
        assert_eq!(last().output, json!({"action": "wait", "why": {"why": "daily_listing_cap", "made": 20, "cap": 20}}));
        assert_eq!(sends(&seen).len(), 1, "none of the waits sent anything");
    }

    /// What a seller sees when the pool cannot be measured, and the minute
    /// for which a rate limit is ridden out on the last measurement.
    #[tokio::test]
    async fn a_measurement_is_kept_sampled_and_stands_in_through_a_rate_limit_for_a_minute() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use base64::{engine::general_purpose::STANDARD, Engine};
        const POOL: &str = "EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4";
        let data = std::fs::read(format!("{}/../programs/broker/tests/fixtures/orca/accounts/{POOL}.bin", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let pool = orca::decode(&data).unwrap();
        let limited = Arc::new(AtomicBool::new(false));
        let refuse = limited.clone();
        let (url, _) = net::tests::mock_rpc(move |method, _| match method {
            _ if refuse.load(Ordering::SeqCst) => Err(json!({"code": 429, "message": "Too many requests for a specific RPC call"})),
            "getMultipleAccounts" => Ok(json!({"value": [{"data": [STANDARD.encode(&data), "base64"]}]})),
            "getSignaturesForAddress" => Ok(json!([])),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let mut seller = seller(&url, vec![orca::Market { pool: feed_kit::solana::pubkey(POOL).unwrap(), ..market(pool.mint_a) }], SellerCaps::default());
        seller.chain.usdc_mint = pool.mint_b;
        let mint = pool.mint_a;
        let view = |seller: &Seller| seller.with_state(|state| state.markets.get(&mint).copied().unwrap_or_default());

        // Measured: kept for `/status`, and sampled for the report's price line.
        let (measured, net_buy) = seller.measure(&mint).await.unwrap();
        assert_eq!((measured, net_buy), (orca::measure(&pool, &mint, &pool.mint_b).unwrap(), 0));
        let kept = view(&seller);
        assert_eq!((kept.last.map(|(m, n, _)| (m, n)), kept.error), (Some((measured, 0)), None));
        assert_eq!(seller.log.samples(&b58(&mint), 0, i64::MAX, 10).unwrap().iter().map(|point| point.1).collect::<Vec<_>>(), [measured.mid_px]);

        // The RPC starts answering 429. The 30-second cache is over (a new
        // cache stands for that): the last measurement stands in.
        limited.store(true, Ordering::SeqCst);
        seller.measured = Seller::new_caches().0;
        assert_eq!(seller.measure(&mint).await.unwrap(), (measured, 0));
        let kept = view(&seller);
        assert_eq!(kept.error, Some("the RPC is rate limiting the agent (HTTP 429)"));
        assert!(kept.last.is_some(), "the last good figures stay on show");
        // A minute later it no longer does: the measurement fails closed.
        let aged = |seconds: i64| seller.with_state(|state| state.markets.get_mut(&mint).unwrap().last = Some((measured, 0, now_s() as i64 - seconds)));
        aged(orca::STALE_ON_LIMIT_S + 2);
        assert!(orca::rate_limited(&seller.measure(&mint).await.unwrap_err()));

        // And the seller is told why on its mandate: one `wait` row.
        let mut m = fresh_mandate();
        m.mint = mint;
        let key = [1; 32];
        for _ in 0..2 {
            assert!(!seller.step(&key, &m, FUNDED).await.unwrap());
        }
        let rows = seller.log.for_mandate(&b58(&key), now_s() as i64).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].output, json!({"action": "wait", "why": {"why": "no_market_data"}, "detail": "the RPC is rate limiting the agent (HTTP 429)"}));
        assert!(rows[0].text.contains("the measurement failed because the RPC is rate limiting the agent"), "{}", rows[0].text);
        // Within the minute the mandate goes on: here, to its listing (refused by this RPC, which is not the point).
        aged(10);
        assert!(!seller.step(&key, &m, FUNDED).await.unwrap());
        assert_eq!(seller.log.last(&b58(&key)).unwrap().unwrap().output["attempted"]["action"], "list");
    }

    /// The hosted instance wrote "done: sold" and then, once the owner had
    /// collected, "done: closed" (14 Dec 2026): the reason is part of the
    /// output, so the row did not count as a repeat.
    #[tokio::test]
    async fn a_finished_mandate_gets_one_done_row_whatever_becomes_of_it_afterwards() {
        let (url, seen) = net::tests::mock_rpc(|_, _| Err(json!({"code": -32601, "message": "nothing should be asked"}))).await;
        let mut m = fresh_mandate();
        (m.status, m.qty_sold) = (broker::state::mandate_status::WORKING, m.qty_total);
        let seller = seller(&url, vec![market(m.mint)], SellerCaps { min_mandate_usdc_atoms: 0, ..SellerCaps::default() });
        let (key, id) = ([1; 32], b58(&[1; 32]));
        let rows = || seller.log.for_mandate(&id, now_s() as i64).unwrap();

        assert!(seller.step(&key, &m, FUNDED).await.unwrap());
        assert_eq!(rows().iter().map(|d| (d.kind.clone(), d.output.clone())).collect::<Vec<_>>(), [("done".to_string(), json!({"action": "done", "why": {"why": "sold"}}))]);
        // The owner closes the mandate; later it would also count as expired.
        m.status = broker::state::mandate_status::CLOSED;
        assert!(seller.step(&key, &m, FUNDED).await.unwrap());
        m.status = broker::state::mandate_status::WORKING;
        m.expiry = now_s() as i64 - 1;
        assert!(seller.step(&key, &m, FUNDED).await.unwrap());
        assert_eq!(rows().len(), 1, "{:?}", rows().iter().map(|d| d.output.clone()).collect::<Vec<_>>());
        assert_eq!(seen.lock().unwrap().len(), 0);
    }

    /// The slice the hosted agent logged as "received 0 USDC atoms", sent
    /// again here: the pool as captured, the transaction as it landed, and
    /// a vault that still reads as before the swap, as it did that day.
    #[tokio::test]
    async fn a_slice_is_logged_with_what_its_own_transaction_paid_the_vault() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        const ACCOUNTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../programs/broker/tests/fixtures/orca/accounts");
        const POOL: &str = "EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4";
        const SLICE: u64 = 201_988_162;
        let (_, chain, key, signature, transaction) = trail::tests::journey();
        let vault = b58(&chain.vault(&key, &chain.usdc_mint));
        // A token account holding the auction's 30,717 atoms and nothing of the slice.
        let mut stale = vec![0u8; 165];
        stale[64..72].copy_from_slice(&30_717u64.to_le_bytes());
        let (readable, reads) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicUsize::new(0)));
        let (can_read, read, sent, stale_vault) = (readable.clone(), reads.clone(), signature.clone(), vault.clone());
        let (url, seen) = net::tests::mock_rpc(move |method, params| match method {
            "getMultipleAccounts" => Ok(json!({"value": params[0].as_array().unwrap().iter().map(|key| {
                let key = key.as_str().unwrap();
                let data = if key == stale_vault { Some(stale.clone()) } else { std::fs::read(format!("{ACCOUNTS}/{key}.bin")).ok() };
                data.map_or(Value::Null, |data| json!({"data": [STANDARD.encode(data), "base64"]}))
            }).collect::<Vec<_>>()})),
            "getLatestBlockhash" => Ok(json!({"value": {"blockhash": b58(&[9; 32])}})),
            "sendTransaction" => Ok(json!(sent)),
            "getSignatureStatuses" => Ok(json!({"value": [{"err": null, "confirmationStatus": "confirmed"}]})),
            // The node that answers first has not caught up; the next one has.
            "getTransaction" if can_read.load(Ordering::SeqCst) && read.fetch_add(1, Ordering::SeqCst) > 0 => Ok(transaction.clone()),
            "getTransaction" => Ok(Value::Null),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let pool = orca::decode(&std::fs::read(format!("{ACCOUNTS}/{POOL}.bin")).unwrap()).unwrap();
        let mint = pool.mint_a;
        assert_eq!(pool.mint_b, chain.usdc_mint, "the captured pool is devSAMO against the instance's quote token");
        let mut seller = seller(&url, vec![orca::Market { pool: feed_kit::solana::pubkey(POOL).unwrap(), ..market(mint) }], SellerCaps::default());
        seller.chain = chain;
        // What the loop has read by the time a mandate is sliced.
        seller.decimals.insert(mint, 9);
        seller.decimals.insert(seller.chain.usdc_mint, 6);
        let mut m = fresh_mandate();
        (m.mint, m.min_px) = (mint, 9_536);
        let measured = orca::measure(&pool, &mint, &pool.mint_b).unwrap();
        let (agent, dlp, id) = (seller.wallet.pubkey(), DELEGATION_PROGRAM_ID.to_bytes(), b58(&key));
        let slice = || seller.act(&key, &id, &m, &None, Some((measured, 2_019_881_621)), Action::Slice { qty: SLICE }, 1_000, &agent, &dlp);
        let fact = |outcome: &Outcome, label: &str| outcome.facts.iter().find(|(name, _)| *name == label).map(|(_, value)| value.clone());

        let outcome = slice().await.unwrap();
        assert_eq!((outcome.kind, outcome.signature.as_deref()), ("slice", Some(signature.as_str())));
        assert_eq!(outcome.output, json!({"action": "slice", "qty": SLICE, "usdc": 2_023}));
        // The sentence is in whole units under the tokens' own names.
        assert_eq!(fact(&outcome, "received").as_deref(), Some("0.002023 devUSDC"));
        assert_eq!(fact(&outcome, "slice").as_deref(), Some("0.201988162 devSAMO"));
        assert_eq!(fact(&outcome, "net buying in the last 5 minutes").as_deref(), Some("2.019881621 devSAMO"));
        let text = llm::plain_reason(outcome.rule, &outcome.facts);
        assert!(!text.contains("atoms") && !text.contains(" USDC"), "{text}");
        // The vault's balance, which can be answered from before the swap, was never asked for.
        let asked_for_the_vault = |seen: &Arc<Mutex<Vec<Value>>>| seen.lock().unwrap().iter().any(|body| body["method"] == "getMultipleAccounts" && body["params"][0].as_array().unwrap().contains(&json!(vault)));
        assert!(!asked_for_the_vault(&seen));

        // No node returns the transaction in time: the slice landed all the
        // same, and its row says the proceeds are not read, never 0.
        readable.store(false, Ordering::SeqCst);
        let outcome = slice().await.unwrap();
        assert_eq!((outcome.kind, outcome.signature.as_deref()), ("slice", Some(signature.as_str())));
        assert_eq!(outcome.output, json!({"action": "slice", "qty": SLICE, "usdc": null}));
        assert_eq!((fact(&outcome, "proceeds").as_deref(), fact(&outcome, "received")), (Some("not read yet"), None));
        assert!(llm::plain_reason(outcome.rule, &outcome.facts).ends_with("proceeds not read yet."));
        assert!(!asked_for_the_vault(&seen));
    }

    /// On both of the hosted instance's first mandates the first
    /// `open_auction` failed in the very second the reference was posted for
    /// it (14 Dec 2026, 15:10:26 and 15:49:18 UTC). The cluster here behaves
    /// as devnet does: the post shows as `processed` at once, and what is
    /// simulated at `confirmed` sees it only once it is confirmed.
    #[tokio::test]
    async fn an_auction_is_opened_once_the_reference_posted_for_it_is_confirmed() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let chain = Chain { program: [7; 32], validator: None, usdc_mint: [6; 32] };
        let payer = b58(&chain.payer());
        let (confirmed, polls, sent) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (visible, asked) = (confirmed.clone(), polls.clone());
        let (url, seen) = net::tests::mock_rpc(move |method, params| match method {
            // The payer, then the board it names, whose one reference is years old.
            "getMultipleAccounts" => {
                let account = if params[0][0] == payer.as_str() { sample("payer") } else { sample("refBoard") };
                Ok(json!({"value": [{"data": [STANDARD.encode(account), "base64"]}]}))
            }
            "getLatestBlockhash" => Ok(json!({"value": {"blockhash": b58(&[9; 32])}})),
            "sendTransaction" => match sent.fetch_add(1, Ordering::SeqCst) {
                0 => Ok(json!("posted")),
                _ if visible.load(Ordering::SeqCst) => Ok(json!("opened")),
                _ => Err(json!({"code": -32002, "message": "Transaction simulation failed: Error processing Instruction 1: custom program error: 0x7011"})),
            },
            "getSignatureStatuses" if params[0][0] == "posted" => Ok(match asked.fetch_add(1, Ordering::SeqCst) {
                0 => json!({"value": [{"slot": 7, "err": null, "confirmationStatus": "processed"}]}),
                _ => {
                    visible.store(true, Ordering::SeqCst);
                    json!({"value": [{"slot": 7, "err": null, "confirmationStatus": "confirmed"}]})
                }
            }),
            "getSignatureStatuses" => Ok(json!({"value": [{"slot": 8, "err": null, "confirmationStatus": "confirmed"}]})),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let mut seller = seller(&url, vec![], SellerCaps::default());
        seller.reporter = Some((Wallet::Local(feed_kit::solana::Keypair::from_seed(&[8; 32])), seller.l1.clone()));
        let (key, m) = ([2; 32], fresh_mandate());
        let l: Listing = read(&sample("listingOpen")).unwrap();
        assert!(!private(&l));
        let listing = Some((seller.chain.listing(&key, 0), l, true, Some(seller.chain.program)));
        let measured = Measurement {
            pool: rules::Pool { r_token: 31_290_000_000_000_000, r_usdc: 268_110_000_000, fee_bps: 20 },
            mid_px: 10_038,
            confidence: 0,
            pools: 1,
        };
        let (agent, dlp) = (seller.wallet.pubkey(), DELEGATION_PROGRAM_ID.to_bytes());
        let outcome = seller.act(&key, "mandate", &m, &listing, Some((measured, 0)), Action::Open, now_s() as i64, &agent, &dlp).await;
        let outcome = outcome.unwrap_or_else(|error| panic!("the auction was sent before its reference was confirmed: {error:#}"));
        assert_eq!((outcome.kind, outcome.signature.as_deref()), ("open", Some("opened")));
        assert!(confirmed.load(Ordering::SeqCst) && polls.load(Ordering::SeqCst) >= 2);
        assert_eq!(sends(&seen).len(), 2, "the reference, then the auction: once each");
    }

    #[test]
    fn the_polling_plan_fits_the_paid_plan_for_two_tokens_and_no_more() {
        // CoinGecko's paid plan as feed-kit counts it: 500 calls a minute,
        // 500,000 a month. Two live tokens use 362,880 calls a month.
        assert!(Budget::new(500, 500_000).plan(&polls(2)).is_ok());
        assert!(Budget::new(500, 500_000).plan(&polls(3)).is_err());
    }
}
