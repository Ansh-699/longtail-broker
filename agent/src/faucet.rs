//! Starter kits for visitors with an empty devnet wallet: one transaction,
//! signed and paid by the faucet key, that creates the visitor's two token
//! accounts and sends a little of the market token, of the quote token and
//! of SOL. Devnet test tokens, and a bounded number of them.
//!
//! The bounds are strict and kept in SQLite (`faucet_kits`, in the house
//! service's `BROKER_DB`): one kit per address, ever; `FAUCET_KITS_PER_HOUR`
//! in any hour; `FAUCET_KITS_PER_DAY` in a UTC day. A place is reserved in
//! one SQLite transaction before anything is sent, so two requests at once
//! cannot both take the last one, and released when the transaction was
//! refused, so a refusal costs the visitor nothing.

use std::{path::Path, sync::Arc, sync::Mutex};

use anyhow::{anyhow, Context, Result};
use feed_kit::{
    rpc::Rpc,
    solana::{b58, pubkey, sign_transaction, AccountMeta, Instruction, Keypair, Pubkey},
};
use rusqlite::{params, Connection, TransactionBehavior};

use crate::{
    caps::{day_start, DAY},
    chain::{ata, create_ata, SYSTEM_PROGRAM, TOKEN_PROGRAM},
    net::{self, Landed},
};

/// Under this the faucet gives nothing: it could not pay for many more kits.
pub const MIN_SOL_LAMPORTS: u64 = 20_000_000;
/// Under this `/status` reports the faucet as low.
pub const LOW_SOL_LAMPORTS: u64 = 50_000_000;
const HOUR: i64 = 3_600;

/// What one kit holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kit {
    /// `FAUCET_SOL_LAMPORTS`.
    pub sol_lamports: u64,
    /// `FAUCET_TOKEN_ATOMS` of the kit token.
    pub token_atoms: u64,
    /// `FAUCET_USDC_ATOMS` of the quote token.
    pub usdc_atoms: u64,
}

/// How many kits go out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KitCaps {
    /// `FAUCET_KITS_PER_DAY`, counted from 00:00 UTC.
    pub per_day: u64,
    /// `FAUCET_KITS_PER_HOUR`, in any 3,600 seconds.
    pub per_hour: u64,
}

/// 0.004 SOL, 5 tokens of 9 decimals, 0.08 of the quote token; 8 kits a day
/// and 2 an hour. Each is replaced by its variable when that is set; a value
/// that is not a whole number is an error, never a default.
pub fn kit_from_vars(var: impl Fn(&str) -> Option<String>) -> Result<(Kit, KitCaps)> {
    let read = |name: &str, default: u64| -> Result<u64> {
        match var(name).filter(|value| !value.trim().is_empty()) {
            Some(value) => value.trim().parse().map_err(|_| anyhow!("{name} is not a whole number: {value:?}")),
            None => Ok(default),
        }
    };
    Ok((
        Kit {
            sol_lamports: read("FAUCET_SOL_LAMPORTS", 4_000_000)?,
            token_atoms: read("FAUCET_TOKEN_ATOMS", 5_000_000_000)?,
            usdc_atoms: read("FAUCET_USDC_ATOMS", 80_000)?,
        },
        KitCaps {
            per_day: read("FAUCET_KITS_PER_DAY", 8)?,
            per_hour: read("FAUCET_KITS_PER_HOUR", 2)?,
        },
    ))
}

/// Why a kit was not given. Each has the HTTP status, the code and the
/// sentence `agent/API.md` documents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    BadAddress,
    AlreadyServed,
    HourlyCap { retry_at: i64 },
    DailyCap { retry_at: i64 },
    LowSol,
    LowTokens,
    /// Refused in simulation, failed on chain, or the chain could not be
    /// read: nothing was delivered.
    SendRefused,
    /// Sent and not seen in time: it may still land.
    Unconfirmed { signature: String },
    /// The faucet's own records could not be read or written.
    Records,
}

