//! The agent's Orca reads against Solana devnet. Ignored by default: it
//! needs the network and `ORCA_LIVE=1`. Read-only, no key: a handful of
//! `getAccountInfo`, `getMultipleAccounts` and `getSignaturesForAddress`
//! calls, one `getTransaction` per pool transaction of the last five
//! minutes (on the two token pools usually none), and up to six for the
//! SOL pool, spaced 2.5 s apart: the public endpoint answered 429 to
//! `getTransaction` at 2.5 calls a second (14 Dec 2026), which is also what
//! the seller would meet there when a pool is busy.
//!
//! ```sh
//! ORCA_LIVE=1 cargo test --test live_orca -- --ignored --nocapture
//! ```
//!
//! `ORCA_RPC` names the endpoint (default `https://api.devnet.solana.com`).
//! What it does not do: send or simulate a swap. The swap itself is proven
//! in LiteSVM by `programs/broker/tests/runtime_orca.rs`.

use std::time::Duration;

use broker_agent::orca::{self, Market};
use feed_kit::{
    now_s,
    rpc::Rpc,
    solana::{b58, pubkey},
};
use serde_json::json;

const DEV_USDC: &str = "BRjpCHtyQLNCo8gqRUr8jtdAj5AjPYQaoqbvcZiHok1k";
/// `(symbol, mint, pool)`: Orca's own devnet pools against devUSDC.
const MARKETS: [(&str, &str, &str); 2] = [
    (
        "devSAMO",
        "Jd4M8bfJG3sAkd82RsGWyEXoaBXQP7njFzBwEaCTuDa",
        "EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4",
    ),
    (
        "devTMAC",
        "Afn8YB1p4NsoZeS5XJBZ18LTfEy5NFPwN46wapZcBQr6",
        "H3xhLrSEyDFm6jjG42QezbvhSxF5YHW75VdGUnqeEg5y",
    ),
];

/// Orca's SOL/devUSDC pool: the one devnet pool other wallets trade in.
const BUSY_POOL: &str = "3KBZiL2g8C7tiJ32hTv5v3KM7aK9htpqTw4cTXz1HvPt";

fn live() -> Option<Rpc> {
    if std::env::var("ORCA_LIVE").as_deref() != Ok("1") {
        eprintln!("skipped: set ORCA_LIVE=1");
        return None;
    }
    let url = std::env::var("ORCA_RPC").unwrap_or_else(|_| "https://api.devnet.solana.com".into());
    Some(Rpc::new(&url).expect("rpc"))
}

/// The flow reader on transactions as devnet returns them: the latest
/// successful ones of a pool that is traded. Buys and sells are told apart
/// by what each did to the pool's two vaults.
#[tokio::test]
#[ignore = "needs the network and ORCA_LIVE=1"]
async fn flow_is_read_from_real_pool_transactions() {
    let Some(rpc) = live() else { return };
    let pool = pubkey(BUSY_POOL).unwrap();
    let state = orca::decode(
        &rpc.account(&pool)
            .await
            .expect("the pool")
            .expect("the pool exists"),
    )
    .expect("a Whirlpool");
    assert_eq!(b58(&state.mint_b), DEV_USDC);
    let (vault_token, vault_usdc) = (b58(&state.vault_a), b58(&state.vault_b));
    let listed = rpc
        .call(
            "getSignaturesForAddress",
            json!([BUSY_POOL, {"limit": 6, "commitment": "confirmed"}]),
        )
        .await
        .expect("signatures");
    // Every successful one, whatever its age.
    let recent = orca::recent_signatures(&listed, i64::MAX - 1_000);
    assert!(
        recent.is_empty(),
        "nothing is recent a few thousand years from now"
    );
    let signatures: Vec<&str> = listed
        .as_array()
        .expect("a list")
        .iter()
        .filter(|entry| entry["err"].is_null() && entry["blockTime"].is_i64())
        .filter_map(|entry| entry["signature"].as_str())
        .collect();
    assert!(
        !signatures.is_empty(),
        "the pool has no successful transaction"
    );
    let (mut buys, mut sells, mut neither) = (0, 0, 0);
    for signature in signatures {
        // The public endpoint answers 429 to `getTransaction` at a few calls a second.
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        let transaction = rpc
            .call(
                "getTransaction",
                json!([signature, {"encoding": "json", "commitment": "confirmed", "maxSupportedTransactionVersion": 0}]),
            )
            .await
            .expect("the transaction");
        match orca::flow(&transaction, &vault_token, &vault_usdc) {
            0 => neither += 1,
            bought if bought > 0 => buys += 1,
            _ => sells += 1,
        }
    }
    println!(
        "SOL/devUSDC pool, latest transactions: {buys} buys, {sells} sells, {neither} neither"
    );
    assert!(
        buys + sells > 0,
        "no swap was recognised in the pool's latest transactions"
    );
}

