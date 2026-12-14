//! Failing steps wait longer each time instead of being sent again every
//! tick: 15 seconds after the first failure, doubling to 15 minutes, per
//! subject (a mandate, a listing, a bidder's lock) and kind of action.
//!
//! With the simulating sender (`net::solana_rpc`) a refused transaction
//! costs no fee, so this is not what protects the payer's SOL; it keeps a
//! step that cannot succeed from hammering the RPC, and bounds the fees of a
//! step that passes simulation and still fails on chain.
//!
//! Kept in memory: after a restart every step is tried once more.

use std::{collections::HashMap, sync::Mutex};

/// The first wait, in seconds.
pub const FIRST: i64 = 15;
/// The longest wait: 15 minutes.
pub const LONGEST: i64 = 900;

#[derive(Clone, Copy, Debug)]
struct Entry {
    failures: u32,
    retry_at: i64,
}

#[derive(Default)]
pub struct Backoff {
    entries: Mutex<HashMap<(String, &'static str), Entry>>,
}

/// The wait after `failures` failures in a row, at most `longest`.
pub fn delay(failures: u32, longest: i64) -> i64 {
    // 15 s doubled twenty times is half a year: more is never asked for.
    let doubled = FIRST << failures.saturating_sub(1).min(20);
    doubled.min(longest).max(1)
}

impl Backoff {
    pub fn new() -> Self {
        Self::default()
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<(String, &'static str), Entry>> {
        self.entries.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Seconds until `kind` may be tried for `subject` again; zero when it
    /// may be tried now.
    pub fn wait(&self, subject: &str, kind: &'static str, now: i64) -> i64 {
        self.entries()
            .get(&(subject.to_string(), kind))
            .map_or(0, |entry| (entry.retry_at - now).max(0))
    }

    pub fn ready(&self, subject: &str, kind: &'static str, now: i64) -> bool {
        self.wait(subject, kind, now) == 0
    }

    /// Records a failure and returns the seconds to wait before the next
    /// try: [`FIRST`], then double each time, up to [`LONGEST`].
    pub fn failed(&self, subject: &str, kind: &'static str, now: i64) -> i64 {
        self.failed_within(subject, kind, now, LONGEST)
    }

    /// [`Backoff::failed`] with a shorter ceiling, for a step that has a
    /// deadline of its own (a reveal).
    pub fn failed_within(&self, subject: &str, kind: &'static str, now: i64, longest: i64) -> i64 {
        let mut entries = self.entries();
        let entry = entries.entry((subject.to_string(), kind)).or_insert(Entry { failures: 0, retry_at: 0 });
        entry.failures = entry.failures.saturating_add(1);
        let wait = delay(entry.failures, longest);
        entry.retry_at = now.saturating_add(wait);
        wait
    }

    /// The step went through: the next failure starts from [`FIRST`] again.
    pub fn succeeded(&self, subject: &str, kind: &'static str) {
        self.entries().remove(&(subject.to_string(), kind));
    }

    /// Forgets everything about subjects `keep` rejects (closed mandates,
    /// finished listings), so the map does not grow for ever.
    pub fn retain(&self, keep: impl Fn(&str) -> bool) {
        self.entries().retain(|(subject, _), _| keep(subject));
    }

    pub fn len(&self) -> usize {
        self.entries().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_doubles_from_fifteen_seconds_to_fifteen_minutes() {
        let waits: Vec<i64> = (1..=9).map(|failures| delay(failures, LONGEST)).collect();
        assert_eq!(waits, [15, 30, 60, 120, 240, 480, 900, 900, 900]);
        assert_eq!(delay(u32::MAX, LONGEST), 900);
        assert_eq!(delay(0, LONGEST), 15);
        // A step with its own deadline is never put off for long.
        assert_eq!((1..=4).map(|failures| delay(failures, 30)).collect::<Vec<_>>(), [15, 30, 30, 30]);
    }

    #[test]
    fn a_failing_step_is_not_tried_again_until_its_wait_is_over() {
        let backoff = Backoff::new();
        let now = 1_000;
        assert!(backoff.ready("mandate-1", "list", now));
        assert_eq!(backoff.failed("mandate-1", "list", now), 15);
        assert!(!backoff.ready("mandate-1", "list", now));
        assert_eq!(backoff.wait("mandate-1", "list", now + 5), 10);
        assert!(!backoff.ready("mandate-1", "list", now + 14));
        assert!(backoff.ready("mandate-1", "list", now + 15));
        // Tried at +15 and failed again: 30 seconds from then.
        assert_eq!(backoff.failed("mandate-1", "list", now + 15), 30);
        assert!(!backoff.ready("mandate-1", "list", now + 44));
        assert!(backoff.ready("mandate-1", "list", now + 45));
        // Seven more failures: the wait stops growing at 15 minutes.
        let mut at = now + 45;
        let mut last = 0;
        for _ in 0..7 {
            last = backoff.failed("mandate-1", "list", at);
            at += last;
        }
        assert_eq!(last, 900);
        assert!(!backoff.ready("mandate-1", "list", at - 1));
        assert!(backoff.ready("mandate-1", "list", at));
    }

    #[test]
    fn each_subject_and_kind_waits_on_its_own_and_success_resets_it() {
        let backoff = Backoff::new();
        backoff.failed("mandate-1", "list", 0);
        backoff.failed("mandate-1", "list", 15);
        // Another kind of step for the same mandate, and the same kind for another.
        assert!(backoff.ready("mandate-1", "settle", 16));
        assert!(backoff.ready("mandate-2", "list", 16));
        assert!(!backoff.ready("mandate-1", "list", 16));
        backoff.succeeded("mandate-1", "list");
        assert!(backoff.ready("mandate-1", "list", 16));
        assert_eq!(backoff.failed("mandate-1", "list", 16), 15, "back to the first wait");
        // A reveal is retried within its window.
        assert_eq!(backoff.failed_within("listing-1", "reveal", 0, 30), 15);
        assert_eq!(backoff.failed_within("listing-1", "reveal", 15, 30), 30);
        assert_eq!(backoff.failed_within("listing-1", "reveal", 45, 30), 30);
        // Finished subjects are forgotten.
        assert_eq!(backoff.len(), 2);
        backoff.retain(|subject| subject != "listing-1");
        assert_eq!(backoff.len(), 1);
        assert!(!backoff.is_empty());
    }
}