impl Refusal {
    pub fn status(&self) -> u16 {
        match self {
            Refusal::BadAddress => 400,
            Refusal::AlreadyServed | Refusal::HourlyCap { .. } | Refusal::DailyCap { .. } => 429,
            Refusal::LowSol | Refusal::LowTokens => 503,
            Refusal::SendRefused => 502,
            Refusal::Unconfirmed { .. } => 504,
            Refusal::Records => 500,
        }
    }

    pub fn reason(&self) -> &'static str {
        match self {
            Refusal::BadAddress => "bad_address",
            Refusal::AlreadyServed => "already_served",
            Refusal::HourlyCap { .. } => "hourly_cap",
            Refusal::DailyCap { .. } => "daily_cap",
            Refusal::LowSol => "low_sol",
            Refusal::LowTokens => "low_tokens",
            Refusal::SendRefused => "send_refused",
            Refusal::Unconfirmed { .. } => "unconfirmed",
            Refusal::Records => "internal",
        }
    }

    /// For the visitor.
    pub fn sentence(&self) -> String {
        match self {
            Refusal::BadAddress => "That is not a wallet address the faucet can send to.".into(),
            Refusal::AlreadyServed => "This address already had its starter kit. There is one kit per address.".into(),
            Refusal::HourlyCap { .. } => "The faucet has given its kits for this hour. Try again later.".into(),
            Refusal::DailyCap { .. } => "The faucet has given today's kits. It starts again at 00:00 UTC.".into(),
            Refusal::LowSol => "The faucet is short of devnet SOL and gives no kits until it is topped up.".into(),
            Refusal::LowTokens => "The faucet is short of test tokens and gives no kits until it is refilled.".into(),
            Refusal::SendRefused => "The kit transaction was refused. Nothing was sent and the kit was not counted; try again.".into(),
            Refusal::Unconfirmed { .. } => {
                "The kit transaction was sent and not confirmed in 45 seconds. It may still arrive, so it stays counted.".into()
            }
            Refusal::Records => "The faucet could not read its own records.".into(),
        }
    }

    /// True when nothing reached the visitor, so its place is given back.
    fn releases(&self) -> bool {
        matches!(self, Refusal::LowSol | Refusal::LowTokens | Refusal::SendRefused)
    }
}

/// Kits given, by address: `faucet_kits(address, ts, signature)`.
pub struct Ledger {
    conn: Mutex<Connection>,
}

/// Kits counted at one moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Used {
    pub today: u64,
    pub this_hour: u64,
    pub total: u64,
}

