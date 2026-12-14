//! A mandate's history as the chain holds it: every transaction that named
//! the mandate, one of its listings or a listing's book, decoded into the
//! Broker instructions it carried, with who paid for it and whether it
//! succeeded. Nothing here comes from the agent's own log, so the report can
//! show it as "read from Solana".
//!
//! `getTransaction` is the call the public RPC limits hardest. Each
//! transaction is fetched once (a confirmed transaction does not change) and
//! kept by signature; one request fetches at most [`FETCHES_PER_REQUEST`] new
//! ones, [`orca::FLOW_PACE`] apart, and says how many are still `pending`, so
//! a long history fills in over a few requests instead of failing on a 429.

use anyhow::Result;
use feed_kit::{
    cache::Cache,
    now_s,
    rpc::Rpc,
    solana::{b58, Pubkey},
};
use serde_json::{json, Value};

use crate::{chain::Chain, orca::FLOW_PACE};

/// The most transactions listed for one mandate: the latest ones.
pub const MAX_TRANSACTIONS: usize = 60;
/// New transactions read from the RPC in one request.
pub const FETCHES_PER_REQUEST: usize = 8;
/// Listings looked at. The seller makes at most three for a mandate.
const MAX_LISTINGS: u32 = 8;
/// Signatures asked for per address.
const SIGNATURES: usize = 100;

/// The program's instructions by opcode (`programs/broker/src/lib.rs`).
const ACTIONS: [&str; 18] = [
    "init_config",
    "set_config",
    "create_mandate",
    "cancel_mandate",
    "close_mandate",
    "list_block",
    "delegate_listing",
    "init_ref",
    "post_ref",
    "open_auction",
    "place_bid",
    "clear",
    "settle",
    "claim_refund",
    "withdraw_listing",
    "slice_swap",
    "close_book",
    "reveal_bid",
];

/// The name of the instruction whose data starts with `opcode`.
pub fn action_name(opcode: u8) -> String {
    ACTIONS.get(usize::from(opcode)).map_or_else(|| format!("unknown_{opcode}"), |name| name.to_string())
}

/// The first byte of base58 `text`: all of an instruction's data the trail
/// needs. `None` for an empty or malformed string.
fn first_byte(text: &str) -> Option<u8> {
    const ALPHABET: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    // Big-endian base 256, most significant byte first.
    let mut bytes: Vec<u8> = vec![];
    for character in text.bytes() {
        let mut carry = ALPHABET.iter().position(|c| *c == character)? as u32;
        for byte in bytes.iter_mut().rev() {
            carry += u32::from(*byte) * 58;
            *byte = carry as u8;
            carry >>= 8;
        }
        while carry > 0 {
            bytes.insert(0, carry as u8);
            carry >>= 8;
        }
    }
    // Each leading '1' is a zero byte in front.
    if text.starts_with('1') {
        return Some(0);
    }
    bytes.first().copied()
}

