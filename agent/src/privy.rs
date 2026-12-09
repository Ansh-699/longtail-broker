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
use feed_kit::solana::{compile_message, pubkey, sign_transaction, Instruction, Keypair, Pubkey, COMPUTE_BUDGET_PROGRAM};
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
    wallet_id: String,
    address: Pubkey,
}

impl Privy {
    pub fn new(app_id: &str, app_secret: &str, wallet_id: &str, address: Pubkey) -> Result<Self> {
        if app_id.is_empty() || app_secret.is_empty() || wallet_id.is_empty() {
            bail!("the Privy app id, app secret and wallet id must not be empty");
        }
        Ok(Self {
            http: reqwest::Client::builder().timeout(std::time::Duration::from_secs(15)).build()?,
            app_id: app_id.into(),
            app_secret: app_secret.into(),
            wallet_id: wallet_id.into(),
            address,
        })
    }

    // ponytail: app-owned wallets only (basic auth). A wallet with an owner
    // key also needs the `privy-authorization-signature` header, a P-256
    // signature over the request; add it when the wallets get owners.
    async fn sign(&self, unsigned: &[u8]) -> Result<Vec<u8>> {
        let response = self
            .http
            .post(format!("https://api.privy.io/v1/wallets/{}/rpc", self.wallet_id))
            .basic_auth(&self.app_id, Some(&self.app_secret))
            .header("privy-app-id", &self.app_id)
            .json(&json!({"method": "signTransaction", "params": {"transaction": B64.encode(unsigned), "encoding": "base64"}}))
            .send()
            .await
            .map_err(|e| anyhow!("Privy request failed: {}", e.without_url()))?;
        let status = response.status();
        if !status.is_success() {
            // A policy refusal lands here; the body may quote the request.
            bail!("Privy answered {status}");
        }
        let body: Value = response.json().await.map_err(|_| anyhow!("Privy answered without JSON"))?;
        signed_from_response(&body)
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

    /// A signed wire transaction of `instructions`, paid by this wallet.
    /// Refuses anything but the Broker program and the compute budget
    /// program, for every kind of wallet.
    pub async fn sign(&self, program: &Pubkey, instructions: &[Instruction], blockhash: &[u8; 32]) -> Result<Vec<u8>> {
        if !allowed(instructions, program) {
            bail!("the transaction calls a program outside the wallet's policy");
        }
        match self {
            Self::Local(key) => Ok(sign_transaction(key, instructions, blockhash)?.0),
            Self::Privy(privy) => {
                let unsigned = unsigned_wire(&compile_message(&privy.address, instructions, blockhash)?);
                let signed = privy.sign(&unsigned).await?;
                if !same_message(&unsigned, &signed) {
                    bail!("Privy returned a different transaction than the one it was asked to sign");
                }
                Ok(signed)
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
