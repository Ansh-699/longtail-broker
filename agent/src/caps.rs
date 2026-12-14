//! What the hosted seller will spend. Anyone can name the agent in a
//! mandate, so the agent bounds what a stranger can make it pay: how many
//! listings it has out, how many it makes in a day, how small a mandate it
//! takes on, and a reserve of SOL that only winding down may touch.
//!
//! The counts live in the agent's SQLite (`log.rs`, `seller_listings`). A
//! listing costs the agent about 0.008 SOL while it is out (the listing's
//! and the book's rent, which come back when the book closes, and a handful
//! of fees, which do not).

use anyhow::{anyhow, Result};
use broker::state::PX_SCALE;
use serde::Serialize;

use crate::seller::{Action, Wait};

pub const DAY: i64 = 86_400;

/// The limits, from the environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SellerCaps {
    /// `SELLER_MAX_LIVE_LISTINGS`: listings whose book is not closed yet.
    pub max_live_listings: u64,
    /// `SELLER_LISTINGS_PER_DAY`: listings made since 00:00 UTC.
    pub listings_per_day: u64,
    /// `SELLER_MIN_MANDATE_USDC_ATOMS`: the least a mandate's quantity must
    /// be worth at its own floor price.
    pub min_mandate_usdc_atoms: u64,
    /// `BROKER_MIN_SOL_LAMPORTS`: at or under this balance the agent only
    /// winds down.
    pub min_sol_lamports: u64,
}

impl Default for SellerCaps {
    /// 6 listings out, 20 a day, mandates of at least 0.05 USDC at their
    /// floor, 0.05 SOL kept back.
    fn default() -> Self {
        Self {
            max_live_listings: 6,
            listings_per_day: 20,
            min_mandate_usdc_atoms: 50_000,
            min_sol_lamports: 50_000_000,
        }
    }
}

impl SellerCaps {
    /// The defaults, each replaced by its variable when that is set. A
    /// value that is not a whole number is an error, never a default.
    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let read = |name: &str, default: u64| -> Result<u64> {
            match var(name).filter(|value| !value.trim().is_empty()) {
                Some(value) => value.trim().parse().map_err(|_| anyhow!("{name} is not a whole number: {value:?}")),
                None => Ok(default),
            }
        };
        let defaults = Self::default();
        Ok(Self {
            max_live_listings: read("SELLER_MAX_LIVE_LISTINGS", defaults.max_live_listings)?,
            listings_per_day: read("SELLER_LISTINGS_PER_DAY", defaults.listings_per_day)?,
            min_mandate_usdc_atoms: read("SELLER_MIN_MANDATE_USDC_ATOMS", defaults.min_mandate_usdc_atoms)?,
            min_sol_lamports: read("BROKER_MIN_SOL_LAMPORTS", defaults.min_sol_lamports)?,
        })
    }

    /// What the mandate's whole quantity is worth at its floor price, in
    /// USDC atoms, when that is under the minimum.
    pub fn too_small(&self, qty_total: u64, min_px: u64) -> Option<u64> {
        let worth = u128::from(qty_total) * u128::from(min_px) / u128::from(PX_SCALE);
        (worth < u128::from(self.min_mandate_usdc_atoms)).then_some(worth as u64)
    }
}

/// What the agent has out and what it holds, read at the start of a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Usage {
    pub live_listings: u64,
    pub listings_today: u64,
    /// The agent wallet's balance.
    pub lamports: u64,
}

/// The first second of the UTC day `now` is in: when the daily count began.
pub fn day_start(now: i64) -> i64 {
    now - now.rem_euclid(DAY)
}

/// What an action costs the agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spend {
    /// A new listing: rent for the listing, its book and three token
    /// accounts, and every step that follows.
    NewListing,
    /// A step that starts or continues selling: delegate, open, slice.
    Selling,
    /// Bringing home what is already out: clear, settle, the refunds,
    /// withdraw, close the book. The reserve is for these.
    WindingDown,
    /// No transaction.
    Nothing,
}

pub fn spend(action: &Action) -> Spend {
    match action {
        Action::List { .. } => Spend::NewListing,
        Action::Delegate | Action::Open | Action::Slice { .. } => Spend::Selling,
        Action::Clear | Action::Settle | Action::Withdraw | Action::CloseBook => Spend::WindingDown,
        Action::Wait(_) | Action::Done(_) => Spend::Nothing,
    }
}

