//! `broker-agent --role seller|buyer|house`.
//!
//! Configuration (environment). Every name, its default and the HTTP
//! contract of both services are in `agent/API.md`.
//! - `BROKER_PROGRAM_ID`, `L1_RPC_URL`: the program and the Solana RPC.
//!   Every transaction a key pays for on Solana is simulated by the RPC
//!   before it is sent; `L1_RPC_FALLBACK_URL` takes a send the first refuses.
//! - `TEE_RPC_URL`: the rollup's RPC; required when the program's config
//!   names a validator, unused in local mode.
//! - Keys: `<ROLE>_KEYPAIR_FILE` names a key file only its owner can read
//!   (the hosted units get theirs as systemd credentials), or
//!   `<ROLE>_KEYPAIR_JSON` holds the key itself (tests, local runs); setting
//!   both is an error. Roles: `AGENT`, `REPORTER`, `HOUSE`, `FAUCET`.
//! - seller: `PRIVY_APP_ID`, `PRIVY_APP_SECRET`, `PRIVY_WALLET_ID`,
//!   `PRIVY_WALLET_ADDRESS` (the agent wallet), or the `AGENT` key; the
//!   `REPORTER` key; `WORKER_SERVICE_TOKEN` (the token the Worker presents
//!   to this API); what it will spend: `SELLER_MAX_LIVE_LISTINGS` (6),
//!   `SELLER_LISTINGS_PER_DAY` (20), `SELLER_MIN_MANDATE_USDC_ATOMS`
//!   (50000), `BROKER_MIN_SOL_LAMPORTS` (50000000, a reserve only winding
//!   down may spend);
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
//! - buyer and house: `BROKER_DB` retains encrypted openings (and the
//!   faucet's kits) across restarts; `BROKER_BIDDER_TICK_SECS` (5);
//!   `BROKER_BUYER_API_ADDR` serves `/healthz` and `/status` when set.
//! - buyer: `BUYER_KEYPAIRS_JSON`, a JSON array of keypairs.
//! - house: the `HOUSE` key, `HOUSE_INVENTORY_CAP` (token atoms),
//!   `HOUSE_AGENT` (the seller agent whose listings it bids on, and which its
//!   own mandates name), `HOUSE_RESALE` (1: sell what it wins; 0: keep it).
//!   With a `FAUCET` key and `BROKER_MARKETS_JSON` it also gives starter
//!   kits on `POST /faucet`: `FAUCET_SOL_LAMPORTS`, `FAUCET_TOKEN_ATOMS`,
//!   `FAUCET_USDC_ATOMS`, `FAUCET_KITS_PER_DAY` (8), `FAUCET_KITS_PER_HOUR` (2).

use std::{sync::Arc, time::Duration};

