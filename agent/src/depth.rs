//! What the market would pay: the token's pools seen as one
//! constant-product pool, and how much buying there has been.
//!
//! Both come from CoinGecko's onchain endpoints (through the Worker's
//! proxy): the token's pool list, the composition of its deepest pools
//! (`pools/multi` with `include_composition`: the token list has none,
//! whatever the query says), and the deepest pool's recent trades. Nothing
//! here is stored: the result goes to the reference board in the rollup,
//! which is overwritten on every post.

use broker::state::{PX_SCALE, REF_CAPS};
use feed_kit::client::{unix_from_rfc3339, Pool as CgPool, Trade};
use serde::Serialize;

use crate::rules::{self, FLOW_WINDOW_S};

/// Pools taken into the estimate: the deepest five.
pub const MAX_POOLS: usize = 5;
/// Pools whose composition is asked for: the ten with the largest reserve
/// in the token's pool list (`pools/multi` takes up to thirty a call).
pub const CANDIDATES: usize = 10;
/// Used for a pool that does not state its fee: 0.30%.
pub const DEFAULT_FEE_BPS: u16 = 30;
const USDC_ATOMS: f64 = 1_000_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Measurement {
    pub pool: rules::Pool,
    /// USDC atoms per `PX_SCALE` token atoms, implied by the reserves.
    pub mid_px: u64,
    /// How far the pools' own prices stray from `mid_px`, in the same unit.
    pub confidence: u64,
    /// Pools that went into it.
    pub pools: usize,
}

impl Measurement {
    /// The program refuses a post whose confidence is wider than its cap;
    /// pools that disagree this much are not posted at all.
    pub fn postable(&self) -> bool {
        self.mid_px > 0
            && i64::try_from(self.mid_px).is_ok()
            && u128::from(self.confidence) * 10_000
                <= u128::from(self.mid_px) * u128::from(REF_CAPS.max_confidence_bps)
    }
}

fn atoms(units: f64, scale: f64) -> Option<u64> {
    let atoms = units * scale;
    (atoms.is_finite() && atoms >= 1.0 && atoms < u64::MAX as f64).then_some(atoms as u64)
}

/// The addresses to ask `pools/multi` for, largest reserve first.
pub fn candidates(listed: &[CgPool]) -> Vec<&str> {
    let mut deepest: Vec<&CgPool> = listed.iter().filter(|p| !p.address.is_empty()).collect();
    deepest.sort_by(|a, b| b.reserve_usd.unwrap_or(0.0).total_cmp(&a.reserve_usd.unwrap_or(0.0)));
    deepest.into_iter().take(CANDIDATES).map(|p| p.address.as_str()).collect()
}

/// A pool's fee in bps, from `pool_fee_percentage` (in `pools/multi`).
fn fee_bps(pool: &CgPool) -> u16 {
    let value = &pool.attributes["pool_fee_percentage"];
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|percent: &f64| percent.is_finite() && (0.0..100.0).contains(percent))
        .map_or(DEFAULT_FEE_BPS, |percent| (percent * 100.0).round() as u16)
}

/// The dollars on the other side of a pool from `mint`, and the pool's own
/// price for the token. `None` unless the pool holds both sides.
fn sides(pool: &CgPool, mint: &str) -> Option<(f64, f64)> {
    let (token_usd, other_usd, price) = if pool.base_token.as_deref() == Some(mint) {
        (pool.base_liquidity_usd?, pool.quote_liquidity_usd?, pool.base_price_usd?)
    } else if pool.quote_token.as_deref() == Some(mint) {
        (pool.quote_liquidity_usd?, pool.base_liquidity_usd?, pool.quote_price_usd?)
    } else {
        return None;
    };
    (token_usd > 0.0 && other_usd > 0.0 && price > 0.0).then_some((other_usd, price))
}