/// The action the rules chose, or the wait a cap puts in its place.
/// Winding down is never held back.
pub fn gate(action: Action, caps: &SellerCaps, usage: &Usage) -> Action {
    let kind = spend(&action);
    if matches!(kind, Spend::WindingDown | Spend::Nothing) {
        return action;
    }
    if usage.lamports <= caps.min_sol_lamports {
        return Action::Wait(Wait::SolReserve {
            lamports: usage.lamports,
            reserve: caps.min_sol_lamports,
        });
    }
    if kind == Spend::NewListing {
        if usage.live_listings >= caps.max_live_listings {
            return Action::Wait(Wait::ListingCap {
                live: usage.live_listings,
                cap: caps.max_live_listings,
            });
        }
        if usage.listings_today >= caps.listings_per_day {
            return Action::Wait(Wait::DailyListingCap {
                made: usage.listings_today,
                cap: caps.listings_per_day,
            });
        }
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPS: SellerCaps = SellerCaps {
        max_live_listings: 6,
        listings_per_day: 20,
        min_mandate_usdc_atoms: 50_000,
        min_sol_lamports: 50_000_000,
    };
    const LIST: Action = Action::List { block_qty: 5_000_000_000 };

    fn usage(live_listings: u64, listings_today: u64, lamports: u64) -> Usage {
        Usage {
            live_listings,
            listings_today,
            lamports,
        }
    }

    #[test]
    fn the_limits_come_from_the_environment_or_their_defaults() {
        assert_eq!(SellerCaps::from_vars(|_| None).unwrap(), CAPS);
        assert_eq!(SellerCaps::default(), CAPS);
        let set = |name: &str| match name {
            "SELLER_MAX_LIVE_LISTINGS" => Some("2".to_string()),
            "SELLER_LISTINGS_PER_DAY" => Some(" 9 ".to_string()),
            "SELLER_MIN_MANDATE_USDC_ATOMS" => Some("0".to_string()),
            "BROKER_MIN_SOL_LAMPORTS" => Some(String::new()),
            _ => None,
        };
        let caps = SellerCaps::from_vars(set).unwrap();
        assert_eq!((caps.max_live_listings, caps.listings_per_day, caps.min_mandate_usdc_atoms), (2, 9, 0));
        assert_eq!(caps.min_sol_lamports, 50_000_000, "a blank value is unset");
        // A typo is refused: it must not silently become the default.
        for bad in ["six", "-1", "1.5", "0x10"] {
            let refused = SellerCaps::from_vars(|name| (name == "SELLER_LISTINGS_PER_DAY").then(|| bad.to_string()));
            assert!(refused.unwrap_err().to_string().contains("SELLER_LISTINGS_PER_DAY"), "{bad}");
        }
    }

    #[test]
    fn at_most_six_listings_are_out_at_once() {
        let funded = 1_000_000_000;
        assert_eq!(gate(LIST, &CAPS, &usage(5, 0, funded)), LIST);
        assert_eq!(gate(LIST, &CAPS, &usage(6, 0, funded)), Action::Wait(Wait::ListingCap { live: 6, cap: 6 }));
        assert_eq!(gate(LIST, &CAPS, &usage(9, 0, funded)), Action::Wait(Wait::ListingCap { live: 9, cap: 6 }));
        // The cap is on new listings: a listing that is out goes on.
        for action in [Action::Open, Action::Slice { qty: 1 }, Action::Clear, Action::Settle, Action::Withdraw, Action::CloseBook] {
            assert_eq!(gate(action, &CAPS, &usage(6, 20, funded)), action);
        }
    }

    #[test]
    fn at_most_twenty_listings_are_made_in_a_day() {
        let funded = 1_000_000_000;
        assert_eq!(gate(LIST, &CAPS, &usage(0, 19, funded)), LIST);
        assert_eq!(gate(LIST, &CAPS, &usage(0, 20, funded)), Action::Wait(Wait::DailyListingCap { made: 20, cap: 20 }));
        // The day is the UTC day.
        assert_eq!(day_start(1_797_240_547), 1_797_206_400);
        assert_eq!(day_start(1_797_206_400), 1_797_206_400);
        assert_eq!(day_start(1_797_206_399), 1_797_120_000);
        assert_eq!(day_start(1_797_206_400) % DAY, 0);
    }

    #[test]
    fn the_reserve_is_spent_only_on_winding_down() {
        let (at, above) = (50_000_000, 50_000_001);
        let held = Action::Wait(Wait::SolReserve { lamports: at, reserve: at });
        // Nothing new is started on the reserve: no listing, no auction, no slice.
        for action in [LIST, Action::Delegate, Action::Open, Action::Slice { qty: 7 }] {
            assert_eq!(gate(action, &CAPS, &usage(0, 0, at)), held, "{action:?}");
            assert_eq!(gate(action, &CAPS, &usage(0, 0, above)), action, "{action:?}");
        }
        assert_eq!(gate(LIST, &CAPS, &usage(0, 0, 0)), Action::Wait(Wait::SolReserve { lamports: 0, reserve: at }));
        // What is out comes home whatever is left, down to nothing.
        for action in [Action::Clear, Action::Settle, Action::Withdraw, Action::CloseBook] {
            assert_eq!(spend(&action), Spend::WindingDown);
            assert_eq!(gate(action, &CAPS, &usage(6, 20, 0)), action, "{action:?}");
        }
        // The reserve is said before the listing caps: it is the one the operator can fix.
        assert_eq!(gate(LIST, &CAPS, &usage(6, 20, at)), held);
        // Waiting and being done cost nothing and are never replaced.
        let waiting = Action::Wait(Wait::NoMarketData);
        assert_eq!(gate(waiting, &CAPS, &usage(6, 20, 0)), waiting);
    }

    #[test]
    fn a_mandate_is_too_small_when_its_quantity_at_the_floor_is_under_the_minimum() {
        // 5 tokens of 9 decimals at a floor of 0.0095 USDC: 47,500 atoms.
        assert_eq!(CAPS.too_small(5_000_000_000, 9_500), Some(47_500));
        // At 0.01: exactly 50,000, which is enough.
        assert_eq!(CAPS.too_small(5_000_000_000, 10_000), None);
        assert_eq!(CAPS.too_small(5_000_000_001, 10_000), None);
        assert_eq!(CAPS.too_small(4_999_999_999, 10_000), Some(49_999));
        // A floor of zero is worth nothing; the largest mandate does not overflow.
        assert_eq!(CAPS.too_small(u64::MAX, 0), Some(0));
        assert_eq!(CAPS.too_small(u64::MAX, u64::MAX), None);
        // No minimum: nothing is too small.
        let open = SellerCaps { min_mandate_usdc_atoms: 0, ..CAPS };
        assert_eq!(open.too_small(1, 1), None);
    }
}
