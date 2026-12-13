//! The agent's RPC layer against a real validator: what `net.rs`, the
//! address derivations and the local signer do on a ledger that
//! `scripts/devnet-e2e.mjs` has just run to the end on.
//!
//! ```sh
//! solana-test-validator ... (see scripts/devnet-e2e.mjs)
//! node scripts/devnet-e2e.mjs --program <id> --swap <id> --l1 <rpc> --send
//! BROKER_E2E_RPC=<rpc> BROKER_PROGRAM_ID=<id> cargo test --test local_validator -- --ignored
//! ```

use std::time::Duration;

use broker::{
    auction::cost,
    reference::dump_px,
    state::{listing_status, mandate_status, Config, Listing, Mandate, CONFIG_SEED},
};
use broker_agent::{
    chain::{ata, read, Chain},
    net,
    privy::Wallet,
};
use feed_kit::{
    rpc::Rpc,
    solana::{b58, find_program_address, pubkey, Keypair},
};
use rollup_kit::account::Layout;
use serde_json::json;

const TOKEN: u64 = 1_000_000_000;
const USD: u64 = 1_000_000;

#[tokio::test]
#[ignore = "needs a local validator on which scripts/devnet-e2e.mjs has run: set BROKER_E2E_RPC and BROKER_PROGRAM_ID"]
async fn the_agent_reads_and_writes_a_real_ledger() {
    let rpc = Rpc::new(&std::env::var("BROKER_E2E_RPC").expect("BROKER_E2E_RPC")).unwrap();
    let program = pubkey(&std::env::var("BROKER_PROGRAM_ID").expect("BROKER_PROGRAM_ID")).unwrap();

    // The config, with its owner; an address nobody uses is no account.
    let config_key = find_program_address(&[CONFIG_SEED], &program);
    let (owner, data) = net::info(&rpc, &config_key).await.unwrap().expect("the program is initialised");
    assert_eq!(owner, program);
    let config: Config = read(&data).unwrap();
    let chain = Chain::from_config(program, &config);
    assert_eq!(chain.validator, None, "the script runs in local mode");
    assert!(net::info(&rpc, &[0xEE; 32]).await.unwrap().is_none());

    // The initial mandate. The restart scenario adds two competing sales and a house resale.
    let mandates = net::scan(&rpc, &program, &Mandate::DISC, Mandate::LEN, None)
        .await
        .unwrap();
    let house = mandates.len() == 4;
    assert_eq!(mandates.len(), if house { 4 } else { 1 });
    let (mandate_key, data) = mandates
        .iter()
        .find(|(_, data)| read::<Mandate>(data).unwrap().id == 0)
        .unwrap();
    let m: Mandate = read(data).unwrap();
    assert_eq!(*mandate_key, chain.mandate(&m.owner, m.id));
    assert_eq!((m.status, m.live), (mandate_status::CLOSED, 0));
    assert_eq!((m.qty_sold, m.proceeds), (450 * TOKEN, 525 * USD));
    let offset = core::mem::offset_of!(Mandate, agent);
    let mine = net::scan(
        &rpc,
        &program,
        &Mandate::DISC,
        Mandate::LEN,
        Some((offset, &m.agent)),
    )
    .await
    .unwrap();
    assert_eq!(mine.len(), mandates.len());
    let nobody = net::scan(
        &rpc,
        &program,
        &Mandate::DISC,
        Mandate::LEN,
        Some((offset, &[0xEE; 32])),
    )
    .await
    .unwrap();
    assert!(nobody.is_empty());

    // Its listing, where the agent derives it.
    let listings = net::scan(&rpc, &program, &Listing::DISC, Listing::LEN, None)
        .await
        .unwrap();
    assert_eq!(listings.len(), if house { 3 } else { 1 });
    let (listing_key, data) = listings
        .iter()
        .find(|(_, data)| read::<Listing>(data).unwrap().mandate == *mandate_key)
        .unwrap();
    assert_eq!(*listing_key, chain.listing(mandate_key, 0));
    let l: Listing = read(data).unwrap();
    assert_eq!((l.status, l.withdrawn), (listing_status::SETTLED, 1));
    assert_eq!(
        (l.clear_qty, l.clear_px, l.proceeds),
        (400 * TOKEN, 1_200_000, 480 * USD)
    );
    assert!(
        net::info(&rpc, &chain.book(listing_key))
            .await
            .unwrap()
            .is_none(),
        "the book was closed"
    );

    // Balances at the addresses the agent derives.
    let (house_qty, house_cost) = if house {
        let dump = dump_px(200 * TOKEN, 10_000 * TOKEN, 10_000 * USD, 30).unwrap();
        let floor = dump + (dump * 50).div_ceil(10_000);
        let qty = 100 * TOKEN;
        let payment = cost(qty, floor).unwrap();
        for (key, data) in &mandates {
            let other: Mandate = read(data).unwrap();
            assert_eq!(*key, chain.mandate(&other.owner, other.id));
            assert_eq!((other.status, other.live), (mandate_status::CLOSED, 0));
            assert!(net::info(&rpc, &other.vault_t).await.unwrap().is_none());
            assert!(net::info(&rpc, &other.vault_usdc).await.unwrap().is_none());
            match other.id {
                0 => continue,
                1 => assert_eq!((other.qty_sold, other.proceeds), (qty, payment)),
                2 => assert_eq!((other.qty_sold, other.proceeds), (0, 0)),
                _ => {
                    assert_ne!(other.owner, m.owner);
                    assert_eq!((other.qty_total, other.min_px), (qty, floor));
                    assert_eq!(
                        net::token_balance(&rpc, &ata(&other.owner, &m.mint))
                            .await
                            .unwrap(),
                        qty
                    );
                    assert_eq!(
                        net::token_balance(&rpc, &ata(&other.owner, &chain.usdc_mint))
                            .await
                            .unwrap(),
                        1_000 * USD - payment
                    );
                }
            }
        }
        (qty, payment)
    } else {
        (0, 0)
    };
    assert_eq!(
        net::token_balance(&rpc, &ata(&m.owner, &m.mint))
            .await
            .unwrap(),
        550 * TOKEN - house_qty
    );
    assert_eq!(
        net::token_balance(&rpc, &ata(&m.owner, &chain.usdc_mint))
            .await
            .unwrap(),
        525 * USD + house_cost
    );
    assert_eq!(
        net::token_balance(&rpc, &ata(&l.winner, &m.mint))
            .await
            .unwrap(),
        400 * TOKEN
    );
    assert_eq!(
        net::token_balance(&rpc, &chain.vault(mandate_key, &m.mint))
            .await
            .unwrap(),
        0,
        "a closed vault reads as empty"
    );

    // A fresh wallet, funded by the local faucet.
    let mut seed = [0u8; 32];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom").unwrap(), &mut seed).unwrap();
    let wallet = Wallet::Local(Keypair::from_seed(&seed));
    rpc.call("requestAirdrop", json!([b58(&wallet.pubkey()), 1_000_000_000u64])).await.unwrap();
    for _ in 0..50 {
        let balance = rpc.call("getBalance", json!([b58(&wallet.pubkey()), {"commitment": "confirmed"}])).await.unwrap();
        if balance["value"].as_u64().unwrap_or(0) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // Sign and send what the agent sends. Withdrawing a listing a second
    // time is accepted and does nothing, so it can be sent by anyone.
    let again = chain.withdraw_listing(mandate_key, listing_key, &m.mint, &m.agent);
    let wire = wallet.sign(&program, &[again], &rpc.latest_blockhash().await.unwrap()).await.unwrap();
    let signature = net::send(&rpc, &wire).await.expect("the transaction lands");
    assert!(signature.len() > 80);
    let after: Mandate = read(&rpc.account(mandate_key).await.unwrap().unwrap()).unwrap();
    assert_eq!((after.qty_sold, after.proceeds), (450 * TOKEN, 525 * USD), "nothing was counted twice");

    // A refusal comes back as an error that names the transaction.
    let late = chain.clear(mandate_key, listing_key, None);
    let wire = wallet.sign(&program, &[late], &rpc.latest_blockhash().await.unwrap()).await.unwrap();
    let refused = net::send(&rpc, &wire).await.unwrap_err().to_string();
    assert!(refused.contains("failed"), "{refused}");
}
