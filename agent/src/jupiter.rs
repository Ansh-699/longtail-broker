//! Slices go through Jupiter: a quote, then the swap instruction, turned
//! into the route `slice_swap` passes on.
//!
//! **Unverified.** Jupiter runs on mainnet only, and the conversion below
//! was written from the documented response shape. The program does not
//! trust any of it: whatever the route does, `slice_swap` checks the vaults
//! afterwards.

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use broker::state::MAX_ROUTE_ACCOUNTS;
use feed_kit::solana::{b58, pubkey, AccountMeta, Pubkey};
use serde_json::{json, Value};

use crate::chain::ata;

/// What `slice_swap` is given: the swap program, its accounts and its data.
#[derive(Clone, Debug)]
pub struct Route {
    pub program: Pubkey,
    pub accounts: Vec<AccountMeta>,
    pub data: Vec<u8>,
}

/// The least the quote promises after slippage (`otherAmountThreshold`),
/// which is what the minimum-price rule is checked against.
pub fn quote_min_out(quote: &Value) -> Option<u64> {
    quote["otherAmountThreshold"].as_str()?.parse().ok()
}

/// Jupiter's `swapInstruction` for the mandate as the route of a slice.
///
/// Jupiter builds the instruction for a wallet's associated token accounts;
/// the mandate's tokens sit in its vaults, so those two accounts are swapped
/// for the vaults. The program signs the route as the mandate and passes no
/// other signature on, so a route that needs one is refused here. In the
/// route returned no account is marked as a signer: the transaction that
/// carries it is signed by the agent alone.
pub fn route(
    swap_instruction: &Value,
    mandate: &Pubkey,
    mint: &Pubkey,
    usdc_mint: &Pubkey,
    vault_t: &Pubkey,
    vault_usdc: &Pubkey,
) -> Result<Route> {
    let program = pubkey(swap_instruction["programId"].as_str().ok_or_else(|| anyhow!("no programId"))?)?;
    let data = B64
        .decode(swap_instruction["data"].as_str().ok_or_else(|| anyhow!("no data"))?)
        .context("the swap data is not base64")?;
    let listed = swap_instruction["accounts"].as_array().ok_or_else(|| anyhow!("no accounts"))?;
    if listed.len() > MAX_ROUTE_ACCOUNTS {
        bail!("the route has {} accounts; the program passes at most {MAX_ROUTE_ACCOUNTS}", listed.len());
    }
    let (wallet_t, wallet_usdc) = (ata(mandate, mint), ata(mandate, usdc_mint));
    let mut signs = false;
    let mut accounts = Vec::with_capacity(listed.len());
    for account in listed {
        let key = pubkey(account["pubkey"].as_str().ok_or_else(|| anyhow!("an account has no pubkey"))?)?;
        let is_signer = account["isSigner"].as_bool().unwrap_or(false);
        if is_signer && key != *mandate {
            bail!("the route needs a signature from {}, which the program does not pass on", b58(&key));
        }
        signs |= is_signer;
        accounts.push(AccountMeta {
            pubkey: match key {
                key if key == wallet_t => *vault_t,
                key if key == wallet_usdc => *vault_usdc,
                key => key,
            },
            // Never a signer in the agent's own transaction: the mandate is a
            // program address with no key. The program signs for it when it
            // calls the swap program, and for nobody else.
            is_signer: false,
            is_writable: account["isWritable"].as_bool().unwrap_or(false),
        });
    }
    if !signs {
        bail!("the route does not have the mandate sign, so it cannot move the vault");
    }
    if !accounts.iter().any(|a| a.pubkey == *vault_t) || !accounts.iter().any(|a| a.pubkey == *vault_usdc) {
        bail!("the route does not touch both vaults");
    }
    Ok(Route {
        program,
        accounts,
        data,
    })
}

/// The Jupiter swap API at `JUPITER_API_URL`.
pub struct Jupiter {
    http: reqwest::Client,
    base: String,
}

