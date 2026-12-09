#![cfg(feature = "runtime-tests")]
//! Seeded random walk over the whole life of a mandate: listings, auctions
//! (direct and commit-and-reveal), bids, reveals, clearing, settlement,
//! refunds, withdrawals, slices through an honest and a dishonest swap
//! venue, a cancel, and calls by people who have no business making them.
//!
//! Every instruction is sent whether or not it should work. The test keeps
//! its own account of what the rules allow and requires the program to agree
//! in both directions: it accepts exactly what the test says it should.
//!
//! After every step:
//!
//! * tokens: `vault + block out + sold == qty_total`, and what the buyers
//!   and the pool hold is exactly what was sold;
//! * USDC: the vault holds exactly the mandate's proceeds, every escrow
//!   holds exactly the locks of its book, and each buyer's wallet plus its
//!   locks plus what it paid for tokens is what it started with;
//! * the price floor: proceeds never fall below `sold * min_px`;
//! * nobody else gained anything.
//!
//! At the end everything is wound up and the owner holds every unsold
//! token and every dollar of proceeds.

mod common;
use common::*;
use std::collections::HashMap;

const STEPS: usize = 500;
const BIDDERS: usize = 10;
const START_USDC: u64 = 5_000 * USD;
const POOL_USDC: u64 = 1_000_000 * USD;
const REVEAL: u32 = 90;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in `0..n`; 0 for `n == 0`.
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next() % n
        }
    }
}

/// The test's own price arithmetic, written apart from the program's.
fn price(qty: u64, px: u64) -> Option<u64> {
    let scaled = u128::from(qty) * u128::from(px) + u128::from(PX_SCALE - 1);
    u64::try_from(scaled / u128::from(PX_SCALE)).ok()
}

fn at_or_above(qty: u64, usdc: u64, px: u64) -> bool {
    u128::from(usdc) * u128::from(PX_SCALE) >= u128::from(qty) * u128::from(px)
}

struct Opening {
    px: u64,
    qty: u64,
    salt: [u8; 32],
}

#[derive(Default, Debug)]
struct Counts {
    listed: usize,
    opened: usize,
    bids: usize,
    reveals: usize,
    sold: usize,
    unsold: usize,
    refunds: usize,
    withdrawn: usize,
    books_closed: usize,
    slices: usize,
    refused: usize,
    hostile: usize,
}

struct Walk {
    world: World,
    rng: Rng,
    owner: Keypair,
    stranger: Keypair,
    m: Address,
    terms: Terms,
    mode: u8,
    quote: Quote,
    bidders: Vec<Keypair>,
    bought: Vec<u64>,
    paid: Vec<u64>,
    sliced_qty: u64,
    sliced_usdc: u64,
    openings: HashMap<(Address, usize), Opening>,
    listings: Vec<Address>,
    may_cancel: bool,
    counts: Counts,
    step: usize,
}

impl Walk {
    fn new(seed: u64, mode: u8) -> Self {
        let mut rng = Rng(seed);
        let mut world = World::new();
        let reveal = if mode == bid_mode::COMMIT_REVEAL { REVEAL } else { 0 };
        world.init(LOCAL, mode, reveal).unwrap();
        world.init_ref().unwrap();
        // Odd numbers on purpose, so rounding has something to do.
        let terms = Terms {
            qty_total: 10_000 * TOKEN + rng.below(TOKEN),
            min_px: 800_000 + rng.below(1_000),
            max_slice_qty: 200 * TOKEN + rng.below(TOKEN),
            min_gap: 30,
            lifetime: (1 + rng.below(8) as i64) * HOUR,
        };
        let (owner, m) = world.owner_with_mandate(11, terms);
        world.fund_pool(POOL_USDC);
        let bidders: Vec<Keypair> = (0..BIDDERS as u8)
            .map(|i| world.wallet(20 + i, 0, START_USDC))
            .collect();
        let stranger = world.wallet(60, 0, 0);
        Self {
            world,
            owner,
            stranger,
            m,
            terms,
            mode,
            quote: Quote::new(),
            bought: vec![0; BIDDERS],
            paid: vec![0; BIDDERS],
            bidders,
            sliced_qty: 0,
            sliced_usdc: 0,
            openings: HashMap::new(),
            listings: vec![],
            may_cancel: seed.is_multiple_of(3),
            counts: Counts::default(),
            step: 0,
            rng,
        }
    }

