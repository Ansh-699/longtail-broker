//! Who signs. The seller's wallet is a Privy server wallet whose policy
//! allows only the Broker program and the compute budget program; the demo
//! buyers and the house use local keys. Either way the agent builds the
//! transaction and submits the signed bytes itself.
//!
//! The Privy call is **unverified**: no app exists to try it against. What
//! is tested is everything around it: the agent refuses to ask for a
//! signature on anything outside the policy, and refuses to send back
//! bytes that are not the message it asked to have signed.

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use feed_kit::rpc::{door_login_with, Rpc};
use feed_kit::solana::{b58, compile_message, pubkey, sign_transaction, Instruction, Keypair, Pubkey, COMPUTE_BUDGET_PROGRAM};
use ring::{
    rand::SystemRandom,
    signature::{EcdsaKeyPair, UnparsedPublicKey, ECDSA_P256_SHA256_ASN1_SIGNING, ED25519},
};
use serde_json::{json, Value};

/// True when every instruction targets the Broker program or the compute
/// budget program: the wallet policy, enforced before asking.
pub fn allowed(instructions: &[Instruction], program: &Pubkey) -> bool {
    let budget = pubkey(COMPUTE_BUDGET_PROGRAM).expect("constant");
    !instructions.is_empty()
        && instructions
            .iter()
            .all(|ix| ix.program_id == *program || ix.program_id == budget)
}

/// The one instruction outside those two programs that a local key signs
/// as well: the Associated Token program's `CreateIdempotent`, with which
/// the settle transaction makes sure the winner can be paid. It moves no
/// tokens; it costs the payer the account's rent when the account is new.
pub fn creates_token_account(instruction: &Instruction) -> bool {
    instruction.program_id == broker::token::ATA_PROGRAM_ID.to_bytes() && instruction.data == [1]
}

/// A one-signer wire transaction with an empty signature, as a signing
/// service takes it.
pub fn unsigned_wire(message: &[u8]) -> Vec<u8> {
    let mut wire = vec![1u8];
    wire.extend_from_slice(&[0; 64]);
    wire.extend_from_slice(message);
    wire
}

/// True when `signed` is `unsigned` with a signature filled in and nothing
/// else changed.
pub fn same_message(unsigned: &[u8], signed: &[u8]) -> bool {
    unsigned.len() == signed.len()
        && signed.len() > 65
        && signed[0] == 1
        && signed[1..65] != [0; 64]
        && unsigned[65..] == signed[65..]
}

/// The signed transaction in Privy's answer to `signTransaction`:
/// `{"data": {"signed_transaction": "<base64>"}}`.
pub fn signed_from_response(body: &Value) -> Result<Vec<u8>> {
    let text = body["data"]["signed_transaction"]
        .as_str()
        .ok_or_else(|| anyhow!("Privy sent no signed transaction"))?;
    Ok(B64.decode(text)?)
}

/// A Privy server wallet: `PRIVY_APP_ID`, `PRIVY_APP_SECRET`, the wallet's
/// id and its address.
pub struct Privy {
    http: reqwest::Client,
    app_id: String,
    app_secret: String,
    url: String,
    authorization: Option<Box<EcdsaKeyPair>>,
    address: Pubkey,
}

