//! What a Whirlpool pays for a swap, to the atom: the program's own
//! arithmetic, walked over the initialized ticks of the tick arrays the swap
//! names.
//!
//! Inside the current tick's liquidity the constant-product estimate on the
//! virtual reserves ([`crate::orca::measure`]) is within atoms of this. It is
//! wrong as soon as a swap crosses a tick where liquidity changes: on the
//! captured devSAMO/devUSDC pool it overstates a sale that runs through tick
//! -116,928 (where 77% of the liquidity ends) by 3.1%. So a slice is quoted
//! here, not from the estimate, and a slice that would run past the tick
//! arrays it can name is refused.
//!
//! Ported from Orca's program at commit `044d0828` (9 Dec 2026):
//! `programs/whirlpool/src/math/tick_math.rs` (`sqrt_price_from_tick_index`),
//! `math/token_math.rs` (the amount deltas and next prices),
//! `math/swap_math.rs` (`compute_swap`) and `manager/swap_manager.rs` with
//! `state/tick_array.rs` (the walk). The static fee only: a pool with an
//! adaptive-fee oracle is not modelled, and neither devnet pool has one.
//!
//! **Verified against the program itself**: `tests/fixtures/orca/walk.json`
//! holds what the Whirlpool ELF dumped from devnet paid in LiteSVM for 16
//! swaps on the captured pool, in both directions, crossing up to 19
//! initialized ticks and two array borders, and the swap it refused. The
//! tests below reproduce every one of them.

use anyhow::{anyhow, bail, Result};
use feed_kit::solana::Pubkey;

use crate::orca::{PoolState, MAX_SQRT_PRICE, MIN_SQRT_PRICE, TICK_ARRAY_SIZE};

pub const MIN_TICK: i32 = -443_636;
pub const MAX_TICK: i32 = 443_636;
/// A fixed-size tick array account: its size and Anchor discriminator.
pub const TICK_ARRAY_LEN: usize = 9_988;
pub const TICK_ARRAY_DISC: [u8; 8] = [69, 97, 189, 190, 110, 7, 66, 187];
/// One tick in a tick array: `initialized`, `liquidity_net i128`, then
/// what the swap does not read.
const TICK_LEN: usize = 113;
const FEE_DENOMINATOR: u128 = 1_000_000;

/// 256 bits, for the products the program computes in `U256Muldiv`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct U256 {
    hi: u128,
    lo: u128,
}

impl U256 {
    const ZERO: Self = Self { hi: 0, lo: 0 };

    fn mul(a: u128, b: u128) -> Self {
        const LOW: u128 = u64::MAX as u128;
        let (a1, a0, b1, b0) = (a >> 64, a & LOW, b >> 64, b & LOW);
        let (mid, mid_carry) = (a0 * b1).overflowing_add(a1 * b0);
        let (lo, lo_carry) = (a0 * b0).overflowing_add(mid << 64);
        Self {
            hi: a1 * b1 + (mid >> 64) + (u128::from(mid_carry) << 64) + u128::from(lo_carry),
            lo,
        }
    }

    /// `self * 2^64`; `None` when it does not fit.
    fn shl64(self) -> Option<Self> {
        (self.hi >> 64 == 0).then_some(Self {
            hi: (self.hi << 64) | (self.lo >> 64),
            lo: self.lo << 64,
        })
    }

    fn shr(self, bits: u32) -> Self {
        debug_assert!(bits > 0 && bits < 128);
        Self {
            hi: self.hi >> bits,
            lo: (self.lo >> bits) | (self.hi << (128 - bits)),
        }
    }

    fn add(self, other: Self) -> Option<Self> {
        let (lo, carry) = self.lo.overflowing_add(other.lo);
        Some(Self {
            hi: self.hi.checked_add(other.hi)?.checked_add(u128::from(carry))?,
            lo,
        })
    }

    /// `self - other`, for `self >= other`.
    fn sub(self, other: Self) -> Self {
        let (lo, borrow) = self.lo.overflowing_sub(other.lo);
        Self {
            hi: self.hi - other.hi - u128::from(borrow),
            lo,
        }
    }