    fn mandate(&self) -> Mandate {
        self.world.mandate_state(&self.m)
    }

    fn book_exists(&self, l: &Address) -> bool {
        self.world.env.exists(&book(l))
    }

    fn any_listing(&mut self) -> Option<Address> {
        if self.listings.is_empty() {
            return None;
        }
        // The latest most of the time, an older one now and then.
        let index = if self.rng.below(4) == 0 {
            self.rng.below(self.listings.len() as u64) as usize
        } else {
            self.listings.len() - 1
        };
        Some(self.listings[index])
    }

    fn latest(&self) -> Option<Address> {
        self.listings.last().copied()
    }

    /// Checks the program's answer against the test's own expectation.
    #[track_caller]
    fn agree(&mut self, what: &str, result: &Sent, expected: bool) {
        assert_eq!(
            result.is_ok(),
            expected,
            "step {} ({what}): expected {} and got {result:?}",
            self.step,
            if expected { "success" } else { "a refusal" },
        );
        if !expected {
            self.counts.refused += 1;
        }
    }

    fn op_list(&mut self) {
        let m = self.mandate();
        let now = self.world.now();
        let remaining = m.remaining();
        let block = match self.rng.below(10) {
            0 => 0,
            1 => remaining + 1 + self.rng.below(TOKEN),
            2 => remaining,
            _ => 1 + self.rng.below(remaining / 4 + 1),
        };
        let deadline = now + 30 + self.rng.below(270) as i64;
        let reveal = if self.mode == bid_mode::COMMIT_REVEAL { i64::from(REVEAL) } else { 0 };
        let expected = matches!(m.status, mandate_status::OPEN | mandate_status::WORKING)
            && now < m.expiry
            && block > 0
            && block <= remaining
            && deadline + reveal < m.expiry
            && deadline + reveal - now <= MAX_AUCTION_SECONDS;
        let agent = self.world.agent.insecure_clone();
        let result = self.world.list_as(&agent, &self.m, block, deadline);
        self.agree("list_block", &result, expected);
        if expected {
            let l = listing(&self.m, m.listings);
            assert_eq!(self.world.env.token_balance(&block_t(&l)), block);
            self.listings.push(l);
            self.counts.listed += 1;
        }
    }

    /// Moves the quote a little and posts it; always inside the caps.
    fn post_quote(&mut self) {
        self.quote.mid_px = self.quote.mid_px * (995 + self.rng.below(11)) / 1_000;
        self.quote.r_usdc = 10_000 * USD * (70 + self.rng.below(60)) / 100;
        self.quote.fee_bps = [5, 25, 30, 100][self.rng.below(4) as usize];
        self.world.post(self.quote);
    }

    fn op_open(&mut self) {
        let Some(l) = self.latest() else { return };
        self.post_quote();
        let now = self.world.now();
        let state = self.world.listing_state(&l);
        let expected = self.book_exists(&l)
            && state.status == listing_status::OPEN
            && self.world.book_state(&l).reserve_px == 0
            && now < state.deadline;
        let agent = self.world.agent.insecure_clone();
        let result = self.world.open_as(&agent, &self.m, &l, 0);
        self.agree("open_auction", &result, expected);
        if expected {
            let q = self.quote;
            // The pool's price for the block, by the test's own arithmetic.
            let gross = u128::from(q.r_usdc) * u128::from(state.block_qty)
                / (u128::from(q.r_token) + u128::from(state.block_qty));
            let net = gross * u128::from(10_000 - q.fee_bps) / 10_000;
            let dump = (net * u128::from(PX_SCALE) / u128::from(state.block_qty)) as u64;
            assert_eq!(self.world.book_state(&l).reserve_px, dump.max(state.min_px));
            self.counts.opened += 1;
        }
    }

