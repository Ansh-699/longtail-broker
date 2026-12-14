//! Orca Whirlpools as the market and the swap venue: the pool is read on
//! chain, measured as the constant-product pool it behaves as at its current
//! price, and a slice is one Whirlpool `swap` with the mandate as the token
//! authority.
//!
//! **Verified in LiteSVM, not on a cluster.** The byte layout and the route
//! are the ones `programs/broker/tests/runtime_orca.rs` runs: Broker's
//! `slice_swap` against the Whirlpool program dumped from devnet and the
//! devSAMO/devUSDC pool captured there. The unit tests below read the same
//! fixture (`programs/broker/tests/fixtures/orca`) and must reproduce the
//! instruction that test sent byte for byte. [`net_buy_qty`] and
//! [`live_tick_arrays`] talk to an RPC and are covered only by
//! `tests/live_orca.rs` (ignored by default).

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use broker::{reference::dump_out, state::PX_SCALE};
use feed_kit::{
    cache::Cache,
    rpc::Rpc,
    solana::{b58, find_program_address, pubkey, AccountMeta, Pubkey},
};
use serde::Serialize;
use serde_json::{json, Value};

use crate::{
    chain::TOKEN_PROGRAM,
    depth::Measurement,
    jupiter::Route,
    net,
    rules::{self, FLOW_WINDOW_S},
    walk::TickArray,
};

/// `whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc`, on devnet and mainnet.
pub const WHIRLPOOL_PROGRAM: Pubkey = [
    14, 3, 104, 95, 142, 144, 144, 83, 228, 88, 18, 28, 102, 245, 167, 106, 237, 199, 112, 106,
    161, 28, 130, 248, 170, 149, 42, 143, 43, 120, 121, 169,
];
/// What the user interface and the log call the venue.
pub const VENUE_NAME: &str = "Orca Whirlpools";
/// A Whirlpool account: its size and Anchor discriminator.
pub const WHIRLPOOL_LEN: usize = 653;
pub const WHIRLPOOL_DISC: [u8; 8] = [63, 149, 209, 12, 225, 128, 99, 9];
/// Anchor's `global:swap`.
pub const SWAP_DISC: [u8; 8] = [0xf8, 0xc6, 0x9e, 0x91, 0xe1, 0x75, 0x87, 0xc8];
/// Ticks in one tick array.
pub const TICK_ARRAY_SIZE: i32 = 88;
/// The square-root price limits that leave a swap bounded only by its
/// threshold: the lowest when selling mint A, the highest when selling B.
pub const MIN_SQRT_PRICE: u128 = 4_295_048_016;
pub const MAX_SQRT_PRICE: u128 = 79_226_673_515_401_279_992_447_579_055;
/// What a quote may slip before the swap is refused, in bps.
pub const SLIPPAGE_BPS: u64 = 100;
/// Signatures asked for and transactions read for one flow measurement.
const FLOW_SIGNATURES: usize = 50;
const FLOW_TRANSACTIONS: usize = 25;
/// The gap between two `getTransaction` calls: at most two a second. The
/// public devnet endpoint answered 429 at 2.5 a second (14 Dec 2026).
pub const FLOW_PACE: Duration = Duration::from_millis(500);
/// How long a transaction's flow is remembered: twice the window, after
/// which its signature is never asked about again.
pub const FLOW_MEMORY: Duration = Duration::from_secs(2 * FLOW_WINDOW_S as u64);

/// One entry of `BROKER_MARKETS_JSON`: a token and the pool it is sold in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Market {
    #[serde(serialize_with = "as_b58")]
    pub mint: Pubkey,
    pub symbol: String,
    pub name: String,
    #[serde(serialize_with = "as_b58")]
    pub pool: Pubkey,
}

fn as_b58<S: serde::Serializer>(key: &Pubkey, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&b58(key))
}

/// `[{"mint","symbol","name","pool"}]`: at least one market, no token twice.
pub fn parse_markets(text: &str) -> Result<Vec<Market>> {
    let listed: Vec<Value> =
        serde_json::from_str(text).context("BROKER_MARKETS_JSON is not a JSON array")?;
    let mut markets: Vec<Market> = Vec::with_capacity(listed.len());
    for entry in &listed {
        let text = |field: &str| {
            entry[field]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| anyhow!("BROKER_MARKETS_JSON: a market has no {field}"))
        };
        let market = Market {
            mint: pubkey(text("mint")?).context("BROKER_MARKETS_JSON: mint")?,
            symbol: text("symbol")?.to_string(),
            name: text("name")?.to_string(),
            pool: pubkey(text("pool")?).context("BROKER_MARKETS_JSON: pool")?,
        };
        if markets.iter().any(|m| m.mint == market.mint) {
            bail!("BROKER_MARKETS_JSON names {} twice", b58(&market.mint));
        }
        markets.push(market);
    }
    if markets.is_empty() {
        bail!("BROKER_MARKETS_JSON names no market");
    }
    Ok(markets)
}

/// The market configured for `mint`.
pub fn market_of<'a>(markets: &'a [Market], mint: &Pubkey) -> Result<&'a Market> {
    markets
        .iter()
        .find(|market| market.mint == *mint)
        .ok_or_else(|| anyhow!("no market is configured for this token"))
}

/// What the agent reads of a Whirlpool account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolState {
    pub tick_spacing: u16,
    /// Millionths of the input.
    pub fee_rate: u16,
    pub liquidity: u128,
    /// Q64.64: the square root of mint B atoms per mint A atom.
    pub sqrt_price: u128,
    pub tick: i32,
    pub mint_a: Pubkey,
    pub vault_a: Pubkey,
    pub mint_b: Pubkey,
    pub vault_b: Pubkey,
}

impl PoolState {
    /// True when selling `mint` is a swap from A to B; an error when the
    /// pool does not hold it.
    pub fn sells_a(&self, mint: &Pubkey) -> Result<bool> {
        if *mint == self.mint_a {
            Ok(true)
        } else if *mint == self.mint_b {
            Ok(false)
        } else {
            bail!("the pool does not hold {}", b58(mint))
        }
    }
}

/// A Whirlpool account's bytes. Refuses anything that is not 653 bytes
/// starting with the Whirlpool discriminator.
pub fn decode(data: &[u8]) -> Result<PoolState> {
    if data.len() != WHIRLPOOL_LEN || data[..8] != WHIRLPOOL_DISC {
        bail!("not a Whirlpool account ({} bytes)", data.len());
    }
    let key = |at: usize| -> Pubkey { data[at..at + 32].try_into().expect("32 bytes") };
    let wide = |at: usize| u128::from_le_bytes(data[at..at + 16].try_into().expect("16 bytes"));
    Ok(PoolState {
        tick_spacing: u16::from_le_bytes(data[41..43].try_into().expect("2 bytes")),
        fee_rate: u16::from_le_bytes(data[45..47].try_into().expect("2 bytes")),
        liquidity: wide(49),
        sqrt_price: wide(65),
        tick: i32::from_le_bytes(data[81..85].try_into().expect("4 bytes")),
        mint_a: key(101),
        vault_a: key(133),
        mint_b: key(181),
        vault_b: key(213),
    })
}

/// `floor(a * 2^64 / b)`; `None` when `b` is zero or the result does not
/// fit. The numerator is wider than 128 bits, so its last 64 bits are
/// divided out one at a time.
fn shl64_div(a: u128, b: u128) -> Option<u128> {
    if b == 0 || b >> 127 != 0 {
        return None;
    }
    let (mut quotient, mut rest) = (a / b, a % b);
    for _ in 0..64 {
        if quotient >> 127 != 0 {
            return None;
        }
        (quotient, rest) = (quotient << 1, rest << 1);
        if rest >= b {
            (quotient, rest) = (quotient | 1, rest - b);
        }
    }
    Some(quotient)
}