    /// The quotient and whether anything was left over. `None` for a zero
    /// divisor or one with its top bit set (no price product has it).
    fn div(self, divisor: Self) -> Option<(Self, bool)> {
        if divisor == Self::ZERO || divisor.hi >> 127 != 0 {
            return None;
        }
        let (mut quotient, mut rest) = (Self::ZERO, Self::ZERO);
        for bit in (0..256u32).rev() {
            let next = if bit >= 128 { self.hi >> (bit - 128) } else { self.lo >> bit } & 1;
            rest = Self {
                hi: (rest.hi << 1) | (rest.lo >> 127),
                lo: (rest.lo << 1) | next,
            };
            quotient = Self {
                hi: (quotient.hi << 1) | (quotient.lo >> 127),
                lo: quotient.lo << 1,
            };
            if rest >= divisor {
                rest = rest.sub(divisor);
                quotient.lo |= 1;
            }
        }
        Some((quotient, rest != Self::ZERO))
    }

    fn low(self) -> Option<u128> {
        (self.hi == 0).then_some(self.lo)
    }
}

/// `sqrt(1.0001^tick) * 2^64`, as the program computes it: one multiply
/// per set bit of the tick. Exact for ticks in `MIN_TICK..=MAX_TICK`.
pub fn sqrt_price_at_tick(tick: i32) -> u128 {
    const UP: [u128; 18] = [
        79236085330515764027303304731,
        79244008939048815603706035061,
        79259858533276714757314932305,
        79291567232598584799939703904,
        79355022692464371645785046466,
        79482085999252804386437311141,
        79736823300114093921829183326,
        80248749790819932309965073892,
        81282483887344747381513967011,
        83390072131320151908154831281,
        87770609709833776024991924138,
        97234110755111693312479820773,
        119332217159966728226237229890,
        179736315981702064433883588727,
        407748233172238350107850275304,
        2098478828474011932436660412517,
        55581415166113811149459800483533,
        38992368544603139932233054999993551,
    ];
    const DOWN: [u128; 18] = [
        18444899583751176498,
        18443055278223354162,
        18439367220385604838,
        18431993317065449817,
        18417254355718160513,
        18387811781193591352,
        18329067761203520168,
        18212142134806087854,
        17980523815641551639,
        17526086738831147013,
        16651378430235024244,
        15030750278693429944,
        12247334978882834399,
        8131365268884726200,
        3584323654723342297,
        696457651847595233,
        26294789957452057,
        37481735321082,
    ];
    let bits = tick.unsigned_abs();
    if tick >= 0 {
        let mut ratio: u128 = if bits & 1 != 0 { 79232123823359799118286999567 } else { 79228162514264337593543950336 };
        for (index, factor) in UP.iter().enumerate() {
            if bits & (2 << index) != 0 {
                // Under 2^160 for every tick up to MAX_TICK.
                ratio = U256::mul(ratio, *factor).shr(96).lo;
            }
        }
        ratio >> 32
    } else {
        let mut ratio: u128 = if bits & 1 != 0 { 18445821805675392311 } else { 18446744073709551616 };
        for (index, factor) in DOWN.iter().enumerate() {
            if bits & (2 << index) != 0 {
                ratio = (ratio * factor) >> 64;
            }
        }
        ratio
    }
}

fn ordered(a: u128, b: u128) -> (u128, u128) {
    (a.min(b), a.max(b))
}

/// Mint A atoms between two prices at `liquidity`; `None` over 64 bits.
fn delta_a(price_0: u128, price_1: u128, liquidity: u128, round_up: bool) -> Result<Option<u64>> {
    let (lower, upper) = ordered(price_0, price_1);
    let numerator = U256::mul(liquidity, upper - lower)
        .shl64()
        .ok_or_else(|| anyhow!("the pool's liquidity overflows the swap arithmetic"))?;
    let (quotient, rest) = numerator
        .div(U256::mul(upper, lower))
        .ok_or_else(|| anyhow!("a price in the swap is zero"))?;
    let amount = quotient.low().and_then(|q| q.checked_add(u128::from(round_up && rest)));
    Ok(amount.and_then(|a| u64::try_from(a).ok()))
}

