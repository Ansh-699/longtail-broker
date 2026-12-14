#![cfg(feature = "runtime-tests")]
//! `slice_swap` through Orca's Whirlpool program: the built `broker.so`
//! calling the program Orca deployed on Solana devnet, on the state of its
//! devSAMO/devUSDC pool captured at one slot (`tests/fixtures/orca`, where
//! the README names the slot and how to refresh it).
//!
//! Nothing here is a stand-in: the swap program is the dumped ELF, the pool,
//! its vaults, its tick arrays and both mints are the captured bytes, and
//! the mandate's vaults are the ones `create_mandate` made. What is local is
//! the ledger (LiteSVM) and the seller's tokens, which are written into a
//! token account because Orca holds the mint authority.
//!
//! The instruction the first test sends is recorded in
//! `tests/fixtures/orca/slice.json`, which the agent's `orca` module must
//! reproduce byte for byte:
//!
//! ```sh
//! GENERATE_FIXTURES=1 cargo test -p broker --features runtime-tests --test runtime_orca
//! ```
//! rewrites it; without the variable the test fails when it is stale.

mod common;
use common::*;
use std::path::PathBuf;

const WHIRLPOOL: Address = Address::from_str_const("whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc");
/// Orca's devSAMO/devUSDC pool on devnet.
const POOL: Address = Address::from_str_const("EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4");
/// 9 decimals; the pool's mint A.
const DEV_SAMO: Address = Address::from_str_const("Jd4M8bfJG3sAkd82RsGWyEXoaBXQP7njFzBwEaCTuDa");
/// 6 decimals; the pool's mint B.
const DEV_USDC: Address = Address::from_str_const("BRjpCHtyQLNCo8gqRUr8jtdAj5AjPYQaoqbvcZiHok1k");

/// Anchor's `global:swap`.
const SWAP_DISC: [u8; 8] = [0xf8, 0xc6, 0x9e, 0x91, 0xe1, 0x75, 0x87, 0xc8];
const WHIRLPOOL_DISC: [u8; 8] = [63, 149, 209, 12, 225, 128, 99, 9];
const WHIRLPOOL_LEN: usize = 653;
const TICKS_PER_ARRAY: i32 = 88;
/// The lowest and highest square-root prices a swap may name as its limit.
const MIN_SQRT_PRICE: u128 = 4_295_048_016;
/// Whirlpool's `AmountOutBelowMinimum`.
const AMOUNT_OUT_BELOW_MINIMUM: u32 = 6036;
/// What the agent lets a quote slip, in bps.
const SLIPPAGE_BPS: u128 = 100;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/orca")
}

