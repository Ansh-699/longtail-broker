//! The seller's HTTP API (`BROKER_API_ADDR`). The contract, route by route
//! and field by field, is `agent/API.md`; the Worker and the web app are
//! written against that file.
//!
//! `/healthz`, `/status` and `/markets` are open: what they say is on chain
//! or public anyway, and they are served from what the loop last read, so
//! asking costs no RPC call. Everything else needs the service token.

use std::{sync::Arc, time::Duration};

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use broker::state::Mandate;
use feed_kit::{
    cache::Cache,
    now_s,
    rpc::Rpc,
    solana::{b58, pubkey, Pubkey},
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    caps::{day_start, SellerCaps, DAY},
    chain::{read, Chain},
    llm::{self, LanguageModel, Problem, TokenInfo},
    log::Log,
    net, orca,
    report::{report, Totals},
    runner::{MarketView, SellerState, SharedState, VenueKind, TICK},
    trail,
};

/// The commit the binary was built from: `BROKER_BUILD_SHA` in the
/// environment of `cargo build`, else `unknown`.
pub const BUILD_SHA: &str = match option_env!("BROKER_BUILD_SHA") {
    Some(sha) => sha,
    None => "unknown",
};
/// Under this the reporter is reported as low: a thousand fees.
pub const REPORTER_LOW_LAMPORTS: u64 = 5_000_000;
/// How long a mandate's finished trail is served without asking the chain again.
pub const TRAIL_TTL: Duration = Duration::from_secs(15);
/// Points of the report's price line.
const LINE_POINTS: usize = 240;

pub struct Api {
    pub log: Arc<Log>,
    pub model: Option<Arc<LanguageModel>>,
    /// `WORKER_SERVICE_TOKEN`.
    pub service_token: String,
    pub l1: Arc<Rpc>,
    pub chain: Chain,
    pub reveal_secs: u32,
    /// Rollup mode: the program's delegated fee payer, whose rollup balance
    /// `/status` reports. `None` in local mode, where nothing is committed.
    pub payer: Option<PayerWatch>,
    /// `devnet`, `mainnet-beta`, `testnet` or `unknown`, from the genesis hash.
    pub cluster: &'static str,
    pub agent: Pubkey,
    pub reporter: Option<Pubkey>,
    pub venue: VenueKind,
    /// `BROKER_MARKETS_JSON`; empty unless the venue is Orca.
    pub markets: Vec<orca::Market>,
    pub caps: SellerCaps,
    /// What the seller's loop last read.
    pub state: SharedState,
    /// Decoded transactions by signature, for the trails.
    pub trail_seen: Cache<String, Value>,
    /// Finished trails by mandate, for [`TRAIL_TTL`].
    pub trails: Cache<String, Value>,
}

impl Api {
    /// The two caches of the trail route.
    pub fn trail_caches() -> (Cache<String, Value>, Cache<String, Value>) {
        (Cache::new(Duration::from_secs(24 * 3600)), Cache::new(TRAIL_TTL))
    }
}

/// The program's fee payer (`["payer"]`) as `/status` watches it.
pub struct PayerWatch {
    pub rollup: Arc<Rpc>,
    pub address: Pubkey,
    /// Below this many lamports in the rollup the top-up job sends more.
    pub floor: u64,
}

/// The payer's part of `/status`. `low` means commits may soon fail with
/// `InsufficientFundsForRent`; the top-up job should already be on it.
pub fn payer_status(address: &Pubkey, lamports: Result<u64, String>, floor: u64) -> Value {
    match lamports {
        Ok(lamports) => json!({
            "address": b58(address),
            "rollup_lamports": lamports,
            "floor_lamports": floor,
            "low": lamports < floor,
        }),
        Err(error) => json!({
            "address": b58(address),
            "rollup_lamports": null,
            "floor_lamports": floor,
            "error": error,
        }),
    }
}