/// Mint B atoms between two prices at `liquidity`; `None` over 64 bits.
fn delta_b(price_0: u128, price_1: u128, liquidity: u128, round_up: bool) -> Option<u64> {
    let (lower, upper) = ordered(price_0, price_1);
    let product = liquidity.checked_mul(upper - lower)?;
    let amount = (product >> 64) as u64;
    if round_up && product & u128::from(u64::MAX) != 0 {
        amount.checked_add(1)
    } else {
        Some(amount)
    }
}

/// The price after `amount` of the input token goes in at `liquidity`.
fn next_price(price: u128, liquidity: u128, amount: u64, a_to_b: bool) -> Result<u128> {
    let next = if a_to_b {
        if amount == 0 {
            return Ok(price);
        }
        let numerator = U256::mul(liquidity, price).shl64();
        let denominator = U256 {
            hi: liquidity >> 64,
            lo: liquidity << 64,
        }
        .add(U256::mul(price, u128::from(amount)));
        let (quotient, rest) = numerator
            .zip(denominator)
            .and_then(|(n, d)| n.div(d))
            .ok_or_else(|| anyhow!("the pool's liquidity overflows the swap arithmetic"))?;
        quotient.low().and_then(|q| q.checked_add(u128::from(rest)))
    } else {
        if liquidity == 0 {
            bail!("no liquidity to move the price with");
        }
        price.checked_add((u128::from(amount) << 64) / liquidity)
    };
    next.filter(|next| (MIN_SQRT_PRICE..=MAX_SQRT_PRICE).contains(next))
        .ok_or_else(|| anyhow!("the swap would leave the pool's price range"))
}

struct Step {
    amount_in: u64,
    amount_out: u64,
    fee: u64,
    next: u128,
}

/// `compute_swap` for an exact input: one stretch at one liquidity, up to
/// `target`.
fn step(remaining: u64, fee_rate: u16, liquidity: u128, price: u128, target: u128, a_to_b: bool) -> Result<Step> {
    let input = |from: u128, to: u128| -> Result<Option<u64>> {
        if a_to_b {
            delta_a(from, to, liquidity, true)
        } else {
            Ok(delta_b(from, to, liquidity, true))
        }
    };
    let to_target = input(price, target)?;
    let net = (u128::from(remaining) * (FEE_DENOMINATOR - u128::from(fee_rate)) / FEE_DENOMINATOR) as u64;
    let next = match to_target {
        Some(needed) if needed <= net => target,
        _ => next_price(price, liquidity, net, a_to_b)?,
    };
    let reached = next == target;
    let amount_out = if a_to_b { delta_b(price, next, liquidity, false) } else { delta_a(price, next, liquidity, false)? }
        .ok_or_else(|| anyhow!("the swap's output does not fit"))?;
    let amount_in = match to_target {
        Some(needed) if reached => needed,
        _ => input(price, next)?.ok_or_else(|| anyhow!("the swap's input does not fit"))?,
    };
    let fee = if reached {
        let rate = u128::from(fee_rate);
        u64::try_from((u128::from(amount_in) * rate).div_ceil(FEE_DENOMINATOR - rate))
            .map_err(|_| anyhow!("the swap's fee does not fit"))?
    } else {
        remaining.checked_sub(amount_in).ok_or_else(|| anyhow!("the swap takes more than it was given"))?
    };
    Ok(Step {
        amount_in,
        amount_out,
        fee,
        next,
    })
}

/// The initialized ticks of one tick array.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickArray {
    pub start: i32,
    /// `(tick, liquidity_net)`, lowest tick first.
    pub ticks: Vec<(i32, i128)>,
}