fn captured(address: &Address) -> Vec<u8> {
    let path = fixtures().join("accounts").join(format!("{address}.bin"));
    std::fs::read(&path).unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

/// An unsigned number after `"<key>": ` in `capture.json`.
fn noted(key: &str) -> u64 {
    let text = std::fs::read_to_string(fixtures().join("capture.json")).expect("capture.json");
    let after = text
        .split(&format!("\"{key}\": "))
        .nth(1)
        .expect("the key is in capture.json");
    after
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .expect("a number")
}

/// The fields of a Whirlpool account the swap and the agent use, at the
/// offsets the agent's `orca::decode` reads them from.
#[derive(Clone, Copy, Debug)]
struct Pool {
    tick_spacing: u16,
    /// Millionths.
    fee_rate: u16,
    liquidity: u128,
    sqrt_price: u128,
    tick: i32,
    mint_a: Address,
    vault_a: Address,
    mint_b: Address,
    vault_b: Address,
}

fn decode(data: &[u8]) -> Pool {
    assert_eq!(data.len(), WHIRLPOOL_LEN, "a Whirlpool account");
    assert_eq!(data[..8], WHIRLPOOL_DISC, "a Whirlpool account");
    let key = |at: usize| Address::new_from_array(data[at..at + 32].try_into().unwrap());
    let wide = |at: usize| u128::from_le_bytes(data[at..at + 16].try_into().unwrap());
    Pool {
        tick_spacing: u16::from_le_bytes(data[41..43].try_into().unwrap()),
        fee_rate: u16::from_le_bytes(data[45..47].try_into().unwrap()),
        liquidity: wide(49),
        sqrt_price: wide(65),
        tick: i32::from_le_bytes(data[81..85].try_into().unwrap()),
        mint_a: key(101),
        vault_a: key(133),
        mint_b: key(181),
        vault_b: key(213),
    }
}

impl Pool {
    /// The three tick arrays a sale of mint A walks: the one holding the
    /// current tick and the two below it.
    fn tick_arrays(&self) -> [Address; 3] {
        let span = i32::from(self.tick_spacing) * TICKS_PER_ARRAY;
        let start = self.tick.div_euclid(span) * span;
        core::array::from_fn(|index| {
            let start = (start - index as i32 * span).to_string();
            Address::find_program_address(
                &[b"tick_array", POOL.as_ref(), start.as_bytes()],
                &WHIRLPOOL,
            )
            .0
        })
    }

    /// The reserves of the constant-product pool this one behaves as at its
    /// current price: `L * 2^64 / sqrt(P)` of A and `L * sqrt(P) / 2^64` of B.
    fn virtual_reserves(&self) -> (u64, u64) {
        let a = (self.liquidity << 64) / self.sqrt_price;
        let b = (self.liquidity * self.sqrt_price) >> 64;
        (u64::try_from(a).unwrap(), u64::try_from(b).unwrap())
    }

    /// The pool's fee in bps, rounded up, as the reference board holds it.
    fn fee_bps(&self) -> u16 {
        self.fee_rate.div_ceil(100)
    }

    /// What Whirlpool pays in B for exactly `qty` of A while the price stays
    /// inside the current tick's liquidity: the fee comes off the input, the
    /// next square-root price is rounded up and the output down
    /// (`swap_math::compute_swap` in Orca's source).
    fn exact_out(&self, qty: u64) -> u64 {
        let net = u128::from(qty) * u128::from(1_000_000 - u32::from(self.fee_rate)) / 1_000_000;
        // ceil(L * S * 2^64 / (L * 2^64 + net * S)): the numerator is wider
        // than 128 bits, so the last 64 bits are divided out one at a time.
        let denominator = (self.liquidity << 64) + net * self.sqrt_price;
        let numerator = self.liquidity * self.sqrt_price;
        let (mut next, mut rest) = (numerator / denominator, numerator % denominator);
        for _ in 0..64 {
            (next, rest) = (next << 1, rest << 1);
            if rest >= denominator {
                (next, rest) = (next | 1, rest - denominator);
            }
        }
        if rest > 0 {
            next += 1;
        }
        u64::try_from((self.liquidity * (self.sqrt_price - next)) >> 64).unwrap()
    }
}

fn oracle() -> Address {
    Address::find_program_address(&[b"oracle", POOL.as_ref()], &WHIRLPOOL).0
}

/// A classic token account holding `amount`, written as the token program
/// would have left it.
fn token_account(mint: &Address, owner: &Address, amount: u64) -> Vec<u8> {
    let mut data = vec![0; 165];
    data[..32].copy_from_slice(mint.as_ref());
    data[32..64].copy_from_slice(owner.as_ref());
    data[64..72].copy_from_slice(&amount.to_le_bytes());
    data[108] = 1;
    data
}

struct Orca {
    world: World,
    pool: Pool,
}

/// devSAMO atoms in a whole token, and the seller's lot.
const SAMO: u64 = 1_000_000_000;
const LOT: u64 = 1_000 * SAMO;
const SLICE: u64 = 50 * SAMO;

impl Orca {
    /// Broker configured as the devnet instance will be (`usdc_mint`
    /// devUSDC, `swap_program` Whirlpool), the Whirlpool program and the
    /// captured accounts loaded, the clock at the capture's block time.
    fn new() -> Self {
        let mut world = World::new();
        (world.mint, world.usdc, world.swap) = (DEV_SAMO, DEV_USDC, WHIRLPOOL);
        let elf = fixtures().join("whirlpool.so");
        assert!(
            elf.exists(),
            "{} is absent. It is Orca's program, which the public copy of this repository does not redistribute: \
             fetch it with `python3 programs/broker/tests/fixtures/orca/capture.py fetch` (read-only RPC, no key)",
            elf.display()
        );
        world.env.add_program(WHIRLPOOL, elf);
        let pool = decode(&captured(&POOL));
        assert_eq!(
            (pool.mint_a, pool.mint_b),
            (DEV_SAMO, DEV_USDC),
            "devSAMO is mint A"
        );
        for address in [POOL].into_iter().chain(pool.tick_arrays()) {
            world.env.install(address, captured(&address), WHIRLPOOL);
        }
        for address in [pool.mint_a, pool.mint_b, pool.vault_a, pool.vault_b] {
            world
                .env
                .install(address, captured(&address), TOKEN_PROGRAM);
        }
        assert!(
            !world.env.exists(&oracle()),
            "the oracle does not exist on devnet"
        );
        // The pool refuses a clock behind its last reward update.
        world.env.set_time(noted("block_time") as i64);
        world.init(LOCAL, bid_mode::DIRECT, 0).expect("init_config");
        let state = world.env.get::<Config>(&config());
        assert_eq!(state.usdc_mint, DEV_USDC.to_bytes());
        assert_eq!(state.swap_program, WHIRLPOOL.to_bytes());
        Self { world, pool }
    }

    /// A seller holding the lot, with a mandate that has been through one
    /// unsold auction round and so may be sliced.
    fn mandate(&mut self, seed: u8, min_px: u64) -> (Keypair, Address) {
        let world = &mut self.world;
        let owner = world.env.funded(Keypair::new_from_array([seed; 32]));
        let wallet = world.env.ata(&owner.pubkey(), &DEV_SAMO);
        world.env.install(
            wallet,
            token_account(&DEV_SAMO, &owner.pubkey(), LOT),
            TOKEN_PROGRAM,
        );
        let terms = Terms {
            qty_total: LOT,
            min_px,
            max_slice_qty: SLICE,
            ..Terms::default()
        };
        world
            .create_mandate(&owner, 0, terms)
            .expect("create_mandate");
        let m = mandate(&owner.pubkey(), 0);
        world.idle_round(&m);
        assert_eq!(world.mandate_state(&m).status, mandate_status::WORKING);
        assert_eq!(
            world.mandate_state(&m).agent,
            world.agent.pubkey().to_bytes()
        );
        (owner, m)
    }

    /// The eleven accounts of Whirlpool's `swap`, with the mandate as the
    /// token authority and its vaults as the owner accounts.
    fn route(&self, m: &Address) -> Vec<AccountMeta> {
        let [first, second, third] = self.pool.tick_arrays();
        vec![
            r(TOKEN_PROGRAM),
            r(*m),
            w(POOL),
            w(vault(m, &DEV_SAMO)),
            w(self.pool.vault_a),
            w(vault(m, &DEV_USDC)),
            w(self.pool.vault_b),
            w(first),
            w(second),
            w(third),
            r(oracle()),
        ]
    }

    /// `swap` data: exactly `qty` of A in, at least `threshold` of B out.
    fn swap_data(qty: u64, threshold: u64) -> Vec<u8> {
        let mut data = SWAP_DISC.to_vec();
        data.extend_from_slice(&qty.to_le_bytes());
        data.extend_from_slice(&threshold.to_le_bytes());
        data.extend_from_slice(&MIN_SQRT_PRICE.to_le_bytes());
        data.extend_from_slice(&[1, 1]); // the amount is the input; A to B
        data
    }

    fn slice_ix(&self, signer: &Address, m: &Address, qty: u64, threshold: u64) -> Instruction {
        self.world.slice_ix(
            signer,
            m,
            qty,
            &WHIRLPOOL,
            self.route(m),
            &Self::swap_data(qty, threshold),
        )
    }

    fn slice(&mut self, m: &Address, qty: u64, threshold: u64) -> Sent {
        let agent = self.world.agent.insecure_clone();
        let ix = self.slice_ix(&agent.pubkey(), m, qty, threshold);
        self.world.env.send(ix, &[&agent])
    }

    /// The mandate's two vaults and the pool's two.
    fn balances(&self, m: &Address) -> [u64; 4] {
        [
            vault(m, &DEV_SAMO),
            vault(m, &DEV_USDC),
            self.pool.vault_a,
            self.pool.vault_b,
        ]
        .map(|account| self.world.env.token_balance(&account))
    }

    /// Everything a refused slice must leave as it was.
    fn snapshot(&self, m: &Address) -> Vec<Vec<u8>> {
        let mut accounts = vec![*m, POOL, vault(m, &DEV_SAMO), vault(m, &DEV_USDC)];
        accounts.extend([self.pool.vault_a, self.pool.vault_b]);
        accounts.extend(self.pool.tick_arrays());
        accounts
            .iter()
            .map(|account| self.world.env.data(account))
            .collect()
    }
}

/// What the agent asks the venue for at the least: the quote less its
/// slippage, and never less than the owner's minimum price.
fn threshold(quote: u64, qty: u64, min_px: u64) -> u64 {
    let slipped = u128::from(quote) * (10_000 - SLIPPAGE_BPS) / 10_000;
    let floor = (u128::from(qty) * u128::from(min_px)).div_ceil(u128::from(PX_SCALE));
    u64::try_from(slipped.max(floor)).unwrap()
}

/// 95% of the captured pool's mid price.
fn floor_px(pool: &Pool) -> u64 {
    let (r_token, r_usdc) = pool.virtual_reserves();
    let mid_px = u128::from(r_usdc) * u128::from(PX_SCALE) / u128::from(r_token);
    (mid_px * 95 / 100) as u64
}

#[test]
fn a_slice_is_sold_through_the_whirlpool_with_the_mandate_signing() {
    let mut orca = Orca::new();
    let pool = orca.pool;
    let min_px = floor_px(&pool);
    let (_owner, m) = orca.mandate(11, min_px);
    let (r_token, r_usdc) = pool.virtual_reserves();
    let quote = dump_out(SLICE, r_token, r_usdc, pool.fee_bps()).unwrap();
    let exact = pool.exact_out(SLICE);
    let least = threshold(quote, SLICE, min_px);
    let before = orca.balances(&m);
    assert_eq!(before[..2], [LOT, 0]);

    let ix = orca.slice_ix(&orca.world.agent.pubkey(), &m, SLICE, least);
    let agent = orca.world.agent.insecure_clone();
    let meta = orca
        .world
        .env
        .send(ix.clone(), &[&agent])
        .expect("slice_swap through Whirlpool");

    // The swap ran in the Whirlpool program, one call below Broker, and it
    // moved both legs with the token program below that.
    let logged = |line: String| meta.logs.iter().filter(|log| **log == line).count();
    assert_eq!(logged(format!("Program {WHIRLPOOL} invoke [2]")), 1);
    assert_eq!(logged("Program log: Instruction: Swap".into()), 1);
    assert_eq!(logged(format!("Program {WHIRLPOOL} success")), 1);
    assert_eq!(logged(format!("Program {TOKEN_PROGRAM} invoke [3]")), 2);

    let after = orca.balances(&m);
    let out = after[1] - before[1];
    // Exactly the slice left the mandate's vault and reached the pool's.
    assert_eq!(before[0] - after[0], SLICE);
    assert_eq!(after[2] - before[2], SLICE);
    // What the pool paid is what the mandate received, to the atom what
    // Whirlpool's own arithmetic gives for this state, and at or above the
    // owner's minimum.
    assert_eq!(before[3] - after[3], out);
    assert_eq!(out, exact, "Whirlpool's arithmetic on the captured state");
    assert!(u128::from(out) * u128::from(PX_SCALE) >= u128::from(SLICE) * u128::from(min_px));
    assert!(meets_min(SLICE, out, min_px));
    assert!(out >= least);
    // The constant-product estimate the agent quotes with is within two
    // atoms of it, and not above it by more than one.
    assert!(out.abs_diff(quote) <= 2, "estimate {quote}, paid {out}");
    // Nobody but the mandate can move or close its vaults.
    for mint in [DEV_SAMO, DEV_USDC] {
        let account = vault(&m, &mint);
        assert_eq!(orca.world.token_authority(&account), m);
        let data = orca.world.env.data(&account);
        assert_eq!(data[..32], *mint.as_ref());
        assert_eq!(data[72..76], [0; 4], "no delegate");
        assert_eq!(data[129..133], [0; 4], "no close authority");
    }
    let state = orca.world.mandate_state(&m);
    assert_eq!(
        (
            state.qty_sold,
            state.proceeds,
            state.slices,
            state.last_slice_at
        ),
        (SLICE, out, 1, orca.world.now())
    );
    // The pool moved: its price fell and nothing else of the mandate did.
    let moved = decode(&orca.world.env.data(&POOL));
    assert!(moved.sqrt_price < pool.sqrt_price);
    assert_eq!(
        moved.liquidity, pool.liquidity,
        "the slice stayed inside the current tick"
    );
    println!(
        "slice_swap through Whirlpool at slot {}: {SLICE} devSAMO atoms in, {out} devUSDC atoms out \
         (exact {exact}, constant-product estimate {quote}, threshold {least}, floor {} at min_px \
         {min_px}), {} compute units",
        noted("slot"),
        (u128::from(SLICE) * u128::from(min_px)).div_ceil(u128::from(PX_SCALE)),
        meta.compute_units_consumed,
    );

    // The gap is kept, and the next slice sells at the moved price.
    assert_err(orca.slice(&m, SLICE, 0), Error::SliceTooSoon);
    orca.world.advance(MINUTE);
    orca.slice(&m, SLICE, least).expect("a second slice");
    let second = orca.balances(&m)[1] - after[1];
    assert_eq!(second, moved.exact_out(SLICE));
    assert!(second <= out);

    record(&orca, &m, &ix, least, out, quote);
}

/// Whirlpool's own check on the `swap` threshold: one atom more than the
/// pool pays is refused inside the CPI and nothing moves.
#[test]
fn a_threshold_the_pool_cannot_meet_is_refused_by_the_whirlpool() {
    let mut orca = Orca::new();
    let (_owner, m) = orca.mandate(11, floor_px(&orca.pool));
    let exact = orca.pool.exact_out(SLICE);
    let before = orca.snapshot(&m);
    for threshold in [exact + 1, 2 * exact, u64::MAX] {
        assert_err(
            orca.slice(&m, SLICE, threshold),
            ProgramError::Custom(AMOUNT_OUT_BELOW_MINIMUM),
        );
        assert_eq!(orca.snapshot(&m), before, "a refused slice moved nothing");
    }
    assert_eq!(orca.balances(&m)[..2], [LOT, 0]);
    assert_eq!(orca.world.mandate_state(&m).slices, 0);
    // Exactly what the pool pays is accepted.
    orca.slice(&m, SLICE, exact)
        .expect("the achievable threshold");
    assert_eq!(orca.balances(&m)[..2], [LOT - SLICE, exact]);
}

/// Broker's own check, after the CPI: the swap succeeds in Whirlpool (no
/// threshold), pays under the owner's minimum, and the whole transaction is
/// undone.
#[test]
fn a_whirlpool_swap_under_the_minimum_price_is_refused_by_broker() {
    let mut orca = Orca::new();
    let exact = orca.pool.exact_out(SLICE);
    // The lowest price the pool's payment does not meet: one atom more
    // than it pays for the slice.
    let min_px = (u128::from(exact) * u128::from(PX_SCALE) / u128::from(SLICE)) as u64 + 1;
    assert!(!meets_min(SLICE, exact, min_px));
    let (_owner, m) = orca.mandate(12, min_px);
    let before = orca.snapshot(&m);
    assert_err(orca.slice(&m, SLICE, 0), Error::MinOutNotMet);
    assert_eq!(orca.snapshot(&m), before, "a refused slice moved nothing");
    assert_eq!(orca.balances(&m)[..2], [LOT, 0]);
    // A slice the route does not take exactly is refused too: Whirlpool is
    // told to swap one atom less than the slice declared.
    let (_owner, cheap) = orca.mandate(13, 1);
    let agent = orca.world.agent.insecure_clone();
    let data = Orca::swap_data(SLICE - 1, 0);
    let ix = orca.world.slice_ix(
        &agent.pubkey(),
        &cheap,
        SLICE,
        &WHIRLPOOL,
        orca.route(&cheap),
        &data,
    );
    assert_err(orca.world.env.send(ix, &[&agent]), Error::SliceMismatch);
    assert_eq!(orca.balances(&cheap)[..2], [LOT, 0]);
}

#[test]
fn only_the_mandate_agent_slices_through_the_whirlpool() {
    let mut orca = Orca::new();
    let min_px = floor_px(&orca.pool);
    let (owner, m) = orca.mandate(11, min_px);
    let before = orca.snapshot(&m);
    let mallory = orca.world.env.funded(Keypair::new());
    for stranger in [&owner, &mallory] {
        let ix = orca.slice_ix(&stranger.pubkey(), &m, SLICE, 0);
        assert_err(orca.world.env.send(ix, &[stranger]), Error::Unauthorized);
    }
    // The agent named but not signing.
    let mut unsigned = orca.slice_ix(&orca.world.agent.pubkey(), &m, SLICE, 0);
    unsigned.accounts[0] = r(orca.world.agent.pubkey());
    assert_err(
        orca.world.env.send(unsigned, &[&mallory]),
        Error::Unauthorized,
    );
    // The agent of another mandate cannot reach this one's vaults: the
    // route names them, and the mandate that signs is not their authority.
    let (_other, m2) = orca.mandate(12, min_px);
    let agent = orca.world.agent.insecure_clone();
    let data = Orca::swap_data(SLICE, 0);
    let ix = orca.world.slice_ix(
        &agent.pubkey(),
        &m2,
        SLICE,
        &WHIRLPOOL,
        orca.route(&m),
        &data,
    );
    assert!(orca.world.env.send(ix, &[&agent]).is_err());
    assert_eq!(orca.snapshot(&m), before, "a refused slice moved nothing");
    assert_eq!(orca.balances(&m)[..2], [LOT, 0]);
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Writes (`GENERATE_FIXTURES=1`) or checks `slice.json`: the pool as
/// decoded, what the agent measures from it, and the route and data of the
/// slice that was just sold, with what it paid.
fn record(orca: &Orca, m: &Address, ix: &Instruction, threshold: u64, out: u64, quote: u64) {
    let pool = &orca.pool;
    let (r_token, r_usdc) = pool.virtual_reserves();
    let mid_px = u128::from(r_usdc) * u128::from(PX_SCALE) / u128::from(r_token);
    // `[agent, config, mandate, vault_t, vault_usdc, swap_program]`, then
    // the route; `opcode, qty u64`, then the swap program's data.
    let route: Vec<String> = ix.accounts[6..]
        .iter()
        .map(|meta| {
            format!(
                "      {{\"pubkey\": \"{}\", \"writable\": {}, \"signer\": {}}}",
                meta.pubkey, meta.is_writable, meta.is_signer
            )
        })
        .collect();
    let arrays: Vec<String> = pool
        .tick_arrays()
        .iter()
        .map(|a| format!("\"{a}\""))
        .collect();
    let json = format!(
        r#"{{
  "note": "Written by programs/broker/tests/runtime_orca.rs from a slice_swap that succeeded in LiteSVM against the Whirlpool program and pool state captured from devnet. Do not edit: GENERATE_FIXTURES=1 rewrites it.",
  "slot": {slot},
  "block_time": {block_time},
  "whirlpool_program": "{WHIRLPOOL}",
  "pool": "{POOL}",
  "state": {{
    "tick_spacing": {spacing},
    "fee_rate": {fee_rate},
    "liquidity": "{liquidity}",
    "sqrt_price": "{sqrt_price}",
    "tick": {tick},
    "mint_a": "{mint_a}",
    "vault_a": "{vault_a}",
    "mint_b": "{mint_b}",
    "vault_b": "{vault_b}"
  }},
  "measure": {{
    "mint": "{DEV_SAMO}",
    "usdc_mint": "{DEV_USDC}",
    "r_token": "{r_token}",
    "r_usdc": "{r_usdc}",
    "mid_px": "{mid_px}",
    "fee_bps": {fee_bps}
  }},
  "slice": {{
    "mandate": "{m}",
    "vault_t": "{vault_t}",
    "vault_usdc": "{vault_usdc}",
    "qty": "{SLICE}",
    "min_px": "{min_px}",
    "slippage_bps": {SLIPPAGE_BPS},
    "threshold": "{threshold}",
    "a_to_b": true,
    "tick_arrays": [{arrays}],
    "oracle": "{oracle}",
    "route": [
{route}
    ],
    "data": "{data}",
    "out": "{out}",
    "constant_product_out": "{quote}"
  }}
}}
"#,
        slot = noted("slot"),
        block_time = noted("block_time"),
        spacing = pool.tick_spacing,
        fee_rate = pool.fee_rate,
        liquidity = pool.liquidity,
        sqrt_price = pool.sqrt_price,
        tick = pool.tick,
        mint_a = pool.mint_a,
        vault_a = pool.vault_a,
        mint_b = pool.mint_b,
        vault_b = pool.vault_b,
        fee_bps = pool.fee_bps(),
        min_px = orca.world.mandate_state(m).min_px,
        vault_t = vault(m, &DEV_SAMO),
        vault_usdc = vault(m, &DEV_USDC),
        arrays = arrays.join(", "),
        oracle = oracle(),
        route = route.join(",\n"),
        data = hex(&ix.data[9..]),
    );
    // The mandate and its vaults are addresses of this program: a build for
    // a real address (`BROKER_PROGRAM_ID`) derives others than the committed
    // file, which is written for the placeholder the tests are built with.
    if broker::DEPLOYABLE {
        println!("slice.json is not compared: this build's program address is not the placeholder");
        return;
    }
    let path = fixtures().join("slice.json");
    if std::env::var("GENERATE_FIXTURES").is_ok() {
        std::fs::write(&path, &json).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&path).expect("run with GENERATE_FIXTURES=1 first");
    assert!(
        committed == json,
        "tests/fixtures/orca/slice.json is stale: rerun with GENERATE_FIXTURES=1"
    );
}
