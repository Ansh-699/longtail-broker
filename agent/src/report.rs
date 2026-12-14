//! The report compares the average over executed sales with a one-shot
//! estimate for the most recent listed block. Their quantities can differ.
//!
//! The achieved figures come from the chain (the mandate's own totals).
//! The dump estimate comes from the agent's log and is derived from
//! CoinGecko pool data, so it is only there for 24 hours after the listing
//! (see `log.rs`); after that the report says so instead of showing it.

use broker::state::PX_SCALE;
use serde::Serialize;

use crate::log::Decision;

/// Stated on the report page, next to the estimate.
pub const ESTIMATE_NOTE: &str = "The dump estimate treats the pool's liquidity at the current \
price as if it continued across the whole price range. A sale large enough to cross a tick where \
liquidity changes would have returned less than the estimate where liquidity thins out (3.1% less \
on the devSAMO pool as captured on 14 Dec 2026) and more where it thickens, so the difference shown \
is off by that much. Slices are not priced from this estimate: each is quoted by walking the pool's ticks.";

/// The mandate's totals, from its account.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Totals {
    pub qty_total: u64,
    pub qty_sold: u64,
    pub proceeds: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Fill {
    pub ts: i64,
    /// `auction` or `slice`.
    pub kind: &'static str,
    pub qty: u64,
    pub usdc: u64,
    pub tx_sig: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub qty_total: u64,
    pub qty_sold: u64,
    pub proceeds: u64,
    pub sold_in_auction: u64,
    pub sold_in_slices: u64,
    /// USDC atoms per `PX_SCALE` token atoms; `None` before the first sale.
    pub achieved_px: Option<u64>,
    /// `None` once the estimate is older than 24 hours, or before listing.
    pub dump_px: Option<u64>,
    /// The listed quantity used for this estimate, in token atoms.
    pub dump_qty: Option<u64>,
    /// Achieved over the estimate, in bps of the estimate.
    pub difference_bps: Option<i64>,
    pub fills: Vec<Fill>,
    /// The token's pool price while the mandate ran, `[ts, mid_px]` oldest
    /// first, from the agent's own measurements (`market_samples`). Filled
    /// in by the API; empty when nothing was sampled.
    pub line: Vec<(i64, u64)>,
    pub note: &'static str,
}