impl TickArray {
    /// A fixed tick array account of `pool` with `tick_spacing`. Anything
    /// else (another pool's, a dynamic tick array, a start off the grid) is
    /// refused.
    pub fn decode(data: &[u8], pool: &Pubkey, tick_spacing: u16) -> Result<Self> {
        if data.len() != TICK_ARRAY_LEN || data[..8] != TICK_ARRAY_DISC {
            bail!("not a fixed tick array account ({} bytes)", data.len());
        }
        if data[TICK_ARRAY_LEN - 32..] != *pool {
            bail!("the tick array belongs to another pool");
        }
        let spacing = i32::from(tick_spacing);
        let start = i32::from_le_bytes(data[8..12].try_into().expect("4 bytes"));
        if spacing == 0 || start.rem_euclid(spacing * TICK_ARRAY_SIZE) != 0 {
            bail!("the tick array starts at {start}, off the pool's grid");
        }
        let ticks = (0..TICK_ARRAY_SIZE)
            .filter_map(|slot| {
                let at = 12 + slot as usize * TICK_LEN;
                (data[at] != 0).then(|| {
                    let net = i128::from_le_bytes(data[at + 1..at + 17].try_into().expect("16 bytes"));
                    (start + slot * spacing, net)
                })
            })
            .collect();
        Ok(Self { start, ticks })
    }

    fn net(&self, tick: i32) -> Option<i128> {
        self.ticks.iter().find(|(at, _)| *at == tick).map(|(_, net)| *net)
    }

    /// `get_next_init_tick_index`: the next initialized tick from `tick`
    /// in the swap's direction. Selling A looks at the tick's own slot and
    /// below; selling B strictly above it.
    fn next_initialized(&self, tick: i32, spacing: i32, a_to_b: bool) -> Option<i32> {
        let slot = (tick - self.start).div_euclid(spacing);
        if a_to_b {
            let bound = self.start + slot.min(TICK_ARRAY_SIZE - 1) * spacing;
            self.ticks.iter().rev().map(|(at, _)| *at).find(|at| *at <= bound)
        } else {
            let bound = self.start + (slot + 1).max(0) * spacing;
            self.ticks.iter().map(|(at, _)| *at).find(|at| *at >= bound)
        }
    }
}

/// What a swap would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Walked {
    /// Atoms of the other token the pool pays.
    pub out: u64,
    /// Initialized ticks the swap crosses.
    pub crossed: u32,
    /// The pool's price and liquidity afterwards.
    pub sqrt_price: u128,
    pub liquidity: u128,
}

