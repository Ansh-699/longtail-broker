//! The report compares the average over executed sales with a one-shot
//! estimate for the most recent listed block. Their quantities can differ.
//!
//! The achieved figures come from the chain (the mandate's own totals).
//! The dump estimate comes from the agent's log and is derived from
//! CoinGecko pool data, so it is only there for 24 hours after the listing
//! (see `log.rs`); after that the report says so instead of showing it.
//!
//! A slice's proceeds come from the chain too, when its transaction has
//! been read (`trail::slice_proceeds`): the row the agent logged for it can
//! be wrong or empty (it said 0 for the first slice the hosted instance
//! sold), and the fills must add up to the mandate's own proceeds.

use std::collections::HashMap;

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
    /// Where `usdc` comes from: `chain` (what the fill's own transaction
    /// paid into the mandate's USDC vault) or `log` (the agent's row).
    pub source: &'static str,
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

/// What a landed slice sold, from its row.
fn slice_qty(d: &Decision) -> Option<u64> {
    (d.kind == "slice" && d.tx_sig.is_some()).then(|| number(&d.output["qty"])).flatten()
}

/// `withdraw` decisions carry what an auction sold, `slice` decisions what
/// a slice sold; only those with a transaction count. A slice's proceeds
/// are the chain's (`paid`, by signature) when its transaction has been
/// read, else the row's; a slice with neither is left out until the chain
/// has been read, never shown as 0. An auction's are the row's: the listing
/// account's own count, which a deposit by a stranger does not move, while
/// the vault's change in the withdrawal would include it.
fn fill(d: &Decision, paid: &HashMap<String, u64>) -> Option<Fill> {
    let kind = match d.kind.as_str() {
        "withdraw" => "auction",
        "slice" => "slice",
        _ => return None,
    };
    let signature = d.tx_sig.as_ref()?;
    let qty = number(&d.output["qty"])?;
    let (usdc, source) = match paid.get(signature).filter(|_| kind == "slice") {
        Some(usdc) => (*usdc, "chain"),
        None => (number(&d.output["usdc"])?, "log"),
    };
    (qty > 0).then(|| Fill {
        ts: d.ts,
        kind,
        qty,
        usdc,
        tx_sig: d.tx_sig.clone(),
        source,
    })
}