fn number(value: &serde_json::Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

/// `withdraw` decisions carry what an auction sold, `slice` decisions what
/// a slice sold; only those with a transaction count.
fn fill(d: &Decision) -> Option<Fill> {
    let kind = match d.kind.as_str() {
        "withdraw" => "auction",
        "slice" => "slice",
        _ => return None,
    };
    d.tx_sig.as_ref()?;
    let (qty, usdc) = (number(&d.output["qty"])?, number(&d.output["usdc"])?);
    (qty > 0).then(|| Fill {
        ts: d.ts,
        kind,
        qty,
        usdc,
        tx_sig: d.tx_sig.clone(),
    })
}

pub fn report(totals: &Totals, decisions: &[Decision]) -> Report {
    let fills: Vec<Fill> = decisions.iter().filter_map(fill).collect();
    // Only the agent can slice, and it logs every slice that landed. An
    // auction's sale may reach the vault through settle's post-commit
    // action or anyone's withdraw_listing, unlogged here: what the chain
    // says was sold and is not a slice was sold in an auction.
    let sold_in_slices: u64 = fills.iter().filter(|f| f.kind == "slice").map(|f| f.qty).sum();
    let achieved_px = (totals.qty_sold > 0)
        .then(|| u128::from(totals.proceeds) * u128::from(PX_SCALE) / u128::from(totals.qty_sold))
        .and_then(|px| u64::try_from(px).ok());
    // The estimate made when the block was listed, if it is still kept.
    let listing = decisions.iter().rev().find(|d| d.kind == "list");
    let dump_px = listing.and_then(|d| number(&d.inputs["dump_px"])).filter(|px| *px > 0);
    // Pair price and quantity from the same listing. A relist may be
    // smaller than the original mandate. Never infer size from today's fills.
    let dump_qty = listing
        .filter(|_| dump_px.is_some())
        .and_then(|d| number(&d.output["block_qty"]))
        .filter(|qty| (1..=totals.qty_total).contains(qty));
    let difference_bps = achieved_px.zip(dump_px).map(|(achieved, dump)| {
        ((i128::from(achieved) - i128::from(dump)) * 10_000 / i128::from(dump)) as i64
    });
    Report {
        qty_total: totals.qty_total,
        qty_sold: totals.qty_sold,
        proceeds: totals.proceeds,
        sold_in_auction: totals.qty_sold.saturating_sub(sold_in_slices),
        sold_in_slices,
        achieved_px,
        dump_px,
        dump_qty,
        difference_bps,
        fills,
        line: vec![],
        note: ESTIMATE_NOTE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const TOKEN: u64 = 1_000_000_000;
    const USD: u64 = 1_000_000;

    fn decision(id: i64, kind: &str, inputs: Value, output: Value, landed: bool) -> Decision {
        Decision {
            id,
            mandate: "m".into(),
            ts: 1_000 + id,
            kind: kind.into(),
            inputs,
            rule: "rule".into(),
            output,
            tx_sig: landed.then(|| format!("sig{id}")),
            text: String::new(),
        }
    }

    fn history() -> Vec<Decision> {
        vec![
            decision(1, "list", json!({"dump_px": 900_000}), json!({"block_qty": 1_000 * TOKEN}), true),
            decision(2, "wait", json!({}), json!({"why": "auction_running"}), false),
            decision(3, "withdraw", json!({}), json!({"qty": 400 * TOKEN, "usdc": 480 * USD}), true),
            decision(4, "slice", json!({}), json!({"qty": 30 * TOKEN, "usdc": 27 * USD}), true),
            // Refused by the route's quote: decided, never sent.
            decision(5, "slice", json!({}), json!({"qty": 30 * TOKEN, "usdc": 20 * USD}), false),
            decision(6, "slice", json!({}), json!({"qty": (20 * TOKEN).to_string(), "usdc": (19 * USD).to_string()}), true),
        ]
    }

    #[test]
    fn the_report_sets_the_achieved_price_against_the_dump_estimate() {
        let totals = Totals {
            qty_total: 1_000 * TOKEN,
            qty_sold: 450 * TOKEN,
            proceeds: 526 * USD,
        };
        let r = report(&totals, &history());
        // 526 dollars for 450 tokens: 1.168888 each.
        assert_eq!(r.achieved_px, Some(1_168_888));
        assert_eq!(r.dump_px, Some(900_000));
        // (1,168,888 - 900,000) / 900,000 = 29.87%.
        assert_eq!(r.difference_bps, Some(2_987));
        assert_eq!((r.sold_in_auction, r.sold_in_slices), (400 * TOKEN, 50 * TOKEN));
        assert_eq!(r.fills.len(), 3);
        assert_eq!(
            r.fills[0],
            Fill {
                ts: 1_003,
                kind: "auction",
                qty: 400 * TOKEN,
                usdc: 480 * USD,
                tx_sig: Some("sig3".into()),
            }
        );
        assert_eq!(r.fills[2].qty, 20 * TOKEN, "amounts written as strings count too");
        // The note says which way the estimate errs and that slices do not use it.
        assert!(r.note.contains("returned less than the estimate where liquidity thins out"));
        assert!(r.note.contains("quoted by walking the pool's ticks"));
        // The price line travels as pairs.
        let mut with_line = r.clone();
        with_line.line = vec![(1_000, 10_038), (1_060, 10_040)];
        assert_eq!(serde_json::to_value(&with_line).unwrap()["line"], json!([[1_000, 10_038], [1_060, 10_040]]));
        assert_eq!(serde_json::to_value(&r).unwrap()["line"], json!([]));
    }

    /// In rollup mode `withdraw_listing` runs as the action `settle`
    /// schedules (and anyone may send it), so the agent logs no `withdraw`
    /// for that auction. Slices only the agent can send, and it logs each.
    #[test]
    fn an_auction_withdrawn_by_the_action_still_counts_as_sold_in_the_auction() {
        let mut decisions = history();
        decisions.retain(|d| d.kind != "withdraw");
        decisions.push(decision(7, "settle", json!({}), json!({"action": "settle"}), true));
        let totals = Totals {
            qty_total: 1_000 * TOKEN,
            qty_sold: 450 * TOKEN,
            proceeds: 526 * USD,
        };
        let r = report(&totals, &decisions);
        assert_eq!((r.sold_in_auction, r.sold_in_slices), (400 * TOKEN, 50 * TOKEN));
    }

    #[test]
    fn the_estimate_uses_the_last_listed_size_and_never_an_unrelated_quantity() {
        let totals = Totals { qty_total: 1_000 * TOKEN, qty_sold: 450 * TOKEN, proceeds: 525 * USD };
        let mut decisions = history();
        assert_eq!(report(&totals, &decisions).dump_qty, Some(1_000 * TOKEN));
        decisions.push(decision(7, "list", json!({"dump_px": 950_000}), json!({"block_qty": "550000000000"}), true));
        let r = report(&totals, &decisions);
        assert_eq!((r.dump_px, r.dump_qty), (Some(950_000), Some(550 * TOKEN)));
        for output in [json!({}), json!({"block_qty": 0}), json!({"block_qty": 1_001 * TOKEN})] {
            decisions.last_mut().unwrap().output = output;
            assert_eq!(report(&totals, &decisions).dump_qty, None);
        }
    }

    #[test]
    fn a_worse_result_than_the_estimate_is_shown_as_negative() {
        let totals = Totals {
            qty_total: 1_000 * TOKEN,
            qty_sold: 100 * TOKEN,
            proceeds: 81 * USD,
        };
        let r = report(&totals, &history());
        assert_eq!(r.achieved_px, Some(810_000));
        assert_eq!(r.difference_bps, Some(-1_000));
    }

    #[test]
    fn nothing_sold_and_a_purged_estimate_show_no_figure_rather_than_a_wrong_one() {
        let unsold = Totals {
            qty_total: 1_000 * TOKEN,
            qty_sold: 0,
            proceeds: 0,
        };
        let r = report(&unsold, &history());
        assert_eq!((r.achieved_px, r.difference_bps), (None, None));
        assert_eq!(r.dump_px, Some(900_000));

        // A day later the log no longer holds the estimate.
        let mut purged = history();
        purged[0].inputs = json!({"purged": true});
        let sold = Totals {
            qty_total: 1_000 * TOKEN,
            qty_sold: 450 * TOKEN,
            proceeds: 526 * USD,
        };
        let r = report(&sold, &purged);
        assert_eq!(r.achieved_px, Some(1_168_888), "the product's own outcome stays");
        assert_eq!((r.dump_px, r.dump_qty, r.difference_bps), (None, None, None));
        assert_eq!(r.fills.len(), 3);

        let empty = report(&unsold, &[]);
        assert!(empty.fills.is_empty() && empty.dump_px.is_none());
    }
}