/// One transaction (`getTransaction`, encoding `json`) as a trail entry:
/// its fee payer, whether it succeeded, and its top-level instructions to
/// `program` by name.
pub fn describe(signature: &str, transaction: &Value, program: &str) -> Value {
    let message = &transaction["transaction"]["message"];
    let mut keys: Vec<&str> = message["accountKeys"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    // A versioned transaction's looked-up keys follow the static ones.
    for side in ["writable", "readonly"] {
        if let Some(loaded) = transaction["meta"]["loadedAddresses"][side].as_array() {
            keys.extend(loaded.iter().filter_map(Value::as_str));
        }
    }
    let actions: Vec<String> = message["instructions"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|ix| ix["programIdIndex"].as_u64().and_then(|index| keys.get(index as usize)) == Some(&program))
        .map(|ix| ix["data"].as_str().and_then(first_byte).map_or_else(|| "unknown".to_string(), action_name))
        .collect();
    json!({
        "signature": signature,
        "slot": transaction["slot"],
        "block_time": transaction["blockTime"],
        "signer": keys.first(),
        "ok": transaction["meta"]["err"].is_null(),
        "actions": actions,
    })
}

/// The signatures to list, oldest first, each once, and whether older ones
/// were dropped: `listed` is `getSignaturesForAddress`'s answer for each
/// address (newest first, as the RPC gives them).
pub fn order(listed: &[Value]) -> (Vec<String>, bool) {
    let mut found: Vec<(u64, String)> = vec![];
    for answer in listed {
        // Oldest first, so the stable sort keeps each address's own order within a slot.
        for entry in answer.as_array().map(Vec::as_slice).unwrap_or_default().iter().rev() {
            if let (Some(slot), Some(signature)) = (entry["slot"].as_u64(), entry["signature"].as_str()) {
                if !found.iter().any(|(_, known)| known == signature) {
                    found.push((slot, signature.to_string()));
                }
            }
        }
    }
    found.sort_by_key(|(slot, _)| *slot);
    let truncated = found.len() > MAX_TRANSACTIONS;
    let skip = found.len().saturating_sub(MAX_TRANSACTIONS);
    (found.into_iter().skip(skip).map(|(_, signature)| signature).collect(), truncated)
}

/// The trail of the mandate at `key`, which has made `listings` listings.
/// `seen` keeps each decoded transaction by signature.
pub async fn read(rpc: &Rpc, chain: &Chain, key: &Pubkey, listings: u32, seen: &Cache<String, Value>) -> Result<Value> {
    let mut addresses = vec![*key];
    for n in 0..listings.min(MAX_LISTINGS) {
        let listing = chain.listing(key, n);
        addresses.extend([listing, chain.book(&listing)]);
    }
    let mut listed = vec![];
    for address in &addresses {
        listed.push(
            rpc.call("getSignaturesForAddress", json!([b58(address), {"limit": SIGNATURES, "commitment": "confirmed"}]))
                .await?,
        );
    }
    let (signatures, truncated) = order(&listed);
    let program = b58(&chain.program);
    let (mut trail, mut pending, mut budget) = (vec![], 0usize, FETCHES_PER_REQUEST);
    let mut failure = None;
    for signature in signatures {
        if let Some(entry) = seen.get(&signature) {
            trail.push(entry);
            continue;
        }
        if budget == 0 {
            pending += 1;
            continue;
        }
        budget -= 1;
        tokio::time::sleep(FLOW_PACE).await;
        let fetched = rpc
            .call(
                "getTransaction",
                json!([signature, {"encoding": "json", "commitment": "confirmed", "maxSupportedTransactionVersion": 0}]),
            )
            .await;
        match fetched {
            Ok(transaction) if !transaction.is_null() => {
                let entry = describe(&signature, &transaction, &program);
                seen.insert(signature, entry.clone());
                trail.push(entry);
            }
            // Listed and not readable yet: next time.
            Ok(_) => pending += 1,
            // A refusal (a rate limit, most likely): stop asking for now.
            Err(error) => {
                (pending, budget) = (pending + 1, 0);
                failure = Some(error);
            }
        }
    }
    match failure {
        Some(error) if trail.is_empty() => Err(error),
        _ => Ok(json!({
            "mandate": b58(key),
            "read_at": now_s(),
            "truncated": truncated,
            "pending": pending,
            "trail": trail,
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::tests::mock_rpc;
    use broker::opcode;

    const RECORDED: &str = include_str!("../tests/fixtures/trail/recorded.json");

    fn recorded() -> (String, serde_json::Map<String, Value>) {
        let fixture: Value = serde_json::from_str(RECORDED).unwrap();
        (fixture["program"].as_str().unwrap().to_string(), fixture["transactions"].as_object().unwrap().clone())
    }

    fn starting(transactions: &serde_json::Map<String, Value>, prefix: &str) -> (String, Value) {
        let (signature, transaction) = transactions.iter().find(|(signature, _)| signature.starts_with(prefix)).unwrap();
        (signature.clone(), transaction.clone())
    }

    #[test]
    fn the_names_follow_the_program_opcodes() {
        for (code, name) in [
            (opcode::INIT_CONFIG, "init_config"),
            (opcode::CREATE_MANDATE, "create_mandate"),
            (opcode::CLOSE_MANDATE, "close_mandate"),
            (opcode::LIST_BLOCK, "list_block"),
            (opcode::OPEN_AUCTION, "open_auction"),
            (opcode::PLACE_BID, "place_bid"),
            (opcode::CLEAR, "clear"),
            (opcode::SETTLE, "settle"),
            (opcode::CLAIM_REFUND, "claim_refund"),
            (opcode::WITHDRAW_LISTING, "withdraw_listing"),
            (opcode::SLICE_SWAP, "slice_swap"),
            (opcode::CLOSE_BOOK, "close_book"),
            (opcode::REVEAL_BID, "reveal_bid"),
        ] {
            assert_eq!(action_name(code), name);
        }
        assert_eq!(action_name(18), "unknown_18");
        assert_eq!(action_name(255), "unknown_255");
    }

    #[test]
    fn the_first_byte_of_base58_data_is_read() {
        // Encoded with feed-kit's encoder, decoded with this one.
        for bytes in [vec![12u8], vec![0], vec![0, 0, 7], vec![13, 1, 2, 3, 250, 251, 252, 253, 254, 255], [17u8; 81].to_vec(), vec![255, 0, 0, 0]] {
            assert_eq!(first_byte(&b58(&bytes)), Some(bytes[0]), "{bytes:?}");
        }
        assert_eq!(first_byte(""), None);
        assert_eq!(first_byte("0OIl"), None, "not base58");
    }

    /// Three transactions the old devnet instance really ran, as the RPC
    /// returned them.
    #[test]
    fn recorded_transactions_decode_into_their_broker_actions() {
        let (program, transactions) = recorded();
        // An Associated Token CreateIdempotent, then settle: one Broker action.
        let (signature, settle) = starting(&transactions, "4EbiHq8ufnBw");
        assert_eq!(
            describe(&signature, &settle, &program),
            json!({
                "signature": signature,
                "slot": 532_622_869u64,
                "block_time": 1_797_164_969,
                "signer": "A5sV4PkkVM4gm3rejACvKFgxEMmj8ouGsffSKT5qYVc8",
                "ok": true,
                "actions": ["settle"],
            })
        );
        let (signature, refund) = starting(&transactions, "pDXRn1EM7pbm");
        let entry = describe(&signature, &refund, &program);
        assert_eq!((entry["actions"].clone(), entry["ok"].clone()), (json!(["claim_refund"]), json!(true)));
        // A slice the program refused: listed, and marked as failed.
        let (signature, slice) = starting(&transactions, "2sS7K6eCS1dz");
        let entry = describe(&signature, &slice, &program);
        assert_eq!(entry["actions"], json!(["slice_swap"]));
        assert_eq!(entry["ok"], false);
        assert_eq!(entry["signer"], "7KUo73C8Gtsyv6GEF19Z7rmwjGtBay39V9kYrsmoESAh");
        // Seen from another program, the same transaction carries nothing of its own.
        assert_eq!(describe(&signature, &slice, "11111111111111111111111111111111")["actions"], json!([]));
        // Something that is not a transaction decodes to nothing, not to a panic.
        let empty = describe("x", &json!({}), &program);
        assert_eq!((empty["actions"].clone(), empty["signer"].clone()), (json!([]), Value::Null));
    }

    #[test]
    fn signatures_are_listed_once_oldest_first_and_only_the_latest_sixty() {
        let mandate = json!([{"signature": "c", "slot": 30}, {"signature": "a", "slot": 10}]);
        let book = json!([{"signature": "d", "slot": 30}, {"signature": "c", "slot": 30}, {"signature": "b", "slot": 20}]);
        assert_eq!(order(&[mandate, book]), (vec!["a".to_string(), "b".into(), "c".into(), "d".into()], false));
        assert_eq!(order(&[json!(null), json!([{"signature": "x"}])]), (vec![], false));
        let many = Value::Array((0..70).rev().map(|n| json!({"signature": format!("s{n}"), "slot": n})).collect());
        let (kept, truncated) = order(&[many]);
        assert!(truncated);
        assert_eq!((kept.len(), kept[0].as_str(), kept[59].as_str()), (60, "s10", "s69"));
    }

    #[tokio::test]
    async fn a_trail_is_read_from_the_chain_once_and_fills_in_over_requests() {
        let (program, transactions) = recorded();
        let total = FETCHES_PER_REQUEST + 2;
        let (_, sample) = starting(&transactions, "4EbiHq8ufnBw");
        let (url, seen_requests) = mock_rpc(move |method, params| match method {
            // The mandate's own address lists every transaction; its listing and book none.
            "getSignaturesForAddress" if params[0] == b58(&[5; 32]) => {
                Ok(Value::Array((0..total).rev().map(|n| json!({"signature": format!("sig{n:02}"), "slot": 100 + n})).collect()))
            }
            "getSignaturesForAddress" => Ok(json!([])),
            "getTransaction" => Ok(sample.clone()),
            _ => Err(json!({"code": -32601, "message": "not here"})),
        })
        .await;
        let rpc = Rpc::new(&url).unwrap();
        let chain = Chain {
            program: feed_kit::solana::pubkey(&program).unwrap(),
            validator: None,
            usdc_mint: [9; 32],
        };
        let memory = Cache::new(std::time::Duration::from_secs(3600));
        let fetches = || seen_requests.lock().unwrap().iter().filter(|body| body["method"] == "getTransaction").count();

        let first = read(&rpc, &chain, &[5; 32], 1, &memory).await.unwrap();
        assert_eq!(first["trail"].as_array().unwrap().len(), FETCHES_PER_REQUEST);
        assert_eq!((first["pending"].clone(), first["truncated"].clone()), (json!(2), json!(false)));
        assert_eq!(first["trail"][0]["signature"], "sig00");
        assert_eq!(first["trail"][0]["actions"], json!(["settle"]));
        assert_eq!(first["mandate"], b58(&[5; 32]));
        assert_eq!(fetches(), FETCHES_PER_REQUEST);
        // The mandate, its one listing and that listing's book were asked about.
        let listed = seen_requests.lock().unwrap().iter().filter(|body| body["method"] == "getSignaturesForAddress").count();
        assert_eq!(listed, 3);

        // The second request reads only what the first left.
        let second = read(&rpc, &chain, &[5; 32], 1, &memory).await.unwrap();
        assert_eq!((second["trail"].as_array().unwrap().len(), second["pending"].clone()), (total, json!(0)));
        assert_eq!(fetches(), total);
        let third = read(&rpc, &chain, &[5; 32], 1, &memory).await.unwrap();
        assert_eq!(third["trail"], second["trail"]);
        assert_eq!(fetches(), total, "nothing is fetched twice");
    }

    #[tokio::test]
    async fn a_refusal_gives_what_was_read_or_an_error_when_there_is_nothing() {
        let (program, transactions) = recorded();
        let (_, sample) = starting(&transactions, "pDXRn1EM7pbm");
        let (url, _) = mock_rpc(move |method, params| match method {
            "getSignaturesForAddress" => Ok(json!([{"signature": "late", "slot": 2}, {"signature": "early", "slot": 1}])),
            "getTransaction" if params[0] == "early" => Ok(sample.clone()),
            _ => Err(json!({"code": 429, "message": "Too many requests for a specific RPC call"})),
        })
        .await;
        let chain = Chain {
            program: feed_kit::solana::pubkey(&program).unwrap(),
            validator: None,
            usdc_mint: [9; 32],
        };
        let rpc = Rpc::new(&url).unwrap();
        let memory = Cache::new(std::time::Duration::from_secs(3600));
        let partial = read(&rpc, &chain, &[5; 32], 0, &memory).await.unwrap();
        assert_eq!(partial["trail"].as_array().unwrap().len(), 1);
        assert_eq!(partial["pending"], 1);
        // Nothing readable at all: an error, which the API answers with 502.
        let (dead, _) = mock_rpc(|method, _| match method {
            "getSignaturesForAddress" => Ok(json!([{"signature": "only", "slot": 1}])),
            _ => Err(json!({"code": 429, "message": "Too many requests"})),
        })
        .await;
        let refused = read(&Rpc::new(&dead).unwrap(), &chain, &[5; 32], 0, &Cache::new(std::time::Duration::from_secs(60))).await;
        assert!(crate::orca::rate_limited(&refused.unwrap_err()));
    }
}
