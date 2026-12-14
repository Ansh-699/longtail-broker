//! The seller's next step for one mandate, as a pure function of what the
//! chain says. The loop in `main.rs` reads the accounts, calls [`decide`],
//! sends the one transaction it names and logs the decision.
//!
//! A block sale of everything first: the sealed-bid sale is where size can
//! change hands without a print. An auction that sold nothing is run again,
//! up to [`rules::MAX_LISTINGS`] in all; whatever the auctions do not sell is
//! worked into the market's own buying in slices.

use broker::state::{listing_status, mandate_status, COMMIT_RETRY_SECONDS};
use serde::Serialize;

use crate::rules::{self, Skip, SliceInputs};

/// The mandate as the agent reads it from mainnet.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct MandateView {
    pub status: u8,
    pub qty_total: u64,
    pub qty_sold: u64,
    pub min_px: u64,
    pub max_slice_qty: u64,
    pub min_gap: u32,
    pub expiry: i64,
    pub last_slice_at: i64,
    pub listings: u32,
}

impl MandateView {
    pub fn remaining(&self) -> u64 {
        self.qty_total.saturating_sub(self.qty_sold)
    }
}

/// The mandate's latest listing.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ListingView {
    pub status: u8,
    pub withdrawn: bool,
    /// Handed to the rollup by `delegate_listing`.
    pub delegated: bool,
    /// Mainnet holds the listing again (or still): its owner there is the
    /// program, not the delegation program.
    pub on_mainnet: bool,
    pub deadline: i64,
    pub reveal_until: i64,
    pub committed_at: i64,
    /// `open_auction` landed. The book is sealed in the private rollup, so
    /// this comes from the agent's own log, not from reading the reserve.
    pub opened: bool,
    /// The book account still exists.
    pub book_open: bool,
    /// The auction found a buyer (`clear_qty > 0`). A delegated listing that
    /// sold nothing is still settled, so the status alone does not say.
    pub sold: bool,
    /// A Hydra crank clears it at the deadline (the private rollup): the
    /// agent clears by hand only [`CRANK_GRACE`] seconds later.
    pub cranked: bool,
    /// A private book's escrow still holds a lock (its balance shows in the
    /// rollup): a loser has not claimed its refund, so the book cannot close.
    pub locks_left: bool,
}

/// How long after the deadline the agent leaves a cranked auction to its
/// crank, which is scheduled for one second after it.
pub const CRANK_GRACE: i64 = 30;

/// What the market looks like, when the agent has a fresh measurement.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Market {
    pub pool: rules::Pool,
    /// Net buying of the last five minutes, in token atoms.
    pub net_buy_qty: u64,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct View {
    pub now: i64,
    /// The program runs with a validator: listings are delegated.
    pub rollup: bool,
    /// `Config.reveal_secs` when bids are commit-and-reveal, else zero.
    pub reveal_secs: u32,
    pub mandate: MandateView,
    pub listing: Option<ListingView>,
    pub market: Option<Market>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    /// `list_block` of everything that is left. The auction length comes
    /// from the model's pick through [`rules::choose_preset`].
    List { block_qty: u64 },
    /// `delegate_listing`.
    Delegate,
    /// `post_ref` if the board is stale, then `open_auction`.
    Open,
    Clear,
    Settle,
    Withdraw,
    CloseBook,
    /// Ask the route for a quote on `qty`, check it with
    /// [`rules::check_quote`], then `slice_swap`.
    Slice { qty: u64 },
    Wait(Wait),
    /// Nothing more for the agent to do: write the report.
    Done(Done),
}

