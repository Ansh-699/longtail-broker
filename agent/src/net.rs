//! The few RPC calls the loops need beyond feed-kit's: an account with its
//! owner, a filtered program scan, a token balance, and send-and-confirm.
//! **Unverified**: nothing here has talked to a cluster.

use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use feed_kit::{
    rpc::Rpc,
    solana::{b58, pubkey, Keypair, Pubkey},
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

/// Sends a signed transaction and waits until the cluster reports it. The
/// signature on success; an error when it failed or was not seen in time.
pub async fn send(rpc: &Rpc, wire: &[u8]) -> Result<String> {
    let signature = rpc.send_transaction(wire).await?;
    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline {
        if let Ok(result) = rpc.call("getSignatureStatuses", json!([[signature]])).await {
            let status = &result["value"][0];
            if !status.is_null() {
                if status["err"].is_null() {
                    return Ok(signature);
                }
                bail!("transaction {signature} failed: {}", status["err"]);
            }
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    bail!("transaction {signature} was not confirmed in 45 s")
}

/// The private rollup's front door (MagicBlock's query filtering service):
/// a session token for `key`, from its signature over the door's challenge.
/// Every rollup call of that wallet carries it: `{door}/?token=...`.
pub async fn door_login(door: &str, key: &Keypair) -> Result<String> {
    let door = door.trim_end_matches('/');
    let http = reqwest::Client::new();
    let me = b58(&key.pubkey());
    let challenge: Value = http
        .get(format!("{door}/auth/challenge"))
        .query(&[("pubkey", &me)])
        .send()
        .await?
        .json()
        .await?;
    let text = challenge["challenge"].as_str().ok_or_else(|| anyhow!("the door sent no challenge: {challenge}"))?;
    let body: Value = http
        .post(format!("{door}/auth/login"))
        .json(&json!({"pubkey": me, "challenge": text, "signature": b58(&key.sign_message(text.as_bytes()))}))
        .send()
        .await?
        .json()
        .await?;
    Ok(body["token"].as_str().ok_or_else(|| anyhow!("the door refused the login: {body}"))?.to_string())
}

/// The rollup as `key` sees it through the door.
// ponytail: logs in once; a token the door expires is not renewed. Restart
// the process, or log in again on a 401, if a door expires tokens.
pub async fn door_rpc(door: &str, key: &Keypair) -> Result<Rpc> {
    let token = door_login(door, key).await?;
    Rpc::new(&format!("{}/?token={token}", door.trim_end_matches('/')))
}