#[tokio::test]
#[ignore = "needs the network and ORCA_LIVE=1"]
async fn the_devnet_pools_are_whirlpools_the_agent_can_measure_and_route() {
    let Some(rpc) = live() else { return };
    let usdc = pubkey(DEV_USDC).unwrap();
    let markets: Vec<Market> = MARKETS
        .iter()
        .map(|(symbol, mint, pool)| Market {
            mint: pubkey(mint).unwrap(),
            symbol: symbol.to_string(),
            name: symbol.to_string(),
            pool: pubkey(pool).unwrap(),
        })
        .collect();

    // What the seller checks before its loop starts.
    orca::verify(&rpc, &markets, &orca::WHIRLPOOL_PROGRAM, &usdc)
        .await
        .expect("the start-up check");

    for market in &markets {
        let data = rpc
            .account(&market.pool)
            .await
            .expect("the pool")
            .expect("the pool exists");
        let state = orca::decode(&data).expect("a Whirlpool");
        let measured = orca::measure(&state, &market.mint, &usdc).expect("measurable");
        assert!(measured.postable());
        let a_to_b = state.sells_a(&market.mint).unwrap();
        let arrays = orca::live_tick_arrays(&rpc, &market.pool, &state, a_to_b)
            .await
            .expect("tick arrays");
        // The oracle the swap names is still not an account on devnet.
        assert!(
            rpc.account(&orca::oracle(&market.pool))
                .await
                .unwrap()
                .is_none(),
            "the oracle exists now"
        );
        let net_buy = orca::net_buy_qty(&rpc, &market.pool, &state, &market.mint, now_s() as i64, &orca::flow_memory())
            .await
            .expect("net buying");
        let qty = measured.pool.r_token / 100_000;
        // The estimate, and what the walk over the live tick arrays says.
        let quote = orca::quote(&measured.pool, qty).expect("a quote");
        let walked = orca::quote_walked(&state, &arrays, &market.mint, qty).expect("a walked quote");
        assert!(walked.abs_diff(quote) * 1_000 <= quote, "walk {walked} against estimate {quote}");
        let least = orca::threshold(orca::after_slippage(walked), qty, 0);
        let route = orca::route(
            &market.pool,
            &state,
            &market.mint,
            &[11; 32],
            &[21; 32],
            &[22; 32],
            &arrays.keys,
            qty,
            least,
        )
        .unwrap();
        assert_eq!(route.accounts.len(), 11);
        println!(
            "{}: tick {}, spacing {}, fee {} millionths; virtual reserves {} token atoms / {} USDC atoms; mid {} per 1e9; \
             net buying (5 min) {net_buy}; {qty} atoms: estimate {quote}, walked {walked}; tick arrays {}",
            market.symbol,
            state.tick,
            state.tick_spacing,
            state.fee_rate,
            measured.pool.r_token,
            measured.pool.r_usdc,
            measured.mid_px,
            arrays.keys.iter().map(|a| b58(a)).collect::<Vec<_>>().join(", "),
        );
    }
}