/// `floor(a * b / 2^64)`; `None` when the result does not fit.
fn mul_shr64(a: u128, b: u128) -> Option<u128> {
    const LOW: u128 = u64::MAX as u128;
    let (a1, a0, b1, b0) = (a >> 64, a & LOW, b >> 64, b & LOW);
    let high = a1 * b1;
    if high >> 64 != 0 {
        return None;
    }
    (high << 64)
        .checked_add(a1 * b0)?
        .checked_add(a0 * b1)?
        .checked_add((a0 * b0) >> 64)
}

/// The pool as the constant-product pool it behaves as at its current
/// price: `L * 2^64 / sqrt(P)` atoms of mint A against `L * sqrt(P) / 2^64`
/// of mint B. Inside the current tick's liquidity a Whirlpool swap pays
/// exactly what such a pool would (to rounding); beyond it, less or more.
///
/// Refuses a pool that does not hold `mint` against `usdc_mint`, has no
/// liquidity in range, or whose reserves or price do not fit 64 bits.
pub fn measure(state: &PoolState, mint: &Pubkey, usdc_mint: &Pubkey) -> Result<Measurement> {
    let sells_a = state.sells_a(mint)?;
    let other = if sells_a {
        &state.mint_b
    } else {
        &state.mint_a
    };
    if other != usdc_mint {
        bail!(
            "the pool's other side is {}, not the config's USDC mint",
            b58(other)
        );
    }
    if state.liquidity == 0 || state.sqrt_price == 0 {
        bail!("the pool has no liquidity at its current price");
    }
    let fits = |reserve: Option<u128>| {
        reserve
            .and_then(|atoms| u64::try_from(atoms).ok())
            .filter(|atoms| *atoms > 0)
            .ok_or_else(|| anyhow!("the pool's virtual reserves do not fit"))
    };
    let reserve_a = fits(shl64_div(state.liquidity, state.sqrt_price))?;
    let reserve_b = fits(mul_shr64(state.liquidity, state.sqrt_price))?;
    let (r_token, r_usdc) = if sells_a {
        (reserve_a, reserve_b)
    } else {
        (reserve_b, reserve_a)
    };
    let mid_px = u64::try_from(u128::from(r_usdc) * u128::from(PX_SCALE) / u128::from(r_token))
        .map_err(|_| anyhow!("the pool's price does not fit"))?;
    Ok(Measurement {
        pool: rules::Pool {
            r_token,
            r_usdc,
            // Millionths to bps, rounded up: never quote a lower fee.
            fee_bps: state.fee_rate.div_ceil(100),
        },
        mid_px,
        confidence: 0,
        pools: 1,
    })
}

/// What the measured pool pays for `qty`: the constant-product output on
/// its virtual reserves after the fee.
pub fn quote(pool: &rules::Pool, qty: u64) -> Result<u64> {
    dump_out(qty, pool.r_token, pool.r_usdc, pool.fee_bps)
        .ok_or_else(|| anyhow!("no quote for this quantity"))
}

/// What the pool pays for a slice of `qty` of `mint`, to the atom: the
/// program's own arithmetic walked over the ticks of the arrays the swap
/// names ([`crate::walk`]). This, not [`quote`], is what a slice is checked
/// and sent against: the estimate is right inside the current tick and too
/// high once the slice crosses a tick where liquidity ends. A slice the
/// three arrays cannot cover is an error, as it is on chain.
pub fn quote_walked(state: &PoolState, arrays: &SwapArrays, mint: &Pubkey, qty: u64) -> Result<u64> {
    Ok(crate::walk::swap_exact_in(state, &arrays.ticks, qty, state.sells_a(mint)?)?.out)
}

/// The quote less [`SLIPPAGE_BPS`]: what the minimum-price rule is checked
/// against.
pub fn after_slippage(quote: u64) -> u64 {
    (u128::from(quote) * u128::from(10_000 - SLIPPAGE_BPS) / 10_000) as u64
}

/// The least the swap is told to pay: the quote after slippage, and never
/// under the owner's minimum for the slice, `ceil(qty * min_px / PX_SCALE)`.
/// Saturates: a threshold nobody can meet refuses the swap.
pub fn threshold(min_out: u64, qty: u64, min_px: u64) -> u64 {
    let floor = (u128::from(qty) * u128::from(min_px)).div_ceil(u128::from(PX_SCALE));
    min_out.max(u64::try_from(floor).unwrap_or(u64::MAX))
}

/// The start ticks of the three tick arrays a swap walks. Selling mint A:
/// the array holding the current tick and the two below it. Selling mint B:
/// the array holding the tick one spacing above the current one, and the
/// two above that, which is one array up when the current tick lies in the
/// last tick spacing of its array.
///
/// That shift is Orca's rule: `shift = aToB ? 0 : tickSpacing` in
/// `legacy-sdk/whirlpool/src/utils/swap-utils.ts:59-80`, and offsets
/// `[1, 2, 3]` when `tick_current_index + tick_spacing >= start_base +
/// ticks_in_array` in `programs/whirlpool/src/util/sparse_swap.rs:204-221`
/// (commit `044d0828`). The plan's "floor of the current tick" for both
/// directions leaves a swap at that edge with two arrays instead of three
/// (`tests/fixtures/orca/README.md`).
pub fn tick_array_starts(state: &PoolState, a_to_b: bool) -> [i32; 3] {
    let spacing = i32::from(state.tick_spacing).max(1);
    let span = spacing * TICK_ARRAY_SIZE;
    let from = if a_to_b { state.tick } else { state.tick.saturating_add(spacing) };
    let start = from.div_euclid(span) * span;
    let step = if a_to_b { -span } else { span };
    [
        start,
        start.saturating_add(step),
        start.saturating_add(2 * step),
    ]
}

/// `["tick_array", pool, decimal string of the start tick]`.
pub fn tick_array(pool: &Pubkey, start: i32) -> Pubkey {
    find_program_address(
        &[b"tick_array", pool, start.to_string().as_bytes()],
        &WHIRLPOOL_PROGRAM,
    )
}

/// `["oracle", pool]`. Named by every swap; not an account on devnet.
pub fn oracle(pool: &Pubkey) -> Pubkey {
    find_program_address(&[b"oracle", pool], &WHIRLPOOL_PROGRAM)
}

/// The three tick arrays to name, given which of the candidates exist: a
/// missing later array is replaced by the last one that exists, and a
/// missing first array is an error (the swap cannot start).
pub fn usable_tick_arrays(candidates: [Pubkey; 3], exists: [bool; 3]) -> Result<[Pubkey; 3]> {
    if !exists[0] {
        bail!(
            "the pool's current tick array {} does not exist",
            b58(&candidates[0])
        );
    }
    let mut arrays = candidates;
    for index in 1..3 {
        if !exists[index] {
            arrays[index] = arrays[index - 1];
        }
    }
    Ok(arrays)
}

/// The tick arrays of a swap: the three addresses to name, and the ticks of
/// those that exist, in the order the swap walks them.
#[derive(Clone, Debug)]
pub struct SwapArrays {
    pub keys: [Pubkey; 3],
    pub ticks: Vec<TickArray>,
}

