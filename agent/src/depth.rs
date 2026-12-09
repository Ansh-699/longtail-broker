//! What the market would pay: the token's pools seen as one
//! constant-product pool, and how much buying there has been.
//!
//! Both come from CoinGecko's onchain endpoints (through the Worker's
//! proxy): the token's pools with their composition, and each pool's recent
//! trades. Nothing here is stored: the result goes to the reference board
//! in the rollup, which is overwritten on every post.

use broker::state::{PX_SCALE, REF_CAPS};
use feed_kit::client::{unix_from_rfc3339, Pool as CgPool};
use serde::Serialize;
use serde_json::Value;

use crate::rules::{self, FLOW_WINDOW_S};

/// Pools taken into the estimate: the deepest five.
pub const MAX_POOLS: usize = 5;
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

/// A pool's fee in bps, from `pool_fee_percentage` when the API sends it.
fn fee_bps(pool: &CgPool) -> u16 {
    let value = &pool.attributes["pool_fee_percentage"];
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|percent: &f64| percent.is_finite() && (0.0..100.0).contains(percent))
        .map_or(DEFAULT_FEE_BPS, |percent| (percent * 100.0).round() as u16)
}

/// The token's side of a pool, in whole tokens, the dollars on the other
/// side, and the pool's own price for the token.
fn sides(pool: &CgPool, mint: &str) -> Option<(f64, f64, f64)> {
    let (token_usd, other_usd, price) = if pool.base_token.as_deref() == Some(mint) {
        (pool.base_liquidity_usd?, pool.quote_liquidity_usd?, pool.base_price_usd?)
    } else if pool.quote_token.as_deref() == Some(mint) {
        (pool.quote_liquidity_usd?, pool.base_liquidity_usd?, pool.quote_price_usd?)
    } else {
        return None;
    };
    (token_usd > 0.0 && other_usd > 0.0 && price > 0.0).then(|| (token_usd / price, other_usd, price))
}

/// The pools of `mint` as one constant-product pool. The other side of
/// every pool is counted in dollars, as if it were USDC. `None` when no
/// pool has both sides.
///
/// Summing reserves is exact for constant-product pools at one price. For
/// concentrated liquidity it understates depth near the price, so the dump
/// estimate built on it is low: the report says so.
pub fn measure(pools: &[CgPool], mint: &str, decimals: u32) -> Option<Measurement> {
    let mut usable: Vec<(f64, f64, f64, u16)> = pools
        .iter()
        .filter_map(|pool| sides(pool, mint).map(|(t, o, p)| (t, o, p, fee_bps(pool))))
        .collect();
    usable.sort_by(|a, b| b.1.total_cmp(&a.1));
    usable.truncate(MAX_POOLS);
    let tokens: f64 = usable.iter().map(|p| p.0).sum();
    let dollars: f64 = usable.iter().map(|p| p.1).sum();
    let r_token = atoms(tokens, 10f64.powi(decimals as i32))?;
    let r_usdc = atoms(dollars, USDC_ATOMS)?;
    let mid_px = u64::try_from(u128::from(r_usdc) * u128::from(PX_SCALE) / u128::from(r_token)).ok()?;
    // A dollar price as USDC atoms per PX_SCALE token atoms.
    let px = |price: f64| price * USDC_ATOMS * PX_SCALE as f64 / 10f64.powi(decimals as i32);
    let confidence = usable
        .iter()
        .map(|p| (px(p.2) - mid_px as f64).abs())
        .fold(0.0, f64::max)
        .ceil() as u64;
    let fee = usable.iter().map(|p| f64::from(p.3) * p.1).sum::<f64>() / dollars;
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

/// Buys less sells of `mint` in one pool's trade list over the last
/// [`FLOW_WINDOW_S`] seconds, in token atoms; zero when sells were larger.
/// `trades` is the body of `/onchain/networks/{network}/pools/{pool}/trades`.
pub fn net_buy_qty(trades: &Value, mint: &str, decimals: u32, now: i64) -> u64 {
    let amount = |value: &Value| -> f64 {
        value
            .as_f64()
            .or_else(|| value.as_str()?.parse().ok())
            .filter(|n: &f64| n.is_finite() && *n > 0.0)
            .unwrap_or(0.0)
    };
    let mut net = 0.0;
    for trade in trades["data"].as_array().into_iter().flatten() {
        let a = &trade["attributes"];
        let Some(at) = a["block_timestamp"].as_str().and_then(unix_from_rfc3339) else {
            continue;
        };
        let at = at as i64;
        if at > now || at <= now - FLOW_WINDOW_S {
            continue;
        }
        if a["to_token_address"].as_str() == Some(mint) {
            net += amount(&a["to_token_amount"]);
        } else if a["from_token_address"].as_str() == Some(mint) {
            net -= amount(&a["from_token_amount"]);
        }
    }
    atoms(net, 10f64.powi(decimals as i32)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        assert_eq!(m.pool.r_token, 15_000 * TOKEN);
        assert_eq!(m.pool.r_usdc, 15_100 * USD);
        // 15,100 / 15,000 = 1.006666...
        assert_eq!(m.mid_px, 1_006_666);
        // The second pool says 1.02: 13,334 away, rounded up.
        assert_eq!(m.confidence, 13_334);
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
        assert_eq!(m.mid_px, 1_100_000);
        assert!(m.confidence > m.mid_px * 5 / 100);
        assert!(!m.postable());
    }

    /// Hand-written from the documented shape of the trades endpoint: no
    /// key exists to record a real response.
    fn trades(now: i64) -> Value {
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

    #[test]
    fn net_buying_is_buys_less_sells_over_five_minutes() {
        let now = 1_796_774_400 + 3_600;
        // 100.5 + 200 + 1 bought, 50.25 sold.
        assert_eq!(net_buy_qty(&trades(now), MINT, 9, now), 251_250_000_000);
        // More sold than bought is no buying, not negative buying.
        let selling = json!({"data": [{"attributes": {
            "block_timestamp": "2026-12-09T00:59:50Z", "from_token_address": MINT, "from_token_amount": "10",
            "to_token_address": USDC, "to_token_amount": "9"}}]});
        assert_eq!(net_buy_qty(&selling, MINT, 9, now), 0);
        // Trades from the future, another token, or no list at all.
        assert_eq!(net_buy_qty(&trades(now), MINT, 9, now - 400), 0);
        assert_eq!(net_buy_qty(&trades(now), "Other", 9, now), 0);
        assert_eq!(net_buy_qty(&json!({"errors": "nope"}), MINT, 9, now), 0);
    }
}
