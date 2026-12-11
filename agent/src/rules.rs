//! Every number the agent chooses, as pure functions. The language model
//! has no say here: it can suggest an auction length, and [`choose_preset`]
//! decides whether to take the suggestion.
//!
//! The program enforces the owner's limits whatever these functions return;
//! they exist so the agent does not send what the program would refuse, and
//! does not sell into a market that would not take it.

use broker::{
    auction::{cost, min_bid_qty},
    reference::dump_px,
    slice::meets_min,
    state::{mandate_status, MAX_AUCTION_SECONDS, PX_SCALE},
};
use serde::Serialize;

/// A slice is at most this share of the net buying of the last
/// [`FLOW_WINDOW_S`] seconds: 10%.
pub const SLICE_FLOW_BPS: u64 = 1_000;
pub const FLOW_WINDOW_S: i64 = 300;
/// A slice fires only when selling it would move a constant-product pool by
/// at most this much: 50 bps.
pub const MAX_IMPACT_BPS: u64 = 50;
/// The house bids the dump price plus this: 50 bps.
pub const HOUSE_PREMIUM_BPS: u64 = 50;
/// Auction lengths the model may pick from, in minutes.
pub const PRESETS: [i64; 3] = [5, 15, 60];
/// Taken when the model's pick is not usable.
pub const DEFAULT_PRESET: i64 = 15;
/// Auctions per mandate: the first, and up to two more after one that sold
/// nothing. Then the remainder is left to slices.
pub const MAX_LISTINGS: u32 = 3;

/// The pools of a token seen as one constant-product pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Pool {
    /// Token atoms.
    pub r_token: u64,
    /// USDC atoms.
    pub r_usdc: u64,
    pub fee_bps: u16,
}

impl Pool {
    /// What dumping `qty` at once would fetch per `PX_SCALE` atoms.
    pub fn dump_px(&self, qty: u64) -> Option<u64> {
        dump_px(qty, self.r_token, self.r_usdc, self.fee_bps)
    }
}

/// How far selling `qty` moves the price a constant-product pool pays, in
/// bps of the price before, fee aside: `qty / (r_token + qty)`. Rounded up,
/// so rounding never lets a slice through. 10,000 for an empty pool.
pub fn impact_bps(qty: u64, r_token: u64) -> u64 {
    if r_token == 0 {
        return 10_000;
    }
    let (qty, r_token) = (u128::from(qty), u128::from(r_token));
    (qty * 10_000).div_ceil(r_token + qty) as u64
}

/// `min(max_slice_qty, 10% of net buying, what is left)`.
pub fn slice_size(max_slice_qty: u64, remaining: u64, net_buy_qty: u64) -> u64 {
    let flow = (u128::from(net_buy_qty) * u128::from(SLICE_FLOW_BPS) / 10_000) as u64;
    max_slice_qty.min(flow).min(remaining)
}

/// Why no slice goes out now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum Skip {
    /// The mandate is not in the working status.
    NotWorking,
    Expired,
    NothingLeft,
    /// The owner's gap between slices has `wait_s` seconds to run.
    TooSoon { wait_s: i64 },
    /// Nobody is buying on balance, so there is nothing to sell into.
    NoBuyFlow,
    ImpactTooHigh { bps: u64 },
    /// The route would pay less than the owner's minimum price.
    QuoteBelowMinimum { out: u64 },
}

/// What the slice rules read.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct SliceInputs {
    pub status: u8,
    pub now: i64,
    pub expiry: i64,
    pub last_slice_at: i64,
    pub min_gap: u32,
    pub max_slice_qty: u64,
    pub remaining: u64,
    /// Buys less sells of the token over the last [`FLOW_WINDOW_S`] seconds,
    /// in token atoms; zero when sells were larger.
    pub net_buy_qty: u64,
    pub pool: Pool,
}