impl Privy {
    pub fn new(app_id: &str, app_secret: &str, wallet_id: &str, address: Pubkey) -> Result<Self> {
        if app_id.is_empty() || app_secret.is_empty() || wallet_id.is_empty() || !wallet_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            bail!("the Privy app id, app secret and wallet id must not be empty");
        }
        Ok(Self {
            http: reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(15)).build()?,
            app_id: app_id.into(),
            app_secret: app_secret.into(),
            url: format!("https://api.privy.io/v1/wallets/{wallet_id}/rpc"),
            authorization: None,
            address,
        })
    }

    /// PKCS#8 P-256 key from Privy's dashboard. No fallback to basic auth on a bad key.
    pub fn with_authorization(mut self, secret: &str) -> Result<Self> {
        let bytes = B64.decode(secret.strip_prefix("wallet-auth:").unwrap_or(secret))
            .map_err(|_| anyhow!("invalid PRIVY_AUTHORIZATION_KEY encoding"))?;
        self.authorization = Some(Box::new(
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &bytes, &SystemRandom::new())
                .map_err(|_| anyhow!("invalid PRIVY_AUTHORIZATION_KEY, expected PKCS#8 P-256"))?,
        ));
        Ok(self)
    }

    async fn rpc(&self, body: Value) -> Result<Value> {
        let mut request = self.http.post(&self.url)
            .basic_auth(&self.app_id, Some(&self.app_secret))
            .header("privy-app-id", &self.app_id)
            .json(&body);
        if let Some(key) = &self.authorization {
            let expiry = ((feed_kit::now_s() + 60) * 1000).to_string();
            // These two methods have ASCII keys and strings only, plus version 1.
            // serde_json's sorted maps thus produce RFC 8785 canonical JSON.
            let payload = json!({
                "body": body, "headers": {"privy-app-id": self.app_id, "privy-request-expiry": expiry},
                "method": "POST", "url": self.url, "version": 1,
            });
            let signed = key.sign(&SystemRandom::new(), &serde_json::to_vec(&payload)?)
                .map_err(|_| anyhow!("could not authorize the Privy request"))?;
            request = request.header("privy-request-expiry", expiry)
                .header("privy-authorization-signature", B64.encode(signed.as_ref()));
        }
        let response = request
            .send()
            .await
            .map_err(|e| anyhow!("Privy request failed: {}", e.without_url()))?;
        let status = response.status();
        if !status.is_success() {
            // A policy refusal lands here; the body may quote the request.
            bail!("Privy answered {status}");
        }
        response.json().await.map_err(|_| anyhow!("Privy answered without JSON"))
    }

    fn verify(&self, message: &[u8], signature: &[u8]) -> Result<()> {
        UnparsedPublicKey::new(&ED25519, self.address)
            .verify(message, signature)
            .map_err(|_| anyhow!("invalid signature for the configured Privy wallet address"))
    }

    async fn sign(&self, unsigned: &[u8]) -> Result<Vec<u8>> {
        let response = self.rpc(json!({
            "method": "signTransaction", "params": {"encoding": "base64", "transaction": B64.encode(unsigned)}
        })).await?;
        let signed = signed_from_response(&response)?;
        if !same_message(unsigned, &signed) {
            bail!("Privy returned a different transaction than the one it was asked to sign");
        }
        self.verify(&signed[65..], &signed[1..65])?;
        Ok(signed)
    }

    /// Only sign a fresh MagicBlock Query Filtering Service login for this wallet.
    async fn sign_login(&self, challenge: &str) -> Result<[u8; 64]> {
        let timestamp = challenge.strip_prefix("Login to Query Filtering Service\nTimestamp: ")
            .and_then(|rest| rest.strip_suffix(&format!("\nUser: {}", b58(&self.address))))
            .and_then(|ts| ts.parse::<u64>().ok());
        if !timestamp.is_some_and(|ts| ts.abs_diff(feed_kit::now_s()) <= 60) {
            bail!("unexpected or expired private rollup challenge");
        }
        let response = self.rpc(json!({
            "method": "signMessage", "params": {"encoding": "base64", "message": B64.encode(challenge)}
        })).await?;
        let encoded = response["data"]["signature"].as_str().ok_or_else(|| anyhow!("Privy sent no login signature"))?;
        let signature = B64.decode(encoded)?;
        self.verify(challenge.as_bytes(), &signature)?;
        signature.try_into().map_err(|_| anyhow!("invalid login signature length"))
    }

    pub async fn rollup(&self, door: &str) -> Result<Rpc> {
        let token = door_login_with(door, &self.address, async |text| self.sign_login(text).await).await?;
        let mut url = reqwest::Url::parse(door)?;
        url.query_pairs_mut().append_pair("token", &token);
        Rpc::new(url.as_str())
    }
}

pub enum Wallet {
    Local(Keypair),
    Privy(Privy),
}

impl Wallet {
    pub fn pubkey(&self) -> Pubkey {
        match self {
            Self::Local(key) => key.pubkey(),
            Self::Privy(privy) => privy.address,
        }
    }

    /// True for a local key, which may pay for a winner's token accounts
    /// ([`creates_token_account`]). A Privy wallet's policy is enforced by
    /// Privy and allows the Broker program and the compute budget only.
    pub fn creates_accounts(&self) -> bool {
        matches!(self, Self::Local(_))
    }