impl Jupiter {
    pub fn new(base: &str, key: Option<&str>) -> Result<Self> {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(key) = key {
            let url = reqwest::Url::parse(base)?;
            if url.origin().ascii_serialization() != "https://api.jup.ag" {
                bail!("JUPITER_API_KEY may only be sent to https://api.jup.ag");
            }
            let mut value = reqwest::header::HeaderValue::from_str(key)?;
            value.set_sensitive(true);
            headers.insert("x-api-key", value);
        }
        Ok(Self {
            http: reqwest::Client::builder().default_headers(headers).redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(10)).build()?,
            base: base.trim_end_matches('/').to_string(),
        })
    }

    /// V2 returns the quote and swap instruction in one request. The local
    /// validator's fixture server and legacy integrations use the V1 pair.
    pub async fn quote(&self, mint: &Pubkey, usdc_mint: &Pubkey, amount: u64, slippage_bps: u16, mandate: &Pubkey) -> Result<Value> {
        let request = if self.base.ends_with("/swap/v2") {
            self.http.get(format!("{}/build", self.base)).query(&[
                ("taker", b58(mandate)),
                ("wrapAndUnwrapSol", "false".into()),
                ("maxAccounts", "20".into()),
            ])
        } else {
            self.http.get(format!("{}/quote", self.base)).query(&[("onlyDirectRoutes", "true")])
        };
        let response = request.query(&[
            ("inputMint", b58(mint)),
            ("outputMint", b58(usdc_mint)),
            ("amount", amount.to_string()),
            ("slippageBps", slippage_bps.to_string()),
        ])
            .send()
            .await
            .map_err(|e| anyhow!("Jupiter quote: {}", e.without_url()))?;
        let status = response.status();
        if !status.is_success() {
            bail!("Jupiter quote answered {status}");
        }
        let quote: Value = response.json().await.map_err(|e| anyhow!("Jupiter quote: {}", e.without_url()))?;
        if quote["inputMint"] != b58(mint) || quote["outputMint"] != b58(usdc_mint) || quote["inAmount"].as_str().and_then(|n| n.parse::<u64>().ok()) != Some(amount) {
            bail!("Jupiter quote does not match the requested pair and quantity");
        }
        Ok(quote)
    }

    /// `POST /swap-instructions` for `quote` with the mandate as the user.
    pub async fn swap_instruction(&self, quote: &Value, mandate: &Pubkey) -> Result<Value> {
        if self.base.ends_with("/swap/v2") {
            return Ok(quote["swapInstruction"].clone());
        }
        let response = self
            .http
            .post(format!("{}/swap-instructions", self.base))
            .json(&json!({"quoteResponse": quote, "userPublicKey": b58(mandate), "wrapAndUnwrapSol": false}))
            .send()
            .await
            .map_err(|e| anyhow!("Jupiter swap-instructions: {}", e.without_url()))?;
        let status = response.status();
        if !status.is_success() {
            bail!("Jupiter swap-instructions answered {status}");
        }
        let body: Value = response.json().await.map_err(|e| anyhow!("Jupiter swap-instructions: {}", e.without_url()))?;
        Ok(body["swapInstruction"].clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANDATE: Pubkey = [11; 32];
    const MINT: Pubkey = [2; 32];
    const USDC: Pubkey = [3; 32];
    const VAULT_T: Pubkey = [21; 32];
    const VAULT_USDC: Pubkey = [22; 32];
    const POOL: Pubkey = [30; 32];
    const JUPITER: Pubkey = [40; 32];

    /// Hand-written from the documented `swapInstruction` shape.
    fn swap(accounts: &[(Pubkey, bool, bool)]) -> Value {
        json!({
            "programId": b58(&JUPITER),
            "accounts": accounts.iter().map(|(key, signer, writable)| json!({"pubkey": b58(key), "isSigner": signer, "isWritable": writable})).collect::<Vec<_>>(),
            "data": B64.encode([0xE5, 1, 2, 3]),
        })
    }

    fn usual() -> Vec<(Pubkey, bool, bool)> {
        vec![
            (crate::chain::TOKEN_PROGRAM, false, false),
            (MANDATE, true, false),
            (ata(&MANDATE, &MINT), false, true),
            (ata(&MANDATE, &USDC), false, true),
            (POOL, false, true),
        ]
    }

    fn convert(accounts: &[(Pubkey, bool, bool)]) -> Result<Route> {
        route(&swap(accounts), &MANDATE, &MINT, &USDC, &VAULT_T, &VAULT_USDC)
    }

    #[tokio::test]
    async fn build_checks_the_pair_and_quantity_and_supplies_the_swap_instruction() {
        use axum::{extract::Query, routing::get, Json, Router};
        let server = Router::new().route("/swap/v2/build", get(|Query(params): Query<Value>| async move {
            assert_eq!(params["taker"], b58(&MANDATE));
            assert_eq!(params["wrapAndUnwrapSol"], "false");
            Json(json!({"inputMint":b58(&MINT),"outputMint":b58(&USDC),"inAmount":"42","otherAmountThreshold":"100","swapInstruction":swap(&usual())}))
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/swap/v2", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        assert!(Jupiter::new(&base, Some("token")).is_err());
        assert!(Jupiter::new("https://api.jup.ag/swap/v2", Some("token")).is_ok());
        let jup = Jupiter::new(&base, None).unwrap();
        let quote = jup.quote(&MINT, &USDC, 42, 100, &MANDATE).await.unwrap();
        assert_eq!(quote_min_out(&quote), Some(100));
        assert_eq!(jup.swap_instruction(&quote, &MANDATE).await.unwrap(), swap(&usual()));
        assert!(jup.quote(&MINT, &USDC, 41, 100, &MANDATE).await.is_err());
        assert!(jup.quote(&USDC, &MINT, 42, 100, &MANDATE).await.is_err());
    }

    #[test]
    fn the_wallet_accounts_become_the_vaults_and_the_rest_is_passed_as_given() {
        let r = convert(&usual()).unwrap();
        assert_eq!(r.program, JUPITER);
        assert_eq!(r.data, [0xE5, 1, 2, 3]);
        let keys: Vec<Pubkey> = r.accounts.iter().map(|a| a.pubkey).collect();
        assert_eq!(keys, [crate::chain::TOKEN_PROGRAM, MANDATE, VAULT_T, VAULT_USDC, POOL]);
        assert!(r.accounts[2].is_writable && r.accounts[4].is_writable && !r.accounts[0].is_writable);
    }

    /// Found by running the agent against a local validator: Jupiter marks
    /// the user as a signer, and a slice that kept that flag asked for a
    /// signature from the mandate, which has no key. The validator refused
    /// the transaction outright ("failed to sanitize accounts offsets").
    #[test]
    fn a_slice_transaction_is_signed_by_the_agent_alone() {
        use crate::chain::Chain;
        use feed_kit::solana::{compile_message, sign_transaction, Keypair};

        let r = convert(&usual()).unwrap();
        assert!(r.accounts.iter().all(|account| !account.is_signer));

        let chain = Chain { program: [7; 32], validator: None, usdc_mint: USDC };
        let agent = Keypair::from_seed(&[5; 32]);
        let slice = chain.slice_swap(&agent.pubkey(), &MANDATE, &MINT, 30, &r.program, r.accounts, &r.data);
        let message = compile_message(&agent.pubkey(), std::slice::from_ref(&slice), &[9; 32]).unwrap();
        assert_eq!(message[0], 1, "one required signature: the agent's");
        // And it signs and fits a packet.
        assert!(sign_transaction(&agent, &[slice], &[9; 32]).is_ok());
    }

    #[test]
    fn a_route_that_needs_another_signature_or_none_is_refused() {
        let mut other = usual();
        other.push(([99; 32], true, false));
        assert!(convert(&other).unwrap_err().to_string().contains("does not pass on"));
        let mut unsigned = usual();
        unsigned[1].1 = false;
        assert!(convert(&unsigned).unwrap_err().to_string().contains("cannot move the vault"));
    }

    #[test]
    fn a_route_that_leaves_a_vault_out_or_is_too_long_is_refused() {
        let mut no_usdc = usual();
        no_usdc.remove(3);
        assert!(convert(&no_usdc).unwrap_err().to_string().contains("both vaults"));
        let mut long = usual();
        long.extend((0..28).map(|i| ([100 + i; 32], false, false)));
        assert_eq!(long.len(), 33);
        assert!(convert(&long).unwrap_err().to_string().contains("at most 32"));
        long.pop();
        assert!(convert(&long).is_ok());
    }

    #[test]
    fn a_malformed_instruction_is_an_error_not_a_route() {
        for bad in [
            json!({}),
            json!({"programId": "not base58!", "accounts": [], "data": ""}),
            json!({"programId": b58(&JUPITER), "accounts": [], "data": "%%%"}),
            json!({"programId": b58(&JUPITER), "data": ""}),
            json!({"programId": b58(&JUPITER), "accounts": [{"isSigner": true}], "data": ""}),
        ] {
            assert!(route(&bad, &MANDATE, &MINT, &USDC, &VAULT_T, &VAULT_USDC).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_quote_is_judged_on_what_it_promises_after_slippage() {
        let quote = json!({"inAmount": "30000000000", "outAmount": "24500000", "otherAmountThreshold": "24255000", "slippageBps": 100});
        assert_eq!(quote_min_out(&quote), Some(24_255_000));
        assert_eq!(quote_min_out(&json!({"outAmount": "24500000"})), None);
        assert_eq!(quote_min_out(&json!({"otherAmountThreshold": "lots"})), None);
        // 30 tokens at a minimum of 0.80 need 24 dollars: the promise clears it, barely.
        assert!(crate::rules::check_quote(30_000_000_000, 24_255_000, 800_000).is_ok());
        assert!(crate::rules::check_quote(30_000_000_000, 23_999_999, 800_000).is_err());
    }
}