/// True when the caller presented the configured token. An unset token
/// authorises nobody.
pub fn authorised(presented: Option<&str>, token: &str) -> bool {
    let Some(presented) = presented else { return false };
    // Compare every byte whatever the first difference is.
    !token.is_empty()
        && presented.len() == token.len()
        && presented.bytes().zip(token.bytes()).fold(0, |acc, (a, b)| acc | (a ^ b)) == 0
}

pub(crate) type Reply = (StatusCode, Json<Value>);

pub(crate) fn refuse(status: StatusCode, message: &str) -> Reply {
    (status, Json(json!({"error": message})))
}

fn check(headers: &HeaderMap, api: &Api) -> Result<(), Reply> {
    let presented = headers.get("x-service-token").and_then(|v| v.to_str().ok());
    if authorised(presented, &api.service_token) {
        Ok(())
    } else {
        Err(refuse(StatusCode::UNAUTHORIZED, "unauthorised"))
    }
}

/// Keep large token quantities exact through JSON.parse in the browser.
pub(crate) fn browser_json(mut value: Value) -> Json<Value> {
    fn exact(v: &mut Value) {
        match v {
            Value::Object(map) => map.values_mut().for_each(exact),
            Value::Array(items) => items.iter_mut().for_each(exact),
            Value::Number(n) if n.as_u64().is_some_and(|a| a >= 1 << 53) => *v = Value::String(n.to_string()),
            _ => {}
        }
    }
    exact(&mut value);
    Json(value)
}

/// The body of a parse answer: the form to confirm, or what to fix.
pub fn parse_reply(result: Result<llm::Form, Vec<Problem>>) -> Reply {
    match result {
        Ok(form) => (StatusCode::OK, browser_json(json!({"form": form}))),
        Err(problems) => (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"problems": problems}))),
    }
}

#[derive(Deserialize)]
struct ParseBody {
    text: String,
    mint: String,
    decimals: u32,
}

async fn parse(State(api): State<Arc<Api>>, headers: HeaderMap, Json(body): Json<ParseBody>) -> Reply {
    if let Err(reply) = check(&headers, &api) {
        return reply;
    }
    let Some(model) = &api.model else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "no language model is configured; fill the form by hand");
    };
    if body.text.len() > 2_000 || body.decimals > 18 {
        return refuse(StatusCode::BAD_REQUEST, "the instruction is too long or the token is not a normal one");
    }
    let token = TokenInfo {
        decimals: body.decimals,
        usdc_mint: api.chain.usdc_mint,
        reveal_secs: api.reveal_secs,
    };
    match llm::parse_mandate(model.as_ref(), &body.text, &body.mint, &token, now_s() as i64).await {
        Ok(result) => parse_reply(result),
        Err(error) => {
            tracing::warn!("parse: {error:#}");
            refuse(StatusCode::BAD_GATEWAY, "the language model did not return a form; fill it by hand")
        }
    }
}

async fn decisions(State(api): State<Arc<Api>>, headers: HeaderMap, Path(mandate): Path<String>) -> Reply {
    if let Err(reply) = check(&headers, &api) {
        return reply;
    }
    match api.log.for_mandate(&mandate, now_s() as i64) {
        Ok(rows) => (StatusCode::OK, browser_json(json!({"decisions": rows}))),
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "the decision log could not be read"),
    }
}