/// The pools of `mint` as one constant-product pool at the market's price.
/// `None` when no pool holds both sides.
///
/// The price is the pools' own price for the token, weighted by the dollars
/// on their other side (counted as if they were USDC). The pool's dollar
/// side is those dollars summed, and its token side is what they buy at the
/// price. A seller is paid out of the other side, so that is the depth that
/// counts; for a balanced constant-product pool this is exactly its
/// reserves. Summing the token sides instead, as round 1 did, priced real
/// concentrated pools 40% under the market (live test, 10 Dec 2026). Their
/// composition says little about depth near the price either way: the
/// estimate is rough there, and the report says so.
pub fn measure(pools: &[CgPool], mint: &str, decimals: u32) -> Option<Measurement> {
    let mut usable: Vec<(f64, f64, u16)> = pools
        .iter()
        .filter_map(|pool| sides(pool, mint).map(|(dollars, price)| (dollars, price, fee_bps(pool))))
        .collect();
    usable.sort_by(|a, b| b.0.total_cmp(&a.0));
    usable.truncate(MAX_POOLS);
    let dollars: f64 = usable.iter().map(|p| p.0).sum();
    let price = usable.iter().map(|p| p.1 * p.0).sum::<f64>() / dollars;
    let r_usdc = atoms(dollars, USDC_ATOMS)?;
    let r_token = atoms(dollars / price, 10f64.powi(decimals as i32))?;
    let mid_px = u64::try_from(u128::from(r_usdc) * u128::from(PX_SCALE) / u128::from(r_token)).ok()?;
    // A dollar price as USDC atoms per PX_SCALE token atoms.
    let px = |price: f64| price * USDC_ATOMS * PX_SCALE as f64 / 10f64.powi(decimals as i32);
    let confidence = usable
        .iter()
        .map(|p| (px(p.1) - mid_px as f64).abs())
        .fold(0.0, f64::max)
        .ceil() as u64;
    let fee = usable.iter().map(|p| f64::from(p.2) * p.0).sum::<f64>() / dollars;
    Some(Measurement {
        pool: rules::Pool {
            r_token,
            r_usdc,
            fee_bps: fee as u16,
        },
        mid_px,
        confidence,
        pools: usable.len(),
    })
}