    fn op_bid(&mut self) {
        let Some(l) = self.latest() else { return };
        let i = self.rng.below(BIDDERS as u64) as usize;
        let bidder = self.bidders[i].insecure_clone();
        let key = bidder.pubkey();
        let state = self.world.listing_state(&l);
        let now = self.world.now();
        // From 0.7 to 1.6 times the minimum: some refused, some under the
        // reserve, some above it.
        let px = state.min_px * (70 + self.rng.below(90)) / 100;
        let qty = match self.rng.below(8) {
            0 => self.rng.below(state.min_bid_qty),
            _ => state.min_bid_qty + self.rng.below(state.block_qty * 3 / 2 + 1),
        };
        let wallet = self.world.usdc(&key);
        let open = self.book_exists(&l) && state.status == listing_status::OPEN && {
            let b = self.world.book_state(&l);
            b.reserve_px != 0
                && now < state.deadline
                && (b.count as usize) < MAX_BIDS
                && !b.entries.iter().any(|e| e.bidder == key.to_bytes())
        };
        let needed = price(qty, px);
        if self.mode == bid_mode::DIRECT {
            let expected = open
                && px >= state.min_px
                && qty >= state.min_bid_qty
                && needed.is_some_and(|needed| needed <= wallet);
            let result = self.world.bid(&bidder, &l, px, qty);
            self.agree("place_bid", &result, expected);
            if expected {
                assert_eq!(self.world.usdc(&key), wallet - needed.unwrap());
                self.counts.bids += 1;
            }
        } else {
            let mut salt = [0u8; 32];
            salt[..8].copy_from_slice(&self.rng.next().to_le_bytes());
            let needed = needed.unwrap_or(u64::MAX);
            // Sometimes too little to cover the bid, usually a bit more.
            let locked = match self.rng.below(5) {
                0 => needed / 2,
                _ => needed.saturating_add(self.rng.below(10 * USD)),
            };
            let floor = price(state.min_bid_qty, state.min_px).unwrap();
            let expected = open && locked >= floor && locked <= wallet;
            let hash = commitment(&l.to_bytes(), &key.to_bytes(), px, qty, &salt);
            let result = self.world.bid_sealed(&bidder, &l, hash, locked);
            self.agree("place_bid (sealed)", &result, expected);
            if expected {
                assert_eq!(self.world.usdc(&key), wallet - locked);
                self.openings.insert((l, i), Opening { px, qty, salt });
                self.counts.bids += 1;
            }
        }
    }

    fn op_reveal(&mut self) {
        let Some(l) = self.latest() else { return };
        // Usually a bidder who has something to open, sometimes anyone.
        let sealed: Vec<usize> = (0..BIDDERS)
            .filter(|i| self.openings.contains_key(&(l, *i)))
            .collect();
        let i = if sealed.is_empty() || self.rng.below(4) == 0 {
            self.rng.below(BIDDERS as u64) as usize
        } else {
            sealed[self.rng.below(sealed.len() as u64) as usize]
        };
        let key = self.bidders[i].pubkey();
        let state = self.world.listing_state(&l);
        let now = self.world.now();
        let opening = self.openings.get(&(l, i));
        let (px, qty, salt) = opening.map_or((PX, TOKEN, [0; 32]), |o| (o.px, o.qty, o.salt));
        let lie = self.rng.below(5) == 0;
        let shown = if lie { [0xEE; 32] } else { salt };
        let expected = self.mode == bid_mode::COMMIT_REVEAL
            && opening.is_some()
            && !lie
            && self.book_exists(&l)
            && state.status == listing_status::OPEN
            && now >= state.deadline
            && now < state.reveal_until
            && px >= state.min_px
            && qty >= state.min_bid_qty
            && self
                .world
                .book_state(&l)
                .entries
                .iter()
                .find(|e| e.bidder == key.to_bytes())
                .is_some_and(|e| e.px == 0 && price(qty, px).is_some_and(|c| c <= e.locked));
        let result = self.world.reveal(&l, &key, px, qty, shown);
        self.agree("reveal_bid", &result, expected);
        self.counts.reveals += usize::from(expected);
    }

