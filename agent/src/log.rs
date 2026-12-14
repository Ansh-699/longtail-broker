//! The decision log: every step the agent took for a mandate, with what it
//! read, the rule it applied and what came of it.
//!
//! `decisions(id, mandate, ts, kind, inputs_json, rule, output_json, tx_sig,
//! text)` in SQLite. `inputs_json` and `text` can hold figures derived from
//! CoinGecko data (depth, flow, the dump estimate). [`Log::purge`] removes
//! them and unexecuted estimates after 24 hours. What stays is the product's own
//! record: which rule fired, what the agent did and the transaction.
//!
//! The same file holds what the seller's caps count
//! (`seller_listings(listing, mandate, ts, closed)`: every listing the agent
//! made, and whether its book is closed) and the price line of the report
//! (`market_samples(mint, ts, mid_px)`: the mid price at each measurement,
//! kept for [`SAMPLE_KEEP_SECONDS`]).

use std::{path::Path, sync::Mutex};

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How long market-derived inputs are kept, in seconds.
pub const KEEP_SECONDS: i64 = 24 * 3600;
/// How long price samples are kept: a mandate lives at most 30 days.
pub const SAMPLE_KEEP_SECONDS: i64 = 30 * 24 * 3600;
/// The least time between two samples of one token at an unchanged price.
pub const SAMPLE_GAP_SECONDS: i64 = 60;
const PURGED: &str = r#"{"purged":true}"#;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub id: i64,
    pub mandate: String,
    pub ts: i64,
    /// `list`, `open`, `clear`, `settle`, `withdraw`, `slice`, `wait`, ...
    pub kind: String,
    pub inputs: Value,
    pub rule: String,
    pub output: Value,
    pub tx_sig: Option<String>,
    pub text: String,
}

pub struct NewDecision<'a> {
    pub mandate: &'a str,
    pub ts: i64,
    pub kind: &'a str,
    pub inputs: &'a Value,
    pub rule: &'a str,
    pub output: &'a Value,
    pub text: &'a str,
}

pub struct Log {
    conn: Mutex<Connection>,
}

fn decision(row: &Row) -> rusqlite::Result<Decision> {
    let json = |index: usize| -> rusqlite::Result<Value> {
        let text: String = row.get(index)?;
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    };
    Ok(Decision {
        id: row.get(0)?,
        mandate: row.get(1)?,
        ts: row.get(2)?,
        kind: row.get(3)?,
        inputs: json(4)?,
        rule: row.get(5)?,
        output: json(6)?,
        tx_sig: row.get(7)?,
        text: row.get(8)?,
    })
}

const COLUMNS: &str = "id, mandate, ts, kind, inputs_json, rule, output_json, tx_sig, text";

