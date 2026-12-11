//! `broker-agent --role seller|buyer|house`.
//!
//! Configuration (environment; names only, see `.env.example`):
//! - `BROKER_PROGRAM_ID`, `L1_RPC_URL`: the program and the Solana RPC.
//! - `TEE_RPC_URL`: the rollup's RPC; required when the program's config
//!   names a validator, unused in local mode.
//! - seller: `PRIVY_APP_ID`, `PRIVY_APP_SECRET`, `PRIVY_WALLET_ID`,
//!   `PRIVY_WALLET_ADDRESS` (the agent wallet), or `AGENT_KEYPAIR_JSON` for
//!   a local key; `REPORTER_KEYPAIR_JSON`; `WORKER_URL` and
//!   `WORKER_SERVICE_TOKEN` (CoinGecko through the Worker, and the token the
//!   Worker presents to this API); `JUPITER_API_URL`;
//!   `CLOUDFLARE_ACCOUNT_ID`, `CLOUDFLARE_AI_TOKEN`, `BROKER_MODEL`;
//!   `BROKER_DB` (default `broker.sqlite`), `BROKER_API_ADDR` (default
//!   `127.0.0.1:8790`), `BROKER_MAX_TOKENS` (default 2). In rollup mode the
//!   reporter key also keeps the program's fee payer funded in the rollup:
//!   `PAYER_FLOOR_SOL` (default 0.02) and `PAYER_TOPUP_SOL` (default 0.05).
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
    llm::WorkersAi,
    log::Log,
    net,
    privy::{Privy, Wallet},
    runner::Seller,
};
use feed_kit::{
    budget::Budget,
    client::Client,
    plan::{Plan, PlanKind},
    rpc::Rpc,
    solana::{find_program_address, pubkey, Keypair},
    topup::TopUp,
};

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.trim().is_empty())
}

fn need(name: &str) -> Result<String> {
    env(name).ok_or_else(|| anyhow!("{name} is not set"))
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
    let rollup_for = |key: Option<Keypair>| {
        let (l1, door) = (l1.clone(), door.clone());
        async move {
            Ok::<_, anyhow::Error>(match (door, key) {
                (Some(door), Some(key)) => Arc::new(net::door_rpc(&door, &key).await.with_context(|| format!("logging in to the private rollup at {door}"))?),
                (Some(_), None) => bail!("the private rollup's door needs a local key to sign its login: a Privy wallet cannot yet"),
                (None, _) => l1,
            })
        }
    };
    let reveal_secs = if config.bid_mode == bid_mode::COMMIT_REVEAL { config.reveal_secs } else { 0 };

    match role.as_str() {
        "seller" => {
            let wallet = match (env("PRIVY_APP_ID"), env("PRIVY_APP_SECRET"), env("PRIVY_WALLET_ID"), env("PRIVY_WALLET_ADDRESS")) {
                (Some(id), Some(secret), Some(wallet), Some(address)) => Wallet::Privy(Privy::new(&id, &secret, &wallet, pubkey(&address)?)?),
                _ => Wallet::Local(Keypair::from_json(&need("AGENT_KEYPAIR_JSON").context("no Privy wallet is configured")?)?),
            };
            let reporter_key = env("REPORTER_KEYPAIR_JSON").map(|json| Keypair::from_json(&json)).transpose()?;
            let reporter = match &reporter_key {
                Some(key) => Some((Wallet::Local(key.clone()), rollup_for(Some(key.clone())).await?)),
                None => None,
            };
            let rollup = rollup_for(match &wallet {
                Wallet::Local(key) => Some(key.clone()),
                Wallet::Privy(_) => None,
            })
            .await?;
            // Rollup mode: the program's fee payer pays every commit, and one
            // left with only its rent cannot commit at all. The reporter's key
            // tops it up from mainnet whenever it falls under the floor.
            let payer = match chain.validator {
                Some(_) => {
                    let sol = |name: &str, default: f64| -> Result<f64> {
                        Ok(env(name).map(|v| v.parse::<f64>()).transpose().with_context(|| format!("{name} is an amount of SOL"))?.unwrap_or(default))
                    };
                    let (floor, amount) = (sol("PAYER_FLOOR_SOL", 0.02)?, sol("PAYER_TOPUP_SOL", 0.05)?);
                    match &reporter_key {
                        Some(key) => {
                            let (tee, l1_url) = (need("TEE_RPC_URL")?, need("L1_RPC_URL")?);
                            let job = TopUp::new(&tee, &l1_url, &l1_url, key.clone(), chain.payer(), "broker fee payer".into(), floor, amount)?;
                            tokio::spawn(Arc::new(job).run(Duration::from_secs(60)));
                        }
                        None => tracing::warn!("rollup mode without REPORTER_KEYPAIR_JSON: nothing tops up the program's fee payer"),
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
            // CoinGecko through the Worker, which holds the real key: the
            // service token travels where the key would.
            let plan = Plan::from_vars(Some("pro"), Some(&token))?.with_base(&format!("{}/v1/cg", need("WORKER_URL")?.trim_end_matches('/')));
            let budget = Arc::new(Budget::from_env(PlanKind::Pro)?);
            let tokens: u32 = env("BROKER_MAX_TOKENS").and_then(|v| v.parse().ok()).unwrap_or(2);
            // Refuses to start when polling this many tokens would outrun the month's quota.
            budget.plan(&broker_agent::runner::polls(tokens))?;
            let model = match WorkersAi::from_env() {
                Some(model) => Some(Arc::new(model?)),
                None => {
                    tracing::warn!("no language model is configured: reasons are written by the rules and sentences are not parsed");
                    None
                }
            };
            let log = Arc::new(Log::open(env("BROKER_DB").unwrap_or_else(|| "broker.sqlite".into()))?);
            let api = Arc::new(Api {
                log: log.clone(),
                model: model.clone(),
                service_token: token,
                l1: l1.clone(),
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
            let (market, decimals, pools) = Seller::new_caches();
            Seller {
                chain,
                l1,
                rollup,
                wallet,
                reporter,
                coingecko: Client::new(plan, budget)?,
                network: "solana".into(),
                jupiter: env("JUPITER_API_URL").map(|url| Jupiter::new(&url)).transpose()?,
                model,
                log,
                swap_program: config.swap_program,
                reveal_secs,
                market,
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
                let rollup = rollup_for(Some(key.clone())).await?;
                bidders.push(Bidder::new(chain, l1.clone(), rollup, key, kind));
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
            let rollup = rollup_for(Some(key.clone())).await?;
            Bidder::new(chain, l1, rollup, key, kind).run().await
        }
        other => bail!("unknown role {other}: seller, buyer or house"),
    }
}
