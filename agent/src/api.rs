//! What the Worker asks the agent: parse a sentence, list a mandate's
//! decisions, build its report. Every route but `/healthz` needs the
//! service token; the agent is never exposed to browsers directly.

use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use broker::state::Mandate;
use feed_kit::{
    now_s,
    rpc::Rpc,
    solana::{b58, pubkey, Pubkey},
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    chain::read,
    llm::{self, Problem, TokenInfo, LanguageModel},
    log::Log,
    net,
    report::{report, Totals},
};

pub struct Api {
    pub log: Arc<Log>,
    pub model: Option<Arc<LanguageModel>>,
    /// `WORKER_SERVICE_TOKEN`.
    pub service_token: String,
    pub l1: Arc<Rpc>,
    pub program: Pubkey,
    pub usdc_mint: [u8; 32],
    pub reveal_secs: u32,
    /// Rollup mode: the program's delegated fee payer, whose rollup balance
    /// `/status` reports. `None` in local mode, where nothing is committed.
    pub payer: Option<PayerWatch>,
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

type Reply = (StatusCode, Json<Value>);

fn refuse(status: StatusCode, message: &str) -> Reply {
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
fn browser_json(mut value: Value) -> Json<Value> {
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
        usdc_mint: api.usdc_mint,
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
    let state = match net::info(&api.l1, &key).await {
        Ok(Some((owner, data))) if owner == api.program => read::<Mandate>(&data),
        Ok(_) => return refuse(StatusCode::NOT_FOUND, "no such mandate"),
        Err(_) => return refuse(StatusCode::BAD_GATEWAY, "the chain could not be read"),
    };
    let Ok(m) = state else {
        return refuse(StatusCode::NOT_FOUND, "no such mandate");
    };
    let totals = Totals {
        qty_total: m.qty_total,
        qty_sold: m.qty_sold,
        proceeds: m.proceeds,
    };
    match api.log.for_mandate(&mandate, now_s() as i64) {
        Ok(rows) => (StatusCode::OK, browser_json(json!({"report": report(&totals, &rows)}))),
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "the decision log could not be read"),
    }
}

/// `GET /status` (no token: everything in it is on chain anyway).
async fn status(State(api): State<Arc<Api>>) -> Json<Value> {
    let payer = match &api.payer {
        Some(watch) => {
            let lamports = net::balance(&watch.rollup, &watch.address).await.map_err(|error| format!("{error:#}"));
            payer_status(&watch.address, lamports, watch.floor)
        }
        None => Value::Null,
    };
    Json(json!({"mode": if api.payer.is_some() { "rollup" } else { "local" }, "payer": payer}))
}

pub fn router(api: Arc<Api>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/status", get(status))
        .route("/parse", post(parse))
        .route("/mandates/{mandate}/decisions", get(decisions))
        .route("/mandates/{mandate}/report", get(mandate_report))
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

    fn api(rpc: Arc<Rpc>, payer: Option<PayerWatch>) -> Arc<Api> {
        Arc::new(Api {
            log: Arc::new(Log::open(":memory:").unwrap()),
            model: None,
            service_token: "token".into(),
            l1: rpc,
            program: [7; 32],
            usdc_mint: [0; 32],
            reveal_secs: 0,
            payer,
        })
    }

    #[tokio::test]
    async fn status_reads_the_payer_balance_in_the_rollup() {
        let rollup = rollup_answering(15_000_000).await;
        let watch = PayerWatch { rollup: rollup.clone(), address: [7; 32], floor: 20_000_000 };
        let Json(body) = status(State(api(rollup.clone(), Some(watch)))).await;
        assert_eq!(body["mode"], "rollup");
        assert_eq!(body["payer"]["rollup_lamports"], 15_000_000);
        assert_eq!(body["payer"]["low"], true);
        // Local mode commits nothing and has no payer to watch.
        let Json(body) = status(State(api(rollup, None))).await;
        assert_eq!(body, json!({"mode": "local", "payer": null}));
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