impl Ledger {
    fn with(conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS faucet_kits (
                address TEXT PRIMARY KEY,
                ts INTEGER NOT NULL,
                signature TEXT
            );
            CREATE INDEX IF NOT EXISTS faucet_kits_ts ON faucet_kits (ts);",
        )?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        Self::with(Connection::open(path).with_context(|| format!("opening {}", path.display()))?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Takes a place for `address` at `now`, or says which bound is in the
    /// way. Checked and written in one transaction.
    pub fn reserve(&self, address: &str, now: i64, caps: &KitCaps) -> Result<(), Refusal> {
        let mut conn = self.conn();
        let attempt = |conn: &mut Connection| -> rusqlite::Result<Result<(), Refusal>> {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let had: i64 = tx.query_row("SELECT COUNT(*) FROM faucet_kits WHERE address = ?1", [address], |row| row.get(0))?;
            if had > 0 {
                return Ok(Err(Refusal::AlreadyServed));
            }
            let (hour, oldest): (i64, Option<i64>) =
                tx.query_row("SELECT COUNT(*), MIN(ts) FROM faucet_kits WHERE ts > ?1", [now - HOUR], |row| Ok((row.get(0)?, row.get(1)?)))?;
            if hour as u64 >= caps.per_hour {
                return Ok(Err(Refusal::HourlyCap {
                    retry_at: oldest.unwrap_or(now) + HOUR,
                }));
            }
            let today: i64 = tx.query_row("SELECT COUNT(*) FROM faucet_kits WHERE ts >= ?1", [day_start(now)], |row| row.get(0))?;
            if today as u64 >= caps.per_day {
                return Ok(Err(Refusal::DailyCap {
                    retry_at: day_start(now) + DAY,
                }));
            }
            tx.execute("INSERT INTO faucet_kits (address, ts) VALUES (?1, ?2)", params![address, now])?;
            tx.commit()?;
            Ok(Ok(()))
        };
        attempt(&mut conn).unwrap_or(Err(Refusal::Records))
    }

    /// Gives back a place whose kit was never sent.
    pub fn release(&self, address: &str) -> Result<()> {
        self.conn()
            .execute("DELETE FROM faucet_kits WHERE address = ?1 AND signature IS NULL", [address])?;
        Ok(())
    }

    /// The kit's transaction, once there is one.
    pub fn sent(&self, address: &str, signature: &str) -> Result<()> {
        self.conn()
            .execute("UPDATE faucet_kits SET signature = ?2 WHERE address = ?1", params![address, signature])?;
        Ok(())
    }

    pub fn used(&self, now: i64) -> Result<Used> {
        let conn = self.conn();
        let count = |sql: &str, bound: i64| -> rusqlite::Result<u64> { conn.query_row(sql, [bound], |row| row.get::<_, i64>(0)).map(|n| n as u64) };
        Ok(Used {
            today: count("SELECT COUNT(*) FROM faucet_kits WHERE ts >= ?1", day_start(now))?,
            this_hour: count("SELECT COUNT(*) FROM faucet_kits WHERE ts > ?1", now - HOUR)?,
            total: count("SELECT COUNT(*) FROM faucet_kits WHERE ts >= ?1", i64::MIN)?,
        })
    }

    /// The bound that would refuse any new address at `now`, if one would.
    pub fn closed(&self, now: i64, caps: &KitCaps) -> Result<Option<Refusal>> {
        let used = self.used(now)?;
        Ok(if used.this_hour >= caps.per_hour {
            Some(Refusal::HourlyCap { retry_at: now + HOUR })
        } else if used.today >= caps.per_day {
            Some(Refusal::DailyCap {
                retry_at: day_start(now) + DAY,
            })
        } else {
            None
        })
    }
}

fn meta(pubkey: Pubkey, is_signer: bool, is_writable: bool) -> AccountMeta {
    AccountMeta {
        pubkey,
        is_signer,
        is_writable,
    }
}

/// The Token program's `Transfer` of `amount` from `owner`'s account.
fn token_transfer(owner: &Pubkey, mint: &Pubkey, to: &Pubkey, amount: u64) -> Instruction {
    let mut data = vec![3u8];
    data.extend_from_slice(&amount.to_le_bytes());
    Instruction {
        program_id: TOKEN_PROGRAM,
        accounts: vec![meta(ata(owner, mint), false, true), meta(ata(to, mint), false, true), meta(*owner, true, false)],
        data,
    }
}

/// The kit as one transaction's instructions: both token accounts of `to`
/// (created if missing, paid by the faucet), the two token transfers, and
/// the SOL.
pub fn kit_instructions(faucet: &Pubkey, to: &Pubkey, token_mint: &Pubkey, usdc_mint: &Pubkey, kit: &Kit) -> Vec<Instruction> {
    let mut sol = vec![2u8, 0, 0, 0];
    sol.extend_from_slice(&kit.sol_lamports.to_le_bytes());
    vec![
        create_ata(faucet, to, token_mint),
        create_ata(faucet, to, usdc_mint),
        token_transfer(faucet, token_mint, to, kit.token_atoms),
        token_transfer(faucet, usdc_mint, to, kit.usdc_atoms),
        Instruction {
            program_id: SYSTEM_PROGRAM,
            accounts: vec![meta(*faucet, true, true), meta(*to, false, true)],
            data: sol,
        },
    ]
}

/// What the faucet holds: lamports, kit token atoms, quote token atoms.
pub type Holdings = (u64, u64, u64);

pub struct Faucet {
    pub key: Keypair,
    pub l1: Arc<Rpc>,
    pub ledger: Ledger,
    pub kit: Kit,
    pub caps: KitCaps,
    /// The first market of `BROKER_MARKETS_JSON`.
    pub token_mint: Pubkey,
    pub token_symbol: String,
    /// The program's quote token.
    pub usdc_mint: Pubkey,
    /// Addresses that never get a kit: the service's own.
    pub own: Vec<Pubkey>,
}

impl Faucet {
    pub async fn holdings(&self) -> Result<Holdings> {
        let me = self.key.pubkey();
        Ok((
            net::balance(&self.l1, &me).await?,
            net::token_balance(&self.l1, &ata(&me, &self.token_mint)).await?,
            net::token_balance(&self.l1, &ata(&me, &self.usdc_mint)).await?,
        ))
    }