    fn op_clear(&mut self) {
        let Some(l) = self.latest() else { return };
        let state = self.world.listing_state(&l);
        let m = self.mandate();
        let now = self.world.now();
        let ended = m.status == mandate_status::CANCELLED || now >= m.expiry;
        let expected = self.book_exists(&l)
            && state.status == listing_status::OPEN
            && (ended || now >= state.reveal_until);
        // The winner by the test's own reading of the book: the highest
        // price at or above the reserve, the earliest of equals.
        let winner = (expected && !ended)
            .then(|| {
                let b = self.world.book_state(&l);
                let mut best: Option<Entry> = None;
                for e in b.entries.iter().filter(|e| !e.is_empty() && e.px != 0) {
                    if e.px >= b.reserve_px && best.is_none_or(|w| e.px > w.px) {
                        best = Some(*e);
                    }
                }
                if let Some(w) = best {
                    assert!(
                        b.entries.iter().all(|e| e.px != w.px || e.at >= w.at),
                        "step {}: an equal bid was earlier",
                        self.step
                    );
                }
                best
            })
            .flatten();
        let result = self.world.clear(&self.m, &l);
        self.agree("clear", &result, expected);
        if !expected {
            return;
        }
        let after = self.world.listing_state(&l);
        match winner {
            Some(w) => {
                assert_eq!(after.status, listing_status::CLEARED);
                assert_eq!((after.winner, after.clear_px), (w.bidder, w.px));
                assert_eq!(after.clear_qty, w.qty.min(state.block_qty));
                assert!(w.px >= m.min_px, "step {}: cleared under the minimum", self.step);
            }
            None => {
                assert_eq!(after.status, listing_status::UNSOLD);
                assert_eq!((after.winner, after.clear_qty), ([0; 32], 0));
                self.counts.unsold += 1;
            }
        }
    }

    fn settle(&mut self, l: Address) {
        let state = self.world.listing_state(&l);
        let expected = matches!(state.status, listing_status::CLEARED | listing_status::UNSOLD);
        let winner = Address::new_from_array(state.winner);
        let before = (self.world.tokens(&winner), self.world.usdc(&winner));
        let lock = (state.status == listing_status::CLEARED).then(|| {
            let b = self.world.book_state(&l);
            b.entries.iter().find(|e| e.bidder == state.winner).unwrap().locked
        });
        let result = self.world.settle(&self.m, &l);
        self.agree("settle", &result, expected);
        let Some(lock) = lock else { return };
        let after = self.world.listing_state(&l);
        let paid = price(state.clear_qty, state.clear_px).unwrap();
        assert_eq!((after.status, after.proceeds), (listing_status::SETTLED, paid));
        assert_eq!(self.world.tokens(&winner), before.0 + state.clear_qty);
        assert_eq!(self.world.usdc(&winner), before.1 + lock - paid);
        let i = self
            .bidders
            .iter()
            .position(|b| b.pubkey() == winner)
            .unwrap();
        self.bought[i] += state.clear_qty;
        self.paid[i] += paid;
        self.counts.sold += 1;
    }

    fn op_settle(&mut self) {
        if let Some(l) = self.any_listing() {
            self.settle(l);
        }
    }

