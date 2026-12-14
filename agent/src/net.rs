//! The few RPC calls the loops need beyond feed-kit's: an account with its
//! owner, a filtered program scan, a token balance, send-and-confirm, and a
//! confirmed transaction read back.
//!
//! [`solana_rpc`] is the sender every key that pays on Solana uses: the RPC
//! simulates before it forwards, so a transaction that would fail is refused
//! and costs no fee.

use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use feed_kit::{
    rpc::Rpc,
    solana::{b58, pubkey, Pubkey},
};
use serde_json::{json, Value};

fn data_of(account: &Value) -> Option<Vec<u8>> {
    B64.decode(account["data"][0].as_str()?).ok()
}

/// `(owner, data)` of an account, or `None` when it does not exist.
pub async fn info(rpc: &Rpc, key: &Pubkey) -> Result<Option<(Pubkey, Vec<u8>)>> {
    let result = rpc
        .call("getAccountInfo", json!([b58(key), {"encoding": "base64", "commitment": "confirmed"}]))
        .await?;
    let account = &result["value"];
    if account.is_null() {
        return Ok(None);
    }
    let owner = pubkey(account["owner"].as_str().ok_or_else(|| anyhow!("getAccountInfo: no owner"))?)?;
    Ok(Some((owner, data_of(account).ok_or_else(|| anyhow!("getAccountInfo: no data"))?)))
}

/// The program's accounts of one type: `size` bytes starting with `disc`,
/// and optionally holding `key` at `offset`.
pub async fn scan(
    rpc: &Rpc,
    program: &Pubkey,
    disc: &[u8; 8],
    size: usize,
    holds: Option<(usize, &Pubkey)>,
) -> Result<Vec<(Pubkey, Vec<u8>)>> {
    let mut filters = vec![json!({"dataSize": size}), json!({"memcmp": {"offset": 0, "bytes": b58(disc)}})];
    if let Some((offset, key)) = holds {
        filters.push(json!({"memcmp": {"offset": offset, "bytes": b58(key)}}));
    }
    let result = rpc
        .call("getProgramAccounts", json!([b58(program), {"encoding": "base64", "commitment": "confirmed", "filters": filters}]))
        .await?;
    result
        .as_array()
        .ok_or_else(|| anyhow!("getProgramAccounts: no list"))?
        .iter()
        .map(|entry| {
            let key = pubkey(entry["pubkey"].as_str().ok_or_else(|| anyhow!("getProgramAccounts: no pubkey"))?)?;
            Ok((key, data_of(&entry["account"]).ok_or_else(|| anyhow!("getProgramAccounts: no data"))?))
        })
        .collect()
}

/// An account's lamports; zero when it does not exist.
pub async fn balance(rpc: &Rpc, key: &Pubkey) -> Result<u64> {
    let result = rpc.call("getBalance", json!([b58(key), {"commitment": "confirmed"}])).await?;
    result["value"].as_u64().ok_or_else(|| anyhow!("getBalance: no value"))
}

/// The balance of a token account; zero when it does not exist.
pub async fn token_balance(rpc: &Rpc, account: &Pubkey) -> Result<u64> {
    Ok(match rpc.account(account).await? {
        Some(data) if data.len() >= 72 => u64::from_le_bytes(data[64..72].try_into().expect("8 bytes")),
        _ => 0,
    })
}

/// The Solana RPC for reads and for every transaction a service key pays
/// for. Sends are simulated first (`skipPreflight: false`): one that would
/// fail is refused by the RPC and no fee is paid. A send the first endpoint
/// refuses is tried once on `fallback` (`L1_RPC_FALLBACK_URL`), which
/// simulates too.
pub fn solana_rpc(url: &str, fallback: Option<&str>) -> Result<Rpc> {
    let rpc = Rpc::new(url)?.with_preflight();
    Ok(match fallback {
        Some(fallback) => rpc.with_fallback(fallback),
        None => rpc,
    })
}

/// The cluster an RPC serves, by its genesis hash: what `/status` reports,
/// read from the chain and not from configuration.
pub async fn cluster(rpc: &Rpc) -> &'static str {
    match rpc.call("getGenesisHash", json!([])).await.ok().as_ref().and_then(Value::as_str) {
        Some("EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG") => "devnet",
        Some("5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d") => "mainnet-beta",
        Some("4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY") => "testnet",
        _ => "unknown",
    }
}