/// Buys less sells of `mint` in one pool's trades over the last
/// [`FLOW_WINDOW_S`] seconds, in token atoms; zero when sells were larger.
/// `trades` is what feed-kit's `onchain_pool_trades` returns.
pub fn net_buy_qty(trades: &[Trade], mint: &str, decimals: u32, now: i64) -> u64 {
    let amount = |value: Option<f64>| value.filter(|n| n.is_finite() && *n > 0.0).unwrap_or(0.0);
    let mut net = 0.0;
    for trade in trades {
        let Some(at) = trade.block_timestamp.as_deref().and_then(unix_from_rfc3339) else {
            continue;
        };
        let at = at as i64;
        if at > now || at <= now - FLOW_WINDOW_S {
            continue;
        }
        if trade.to_token.as_deref() == Some(mint) {
            net += amount(trade.to_amount);
        } else if trade.from_token.as_deref() == Some(mint) {
            net -= amount(trade.from_amount);
        }
    }
    atoms(net, 10f64.powi(decimals as i32)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const MINT: &str = "ThinToken1111111111111111111111111111111111";
    const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
    const TOKEN: u64 = 1_000_000_000;
    const USD: u64 = 1_000_000;

    /// A pool with `tokens` at `price` against `dollars`.
    fn pool(base: &str, quote: &str, tokens: f64, price: f64, dollars: f64) -> CgPool {
        CgPool {
            address: "pool".into(),
            name: None,
            dex: None,
            base_token: Some(base.into()),
            quote_token: Some(quote.into()),
            created_at: None,
            base_price_usd: Some(price),
            quote_price_usd: Some(1.0),
            reserve_usd: Some(tokens * price + dollars),
            base_liquidity_usd: Some(tokens * price),
            quote_liquidity_usd: Some(dollars),
            fdv_usd: None,
            market_cap_usd: None,
            volume_usd_h24: None,
            attributes: json!({}),
        }
    }

    #[test]
    fn composition_is_asked_for_the_ten_largest_reserves() {
        let mut listed: Vec<CgPool> = (1..=12).map(|i| pool(MINT, USDC, f64::from(i), 1.0, f64::from(i))).collect();
        for (i, p) in listed.iter_mut().enumerate() {
            p.address = format!("pool-{i}");
        }
        listed[3].reserve_usd = Some(1e9);
        listed[5].address = String::new();
        listed[5].reserve_usd = Some(2e9);
        listed[7].reserve_usd = None;
        let picked = candidates(&listed);
        assert_eq!(picked.len(), CANDIDATES);
        assert_eq!(picked[0], "pool-3", "largest reserve first");
        assert!(!picked.contains(&""), "a pool without an address is never asked for");
        assert!(!picked.contains(&"pool-7"), "nor one without a reserve, while others have one");
        assert!(candidates(&[]).is_empty());
    }

    #[test]
    fn one_balanced_pool_is_measured_as_itself() {
        let m = measure(&[pool(MINT, USDC, 10_000.0, 1.0, 10_000.0)], MINT, 9).unwrap();
        assert_eq!(m.pool, rules::Pool { r_token: 10_000 * TOKEN, r_usdc: 10_000 * USD, fee_bps: 30 });
        assert_eq!((m.mid_px, m.confidence, m.pools), (1_000_000, 0, 1));
        assert!(m.postable());
        // The same reserves the program's tests use give the same dump price.
        assert_eq!(m.pool.dump_px(400 * TOKEN), Some(958_653));
    }

    #[test]
    fn several_pools_add_up_and_their_disagreement_is_the_confidence() {
        let mut second = pool(MINT, USDC, 5_000.0, 1.02, 5_100.0);
        second.attributes = json!({"pool_fee_percentage": "1"});
        let m = measure(&[pool(MINT, USDC, 10_000.0, 1.0, 10_000.0), second], MINT, 9).unwrap();
        assert_eq!(m.pool.r_usdc, 15_100 * USD);
        // (1.00 * 10,000 + 1.02 * 5,100) / 15,100 = 1.0067549...
        assert!((1_006_754..=1_006_755).contains(&m.mid_px), "{}", m.mid_px);
        // 15,100 dollars at that price: 14,998.68 tokens.
        assert!(m.pool.r_token.abs_diff(14_998_684_383_000) < 1_000_000, "{}", m.pool.r_token);
        // The second pool says 1.02: about 13,245 away, rounded up.
        assert!((13_245..=13_246).contains(&m.confidence), "{}", m.confidence);
        // (30 * 10,000 + 100 * 5,100) / 15,100 = 53.6 bps, rounded down.
        assert_eq!(m.pool.fee_bps, 53);
        assert!(m.postable());
    }

    #[test]
    fn the_token_may_be_the_quote_side() {
        // SOL/TOKEN: the token is the quote, priced at 0.5.
        let mut p = pool("So11111111111111111111111111111111111111112", MINT, 100.0, 150.0, 15_000.0);
        p.quote_price_usd = Some(0.5);
        let m = measure(&[p], MINT, 6).unwrap();
        // 15,000 dollars of the token at 0.5 is 30,000 tokens, against 15,000 dollars of SOL.
        assert_eq!(m.pool.r_token, 30_000 * 1_000_000);
        assert_eq!(m.pool.r_usdc, 15_000 * USD);
        // 0.5 dollars for a 6-decimal token: 500,000 atoms per 1e6, so 5e8 per 1e9.
        assert_eq!(m.mid_px, 500_000_000);
    }

    #[test]
    fn only_the_five_deepest_pools_count_and_empty_ones_never() {
        let mut pools: Vec<CgPool> = (1..=7).map(|i| pool(MINT, USDC, 1_000.0 * f64::from(i), 1.0, 1_000.0 * f64::from(i))).collect();
        // Not this token, one-sided, and without composition.
        pools.push(pool("Other", USDC, 1e9, 1.0, 1e9));
        pools.push(pool(MINT, USDC, 0.0, 1.0, 1e9));
        let mut bare = pool(MINT, USDC, 1e9, 1.0, 1e9);
        bare.base_liquidity_usd = None;
        pools.push(bare);
        let m = measure(&pools, MINT, 9).unwrap();
        assert_eq!(m.pools, 5);
        // 3 + 4 + 5 + 6 + 7 thousand.
        assert_eq!(m.pool.r_usdc, 25_000 * USD);
        assert!(measure(&[], MINT, 9).is_none());
        assert!(measure(&[pool("Other", USDC, 1.0, 1.0, 1.0)], MINT, 9).is_none());
    }

    #[test]
    fn pools_that_disagree_by_more_than_the_program_allows_are_not_posted() {
        // 1.00 and 1.30: the reserves imply 1.10, and each pool is about 9% and 18% away.
        let m = measure(&[pool(MINT, USDC, 10_000.0, 1.0, 10_000.0), pool(MINT, USDC, 5_000.0, 1.3, 6_500.0)], MINT, 9).unwrap();
        // (10,000 + 1.3 * 6,500) / 16,500 = 1.1181818...
        assert!((1_118_181..=1_118_182).contains(&m.mid_px), "{}", m.mid_px);
        assert!(m.confidence > m.mid_px * 5 / 100);
        assert!(!m.postable());
    }

    #[test]
    fn an_unbalanced_pool_is_priced_at_its_own_price_with_its_dollars_as_depth() {
        // A concentrated pool at 1.00 holding 8,000 dollars of the token and
        // 2,000 of USDC. Summing the token side would price it at 0.25.
        let mut lopsided = pool(MINT, USDC, 8_000.0, 1.0, 2_000.0);
        lopsided.base_liquidity_usd = Some(8_000.0);
        let m = measure(&[lopsided], MINT, 9).unwrap();
        assert_eq!((m.mid_px, m.confidence), (1_000_000, 0));
        assert_eq!(m.pool, rules::Pool { r_token: 2_000 * TOKEN, r_usdc: 2_000 * USD, fee_bps: 30 });
        assert!(m.postable());
        // And the other way round: the dollars are the depth, whatever the token side holds.
        let heavy = pool(MINT, USDC, 500.0, 1.0, 9_500.0);
        assert_eq!(measure(&[heavy], MINT, 9).unwrap().pool.r_usdc, 9_500 * USD);
    }

    /// The shape of `.../pools/{pool}/trades` (field names confirmed by
    /// feed-kit's live test on 10 Dec 2026); every value is invented.
    fn trades_json(now: i64) -> Value {
        let at = |seconds_ago: i64| {
            let t = now - seconds_ago;
            // 2026-12-09T00:00:00Z is 1796774400.
            let s = t - 1_796_774_400;
            format!("2026-12-09T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
        };
        let trade = |ago: i64, from: &str, from_amount: &str, to: &str, to_amount: &str| {
            json!({"type": "trade", "attributes": {
                "block_timestamp": at(ago), "kind": if to == MINT { "buy" } else { "sell" },
                "from_token_address": from, "from_token_amount": from_amount,
                "to_token_address": to, "to_token_amount": to_amount, "volume_in_usd": "1"}})
        };
        json!({"data": [
            trade(10, USDC, "120.0", MINT, "100.5"),
            trade(60, USDC, "250", MINT, "200"),
            trade(120, MINT, "50.25", USDC, "49"),
            // Exactly five minutes old: outside the window.
            trade(300, USDC, "9999", MINT, "9999"),
            trade(299, USDC, "1", MINT, "1"),
            {"type": "trade", "attributes": {"block_timestamp": "not a time", "to_token_address": MINT, "to_token_amount": "777"}},
            {"type": "trade", "attributes": {"block_timestamp": at(5), "to_token_address": MINT, "to_token_amount": "-3"}},
        ]})
    }

    fn trades(now: i64) -> Vec<Trade> {
        Trade::list_from_json(&trades_json(now)).unwrap()
    }

    #[test]
    fn net_buying_is_buys_less_sells_over_five_minutes() {
        let now = 1_796_774_400 + 3_600;
        // 100.5 + 200 + 1 bought, 50.25 sold.
        assert_eq!(net_buy_qty(&trades(now), MINT, 9, now), 251_250_000_000);
        // More sold than bought is no buying, not negative buying.
        let selling = json!({"data": [{"id": "t", "type": "trade", "attributes": {
            "block_timestamp": "2026-12-09T00:59:50Z", "from_token_address": MINT, "from_token_amount": "10",
            "to_token_address": USDC, "to_token_amount": "9"}}]});
        assert_eq!(net_buy_qty(&Trade::list_from_json(&selling).unwrap(), MINT, 9, now), 0);
        // Trades from the future, another token, or no list at all.
        assert_eq!(net_buy_qty(&trades(now), MINT, 9, now - 400), 0);
        assert_eq!(net_buy_qty(&trades(now), "Other", 9, now), 0);
        assert_eq!(net_buy_qty(&[], MINT, 9, now), 0);
    }
}