async fn mandate_report(State(api): State<Arc<Api>>, headers: HeaderMap, Path(mandate): Path<String>) -> Reply {
    if let Err(reply) = check(&headers, &api) {
        return reply;
    }
    let Ok(key) = pubkey(&mandate) else {
        return refuse(StatusCode::BAD_REQUEST, "not a mandate address");
    };
    let m = match mandate_at(&api, &key).await {
        Ok(m) => m,
        Err(reply) => return reply,
    };
    let totals = Totals {
        qty_total: m.qty_total,
        qty_sold: m.qty_sold,
        proceeds: m.proceeds,
    };
    let now = now_s() as i64;
    match api.log.for_mandate(&mandate, now) {
        Ok(rows) => {
            // What each slice paid, from its own transaction: the rows' figures can be wrong.
            let paid = trail::slice_proceeds(&api.l1, &api.chain, &key, &rows, &api.trail_seen).await;
            let mut report = report(&totals, &rows, &paid);
            // The pool's price from the mandate's first decision to its
            // last, or to now while the agent still works on it.
            if let (Some(first), Some(last)) = (rows.first(), rows.last()) {
                let until = if last.kind == "done" { last.ts } else { now };
                report.line = api.log.samples(&b58(&m.mint), first.ts, until, LINE_POINTS).unwrap_or_default();
            }
            (StatusCode::OK, browser_json(json!({"report": report})))
        }
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "the decision log could not be read"),
    }
}

/// The program's mandate at `key`, or the refusal to answer with.
async fn mandate_at(api: &Api, key: &Pubkey) -> Result<Mandate, Reply> {
    match net::info(&api.l1, key).await {
        Ok(Some((owner, data))) if owner == api.chain.program => {
            read::<Mandate>(&data).map_err(|_| refuse(StatusCode::NOT_FOUND, "no such mandate"))
        }
        Ok(_) => Err(refuse(StatusCode::NOT_FOUND, "no such mandate")),
        Err(_) => Err(refuse(StatusCode::BAD_GATEWAY, "the chain could not be read")),
    }
}

/// `GET /mandates/{mandate}/trail`: the mandate's transactions, read from
/// the chain and decoded here.
async fn mandate_trail(State(api): State<Arc<Api>>, headers: HeaderMap, Path(mandate): Path<String>) -> Reply {
    if let Err(reply) = check(&headers, &api) {
        return reply;
    }
    let Ok(key) = pubkey(&mandate) else {
        return refuse(StatusCode::BAD_REQUEST, "not a mandate address");
    };
    let mandate = b58(&key);
    if let Some(kept) = api.trails.get(&mandate) {
        return (StatusCode::OK, browser_json(kept));
    }
    let m = match mandate_at(&api, &key).await {
        Ok(m) => m,
        Err(reply) => return reply,
    };
    api.trail_seen.purge();
    match trail::read(&api.l1, &api.chain, &key, m.listings, &api.trail_seen).await {
        Ok(body) => {
            // A trail still filling in is asked for again; a whole one is kept.
            if body["pending"] == 0 {
                api.trails.insert(mandate, body.clone());
            }
            (StatusCode::OK, browser_json(body))
        }
        Err(error) => {
            tracing::warn!("trail of {mandate}: {error:#}");
            refuse(StatusCode::BAD_GATEWAY, "the chain could not be read")
        }
    }
}

#[derive(Deserialize)]
struct ActivityQuery {
    limit: Option<String>,
}

/// `GET /activity?limit=`: the latest decisions of every mandate, newest first.
async fn activity(State(api): State<Arc<Api>>, headers: HeaderMap, Query(query): Query<ActivityQuery>) -> Reply {
    if let Err(reply) = check(&headers, &api) {
        return reply;
    }
    let limit = match query.limit.as_deref().map(str::parse::<usize>) {
        None => 50,
        Some(Ok(limit)) => limit,
        Some(Err(_)) => return refuse(StatusCode::BAD_REQUEST, "limit is a whole number from 1 to 200"),
    };
    match api.log.recent(limit, now_s() as i64) {
        Ok(rows) => (StatusCode::OK, browser_json(json!({"decisions": rows}))),
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "the decision log could not be read"),
    }
}

/// One address of `/status`: what it holds, and whether that is `low`.
pub fn address_status(address: &Pubkey, lamports: Option<u64>, low: impl Fn(u64) -> bool) -> Value {
    json!({"address": b58(address), "lamports": lamports, "low_sol": lamports.is_some_and(low)})
}

