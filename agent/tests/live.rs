//! Broker's CoinGecko reads against the real API. Ignored by default: they
//! need `COINGECKO_API_KEY` (and `COINGECKO_PLAN=pro` for a paid key) and
//! spend five calls. Nothing is recorded, and a failure names fields, never
//! values.
//!
//! ```sh
//! cargo test --test live -- --ignored
//! ```
//!
//! What they found on 10 Dec 2026: a token's pool list
//! (`tokens/{mint}/pools`) carries no composition even with
//! `include_composition=true`, and no fee. Round 1 measured from that list
//! alone, so on real data it would never have measured a token. The agent
//! now asks `pools/multi` for the composition of the deepest candidates.
//! There `pool_fee_percentage` is present but null for venues that state no
//! fee, which the agent counts as 0.30%. And summing the pools' token sides
//! priced BONK at 0.60 of its market price with a 70% spread between pools,
//! which `post_ref` refuses: the measurement now prices the token at the
//! pools' own price and takes the depth from their dollar side.

use std::sync::Arc;

use broker_agent::depth;
use feed_kit::{budget::Budget, client::Client, now_s, plan::Plan};
use serde_json::Value;

const NETWORK: &str = "solana";
/// BONK: pools on several venues, 5 decimals.
const MINT: &str = "DezXAZ8z7PnrnRJjz3wXBoRgixCa6xjnB7YaB1pPB263";
const DECIMALS: u32 = 5;

fn client() -> Client {
    let plan = Plan::from_env().expect("COINGECKO_API_KEY");
    let budget = Arc::new(Budget::from_env(plan.kind).expect("budget"));
    Client::new(plan, budget).expect("client")
}

fn keys(value: &Value) -> Vec<String> {
    value.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default()
}

#[tokio::test]
#[ignore = "needs COINGECKO_API_KEY; spends live calls"]
async fn the_pool_list_has_no_composition_and_pools_multi_has_what_measure_reads() {
    let client = client();
    let listed = client
        .onchain_token_pools(NETWORK, MINT, 1, &[("include_composition", "true")])
        .await
        .expect("the pool list");
    assert!(listed.len() >= 5, "{} pools", listed.len());
    assert!(
        listed.iter().all(|p| p.base_liquidity_usd.is_none() && p.quote_liquidity_usd.is_none()),
        "the pool list now carries composition: measuring could go back to one call"
    );
    assert!(listed.iter().all(|p| p.attributes["pool_fee_percentage"].is_null()));

    let addresses = depth::candidates(&listed);
    assert_eq!(addresses.len(), depth::CANDIDATES.min(listed.len()));
    let pools = client
        .onchain_pools_multi(NETWORK, &addresses, &[("include_composition", "true")])
        .await
        .expect("pools multi");
    assert_eq!(pools.len(), addresses.len());
    for pool in &pools {
        for (name, present) in [
            ("relationships.base_token", pool.base_token.is_some()),
            ("relationships.quote_token", pool.quote_token.is_some()),
            ("relationships.dex", pool.dex.is_some()),
            ("base_token_liquidity_usd", pool.base_liquidity_usd.is_some()),
            ("quote_token_liquidity_usd", pool.quote_liquidity_usd.is_some()),
            ("base_token_price_usd", pool.base_price_usd.is_some()),
            ("quote_token_price_usd", pool.quote_price_usd.is_some()),
            ("reserve_in_usd", pool.reserve_usd.is_some()),
        ] {
            assert!(present, "pools/multi: {name} missing; it has {:?}", keys(&pool.attributes));
        }
        // Present on every pool; null where the venue states no fee, which
        // `measure` then counts as 0.30%.
        assert!(pool.attributes.get("pool_fee_percentage").is_some(), "pool_fee_percentage missing");
        let fee = &pool.attributes["pool_fee_percentage"];
        if !fee.is_null() {
            let percent = fee.as_f64().or_else(|| fee.as_str()?.parse().ok());
            assert!(percent.is_some_and(|p| (0.0..100.0).contains(&p)), "pool_fee_percentage is not a percentage");
        }
    }
    let stated = pools.iter().filter(|p| !p.attributes["pool_fee_percentage"].is_null()).count();
    eprintln!("{stated} of {} pools state their fee", pools.len());
    let m = depth::measure(&pools, MINT, DECIMALS).expect("the pools measure");
    assert!(m.pools >= 1 && m.pool.r_token > 0 && m.pool.r_usdc > 0 && m.mid_px > 0);
    assert!(m.pool.fee_bps < 10_000);
    // Derived figures only: whether the reference could be posted, and how
    // far the reserves' price sits from the deepest pool's own.
    let deepest = pools.iter().find(|p| p.base_token.as_deref() == Some(MINT)).expect("a pool with the token as base");
    let own = deepest.base_price_usd.unwrap() * 1e6 * 1e9 / 10f64.powi(DECIMALS as i32);
    eprintln!(
        "measured {} pools; postable: {}; measured price / deepest pool's price: {:.3}; spread / mid: {:.4}",
        m.pools,
        m.postable(),
        m.mid_px as f64 / own,
        m.confidence as f64 / m.mid_px as f64
    );
    // The reference the program would be sent: within its 5% confidence cap
    // and near the market. Round 1's sum of token sides failed both (0.60
    // of the pool's price, 70% spread) and could never have been posted.
    assert!(m.postable(), "the measurement would be refused by post_ref");
    assert!((m.mid_px as f64 / own - 1.0).abs() < 0.05, "the measured price is off the pools' own");
}

#[tokio::test]
#[ignore = "needs COINGECKO_API_KEY; spends live calls"]
async fn the_deepest_pools_trades_give_net_buying() {
    let client = client();
    let listed = client.onchain_token_pools(NETWORK, MINT, 1, &[]).await.expect("the pool list");
    let deepest = depth::candidates(&listed)[0];
    let trades = client.onchain_pool_trades(NETWORK, deepest, &[]).await.expect("trades");
    assert!(!trades.is_empty());
    for trade in &trades {
        for (name, present) in [
            ("block_timestamp", trade.block_timestamp.is_some()),
            ("from_token_address", trade.from_token.is_some()),
            ("to_token_address", trade.to_token.is_some()),
            ("from_token_amount", trade.from_amount.is_some()),
            ("to_token_amount", trade.to_amount.is_some()),
        ] {
            assert!(present, "trades: {name} missing; it has {:?}", keys(&trade.attributes));
        }
    }
    assert!(trades.iter().any(|t| t.to_token.as_deref() == Some(MINT) || t.from_token.as_deref() == Some(MINT)));
    // The last five minutes of a busy pool: net buying is a number, possibly zero.
    let net = depth::net_buy_qty(&trades, MINT, DECIMALS, now_s() as i64);
    eprintln!("net buying over five minutes is {}", if net > 0 { "positive" } else { "zero (selling or quiet)" });
}