impl Log {
    fn with(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS decisions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                mandate TEXT NOT NULL,
                ts INTEGER NOT NULL,
                kind TEXT NOT NULL,
                inputs_json TEXT NOT NULL,
                rule TEXT NOT NULL,
                output_json TEXT NOT NULL,
                tx_sig TEXT,
                text TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS decisions_mandate ON decisions (mandate, id);
            CREATE TABLE IF NOT EXISTS seller_listings (
                listing TEXT PRIMARY KEY,
                mandate TEXT NOT NULL,
                ts INTEGER NOT NULL,
                closed INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS market_samples (
                mint TEXT NOT NULL,
                ts INTEGER NOT NULL,
                mid_px INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS market_samples_mint ON market_samples (mint, ts);",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        Self::with(Connection::open(path).with_context(|| format!("opening {}", path.display()))?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    pub(crate) fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Appends a decision and returns its id.
    pub fn record(&self, d: &NewDecision) -> Result<i64> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO decisions (mandate, ts, kind, inputs_json, rule, output_json, text)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![d.mandate, d.ts, d.kind, d.inputs.to_string(), d.rule, d.output.to_string(), d.text],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Records a decision unless it repeats the mandate's last one (same
    /// kind and output): a loop that waits for the same reason every 15
    /// seconds writes one row, not thousands.
    pub fn record_change(&self, d: &NewDecision) -> Result<Option<i64>> {
        let last = self.last(d.mandate)?;
        if last.is_some_and(|last| last.kind == d.kind && last.output == *d.output) {
            return Ok(None);
        }
        self.record(d).map(Some)
    }

    /// The transaction a decision led to, once it landed.
    pub fn set_signature(&self, id: i64, signature: &str) -> Result<()> {
        let changed = self
            .conn()
            .execute("UPDATE decisions SET tx_sig = ?2 WHERE id = ?1", params![id, signature])?;
        anyhow::ensure!(changed == 1, "no decision {id}");
        Ok(())
    }

    /// A mandate's decisions, oldest first. A slow seller tick or restart
    /// must not expose expired estimates to either API route.
    pub fn for_mandate(&self, mandate: &str, now: i64) -> Result<Vec<Decision>> {
        self.purge(now)?;
        let conn = self.conn();
        let mut statement =
            conn.prepare(&format!("SELECT {COLUMNS} FROM decisions WHERE mandate = ?1 ORDER BY id"))?;
        let rows = statement.query_map([mandate], decision)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The mandate's most recent decision.
    pub fn last(&self, mandate: &str) -> Result<Option<Decision>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {COLUMNS} FROM decisions WHERE mandate = ?1 ORDER BY id DESC LIMIT 1"),
                [mandate],
                decision,
            )
            .optional()?)
    }

    /// True when a decision of `kind` for `mandate` has a transaction: how
    /// the agent knows an auction was opened without reading a sealed book.
    pub fn landed(&self, mandate: &str, kind: &str, output: &Value) -> Result<bool> {
        let count: i64 = self.conn().query_row(
            "SELECT COUNT(*) FROM decisions
             WHERE mandate = ?1 AND kind = ?2 AND output_json = ?3 AND tx_sig IS NOT NULL",
            params![mandate, kind, output.to_string()],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    /// True when the mandate has a decision of `kind` with exactly `output`:
    /// how a one-off note (a refund that could not be paid) is written once.
    pub fn exists(&self, mandate: &str, kind: &str, output: &Value) -> Result<bool> {
        let count: i64 = self.conn().query_row(
            "SELECT COUNT(*) FROM decisions WHERE mandate = ?1 AND kind = ?2 AND output_json = ?3",
            params![mandate, kind, output.to_string()],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    /// The latest decisions across every mandate, newest first, at most
    /// `limit` (and at most 200).
    pub fn recent(&self, limit: usize, now: i64) -> Result<Vec<Decision>> {
        self.purge(now)?;
        let conn = self.conn();
        let mut statement = conn.prepare(&format!("SELECT {COLUMNS} FROM decisions ORDER BY id DESC LIMIT ?1"))?;
        let rows = statement.query_map([limit.clamp(1, 200) as i64], decision)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The agent has this listing out: counted once, from the first time it
    /// is seen (the transaction that made it, or the first tick after a
    /// restart that lost that moment).
    pub fn listing_seen(&self, listing: &str, mandate: &str, now: i64) -> Result<()> {
        self.conn().execute(
            "INSERT OR IGNORE INTO seller_listings (listing, mandate, ts) VALUES (?1, ?2, ?3)",
            params![listing, mandate, now],
        )?;
        Ok(())
    }

    /// The listing's book is closed: its rent is back and it no longer
    /// counts as out. It still counts towards the day it was made on.
    pub fn listing_closed(&self, listing: &str) -> Result<()> {
        self.conn()
            .execute("UPDATE seller_listings SET closed = 1 WHERE listing = ?1 AND closed = 0", [listing])?;
        Ok(())
    }

    /// Listings whose book is not closed yet.
    pub fn live_listings(&self) -> Result<u64> {
        let count: i64 = self
            .conn()
            .query_row("SELECT COUNT(*) FROM seller_listings WHERE closed = 0", [], |row| row.get(0))?;
        Ok(count as u64)
    }

    /// Listings made at or after `since` (the start of the UTC day).
    pub fn listings_since(&self, since: i64) -> Result<u64> {
        let count: i64 = self
            .conn()
            .query_row("SELECT COUNT(*) FROM seller_listings WHERE ts >= ?1", [since], |row| row.get(0))?;
        Ok(count as u64)
    }

    /// Keeps the mid price of a measurement for the report's line: one
    /// point when the price changed, or when the last one is a minute old.
    pub fn sample(&self, mint: &str, ts: i64, mid_px: u64) -> Result<bool> {
        let Ok(mid_px) = i64::try_from(mid_px) else {
            return Ok(false);
        };
        let conn = self.conn();
        let last: Option<(i64, i64)> = conn
            .query_row(
                "SELECT ts, mid_px FROM market_samples WHERE mint = ?1 ORDER BY ts DESC LIMIT 1",
                [mint],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if last.is_some_and(|(at, px)| ts <= at || (px == mid_px && ts - at < SAMPLE_GAP_SECONDS)) {
            return Ok(false);
        }
        conn.execute("INSERT INTO market_samples (mint, ts, mid_px) VALUES (?1, ?2, ?3)", params![mint, ts, mid_px])?;
        Ok(true)
    }

    /// The token's price line from `from` to `to`, oldest first, as
    /// `(ts, mid_px)`, thinned evenly to at most `points`.
    pub fn samples(&self, mint: &str, from: i64, to: i64, points: usize) -> Result<Vec<(i64, u64)>> {
        let conn = self.conn();
        let mut statement =
            conn.prepare("SELECT ts, mid_px FROM market_samples WHERE mint = ?1 AND ts >= ?2 AND ts <= ?3 ORDER BY ts")?;
        let rows = statement.query_map(params![mint, from, to], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?;
        let all: Vec<(i64, u64)> = rows
            .map(|row| row.map(|(ts, px)| (ts, px as u64)))
            .collect::<rusqlite::Result<_>>()?;
        let points = points.max(2);
        if all.len() <= points {
            return Ok(all);
        }
        // Evenly spaced, first and last always kept.
        let last = all.len() - 1;
        Ok((0..points).map(|index| all[index * last / (points - 1)]).collect())
    }

    /// Waits can include a market impact estimate, failed steps a proposed
    /// slice. Keep actual fills, transaction signatures and the open marker.
    pub fn purge(&self, now: i64) -> Result<usize> {
        self.conn()
            .execute("DELETE FROM market_samples WHERE ts <= ?1", [now - SAMPLE_KEEP_SECONDS])?;
        Ok(self.conn().execute(
            "UPDATE decisions SET inputs_json = ?2, text = rule || '.',
                output_json = CASE WHEN kind IN ('wait', 'failed') THEN ?2 ELSE output_json END
             WHERE ts <= ?1 AND (inputs_json != ?2 OR (kind IN ('wait', 'failed') AND output_json != ?2))",
            params![now - KEEP_SECONDS, PURGED],
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const M: &str = "mandate-one";

    fn slice(ts: i64, qty: u64) -> (Value, Value) {
        (
            json!({"net_buy_qty": qty * 10, "impact_bps": 3, "quote_out": qty * 9 / 10, "ts": ts}),
            json!({"action": "slice", "qty": qty}),
        )
    }

    fn record(log: &Log, mandate: &str, ts: i64, kind: &str, inputs: &Value, output: &Value) -> i64 {
        log.record(&NewDecision {
            mandate,
            ts,
            kind,
            inputs,
            rule: "Slice: a tenth of net buying",
            output,
            text: "Buyers took 300 tokens, so the agent sold 30.",
        })
        .unwrap()
    }

    #[test]
    fn decisions_come_back_in_order_with_everything_that_was_written() {
        let log = Log::in_memory().unwrap();
        let (inputs, output) = slice(1_000, 30);
        let first = record(&log, M, 1_000, "slice", &inputs, &output);
        let second = record(&log, M, 1_060, "slice", &inputs, &json!({"action": "slice", "qty": 31}));
        record(&log, "another", 1_030, "list", &json!({}), &json!({}));
        assert!(second > first);

        let rows = log.for_mandate(M, 1_060).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            Decision {
                id: first,
                mandate: M.into(),
                ts: 1_000,
                kind: "slice".into(),
                inputs,
                rule: "Slice: a tenth of net buying".into(),
                output,
                tx_sig: None,
                text: "Buyers took 300 tokens, so the agent sold 30.".into(),
            }
        );
        assert_eq!(rows[1].id, second);
        assert_eq!(log.last(M).unwrap().unwrap().id, second);
        assert!(log.for_mandate("nobody", 1_060).unwrap().is_empty());
        assert!(log.last("nobody").unwrap().is_none());
    }

    #[test]
    fn a_decision_gets_its_transaction_once_it_lands() {
        let log = Log::in_memory().unwrap();
        let (inputs, output) = slice(1_000, 30);
        let id = record(&log, M, 1_000, "slice", &inputs, &output);
        assert!(!log.landed(M, "slice", &output).unwrap());
        log.set_signature(id, "5sig").unwrap();
        assert_eq!(log.last(M).unwrap().unwrap().tx_sig.as_deref(), Some("5sig"));
        assert!(log.landed(M, "slice", &output).unwrap());
        // Another output, another kind, another mandate: not this one.
        assert!(!log.landed(M, "slice", &json!({"action": "slice", "qty": 31})).unwrap());
        assert!(!log.landed(M, "open", &output).unwrap());
        assert!(!log.landed("another", "slice", &output).unwrap());
        assert!(log.set_signature(id + 100, "x").is_err());
    }

    #[test]
    fn waiting_for_the_same_reason_is_written_once() {
        let log = Log::in_memory().unwrap();
        let wait = json!({"action": "wait", "why": "no_buy_flow"});
        let new = |ts: i64, output: &Value| {
            log.record_change(&NewDecision {
                mandate: M,
                ts,
                kind: "wait",
                inputs: &json!({"ts": ts}),
                rule: "Wait",
                output,
                text: "Nothing to do.",
            })
            .unwrap()
        };
        assert!(new(1_000, &wait).is_some());
        assert!(new(1_015, &wait).is_none());
        assert!(new(1_030, &wait).is_none());
        // Another reason is news, and so is the first one coming back.
        assert!(new(1_045, &json!({"action": "wait", "why": "too_soon"})).is_some());
        assert!(new(1_060, &wait).is_some());
        assert_eq!(log.for_mandate(M, 1_060).unwrap().len(), 3);
    }

    #[test]
    fn market_inputs_and_text_are_gone_after_a_day_and_the_outcome_stays() {
        let log = Log::in_memory().unwrap();
        let now = 1_000_000;
        let (inputs, output) = slice(0, 30);
        let old = record(&log, M, now - KEEP_SECONDS, "slice", &inputs, &output);
        log.set_signature(old, "5old").unwrap();
        let fresh = record(&log, M, now - KEEP_SECONDS + 1, "slice", &inputs, &output);

        assert_eq!(log.purge(now).unwrap(), 1);
        let rows = log.for_mandate(M, now).unwrap();
        assert_eq!(rows[0].id, old);
        assert_eq!(rows[0].inputs, json!({"purged": true}));
        assert_eq!(rows[0].text, "Slice: a tenth of net buying.");
        // The product's own record is untouched.
        assert_eq!(rows[0].output, output);
        assert_eq!(rows[0].tx_sig.as_deref(), Some("5old"));
        assert_eq!(rows[0].rule, "Slice: a tenth of net buying");
        // Under a day old: kept whole.
        assert_eq!(rows[1].id, fresh);
        assert_eq!(rows[1].inputs, inputs);
        assert!(rows[1].text.contains("300 tokens"));

        // Nothing left to purge, until the second row ages too.
        assert_eq!(log.purge(now).unwrap(), 0);
        assert_eq!(log.purge(now + 1).unwrap(), 1);
        assert!(log.for_mandate(M, now + 1).unwrap().iter().all(|d| d.inputs == json!({"purged": true})));
    }

    #[test]
    fn reads_expire_unexecuted_estimates_even_between_seller_ticks() {
        let log = Log::in_memory().unwrap();
        let input = json!({"dump_px": 321});
        let open = json!({"action": "open", "listing": "first"});
        let id = record(&log, M, 0, "open", &input, &open);
        log.set_signature(id, "sig").unwrap();
        record(&log, M, 0, "wait", &input, &json!({"why": {"bps": 123}}));
        record(&log, M, 0, "failed", &input, &json!({"attempted": {"qty": 987}}));
        let rows = log.for_mandate(M, KEEP_SECONDS).unwrap();
        assert!(rows.iter().all(|d| d.inputs == json!({"purged": true})));
        assert!(rows[1..].iter().all(|d| d.output == json!({"purged": true})));
        assert!(log.landed(M, "open", &open).unwrap());
    }

    #[test]
    fn the_latest_decisions_of_every_mandate_come_newest_first() {
        let log = Log::in_memory().unwrap();
        let ids: Vec<i64> = (0..5)
            .map(|n| record(&log, if n % 2 == 0 { M } else { "another" }, 1_000 + n, "wait", &json!({}), &json!({"n": n})))
            .collect();
        let recent = log.recent(3, 2_000).unwrap();
        assert_eq!(recent.iter().map(|d| d.id).collect::<Vec<_>>(), [ids[4], ids[3], ids[2]]);
        assert_eq!(recent[1].mandate, "another");
        // A limit of nothing still shows one; a huge one shows what there is.
        assert_eq!(log.recent(0, 2_000).unwrap().len(), 1);
        assert_eq!(log.recent(10_000, 2_000).unwrap().len(), 5);
        assert!(log.exists(M, "wait", &json!({"n": 0})).unwrap());
        assert!(!log.exists(M, "wait", &json!({"n": 1})).unwrap(), "that one is another mandate's");
        assert!(!log.exists(M, "refund", &json!({"n": 0})).unwrap());
    }

    #[test]
    fn listings_are_counted_while_out_and_by_the_day_they_were_made() {
        let log = Log::in_memory().unwrap();
        let day = 1_797_206_400;
        assert_eq!((log.live_listings().unwrap(), log.listings_since(day).unwrap()), (0, 0));
        log.listing_seen("listing-1", M, day - 10).unwrap();
        log.listing_seen("listing-2", M, day + 5).unwrap();
        log.listing_seen("listing-3", "another", day + 9).unwrap();
        // Seen again on every tick: still one.
        log.listing_seen("listing-2", M, day + 500).unwrap();
        assert_eq!(log.live_listings().unwrap(), 3);
        assert_eq!(log.listings_since(day).unwrap(), 2, "the first was made yesterday");
        // A closed book frees its place and stays in the day's count.
        log.listing_closed("listing-2").unwrap();
        log.listing_closed("listing-2").unwrap();
        log.listing_closed("never-seen").unwrap();
        assert_eq!(log.live_listings().unwrap(), 2);
        assert_eq!(log.listings_since(day).unwrap(), 2);
        // Seeing a closed listing again does not reopen it.
        log.listing_seen("listing-2", M, day + 900).unwrap();
        assert_eq!(log.live_listings().unwrap(), 2);
        assert_eq!(log.listings_since(day + 86_400).unwrap(), 0, "a new day starts from nothing");
    }

    #[test]
    fn price_samples_make_the_report_line_and_do_not_pile_up() {
        let log = Log::in_memory().unwrap();
        assert!(log.sample("mint", 1_000, 10_038).unwrap());
        // The same price 30 seconds later adds nothing; a minute later, or a new price, does.
        assert!(!log.sample("mint", 1_030, 10_038).unwrap());
        assert!(log.sample("mint", 1_060, 10_038).unwrap());
        assert!(log.sample("mint", 1_075, 10_041).unwrap());
        assert!(!log.sample("mint", 1_075, 10_050).unwrap(), "one point a second at most");
        assert!(log.sample("other", 1_075, 7).unwrap());
        assert!(!log.sample("mint", 2_000, u64::MAX).unwrap(), "a price that does not fit is not kept");
        assert_eq!(log.samples("mint", 0, 5_000, 100).unwrap(), [(1_000, 10_038), (1_060, 10_038), (1_075, 10_041)]);
        assert_eq!(log.samples("mint", 1_001, 1_060, 100).unwrap(), [(1_060, 10_038)]);
        assert!(log.samples("nobody", 0, 5_000, 100).unwrap().is_empty());
        // A long line is thinned evenly and keeps both ends.
        for n in 0..100 {
            log.sample("long", 10_000 + n * 60, 500 + n as u64).unwrap();
        }
        let line = log.samples("long", 0, i64::MAX, 5).unwrap();
        assert_eq!(line.iter().map(|point| point.1).collect::<Vec<_>>(), [500, 524, 549, 574, 599]);
        // Samples older than thirty days go with the purge.
        assert_eq!(log.samples("mint", 0, 5_000, 100).unwrap().len(), 3);
        log.purge(1_060 + SAMPLE_KEEP_SECONDS).unwrap();
        assert_eq!(log.samples("mint", 0, 5_000, 100).unwrap(), [(1_075, 10_041)]);
    }

    #[test]
    fn the_log_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("broker-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("decisions.sqlite");
        let _ = std::fs::remove_file(&path);
        let (inputs, output) = slice(1_000, 30);
        let id = record(&Log::open(&path).unwrap(), M, 1_000, "slice", &inputs, &output);
        let reopened = Log::open(&path).unwrap();
        assert_eq!(reopened.last(M).unwrap().unwrap().id, id);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(Log::open("/nonexistent-directory/x.sqlite").is_err());
    }
}