/// What the pool pays for exactly `amount` of the input token, by the
/// program's own arithmetic. `arrays` are the tick arrays the swap names,
/// in order from the one holding the current tick (see
/// [`crate::orca::tick_array_starts`]); a swap that needs more than they
/// cover, or more than the pool can take, is an error, as it is on chain
/// (`TickArraySequenceInvalidIndex`, or a partial fill the program under
/// `slice_swap` refuses).
pub fn swap_exact_in(state: &PoolState, arrays: &[TickArray], amount: u64, a_to_b: bool) -> Result<Walked> {
    if amount == 0 {
        bail!("nothing to swap");
    }
    let spacing = i32::from(state.tick_spacing);
    if spacing == 0 {
        bail!("the pool has no tick spacing");
    }
    let span = spacing * TICK_ARRAY_SIZE;
    let limit = if a_to_b { MIN_SQRT_PRICE } else { MAX_SQRT_PRICE };
    let (mut remaining, mut out, mut crossed) = (amount, 0u64, 0u32);
    let (mut price, mut liquidity, mut tick, mut index) = (state.sqrt_price, state.liquidity, state.tick, 0usize);
    let past = || anyhow!("the swap runs past the tick arrays it names");
    while remaining > 0 && price != limit {
        // The next initialized tick, through as many arrays as it takes; at
        // the end of the last array, its last tick.
        let mut search = tick;
        let (found, next_tick) = loop {
            let array = arrays.get(index).ok_or_else(past)?;
            if let Some(next) = array.next_initialized(search, spacing, a_to_b) {
                break (index, next);
            }
            if a_to_b && array.start <= MIN_TICK {
                break (index, MIN_TICK);
            }
            if !a_to_b && array.start + span > MAX_TICK {
                break (index, MAX_TICK);
            }
            if index + 1 == arrays.len() {
                break (index, if a_to_b { array.start } else { array.start + span - 1 });
            }
            search = if a_to_b { array.start - 1 } else { array.start + span - 1 };
            index += 1;
        };
        let tick_price = sqrt_price_at_tick(next_tick);
        let target = if a_to_b { tick_price.max(limit) } else { tick_price.min(limit) };
        let taken = step(remaining, state.fee_rate, liquidity, price, target, a_to_b)?;
        remaining = remaining
            .checked_sub(taken.amount_in)
            .and_then(|left| left.checked_sub(taken.fee))
            .ok_or_else(|| anyhow!("the swap takes more than it was given"))?;
        out = out.checked_add(taken.amount_out).ok_or_else(|| anyhow!("the swap's output does not fit"))?;
        if taken.next == tick_price {
            let array = &arrays[found];
            if let Some(net) = array.net(next_tick) {
                let change = if a_to_b { net.checked_neg() } else { Some(net) };
                liquidity = change
                    .and_then(|change| liquidity.checked_add_signed(change))
                    .ok_or_else(|| anyhow!("the pool's liquidity does not add up at tick {next_tick}"))?;
                crossed += 1;
            }
            let slot = (next_tick - array.start).div_euclid(spacing);
            index = if (a_to_b && slot == 0) || (!a_to_b && slot == TICK_ARRAY_SIZE - 1) { found + 1 } else { found };
            tick = if a_to_b { next_tick - 1 } else { next_tick };
        }
        price = taken.next;
    }
    if remaining > 0 {
        bail!("the pool cannot take the whole amount: {remaining} atoms would be left");
    }
    Ok(Walked {
        out,
        crossed,
        sqrt_price: price,
        liquidity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orca::{self, decode, tick_array, tick_array_starts};
    use broker::reference::dump_out;
    use feed_kit::solana::{b58, pubkey};
    use serde_json::Value;

    const CAPTURED: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../programs/broker/tests/fixtures/orca/accounts");
    const OWN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/orca");
    const POOL: &str = "EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4";

    fn pool() -> (Pubkey, PoolState) {
        let data = std::fs::read(format!("{CAPTURED}/{POOL}.bin")).expect("the captured pool");
        (pubkey(POOL).unwrap(), decode(&data).unwrap())
    }

    /// The three tick arrays a swap names, from the two fixture folders:
    /// the ones below the price were captured with the pool, the ones above
    /// it later, at a slot where the pool had not changed.
    fn arrays(a_to_b: bool) -> Vec<TickArray> {
        let (key, state) = pool();
        tick_array_starts(&state, a_to_b)
            .iter()
            .map(|start| {
                let name = b58(&tick_array(&key, *start));
                let data = std::fs::read(format!("{CAPTURED}/{name}.bin"))
                    .or_else(|_| std::fs::read(format!("{OWN}/{name}.bin")))
                    .expect("a captured tick array");
                TickArray::decode(&data, &key, state.tick_spacing).unwrap()
            })
            .collect()
    }

    /// What the Whirlpool program itself did, in LiteSVM.
    fn recorded() -> Value {
        serde_json::from_str(&std::fs::read_to_string(format!("{OWN}/walk.json")).unwrap()).unwrap()
    }

    fn number(value: &Value) -> u128 {
        value.as_str().expect("a number written as a string").parse().expect("a number")
    }

    #[test]
    fn wide_arithmetic_is_exact() {
        let max = u128::MAX;
        assert_eq!(U256::mul(max, max), U256 { hi: max - 1, lo: 1 });
        assert_eq!(U256::mul(1 << 64, 1 << 64), U256 { hi: 1, lo: 0 });
        assert_eq!(U256::mul(3, 5), U256 { hi: 0, lo: 15 });
        let product = U256::mul(0xdead_beef_0123_4567_89ab_cdef, max - 7);
        assert_eq!(product.div(U256 { hi: 0, lo: max - 7 }), Some((U256 { hi: 0, lo: 0xdead_beef_0123_4567_89ab_cdef }, false)));
        let (quotient, rest) = product.add(U256 { hi: 0, lo: 5 }).unwrap().div(U256 { hi: 0, lo: max - 7 }).unwrap();
        assert_eq!((quotient.lo, rest), (0xdead_beef_0123_4567_89ab_cdef, true));
        assert_eq!(U256 { hi: 7, lo: 9 }.div(U256::ZERO), None);
        assert_eq!(U256 { hi: 1, lo: 0 }.shl64(), Some(U256 { hi: 1 << 64, lo: 0 }));
        assert_eq!(U256 { hi: 1 << 64, lo: 0 }.shl64(), None);
        assert_eq!(U256 { hi: 1, lo: 0 }.shr(96), U256 { hi: 0, lo: 1 << 32 });
        assert_eq!(U256 { hi: max, lo: 0 }.add(U256 { hi: 0, lo: 1 }), Some(U256 { hi: max, lo: 1 }));
        assert_eq!(U256 { hi: max, lo: max }.add(U256 { hi: 0, lo: 1 }), None);
        assert_eq!(U256 { hi: 2, lo: 0 }.sub(U256 { hi: 0, lo: 1 }), U256 { hi: 1, lo: max });
    }

    #[test]
    fn tick_prices_are_the_program_own() {
        // The program's bounds and its own table of exact values
        // (`tick_math.rs`, `test_exact_bit_values`).
        assert_eq!(sqrt_price_at_tick(0), 1 << 64);
        assert_eq!(sqrt_price_at_tick(MIN_TICK), MIN_SQRT_PRICE);
        assert_eq!(sqrt_price_at_tick(MAX_TICK), MAX_SQRT_PRICE);
        for (tick, up, down) in [
            (1, 18447666387855959850u128, 18445821805675392311u128),
            (2, 18448588748116922571, 18444899583751176498),
            (64, 18505865242158250041, 18387811781193591352),
            (4096, 22639080592224303007, 15030750278693429944),
            (65536, 488590176327622479860, 696457651847595233),
            (262144, 9078618265828848800676189, 37481735321082),
        ] {
            assert_eq!((sqrt_price_at_tick(tick), sqrt_price_at_tick(-tick)), (up, down), "tick {tick}");
        }
        // The captured pool's price lies in its own tick.
        let (_, state) = pool();
        assert!(sqrt_price_at_tick(state.tick) <= state.sqrt_price);
        assert!(state.sqrt_price < sqrt_price_at_tick(state.tick + 1));
        // Prices rise with the tick, across the sign change too.
        for tick in [-70_000, -1, 0, 1, 70_000, MAX_TICK - 1] {
            assert!(sqrt_price_at_tick(tick) < sqrt_price_at_tick(tick + 1), "tick {tick}");
        }
    }

    #[test]
    fn a_tick_array_is_read_and_anything_else_refused() {
        let (key, state) = pool();
        let down = arrays(true);
        assert_eq!(down.iter().map(|a| a.start).collect::<Vec<_>>(), [-118_272, -123_904, -129_536]);
        assert_eq!(down[0].ticks.len(), 25);
        // The tick the price sits just above, and the one where most of the liquidity ends.
        assert_eq!(down[0].net(-115_136), Some(4_482_218_208));
        assert_eq!(down[0].net(-116_928), Some(357_017_160_794_783));
        assert_eq!(down[0].net(-115_137), None);
        assert_eq!(down[0].next_initialized(state.tick, 64, true), Some(-115_136));
        assert_eq!(down[0].next_initialized(state.tick, 64, false), Some(-115_072));
        // Selling A may stop on the tick's own slot; selling B never does.
        assert_eq!(down[0].next_initialized(-115_136, 64, true), Some(-115_136));
        assert_eq!(down[0].next_initialized(-115_136, 64, false), Some(-115_072));
        assert_eq!(down[0].next_initialized(-118_272, 64, true), None);
        assert_eq!(down[0].next_initialized(-113_088, 64, false), None);

        let name = b58(&tick_array(&key, -118_272));
        let data = std::fs::read(format!("{CAPTURED}/{name}.bin")).unwrap();
        assert!(TickArray::decode(&data, &[9; 32], 64).is_err(), "another pool's");
        assert!(TickArray::decode(&data[..9_987], &key, 64).is_err());
        assert!(TickArray::decode(&data, &key, 0).is_err());
        // Off the grid of a pool with another spacing.
        assert!(TickArray::decode(&data, &key, 100).is_err());
        let mut other = data.clone();
        other[0] ^= 1;
        assert!(TickArray::decode(&other, &key, 64).is_err(), "not a tick array");
    }

    /// Item by item what the real program paid: 50 devSAMO inside the
    /// current tick, then sales crossing 1, 2, 5 and 14 initialized ticks,
    /// and the other direction through 19 ticks and two array borders.
    #[test]
    fn the_walk_pays_what_the_whirlpool_program_paid() {
        let (_, state) = pool();
        let fixture = recorded();
        let mut crossing = 0;
        for (direction, a_to_b) in [("a_to_b", true), ("b_to_a", false)] {
            let arrays = arrays(a_to_b);
            for case in fixture[direction].as_array().unwrap() {
                let amount = number(&case["amount"]) as u64;
                let walked = swap_exact_in(&state, &arrays, amount, a_to_b);
                if case["out"].is_null() {
                    // The program refused it: `TickArraySequenceInvalidIndex`.
                    let refused = walked.unwrap_err().to_string();
                    assert!(refused.contains("past the tick arrays"), "{refused}");
                    continue;
                }
                let walked = walked.unwrap_or_else(|error| panic!("{direction} {amount}: {error:#}"));
                assert_eq!(u128::from(walked.out), number(&case["out"]), "{direction} {amount}");
                assert_eq!(walked.liquidity, number(&case["liquidity"]), "{direction} {amount}");
                // The tick the program left the pool at holds the price the walk ends on.
                let tick = case["tick"].as_i64().unwrap() as i32;
                assert!(sqrt_price_at_tick(tick) <= walked.sqrt_price && walked.sqrt_price < sqrt_price_at_tick(tick + 1));
                crossing += usize::from(walked.crossed > 0);
            }
        }
        assert!(crossing >= 10, "{crossing} recorded swaps cross a tick");
    }

    /// Why the quote is walked: the constant-product estimate is within a
    /// few millionths while the liquidity barely changes, and 3% too high
    /// once the sale runs through the tick where most of it ends.
    #[test]
    fn the_constant_product_estimate_is_wrong_across_a_tick_that_matters() {
        let (_, state) = pool();
        let measured = orca::measure(&state, &state.mint_a, &state.mint_b).unwrap().pool;
        let arrays = arrays(true);
        let estimate = |qty: u64| dump_out(qty, measured.r_token, measured.r_usdc, measured.fee_bps).unwrap();
        const SAMO: u64 = 1_000_000_000;
        // Inside the current tick: the same to the atom.
        let small = swap_exact_in(&state, &arrays, 50 * SAMO, true).unwrap();
        assert_eq!((small.out, small.crossed), (500_903, 0));
        assert_eq!(estimate(50 * SAMO), 500_903);
        // One initialized tick crossed, 0.001% of the liquidity ending there.
        let one = swap_exact_in(&state, &arrays, 290_000 * SAMO, true).unwrap();
        assert_eq!(one.crossed, 1);
        assert_eq!(one.liquidity, state.liquidity - 4_482_218_208);
        assert!(one.out.abs_diff(estimate(290_000 * SAMO)) * 100_000 < one.out);
        // Fourteen crossed, among them tick -116,928.
        let deep = swap_exact_in(&state, &arrays, 20_000_000 * SAMO, true).unwrap();
        assert_eq!(deep.crossed, 14);
        assert!(deep.liquidity * 4 < state.liquidity);
        let over = estimate(20_000_000 * SAMO) - deep.out;
        assert!(over * 100 > deep.out * 3, "the estimate is {over} atoms over {}", deep.out);
    }

    #[test]
    fn a_swap_the_arrays_cannot_cover_is_refused_and_so_is_nothing() {
        let (_, state) = pool();
        let down = arrays(true);
        assert!(swap_exact_in(&state, &down, 0, true).is_err());
        // With only the current array named, the sale that needed the second one stops there.
        let first = &down[..1];
        assert!(swap_exact_in(&state, first, 1_000_000_000_000_000, true).is_ok());
        let refused = swap_exact_in(&state, first, 20_000_000_000_000_000, true).unwrap_err();
        assert!(refused.to_string().contains("past the tick arrays"));
        assert!(swap_exact_in(&state, &[], 1, true).is_err());
        // The far side of the book: an empty pool pays nothing and takes nothing.
        let empty = PoolState { liquidity: 0, ..state };
        assert!(swap_exact_in(&empty, &[TickArray { start: -118_272, ticks: vec![] }], 1_000, true).is_err());
    }
}
