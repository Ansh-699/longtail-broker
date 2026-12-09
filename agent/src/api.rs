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
use feed_kit::{now_s, rpc::Rpc, solana::pubkey};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    chain::read,
    llm::{self, Problem, TokenInfo, WorkersAi},
    log::Log,
    report::{report, Totals},
};

pub struct Api {
    pub log: Arc<Log>,
    pub model: Option<Arc<WorkersAi>>,
    /// `WORKER_SERVICE_TOKEN`.
    pub service_token: String,
    pub l1: Arc<Rpc>,
    pub usdc_mint: [u8; 32],
    pub reveal_secs: u32,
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

/// The body of a parse answer: the form to confirm, or what to fix.
pub fn parse_reply(result: Result<llm::Form, Vec<Problem>>) -> Reply {
    match result {
        Ok(form) => (StatusCode::OK, Json(json!({"form": form}))),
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
    match api.log.for_mandate(&mandate) {
        Ok(rows) => (StatusCode::OK, Json(json!({"decisions": rows}))),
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
    let state = match api.l1.account(&key).await {
        Ok(Some(data)) => read::<Mandate>(&data),
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "no such mandate"),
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
    match api.log.for_mandate(&mandate) {
        Ok(rows) => (StatusCode::OK, Json(json!({"report": report(&totals, &rows)}))),
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "the decision log could not be read"),
    }
}

pub fn router(api: Arc<Api>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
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
        let (status, Json(body)) = parse_reply(Err(vec![Problem::Quantity, Problem::Deadline]));
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body, json!({"problems": ["quantity", "deadline"]}));
    }
}