impl Action {
    /// The step's name: the `kind` of its log row, and what a failure of
    /// it backs off under.
    pub fn kind(&self) -> &'static str {
        match self {
            Action::List { .. } => "list",
            Action::Delegate => "delegate",
            Action::Open => "open",
            Action::Clear => "clear",
            Action::Settle => "settle",
            Action::Withdraw => "withdraw",
            Action::CloseBook => "close_book",
            Action::Slice { .. } => "slice",
            Action::Wait(_) => "wait",
            Action::Done(_) => "done",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum Wait {
    /// No fresh measurement of the pools.
    NoMarketData,
    /// The token has no market in the agent's configuration: it is never
    /// measured, listed or sliced.
    NoMarket,
    /// The mandate's quantity at its floor price is worth `usdc` USDC
    /// atoms, under the hosted agent's `minimum`.
    BelowMinimumSize { usdc: u64, minimum: u64 },
    /// The agent has `live` listings out, its limit.
    ListingCap { live: u64, cap: u64 },
    /// The agent made `made` listings since 00:00 UTC, its limit for a day.
    DailyListingCap { made: u64, cap: u64 },
    /// The agent's SOL is at its reserve, which pays only for winding down
    /// what is already listed.
    SolReserve { lamports: u64, reserve: u64 },
    /// A bidder's refund could not be paid, so the book cannot be closed
    /// yet; `unpaid` locks are left in it.
    RefundUnpaid { unpaid: u64 },
    /// Bids (or reveals) are being taken until this time.
    AuctionRunning { until: i64 },
    /// The commit that hands the listing back has `retry_in` seconds before
    /// it may be scheduled again.
    CommitPending { retry_in: i64 },
    NoSlice(Skip),
}

impl Wait {
    /// Why, in words, for the decision card.
    pub fn describe(&self) -> String {
        match self {
            Wait::NoMarketData => "there is no fresh measurement of the token's pools".into(),
            Wait::NoMarket => "no market is configured for this token".into(),
            Wait::BelowMinimumSize { usdc, minimum } => format!(
                "the mandate is below the hosted agent's minimum size: {usdc} USDC atoms at its floor price, under {minimum}"
            ),
            Wait::ListingCap { live, cap } => {
                format!("the agent has {live} listings out, its limit of {cap}; this mandate waits for a place")
            }
            Wait::DailyListingCap { made, cap } => {
                format!("the agent made {made} listings today, its limit of {cap}; it lists again after 00:00 UTC")
            }
            Wait::SolReserve { lamports, reserve } => format!(
                "the agent holds {lamports} lamports, at or under its reserve of {reserve}, which pays only for winding down what is already listed"
            ),
            Wait::RefundUnpaid { unpaid } => format!(
                "{unpaid} bidder's refund could not be paid (no USDC account to pay it into), so the book stays open until it can"
            ),
            Wait::AuctionRunning { until } => format!("the auction takes bids and reveals until unix time {until}"),
            Wait::CommitPending { retry_in } => {
                format!("the commit that returns the listing to mainnet may be sent again in {retry_in} seconds")
            }
            Wait::NoSlice(skip) => match skip {
                Skip::NotWorking => "slices start once the auction is over".into(),
                Skip::Expired => "the mandate has expired".into(),
                Skip::NothingLeft => "there is nothing left to slice".into(),
                Skip::TooSoon { wait_s } => format!("the owner's gap between slices has {wait_s} seconds to run"),
                Skip::NoBuyFlow => "nobody is buying on balance, so there is nothing to sell into".into(),
                Skip::ImpactTooHigh { bps } => {
                    format!("the slice would move the price {bps} bps, over the limit of {} bps", rules::MAX_IMPACT_BPS)
                }
                Skip::QuoteBelowMinimum { out } => {
                    format!("the route would pay {out} USDC atoms, under the owner's minimum price")
                }
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum Done {
    Sold,
    Expired,
    Cancelled,
    Closed,
    /// The mandate expires before the shortest auction could clear, and
    /// slices only start after an auction.
    NoTimeForAuction,
}

/// When the agent clears by hand: the end of the bids (and reveals), or a
/// little later when a crank is to clear it.
fn clear_by_hand(l: &ListingView) -> i64 {
    l.reveal_until + if l.cranked { CRANK_GRACE } else { 0 }
}

/// Winds a listing down: clear, settle, withdraw, close the book. `None`
/// once nothing of it is left to do.
fn wind_down(now: i64, l: &ListingView, ended: bool) -> Option<Action> {
    if l.withdrawn {
        return l.book_open.then_some(Action::CloseBook);
    }
    Some(match l.status {
        // A mandate that ended clears at once, as unsold.
        listing_status::OPEN if ended || now >= clear_by_hand(l) => Action::Clear,
        listing_status::OPEN => Action::Wait(Wait::AuctionRunning {
            until: clear_by_hand(l),
        }),
        // Never left mainnet and nothing to swap: withdraw directly.
        listing_status::UNSOLD if l.on_mainnet && !l.delegated => Action::Withdraw,
        listing_status::CLEARED | listing_status::UNSOLD => Action::Settle,
        // Settled, and mainnet has it: the scheduled action did not run, or
        // there was none.
        _ if l.on_mainnet => Action::Withdraw,
        // Settled and still in the rollup: the commit did not land.
        _ => {
            let since = now.saturating_sub(l.committed_at);
            if since >= COMMIT_RETRY_SECONDS {
                Action::Settle
            } else {
                Action::Wait(Wait::CommitPending {
                    retry_in: COMMIT_RETRY_SECONDS - since,
                })
            }
        }
    })
}

/// The one thing to do next for this mandate.
pub fn decide(v: &View) -> Action {
    let m = &v.mandate;
    let ended = m.status == mandate_status::CANCELLED || v.now >= m.expiry;
    if m.status == mandate_status::CLOSED {
        return Action::Done(Done::Closed);
    }
    // Whatever state the mandate is in, a listing that is out comes home.
    let mut book_waits = false;
    if let Some(l) = &v.listing {
        let auction_live = l.status == listing_status::OPEN && !ended;
        if auction_live && !l.opened && v.now < l.deadline {
            return if v.rollup && !l.delegated {
                Action::Delegate
            } else if v.market.is_some() {
                Action::Open
            } else {
                Action::Wait(Wait::NoMarketData)
            };
        }
        match wind_down(v.now, l, ended) {
            // A private book closes once every loser has claimed its
            // refund, which the agent cannot do for bids it cannot read:
            // while a lock is left it is tried when nothing else is to be done.
            Some(Action::CloseBook) if l.locks_left => book_waits = true,
            Some(action) => return action,
            None => {}
        }
    }
    match after_listing(v) {
        Action::Wait(_) | Action::Done(_) if book_waits => Action::CloseBook,
        next => next,
    }
}

/// Only fetch a quote if it can change the next action. A waiting private
/// refund can hide a sale behind the fallback CloseBook action.
pub fn needs_market(v: &View) -> bool {
    if v.market.is_some() {
        return false;
    }
    let needs_quote = Action::Wait(Wait::NoMarketData);
    match decide(v) {
        Action::CloseBook if v.listing.is_some_and(|l| l.locks_left) => after_listing(v) == needs_quote,
        next => next == needs_quote,
    }
}

/// The mandate's next step once its latest listing holds nothing up.
fn after_listing(v: &View) -> Action {
    let m = &v.mandate;
    if m.status == mandate_status::CANCELLED {
        return Action::Done(Done::Cancelled);
    }
    if v.now >= m.expiry {
        return Action::Done(Done::Expired);
    }
    if m.remaining() == 0 {
        return Action::Done(Done::Sold);
    }
    match m.status {
        mandate_status::OPEN => {
            if rules::choose_preset(None, v.now, m.expiry, v.reveal_secs).is_none() {
                return Action::Done(Done::NoTimeForAuction);
            }
            if v.market.is_none() {
                return Action::Wait(Wait::NoMarketData);
            }
            Action::List {
                block_qty: m.remaining(),
            }
        }
        mandate_status::WORKING => {
            let Some(market) = &v.market else {
                return Action::Wait(Wait::NoMarketData);
            };
            // The last auction found no buyer at the reserve: try again
            // while auctions are left and one fits before the expiry.
            let unsold = v.listing.is_some_and(|l| !l.sold);
            if unsold
                && m.listings < rules::MAX_LISTINGS
                && rules::choose_preset(None, v.now, m.expiry, v.reveal_secs).is_some()
            {
                return Action::List {
                    block_qty: m.remaining(),
                };
            }
            match rules::plan_slice(&SliceInputs {
                status: m.status,
                now: v.now,
                expiry: m.expiry,
                last_slice_at: m.last_slice_at,
                min_gap: m.min_gap,
                max_slice_qty: m.max_slice_qty,
                remaining: m.remaining(),
                net_buy_qty: market.net_buy_qty,
                pool: market.pool,
            }) {
                Ok(qty) => Action::Slice { qty },
                Err(skip) => Action::Wait(Wait::NoSlice(skip)),
            }
        }
        // Listed with no listing to act on: the accounts were read between
        // two transactions. Look again.
        _ => Action::Wait(Wait::NoMarketData),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: u64 = 1_000_000_000;
    const NOW: i64 = 1_000_000;

    fn mandate(status: u8) -> MandateView {
        MandateView {
            status,
            qty_total: 1_000 * TOKEN,
            qty_sold: 0,
            min_px: 800_000,
            max_slice_qty: 50 * TOKEN,
            min_gap: 60,
            expiry: NOW + 86_400,
            last_slice_at: 0,
            listings: 0,
        }
    }

    fn market() -> Market {
        Market {
            pool: rules::Pool {
                r_token: 100_000 * TOKEN,
                r_usdc: 100_000_000_000,
                fee_bps: 30,
            },
            net_buy_qty: 300 * TOKEN,
        }
    }

    fn listing(status: u8) -> ListingView {
        ListingView {
            status,
            withdrawn: false,
            delegated: false,
            on_mainnet: true,
            deadline: NOW + 300,
            reveal_until: NOW + 300,
            committed_at: 0,
            opened: false,
            book_open: true,
            sold: true,
            cranked: false,
            locks_left: false,
        }
    }

    fn view(m: MandateView, l: Option<ListingView>) -> View {
        View {
            now: NOW,
            rollup: false,
            reveal_secs: 0,
            mandate: m,
            listing: l,
            market: Some(market()),
        }
    }

    #[test]
    fn a_fresh_mandate_lists_everything_once_the_pools_are_measured() {
        let mut v = view(mandate(mandate_status::OPEN), None);
        assert_eq!(decide(&v), Action::List { block_qty: 1_000 * TOKEN });
        v.market = None;
        assert_eq!(decide(&v), Action::Wait(Wait::NoMarketData));
    }

    #[test]
    fn a_mandate_too_short_for_any_auction_is_left_alone() {
        let mut v = view(mandate(mandate_status::OPEN), None);
        v.mandate.expiry = NOW + 300;
        assert_eq!(decide(&v), Action::Done(Done::NoTimeForAuction));
        v.mandate.expiry = NOW + 301;
        assert_eq!(decide(&v), Action::List { block_qty: 1_000 * TOKEN });
        // With a reveal window the shortest auction is that much longer.
        v.reveal_secs = 90;
        assert_eq!(decide(&v), Action::Done(Done::NoTimeForAuction));
    }

    #[test]
    fn a_listed_block_is_delegated_in_rollup_mode_then_opened() {
        let mut v = view(mandate(mandate_status::LISTED), Some(listing(listing_status::OPEN)));
        // Local mode: straight to the auction.
        assert_eq!(decide(&v), Action::Open);
        v.rollup = true;
        assert_eq!(decide(&v), Action::Delegate);
        v.listing.as_mut().unwrap().delegated = true;
        v.listing.as_mut().unwrap().on_mainnet = false;
        assert_eq!(decide(&v), Action::Open);
        // Opening needs a reference, which needs a measurement.
        v.market = None;
        assert_eq!(decide(&v), Action::Wait(Wait::NoMarketData));
    }

    #[test]
    fn an_open_auction_is_left_alone_until_bids_and_reveals_are_in() {
        let mut l = listing(listing_status::OPEN);
        l.opened = true;
        l.reveal_until = l.deadline + 90;
        let mut v = view(mandate(mandate_status::LISTED), Some(l));
        assert_eq!(decide(&v), Action::Wait(Wait::AuctionRunning { until: NOW + 390 }));
        v.now = NOW + 389;
        assert_eq!(decide(&v), Action::Wait(Wait::AuctionRunning { until: NOW + 390 }));
        v.now = NOW + 390;
        assert_eq!(decide(&v), Action::Clear);
    }

    #[test]
    fn an_auction_that_never_opened_is_cleared_at_its_deadline() {
        let mut v = view(mandate(mandate_status::LISTED), Some(listing(listing_status::OPEN)));
        v.now = NOW + 300;
        assert_eq!(decide(&v), Action::Clear);
    }

    #[test]
    fn a_cleared_listing_is_settled_then_withdrawn_then_its_book_closed() {
        let mut v = view(mandate(mandate_status::LISTED), Some(listing(listing_status::CLEARED)));
        assert_eq!(decide(&v), Action::Settle);
        v.listing.as_mut().unwrap().status = listing_status::SETTLED;
        assert_eq!(decide(&v), Action::Withdraw);
        v.listing.as_mut().unwrap().withdrawn = true;
        v.mandate.status = mandate_status::WORKING;
        assert_eq!(decide(&v), Action::CloseBook);
        v.listing.as_mut().unwrap().book_open = false;
        assert_eq!(decide(&v), Action::Slice { qty: 30 * TOKEN });
    }

    #[test]
    fn a_private_book_waiting_for_a_refund_holds_up_no_sale() {
        // A private sale sold 300 of the 1,000 and is withdrawn. A loser has
        // not claimed its refund, so the book cannot close, and the agent
        // cannot claim it for the loser: the book is sealed.
        let mut l = listing(listing_status::SETTLED);
        (l.withdrawn, l.cranked, l.locks_left) = (true, true, true);
        let mut m = mandate(mandate_status::WORKING);
        (m.qty_sold, m.listings) = (300 * TOKEN, 1);
        let mut v = view(m, Some(l));
        assert_eq!(decide(&v), Action::Slice { qty: 30 * TOKEN });
        // Every lock claimed: the book closes first, as in local mode.
        v.listing.as_mut().unwrap().locks_left = false;
        assert_eq!(decide(&v), Action::CloseBook);
        v.listing.as_mut().unwrap().locks_left = true;
        // With nothing else to do, the book is tried.
        v.market = None;
        assert_eq!(decide(&v), Action::CloseBook);
        v.market = Some(market());
        v.mandate.qty_sold = 1_000 * TOKEN;
        assert_eq!(decide(&v), Action::CloseBook);
    }

    #[test]
    fn market_reads_follow_sales_and_leave_settlement_and_refunds_independent() {
        let mut v = view(mandate(mandate_status::OPEN), None);
        v.market = None;
        assert!(needs_market(&v));
        v.mandate.status = mandate_status::LISTED;
        v.listing = Some(listing(listing_status::OPEN));
        assert!(needs_market(&v));
        v.listing.as_mut().unwrap().opened = true;
        assert!(!needs_market(&v));
        v.listing.as_mut().unwrap().status = listing_status::CLEARED;
        assert!(!needs_market(&v));
        v.mandate.status = mandate_status::WORKING;
        v.listing.as_mut().unwrap().withdrawn = true;
        assert!(!needs_market(&v));
        v.listing.as_mut().unwrap().locks_left = true;
        assert!(needs_market(&v));
        for status in [mandate_status::CANCELLED, mandate_status::CLOSED] {
            v.mandate.status = status;
            assert!(!needs_market(&v));
        }
    }

    #[test]
    fn an_unsold_listing_that_stayed_on_mainnet_is_withdrawn_directly() {
        let mut v = view(mandate(mandate_status::LISTED), Some(listing(listing_status::UNSOLD)));
        assert_eq!(decide(&v), Action::Withdraw);
        // In the rollup it has to be settled, which commits it back.
        let l = v.listing.as_mut().unwrap();
        (l.delegated, l.on_mainnet) = (true, false);
        assert_eq!(decide(&v), Action::Settle);
    }

    #[test]
    fn a_commit_that_did_not_land_is_scheduled_again_after_a_minute() {
        let mut l = listing(listing_status::SETTLED);
        (l.delegated, l.on_mainnet, l.committed_at) = (true, false, NOW - 20);
        let mut v = view(mandate(mandate_status::LISTED), Some(l));
        assert_eq!(decide(&v), Action::Wait(Wait::CommitPending { retry_in: 40 }));
        v.now = NOW + 40;
        assert_eq!(decide(&v), Action::Settle);
        // Once mainnet has the listing back, the dropped action is replayed.
        v.listing.as_mut().unwrap().on_mainnet = true;
        assert_eq!(decide(&v), Action::Withdraw);
    }

    #[test]
    fn a_cancelled_mandate_brings_its_block_home_and_stops() {
        let mut l = listing(listing_status::OPEN);
        l.opened = true;
        let mut v = view(mandate(mandate_status::CANCELLED), Some(l));
        // Well before the deadline: cancelling voids the auction at once.
        assert_eq!(decide(&v), Action::Clear);
        v.listing.as_mut().unwrap().status = listing_status::UNSOLD;
        assert_eq!(decide(&v), Action::Withdraw);
        let l = v.listing.as_mut().unwrap();
        (l.status, l.withdrawn) = (listing_status::UNSOLD, true);
        assert_eq!(decide(&v), Action::CloseBook);
        v.listing.as_mut().unwrap().book_open = false;
        assert_eq!(decide(&v), Action::Done(Done::Cancelled));
        // A cancelled mandate that never listed has nothing to bring home.
        assert_eq!(decide(&view(mandate(mandate_status::CANCELLED), None)), Action::Done(Done::Cancelled));
    }

    #[test]
    fn an_expired_mandate_neither_lists_nor_opens_nor_slices() {
        let mut v = view(mandate(mandate_status::OPEN), None);
        v.now = v.mandate.expiry;
        assert_eq!(decide(&v), Action::Done(Done::Expired));
        v.mandate.status = mandate_status::WORKING;
        assert_eq!(decide(&v), Action::Done(Done::Expired));
        // A listing caught by the expiry is cleared (as unsold), not opened.
        v.mandate.status = mandate_status::LISTED;
        let mut l = listing(listing_status::OPEN);
        l.deadline = v.now + 300;
        l.reveal_until = l.deadline;
        v.listing = Some(l);
        assert_eq!(decide(&v), Action::Clear);
    }

    #[test]
    fn the_remainder_is_worked_in_slices_by_the_rules() {
        let mut m = mandate(mandate_status::WORKING);
        m.qty_sold = 400 * TOKEN;
        let mut done = listing(listing_status::SETTLED);
        (done.withdrawn, done.book_open) = (true, false);
        let mut v = view(m, Some(done));
        assert_eq!(decide(&v), Action::Slice { qty: 30 * TOKEN });
        v.mandate.last_slice_at = NOW - 10;
        assert_eq!(decide(&v), Action::Wait(Wait::NoSlice(Skip::TooSoon { wait_s: 50 })));
        v.mandate.last_slice_at = 0;
        v.market.as_mut().unwrap().net_buy_qty = 0;
        assert_eq!(decide(&v), Action::Wait(Wait::NoSlice(Skip::NoBuyFlow)));
        v.market = None;
        assert_eq!(decide(&v), Action::Wait(Wait::NoMarketData));
    }

    #[test]
    fn an_auction_that_sold_nothing_is_run_again_then_slices_take_over() {
        let mut m = mandate(mandate_status::WORKING);
        m.listings = 1;
        let mut done = listing(listing_status::SETTLED);
        (done.withdrawn, done.book_open, done.sold) = (true, false, false);
        let mut v = view(m, Some(done));
        assert_eq!(decide(&v), Action::List { block_qty: 1_000 * TOKEN });
        // Not while the last one is still winding down.
        v.listing.as_mut().unwrap().book_open = true;
        assert_eq!(decide(&v), Action::CloseBook);
        v.listing.as_mut().unwrap().book_open = false;
        // At most three auctions, then slices.
        v.mandate.listings = rules::MAX_LISTINGS;
        assert_eq!(decide(&v), Action::Slice { qty: 30 * TOKEN });
        // Not when no auction fits before the expiry.
        v.mandate.listings = 1;
        v.mandate.expiry = NOW + 300;
        assert!(matches!(decide(&v), Action::Slice { .. } | Action::Wait(_)));
        assert_ne!(decide(&v), Action::List { block_qty: 1_000 * TOKEN });
        // An auction that sold something leaves the rest to slices.
        v.mandate.expiry = NOW + 86_400;
        v.listing.as_mut().unwrap().sold = true;
        assert_eq!(decide(&v), Action::Slice { qty: 30 * TOKEN });
        // Relisting needs market data, like every listing.
        v.listing.as_mut().unwrap().sold = false;
        v.market = None;
        assert_eq!(decide(&v), Action::Wait(Wait::NoMarketData));
    }

    #[test]
    fn a_mandate_that_sold_everything_or_was_closed_is_done() {
        let mut m = mandate(mandate_status::WORKING);
        m.qty_sold = m.qty_total;
        assert_eq!(decide(&view(m, None)), Action::Done(Done::Sold));
        assert_eq!(decide(&view(mandate(mandate_status::CLOSED), None)), Action::Done(Done::Closed));
    }

    #[test]
    fn a_wait_says_why_in_words_with_the_figures_the_rule_used() {
        assert_eq!(Wait::AuctionRunning { until: 99 }.describe(), "the auction takes bids and reveals until unix time 99");
        assert_eq!(
            Wait::NoSlice(Skip::TooSoon { wait_s: 5 }).describe(),
            "the owner's gap between slices has 5 seconds to run"
        );
        assert_eq!(
            Wait::NoSlice(Skip::ImpactTooHigh { bps: 60 }).describe(),
            "the slice would move the price 60 bps, over the limit of 50 bps"
        );
        assert!(Wait::NoSlice(Skip::QuoteBelowMinimum { out: 7 }).describe().contains("7 USDC atoms"));
        assert!(Wait::CommitPending { retry_in: 40 }.describe().contains("40 seconds"));
        for quiet in [Wait::NoMarketData, Wait::NoSlice(Skip::NoBuyFlow), Wait::NoSlice(Skip::NothingLeft), Wait::NoSlice(Skip::Expired), Wait::NoSlice(Skip::NotWorking)] {
            assert!(!quiet.describe().is_empty());
        }
        // What the hosted agent's limits say, in the words the plan fixed.
        assert_eq!(Wait::NoMarket.describe(), "no market is configured for this token");
        let small = Wait::BelowMinimumSize { usdc: 47_500, minimum: 50_000 }.describe();
        assert!(small.contains("below the hosted agent's minimum size") && small.contains("47500") && small.contains("50000"), "{small}");
        assert!(Wait::ListingCap { live: 6, cap: 6 }.describe().contains("6 listings out"));
        assert!(Wait::DailyListingCap { made: 20, cap: 20 }.describe().contains("after 00:00 UTC"));
        assert!(Wait::SolReserve { lamports: 1, reserve: 2 }.describe().contains("only for winding down"));
        assert!(Wait::RefundUnpaid { unpaid: 1 }.describe().contains("the book stays open"));
    }

    #[test]
    fn a_decision_serialises_with_its_reason() {
        let json = serde_json::to_string(&Action::Wait(Wait::NoSlice(Skip::ImpactTooHigh { bps: 60 }))).unwrap();
        assert!(json.contains("impact_too_high") && json.contains("60"), "{json}");
        let json = serde_json::to_string(&Action::Slice { qty: 5 }).unwrap();
        assert_eq!(json, r#"{"action":"slice","qty":5}"#);
    }

    #[test]
    fn a_cranked_auction_is_left_to_its_crank_for_a_while() {
        let mut l = listing(listing_status::OPEN);
        l.opened = true;
        l.cranked = true;
        let mut v = view(mandate(mandate_status::LISTED), Some(l));
        v.now = l.deadline + 1;
        assert_eq!(decide(&v), Action::Wait(Wait::AuctionRunning { until: l.deadline + CRANK_GRACE }));
        v.now = l.deadline + CRANK_GRACE;
        assert_eq!(decide(&v), Action::Clear, "no crank came: the agent clears");
        // Without a crank, at the deadline.
        l.cranked = false;
        let mut v = view(mandate(mandate_status::LISTED), Some(l));
        v.now = l.deadline;
        assert_eq!(decide(&v), Action::Clear);
    }
}