    fn refund(&mut self, l: Address, i: usize) {
        let key = self.bidders[i].pubkey();
        let owed = self
            .book_exists(&l)
            .then(|| {
                let b = self.world.book_state(&l);
                b.entries
                    .iter()
                    .find(|e| e.bidder == key.to_bytes())
                    .filter(|_| b.phase == 1 && b.winner != key.to_bytes())
                    .map(|e| e.locked)
            })
            .flatten();
        let before = self.world.usdc(&key);
        let result = self.world.refund(&l, &key);
        self.agree("claim_refund", &result, owed.is_some());
        if let Some(owed) = owed {
            assert_eq!(self.world.usdc(&key), before + owed);
            self.counts.refunds += 1;
        }
    }

    fn op_refund(&mut self) {
        if let Some(l) = self.any_listing() {
            let i = self.rng.below(BIDDERS as u64) as usize;
            self.refund(l, i);
        }
    }

    fn withdraw(&mut self, l: Address) {
        let state = self.world.listing_state(&l);
        let before = self.mandate();
        let expected = state.withdrawn != 0
            || matches!(state.status, listing_status::SETTLED | listing_status::UNSOLD);
        let result = self.world.withdraw(&self.m, &l);
        self.agree("withdraw_listing", &result, expected);
        if !expected {
            return;
        }
        let after = self.mandate();
        if state.withdrawn != 0 {
            assert_eq!(
                (after.qty_sold, after.proceeds, after.live),
                (before.qty_sold, before.proceeds, before.live),
                "step {}: a second withdrawal changed the mandate",
                self.step
            );
            return;
        }
        assert_eq!(after.qty_sold, before.qty_sold + state.clear_qty);
        assert_eq!(after.proceeds, before.proceeds + state.proceeds);
        assert_eq!(after.live, 0);
        self.counts.withdrawn += 1;
    }

    fn op_withdraw(&mut self) {
        if let Some(l) = self.any_listing() {
            self.withdraw(l);
        }
    }

    fn close_book(&mut self, l: Address) {
        let expected = self.book_exists(&l) && {
            let b = self.world.book_state(&l);
            b.phase == 1 && b.count == 0
        };
        let result = self.world.close_book(&self.m, &l);
        self.agree("close_book", &result, expected);
        if expected {
            assert!(!self.book_exists(&l) && !self.world.env.exists(&escrow(&l)));
            self.counts.books_closed += 1;
        }
    }

    fn op_close_book(&mut self) {
        if let Some(l) = self.any_listing() {
            self.close_book(l);
        }
    }

    fn op_slice(&mut self) {
        let m = self.mandate();
        let now = self.world.now();
        let qty = match self.rng.below(10) {
            0 => 0,
            1 => m.max_slice_qty + 1 + self.rng.below(TOKEN),
            _ => 1 + self.rng.below(m.max_slice_qty),
        };
        // From 0.9 to 1.3 times the minimum price, rounded down.
        let px = m.min_px * (90 + self.rng.below(40)) / 100;
        let out = (u128::from(qty) * u128::from(px) / u128::from(PX_SCALE)) as u64;
        let taken = match self.rng.below(10) {
            0 => qty.saturating_sub(1),
            1 => qty + 1,
            _ => qty,
        };
        // Now and then the venue misbehaves (see the mock swap program).
        let mode = match self.rng.below(12) {
            n @ 0..=3 => n as u8 + 1,
            _ => 0,
        };
        let expected = m.status == mandate_status::WORKING
            && now < m.expiry
            && qty > 0
            && qty <= m.max_slice_qty
            && qty <= m.remaining()
            && now - m.last_slice_at >= i64::from(m.min_gap)
            && taken == qty
            && mode == 0
            && at_or_above(qty, out, m.min_px);
        let agent = self.world.agent.insecure_clone();
        let result = self.world.slice_as(&agent, &self.m, qty, taken, out, mode);
        self.agree("slice_swap", &result, expected);
        if expected {
            self.sliced_qty += qty;
            self.sliced_usdc += out;
            self.counts.slices += 1;
        }
    }