use anyhow::{anyhow, bail, Context, Result};
use broker::state::{bid_mode, Config, CONFIG_SEED};
use broker_agent::{
    api::{self, Api, PayerWatch},
    backoff::Backoff,
    bidder::{Bidder, Kind},
    caps::SellerCaps,
    chain::{read, Chain},
    faucet::{self, Faucet},
    house_api::{self, HouseApi, HouseInfo},
    jupiter::Jupiter,
    llm::LanguageModel,
    log::Log,
    net, orca,
    privy::{Privy, Wallet},
    runner::{venue_kind, MarketSource, Seller, SharedState, Venue, VenueKind},
};
use feed_kit::{
    budget::Budget,
    client::Client,
    plan::{Plan, PlanKind},
    rpc::door_rpc,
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

/// `BROKER_BIDDER_TICK_SECS`: seconds between two looks at the listings.
fn bidder_tick(value: Option<&str>) -> Result<Duration> {
    match value.map(str::trim) {
        None => Ok(Duration::from_secs(5)),
        Some(text) => match text.parse::<u64>() {
            Ok(seconds) if (1..=300).contains(&seconds) => Ok(Duration::from_secs(seconds)),
            _ => bail!("BROKER_BIDDER_TICK_SECS is {text:?}: a whole number of seconds from 1 to 300"),
        },
    }
}

/// `HOUSE_RESALE`: 1 (the default) sells what the house wins, 0 keeps it.
fn house_resale(value: Option<&str>) -> Result<bool> {
    match value.map(str::trim) {
        None | Some("1") => Ok(true),
        Some("0") => Ok(false),
        Some(other) => bail!("HOUSE_RESALE is {other:?}: 0 or 1"),
    }
}

/// Serves the buyer or house API when `BROKER_BUYER_API_ADDR` is set.
fn serve_buyer_api(api: HouseApi) -> Result<()> {
    let Some(address) = env("BROKER_BUYER_API_ADDR") else {
        return Ok(());
    };
    let address: std::net::SocketAddr = address.parse().context("BROKER_BUYER_API_ADDR")?;
    tokio::spawn(async move {
        if let Err(error) = feed_kit::status::serve(address, house_api::router(Arc::new(api))).await {
            tracing::error!("api: {error:#}");
        }
    });
    Ok(())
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
    // Reads, and sends that are simulated before they are forwarded.
    let l1 = Arc::new(net::solana_rpc(&need("L1_RPC_URL")?, env("L1_RPC_FALLBACK_URL").as_deref())?);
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
    let cluster = net::cluster(&l1).await;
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
                (None, None, None, None) if env("PRIVY_AUTHORIZATION_KEY").is_none() => Wallet::Local(
                    Keypair::for_role("AGENT", env)?
                        .ok_or_else(|| anyhow!("no agent key: set AGENT_KEYPAIR_FILE or AGENT_KEYPAIR_JSON, or configure a Privy wallet"))?,
                ),
                _ => bail!("incomplete Privy wallet configuration"),
            };
            let reporter_key = Keypair::for_role("REPORTER", env)?;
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
                        _ => tracing::warn!("rollup mode without a reporter key: nothing tops up the program's fee payer"),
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
            // What a stranger naming this agent can make it spend.
            let caps = SellerCaps::from_vars(env)?;
            let mut listed = vec![];
            let (market, venue) = match kind {
                VenueKind::Orca => {
                    let markets = orca::parse_markets(&need("BROKER_MARKETS_JSON")?)?;
                    // The config must allow the Whirlpool program, and every
                    // pool must be a Whirlpool of its token against the
                    // config's USDC mint, before anything is listed or sold.
                    orca::verify(&l1, &markets, &config.swap_program, &config.usdc_mint).await?;
                    listed = markets.clone();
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
            let state = SharedState::default();
            let (trail_seen, trails) = Api::trail_caches();
            let api = Arc::new(Api {
                log: log.clone(),
                model: model.clone(),
                service_token: token,
                l1: l1.clone(),
                chain,
                reveal_secs,
                payer,
                cluster,
                agent: wallet.pubkey(),
                reporter: reporter.as_ref().map(|(wallet, _)| wallet.pubkey()),
                venue: kind,
                markets: listed,
                caps,
                state: state.clone(),
                trail_seen,
                trails,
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
                flow: orca::flow_memory(),
                caps,
                backoff: Backoff::new(),
                state,
            }
            .run()
            .await
        }
        "buyer" => {
            let keys: Vec<serde_json::Value> = serde_json::from_str(&need("BUYER_KEYPAIRS_JSON")?)?;
            if keys.is_empty() {
                bail!("BUYER_KEYPAIRS_JSON holds no keypair");
            }
            let tick = bidder_tick(env("BROKER_BIDDER_TICK_SECS").as_deref())?;
            let (mut bidders, mut watched) = (vec![], vec![]);
            for (index, key) in keys.iter().enumerate() {
                // Each buyer a little less keen than the last: 1%, 2.5%, 4% under the mid price.
                let kind = Kind::Buyer { discount_bps: 100 + 150 * index as u64, want: u64::MAX };
                let key = Keypair::from_json(&key.to_string())?;
                let rollup = rollup_for(key.clone()).await?;
                let mut bidder = Bidder::new(chain, l1.clone(), rollup, key, kind, &db)?;
                bidder.tick = tick;
                watched.push((format!("buyer_{index}"), bidder.key.pubkey(), bidder.status.clone()));
                bidders.push(bidder);
            }
            serve_buyer_api(HouseApi {
                role: "buyer",
                chain,
                cluster,
                service_token: env("WORKER_SERVICE_TOKEN").unwrap_or_default(),
                l1: l1.clone(),
                bidders: watched,
                tick_seconds: tick.as_secs(),
                house: None,
                markets: vec![],
                faucet: None,
                balances: HouseApi::balances(),
            })?;
            let last = bidders.pop().expect("at least one buyer");
            for bidder in bidders {
                tokio::spawn(async move { bidder.run().await });
            }
            last.run().await
        }
        "house" => {
            let info = HouseInfo {
                agent: pubkey(&need("HOUSE_AGENT")?)?,
                resale: house_resale(env("HOUSE_RESALE").as_deref())?,
                inventory_cap: need("HOUSE_INVENTORY_CAP")?.parse().context("HOUSE_INVENTORY_CAP is token atoms")?,
            };
            let kind = Kind::House {
                inventory_cap: info.inventory_cap,
                agent: info.agent,
                resale: info.resale,
            };
            let key = Keypair::for_role("HOUSE", env)?.ok_or_else(|| anyhow!("no house key: set HOUSE_KEYPAIR_FILE or HOUSE_KEYPAIR_JSON"))?;
            let markets = env("BROKER_MARKETS_JSON").map(|json| orca::parse_markets(&json)).transpose()?.unwrap_or_default();
            // Starter kits, when the process holds a faucet key: the first market's token.
            let faucet = match Keypair::for_role("FAUCET", env)? {
                Some(faucet_key) => {
                    let market = markets.first().ok_or_else(|| anyhow!("a faucet key is set: BROKER_MARKETS_JSON must name the token of the kit"))?;
                    let (kit, caps) = faucet::kit_from_vars(env)?;
                    Some(Arc::new(Faucet {
                        key: faucet_key,
                        l1: l1.clone(),
                        ledger: faucet::Ledger::open(&db)?,
                        kit,
                        caps,
                        token_mint: market.mint,
                        token_symbol: market.symbol.clone(),
                        usdc_mint: config.usdc_mint,
                        own: vec![key.pubkey(), info.agent],
                    }))
                }
                None => None,
            };
            let rollup = rollup_for(key.clone()).await?;
            let mut bidder = Bidder::new(chain, l1.clone(), rollup, key, kind, &db)?;
            bidder.tick = bidder_tick(env("BROKER_BIDDER_TICK_SECS").as_deref())?;
            serve_buyer_api(HouseApi {
                role: "house",
                chain,
                cluster,
                service_token: env("WORKER_SERVICE_TOKEN").unwrap_or_default(),
                l1,
                bidders: vec![("house".into(), bidder.key.pubkey(), bidder.status.clone())],
                tick_seconds: bidder.tick.as_secs(),
                house: Some(info),
                markets,
                faucet,
                balances: HouseApi::balances(),
            })?;
            bidder.run().await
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

#[test]
fn the_bidder_tick_and_the_resale_switch_are_read_strictly() {
    assert_eq!(bidder_tick(None).unwrap(), Duration::from_secs(5));
    assert_eq!(bidder_tick(Some(" 15 ")).unwrap(), Duration::from_secs(15));
    for bad in ["0", "301", "fast", "-5", "1.5"] {
        assert!(bidder_tick(Some(bad)).is_err(), "{bad}");
    }
    // Unset keeps the local default (resell); the hosted unit sets 0.
    assert!(house_resale(None).unwrap());
    assert!(house_resale(Some("1")).unwrap());
    assert!(!house_resale(Some(" 0 ")).unwrap());
    for bad in ["true", "no", "2", ""] {
        assert!(house_resale(Some(bad)).is_err(), "{bad}");
    }
}