/// One market of `/status` and `/markets`: its configuration, the last
/// measurement that succeeded, and why the latest one failed if it did.
pub fn market_status(market: &orca::Market, view: Option<&MarketView>) -> Value {
    let view = view.copied().unwrap_or_default();
    let last = view.last;
    json!({
        "mint": b58(&market.mint),
        "symbol": market.symbol,
        "name": market.name,
        "pool": b58(&market.pool),
        "decimals": view.decimals,
        "measured_at": last.map(|(_, _, at)| at),
        "mid_px": last.map(|(measured, _, _)| measured.mid_px),
        "r_token": last.map(|(measured, _, _)| measured.pool.r_token),
        "r_usdc": last.map(|(measured, _, _)| measured.pool.r_usdc),
        "fee_bps": last.map(|(measured, _, _)| measured.pool.fee_bps),
        "net_buy_qty": last.map(|(_, net_buy, _)| net_buy),
        "error": view.error,
    })
}

impl Api {
    fn markets_status(&self, state: &SellerState) -> Vec<Value> {
        self.markets.iter().map(|market| market_status(market, state.markets.get(&market.mint))).collect()
    }

    /// The body of `/status` at `now`, with the rollup payer's part given.
    pub fn status_body(&self, now: i64, payer: Value) -> anyhow::Result<Value> {
        let (live, today) = (self.log.live_listings()?, self.log.listings_since(day_start(now))?);
        let state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let reserve = self.caps.min_sol_lamports;
        let agent = address_status(&self.agent, state.agent_lamports, |held| held <= reserve);
        let reporter = match &self.reporter {
            Some(key) => address_status(key, state.reporter_lamports, |held| held < REPORTER_LOW_LAMPORTS),
            None => Value::Null,
        };
        let low_sol = agent["low_sol"] == true || reporter["low_sol"] == true;
        Ok(json!({
            "role": "seller",
            "program": b58(&self.chain.program),
            "cluster": self.cluster,
            "mode": if self.chain.validator.is_some() { "rollup" } else { "local" },
            "build_sha": BUILD_SHA,
            "usdc_mint": b58(&self.chain.usdc_mint),
            "addresses": {"agent": agent, "reporter": reporter},
            "low_sol": low_sol,
            "venue": self.venue.name(),
            "venue_name": if self.venue == VenueKind::Orca { orca::VENUE_NAME } else { self.venue.name() },
            "markets": self.markets_status(&state),
            "last_tick_at": state.last_tick_at,
            "tick_seconds": TICK.as_secs(),
            "mandates_live": state.mandates_live,
            "listings_live": live,
            "caps": {
                "live_listings": {"cap": self.caps.max_live_listings, "used": live},
                "listings_per_day": {"cap": self.caps.listings_per_day, "used": today, "resets_at": day_start(now) + DAY},
                "min_mandate_usdc_atoms": self.caps.min_mandate_usdc_atoms,
                "min_sol_lamports": reserve,
            },
            "payer": payer,
        }))
    }
}

/// `GET /status` (no token: everything in it is on chain anyway).
async fn status(State(api): State<Arc<Api>>) -> Reply {
    let payer = match &api.payer {
        Some(watch) => {
            let lamports = net::balance(&watch.rollup, &watch.address).await.map_err(|error| format!("{error:#}"));
            payer_status(&watch.address, lamports, watch.floor)
        }
        None => Value::Null,
    };
    match api.status_body(now_s() as i64, payer) {
        Ok(body) => (StatusCode::OK, browser_json(body)),
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "the agent's records could not be read"),
    }
}

/// `GET /markets` (no token): the configured markets as last measured.
async fn markets(State(api): State<Arc<Api>>) -> Json<Value> {
    let state = api.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    browser_json(json!({
        "venue": api.venue.name(),
        "venue_name": if api.venue == VenueKind::Orca { orca::VENUE_NAME } else { api.venue.name() },
        "usdc_mint": b58(&api.chain.usdc_mint),
        "markets": api.markets_status(&state),
    }))
}

