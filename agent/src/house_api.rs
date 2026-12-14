//! The house service's HTTP API (`BROKER_BUYER_API_ADDR`): `/healthz`,
//! `/status`, and `POST /faucet` behind the service token. The contract is
//! `agent/API.md`.
//!
//! `/status` is open. What an address holds is read from the chain at most
//! once a minute however often it is asked.

use std::{
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use feed_kit::{
    cache::Cache,
    now_s,
    rpc::Rpc,
    solana::{b58, Pubkey},
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    api::{authorised, browser_json, refuse, Reply, BUILD_SHA},
    bidder::BidderStatus,
    caps::{day_start, DAY},
    chain::{ata, Chain},
    faucet::{self, Faucet},
    net, orca,
};

/// Under this a bidder is reported as low.
pub const HOUSE_LOW_LAMPORTS: u64 = 20_000_000;
/// How long a balance read from the chain is served.
const BALANCE_TTL: Duration = Duration::from_secs(60);

/// What the house is set up to do.
#[derive(Clone, Copy, Debug)]
pub struct HouseInfo {
    /// `HOUSE_AGENT`.
    pub agent: Pubkey,
    /// `HOUSE_RESALE`.
    pub resale: bool,
    /// `HOUSE_INVENTORY_CAP`.
    pub inventory_cap: u64,
}

pub struct HouseApi {
    /// `house` or `buyer`.
    pub role: &'static str,
    pub chain: Chain,
    pub cluster: &'static str,
    /// `WORKER_SERVICE_TOKEN`; empty authorises nobody.
    pub service_token: String,
    pub l1: Arc<Rpc>,
    /// The loops of this process: a name for `addresses`, the key, its status.
    pub bidders: Vec<(String, Pubkey, Arc<BidderStatus>)>,
    pub tick_seconds: u64,
    pub house: Option<HouseInfo>,
    /// `BROKER_MARKETS_JSON`, when set: the tokens whose balances are shown.
    pub markets: Vec<orca::Market>,
    pub faucet: Option<Arc<Faucet>>,
    /// Lamports by wallet and atoms by token account.
    pub balances: Cache<Pubkey, u64>,
}

impl HouseApi {
    pub fn balances() -> Cache<Pubkey, u64> {
        Cache::new(BALANCE_TTL)
    }

    /// A wallet's lamports or a token account's atoms, at most a minute
    /// old; `None` when the chain could not be read.
    async fn held(&self, key: &Pubkey, token_account: bool) -> Option<u64> {
        if let Some(known) = self.balances.get(key) {
            return Some(known);
        }
        let read = if token_account { net::token_balance(&self.l1, key).await } else { net::balance(&self.l1, key).await };
        let amount = read.ok()?;
        self.balances.insert(*key, amount);
        Some(amount)
    }

    /// One wallet of `/status.addresses`.
    async fn address(&self, wallet: &Pubkey, low_under: u64, tokens: &[(Pubkey, &str)]) -> Value {
        let lamports = self.held(wallet, false).await;
        let mut held = vec![];
        for (mint, symbol) in tokens {
            held.push(json!({"mint": b58(mint), "symbol": symbol, "atoms": self.held(&ata(wallet, mint), true).await}));
        }
        json!({
            "address": b58(wallet),
            "lamports": lamports,
            "low_sol": lamports.is_some_and(|lamports| lamports < low_under),
            "usdc_atoms": self.held(&ata(wallet, &self.chain.usdc_mint), true).await,
            "tokens": held,
        })
    }

    /// The faucet's part of `/status`, and its wallet's.
    async fn faucet_status(&self, faucet: &Faucet, now: i64) -> (Value, Value) {
        let me = faucet.key.pubkey();
        let wallet = self.address(&me, faucet::LOW_SOL_LAMPORTS, &[(faucet.token_mint, faucet.token_symbol.as_str())]).await;
        let used = faucet.ledger.used(now).ok();
        // What `/faucet` would say to a new address right now.
        let held = (wallet["lamports"].as_u64(), wallet["tokens"][0]["atoms"].as_u64(), wallet["usdc_atoms"].as_u64());
        let short = match held {
            (Some(lamports), Some(tokens), Some(usdc)) => faucet.short((lamports, tokens, usdc)),
            _ => None,
        };
        let closed = faucet.ledger.closed(now, &faucet.caps).ok().flatten().or(short);
        let status = json!({
            "token_mint": b58(&faucet.token_mint),
            "token_symbol": faucet.token_symbol,
            "kit": {"sol_lamports": faucet.kit.sol_lamports, "token_atoms": faucet.kit.token_atoms, "usdc_atoms": faucet.kit.usdc_atoms},
            "kits": {
                "per_day": {"cap": faucet.caps.per_day, "used": used.map(|used| used.today), "resets_at": day_start(now) + DAY},
                "per_hour": {"cap": faucet.caps.per_hour, "used": used.map(|used| used.this_hour)},
                "total": used.map(|used| used.total),
            },
            "available": closed.is_none(),
            "unavailable": closed.map(|refusal| refusal.sentence()),
        });
        (status, wallet)
    }

    /// The body of `/status` at `now`.
    pub async fn status_body(&self, now: i64) -> Value {
        let tokens: Vec<(Pubkey, &str)> = self.markets.iter().map(|market| (market.mint, market.symbol.as_str())).collect();
        let mut addresses = serde_json::Map::new();
        for (name, key, _) in &self.bidders {
            addresses.insert(name.clone(), self.address(key, HOUSE_LOW_LAMPORTS, &tokens).await);
        }
        let mut faucet_status = Value::Null;
        if let Some(faucet) = &self.faucet {
            let (status, wallet) = self.faucet_status(faucet, now).await;
            faucet_status = status;
            addresses.insert("faucet".into(), wallet);
        } else if self.role == "house" {
            addresses.insert("faucet".into(), Value::Null);
        }
        let low_sol = addresses.values().any(|wallet| wallet["low_sol"] == true);
        // The loop that looked longest ago speaks for the process.
        let ticks = || self.bidders.iter().map(|(_, _, status)| status.last_tick_at.load(Ordering::Relaxed));
        let last_tick_at = ticks().min().filter(|at| *at > 0);
        let bids_open: u64 = self.bidders.iter().map(|(_, _, status)| status.bids_open.load(Ordering::Relaxed)).sum();
        json!({
            "role": self.role,
            "program": b58(&self.chain.program),
            "cluster": self.cluster,
            "mode": if self.chain.validator.is_some() { "rollup" } else { "local" },
            "build_sha": BUILD_SHA,
            "usdc_mint": b58(&self.chain.usdc_mint),
            "addresses": addresses,
            "low_sol": low_sol,
            "last_tick_at": last_tick_at,
            "tick_seconds": self.tick_seconds,
            "house": self.house.map(|house| json!({
                "agent": b58(&house.agent),
                "resale": house.resale,
                "inventory_cap": house.inventory_cap,
                "bids_open": bids_open,
            })),
            "faucet": faucet_status,
        })
    }
}

async fn status(State(api): State<Arc<HouseApi>>) -> Json<Value> {
    browser_json(api.status_body(now_s() as i64).await)
}

#[derive(Deserialize)]
struct FaucetBody {
    address: String,
}

/// The answer to `POST /faucet` for what the faucet did.
pub fn faucet_reply(faucet: &Faucet, address: &str, given: Result<String, faucet::Refusal>) -> Reply {
    match given {
        Ok(signature) => (
            StatusCode::OK,
            browser_json(json!({
                "signature": signature,
                "address": address.trim(),
                "kit": {
                    "sol_lamports": faucet.kit.sol_lamports,
                    "token_mint": b58(&faucet.token_mint),
                    "token_atoms": faucet.kit.token_atoms,
                    "usdc_mint": b58(&faucet.usdc_mint),
                    "usdc_atoms": faucet.kit.usdc_atoms,
                },
            })),
        ),
        Err(refusal) => {
            let mut body = json!({"error": refusal.sentence(), "reason": refusal.reason()});
            match &refusal {
                faucet::Refusal::HourlyCap { retry_at } | faucet::Refusal::DailyCap { retry_at } => body["retry_at"] = json!(retry_at),
                faucet::Refusal::Unconfirmed { signature } => body["signature"] = json!(signature),
                _ => {}
            }
            (StatusCode::from_u16(refusal.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), Json(body))
        }
    }
}

/// `POST /faucet {address}` (service token): one starter kit, once per address.
async fn give(State(api): State<Arc<HouseApi>>, headers: HeaderMap, Json(body): Json<FaucetBody>) -> Reply {
    let presented = headers.get("x-service-token").and_then(|value| value.to_str().ok());
    if !authorised(presented, &api.service_token) {
        return refuse(StatusCode::UNAUTHORIZED, "unauthorised");
    }
    let Some(faucet) = &api.faucet else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "This service has no faucet.", "reason": "not_configured"})),
        );
    };
    // `/status` shows the faucet's balances up to a minute late; the faucet
    // itself reads them afresh before every kit.
    let given = faucet.give(&body.address, now_s() as i64).await;
    faucet_reply(faucet, &body.address, given)
}