    /// Somebody tries what they may not. All of it must be refused.
    fn op_hostile(&mut self) {
        let stranger = self.stranger.insecure_clone();
        let owner = self.owner.insecure_clone();
        let agent = self.world.agent.insecure_clone();
        let m = self.mandate();
        let now = self.world.now();
        let result = match self.rng.below(8) {
            0 => self.world.list_as(&stranger, &self.m, TOKEN, now + MINUTE),
            1 => self.world.list_as(&owner, &self.m, TOKEN, now + MINUTE),
            2 => self.world.slice_as(&stranger, &self.m, TOKEN, TOKEN, 10 * USD, 0),
            3 => self.world.cancel(&stranger, &self.m),
            4 => self.world.cancel(&agent, &self.m),
            // Before expiry only the owner closes.
            5 if now < m.expiry => {
                let who = if self.rng.below(2) == 0 { &stranger } else { &agent };
                self.world.close(who, &self.m)
            }
            // Somebody's refund into the stranger's account.
            6 if !self.listings.is_empty() => {
                let l = self.any_listing().unwrap();
                let i = self.rng.below(BIDDERS as u64) as usize;
                let mut ix = self.world.refund_ix(&l, &self.bidders[i].pubkey());
                ix.accounts[2] = w(self.world.env.ata(&stranger.pubkey(), &USDC));
                self.world.env.send(ix, &[&stranger])
            }
            // The winner's tokens and change into the stranger's accounts.
            7 if self.latest().is_some_and(|l| {
                self.world.listing_state(&l).status == listing_status::CLEARED
            }) =>
            {
                let l = self.latest().unwrap();
                let mut ix = self.world.settle_ix(&self.m, &l);
                ix.accounts[8] = w(self.world.env.ata(&stranger.pubkey(), &MINT));
                ix.accounts[9] = w(self.world.env.ata(&stranger.pubkey(), &USDC));
                self.world.env.send(ix, &[&stranger])
            }
            _ => return,
        };
        self.agree("a call by the wrong party", &result, false);
        self.counts.hostile += 1;
    }

    fn check(&self) {
        let step = self.step;
        let env = &self.world.env;
        let m = self.mandate();
        // Tokens.
        let vault_t = env.token_balance(&vault(&self.m, &MINT));
        let vault_usdc = env.token_balance(&vault(&self.m, &USDC));
        let (mut block, mut pending_qty, mut pending_usdc, mut in_proceeds) = (0, 0, 0, 0);
        if let Some(l) = self.latest() {
            let state = self.world.listing_state(&l);
            assert_eq!(m.live, u8::from(state.withdrawn == 0), "step {step}: live flag");
            if state.withdrawn == 0 {
                block = env.token_balance(&block_t(&l));
                in_proceeds = env.token_balance(&proceeds(&l));
                if state.status == listing_status::SETTLED {
                    pending_qty = state.clear_qty;
                    pending_usdc = state.proceeds;
                }
            }
        }
        assert_eq!(
            vault_t + block + m.qty_sold + pending_qty,
            self.terms.qty_total,
            "step {step}: vault + block out + sold == qty_total"
        );
        let held: u64 = self.bought.iter().sum::<u64>() + self.sliced_qty;
        assert_eq!(held, m.qty_sold + pending_qty, "step {step}: sold is what buyers hold");
        assert_eq!(self.world.tokens(&pool()), self.sliced_qty, "step {step}: the pool");
        assert!(m.qty_sold <= m.qty_total);
        // USDC.
        assert_eq!(vault_usdc, m.proceeds, "step {step}: the vault holds the proceeds");
        assert_eq!(in_proceeds, pending_usdc, "step {step}: the listing's proceeds");
        assert_eq!(
            m.proceeds + pending_usdc,
            self.paid.iter().sum::<u64>() + self.sliced_usdc,
            "step {step}: proceeds are what buyers paid"
        );
        assert_eq!(self.world.usdc(&pool()), POOL_USDC - self.sliced_usdc);
        assert!(
            at_or_above(m.qty_sold, m.proceeds, m.min_px),
            "step {step}: sold under the minimum price"
        );
        // Every escrow backs exactly the locks of its book.
        let mut locks = [0u64; BIDDERS];
        for l in &self.listings {
            if !self.book_exists(l) {
                assert!(!env.exists(&escrow(l)));
                continue;
            }
            let b = self.world.book_state(l);
            let live: Vec<&Entry> = b.entries.iter().filter(|e| !e.is_empty()).collect();
            assert_eq!(b.count as usize, live.len(), "step {step}: entry count");
            assert_eq!(
                env.token_balance(&escrow(l)),
                live.iter().map(|e| e.locked).sum::<u64>(),
                "step {step}: an escrow and its locks"
            );
            for e in live {
                let i = self
                    .bidders
                    .iter()
                    .position(|b| b.pubkey().to_bytes() == e.bidder)
                    .expect("an entry of an unknown bidder");
                locks[i] += e.locked;
            }
        }
        // Each buyer: wallet + locks + paid is what it started with.
        for (i, bidder) in self.bidders.iter().enumerate() {
            let key = bidder.pubkey();
            assert_eq!(
                self.world.usdc(&key) + locks[i] + self.paid[i],
                START_USDC,
                "step {step}: bidder {i} lost or gained USDC"
            );
            assert_eq!(self.world.tokens(&key), self.bought[i], "step {step}: bidder {i}");
        }
        // Nobody else holds anything.
        let s = self.stranger.pubkey();
        assert_eq!((self.world.tokens(&s), self.world.usdc(&s)), (0, 0), "step {step}");
    }