/// [`SwapArrays`] from the three candidate accounts as the chain holds them
/// (`None`: no such account). The program walks the candidates in order and
/// stops at the first that is missing, so only that prefix is kept.
pub fn swap_arrays(pool: &Pubkey, state: &PoolState, a_to_b: bool, found: &[Option<Vec<u8>>]) -> Result<SwapArrays> {
    if found.len() != 3 {
        bail!("{} tick array accounts for 3 addresses", found.len());
    }
    let candidates = tick_array_starts(state, a_to_b).map(|start| tick_array(pool, start));
    let keys = usable_tick_arrays(candidates, core::array::from_fn(|index| found[index].is_some()))?;
    let ticks = found
        .iter()
        .map_while(|account| account.as_deref())
        .map(|data| TickArray::decode(data, pool, state.tick_spacing))
        .collect::<Result<Vec<_>>>()?;
    Ok(SwapArrays { keys, ticks })
}

/// The tick arrays for a swap of `pool` in its current state, read from the
/// chain.
pub async fn live_tick_arrays(rpc: &Rpc, pool: &Pubkey, state: &PoolState, a_to_b: bool) -> Result<SwapArrays> {
    let candidates = tick_array_starts(state, a_to_b).map(|start| tick_array(pool, start));
    swap_arrays(pool, state, a_to_b, &rpc.multiple_accounts(&candidates).await?)
}

fn r(pubkey: Pubkey) -> AccountMeta {
    AccountMeta {
        pubkey,
        is_signer: false,
        is_writable: false,
    }
}
fn w(pubkey: Pubkey) -> AccountMeta {
    AccountMeta {
        pubkey,
        is_signer: false,
        is_writable: true,
    }
}

/// Whirlpool's `swap` for the mandate as the route of a slice: exactly
/// `qty` of `mint` in, at least `threshold` of the other mint out.
///
/// Accounts, in Whirlpool's order: token program, token authority (the
/// mandate, read-only: the program signs for it and the agent's transaction
/// does not), pool, owner account A, pool vault A, owner account B, pool
/// vault B, three tick arrays, oracle. The owner accounts are the mandate's
/// vaults.
#[allow(clippy::too_many_arguments)]
pub fn route(
    pool: &Pubkey,
    state: &PoolState,
    mint: &Pubkey,
    mandate: &Pubkey,
    vault_t: &Pubkey,
    vault_usdc: &Pubkey,
    tick_arrays: &[Pubkey; 3],
    qty: u64,
    threshold: u64,
) -> Result<Route> {
    let a_to_b = state.sells_a(mint)?;
    let (owner_a, owner_b) = if a_to_b {
        (vault_t, vault_usdc)
    } else {
        (vault_usdc, vault_t)
    };
    let limit = if a_to_b {
        MIN_SQRT_PRICE
    } else {
        MAX_SQRT_PRICE
    };
    let mut data = SWAP_DISC.to_vec();
    data.extend_from_slice(&qty.to_le_bytes());
    data.extend_from_slice(&threshold.to_le_bytes());
    data.extend_from_slice(&limit.to_le_bytes());
    // The amount is the input; the direction.
    data.extend_from_slice(&[1, u8::from(a_to_b)]);
    Ok(Route {
        program: WHIRLPOOL_PROGRAM,
        accounts: vec![
            r(TOKEN_PROGRAM),
            r(*mandate),
            w(*pool),
            w(*owner_a),
            w(state.vault_a),
            w(*owner_b),
            w(state.vault_b),
            w(tick_arrays[0]),
            w(tick_arrays[1]),
            w(tick_arrays[2]),
            r(oracle(pool)),
        ],
        data,
    })
}

/// The change of a token account's balance in one transaction, from
/// `getTransaction`'s `meta` (an account absent on one side held nothing).
fn balance_change(transaction: &Value, account: &str) -> Option<i128> {
    let message = &transaction["transaction"]["message"];
    // `json` encoding lists the static keys and puts the looked-up ones in
    // the meta; `jsonParsed` lists all of them as objects.
    let mut keys: Vec<&str> = message["accountKeys"]
        .as_array()?
        .iter()
        .filter_map(|key| key.as_str().or_else(|| key["pubkey"].as_str()))
        .collect();
    if message["accountKeys"][0].is_string() {
        for side in ["writable", "readonly"] {
            if let Some(loaded) = transaction["meta"]["loadedAddresses"][side].as_array() {
                keys.extend(loaded.iter().filter_map(Value::as_str));
            }
        }
    }
    let index = keys.iter().position(|key| *key == account)? as u64;
    let amount = |side: &str| -> Option<i128> {
        let Some(entry) = transaction["meta"][side]
            .as_array()?
            .iter()
            .find(|entry| entry["accountIndex"].as_u64() == Some(index))
        else {
            return Some(0);
        };
        entry["uiTokenAmount"]["amount"].as_str()?.parse().ok()
    };
    Some(amount("postTokenBalances")? - amount("preTokenBalances")?)
}

/// What one transaction bought (positive) or sold (negative) of the token
/// in the pool, in token atoms: a buy takes tokens out of the pool's token
/// vault and puts USDC into the other, a sell the reverse. Both vaults
/// moving the same way is a liquidity change and counts as nothing.
pub fn flow(transaction: &Value, vault_token: &str, vault_usdc: &str) -> i128 {
    let (Some(tokens), Some(usdc)) = (
        balance_change(transaction, vault_token),
        balance_change(transaction, vault_usdc),
    ) else {
        return 0;
    };
    if (tokens < 0 && usdc > 0) || (tokens > 0 && usdc < 0) {
        -tokens
    } else {
        0
    }
}

/// The signatures worth reading out of `getSignaturesForAddress`: without
/// an error, inside the last [`FLOW_WINDOW_S`] seconds, the newest
/// [`FLOW_TRANSACTIONS`].
pub fn recent_signatures(listed: &Value, now: i64) -> Vec<String> {
    listed
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|entry| entry["err"].is_null())
        .filter(|entry| {
            entry["blockTime"]
                .as_i64()
                .is_some_and(|at| at <= now && at > now - FLOW_WINDOW_S)
        })
        .filter_map(|entry| entry["signature"].as_str().map(str::to_string))
        .take(FLOW_TRANSACTIONS)
        .collect()
}

/// True when an RPC error is the endpoint's rate limit (HTTP or JSON-RPC
/// 429), which passes on its own, and not a wrong answer.
pub fn rate_limited(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    text.contains("\"code\":429") || text.contains("429 Too Many Requests") || text.contains("Too many requests")
}

/// How long the last good measurement stands in while the RPC is rate
/// limiting: a 429 passes on its own, and failing closed on every tick
/// would stop every mandate for as long as it lasts.
pub const STALE_ON_LIMIT_S: i64 = 60;

/// True when a measurement that failed with `error` may be replaced by the
/// one made at `measured_at`: only for a rate limit, and only for
/// [`STALE_ON_LIMIT_S`] seconds. Any other failure, or an older
/// measurement, fails closed.
pub fn usable_after(error: &anyhow::Error, measured_at: i64, now: i64) -> bool {
    rate_limited(error) && (0..=STALE_ON_LIMIT_S).contains(&(now - measured_at))
}

/// Why a measurement failed, in the words the seller's `wait` row and
/// `/status` show.
pub fn failure_note(error: &anyhow::Error) -> &'static str {
    if rate_limited(error) {
        "the RPC is rate limiting the agent (HTTP 429)"
    } else {
        "the token's market could not be read"
    }
}

/// A cache for [`net_buy_qty`]: what each transaction it has read did, by
/// signature.
pub fn flow_memory() -> Cache<String, i128> {
    Cache::new(FLOW_MEMORY)
}