/// The slice to ask a quote for, or why there is none. Mirrors the
/// program's own checks first, so the agent never pays a fee for a refusal.
pub fn plan_slice(i: &SliceInputs) -> Result<u64, Skip> {
    if i.status != mandate_status::WORKING {
        return Err(Skip::NotWorking);
    }
    if i.now >= i.expiry {
        return Err(Skip::Expired);
    }
    if i.remaining == 0 || i.max_slice_qty == 0 {
        return Err(Skip::NothingLeft);
    }
    let since = i.now.saturating_sub(i.last_slice_at);
    if since < i64::from(i.min_gap) {
        return Err(Skip::TooSoon {
            wait_s: i64::from(i.min_gap) - since,
        });
    }
    let qty = slice_size(i.max_slice_qty, i.remaining, i.net_buy_qty);
    if qty == 0 {
        return Err(Skip::NoBuyFlow);
    }
    let bps = impact_bps(qty, i.pool.r_token);
    if bps > MAX_IMPACT_BPS {
        return Err(Skip::ImpactTooHigh { bps });
    }
    Ok(qty)
}

/// The route's quote must clear the owner's minimum, by the program's own
/// comparison.
pub fn check_quote(qty: u64, quote_out: u64, min_px: u64) -> Result<(), Skip> {
    if meets_min(qty, quote_out, min_px) {
        Ok(())
    } else {
        Err(Skip::QuoteBelowMinimum { out: quote_out })
    }
}

/// True when an auction of `minutes` listed at `now` can clear before the
/// mandate expires and inside the program's longest auction.
pub fn preset_fits(minutes: i64, now: i64, expiry: i64, reveal_secs: u32) -> bool {
    if !PRESETS.contains(&minutes) {
        return false;
    }
    let length = minutes * 60 + i64::from(reveal_secs);
    length <= MAX_AUCTION_SECONDS && now.saturating_add(length) < expiry
}

/// The auction length to list with: the model's pick when it is one of the
/// presets and fits, else the default, else the shortest. `None` when even
/// the shortest cannot clear before the mandate expires.
pub fn choose_preset(pick: Option<i64>, now: i64, expiry: i64, reveal_secs: u32) -> Option<i64> {
    pick.into_iter()
        .chain([DEFAULT_PRESET, PRESETS[0]])
        .find(|&minutes| preset_fits(minutes, now, expiry, reveal_secs))
}

/// A bid: the price, the quantity and the USDC it locks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Bid {
    pub px: u64,
    pub qty: u64,
    pub locked: u64,
}

/// As much of `want` at `px` as `usdc` pays for, or nothing when that is
/// under the listing's minimum quantity or the price is under its minimum.
fn bid_at(px: u64, want: u64, usdc: u64, listing_min_px: u64, block_qty: u64) -> Option<Bid> {
    if px == 0 || px < listing_min_px {
        return None;
    }
    // floor(usdc * PX_SCALE / px) atoms cost at most `usdc`, rounded up.
    let affordable = u128::from(usdc) * u128::from(PX_SCALE) / u128::from(px);
    let qty = want.min(block_qty).min(u64::try_from(affordable).unwrap_or(u64::MAX));
    if qty < min_bid_qty(block_qty) {
        return None;
    }
    Some(Bid {
        px,
        qty,
        locked: cost(qty, px)?,
    })
}

/// What every bid on a private listing locks: the whole block at the
/// reference price, or the owner's minimum if that is higher. The private
/// rollup shows token balances, so each bid locks the same and the escrow
/// tells only how many bids there are. A bid may cost no more than this:
/// the whole block above the market price, or a part of it at any price.
pub fn bid_lock(block_qty: u64, mid_px: u64, min_px: u64) -> Option<u64> {
    cost(block_qty, mid_px.max(min_px))
}

/// What a bidder holding `usdc` may spend on a listing whose bids lock
/// `bid_lock`: the whole lock, which it must hold, or with no lock (0)
/// everything it holds. `None`: it cannot bid.
pub fn budget(usdc: u64, bid_lock: u64) -> Option<u64> {
    match bid_lock {
        0 => Some(usdc),
        lock if usdc >= lock => Some(lock),
        _ => None,
    }
}