    fn wait(&mut self, at_most: u64) {
        let seconds = 1 + self.rng.below(at_most) as i64;
        self.world.advance(seconds);
    }

    /// The step that moves the mandate forward from where it is, so the
    /// walk gets through whole auctions instead of mostly being refused.
    fn op_forward(&mut self) {
        let now = self.world.now();
        let latest = self
            .latest()
            .map(|l| (l, self.world.listing_state(&l)))
            .filter(|(_, state)| state.withdrawn == 0);
        let Some((l, state)) = latest else {
            return match self.rng.below(5) {
                0 => self.op_refund(),
                1 => self.op_close_book(),
                2 | 3 => self.op_slice(),
                _ => self.op_list(),
            };
        };
        match state.status {
            listing_status::OPEN if now >= state.reveal_until => self.op_clear(),
            listing_status::OPEN if now >= state.deadline => match self.rng.below(3) {
                0 => self.wait(40),
                _ => self.op_reveal(),
            },
            listing_status::OPEN if self.world.book_state(&l).reserve_px == 0 => self.op_open(),
            listing_status::OPEN => match self.rng.below(4) {
                0 => self.wait(60),
                _ => self.op_bid(),
            },
            listing_status::CLEARED => self.settle(l),
            _ => match self.rng.below(3) {
                0 => self.op_refund(),
                _ => self.withdraw(l),
            },
        }
    }

    fn run(mut self) -> Counts {
        for step in 0..STEPS {
            self.step = step;
            // Half the steps follow the life of the mandate; the other half
            // are whatever comes up, most of which must be refused.
            match self.rng.below(200) {
                0..=7 => self.op_list(),
                8..=15 => self.op_open(),
                16..=35 => self.op_bid(),
                36..=40 => self.op_reveal(),
                41..=55 => self.wait(120),
                56..=63 => self.op_clear(),
                64..=70 => self.op_settle(),
                71..=78 => self.op_refund(),
                79..=85 => self.op_withdraw(),
                86..=89 => self.op_close_book(),
                90..=96 => self.op_slice(),
                97..=99 => self.op_hostile(),
                _ => self.op_forward(),
            }
            // In some histories the owner pulls out part of the way through.
            if self.may_cancel && step == STEPS * 2 / 3 {
                let owner = self.owner.insecure_clone();
                self.world.cancel(&owner, &self.m).expect("cancel_mandate");
            }
            self.check();
        }
        self.finish()
    }