/// Buys less sells of `mint` in `pool` over the last [`FLOW_WINDOW_S`]
/// seconds, in token atoms; zero when sells were larger. Read from the
/// chain: the pool's recent transactions and what each did to its vaults.
///
/// Each transaction is fetched once: its flow is kept in `seen` by
/// signature, so a quiet pool costs one call a measurement and a busy one
/// only its new transactions. Every fetch waits [`FLOW_PACE`] first. An error
/// (a 429 among them: see [`rate_limited`]) fails the whole measurement,
/// because leaving a sale out would overstate the buying; what was read
/// before it stays in `seen`, so the next attempt has less to fetch.
pub async fn net_buy_qty(
    rpc: &Rpc,
    pool: &Pubkey,
    state: &PoolState,
    mint: &Pubkey,
    now: i64,
    seen: &Cache<String, i128>,
) -> Result<u64> {
    let (vault_token, vault_usdc) = if state.sells_a(mint)? {
        (b58(&state.vault_a), b58(&state.vault_b))
    } else {
        (b58(&state.vault_b), b58(&state.vault_a))
    };
    let listed = rpc
        .call("getSignaturesForAddress", json!([b58(pool), {"limit": FLOW_SIGNATURES, "commitment": "confirmed"}]))
        .await?;
    let mut net = 0i128;
    for signature in recent_signatures(&listed, now) {
        if let Some(known) = seen.get(&signature) {
            net += known;
            continue;
        }
        // Before every fetch, the first too: measurements of two pools one
        // after the other keep the pace between them.
        tokio::time::sleep(FLOW_PACE).await;
        let transaction = rpc
            .call(
                "getTransaction",
                json!([signature, {"encoding": "json", "commitment": "confirmed", "maxSupportedTransactionVersion": 0}]),
            )
            .await?;
        if transaction.is_null() {
            // Listed but not yet readable: asked again next time.
            bail!("a recent pool transaction is not readable yet");
        }
        let moved = if transaction["meta"]["err"].is_null() { flow(&transaction, &vault_token, &vault_usdc) } else { 0 };
        seen.insert(signature, moved);
        net += moved;
    }
    Ok(u64::try_from(net.max(0)).unwrap_or(u64::MAX))
}

/// What the agent checks before it starts: the configured swap program is
/// the Whirlpool program.
pub fn check_swap_program(swap_program: &Pubkey) -> Result<()> {
    if *swap_program != WHIRLPOOL_PROGRAM {
        bail!(
            "BROKER_VENUE=orca, but the program's config allows swaps through {}, not the Whirlpool program {}",
            b58(swap_program),
            b58(&WHIRLPOOL_PROGRAM)
        );
    }
    Ok(())
}

/// One configured market against the account at its pool address: owned by
/// the Whirlpool program, a Whirlpool, holding the market's token against
/// the config's USDC mint, and measurable.
pub fn check_market(
    market: &Market,
    owner: &Pubkey,
    data: &[u8],
    usdc_mint: &Pubkey,
) -> Result<Measurement> {
    let named = format!("market {} ({})", market.symbol, b58(&market.pool));
    if *owner != WHIRLPOOL_PROGRAM {
        bail!(
            "{named}: the pool is owned by {}, not the Whirlpool program",
            b58(owner)
        );
    }
    let state = decode(data).with_context(|| named.clone())?;
    measure(&state, &market.mint, usdc_mint).with_context(|| named)
}

