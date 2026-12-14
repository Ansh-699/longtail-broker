//! This build's report for the hosted devnet instance's first mandate that
//! sold a slice, from live data. Ignored by default: it needs the network
//! and `BROKER_LIVE=1`. Read-only, no key: one `getAccountInfo` (the mandate,
//! closed since 14 Dec 2026), one public GET of the site (the agent's stored
//! decision rows for it, exactly as they are, the slice logged with `usdc`
//! 0), and one `getTransaction` (the slice's).
//!
//! ```sh
//! BROKER_LIVE=1 cargo test --test live_report -- --ignored --nocapture
//! ```
//!
//! `BROKER_LIVE_RPC` names the endpoint (default
//! `https://rpc.magicblock.app/devnet`). It shows what the hosted agent's
//! report route will answer for that mandate once it runs this build: the
//! same functions, the same stored rows, the same chain.

use std::time::Duration;

use broker::state::Mandate;
use broker_agent::{
    chain::{read, Chain},
    log::Decision,
    net,
    report::{report, Totals},
    trail,
};
use feed_kit::{cache::Cache, rpc::Rpc, solana::pubkey};
use serde_json::Value;

const SITE: &str = "https://broker.ansht.in";
const PROGRAM: &str = "7GCzW4qVR6PHfD5h7SeNJN7qcseaVPBnc12ER7FPM55D";
/// Orca's devUSDC, the instance's quote token: a test token.
const QUOTE_MINT: &str = "BRjpCHtyQLNCo8gqRUr8jtdAj5AjPYQaoqbvcZiHok1k";
const MANDATE: &str = "yuRCCm3Z3eLL4VeQsQjAFjiuTgVF2yGHxgHjmPR5ir6";

#[tokio::test]
#[ignore = "needs the network and BROKER_LIVE=1; read-only"]
async fn the_live_mandate_s_fills_add_up_to_its_account_without_touching_the_log() {
    if std::env::var("BROKER_LIVE").as_deref() != Ok("1") {
        eprintln!("skipped: set BROKER_LIVE=1");
        return;
    }
    let url = std::env::var("BROKER_LIVE_RPC").unwrap_or_else(|_| "https://rpc.magicblock.app/devnet".into());
    let rpc = Rpc::new(&url).unwrap();
    let chain = Chain {
        program: pubkey(PROGRAM).unwrap(),
        validator: None,
        usdc_mint: pubkey(QUOTE_MINT).unwrap(),
    };
    let key = pubkey(MANDATE).unwrap();

    let (owner, data) = net::info(&rpc, &key).await.expect("the RPC answers").expect("the mandate account exists");
    assert_eq!(owner, chain.program);
    let m: Mandate = read(&data).unwrap();
    let totals = Totals {
        qty_total: m.qty_total,
        qty_sold: m.qty_sold,
        proceeds: m.proceeds,
    };

    let served: Value = reqwest::get(format!("{SITE}/v1/mandates/{MANDATE}/decisions")).await.expect("the site answers").json().await.expect("JSON");
    let decisions: Vec<Decision> = serde_json::from_value(served["decisions"].clone()).expect("decision rows");
    let logged: Vec<_> = decisions.iter().filter(|d| d.kind == "slice" && d.tx_sig.is_some()).map(|d| d.output.clone()).collect();

    let paid = trail::slice_proceeds(&rpc, &chain, &key, &decisions, &Cache::new(Duration::from_secs(600))).await;
    let r = report(&totals, &decisions, &paid);
    println!("mandate account: sold {} of {} token atoms for {} quote atoms", m.qty_sold, m.qty_total, m.proceeds);
    println!("slice rows as stored: {logged:?}");
    for fill in &r.fills {
        println!("fill: {} {} token atoms for {} quote atoms (from the {}) {}", fill.kind, fill.qty, fill.usdc, fill.source, fill.tx_sig.as_deref().unwrap_or("-"));
    }
    println!(
        "report: sold_in_auction {} sold_in_slices {} achieved_px {:?} dump_px {:?} difference_bps {:?}",
        r.sold_in_auction, r.sold_in_slices, r.achieved_px, r.dump_px, r.difference_bps
    );

    // What the site checks before it shows the price comparison.
    assert_eq!(r.fills.iter().map(|f| f.usdc).sum::<u64>(), m.proceeds, "the fills' proceeds are the mandate account's");
    assert_eq!(r.fills.iter().map(|f| f.qty).sum::<u64>(), m.qty_sold, "the fills' quantities are the mandate account's");
    assert_eq!(r.sold_in_auction + r.sold_in_slices, m.qty_sold);
    // This mandate: 3 devSAMO for 0.030717 devUSDC at auction, 0.201988162 for 0.002023 in one slice.
    assert_eq!((m.qty_sold, m.proceeds), (3_201_988_162, 32_740));
    let fills: Vec<_> = r.fills.iter().map(|f| (f.kind, f.qty, f.usdc, f.source)).collect();
    assert_eq!(fills, [("auction", 3_000_000_000, 30_717, "log"), ("slice", 201_988_162, 2_023, "chain")]);
}
