//! `broker-agent --role seller|buyer|house`.
//!
//! Configuration (environment; names only, see `.env.example`):
//! - `BROKER_PROGRAM_ID`, `L1_RPC_URL`: the program and the Solana RPC.
//! - `TEE_RPC_URL`: the rollup's RPC; required when the program's config
//!   names a validator, unused in local mode.
//! - seller: `PRIVY_APP_ID`, `PRIVY_APP_SECRET`, `PRIVY_WALLET_ID`,
//!   `PRIVY_WALLET_ADDRESS` (the agent wallet), or `AGENT_KEYPAIR_JSON` for
//!   a local key; `REPORTER_KEYPAIR_JSON`; `WORKER_SERVICE_TOKEN` (the
//!   token the Worker presents to this API);
//!   `BROKER_VENUE`, where the market is read and slices are sold. `orca`:
//!   Orca Whirlpool pools, read and swapped on chain; needs
//!   `BROKER_MARKETS_JSON`, `[{"mint","symbol","name","pool"}]`, and the
//!   program's config to name the Whirlpool program as its swap program,
//!   both checked before the loop starts; no CoinGecko, no Jupiter.
//!   `fixture`: the local test server's synthetic prices
//!   (`WORKER_URL/v1/fixtures`) and, with `JUPITER_API_URL`, its swap API.
//!   Unset: refused on a single ledger; on a rollup, CoinGecko through the
//!   Worker (`WORKER_URL/v1/cg`) and Jupiter (`JUPITER_API_URL`,
//!   `JUPITER_API_KEY`);
//!   `ANTHROPIC_API_KEY` or `CLOUDFLARE_ACCOUNT_ID` and `CLOUDFLARE_AI_TOKEN`,
//!   `BROKER_MODEL`, `PRIVY_AUTHORIZATION_KEY`;
//!   `BROKER_DB` (default `broker.sqlite`), `BROKER_API_ADDR` (default
//!   `127.0.0.1:8790`), `BROKER_MAX_TOKENS` (default 2). In rollup mode the
//!   reporter key also keeps the program's fee payer funded in the rollup:
//!   `PAYER_FLOOR_SOL` (default 0.02) and `PAYER_TOPUP_SOL` (default 0.05).
//! - buyer and house: `BROKER_DB` retains encrypted openings across restarts.
//! - buyer: `BUYER_KEYPAIRS_JSON`, a JSON array of keypairs.
//! - house: `HOUSE_KEYPAIR_JSON`, `HOUSE_INVENTORY_CAP` (token atoms),
//!   `HOUSE_AGENT` (the agent its own mandates name).
//!
//! Key material is read from the environment only, never from a file.

use std::{sync::Arc, time::Duration};

use anyhow::{anyhow, bail, Context, Result};
use broker::state::{bid_mode, Config, CONFIG_SEED};
use broker_agent::{
    api::{self, Api, PayerWatch},
    bidder::{Bidder, Kind},
    chain::{read, Chain},
    jupiter::Jupiter,
    llm::LanguageModel,
    log::Log,
    orca,
    privy::{Privy, Wallet},
    runner::{venue_kind, MarketSource, Seller, Venue, VenueKind},
};
use feed_kit::{
    budget::Budget,
    client::Client,
    plan::{Plan, PlanKind},
    rpc::{door_rpc, Rpc},
    solana::{find_program_address, pubkey, Keypair},
    topup::TopUp,
};

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.trim().is_empty())
}

fn need(name: &str) -> Result<String> {
    env(name).ok_or_else(|| anyhow!("{name} is not set"))
}

// On a single ledger the reference board and instruction history persist,
// so CoinGecko's data never goes there: `venue_kind` gives CoinGecko on a
// rollup only. Only the test server implements /v1/fixtures. Never retry
// via /v1/cg.
fn market_url(origin: &str, kind: VenueKind) -> Result<reqwest::Url> {
    let path = match kind {
        VenueKind::CoinGecko => "/v1/cg",
        VenueKind::Fixture => "/v1/fixtures",
        VenueKind::Orca => bail!("Orca markets are read on chain, not from the Worker"),
    };
    Ok(reqwest::Url::parse(origin)?.join(path)?)
}