/// [`check_swap_program`] and [`check_market`] for every market, on chain.
pub async fn verify(
    rpc: &Rpc,
    markets: &[Market],
    swap_program: &Pubkey,
    usdc_mint: &Pubkey,
) -> Result<()> {
    check_swap_program(swap_program)?;
    for market in markets {
        let (owner, data) = net::info(rpc, &market.pool).await?.ok_or_else(|| {
            anyhow!(
                "market {}: no account at pool {}",
                market.symbol,
                b58(&market.pool)
            )
        })?;
        let measured = check_market(market, &owner, &data, usdc_mint)?;
        tracing::info!(
            "market {} in pool {}: mid {} USDC atoms per 1e9 token atoms",
            market.symbol,
            b58(&market.pool),
            measured.mid_px
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use broker::slice::meets_min;

    const FIXTURES: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../programs/broker/tests/fixtures/orca"
    );

    /// What `runtime_orca.rs` recorded of the slice it sold in LiteSVM.
    fn recorded() -> Value {
        let text = std::fs::read_to_string(format!("{FIXTURES}/slice.json")).expect("slice.json");
        serde_json::from_str(&text).expect("slice.json is JSON")
    }

    fn key(value: &Value) -> Pubkey {
        pubkey(value.as_str().expect("an address")).expect("an address")
    }

    fn number<T: std::str::FromStr>(value: &Value) -> T
    where
        T::Err: std::fmt::Debug,
    {
        value
            .as_str()
            .expect("a number written as a string")
            .parse()
            .expect("a number")
    }

    /// The captured devSAMO/devUSDC pool account.
    fn captured() -> (Pubkey, Vec<u8>) {
        let pool = recorded()["pool"].as_str().expect("the pool").to_string();
        let data =
            std::fs::read(format!("{FIXTURES}/accounts/{pool}.bin")).expect("the captured pool");
        (pubkey(&pool).unwrap(), data)
    }

    #[test]
    fn the_whirlpool_program_is_the_address_it_says() {
        assert_eq!(
            b58(&WHIRLPOOL_PROGRAM),
            "whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc"
        );
        assert_eq!(recorded()["whirlpool_program"], b58(&WHIRLPOOL_PROGRAM));
    }

    #[test]
    fn the_captured_pool_decodes_to_what_the_program_test_read() {
        let (fixture, (_, data)) = (recorded(), captured());
        let state = decode(&data).unwrap();
        let expected = &fixture["state"];
        assert_eq!(
            u64::from(state.tick_spacing),
            expected["tick_spacing"].as_u64().unwrap()
        );
        assert_eq!(
            u64::from(state.fee_rate),
            expected["fee_rate"].as_u64().unwrap()
        );
        assert_eq!(state.liquidity, number::<u128>(&expected["liquidity"]));
        assert_eq!(state.sqrt_price, number::<u128>(&expected["sqrt_price"]));
        assert_eq!(i64::from(state.tick), expected["tick"].as_i64().unwrap());
        assert_eq!(state.mint_a, key(&expected["mint_a"]));
        assert_eq!(state.vault_a, key(&expected["vault_a"]));
        assert_eq!(state.mint_b, key(&expected["mint_b"]));
        assert_eq!(state.vault_b, key(&expected["vault_b"]));
        // The tick is the one the square-root price implies: 1.0001^tick
        // is the price, to the width of one tick.
        let price = (state.sqrt_price as f64 / 2f64.powi(64)).powi(2);
        assert!((price.ln() / 1.0001f64.ln() - f64::from(state.tick)).abs() < 1.0);
    }

    #[test]
    fn anything_but_a_whirlpool_is_refused() {
        let (_, data) = captured();
        assert!(decode(&data[..652]).is_err());
        assert!(decode(&[&data[..], &[0]].concat()).is_err());
        let mut other = data.clone();
        other[0] ^= 1;
        assert!(decode(&other).is_err());
        assert!(decode(&[]).is_err());
        // A token account is not a pool.
        assert!(decode(&[0; 165]).is_err());
    }

    #[test]
    fn the_measurement_is_the_virtual_reserves_and_matches_the_recorded_swap() {
        let (fixture, (_, data)) = (recorded(), captured());
        let state = decode(&data).unwrap();
        let (mint, usdc) = (
            key(&fixture["measure"]["mint"]),
            key(&fixture["measure"]["usdc_mint"]),
        );
        let measured = measure(&state, &mint, &usdc).unwrap();
        let expected = &fixture["measure"];
        assert_eq!(measured.pool.r_token, number::<u64>(&expected["r_token"]));
        assert_eq!(measured.pool.r_usdc, number::<u64>(&expected["r_usdc"]));
        assert_eq!(measured.mid_px, number::<u64>(&expected["mid_px"]));
        assert_eq!(
            u64::from(measured.pool.fee_bps),
            expected["fee_bps"].as_u64().unwrap()
        );
        assert_eq!((measured.confidence, measured.pools), (0, 1));
        assert!(measured.postable());

        // The quote on those reserves against what the Whirlpool program
        // paid for the same slice on the same state: within two atoms, and
        // the threshold sent with it was met.
        let slice = &fixture["slice"];
        let (qty, out) = (number::<u64>(&slice["qty"]), number::<u64>(&slice["out"]));
        let quoted = quote(&measured.pool, qty).unwrap();
        assert_eq!(quoted, number::<u64>(&slice["constant_product_out"]));
        assert!(
            quoted.abs_diff(out) <= 2,
            "quoted {quoted}, the pool paid {out}"
        );
        let min_px = number::<u64>(&slice["min_px"]);
        assert_eq!(slice["slippage_bps"].as_u64(), Some(SLIPPAGE_BPS));
        let least = threshold(after_slippage(quoted), qty, min_px);
        assert_eq!(least, number::<u64>(&slice["threshold"]));
        assert!(out >= least && meets_min(qty, out, min_px));
        assert!(rules::check_quote(qty, after_slippage(quoted), min_px).is_ok());
    }

    #[test]
    fn a_pool_is_measured_from_either_side_and_refused_when_it_is_not_the_market() {
        let (_, data) = captured();
        let state = decode(&data).unwrap();
        let (samo, usdc) = (state.mint_a, state.mint_b);
        let direct = measure(&state, &samo, &usdc).unwrap();
        // The same pool read as "USDC sold for devSAMO": the reserves swap.
        let mirrored = measure(&state, &usdc, &samo).unwrap();
        assert_eq!(
            (mirrored.pool.r_token, mirrored.pool.r_usdc),
            (direct.pool.r_usdc, direct.pool.r_token)
        );
        // Not this pool's token, or not against the config's USDC.
        assert!(measure(&state, &[9; 32], &usdc).is_err());
        assert!(measure(&state, &samo, &[9; 32]).is_err());
        assert!(measure(&state, &samo, &samo).is_err());
        // No liquidity in range.
        let empty = PoolState {
            liquidity: 0,
            ..state
        };
        assert!(measure(&empty, &samo, &usdc).is_err());
        // Reserves beyond 64 bits.
        let huge = PoolState {
            liquidity: u128::MAX,
            ..state
        };
        assert!(measure(&huge, &samo, &usdc).is_err());
        let tiny = PoolState {
            sqrt_price: 1,
            ..state
        };
        assert!(measure(&tiny, &samo, &usdc).is_err());
        let steep = PoolState {
            sqrt_price: MAX_SQRT_PRICE,
            ..state
        };
        assert!(measure(&steep, &samo, &usdc).is_err());
        // The fee is rounded up to whole bps.
        let odd = PoolState {
            fee_rate: 2_001,
            ..state
        };
        assert_eq!(measure(&odd, &samo, &usdc).unwrap().pool.fee_bps, 21);
    }

    #[test]
    fn wide_arithmetic_is_exact() {
        assert_eq!(shl64_div(1, 1), Some(1 << 64));
        assert_eq!(shl64_div(3, 2), Some(3 << 63));
        assert_eq!(shl64_div(1, 3), Some(((1u128 << 64) - 1) / 3));
        assert_eq!(shl64_div(u128::MAX, 1), None);
        assert_eq!(shl64_div(1, 0), None);
        assert_eq!(shl64_div(u128::MAX >> 1, u128::MAX >> 1), Some(1 << 64));
        assert_eq!(mul_shr64(1 << 64, 7), Some(7));
        assert_eq!(mul_shr64((1 << 64) + 1, (1 << 64) + 1), Some((1 << 64) + 2));
        assert_eq!(
            mul_shr64(u64::MAX as u128, u64::MAX as u128),
            Some(u64::MAX as u128 - 1)
        );
        assert_eq!(mul_shr64(u128::MAX, u128::MAX), None);
        assert_eq!(mul_shr64(u128::MAX, 1 << 64), Some(u128::MAX));
        assert_eq!(mul_shr64(u128::MAX, (1 << 64) + 1), None);
    }

    #[test]
    fn the_threshold_is_the_quote_after_slippage_and_never_under_the_minimum() {
        assert_eq!(after_slippage(500_903), 495_893);
        assert_eq!(after_slippage(0), 0);
        assert_eq!(
            after_slippage(u64::MAX),
            (u128::from(u64::MAX) * 99 / 100) as u64
        );
        // 50 tokens at a minimum of 0.009536: 476,800 atoms.
        assert_eq!(threshold(495_893, 50_000_000_000, 9_536), 495_893);
        assert_eq!(threshold(400_000, 50_000_000_000, 9_536), 476_800);
        // A fraction of an atom is owed whole.
        assert_eq!(threshold(0, 1_001, 1_000_000), 2);
        assert_eq!(threshold(0, u64::MAX, u64::MAX), u64::MAX);
    }

    #[test]
    fn the_route_is_the_instruction_the_program_test_sent() {
        let (fixture, (pool, data)) = (recorded(), captured());
        let state = decode(&data).unwrap();
        let slice = &fixture["slice"];
        let (mandate, vault_t, vault_usdc) = (
            key(&slice["mandate"]),
            key(&slice["vault_t"]),
            key(&slice["vault_usdc"]),
        );
        let mint = key(&fixture["measure"]["mint"]);
        let a_to_b = state.sells_a(&mint).unwrap();
        assert_eq!(slice["a_to_b"].as_bool(), Some(a_to_b));

        let arrays = tick_array_starts(&state, a_to_b).map(|start| tick_array(&pool, start));
        let recorded_arrays: Vec<Pubkey> = slice["tick_arrays"]
            .as_array()
            .unwrap()
            .iter()
            .map(key)
            .collect();
        assert_eq!(arrays.to_vec(), recorded_arrays);
        assert_eq!(oracle(&pool), key(&slice["oracle"]));

        let (qty, least) = (
            number::<u64>(&slice["qty"]),
            number::<u64>(&slice["threshold"]),
        );
        let built = route(
            &pool,
            &state,
            &mint,
            &mandate,
            &vault_t,
            &vault_usdc,
            &arrays,
            qty,
            least,
        )
        .unwrap();
        assert_eq!(built.program, WHIRLPOOL_PROGRAM);
        let sent = slice["route"].as_array().unwrap();
        assert_eq!(built.accounts.len(), sent.len());
        assert_eq!(built.accounts.len(), 11);
        for (meta, expected) in built.accounts.iter().zip(sent) {
            assert_eq!(b58(&meta.pubkey), expected["pubkey"].as_str().unwrap());
            assert_eq!(Some(meta.is_writable), expected["writable"].as_bool());
            assert_eq!(Some(meta.is_signer), expected["signer"].as_bool());
        }
        let hex: String = built
            .data
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(hex, slice["data"].as_str().unwrap());
        // No account signs in the agent's transaction; the mandate is passed
        // read-only and the vaults are the owner accounts.
        assert!(built.accounts.iter().all(|meta| !meta.is_signer));
        assert_eq!(
            (built.accounts[1].pubkey, built.accounts[1].is_writable),
            (mandate, false)
        );
        assert_eq!(
            (built.accounts[3].pubkey, built.accounts[5].pubkey),
            (vault_t, vault_usdc)
        );
    }

    #[test]
    fn selling_mint_b_swaps_the_owner_accounts_the_limit_and_the_direction() {
        let (pool, data) = captured();
        let state = decode(&data).unwrap();
        let (mandate, vault_t, vault_usdc) = ([11; 32], [21; 32], [22; 32]);
        let up = tick_array_starts(&state, false);
        let down = tick_array_starts(&state, true);
        let span = i32::from(state.tick_spacing) * TICK_ARRAY_SIZE;
        // The captured tick is in the middle of its array: both directions
        // start there.
        assert_eq!(down, [up[0], up[0] - span, up[0] - 2 * span]);
        assert_eq!(up, [up[0], up[0] + span, up[0] + 2 * span]);
        // The start is floored, also below zero: the captured tick is negative.
        assert!(state.tick < 0 && up[0] <= state.tick && state.tick < up[0] + span);
        assert_eq!(up[0].rem_euclid(span), 0);

        let arrays = up.map(|start| tick_array(&pool, start));
        let built = route(
            &pool,
            &state,
            &state.mint_b,
            &mandate,
            &vault_t,
            &vault_usdc,
            &arrays,
            7,
            3,
        )
        .unwrap();
        assert_eq!(
            (built.accounts[3].pubkey, built.accounts[5].pubkey),
            (vault_usdc, vault_t)
        );
        assert_eq!(built.data[..8], SWAP_DISC);
        assert_eq!(built.data[8..16], 7u64.to_le_bytes());
        assert_eq!(built.data[16..24], 3u64.to_le_bytes());
        assert_eq!(built.data[24..40], MAX_SQRT_PRICE.to_le_bytes());
        assert_eq!(built.data[40..], [1, 0]);
        assert_eq!(built.data.len(), 42);
        // A token the pool does not hold has no route.
        assert!(route(
            &pool,
            &state,
            &[9; 32],
            &mandate,
            &vault_t,
            &vault_usdc,
            &arrays,
            7,
            3
        )
        .is_err());
    }

    /// Orca's SDK, transcribed: `getTickArrayPublicKeysWithStartTickIndex`
    /// with `TickUtil.getStartTickIndex(tick + shift, spacing, offset)`
    /// (`legacy-sdk/whirlpool/src/utils/swap-utils.ts:59-80`).
    fn orca_sdk_starts(tick: i32, spacing: i32, a_to_b: bool) -> [i32; 3] {
        let shift = if a_to_b { 0 } else { spacing };
        let span = spacing * TICK_ARRAY_SIZE;
        core::array::from_fn(|index| {
            let offset = if a_to_b { -(index as i32) } else { index as i32 };
            (tick + shift).div_euclid(span) * span + offset * span
        })
    }

    /// Orca's program, transcribed: `get_start_tick_indexes`
    /// (`programs/whirlpool/src/util/sparse_swap.rs:204-221`).
    fn orca_program_starts(tick: i32, spacing: i32, a_to_b: bool) -> [i32; 3] {
        let span = spacing * TICK_ARRAY_SIZE;
        let base = tick.div_euclid(span) * span;
        let offsets = if a_to_b {
            [0, -1, -2]
        } else if tick + spacing >= base + span {
            [1, 2, 3]
        } else {
            [0, 1, 2]
        };
        offsets.map(|offset| base + offset * span)
    }

    #[test]
    fn selling_mint_b_at_a_tick_array_edge_starts_one_array_up_as_orca_does() {
        let (_, data) = captured();
        let state = decode(&data).unwrap();
        let at = |tick: i32, a_to_b: bool| tick_array_starts(&PoolState { tick, ..state }, a_to_b);
        // The array at -118,272 ends at -112,641; its last spacing begins at -112,704.
        assert_eq!(at(-112_705, false), [-118_272, -112_640, -107_008]);
        assert_eq!(at(-112_704, false), [-112_640, -107_008, -101_376]);
        assert_eq!(at(-112_650, false), [-112_640, -107_008, -101_376]);
        assert_eq!(at(-112_641, false), [-112_640, -107_008, -101_376]);
        assert_eq!(at(-112_640, false), [-112_640, -107_008, -101_376]);
        // Selling mint A never shifts.
        assert_eq!(at(-112_641, true), [-118_272, -123_904, -129_536]);
        assert_eq!(at(-112_640, true), [-112_640, -118_272, -123_904]);
        // The two edge cases the dumped program was run on (walk.json).
        let recorded: Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/orca/walk.json")).unwrap(),
        )
        .unwrap();
        let starts = |value: &Value| -> Vec<i32> { value.as_array().unwrap().iter().map(|n| n.as_i64().unwrap() as i32).collect() };
        let edge = &recorded["edge"];
        assert_eq!(at(edge["tick"].as_i64().unwrap() as i32, false).to_vec(), starts(&edge["orca_tick_arrays"]));
        let before = edge["one_tick_before_the_edge"]["tick"].as_i64().unwrap() as i32;
        assert_eq!(at(before, false).to_vec(), starts(&edge["unshifted_tick_arrays"]));

        // Every tick around every kind of border, both spacings in use on
        // devnet and two others, against both of Orca's own formulations.
        for spacing in [1u16, 8, 64, 128] {
            let span = i32::from(spacing) * TICK_ARRAY_SIZE;
            for border in [-3 * span, -span, 0, span, 2 * span] {
                for tick in border - 2 * i32::from(spacing) - 1..=border + i32::from(spacing) + 1 {
                    let pool = PoolState { tick, tick_spacing: spacing, ..state };
                    for a_to_b in [true, false] {
                        let ours = tick_array_starts(&pool, a_to_b);
                        assert_eq!(ours, orca_sdk_starts(tick, i32::from(spacing), a_to_b), "tick {tick} spacing {spacing}");
                        assert_eq!(ours, orca_program_starts(tick, i32::from(spacing), a_to_b), "tick {tick} spacing {spacing}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_swap_arrays_are_the_existing_prefix_of_the_candidates() {
        let (pool, data) = captured();
        let state = decode(&data).unwrap();
        let read = |start: i32| {
            let name = b58(&tick_array(&pool, start));
            std::fs::read(format!("{FIXTURES}/accounts/{name}.bin")).ok()
        };
        let found: Vec<Option<Vec<u8>>> = tick_array_starts(&state, true).iter().map(|start| read(*start)).collect();
        assert!(found.iter().all(Option::is_some));
        let all = swap_arrays(&pool, &state, true, &found).unwrap();
        assert_eq!(all.keys, tick_array_starts(&state, true).map(|start| tick_array(&pool, start)));
        assert_eq!(all.ticks.iter().map(|array| array.start).collect::<Vec<_>>(), tick_array_starts(&state, true));
        // The second missing: its address repeats the first, and the walk
        // has one array, whatever the third holds.
        let gap = vec![found[0].clone(), None, found[2].clone()];
        let one = swap_arrays(&pool, &state, true, &gap).unwrap();
        assert_eq!(one.keys, [all.keys[0], all.keys[0], all.keys[2]]);
        assert_eq!(one.ticks.len(), 1);
        // No first array, a short answer, or an account that is not a tick array of this pool.
        assert!(swap_arrays(&pool, &state, true, &[None, found[1].clone(), found[2].clone()]).is_err());
        assert!(swap_arrays(&pool, &state, true, &found[..2]).is_err());
        assert!(swap_arrays(&pool, &state, true, &[Some(vec![0; 9_988]), None, None]).is_err());
        assert!(swap_arrays(&[9; 32], &state, true, &found).is_err());
    }

    #[test]
    fn a_slice_is_quoted_by_walking_the_ticks_not_by_the_estimate() {
        let (pool, data) = captured();
        let state = decode(&data).unwrap();
        let found: Vec<Option<Vec<u8>>> = tick_array_starts(&state, true)
            .iter()
            .map(|start| std::fs::read(format!("{FIXTURES}/accounts/{}.bin", b58(&tick_array(&pool, *start)))).ok())
            .collect();
        let arrays = swap_arrays(&pool, &state, true, &found).unwrap();
        let estimate = measure(&state, &state.mint_a, &state.mint_b).unwrap().pool;
        const SAMO: u64 = 1_000_000_000;
        // Inside the current tick the two agree to the atom.
        assert_eq!(quote_walked(&state, &arrays, &state.mint_a, 50 * SAMO).unwrap(), 500_903);
        assert_eq!(quote(&estimate, 50 * SAMO).unwrap(), 500_903);
        // Across the tick where most of the liquidity ends, the program paid
        // 170,880,942,096 (walk.json); the estimate says 3% more.
        let walked = quote_walked(&state, &arrays, &state.mint_a, 20_000_000 * SAMO).unwrap();
        assert_eq!(walked, 170_880_942_096);
        assert!(quote(&estimate, 20_000_000 * SAMO).unwrap() > walked + walked * 3 / 100);
        // A slice the three arrays cannot cover has no quote, and a token
        // the pool does not hold has none either.
        assert!(quote_walked(&state, &arrays, &state.mint_a, 60_000_000 * SAMO).is_err());
        assert!(quote_walked(&state, &arrays, &[9; 32], SAMO).is_err());
    }

    #[test]
    fn a_rate_limit_keeps_the_last_measurement_for_a_minute_and_nothing_else_does() {
        let limited = anyhow::Error::msg(r#"getTransaction: {"code":429,"message":"Too many requests"}"#);
        let broken = anyhow!("not a Whirlpool account (165 bytes)");
        let measured_at = 1_000;
        assert!(usable_after(&limited, measured_at, measured_at));
        assert!(usable_after(&limited, measured_at, measured_at + STALE_ON_LIMIT_S));
        assert!(!usable_after(&limited, measured_at, measured_at + STALE_ON_LIMIT_S + 1));
        // Never for another failure, however fresh, nor for a clock that ran back.
        assert!(!usable_after(&broken, measured_at, measured_at + 1));
        assert!(!usable_after(&limited, measured_at, measured_at - 1));
        assert_eq!(failure_note(&limited), "the RPC is rate limiting the agent (HTTP 429)");
        assert_eq!(failure_note(&broken), "the token's market could not be read");
    }

    #[test]
    fn a_rate_limit_is_told_from_other_failures() {
        let limited = anyhow::Error::msg(r#"getTransaction: {"code":429,"message":"Too many requests for a specific RPC call"}"#);
        assert!(rate_limited(&limited));
        assert!(rate_limited(&limited.context("measuring the pool")));
        assert!(rate_limited(&anyhow!("getSignaturesForAddress: invalid response: 429 Too Many Requests")));
        assert!(!rate_limited(&anyhow::Error::msg(r#"getTransaction: {"code":-32602,"message":"Invalid param"}"#)));
        assert!(!rate_limited(&anyhow!("not a Whirlpool account (165 bytes)")));
    }

    /// A JSON-RPC endpoint with three recent pool transactions: two buys of
    /// 300 and a sale of 100. It counts `getTransaction` calls and answers
    /// 429 to the third while `limit` is set.
    async fn pool_rpc(
        limit: std::sync::Arc<std::sync::atomic::AtomicBool>,
        vaults: (String, String),
    ) -> (Rpc, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use axum::{routing::post, Json, Router};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let now = feed_kit::now_s() as i64;
        let mock = Router::new().route(
            "/",
            post(move |Json(body): Json<Value>| {
                let (counted, limit, vaults) = (counted.clone(), limit.clone(), vaults.clone());
                async move {
                    let answer = |result: Value| Json(json!({"jsonrpc": "2.0", "id": body["id"], "result": result}));
                    match body["method"].as_str() {
                        Some("getSignaturesForAddress") => answer(json!([
                            {"signature": "buy-1", "err": null, "blockTime": now - 5},
                            {"signature": "buy-2", "err": null, "blockTime": now - 20},
                            {"signature": "sell", "err": null, "blockTime": now - 40},
                            {"signature": "old", "err": null, "blockTime": now - 4_000},
                        ])),
                        Some("getTransaction") => {
                            counted.fetch_add(1, Ordering::SeqCst);
                            let signature = body["params"][0].as_str().unwrap_or_default().to_string();
                            if signature == "sell" && limit.load(Ordering::SeqCst) {
                                return Json(json!({"jsonrpc": "2.0", "id": body["id"], "error": {"code": 429, "message": "Too many requests for a specific RPC call"}}));
                            }
                            let (before, after) = if signature == "sell" { ("700", "800") } else { ("1000", "700") };
                            let usdc = if signature == "sell" { ("53", "52") } else { ("50", "53") };
                            answer(transaction(
                                json!(["payer", vaults.0, vaults.1]),
                                json!({"writable": [], "readonly": []}),
                                &[(1, before), (2, usdc.0)],
                                &[(1, after), (2, usdc.1)],
                            ))
                        }
                        _ => Json(json!({"jsonrpc": "2.0", "id": body["id"], "error": {"code": -32601, "message": "not here"}})),
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        (Rpc::new(&url).unwrap(), calls)
    }

    #[tokio::test]
    async fn each_pool_transaction_is_fetched_once_paced_and_a_rate_limit_fails_closed() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let limit = std::sync::Arc::new(AtomicBool::new(true));
        let (_, data) = captured();
        let state = decode(&data).unwrap();
        let (rpc, calls) = pool_rpc(limit.clone(), (b58(&state.vault_a), b58(&state.vault_b))).await;
        let (seen, now) = (flow_memory(), feed_kit::now_s() as i64);
        let started = std::time::Instant::now();
        let refused = net_buy_qty(&rpc, &[1; 32], &state, &state.mint_a, now, &seen).await.unwrap_err();
        assert!(rate_limited(&refused), "{refused:#}");
        // Three fetches, each half a second after the call before it.
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(started.elapsed() >= 3 * FLOW_PACE, "{:?}", started.elapsed());
        // The two that were read are remembered: the next attempt asks only
        // for the one that was refused, and nothing at all after that.
        limit.store(false, Ordering::SeqCst);
        assert_eq!(net_buy_qty(&rpc, &[1; 32], &state, &state.mint_a, now, &seen).await.unwrap(), 500);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        assert_eq!(net_buy_qty(&rpc, &[1; 32], &state, &state.mint_a, now, &seen).await.unwrap(), 500);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        // The transaction older than the window was never asked for.
        assert_eq!(seen.get(&"old".to_string()), None);
        assert_eq!(seen.get(&"sell".to_string()), Some(-100));
    }

    #[test]
    fn a_missing_later_tick_array_repeats_the_last_and_a_missing_first_is_refused() {
        let arrays = [[1; 32], [2; 32], [3; 32]];
        assert_eq!(
            usable_tick_arrays(arrays, [true, true, true]).unwrap(),
            arrays
        );
        assert_eq!(
            usable_tick_arrays(arrays, [true, true, false]).unwrap(),
            [[1; 32], [2; 32], [2; 32]]
        );
        assert_eq!(
            usable_tick_arrays(arrays, [true, false, true]).unwrap(),
            [[1; 32], [1; 32], [3; 32]]
        );
        assert_eq!(
            usable_tick_arrays(arrays, [true, false, false]).unwrap(),
            [[1; 32]; 3]
        );
        assert!(usable_tick_arrays(arrays, [false, true, true]).is_err());
    }

    fn transaction(keys: Value, loaded: Value, pre: &[(u64, &str)], post: &[(u64, &str)]) -> Value {
        let balances = |entries: &[(u64, &str)]| -> Vec<Value> {
            entries
                .iter()
                .map(|(index, amount)| json!({"accountIndex": index, "uiTokenAmount": {"amount": amount}}))
                .collect()
        };
        json!({
            "transaction": {"message": {"accountKeys": keys}},
            "meta": {"err": null, "loadedAddresses": loaded, "preTokenBalances": balances(pre), "postTokenBalances": balances(post)},
        })
    }

    #[test]
    fn flow_is_read_from_what_a_transaction_did_to_the_pool_vaults() {
        let keys = json!(["payer", "VT", "VU", "other"]);
        let none = json!({"writable": [], "readonly": []});
        // A buy: 300 tokens leave the pool, 3 USDC arrive.
        let buy = transaction(
            keys.clone(),
            none.clone(),
            &[(1, "1000"), (2, "50")],
            &[(1, "700"), (2, "53")],
        );
        assert_eq!(flow(&buy, "VT", "VU"), 300);
        // A sell: the reverse.
        let sell = transaction(
            keys.clone(),
            none.clone(),
            &[(1, "700"), (2, "53")],
            &[(1, "1100"), (2, "49")],
        );
        assert_eq!(flow(&sell, "VT", "VU"), -400);
        // Liquidity added or removed moves both the same way: nothing.
        let add = transaction(
            keys.clone(),
            none.clone(),
            &[(1, "700"), (2, "53")],
            &[(1, "900"), (2, "60")],
        );
        assert_eq!(flow(&add, "VT", "VU"), 0);
        let remove = transaction(
            keys.clone(),
            none.clone(),
            &[(1, "700"), (2, "53")],
            &[(1, "600"), (2, "40")],
        );
        assert_eq!(flow(&remove, "VT", "VU"), 0);
        // One side untouched, or the vaults not in the transaction: nothing.
        let fees = transaction(
            keys.clone(),
            none.clone(),
            &[(1, "700"), (2, "53")],
            &[(1, "690"), (2, "53")],
        );
        assert_eq!(flow(&fees, "VT", "VU"), 0);
        assert_eq!(flow(&buy, "VT", "elsewhere"), 0);
        assert_eq!(flow(&json!({}), "VT", "VU"), 0);
        // Vaults reached through an address lookup table follow the static keys.
        let looked_up = transaction(
            json!(["payer", "other"]),
            json!({"writable": ["VT", "VU"], "readonly": ["program"]}),
            &[(2, "1000"), (3, "50")],
            &[(2, "700"), (3, "53")],
        );
        assert_eq!(flow(&looked_up, "VT", "VU"), 300);
        // `jsonParsed` lists every key as an object, looked-up ones included.
        let parsed = transaction(
            json!([{"pubkey": "payer"}, {"pubkey": "VT"}, {"pubkey": "VU"}]),
            json!({"writable": ["ignored"], "readonly": []}),
            &[(1, "1000"), (2, "50")],
            &[(1, "700"), (2, "53")],
        );
        assert_eq!(flow(&parsed, "VT", "VU"), 300);
    }

    #[test]
    fn only_recent_successful_signatures_are_read() {
        let now = 1_000_000;
        let mut listed = vec![
            json!({"signature": "ok", "err": null, "blockTime": now - 10}),
            json!({"signature": "failed", "err": {"InstructionError": [0, "Custom"]}, "blockTime": now - 10}),
            json!({"signature": "edge", "err": null, "blockTime": now - FLOW_WINDOW_S + 1}),
            json!({"signature": "old", "err": null, "blockTime": now - FLOW_WINDOW_S}),
            json!({"signature": "untimed", "err": null, "blockTime": null}),
            json!({"signature": "ahead", "err": null, "blockTime": now + 1}),
        ];
        assert_eq!(recent_signatures(&json!(listed), now), ["ok", "edge"]);
        listed.extend(
            (0..40)
                .map(|n| json!({"signature": format!("s{n}"), "err": null, "blockTime": now - 1})),
        );
        assert_eq!(
            recent_signatures(&json!(listed), now).len(),
            FLOW_TRANSACTIONS
        );
        assert!(recent_signatures(&Value::Null, now).is_empty());
    }

    #[test]
    fn markets_are_parsed_and_checked_against_the_pool() {
        let (fixture, (pool, data)) = (recorded(), captured());
        let (mint, usdc) = (
            fixture["measure"]["mint"].as_str().unwrap(),
            key(&fixture["measure"]["usdc_mint"]),
        );
        let text = json!([{"mint": mint, "symbol": "devSAMO", "name": "Orca devnet SAMO", "pool": b58(&pool)}]).to_string();
        let markets = parse_markets(&text).unwrap();
        assert_eq!(markets.len(), 1);
        assert_eq!(
            (markets[0].mint, markets[0].pool),
            (pubkey(mint).unwrap(), pool)
        );
        assert_eq!(
            market_of(&markets, &markets[0].mint).unwrap().symbol,
            "devSAMO"
        );
        assert!(market_of(&markets, &[9; 32]).is_err());
        assert_eq!(
            serde_json::to_value(&markets[0]).unwrap()["pool"],
            b58(&pool)
        );

        // The start-up check: the Whirlpool program, a pool it owns, the right mints.
        assert!(check_swap_program(&WHIRLPOOL_PROGRAM).is_ok());
        assert!(check_swap_program(&[9; 32]).is_err());
        let measured = check_market(&markets[0], &WHIRLPOOL_PROGRAM, &data, &usdc).unwrap();
        assert_eq!(
            measured.mid_px,
            number::<u64>(&fixture["measure"]["mid_px"])
        );
        assert!(check_market(&markets[0], &TOKEN_PROGRAM, &data, &usdc).is_err());
        assert!(check_market(&markets[0], &WHIRLPOOL_PROGRAM, &data[..600], &usdc).is_err());
        assert!(check_market(&markets[0], &WHIRLPOOL_PROGRAM, &data, &[9; 32]).is_err());
        let wrong = Market {
            mint: [9; 32],
            ..markets[0].clone()
        };
        assert!(check_market(&wrong, &WHIRLPOOL_PROGRAM, &data, &usdc).is_err());

        // Malformed configuration is refused, never guessed at.
        for bad in [
            "",
            "{}",
            "[]",
            r#"[{"mint": "x", "symbol": "S", "name": "N", "pool": "y"}]"#,
            &json!([{"mint": mint, "symbol": "", "name": "N", "pool": b58(&pool)}]).to_string(),
            &json!([{"mint": mint, "symbol": "S", "pool": b58(&pool)}]).to_string(),
            &json!([
                {"mint": mint, "symbol": "S", "name": "N", "pool": b58(&pool)},
                {"mint": mint, "symbol": "T", "name": "M", "pool": b58(&pool)},
            ])
            .to_string(),
        ] {
            assert!(parse_markets(bad).is_err(), "{bad}");
        }
    }
}
