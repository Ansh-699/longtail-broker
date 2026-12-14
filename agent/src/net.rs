//! The few RPC calls the loops need beyond feed-kit's: an account with its
//! owner, a filtered program scan, a token balance, and send-and-confirm.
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

/// Waits until the cluster reports `signature`, for at most 45 seconds.
pub async fn confirm(rpc: &Rpc, signature: &str) -> Landed {
    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline {
        if let Ok(result) = rpc.call("getSignatureStatuses", json!([[signature]])).await {
            let status = &result["value"][0];
            if !status.is_null() {
                return if status["err"].is_null() { Landed::Yes } else { Landed::Failed(status["err"].to_string()) };
            }
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    Landed::Unseen
}

/// Sends a signed transaction and waits until the cluster reports it. The
/// signature on success; an error when the RPC refused it (nothing was
/// sent), it failed, or it was not seen in time.
pub async fn send(rpc: &Rpc, wire: &[u8]) -> Result<String> {
    let signature = rpc.send_transaction(wire).await?;
    match confirm(rpc, &signature).await {
        Landed::Yes => Ok(signature),
        Landed::Failed(error) => bail!("transaction {signature} failed: {error}"),
        Landed::Unseen => bail!("transaction {signature} was not confirmed in 45 s"),
    }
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