    /// Winds everything up and checks the owner got all of it.
    fn finish(mut self) -> Counts {
        self.step = STEPS;
        for l in self.listings.clone() {
            if self.book_exists(&l) {
                let state = self.world.listing_state(&l);
                if state.status == listing_status::OPEN {
                    let at = self.world.now().max(state.reveal_until);
                    self.world.env.set_time(at);
                    self.world.clear(&self.m, &l).expect("clear");
                }
                if self.world.listing_state(&l).status == listing_status::CLEARED {
                    self.settle(l);
                }
                for i in 0..BIDDERS {
                    let key = self.bidders[i].pubkey().to_bytes();
                    if self.world.book_state(&l).entries.iter().any(|e| e.bidder == key) {
                        self.refund(l, i);
                    }
                }
            }
            if self.world.listing_state(&l).withdrawn == 0 {
                self.withdraw(l);
            }
            if self.book_exists(&l) {
                self.close_book(l);
            }
            self.check();
        }
        let m = self.mandate();
        assert_eq!(m.live, 0);
        let owner = self.owner.insecure_clone();
        self.world.close(&owner, &self.m).expect("close_mandate");

        let o = owner.pubkey();
        assert_eq!(self.world.tokens(&o), m.qty_total - m.qty_sold, "the unsold tokens");
        assert_eq!(self.world.usdc(&o), m.proceeds, "the proceeds");
        assert_eq!(self.bought.iter().sum::<u64>() + self.sliced_qty, m.qty_sold);
        assert_eq!(self.paid.iter().sum::<u64>() + self.sliced_usdc, m.proceeds);
        assert!(at_or_above(m.qty_sold, m.proceeds, m.min_px));
        for (i, bidder) in self.bidders.iter().enumerate() {
            let key = bidder.pubkey();
            assert_eq!(self.world.usdc(&key), START_USDC - self.paid[i], "bidder {i}");
            assert_eq!(self.world.tokens(&key), self.bought[i], "bidder {i}");
        }
        // Nothing is left in any account of the program.
        let env = &self.world.env;
        for mint in [MINT, USDC] {
            assert!(!env.exists(&vault(&self.m, &mint)));
        }
        for l in &self.listings {
            for account in [block_t(l), proceeds(l), escrow(l), book(l)] {
                assert!(!env.exists(&account), "an account of {l} is still open");
            }
        }
        self.counts
    }
}

#[test]
fn the_books_balance_across_random_histories() {
    let mut total = Counts::default();
    for (index, seed) in [1u64, 7, 42, 1234, 0xE0, 2026, 9, 77].into_iter().enumerate() {
        let mode = if index % 2 == 0 { bid_mode::DIRECT } else { bid_mode::COMMIT_REVEAL };
        let counts = Walk::new(seed, mode).run();
        println!("seed {seed} mode {mode}: {counts:?}");
        total.listed += counts.listed;
        total.opened += counts.opened;
        total.bids += counts.bids;
        total.reveals += counts.reveals;
        total.sold += counts.sold;
        total.unsold += counts.unsold;
        total.refunds += counts.refunds;
        total.withdrawn += counts.withdrawn;
        total.books_closed += counts.books_closed;
        total.slices += counts.slices;
        total.refused += counts.refused;
        total.hostile += counts.hostile;
    }
    println!("total: {total:?}");
    // The walk went where the money is.
    assert!(total.listed >= 40 && total.opened >= 40, "{total:?}");
    assert!(total.bids >= 150 && total.reveals >= 15, "{total:?}");
    assert!(total.sold >= 20 && total.unsold >= 10, "{total:?}");
    assert!(total.refunds >= 120 && total.slices >= 20, "{total:?}");
    assert!(total.withdrawn >= 40 && total.books_closed >= 40, "{total:?}");
    assert!(total.refused >= 1_000 && total.hostile >= 20, "{total:?}");
}