/// The house buyer: the dump price of the whole block plus
/// [`HOUSE_PREMIUM_BPS`], for as much as its inventory room and its USDC
/// allow. It never pays more than that rule, so a listing whose minimum is
/// above it gets no house bid.
pub fn house_bid(
    block_qty: u64,
    listing_min_px: u64,
    pool: &Pool,
    inventory_room: u64,
    usdc: u64,
) -> Option<Bid> {
    let dump = u128::from(pool.dump_px(block_qty)?);
    let px = dump + (dump * u128::from(HOUSE_PREMIUM_BPS)).div_ceil(10_000);
    bid_at(u64::try_from(px).ok()?, inventory_room, usdc, listing_min_px, block_qty)
}

/// A demo buyer: `discount_bps` under the mid price, for up to `want`.
pub fn buyer_bid(
    mid_px: u64,
    discount_bps: u64,
    want: u64,
    block_qty: u64,
    listing_min_px: u64,
    usdc: u64,
) -> Option<Bid> {
    let px = u128::from(mid_px) * u128::from(10_000u64.saturating_sub(discount_bps)) / 10_000;
    bid_at(u64::try_from(px).ok()?, want, usdc, listing_min_px, block_qty)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: u64 = 1_000_000_000;
    const USD: u64 = 1_000_000;
    /// 100,000 tokens against 100,000 dollars, 0.30%.
    const POOL: Pool = Pool {
        r_token: 100_000 * TOKEN,
        r_usdc: 100_000 * USD,
        fee_bps: 30,
    };

    fn inputs() -> SliceInputs {
        SliceInputs {
            status: mandate_status::WORKING,
            now: 10_000,
            expiry: 20_000,
            last_slice_at: 9_000,
            min_gap: 60,
            max_slice_qty: 50 * TOKEN,
            remaining: 600 * TOKEN,
            net_buy_qty: 300 * TOKEN,
            pool: POOL,
        }
    }

    #[test]
    fn a_slice_is_the_smallest_of_the_cap_a_tenth_of_the_flow_and_what_is_left() {
        // 10% of 300 bought is 30, under the cap of 50.
        assert_eq!(slice_size(50 * TOKEN, 600 * TOKEN, 300 * TOKEN), 30 * TOKEN);
        // Heavy buying: the owner's cap binds.
        assert_eq!(slice_size(50 * TOKEN, 600 * TOKEN, 5_000 * TOKEN), 50 * TOKEN);
        // The tail of the mandate: what is left binds.
        assert_eq!(slice_size(50 * TOKEN, 7 * TOKEN, 5_000 * TOKEN), 7 * TOKEN);
        assert_eq!(slice_size(50 * TOKEN, 600 * TOKEN, 0), 0);
        assert_eq!(slice_size(0, 600 * TOKEN, 300 * TOKEN), 0);
        // A tenth is rounded down, and nothing overflows.
        assert_eq!(slice_size(u64::MAX, u64::MAX, 19), 1);
        assert_eq!(slice_size(u64::MAX, u64::MAX, u64::MAX), u64::MAX / 10);
    }

    #[test]
    fn impact_is_the_share_of_the_pool_the_sale_adds_rounded_up() {
        // 500 into 100,000: 500/100,500 = 49.75 bps, which rounds up to 50.
        assert_eq!(impact_bps(500 * TOKEN, POOL.r_token), 50);
        // 505 into 100,000 is 50.25 bps: over the cap once rounded.
        assert_eq!(impact_bps(505 * TOKEN, POOL.r_token), 51);
        assert_eq!(impact_bps(0, POOL.r_token), 0);
        assert_eq!(impact_bps(1, POOL.r_token), 1, "never rounded to nothing");
        assert_eq!(impact_bps(POOL.r_token, POOL.r_token), 5_000);
        assert_eq!(impact_bps(1, 0), 10_000, "an empty pool takes nothing");
        assert_eq!(impact_bps(u64::MAX, u64::MAX), 5_000);
    }

    #[test]
    fn a_slice_fires_when_every_rule_holds() {
        assert_eq!(plan_slice(&inputs()), Ok(30 * TOKEN));
    }

    #[test]
    fn a_slice_waits_for_the_mandate_the_gap_and_the_buyers() {
        let with = |change: fn(&mut SliceInputs)| {
            let mut i = inputs();
            change(&mut i);
            plan_slice(&i)
        };
        assert_eq!(with(|i| i.status = mandate_status::LISTED), Err(Skip::NotWorking));
        assert_eq!(with(|i| i.status = mandate_status::CANCELLED), Err(Skip::NotWorking));
        assert_eq!(with(|i| i.now = i.expiry), Err(Skip::Expired));
        assert_eq!(with(|i| i.remaining = 0), Err(Skip::NothingLeft));
        assert_eq!(with(|i| i.max_slice_qty = 0), Err(Skip::NothingLeft));
        // 59 seconds after the last slice, with a gap of 60: one to go.
        assert_eq!(with(|i| i.last_slice_at = i.now - 59), Err(Skip::TooSoon { wait_s: 1 }));
        assert_eq!(with(|i| i.last_slice_at = i.now - 60), Ok(30 * TOKEN));
        assert_eq!(with(|i| i.net_buy_qty = 0), Err(Skip::NoBuyFlow));
        // Under ten atoms of buying a tenth rounds to nothing.
        assert_eq!(with(|i| i.net_buy_qty = 9), Err(Skip::NoBuyFlow));
    }

    #[test]
    fn a_slice_that_would_move_the_pool_more_than_fifty_bps_is_skipped() {
        let mut i = inputs();
        // A pool of 5,000 tokens: 30 of them is 59.6 bps.
        i.pool.r_token = 5_000 * TOKEN;
        assert_eq!(plan_slice(&i), Err(Skip::ImpactTooHigh { bps: 60 }));
        // 6,000 tokens: 30/6,030 = 49.75 bps, rounded up to exactly the cap.
        i.pool.r_token = 6_000 * TOKEN;
        assert_eq!(plan_slice(&i), Ok(30 * TOKEN));
        i.pool.r_token = 0;
        assert_eq!(plan_slice(&i), Err(Skip::ImpactTooHigh { bps: 10_000 }));
    }

    #[test]
    fn the_quote_must_clear_the_minimum_price() {
        // 30 tokens at a minimum of 0.80: 24 dollars.
        let (qty, min_px) = (30 * TOKEN, 800_000);
        assert_eq!(check_quote(qty, 24 * USD, min_px), Ok(()));
        assert_eq!(
            check_quote(qty, 24 * USD - 1, min_px),
            Err(Skip::QuoteBelowMinimum { out: 24 * USD - 1 })
        );
    }

    #[test]
    fn the_model_picks_an_auction_length_only_among_the_presets_that_fit() {
        let (now, day) = (1_000_000, 86_400);
        // A usable pick is taken.
        for minutes in PRESETS {
            assert_eq!(choose_preset(Some(minutes), now, now + day, 0), Some(minutes));
        }
        // Anything else falls back to the default.
        for pick in [None, Some(0), Some(10), Some(-5), Some(61), Some(i64::MAX)] {
            assert_eq!(choose_preset(pick, now, now + day, 0), Some(DEFAULT_PRESET), "{pick:?}");
        }
        // An hour does not fit a mandate with 40 minutes left; the default does.
        assert_eq!(choose_preset(Some(60), now, now + 40 * 60, 0), Some(15));
        // With 10 minutes left only the shortest fits, and it must end
        // strictly before the expiry, reveal window included.
        assert_eq!(choose_preset(Some(60), now, now + 10 * 60, 0), Some(5));
        assert_eq!(choose_preset(Some(5), now, now + 5 * 60, 0), None);
        assert_eq!(choose_preset(Some(5), now, now + 5 * 60 + 1, 0), Some(5));
        assert_eq!(choose_preset(Some(5), now, now + 5 * 60 + 90, 90), None);
        assert_eq!(choose_preset(None, now, now, 0), None);
    }

    #[test]
    fn the_house_bids_the_dump_price_plus_fifty_bps() {
        let block = 1_000 * TOKEN;
        // Dumping 1,000 into the pool: 100,000e6 * 1,000 / 101,000 =
        // 990,099,009 gross, 987,128,711 after 0.30%, so 987,128 a token.
        assert_eq!(POOL.dump_px(block), Some(987_128));
        // Plus 50 bps, rounded up: 987,128 + 4,936.
        let bid = house_bid(block, 800_000, &POOL, u64::MAX, u64::MAX).unwrap();
        assert_eq!(bid.px, 992_064);
        assert_eq!(bid.qty, block);
        assert_eq!(bid.locked, cost(block, 992_064).unwrap());
    }

    #[test]
    fn the_house_stays_inside_its_inventory_and_its_cash() {
        let block = 1_000 * TOKEN;
        // Room for 400 tokens.
        let bid = house_bid(block, 800_000, &POOL, 400 * TOKEN, u64::MAX).unwrap();
        assert_eq!(bid.qty, 400 * TOKEN);
        // 100 dollars buys 100.8 tokens at 0.992064, and never locks more.
        let bid = house_bid(block, 800_000, &POOL, u64::MAX, 100 * USD).unwrap();
        assert!(bid.locked <= 100 * USD && bid.locked > 100 * USD - 2);
        assert!(cost(bid.qty + 1_000_000, bid.px).unwrap() > 100 * USD);
        // Under a sixteenth of the block the program would refuse the bid.
        assert_eq!(min_bid_qty(block), 62_500_000_000);
        assert!(house_bid(block, 800_000, &POOL, 62 * TOKEN, u64::MAX).is_none());
        assert!(house_bid(block, 800_000, &POOL, u64::MAX, 60 * USD).is_none());
        assert!(house_bid(block, 800_000, &POOL, 0, u64::MAX).is_none());
    }

    #[test]
    fn the_house_never_pays_above_its_rule() {
        let block = 1_000 * TOKEN;
        // The owner wants at least 1.00; the house's rule says 0.992064.
        assert!(house_bid(block, 1_000_000, &POOL, u64::MAX, u64::MAX).is_none());
        assert!(house_bid(block, 992_064, &POOL, u64::MAX, u64::MAX).is_some());
        assert!(house_bid(block, 992_065, &POOL, u64::MAX, u64::MAX).is_none());
        // No pool, no bid.
        let empty = Pool { r_token: 0, ..POOL };
        assert!(house_bid(block, 1, &empty, u64::MAX, u64::MAX).is_none());
    }

    #[test]
    fn a_demo_buyer_bids_under_the_mid_price_for_what_it_can_pay() {
        let block = 400 * TOKEN;
        // 3% under a mid of 1.00, wanting 300.
        let bid = buyer_bid(USD, 300, 300 * TOKEN, block, 800_000, 1_000 * USD).unwrap();
        assert_eq!((bid.px, bid.qty, bid.locked), (970_000, 300 * TOKEN, 291 * USD));
        // Never more than the block.
        let bid = buyer_bid(USD, 0, 900 * TOKEN, block, 800_000, 1_000 * USD).unwrap();
        assert_eq!(bid.qty, block);
        // 25% under is below the owner's minimum of 0.80.
        assert!(buyer_bid(USD, 2_500, block, block, 800_000, 1_000 * USD).is_none());
        // 20 dollars is less than a sixteenth of the block.
        assert!(buyer_bid(USD, 300, block, block, 800_000, 20 * USD).is_none());
        assert!(buyer_bid(USD, 10_001, block, block, 0, 1_000 * USD).is_none());
    }

    #[test]
    fn a_private_listing_locks_the_block_at_the_market_and_bidders_need_all_of_it() {
        let block = 1_000 * TOKEN;
        // The block at the reference price, or at the owner's minimum when that is higher.
        assert_eq!(bid_lock(block, USD, 800_000), Some(1_000 * USD));
        assert_eq!(bid_lock(block, 700_000, 800_000), Some(800 * USD));
        assert_eq!(bid_lock(u64::MAX, u64::MAX, 0), None);
        assert_eq!(budget(1_200 * USD, 1_000 * USD), Some(1_000 * USD));
        assert_eq!(budget(1_000 * USD, 1_000 * USD), Some(1_000 * USD));
        assert_eq!(budget(999 * USD, 1_000 * USD), None);
        assert_eq!(budget(999 * USD, 0), Some(999 * USD));
        // Within the lock: 1% under a mid of 1.00 buys the whole block for 990.
        let bid = buyer_bid(USD, 100, u64::MAX, block, 800_000, budget(1_200 * USD, 1_000 * USD).unwrap()).unwrap();
        assert_eq!((bid.qty, bid.locked), (block, 990 * USD));
    }
}