pub fn router(api: Arc<Api>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/status", get(status))
        .route("/markets", get(markets))
        .route("/activity", get(activity))
        .route("/parse", post(parse))
        .route("/mandates/{mandate}/decisions", get(decisions))
        .route("/mandates/{mandate}/report", get(mandate_report))
        .route("/mandates/{mandate}/trail", get(mandate_trail))
        .with_state(api)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_configured_token_opens_the_api() {
        assert!(authorised(Some("s3cret-token"), "s3cret-token"));
        assert!(!authorised(Some("s3cret-tokem"), "s3cret-token"));
        assert!(!authorised(Some("s3cret"), "s3cret-token"));
        assert!(!authorised(Some("s3cret-token-and-more"), "s3cret-token"));
        assert!(!authorised(None, "s3cret-token"));
        assert!(!authorised(Some(""), "s3cret-token"));
        // A service started without a token lets nobody in, not everybody.
        assert!(!authorised(Some(""), ""));
        assert!(!authorised(None, ""));
    }

    #[test]
    fn the_status_says_when_the_payer_runs_low() {
        let payer = [7u8; 32];
        let body = payer_status(&payer, Ok(19_999_999), 20_000_000);
        assert_eq!(body["low"], true);
        assert_eq!(body["rollup_lamports"], 19_999_999);
        assert_eq!(body["floor_lamports"], 20_000_000);
        assert_eq!(body["address"], b58(&payer));
        assert_eq!(payer_status(&payer, Ok(20_000_000), 20_000_000)["low"], false);
        // An unreadable balance is reported as such, never as zero or as fine.
        let body = payer_status(&payer, Err("the rollup did not answer".into()), 20_000_000);
        assert!(body["rollup_lamports"].is_null() && body.get("low").is_none());
        assert_eq!(body["error"], "the rollup did not answer");
    }

    /// A JSON-RPC endpoint on a local port that answers `getBalance` with
    /// `lamports` and refuses everything else.
    async fn rollup_answering(lamports: u64) -> Arc<Rpc> {
        let mock = Router::new().route(
            "/",
            post(move |Json(body): Json<Value>| async move {
                match body["method"].as_str() {
                    Some("getBalance") => Json(json!({"jsonrpc": "2.0", "id": body["id"], "result": {"context": {"slot": 1}, "value": lamports}})),
                    _ => Json(json!({"jsonrpc": "2.0", "id": body["id"], "error": {"code": -32601, "message": "not here"}})),
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        Arc::new(Rpc::new(&url).unwrap())
    }

    const AGENT: Pubkey = [1; 32];
    const REPORTER: Pubkey = [2; 32];
    const MINT: Pubkey = [3; 32];
    const POOL: Pubkey = [4; 32];
    const USDC: Pubkey = [5; 32];
    const PROGRAM: Pubkey = [7; 32];

    fn api(rpc: Arc<Rpc>, payer: Option<PayerWatch>) -> Api {
        let (trail_seen, trails) = Api::trail_caches();
        Api {
            log: Arc::new(Log::in_memory().unwrap()),
            model: None,
            service_token: "token".into(),
            l1: rpc,
            chain: Chain {
                program: PROGRAM,
                validator: payer.is_some().then_some([8; 32]),
                usdc_mint: USDC,
            },
            reveal_secs: 0,
            payer,
            cluster: "devnet",
            agent: AGENT,
            reporter: Some(REPORTER),
            venue: VenueKind::Orca,
            markets: vec![orca::Market {
                mint: MINT,
                symbol: "devSAMO".into(),
                name: "Orca devnet SAMO".into(),
                pool: POOL,
            }],
            caps: SellerCaps::default(),
            state: SharedState::default(),
            trail_seen,
            trails,
        }
    }

    #[tokio::test]
    async fn status_reads_the_payer_balance_in_the_rollup() {
        let rollup = rollup_answering(15_000_000).await;
        let watch = PayerWatch { rollup: rollup.clone(), address: [7; 32], floor: 20_000_000 };
        let (code, Json(body)) = status(State(Arc::new(api(rollup.clone(), Some(watch))))).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(body["mode"], "rollup");
        assert_eq!(body["payer"]["rollup_lamports"], 15_000_000);
        assert_eq!(body["payer"]["low"], true);
        // Local mode commits nothing and has no payer to watch.
        let (_, Json(body)) = status(State(Arc::new(api(rollup, None)))).await;
        assert_eq!((body["mode"].clone(), body["payer"].clone()), (json!("local"), Value::Null));
    }

    fn unused_rpc() -> Arc<Rpc> {
        Arc::new(Rpc::new("http://127.0.0.1:9").unwrap())
    }

    /// The shape `agent/API.md` promises, field for field.
    #[test]
    fn the_status_has_the_documented_shape_before_and_after_the_first_tick() {
        let api = api(unused_rpc(), None);
        let now = 1_797_243_000;
        let before = api.status_body(now, Value::Null).unwrap();
        assert_eq!(
            before,
            json!({
                "role": "seller",
                "program": b58(&PROGRAM),
                "cluster": "devnet",
                "mode": "local",
                "build_sha": BUILD_SHA,
                "usdc_mint": b58(&USDC),
                "addresses": {
                    "agent": {"address": b58(&AGENT), "lamports": null, "low_sol": false},
                    "reporter": {"address": b58(&REPORTER), "lamports": null, "low_sol": false},
                },
                "low_sol": false,
                "venue": "orca",
                "venue_name": "Orca Whirlpools",
                "markets": [{
                    "mint": b58(&MINT), "symbol": "devSAMO", "name": "Orca devnet SAMO", "pool": b58(&POOL),
                    "decimals": null, "measured_at": null, "mid_px": null, "r_token": null, "r_usdc": null,
                    "fee_bps": null, "net_buy_qty": null, "error": null,
                }],
                "last_tick_at": null,
                "tick_seconds": 15,
                "mandates_live": 0,
                "listings_live": 0,
                "caps": {
                    "live_listings": {"cap": 6, "used": 0},
                    "listings_per_day": {"cap": 20, "used": 0, "resets_at": 1_797_292_800},
                    "min_mandate_usdc_atoms": 50_000,
                    "min_sol_lamports": 50_000_000,
                },
                "payer": null,
            })
        );

        // A tick later: balances, a measurement, two listings made today, one still out.
        let measured = crate::depth::Measurement {
            pool: crate::rules::Pool { r_token: 31_290_000_000_000_000, r_usdc: 268_110_000_000, fee_bps: 20 },
            mid_px: 10_038,
            confidence: 0,
            pools: 1,
        };
        {
            let mut state = api.state.lock().unwrap();
            (state.last_tick_at, state.agent_lamports, state.reporter_lamports, state.mandates_live) = (Some(now - 3), Some(50_000_000), Some(4_999_999), 2);
            state.markets.insert(MINT, MarketView { decimals: Some(9), last: Some((measured, 7, now - 4)), error: Some("the RPC is rate limiting the agent (HTTP 429)") });
        }
        api.log.listing_seen("listing-1", "m", now - 100).unwrap();
        api.log.listing_seen("listing-2", "m", now - 50).unwrap();
        api.log.listing_seen("yesterday", "m", now - 2 * DAY).unwrap();
        api.log.listing_closed("listing-1").unwrap();
        api.log.listing_closed("yesterday").unwrap();
        let after = api.status_body(now, Value::Null).unwrap();
        // The reserve itself is low: at or under it nothing new is started.
        assert_eq!(after["addresses"]["agent"], json!({"address": b58(&AGENT), "lamports": 50_000_000, "low_sol": true}));
        assert_eq!(after["addresses"]["reporter"]["low_sol"], true);
        assert_eq!(after["low_sol"], true);
        assert_eq!((after["last_tick_at"].clone(), after["mandates_live"].clone(), after["listings_live"].clone()), (json!(now - 3), json!(2), json!(1)));
        assert_eq!(after["caps"]["live_listings"], json!({"cap": 6, "used": 1}));
        assert_eq!(after["caps"]["listings_per_day"]["used"], 2);
        let market = &after["markets"][0];
        assert_eq!((market["decimals"].clone(), market["measured_at"].clone(), market["mid_px"].clone()), (json!(9), json!(now - 4), json!(10_038)));
        assert_eq!((market["r_usdc"].clone(), market["fee_bps"].clone(), market["net_buy_qty"].clone()), (json!(268_110_000_000u64), json!(20), json!(7)));
        // The last good figures stay while the latest attempt says why it failed.
        assert_eq!(market["error"], "the RPC is rate limiting the agent (HTTP 429)");
        // Over 2^53 it travels as a string.
        let Json(wire) = browser_json(after.clone());
        assert_eq!(wire["markets"][0]["r_token"], "31290000000000000");
        // A funded agent and reporter are not low; without a reporter key there is none.
        api.state.lock().unwrap().agent_lamports = Some(50_000_001);
        api.state.lock().unwrap().reporter_lamports = Some(5_000_000);
        assert_eq!(api.status_body(now, Value::Null).unwrap()["low_sol"], false);
        let alone = Api { reporter: None, ..api };
        assert_eq!(alone.status_body(now, Value::Null).unwrap()["addresses"]["reporter"], Value::Null);
    }

    #[tokio::test]
    async fn the_open_routes_need_no_token_and_the_rest_refuse_without_it() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = router(Arc::new(api(unused_rpc(), None)));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = reqwest::Client::new();
        let ask = |path: &str, token: Option<&str>| {
            let mut request = http.get(format!("{origin}{path}"));
            if let Some(token) = token {
                request = request.header("x-service-token", token);
            }
            async move { request.send().await.unwrap() }
        };
        for open in ["/healthz", "/status", "/markets"] {
            assert_eq!(ask(open, None).await.status(), StatusCode::OK, "{open}");
        }
        assert_eq!(ask("/healthz", None).await.text().await.unwrap(), "ok");
        let listed: Value = ask("/markets", None).await.json().await.unwrap();
        assert_eq!((listed["venue"].clone(), listed["markets"][0]["symbol"].clone()), (json!("orca"), json!("devSAMO")));
        let mandate = b58(&[9; 32]);
        for closed in ["/activity".to_string(), format!("/mandates/{mandate}/decisions"), format!("/mandates/{mandate}/report"), format!("/mandates/{mandate}/trail")] {
            assert_eq!(ask(&closed, None).await.status(), StatusCode::UNAUTHORIZED, "{closed}");
            assert_eq!(ask(&closed, Some("wrong")).await.status(), StatusCode::UNAUTHORIZED, "{closed}");
        }
        let recent: Value = ask("/activity?limit=3", Some("token")).await.json().await.unwrap();
        assert_eq!(recent, json!({"decisions": []}));
        assert_eq!(ask("/activity?limit=many", Some("token")).await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(ask("/mandates/not-an-address/trail", Some("token")).await.status(), StatusCode::BAD_REQUEST);
        // The chain cannot be read here (nothing listens on that port): 502, not a guess.
        assert_eq!(ask(&format!("/mandates/{mandate}/trail"), Some("token")).await.status(), StatusCode::BAD_GATEWAY);
    }

    /// The report route for the hosted instance's first mandate with a
    /// slice: the agent's rows as it stored them (the slice at 0), and the
    /// mandate account and the slice's transaction as the chain holds them.
    #[tokio::test]
    async fn the_report_route_takes_a_slice_s_proceeds_from_its_own_transaction() {
        let (fixture, chain, key, signature, slice) = crate::trail::tests::journey();
        let (owner, account) = (b58(&chain.program), fixture["mandate_account"].clone());
        let (url, seen) = crate::net::tests::mock_rpc(move |method, _| match method {
            "getAccountInfo" => Ok(json!({"value": {"owner": owner, "data": [account, "base64"]}})),
            "getTransaction" => Ok(slice.clone()),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let api = Arc::new(Api { chain, ..api(Arc::new(Rpc::new(&url).unwrap()), None) });
        let mandate = b58(&key);
        for row in fixture["decisions"].as_array().unwrap() {
            let text = |name: &str| row[name].as_str().unwrap();
            let stored = crate::log::NewDecision {
                mandate: &mandate,
                ts: row["ts"].as_i64().unwrap(),
                kind: text("kind"),
                inputs: &row["inputs"],
                rule: text("rule"),
                output: &row["output"],
                text: text("text"),
            };
            let id = api.log.record(&stored).unwrap();
            if let Some(landed) = row["tx_sig"].as_str() {
                api.log.set_signature(id, landed).unwrap();
            }
        }
        assert_eq!(api.log.for_mandate(&mandate, 0).unwrap()[9].output, json!({"action": "slice", "qty": 201_988_162, "usdc": 0}), "the slice as logged");
        let mut headers = HeaderMap::new();
        headers.insert("x-service-token", "token".parse().unwrap());

        let (status, Json(body)) = mandate_report(State(api.clone()), headers.clone(), Path(mandate.clone())).await;
        assert_eq!(status, StatusCode::OK);
        let report = &body["report"];
        assert_eq!(
            report["fills"],
            json!([
                {"ts": 1_797_261_536, "kind": "auction", "qty": 3_000_000_000u64, "usdc": 30_717, "tx_sig": fixture["withdraw"], "source": "log"},
                {"ts": 1_797_261_570, "kind": "slice", "qty": 201_988_162, "usdc": 2_023, "tx_sig": signature, "source": "chain"},
            ])
        );
        // The fills are the mandate account's totals: what the site needs to show the comparison.
        assert_eq!((report["qty_sold"].clone(), report["proceeds"].clone()), (json!(3_201_988_162u64), json!(30_717 + 2_023)));
        assert_eq!((report["sold_in_auction"].clone(), report["sold_in_slices"].clone()), (json!(3_000_000_000u64), json!(201_988_162)));
        assert_eq!(report["achieved_px"], 10_224);
        // The log was not edited, and a second report reads nothing again.
        assert_eq!(api.log.for_mandate(&mandate, 0).unwrap()[9].output["usdc"], 0);
        let (_, Json(again)) = mandate_report(State(api.clone()), headers, Path(mandate.clone())).await;
        assert_eq!(again["report"]["fills"], report["fills"]);
        let read = seen.lock().unwrap().iter().filter(|body| body["method"] == "getTransaction").count();
        assert_eq!(read, 1);
    }

    #[test]
    fn a_form_is_returned_to_confirm_and_problems_to_fix() {
        let form = llm::Form {
            mint: "So11111111111111111111111111111111111111112".into(),
            qty_total: 5,
            min_px: 7,
            max_slice_qty: 1,
            min_gap: 60,
            expiry: 99,
        };
        let (status, Json(body)) = parse_reply(Ok(form));
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["form"]["qty_total"], 5);
        assert_eq!(body["form"]["min_px"], 7);
        let Json(wire) = browser_json(json!({"form":{"qty_total":u64::MAX},"fills":[{"qty":9_007_199_254_740_993u64}]}));
        assert_eq!(wire["form"]["qty_total"], "18446744073709551615");
        assert_eq!(wire["fills"][0]["qty"], "9007199254740993");
        let (status, Json(body)) = parse_reply(Err(vec![Problem::Quantity, Problem::Deadline]));
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body, json!({"problems": ["quantity", "deadline"]}));
    }
}