    /// Why the faucet cannot pay for a kit out of `held`, if it cannot.
    pub fn short(&self, (lamports, tokens, usdc): Holdings) -> Option<Refusal> {
        if lamports < MIN_SOL_LAMPORTS {
            Some(Refusal::LowSol)
        } else if tokens < self.kit.token_atoms || usdc < self.kit.usdc_atoms {
            Some(Refusal::LowTokens)
        } else {
            None
        }
    }

    /// Sends one kit to `address` and returns its confirmed signature.
    pub async fn give(&self, address: &str, now: i64) -> Result<String, Refusal> {
        let to = pubkey(address.trim()).map_err(|_| Refusal::BadAddress)?;
        if to == self.key.pubkey() || self.own.contains(&to) {
            return Err(Refusal::BadAddress);
        }
        // The same spelling whatever was typed.
        let address = b58(&to);
        // The bounds first, from SQLite alone: a repeat or a full hour costs no RPC call.
        self.ledger.reserve(&address, now, &self.caps)?;
        let sent = self.send(&to).await;
        let recorded = match &sent {
            Ok(signature) | Err(Refusal::Unconfirmed { signature }) => self.ledger.sent(&address, signature),
            Err(refusal) if refusal.releases() => self.ledger.release(&address),
            Err(_) => Ok(()),
        };
        if let Err(error) = recorded {
            tracing::error!("faucet records for {address}: {error:#}");
        }
        sent
    }