    /// A signed wire transaction of `instructions`, paid by this wallet.
    /// Refuses anything but the Broker program and the compute budget
    /// program, for every kind of wallet; a local key also signs
    /// [`creates_token_account`] next to them.
    pub async fn sign(&self, program: &Pubkey, instructions: &[Instruction], blockhash: &[u8; 32]) -> Result<Vec<u8>> {
        let own: Vec<Instruction> = instructions
            .iter()
            .filter(|ix| !(self.creates_accounts() && creates_token_account(ix)))
            .cloned()
            .collect();
        if !allowed(&own, program) {
            bail!("the transaction calls a program outside the wallet's policy");
        }
        match self {
            Self::Local(key) => Ok(sign_transaction(key, instructions, blockhash)?.0),
            Self::Privy(privy) => {
                let unsigned = unsigned_wire(&compile_message(&privy.address, instructions, blockhash)?);
                privy.sign(&unsigned).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: Pubkey = [7; 32];

    fn ix(program_id: Pubkey) -> Instruction {
        Instruction {
            program_id,
            accounts: vec![],
            data: vec![1],
        }
    }

    #[test]
    fn only_the_broker_program_and_the_compute_budget_are_signed_for() {
        let budget = feed_kit::solana::set_compute_unit_limit(200_000);
        assert!(allowed(&[ix(PROGRAM)], &PROGRAM));
        assert!(allowed(&[budget.clone(), ix(PROGRAM)], &PROGRAM));
        // A token transfer, the system program, or a look-alike mixed in.
        assert!(!allowed(&[ix(PROGRAM), ix(crate::chain::TOKEN_PROGRAM)], &PROGRAM));
        assert!(!allowed(&[ix([0; 32])], &PROGRAM));
        assert!(!allowed(&[budget, ix([8; 32])], &PROGRAM));
        assert!(!allowed(&[], &PROGRAM), "nothing to sign is not a transaction");
    }

    #[tokio::test]
    async fn a_local_wallet_signs_what_the_policy_allows_and_nothing_else() {
        let wallet = Wallet::Local(Keypair::from_seed(&[5; 32]));
        let blockhash = [9; 32];
        let wire = wallet.sign(&PROGRAM, &[ix(PROGRAM)], &blockhash).await.unwrap();
        // The same bytes a signing service would have been handed, signed.
        let unsigned = unsigned_wire(&compile_message(&wallet.pubkey(), &[ix(PROGRAM)], &blockhash).unwrap());
        assert!(same_message(&unsigned, &wire));
        let refused = wallet.sign(&PROGRAM, &[ix(crate::chain::TOKEN_PROGRAM)], &blockhash).await;
        assert!(refused.unwrap_err().to_string().contains("outside the wallet's policy"));
        // Next to a Broker instruction it also pays for a token account to
        // exist, and for nothing else of the Associated Token program's.
        let create = crate::chain::create_ata(&wallet.pubkey(), &[3; 32], &[4; 32]);
        assert!(creates_token_account(&create));
        assert!(wallet.sign(&PROGRAM, &[create.clone(), ix(PROGRAM)], &blockhash).await.is_ok());
        assert!(wallet.sign(&PROGRAM, std::slice::from_ref(&create), &blockhash).await.is_err(), "never on its own");
        let mut other = create;
        other.data = vec![2];
        assert!(!creates_token_account(&other));
        assert!(wallet.sign(&PROGRAM, &[other, ix(PROGRAM)], &blockhash).await.is_err());
    }

    #[test]
    fn bytes_that_are_not_the_requested_message_are_not_sent() {
        let unsigned = unsigned_wire(b"the message the agent built");
        let mut signed = unsigned.clone();
        signed[1..65].fill(0xAB);
        assert!(same_message(&unsigned, &signed));
        // Not signed at all.
        assert!(!same_message(&unsigned, &unsigned));
        // One byte of the message changed (another recipient, another amount).
        let mut tampered = signed.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(!same_message(&unsigned, &tampered));
        // A second signer added, or a longer message.
        let mut two = signed.clone();
        two[0] = 2;
        assert!(!same_message(&unsigned, &two));
        let mut longer = signed.clone();
        longer.push(0);
        assert!(!same_message(&unsigned, &longer));
        assert!(!same_message(&[], &[]));
    }

    #[tokio::test]
    async fn the_server_wallet_authorizes_login_and_broker_transactions() {
        use axum::{http::HeaderMap, routing::{get, post}, Json, Router};
        use ring::signature::{KeyPair, ECDSA_P256_SHA256_ASN1};
        let der = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new()).unwrap();
        let wallet = Keypair::from_seed(&[5; 32]);
        let key = wallet.pubkey();
        let mut privy = Privy::new("app", "secret", "wallet", key).unwrap()
            .with_authorization(&format!("wallet-auth:{}", B64.encode(der.as_ref()))).unwrap();
        assert!(privy.sign_login("arbitrary message").await.is_err());
        assert!(privy.sign_login(&format!("Login to Query Filtering Service\nTimestamp: 1\nUser: {}", b58(&key))).await.is_err());
        let auth = privy.authorization.as_ref().unwrap().public_key().as_ref().to_vec();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let door = format!("http://{}", listener.local_addr().unwrap());
        privy.url = format!("{door}/rpc");
        let url = privy.url.clone();
        let challenge = format!("Login to Query Filtering Service\nTimestamp: {}\nUser: {}", feed_kit::now_s(), b58(&key));
        let app = Router::new()
            .route("/auth/challenge", get(move || async move { Json(json!({"challenge":challenge})) }))
            .route("/auth/login", post(move |Json(body): Json<Value>| async move {
                let key = Keypair::from_seed(&[5; 32]);
                assert_eq!(body["signature"], b58(&key.sign_message(body["challenge"].as_str().unwrap().as_bytes())));
                Json(json!({"token": "safe-token"}))
            }))
            .route("/rpc", post(move |headers: HeaderMap, Json(body): Json<Value>| async move {
                let expiry = headers["privy-request-expiry"].to_str().unwrap();
                let payload = format!(r#"{{"body":{body},"headers":{{"privy-app-id":"app","privy-request-expiry":"{expiry}"}},"method":"POST","url":"{url}","version":1}}"#);
                let signature = B64.decode(headers["privy-authorization-signature"].as_bytes()).unwrap();
                UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, auth).verify(payload.as_bytes(), &signature).unwrap();
                assert_eq!(headers["privy-app-id"], "app");
                assert_eq!(body["params"]["encoding"], "base64");
                if body["method"] == "signMessage" {
                    let message = B64.decode(body["params"]["message"].as_str().unwrap()).unwrap();
                    Json(json!({"data":{"signature":B64.encode(wallet.sign_message(&message))}}))
                } else {
                    assert_eq!(body["method"], "signTransaction");
                    let mut tx = B64.decode(body["params"]["transaction"].as_str().unwrap()).unwrap();
                    let signature = wallet.sign_message(&tx[65..]);
                    tx[1..65].copy_from_slice(&signature);
                    Json(json!({"data":{"signed_transaction": B64.encode(tx)}}))
                }
            }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        assert_eq!(privy.rollup(&door).await.unwrap().url(), format!("{door}/?token=safe-token"));
        let instructions = [ix(PROGRAM)];
        let blockhash = [2; 32];
        let signed = Wallet::Privy(privy).sign(&PROGRAM, &instructions, &blockhash).await.unwrap();
        let expected = Wallet::Local(Keypair::from_seed(&[5; 32])).sign(&PROGRAM, &instructions, &blockhash).await.unwrap();
        assert_eq!(signed, expected);
    }

    #[test]
    fn the_signed_transaction_is_read_from_the_documented_answer() {
        // Hand-written from Privy's documented response shape.
        let body = json!({"method": "signTransaction", "data": {"signed_transaction": B64.encode([1, 2, 3]), "encoding": "base64"}});
        assert_eq!(signed_from_response(&body).unwrap(), [1, 2, 3]);
        assert!(signed_from_response(&json!({"error": "policy violation"})).is_err());
        assert!(signed_from_response(&json!({"data": {"signed_transaction": "***"}})).is_err());
        assert!(Privy::new("", "secret", "wallet", [1; 32]).is_err());
    }
}