pub fn router(api: Arc<HouseApi>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/status", get(status))
        .route("/faucet", post(give))
        .with_state(api)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::faucet::{Kit, KitCaps, Ledger, Refusal};
    use crate::net::tests::mock_rpc;
    use feed_kit::solana::Keypair;

    const NOW: i64 = 1_797_249_600;
    const MINT: Pubkey = [3; 32];
    const USDC: Pubkey = [4; 32];
    const AGENT: Pubkey = [6; 32];

    /// A house (and optionally a faucet) on an RPC where every wallet holds
    /// 30,000,000 lamports and every token account 7,000,000 atoms.
    async fn house(with_faucet: bool) -> (HouseApi, Arc<std::sync::Mutex<Vec<Value>>>) {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let (url, seen) = mock_rpc(|method, _| match method {
            "getBalance" => Ok(json!({"value": 30_000_000})),
            "getMultipleAccounts" => {
                let mut data = vec![0u8; 165];
                data[64..72].copy_from_slice(&7_000_000u64.to_le_bytes());
                Ok(json!({"value": [{"data": [STANDARD.encode(data), "base64"]}]}))
            }
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let l1 = Arc::new(Rpc::new(&url).unwrap());
        let status = Arc::new(BidderStatus::default());
        status.last_tick_at.store(NOW - 4, Ordering::Relaxed);
        status.bids_open.store(1, Ordering::Relaxed);
        let faucet = with_faucet.then(|| {
            Arc::new(Faucet {
                key: Keypair::from_seed(&[7; 32]),
                l1: l1.clone(),
                ledger: Ledger::in_memory().unwrap(),
                kit: Kit {
                    sol_lamports: 4_000_000,
                    token_atoms: 5_000_000,
                    usdc_atoms: 80_000,
                },
                caps: KitCaps { per_day: 8, per_hour: 2 },
                token_mint: MINT,
                token_symbol: "devSAMO".into(),
                usdc_mint: USDC,
                own: vec![],
            })
        });
        let api = HouseApi {
            role: "house",
            chain: Chain {
                program: [7; 32],
                validator: None,
                usdc_mint: USDC,
            },
            cluster: "devnet",
            service_token: "token".into(),
            l1,
            bidders: vec![("house".into(), [1; 32], status)],
            tick_seconds: 15,
            house: Some(HouseInfo {
                agent: AGENT,
                resale: false,
                inventory_cap: 100_000_000_000,
            }),
            markets: vec![orca::Market {
                mint: MINT,
                symbol: "devSAMO".into(),
                name: "Orca devnet SAMO".into(),
                pool: [5; 32],
            }],
            faucet,
            balances: HouseApi::balances(),
        };
        (api, seen)
    }

    /// The shape `agent/API.md` promises, field for field.
    #[tokio::test]
    async fn the_house_status_has_the_documented_shape() {
        let (api, seen) = house(true).await;
        let faucet = api.faucet.clone().unwrap();
        let tokens = json!([{"mint": b58(&MINT), "symbol": "devSAMO", "atoms": 7_000_000}]);
        let body = api.status_body(NOW).await;
        assert_eq!(
            body,
            json!({
                "role": "house",
                "program": b58(&[7; 32]),
                "cluster": "devnet",
                "mode": "local",
                "build_sha": BUILD_SHA,
                "usdc_mint": b58(&USDC),
                "addresses": {
                    "house": {"address": b58(&[1; 32]), "lamports": 30_000_000, "low_sol": false, "usdc_atoms": 7_000_000, "tokens": tokens},
                    // Under 0.05 SOL the faucet is low, though it still gives kits down to 0.02.
                    "faucet": {"address": b58(&faucet.key.pubkey()), "lamports": 30_000_000, "low_sol": true, "usdc_atoms": 7_000_000, "tokens": tokens},
                },
                "low_sol": true,
                "last_tick_at": NOW - 4,
                "tick_seconds": 15,
                "house": {"agent": b58(&AGENT), "resale": false, "inventory_cap": 100_000_000_000u64, "bids_open": 1},
                "faucet": {
                    "token_mint": b58(&MINT),
                    "token_symbol": "devSAMO",
                    "kit": {"sol_lamports": 4_000_000, "token_atoms": 5_000_000, "usdc_atoms": 80_000},
                    "kits": {
                        "per_day": {"cap": 8, "used": 0, "resets_at": 1_797_292_800},
                        "per_hour": {"cap": 2, "used": 0},
                        "total": 0,
                    },
                    "available": true,
                    "unavailable": null,
                },
            })
        );
        // Asked again within the minute: nothing more is read from the chain.
        let asked = seen.lock().unwrap().len();
        assert_eq!(api.status_body(NOW + 1).await["addresses"], body["addresses"]);
        assert_eq!(seen.lock().unwrap().len(), asked);

        // Two kits this hour: the status says what `/faucet` would.
        faucet.ledger.reserve("a", NOW, &faucet.caps).unwrap();
        faucet.ledger.reserve("b", NOW, &faucet.caps).unwrap();
        let full = api.status_body(NOW + 2).await;
        assert_eq!(full["faucet"]["kits"], json!({"per_day": {"cap": 8, "used": 2, "resets_at": 1_797_292_800}, "per_hour": {"cap": 2, "used": 2}, "total": 2}));
        assert_eq!(full["faucet"]["available"], false);
        assert_eq!(full["faucet"]["unavailable"], Refusal::HourlyCap { retry_at: 0 }.sentence());

        // Without a faucet key both of its parts are null; a loop that never ticked has no time.
        let (bare, _) = house(false).await;
        bare.bidders[0].2.last_tick_at.store(0, Ordering::Relaxed);
        let body = bare.status_body(NOW).await;
        assert_eq!((body["faucet"].clone(), body["addresses"]["faucet"].clone(), body["last_tick_at"].clone()), (Value::Null, Value::Null, Value::Null));
        assert_eq!(body["low_sol"], false);
    }

    #[tokio::test]
    async fn the_faucet_route_needs_the_token_and_says_why_it_refuses() {
        let (api, _) = house(false).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(Arc::new(api))).await.unwrap() });
        let http = reqwest::Client::new();
        let ask = |token: Option<&str>| {
            let mut request = http.post(format!("{origin}/faucet")).json(&json!({"address": b58(&[2; 32])}));
            if let Some(token) = token {
                request = request.header("x-service-token", token);
            }
            async move { request.send().await.unwrap() }
        };
        assert_eq!(ask(None).await.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(ask(Some("wrong")).await.status(), StatusCode::UNAUTHORIZED);
        // The token is right and this process has no faucet key.
        let refused = ask(Some("token")).await;
        assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(refused.json::<Value>().await.unwrap()["reason"], "not_configured");
        assert_eq!(http.get(format!("{origin}/healthz")).send().await.unwrap().text().await.unwrap(), "ok");
        assert_eq!(http.get(format!("{origin}/status")).send().await.unwrap().status(), StatusCode::OK);

        // Every refusal travels with its status, its code and a sentence.
        let (with_faucet, _) = house(true).await;
        let faucet = with_faucet.faucet.unwrap();
        let reply = |given| {
            let (status, Json(body)) = faucet_reply(&faucet, " visitor ", given);
            (status.as_u16(), body)
        };
        let (status, body) = reply(Ok("5ig".to_string()));
        assert_eq!(status, 200);
        assert_eq!(
            body,
            json!({"signature": "5ig", "address": "visitor", "kit": {
                "sol_lamports": 4_000_000, "token_mint": b58(&MINT), "token_atoms": 5_000_000, "usdc_mint": b58(&USDC), "usdc_atoms": 80_000,
            }})
        );
        for (refusal, status, reason) in [
            (Refusal::BadAddress, 400, "bad_address"),
            (Refusal::AlreadyServed, 429, "already_served"),
            (Refusal::HourlyCap { retry_at: 77 }, 429, "hourly_cap"),
            (Refusal::DailyCap { retry_at: 88 }, 429, "daily_cap"),
            (Refusal::SendRefused, 502, "send_refused"),
            (Refusal::LowSol, 503, "low_sol"),
            (Refusal::LowTokens, 503, "low_tokens"),
            (Refusal::Unconfirmed { signature: "5ig".into() }, 504, "unconfirmed"),
            (Refusal::Records, 500, "internal"),
        ] {
            let (code, body) = reply(Err(refusal.clone()));
            assert_eq!((code, body["reason"].as_str()), (status, Some(reason)), "{refusal:?}");
            assert_eq!(body["error"], refusal.sentence());
        }
        assert_eq!(reply(Err(Refusal::HourlyCap { retry_at: 77 })).1["retry_at"], 77);
        assert_eq!(reply(Err(Refusal::DailyCap { retry_at: 88 })).1["retry_at"], 88);
        assert_eq!(reply(Err(Refusal::Unconfirmed { signature: "5ig".into() })).1["signature"], "5ig");
        assert!(reply(Err(Refusal::LowSol)).1.get("retry_at").is_none());
    }
}