/// `paid`: what each slice's own transaction paid into the mandate's USDC
/// vault, by signature, for the slices read from the chain so far.
pub fn report(totals: &Totals, decisions: &[Decision], paid: &HashMap<String, u64>) -> Report {
    let fills: Vec<Fill> = decisions.iter().filter_map(|d| fill(d, paid)).collect();
    // Only the agent can slice, and it logs every slice that landed. An
    // auction's sale may reach the vault through settle's post-commit
    // action or anyone's withdraw_listing, unlogged here: what the chain
    // says was sold and is not a slice was sold in an auction. A slice
    // counts by its quantity whether or not its proceeds are known yet.
    let sold_in_slices: u64 = decisions.iter().filter_map(slice_qty).sum();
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
        let r = report(&totals, &history(), &HashMap::new());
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
                source: "log",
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
        let r = report(&totals, &decisions, &HashMap::new());
        assert_eq!((r.sold_in_auction, r.sold_in_slices), (400 * TOKEN, 50 * TOKEN));
    }

    #[test]
    fn the_estimate_uses_the_last_listed_size_and_never_an_unrelated_quantity() {
        let totals = Totals { qty_total: 1_000 * TOKEN, qty_sold: 450 * TOKEN, proceeds: 525 * USD };
        let mut decisions = history();
        assert_eq!(report(&totals, &decisions, &HashMap::new()).dump_qty, Some(1_000 * TOKEN));
        decisions.push(decision(7, "list", json!({"dump_px": 950_000}), json!({"block_qty": "550000000000"}), true));
        let r = report(&totals, &decisions, &HashMap::new());
        assert_eq!((r.dump_px, r.dump_qty), (Some(950_000), Some(550 * TOKEN)));
        for output in [json!({}), json!({"block_qty": 0}), json!({"block_qty": 1_001 * TOKEN})] {
            decisions.last_mut().unwrap().output = output;
            assert_eq!(report(&totals, &decisions, &HashMap::new()).dump_qty, None);
        }
    }

    #[test]
    fn a_worse_result_than_the_estimate_is_shown_as_negative() {
        let totals = Totals {
            qty_total: 1_000 * TOKEN,
            qty_sold: 100 * TOKEN,
            proceeds: 81 * USD,
        };
        let r = report(&totals, &history(), &HashMap::new());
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
        let r = report(&unsold, &history(), &HashMap::new());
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
        let r = report(&sold, &purged, &HashMap::new());
        assert_eq!(r.achieved_px, Some(1_168_888), "the product's own outcome stays");
        assert_eq!((r.dump_px, r.dump_qty, r.difference_bps), (None, None, None));
        assert_eq!(r.fills.len(), 3);

        let empty = report(&unsold, &[], &HashMap::new());
        assert!(empty.fills.is_empty() && empty.dump_px.is_none());
    }

    /// The hosted instance's first mandate with a slice, from its stored
    /// rows as they are (the slice logged with `usdc` 0), its account after
    /// it closed, and the slice's own transaction.
    #[test]
    fn a_slice_logged_with_the_wrong_proceeds_is_reported_with_the_chain_s() {
        let (fixture, chain, mandate, signature, slice) = crate::trail::tests::journey();
        let decisions: Vec<Decision> = serde_json::from_value(fixture["decisions"].clone()).unwrap();
        assert_eq!(decisions.len(), 12);
        use base64::{engine::general_purpose::STANDARD, Engine};
        let account = STANDARD.decode(fixture["mandate_account"].as_str().unwrap()).unwrap();
        let m: broker::state::Mandate = crate::chain::read(&account).unwrap();
        let totals = Totals { qty_total: m.qty_total, qty_sold: m.qty_sold, proceeds: m.proceeds };
        assert_eq!((totals.qty_total, totals.qty_sold, totals.proceeds), (5_000_000_000, 3_201_988_162, 32_740));
        let vault = feed_kit::solana::b58(&chain.vault(&mandate, &chain.usdc_mint));
        let paid = HashMap::from([(signature.clone(), crate::trail::token_change(&slice, &vault).unwrap() as u64)]);

        let r = report(&totals, &decisions, &paid);
        let fills: Vec<_> = r.fills.iter().map(|f| (f.kind, f.qty, f.usdc, f.source)).collect();
        assert_eq!(fills, [("auction", 3_000_000_000, 30_717, "log"), ("slice", 201_988_162, 2_023, "chain")]);
        assert_eq!(r.fills[1].tx_sig.as_deref(), Some(signature.as_str()));
        // The fills add up to the mandate account, which is what the site checks before it shows the comparison.
        assert_eq!(r.fills.iter().map(|f| f.usdc).sum::<u64>(), m.proceeds);
        assert_eq!(r.fills.iter().map(|f| f.qty).sum::<u64>(), m.qty_sold);
        assert_eq!((r.sold_in_auction, r.sold_in_slices), (3_000_000_000, 201_988_162));
        // 0.03274 devUSDC for 3.201988162 devSAMO against an estimate of 0.010018: 205 bps better.
        assert_eq!((r.achieved_px, r.dump_px, r.dump_qty, r.difference_bps), (Some(10_224), Some(10_018), Some(5_000_000_000), Some(205)));
        assert_eq!(serde_json::to_value(&r).unwrap()["fills"][1]["source"], "chain");

        // Before the chain has been read the row's own figure stands, and says where it is from.
        let unread = report(&totals, &decisions, &HashMap::new());
        assert_eq!((unread.fills[1].usdc, unread.fills[1].source), (0, "log"));
    }

    /// A slice whose row holds no proceeds (the agent could not read its
    /// transaction in time) is left out of the fills until the chain is
    /// read; what it sold still counts as sold in slices.
    #[test]
    fn a_slice_with_no_proceeds_logged_waits_for_the_chain_and_is_never_shown_as_zero() {
        let totals = Totals { qty_total: 1_000 * TOKEN, qty_sold: 430 * TOKEN, proceeds: 507 * USD };
        let decisions = vec![
            decision(1, "withdraw", json!({}), json!({"qty": 400 * TOKEN, "usdc": 480 * USD}), true),
            decision(2, "slice", json!({}), json!({"action": "slice", "qty": 30 * TOKEN, "usdc": null}), true),
        ];
        let r = report(&totals, &decisions, &HashMap::new());
        assert_eq!(r.fills.iter().map(|f| f.kind).collect::<Vec<_>>(), ["auction"]);
        assert_eq!((r.sold_in_auction, r.sold_in_slices), (400 * TOKEN, 30 * TOKEN));
        let r = report(&totals, &decisions, &HashMap::from([("sig2".to_string(), 27 * USD)]));
        assert_eq!((r.fills[1].usdc, r.fills[1].source), (27 * USD, "chain"));
        // The chain's figure is a slice's only: an auction keeps the listing's own count.
        let r = report(&totals, &decisions, &HashMap::from([("sig1".to_string(), 1), ("sig2".to_string(), 27 * USD)]));
        assert_eq!((r.fills[0].usdc, r.fills[0].source), (480 * USD, "log"));
    }
}