    async fn send(&self, to: &Pubkey) -> Result<String, Refusal> {
        let refused = |what: &str, error: anyhow::Error| {
            tracing::warn!("faucet: {what}: {error:#}");
            Refusal::SendRefused
        };
        let held = self.holdings().await.map_err(|error| refused("reading its balances", error))?;
        if let Some(short) = self.short(held) {
            return Err(short);
        }
        let instructions = kit_instructions(&self.key.pubkey(), to, &self.token_mint, &self.usdc_mint, &self.kit);
        let blockhash = self.l1.latest_blockhash().await.map_err(|error| refused("no blockhash", error))?;
        let (wire, _) = sign_transaction(&self.key, &instructions, &blockhash).map_err(|error| refused("signing", error))?;
        // Simulated by the RPC first (`net::solana_rpc`): a refusal costs nothing.
        let signature = self.l1.send_transaction(&wire).await.map_err(|error| refused("the RPC refused the kit", error))?;
        match net::confirm(&self.l1, &signature).await {
            Landed::Yes => Ok(signature),
            Landed::Failed(error) => Err(refused("the kit failed on chain", anyhow!("{signature}: {error}"))),
            // ponytail: stays counted even if it never lands; an operator
            // deletes the row. Check the signature again after its blockhash
            // expired if this turns out to happen.
            Landed::Unseen => Err(Refusal::Unconfirmed { signature }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::tests::mock_rpc;
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicBool, Ordering};

    const CAPS: KitCaps = KitCaps { per_day: 8, per_hour: 2 };
    const KIT: Kit = Kit {
        sol_lamports: 4_000_000,
        token_atoms: 5_000_000_000,
        usdc_atoms: 80_000,
    };
    /// 12:00 UTC on 14 Dec 2026.
    const NOON: i64 = 1_797_206_400 + 12 * 3_600;

    #[test]
    fn the_kit_and_its_bounds_come_from_the_environment_or_their_defaults() {
        assert_eq!(kit_from_vars(|_| None).unwrap(), (KIT, CAPS));
        let set = |name: &str| match name {
            "FAUCET_SOL_LAMPORTS" => Some("1".to_string()),
            "FAUCET_KITS_PER_HOUR" => Some(" 5 ".to_string()),
            "FAUCET_KITS_PER_DAY" => Some(String::new()),
            _ => None,
        };
        let (kit, caps) = kit_from_vars(set).unwrap();
        assert_eq!((kit.sol_lamports, kit.token_atoms, caps.per_hour, caps.per_day), (1, 5_000_000_000, 5, 8));
        let refused = kit_from_vars(|name| (name == "FAUCET_KITS_PER_DAY").then(|| "eight".to_string()));
        assert!(refused.unwrap_err().to_string().contains("FAUCET_KITS_PER_DAY"));
    }

    #[test]
    fn one_kit_per_address_ever() {
        let ledger = Ledger::in_memory().unwrap();
        assert_eq!(ledger.reserve("alice", NOON, &CAPS), Ok(()));
        assert_eq!(ledger.reserve("alice", NOON + 1, &CAPS), Err(Refusal::AlreadyServed));
        // Not the next day either, nor the next year.
        assert_eq!(ledger.reserve("alice", NOON + DAY, &CAPS), Err(Refusal::AlreadyServed));
        assert_eq!(ledger.reserve("alice", NOON + 365 * DAY, &CAPS), Err(Refusal::AlreadyServed));
        assert_eq!(ledger.used(NOON + 1).unwrap(), Used { today: 1, this_hour: 1, total: 1 });
        assert_eq!((Refusal::AlreadyServed.status(), Refusal::AlreadyServed.reason()), (429, "already_served"));
    }

    #[test]
    fn two_kits_in_any_hour() {
        let ledger = Ledger::in_memory().unwrap();
        assert_eq!(ledger.reserve("a", NOON, &CAPS), Ok(()));
        assert_eq!(ledger.reserve("b", NOON + 600, &CAPS), Ok(()));
        // The hour is the last 3,600 seconds, not the clock hour: the next
        // place opens when the oldest of the two is an hour old.
        assert_eq!(ledger.reserve("c", NOON + 700, &CAPS), Err(Refusal::HourlyCap { retry_at: NOON + 3_600 }));
        assert_eq!(ledger.reserve("c", NOON + 3_599, &CAPS), Err(Refusal::HourlyCap { retry_at: NOON + 3_600 }));
        assert_eq!(ledger.closed(NOON + 700, &CAPS).unwrap().map(|refusal| refusal.reason()), Some("hourly_cap"));
        assert_eq!(ledger.reserve("c", NOON + 3_600, &CAPS), Ok(()));
        assert_eq!(ledger.reserve("d", NOON + 3_601, &CAPS), Err(Refusal::HourlyCap { retry_at: NOON + 600 + 3_600 }));
        // A refused address was not written: it is not "already served" later.
        assert_eq!(ledger.reserve("d", NOON + 3 * 3_600, &CAPS), Ok(()));
        assert_eq!(Refusal::HourlyCap { retry_at: 0 }.status(), 429);
    }

    #[test]
    fn eight_kits_in_a_utc_day() {
        let ledger = Ledger::in_memory().unwrap();
        let day = day_start(NOON);
        // Two an hour from 00:00: the eighth is given at 03:01.
        for kit in 0..8 {
            let at = day + (kit / 2) * 3_600 + (kit % 2) * 60;
            assert_eq!(ledger.reserve(&format!("address-{kit}"), at, &CAPS), Ok(()), "kit {kit}");
        }
        assert_eq!(ledger.used(NOON).unwrap(), Used { today: 8, this_hour: 0, total: 8 });
        assert_eq!(ledger.reserve("ninth", NOON, &CAPS), Err(Refusal::DailyCap { retry_at: day + DAY }));
        assert_eq!(ledger.reserve("ninth", day + DAY - 1, &CAPS), Err(Refusal::DailyCap { retry_at: day + DAY }));
        assert_eq!(ledger.closed(NOON, &CAPS).unwrap(), Some(Refusal::DailyCap { retry_at: day + DAY }));
        // 00:00 UTC: a new day.
        assert_eq!(ledger.reserve("ninth", day + DAY, &CAPS), Ok(()));
        assert_eq!(ledger.used(day + DAY).unwrap(), Used { today: 1, this_hour: 1, total: 9 });
        assert_eq!((Refusal::DailyCap { retry_at: 0 }.status(), Refusal::DailyCap { retry_at: 0 }.reason()), (429, "daily_cap"));
        assert!(ledger.closed(day + DAY + 7_200, &CAPS).unwrap().is_none());
    }

    #[test]
    fn a_released_place_is_free_again_and_a_sent_one_is_not() {
        let ledger = Ledger::in_memory().unwrap();
        ledger.reserve("a", NOON, &CAPS).unwrap();
        ledger.reserve("b", NOON, &CAPS).unwrap();
        assert!(ledger.reserve("c", NOON, &CAPS).is_err());
        // b's transaction was refused: its place goes to c, and b may ask again.
        ledger.release("b").unwrap();
        assert_eq!(ledger.reserve("c", NOON, &CAPS), Ok(()));
        ledger.release("c").unwrap();
        assert_eq!(ledger.reserve("b", NOON, &CAPS), Ok(()));
        // Once a kit has a transaction, releasing does nothing.
        ledger.sent("a", "5ig").unwrap();
        ledger.release("a").unwrap();
        assert_eq!(ledger.reserve("a", NOON + DAY, &CAPS), Err(Refusal::AlreadyServed));
        assert_eq!(ledger.used(NOON).unwrap().total, 2);
    }

    #[test]
    fn the_counts_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("broker-faucet-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("buyer.sqlite");
        let _ = std::fs::remove_file(&path);
        Ledger::open(&path).unwrap().reserve("a", NOON, &CAPS).unwrap();
        assert_eq!(Ledger::open(&path).unwrap().reserve("a", NOON + 9, &CAPS), Err(Refusal::AlreadyServed));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_kit_is_one_transaction_that_creates_both_accounts_and_sends_all_three() {
        let (faucet, to, token, usdc) = ([1; 32], [2; 32], [3; 32], [4; 32]);
        let kit = kit_instructions(&faucet, &to, &token, &usdc, &KIT);
        assert_eq!(kit.len(), 5);
        // Both of the visitor's token accounts, paid by the faucet, idempotent.
        for (ix, mint) in [(&kit[0], token), (&kit[1], usdc)] {
            assert_eq!(ix.program_id, broker::token::ATA_PROGRAM_ID.to_bytes());
            assert_eq!(ix.data, [1]);
            assert_eq!((ix.accounts[0].pubkey, ix.accounts[0].is_signer), (faucet, true));
            assert_eq!((ix.accounts[1].pubkey, ix.accounts[2].pubkey, ix.accounts[3].pubkey), (ata(&to, &mint), to, mint));
        }
        // Token `Transfer` (3) of each amount, from the faucet's own accounts.
        for (ix, mint, amount) in [(&kit[2], token, KIT.token_atoms), (&kit[3], usdc, KIT.usdc_atoms)] {
            assert_eq!(ix.program_id, TOKEN_PROGRAM);
            assert_eq!(ix.data, [vec![3u8], amount.to_le_bytes().to_vec()].concat());
            assert_eq!((ix.accounts[0].pubkey, ix.accounts[1].pubkey), (ata(&faucet, &mint), ata(&to, &mint)));
            assert_eq!((ix.accounts[2].pubkey, ix.accounts[2].is_signer, ix.accounts[2].is_writable), (faucet, true, false));
        }
        // System `Transfer` (2) of the SOL.
        assert_eq!(kit[4].program_id, SYSTEM_PROGRAM);
        assert_eq!(kit[4].data, [vec![2u8, 0, 0, 0], 4_000_000u64.to_le_bytes().to_vec()].concat());
        assert_eq!((kit[4].accounts[0].pubkey, kit[4].accounts[1].pubkey), (faucet, to));
        // It fits one packet, signed by the faucet alone.
        let (wire, _) = sign_transaction(&Keypair::from_seed(&[7; 32]), &kit_instructions(&Keypair::from_seed(&[7; 32]).pubkey(), &to, &token, &usdc, &KIT), &[9; 32]).unwrap();
        assert!(wire.len() <= 1232 && wire[0] == 1, "{} bytes", wire.len());
    }

    /// A faucet on a mock RPC holding `lamports` and enough of both tokens,
    /// whose `sendTransaction` is refused while `refuse` is set.
    async fn faucet(lamports: u64, tokens: u64, refuse: Arc<AtomicBool>) -> (Faucet, Arc<Mutex<Vec<Value>>>) {
        let token_account = |amount: u64| {
            use base64::{engine::general_purpose::STANDARD, Engine};
            let mut data = vec![0u8; 165];
            data[64..72].copy_from_slice(&amount.to_le_bytes());
            json!({"data": [STANDARD.encode(data), "base64"]})
        };
        let key = Keypair::from_seed(&[7; 32]);
        let token_ata = b58(&ata(&key.pubkey(), &[3; 32]));
        let (url, seen) = mock_rpc(move |method, params| match method {
            "getBalance" => Ok(json!({"value": lamports})),
            "getMultipleAccounts" => Ok(json!({"value": [token_account(if params[0][0] == token_ata.as_str() { tokens } else { 1_000_000 })]})),
            "getLatestBlockhash" => Ok(json!({"value": {"blockhash": b58(&[9; 32])}})),
            "sendTransaction" if refuse.load(Ordering::SeqCst) => Err(json!({"code": -32002, "message": "Transaction simulation failed"})),
            "sendTransaction" => Ok(json!("5igKit")),
            "getSignatureStatuses" => Ok(json!({"value": [{"err": null}]})),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let faucet = Faucet {
            key,
            l1: Arc::new(net::solana_rpc(&url, None).unwrap()),
            ledger: Ledger::in_memory().unwrap(),
            kit: KIT,
            caps: CAPS,
            token_mint: [3; 32],
            token_symbol: "devSAMO".into(),
            usdc_mint: [4; 32],
            own: vec![[8; 32]],
        };
        (faucet, seen)
    }

    fn sends(seen: &Arc<Mutex<Vec<Value>>>) -> usize {
        seen.lock().unwrap().iter().filter(|body| body["method"] == "sendTransaction").count()
    }

    #[tokio::test]
    async fn a_kit_is_given_once_and_a_refused_send_gives_the_place_back() {
        let refuse = Arc::new(AtomicBool::new(true));
        let (faucet, seen) = faucet(1_000_000_000, 50_000_000_000, refuse.clone()).await;
        let visitor = b58(&[2; 32]);
        // Refused in simulation: nothing delivered, nothing counted.
        assert_eq!(faucet.give(&visitor, NOON).await, Err(Refusal::SendRefused));
        assert_eq!(faucet.ledger.used(NOON).unwrap().total, 0);
        assert_eq!((Refusal::SendRefused.status(), Refusal::SendRefused.reason()), (502, "send_refused"));
        // So the same address may ask again, and now it lands.
        refuse.store(false, Ordering::SeqCst);
        assert_eq!(faucet.give(&visitor, NOON + 5).await, Ok("5igKit".to_string()));
        assert_eq!(faucet.ledger.used(NOON + 5).unwrap(), Used { today: 1, this_hour: 1, total: 1 });
        assert_eq!(sends(&seen), 2);
        // The kit was sent with the simulation on.
        let sent = seen.lock().unwrap().iter().rfind(|body| body["method"] == "sendTransaction").cloned().unwrap();
        assert_eq!(sent["params"][1]["skipPreflight"], false);
        // A second kit for the same address, however it is spelled: refused before any RPC call.
        let calls = seen.lock().unwrap().len();
        assert_eq!(faucet.give(&format!(" {visitor} "), NOON + 6).await, Err(Refusal::AlreadyServed));
        assert_eq!(seen.lock().unwrap().len(), calls);
        // Not an address, and the service's own addresses.
        for bad in ["", "not-an-address", &b58(&faucet.key.pubkey()), &b58(&[8; 32])] {
            assert_eq!(faucet.give(bad, NOON).await, Err(Refusal::BadAddress), "{bad}");
        }
        assert_eq!(Refusal::BadAddress.status(), 400);
        // The hour's second kit, then the cap, with nothing sent for the third.
        assert!(faucet.give(&b58(&[5; 32]), NOON + 7).await.is_ok());
        assert_eq!(faucet.give(&b58(&[6; 32]), NOON + 8).await, Err(Refusal::HourlyCap { retry_at: NOON + 5 + 3_600 }));
        assert_eq!(sends(&seen), 3);
    }

    #[tokio::test]
    async fn a_faucet_short_of_sol_or_tokens_gives_nothing_and_counts_nothing() {
        let off = || Arc::new(AtomicBool::new(false));
        let visitor = b58(&[2; 32]);
        // Under 0.02 SOL.
        let (poor, seen) = faucet(MIN_SOL_LAMPORTS - 1, 50_000_000_000, off()).await;
        assert_eq!(poor.give(&visitor, NOON).await, Err(Refusal::LowSol));
        assert_eq!((sends(&seen), poor.ledger.used(NOON).unwrap().total), (0, 0));
        assert_eq!((Refusal::LowSol.status(), Refusal::LowSol.reason()), (503, "low_sol"));
        // Exactly 0.02 SOL is enough; one atom under a kit of the token is not.
        let (dry, seen) = faucet(MIN_SOL_LAMPORTS, KIT.token_atoms - 1, off()).await;
        assert_eq!(dry.give(&visitor, NOON).await, Err(Refusal::LowTokens));
        assert_eq!((sends(&seen), dry.ledger.used(NOON).unwrap().total), (0, 0));
        assert_eq!((Refusal::LowTokens.status(), Refusal::LowTokens.reason()), (503, "low_tokens"));
        let (enough, _) = faucet(MIN_SOL_LAMPORTS, KIT.token_atoms, off()).await;
        assert!(enough.give(&visitor, NOON).await.is_ok());
        // The quote token counts the same way.
        assert_eq!(enough.short((MIN_SOL_LAMPORTS, KIT.token_atoms, KIT.usdc_atoms - 1)), Some(Refusal::LowTokens));
        assert_eq!(enough.short((MIN_SOL_LAMPORTS, KIT.token_atoms, KIT.usdc_atoms)), None);
        // Every refusal has a sentence for the visitor.
        for refusal in [Refusal::BadAddress, Refusal::AlreadyServed, Refusal::LowSol, Refusal::LowTokens, Refusal::SendRefused, Refusal::Records] {
            assert!(refusal.sentence().ends_with('.'), "{refusal:?}");
        }
    }
}