/// What became of a transaction the RPC accepted.
#[derive(Debug, PartialEq, Eq)]
pub enum Landed {
    Yes,
    /// It ran and failed; the fee was paid.
    Failed(String),
    /// Not seen in 45 seconds. It may still land.
    Unseen,
}

/// Waits until the cluster reports `signature` confirmed, for at most 45
/// seconds. The RPC reports a transaction from the moment it is
/// `processed`, about a second before anything read or simulated at
/// `confirmed` (as every read and preflight here is) includes it. Returning
/// at `processed` is how a slice was logged as paying 0 on 14 Dec 2026, and
/// the likely reason an auction's first `open_auction` was refused right
/// after the reference was posted for it.
pub async fn confirm(rpc: &Rpc, signature: &str) -> Landed {
    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline {
        if let Ok(result) = rpc.call("getSignatureStatuses", json!([[signature]])).await {
            let status = &result["value"][0];
            if !status.is_null() && status["confirmationStatus"] != "processed" {
                return if status["err"].is_null() { Landed::Yes } else { Landed::Failed(status["err"].to_string()) };
            }
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    Landed::Unseen
}

/// Sends a signed transaction and waits until the cluster reports it
/// confirmed. The signature on success; an error when the RPC refused it
/// (nothing was sent), it failed, or it was not seen in time.
pub async fn send(rpc: &Rpc, wire: &[u8]) -> Result<String> {
    let signature = rpc.send_transaction(wire).await?;
    match confirm(rpc, &signature).await {
        Landed::Yes => Ok(signature),
        Landed::Failed(error) => bail!("transaction {signature} failed: {error}"),
        Landed::Unseen => bail!("transaction {signature} was not confirmed in 45 s"),
    }
}

/// `getTransaction` for `signature` at `confirmed`, encoding `json`; null
/// when the node that answers does not have it.
pub async fn get_transaction(rpc: &Rpc, signature: &str) -> Result<Value> {
    rpc.call("getTransaction", json!([signature, {"encoding": "json", "commitment": "confirmed", "maxSupportedTransactionVersion": 0}]))
        .await
}

/// How often a transaction that was just confirmed is asked for.
const READ_TRIES: u32 = 5;
/// The wait between two of those tries.
const READ_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 1_000 });

/// The confirmed transaction `signature`, for the caller that has just sent
/// it. The endpoint is several nodes behind one address, and the one that
/// answers may be a slot behind the one that confirmed: it is asked up to
/// [`READ_TRIES`] times, [`READ_PAUSE`] apart. `None` when none of them had
/// it; the transaction landed all the same.
pub async fn sent_transaction(rpc: &Rpc, signature: &str) -> Option<Value> {
    for attempt in 0..READ_TRIES {
        if attempt > 0 {
            tokio::time::sleep(READ_PAUSE).await;
        }
        if let Ok(transaction) = get_transaction(rpc, signature).await {
            if !transaction.is_null() {
                return Some(transaction);
            }
        }
    }
    None
}