fn role() -> Result<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|arg| arg == "--role")
        .and_then(|at| args.get(at + 1).cloned())
        .or_else(|| args.iter().find_map(|arg| arg.strip_prefix("--role=").map(str::to_string)))
        .ok_or_else(|| anyhow!("usage: broker-agent --role seller|buyer|house"))
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let role = role()?;
    let program = pubkey(&need("BROKER_PROGRAM_ID")?)?;
    let l1 = Arc::new(Rpc::new(&need("L1_RPC_URL")?)?);
    let config_key = find_program_address(&[CONFIG_SEED], &program);
    let config: Config = read(&l1.account(&config_key).await?.ok_or_else(|| anyhow!("the program has no config: run the init script first"))?)?;
    let chain = Chain::from_config(program, &config);
    // Rollup mode is the private rollup (only the `per` build takes a
    // validator): every key logs in to its front door, TEE_RPC_URL, and sees
    // and sends through it with its own token.
    let door = match (chain.validator, env("TEE_RPC_URL")) {
        (Some(_), Some(url)) => Some(url),
        (Some(_), None) => bail!("the program runs in rollup mode: TEE_RPC_URL is not set"),
        (None, _) => None,
    };
    let rollup_for = |key: Keypair| {
        let (l1, door) = (l1.clone(), door.clone());
        async move {
            Ok::<_, anyhow::Error>(match door {
                Some(door) => Arc::new(door_rpc(&door, &key).await.context("logging in to the private rollup")?),
                None => l1,
            })
        }
    };
    if door.is_some() && config.bid_mode != bid_mode::DIRECT {
        bail!("private custody needs direct bids in a sealed book, update the config before starting");
    }
    let reveal_secs = if config.bid_mode == bid_mode::COMMIT_REVEAL { config.reveal_secs } else { 0 };

    let db = env("BROKER_DB").unwrap_or_else(|| "broker.sqlite".into());
    match role.as_str() {
        "seller" => {
            let wallet = match (env("PRIVY_APP_ID"), env("PRIVY_APP_SECRET"), env("PRIVY_WALLET_ID"), env("PRIVY_WALLET_ADDRESS")) {
                (Some(id), Some(secret), Some(wallet), Some(address)) => {
                    let mut signer = Privy::new(&id, &secret, &wallet, pubkey(&address)?)?;
                    if let Some(key) = env("PRIVY_AUTHORIZATION_KEY") {
                        signer = signer.with_authorization(&key)?;
                    }
                    Wallet::Privy(signer)
                }
                (None, None, None, None) if env("PRIVY_AUTHORIZATION_KEY").is_none() =>
                    Wallet::Local(Keypair::from_json(&need("AGENT_KEYPAIR_JSON").context("no Privy wallet is configured")?)?),
                _ => bail!("incomplete Privy wallet configuration"),
            };
            let reporter_key = env("REPORTER_KEYPAIR_JSON").map(|json| Keypair::from_json(&json)).transpose()?;
            let reporter = match &reporter_key {
                Some(key) => Some((Wallet::Local(key.clone()), rollup_for(key.clone()).await?)),
                None => None,
            };
            let rollup = match (&wallet, &door) {
                (Wallet::Local(key), _) => rollup_for(key.clone()).await?,
                (Wallet::Privy(privy), Some(door)) => Arc::new(privy.rollup(door).await?),
                (Wallet::Privy(_), None) => l1.clone(),
            };
            // Rollup mode: the program's fee payer pays every commit, and one
            // left with only its rent cannot commit at all. The reporter's key
            // tops it up from mainnet whenever it falls under the floor.
            let payer = match chain.validator {
                Some(validator) => {
                    rollup.require_rollup(&validator).await?;
                    let sol = |name: &str, default: f64| -> Result<f64> {
                        Ok(env(name).map(|v| v.parse::<f64>()).transpose().with_context(|| format!("{name} is an amount of SOL"))?.unwrap_or(default))
                    };
                    let (floor, amount) = (sol("PAYER_FLOOR_SOL", 0.02)?, sol("PAYER_TOPUP_SOL", 0.05)?);
                    match &reporter {
                        Some((Wallet::Local(key), rpc)) => {
                            rpc.require_rollup(&validator).await?;
                            let l1_url = need("L1_RPC_URL")?;
                            let job = TopUp::new(rpc.url(), &l1_url, &l1_url, key.clone(), chain.payer(), "broker fee payer".into(), floor, amount)?;
                            tokio::spawn(Arc::new(job).run(Duration::from_secs(60)));
                        }
                        _ => tracing::warn!("rollup mode without REPORTER_KEYPAIR_JSON: nothing tops up the program's fee payer"),
                    }
                    Some(PayerWatch {
                        rollup: rollup.clone(),
                        address: chain.payer(),
                        floor: (floor * 1e9) as u64,
                    })
                }
                None => None,
            };
            let token = need("WORKER_SERVICE_TOKEN")?;
            // Refuses to start on a single ledger that names no venue.
            let kind = venue_kind(env("BROKER_VENUE").as_deref(), chain.validator.is_some())?;
            let jupiter = || -> Result<Venue> {
                Ok(match (env("JUPITER_API_URL"), env("JUPITER_API_KEY")) {
                    (None, None) => Venue::None,
                    (url, key) => Venue::Jupiter(Jupiter::new(url.as_deref().unwrap_or("https://api.jup.ag/swap/v2"), key.as_deref())?),
                })
            };
            let (market, venue) = match kind {
                VenueKind::Orca => {
                    let markets = orca::parse_markets(&need("BROKER_MARKETS_JSON")?)?;
                    // The config must allow the Whirlpool program, and every
                    // pool must be a Whirlpool of its token against the
                    // config's USDC mint, before anything is listed or sold.
                    orca::verify(&l1, &markets, &config.swap_program, &config.usdc_mint).await?;
                    (MarketSource::Orca(markets), Venue::Orca)
                }
                VenueKind::Fixture | VenueKind::CoinGecko => {
                    let url = market_url(&need("WORKER_URL")?, kind)?;
                    let plan = Plan::from_vars(Some("pro"), Some(&token))?.with_base(url.as_str());
                    let budget = Arc::new(Budget::from_env(PlanKind::Pro)?);
                    let tokens: u32 = env("BROKER_MAX_TOKENS").and_then(|v| v.parse().ok()).unwrap_or(2);
                    // Refuses to start when polling this many tokens would outrun the month's quota.
                    budget.plan(&broker_agent::runner::polls(tokens))?;
                    let (client, network) = (Client::new(plan, budget)?, "solana".to_string());
                    let market = if kind == VenueKind::Fixture {
                        tracing::warn!("BROKER_VENUE=fixture: synthetic prices from /v1/fixtures, for local tests only");
                        MarketSource::Fixture { client, network }
                    } else {
                        MarketSource::CoinGecko { client, network }
                    };
                    (market, jupiter()?)
                }
            };
            let model = match LanguageModel::from_env() {
                Some(model) => Some(Arc::new(model?)),
                None => {
                    tracing::warn!("no language model is configured: reasons are written by the rules and sentences are not parsed");
                    None
                }
            };
            let log = Arc::new(Log::open(&db)?);
            let api = Arc::new(Api {
                log: log.clone(),
                model: model.clone(),
                service_token: token,
                l1: l1.clone(),
                program,
                usdc_mint: config.usdc_mint,
                reveal_secs,
                payer,
            });
            let address: std::net::SocketAddr = env("BROKER_API_ADDR").unwrap_or_else(|| "127.0.0.1:8790".into()).parse()?;
            tokio::spawn(async move {
                if let Err(error) = feed_kit::status::serve(address, api::router(api)).await {
                    tracing::error!("api: {error:#}");
                }
            });
            let (measured, decimals, pools) = Seller::new_caches();
            Seller {
                chain,
                l1,
                rollup,
                wallet,
                reporter,
                market,
                venue,
                model,
                log,
                swap_program: config.swap_program,
                reveal_secs,
                measured,
                decimals,
                pools,
            }
            .run()
            .await
        }
        "buyer" => {
            let keys: Vec<serde_json::Value> = serde_json::from_str(&need("BUYER_KEYPAIRS_JSON")?)?;
            if keys.is_empty() {
                bail!("BUYER_KEYPAIRS_JSON holds no keypair");
            }
            let mut bidders = vec![];
            for (index, key) in keys.iter().enumerate() {
                // Each buyer a little less keen than the last: 1%, 2.5%, 4% under the mid price.
                let kind = Kind::Buyer { discount_bps: 100 + 150 * index as u64, want: u64::MAX };
                let key = Keypair::from_json(&key.to_string())?;
                let rollup = rollup_for(key.clone()).await?;
                bidders.push(Bidder::new(chain, l1.clone(), rollup, key, kind, &db)?);
            }
            let last = bidders.pop().expect("at least one buyer");
            for bidder in bidders {
                tokio::spawn(async move { bidder.run().await });
            }
            last.run().await
        }
        "house" => {
            let kind = Kind::House {
                inventory_cap: need("HOUSE_INVENTORY_CAP")?.parse().context("HOUSE_INVENTORY_CAP is token atoms")?,
                agent: pubkey(&need("HOUSE_AGENT")?)?,
            };
            let key = Keypair::from_json(&need("HOUSE_KEYPAIR_JSON")?)?;
            let rollup = rollup_for(key.clone()).await?;
            Bidder::new(chain, l1, rollup, key, kind, &db)?.run().await
        }
        other => bail!("unknown role {other}: seller, buyer or house"),
    }
}

#[test]
fn single_ledger_never_uses_the_live_proxy() {
    let origin = "http://127.0.0.1:18791/";
    // The only kinds a single ledger can have are orca and fixture.
    assert!(venue_kind(None, false).is_err());
    let fixture = venue_kind(Some("fixture"), false).unwrap();
    assert_eq!(market_url(origin, fixture).unwrap().path(), "/v1/fixtures");
    assert!(market_url(origin, venue_kind(Some("orca"), false).unwrap()).is_err());
    assert_eq!(market_url(origin, venue_kind(None, true).unwrap()).unwrap().path(), "/v1/cg");
    assert_eq!(market_url("https://worker.test/v1/cg?x=1", fixture).unwrap().as_str(), "https://worker.test/v1/fixtures");
}