/// Why a step failed, as one line for the decision log. An RPC refusal comes
/// from feed-kit as `<method>: <the JSON error object>`, whose `data` can
/// hold a page of program logs: only its `message` is kept. Anything else is
/// the error's first line. A custom program error is followed by its name
/// when this build knows the code (`chain::error_name`), so `StaleRef` can
/// be told from a defect.
pub fn cause(error: &anyhow::Error) -> String {
    let text = format!("{error:#}");
    let line = text.lines().next().unwrap_or_default();
    let refusal = line.find('{').and_then(|at| {
        let object: Value = serde_json::from_str(&line[at..]).ok()?;
        Some(format!("{}{}", &line[..at], object["message"].as_str()?))
    });
    let mut cause: String = refusal.unwrap_or_else(|| line.to_string()).chars().take(300).collect();
    // Hex in a simulation's message, decimal in a landed transaction's status.
    let digits = |after: &str, radix: u32| {
        let rest = &cause[cause.find(after)? + after.len()..];
        let end = rest.find(|c: char| !c.is_digit(radix)).unwrap_or(rest.len());
        u32::from_str_radix(&rest[..end], radix).ok()
    };
    let code = digits("custom program error: 0x", 16).or_else(|| digits("\"Custom\":", 10));
    if let Some(name) = code.and_then(crate::chain::error_name) {
        cause.push_str(&format!(" ({name})"));
    }
    cause
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{Arc, Mutex};

    use axum::{routing::post, Json, Router};
    use feed_kit::solana::Keypair;

    use super::*;

    /// A JSON-RPC endpoint on a local port. `answer` gets each request's
    /// method and params and returns `Ok(result)` or `Err(error object)`;
    /// every request is kept in the returned list.
    pub(crate) async fn mock_rpc(
        answer: impl Fn(&str, &Value) -> Result<Value, Value> + Send + Sync + 'static,
    ) -> (String, Arc<Mutex<Vec<Value>>>) {
        let seen = Arc::new(Mutex::new(vec![]));
        let (kept, answer) = (seen.clone(), Arc::new(answer));
        let app = Router::new().route(
            "/",
            post(move |Json(body): Json<Value>| {
                let (kept, answer) = (kept.clone(), answer.clone());
                async move {
                    kept.lock().unwrap().push(body.clone());
                    let method = body["method"].as_str().unwrap_or_default();
                    Json(match answer(method, &body["params"]) {
                        Ok(result) => json!({"jsonrpc": "2.0", "id": body["id"], "result": result}),
                        Err(error) => json!({"jsonrpc": "2.0", "id": body["id"], "error": error}),
                    })
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, seen)
    }

    fn sent(seen: &Arc<Mutex<Vec<Value>>>) -> Vec<Value> {
        seen.lock().unwrap().iter().filter(|body| body["method"] == "sendTransaction").cloned().collect()
    }

    #[tokio::test]
    async fn every_send_is_simulated_first_and_a_refused_one_is_never_waited_for() {
        // An RPC that refuses in simulation, as a real one does for a
        // transaction that would fail.
        let (url, seen) = mock_rpc(|method, _| match method {
            "sendTransaction" => Err(json!({"code": -32002, "message": "Transaction simulation failed: custom program error: 0x1773"})),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let refused = send(&solana_rpc(&url, None).unwrap(), &[1, 2, 3]).await.unwrap_err();
        assert!(refused.to_string().contains("simulation failed"), "{refused:#}");
        let sends = sent(&seen);
        assert_eq!(sends.len(), 1);
        assert_eq!(sends[0]["params"][1]["skipPreflight"], false);
        assert_eq!(sends[0]["params"][1]["preflightCommitment"], "confirmed");
        // Nothing was sent, so nothing was polled for.
        assert_eq!(seen.lock().unwrap().len(), 1);
        // A plain feed-kit sender skips the simulation: that is the default this replaces.
        let _ = send(&Rpc::new(&url).unwrap(), &[1, 2, 3]).await;
        assert_eq!(sent(&seen)[1]["params"][1]["skipPreflight"], true);
    }

    #[tokio::test]
    async fn a_send_the_first_rpc_refuses_is_tried_once_on_the_fallback() {
        // The first endpoint refuses sends and still answers reads.
        let (first, first_seen) = mock_rpc(|method, _| match method {
            "getSignatureStatuses" => Ok(json!({"value": [{"err": null}]})),
            _ => Err(json!({"code": 429, "message": "Too many requests"})),
        })
        .await;
        let (second, second_seen) = mock_rpc(|method, _| match method {
            "sendTransaction" => Ok(json!("5ig")),
            "getSignatureStatuses" => Ok(json!({"value": [{"err": null}]})),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let rpc = solana_rpc(&first, Some(&second)).unwrap();
        assert_eq!(send(&rpc, &[9]).await.unwrap(), "5ig");
        assert_eq!((sent(&first_seen).len(), sent(&second_seen).len()), (1, 1));
        // The fallback simulates too.
        assert_eq!(sent(&second_seen)[0]["params"][1]["skipPreflight"], false);
        // Without a fallback the refusal stands.
        assert!(send(&solana_rpc(&first, None).unwrap(), &[9]).await.is_err());
    }

    #[tokio::test]
    async fn a_landed_failure_and_the_cluster_are_read_from_the_rpc() {
        let (url, _) = mock_rpc(|method, _| match method {
            "sendTransaction" => Ok(json!("5ig")),
            "getSignatureStatuses" => Ok(json!({"value": [{"err": {"InstructionError": [1, {"Custom": 6003}]}}]})),
            "getGenesisHash" => Ok(json!("EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG")),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let rpc = solana_rpc(&url, None).unwrap();
        assert!(matches!(confirm(&rpc, "5ig").await, Landed::Failed(error) if error.contains("6003")));
        assert!(send(&rpc, &[1]).await.unwrap_err().to_string().contains("5ig failed"));
        assert_eq!(cluster(&rpc).await, "devnet");
        let (other, _) = mock_rpc(|_, _| Ok(json!("some-local-validator"))).await;
        assert_eq!(cluster(&Rpc::new(&other).unwrap()).await, "unknown");
    }

    /// The RPC reports a transaction from `processed` on, a second before a
    /// read or a simulation at `confirmed` includes it. Whatever follows a
    /// send here reads at `confirmed`, so that is what a send waits for.
    #[tokio::test]
    async fn a_transaction_only_processed_has_not_landed_yet() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let polls = Arc::new(AtomicUsize::new(0));
        let asked = polls.clone();
        let (url, _) = mock_rpc(move |method, _| match method {
            "sendTransaction" => Ok(json!("5ig")),
            "getSignatureStatuses" => Ok(match asked.fetch_add(1, Ordering::SeqCst) {
                0 => json!({"value": [null]}),
                1 => json!({"value": [{"slot": 7, "err": null, "confirmationStatus": "processed"}]}),
                _ => json!({"value": [{"slot": 7, "err": null, "confirmationStatus": "confirmed"}]}),
            }),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let rpc = solana_rpc(&url, None).unwrap();
        assert_eq!(send(&rpc, &[1]).await.unwrap(), "5ig");
        assert_eq!(polls.load(Ordering::SeqCst), 3, "asked again after the processed sighting");
        // A failure is not taken from a processed sighting either; finalized counts as confirmed.
        let polls = Arc::new(AtomicUsize::new(0));
        let asked = polls.clone();
        let (url, _) = mock_rpc(move |_, _| {
            Ok(match asked.fetch_add(1, Ordering::SeqCst) {
                0 => json!({"value": [{"err": {"InstructionError": [1, {"Custom": 28689}]}, "confirmationStatus": "processed"}]}),
                _ => json!({"value": [{"err": {"InstructionError": [1, {"Custom": 28689}]}, "confirmationStatus": "finalized"}]}),
            })
        })
        .await;
        assert!(matches!(confirm(&Rpc::new(&url).unwrap(), "5ig").await, Landed::Failed(_)));
        assert_eq!(polls.load(Ordering::SeqCst), 2);
    }

    /// A transaction just confirmed is asked for until a node has it, and
    /// not for ever.
    #[tokio::test]
    async fn a_sent_transaction_is_read_from_a_node_that_has_it_within_a_few_tries() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let tries = Arc::new(AtomicUsize::new(0));
        let asked = tries.clone();
        let (url, seen) = mock_rpc(move |method, _| match (method, asked.fetch_add(1, Ordering::SeqCst)) {
            // A node that is behind answers null; one that is busy, an error.
            ("getTransaction", 0) => Ok(Value::Null),
            ("getTransaction", 1) => Err(json!({"code": 429, "message": "Too many requests"})),
            ("getTransaction", _) => Ok(json!({"slot": 7})),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let rpc = Rpc::new(&url).unwrap();
        assert_eq!(sent_transaction(&rpc, "5ig").await, Some(json!({"slot": 7})));
        assert_eq!(tries.load(Ordering::SeqCst), 3);
        let asked = seen.lock().unwrap()[0]["params"].clone();
        assert_eq!(asked, json!(["5ig", {"encoding": "json", "commitment": "confirmed", "maxSupportedTransactionVersion": 0}]));
        // Never there: given up on after the tries, with no answer rather than a guess.
        let (absent, seen) = mock_rpc(|_, _| Ok(Value::Null)).await;
        assert_eq!(sent_transaction(&Rpc::new(&absent).unwrap(), "5ig").await, None);
        assert_eq!(seen.lock().unwrap().len(), READ_TRIES as usize);
    }

    #[test]
    fn a_failure_is_told_in_one_line_with_the_program_error_s_name() {
        let cause = |text: &str| super::cause(&anyhow!("{text}"));
        // A refusal in simulation as feed-kit reports it: the logs in `data` are dropped.
        let refused = r#"sendTransaction: {"code":-32002,"data":{"accounts":null,"err":{"InstructionError":[1,{"Custom":28689}]},"logs":["Program log: a\nb","Program failed"],"unitsConsumed":4120},"message":"Transaction simulation failed: Error processing Instruction 1: custom program error: 0x7011"}"#;
        assert_eq!(
            cause(refused),
            "sendTransaction: Transaction simulation failed: Error processing Instruction 1: custom program error: 0x7011 (StaleRef)"
        );
        // One that landed and failed: the status carries the code in decimal.
        assert_eq!(
            cause(r#"transaction 5ig failed: {"InstructionError":[0,{"Custom":28685}]}"#),
            r#"transaction 5ig failed: {"InstructionError":[0,{"Custom":28685}]} (SliceTooLarge)"#
        );
        assert!(cause(r#"sendTransaction: {"code":-32002,"message":"custom program error: 0x6b0a"}"#).ends_with("0x6b0a (kit AddressTaken)"));
        // A code this build does not know, a rate limit and a plain error stay as they are.
        assert_eq!(cause(r#"sendTransaction: {"code":-32002,"message":"custom program error: 0x1773"}"#), "sendTransaction: custom program error: 0x1773");
        assert_eq!(cause(r#"getLatestBlockhash: {"code":429,"message":"Too many requests"}"#), "getLatestBlockhash: Too many requests");
        assert_eq!(cause("transaction 5ig was not confirmed in 45 s"), "transaction 5ig was not confirmed in 45 s");
        // Only the first line, and no more than a row should carry.
        assert_eq!(cause("no market data\nsecond line"), "no market data");
        assert_eq!(cause(&"x".repeat(1_000)).len(), 300);
        // With its context, as the loop formats it.
        let wrapped = anyhow!("custom program error: 0x7010").context("the slice");
        assert_eq!(super::cause(&wrapped), "the slice: custom program error: 0x7010 (MinOutNotMet)");
    }

    /// The hosted units hand keys over as files (`<ROLE>_KEYPAIR_FILE`):
    /// one only its owner can read is taken, anything looser is refused.
    #[test]
    fn a_role_key_comes_from_an_owner_only_file_or_the_environment_never_both() {
        use std::os::unix::fs::PermissionsExt;
        let key = Keypair::from_seed(&[7; 32]);
        let json = serde_json::to_string(&[[7u8; 32].as_slice(), &key.pubkey()].concat()).unwrap();
        let dir = std::env::temp_dir().join(format!("broker-key-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agent.json");
        std::fs::write(&path, &json).unwrap();
        let mode = |mode: u32| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        let from = |file: bool, inline: bool| {
            let (path, json) = (path.to_string_lossy().to_string(), json.clone());
            Keypair::for_role("AGENT", move |name| match name {
                "AGENT_KEYPAIR_FILE" if file => Some(path.clone()),
                "AGENT_KEYPAIR_JSON" if inline => Some(json.clone()),
                _ => None,
            })
        };
        // 0400, as a systemd credential is, and 0600.
        for owner_only in [0o400, 0o600] {
            mode(owner_only);
            assert_eq!(from(true, false).unwrap().unwrap().pubkey(), key.pubkey());
        }
        for loose in [0o440, 0o604, 0o644] {
            mode(loose);
            let refused = from(true, false).err().expect("a loose key file is refused").to_string();
            assert!(refused.contains("AGENT_KEYPAIR_FILE") && refused.contains("readable by group or others"), "{refused}");
        }
        mode(0o600);
        assert_eq!(from(false, true).unwrap().unwrap().pubkey(), key.pubkey());
        assert!(from(true, true).err().expect("both set").to_string().contains("not both"));
        assert!(from(false, false).unwrap().is_none());
        // Another role's variables are not this role's.
        assert!(Keypair::for_role("HOUSE", |name| (name == "AGENT_KEYPAIR_JSON").then(|| json.clone())).unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
