#![cfg(all(feature = "runtime-tests", not(feature = "per")))]
//! Fixtures for the TypeScript client (`clients/broker`): error codes,
//! opcodes, limits, layouts, PDAs, live account bytes with their decoded
//! values, the pure maths on fixed inputs, and one instruction of every
//! opcode taken from LiteSVM runs in which each of them succeeded.
//! `clients/broker/test` must reproduce all of it byte for byte.
//!
//! ```sh
//! GENERATE_FIXTURES=1 cargo test -p broker --features runtime-tests --test abi_fixtures
//! ```
//! rewrites `clients/broker/fixtures/broker.json`; without the variable the
//! test fails when the committed file is stale.

mod common;
use common::*;
use core::mem::offset_of;
use rollup_kit::{account::Layout, magicblock::fee_vault_address};

const BLOCK: u64 = 400 * TOKEN;
const REVEAL: u32 = 90;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A JSON string. 64-bit integers are written this way too: a JavaScript
/// number cannot hold them.
fn q(value: impl std::fmt::Display) -> String {
    format!("\"{value}\"")
}

fn key(bytes: &[u8; 32]) -> String {
    q(Address::new_from_array(*bytes))
}

fn obj(pairs: &[(&str, String)]) -> String {
    let pairs: Vec<String> = pairs.iter().map(|(k, v)| format!("\"{k}\": {v}")).collect();
    format!("{{{}}}", pairs.join(", "))
}

fn list(items: &[String]) -> String {
    format!("[{}]", items.join(", "))
}

fn block(items: &[String]) -> String {
    items
        .iter()
        .map(|item| format!("    {item}"))
        .collect::<Vec<_>>()
        .join(",\n")
}

fn optional(value: Option<u64>) -> String {
    value.map(q).unwrap_or("null".into())
}

macro_rules! fields {
    ($t:ty, [$($f:ident),*]) => {
        obj(&[$((stringify!($f), offset_of!($t, $f).to_string())),*])
    };
}

macro_rules! layout {
    ($t:ty, [$($f:ident),*]) => {
        obj(&[
            ("size", size_of::<$t>().to_string()),
            ("disc", q(std::str::from_utf8(&<$t as Layout>::DISC).unwrap())),
            ("fields", fields!($t, [$($f),*])),
        ])
    };
}

/// Every program error. The match has no wildcard, so a new variant does
/// not compile until it is added here and to the list below.
fn error_name(error: Error) -> &'static str {
    match error {
        Error::InvalidInstruction => "InvalidInstruction",
        Error::Unauthorized => "Unauthorized",
        Error::Paused => "Paused",
        Error::InvalidParameter => "InvalidParameter",
        Error::WrongStatus => "WrongStatus",
        Error::MandateExpired => "MandateExpired",
        Error::MandateCancelled => "MandateCancelled",
        Error::BlockTooLarge => "BlockTooLarge",
        Error::AuctionOpen => "AuctionOpen",
        Error::AuctionClosed => "AuctionClosed",
        Error::BelowMinimum => "BelowMinimum",
        Error::BookFull => "BookFull",
        Error::NotCleared => "NotCleared",
        Error::SliceTooLarge => "SliceTooLarge",
        Error::SliceTooSoon => "SliceTooSoon",
        Error::BadSwapProgram => "BadSwapProgram",
        Error::MinOutNotMet => "MinOutNotMet",
        Error::StaleRef => "StaleRef",
        Error::NothingToRefund => "NothingToRefund",
        Error::ListingLive => "ListingLive",
        Error::DuplicateBid => "DuplicateBid",
        Error::BadReveal => "BadReveal",
        Error::SliceMismatch => "SliceMismatch",
        Error::VaultTampered => "VaultTampered",
        Error::BookNotEmpty => "BookNotEmpty",
        Error::NotSealed => "NotSealed",
        Error::OverLock => "OverLock",
        Error::NeedsPrivateBuild => "NeedsPrivateBuild",
        Error::PrivateCustodyDisabled => "PrivateCustodyDisabled",
    }
}

const ERRORS: [Error; 29] = [
    Error::InvalidInstruction,
    Error::Unauthorized,
    Error::Paused,
    Error::InvalidParameter,
    Error::WrongStatus,
    Error::MandateExpired,
    Error::MandateCancelled,
    Error::BlockTooLarge,
    Error::AuctionOpen,
    Error::AuctionClosed,
    Error::BelowMinimum,
    Error::BookFull,
    Error::NotCleared,
    Error::SliceTooLarge,
    Error::SliceTooSoon,
    Error::BadSwapProgram,
    Error::MinOutNotMet,
    Error::StaleRef,
    Error::NothingToRefund,
    Error::ListingLive,
    Error::DuplicateBid,
    Error::BadReveal,
    Error::SliceMismatch,
    Error::VaultTampered,
    Error::BookNotEmpty,
    Error::NotSealed,
    Error::OverLock,
    Error::NeedsPrivateBuild,
    Error::PrivateCustodyDisabled,
];

const OPCODES: [(&str, u8); 18] = [
    ("INIT_CONFIG", INIT_CONFIG),
    ("SET_CONFIG", SET_CONFIG),
    ("CREATE_MANDATE", CREATE_MANDATE),
    ("CANCEL_MANDATE", CANCEL_MANDATE),
    ("CLOSE_MANDATE", CLOSE_MANDATE),
    ("LIST_BLOCK", LIST_BLOCK),
    ("DELEGATE_LISTING", DELEGATE_LISTING),
    ("INIT_REF", INIT_REF),
    ("POST_REF", POST_REF),
    ("OPEN_AUCTION", OPEN_AUCTION),
    ("PLACE_BID", PLACE_BID),
    ("CLEAR", CLEAR),
    ("SETTLE", SETTLE),
    ("CLAIM_REFUND", CLAIM_REFUND),
    ("WITHDRAW_LISTING", WITHDRAW_LISTING),
    ("SLICE_SWAP", SLICE_SWAP),
    ("CLOSE_BOOK", CLOSE_BOOK),
    ("REVEAL_BID", REVEAL_BID),
];

fn config_values(c: &Config) -> String {
    obj(&[
        ("pause", c.pause.to_string()),
        ("bidMode", c.bid_mode.to_string()),
        ("revealSecs", c.reveal_secs.to_string()),
        ("admin", key(&c.admin)),
        ("reporter", key(&c.reporter)),
        ("validator", key(&c.validator)),
        ("usdcMint", key(&c.usdc_mint)),
        ("swapProgram", key(&c.swap_program)),
    ])
}

fn mandate_values(m: &Mandate) -> String {
    obj(&[
        ("status", m.status.to_string()),
        ("live", m.live.to_string()),
        ("minGap", m.min_gap.to_string()),
        ("owner", key(&m.owner)),
        ("agent", key(&m.agent)),
        ("mint", key(&m.mint)),
        ("vaultT", key(&m.vault_t)),
        ("vaultUsdc", key(&m.vault_usdc)),
        ("id", q(m.id)),
        ("qtyTotal", q(m.qty_total)),
        ("qtySold", q(m.qty_sold)),
        ("proceeds", q(m.proceeds)),
        ("minPx", q(m.min_px)),
        ("maxSliceQty", q(m.max_slice_qty)),
        ("expiry", q(m.expiry)),
        ("lastSliceAt", q(m.last_slice_at)),
        ("listings", m.listings.to_string()),
        ("slices", m.slices.to_string()),
        ("createdAt", q(m.created_at)),
    ])
}

fn listing_values(l: &Listing) -> String {
    obj(&[
        ("status", l.status.to_string()),
        ("withdrawn", l.withdrawn.to_string()),
        ("mode", l.mode.to_string()),
        ("custody", l.custody.to_string()),
        ("delegated", l.delegated.to_string()),
        ("delivered", l.delivered.to_string()),
        ("mandate", key(&l.mandate)),
        ("winner", key(&l.winner)),
        ("blockT", key(&l.block_t)),
        ("proceedsAccount", key(&l.proceeds_account)),
        ("blockQty", q(l.block_qty)),
        ("minPx", q(l.min_px)),
        ("clearPx", q(l.clear_px)),
        ("clearQty", q(l.clear_qty)),
        ("proceeds", q(l.proceeds)),
        ("minBidQty", q(l.min_bid_qty)),
        ("deadline", q(l.deadline)),
        ("revealUntil", q(l.reveal_until)),
        ("n", l.n.to_string()),
        ("committedAt", q(l.committed_at)),
        ("bidLock", q(l.bid_lock)),
        ("custodyNonce", q(hex(&l.custody_nonce))),
    ])
}

fn book_values(b: &Book) -> String {
    let entries: Vec<String> = b
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.is_empty())
        .map(|(index, e)| {
            obj(&[
                ("index", index.to_string()),
                ("bidder", key(&e.bidder)),
                ("px", q(e.px)),
                ("qty", q(e.qty)),
                ("locked", q(e.locked)),
                ("at", q(e.at)),
                ("commitment", q(hex(&e.commitment))),
            ])
        })
        .collect();
    obj(&[
        ("count", b.count.to_string()),
        ("phase", b.phase.to_string()),
        ("delegated", b.delegated.to_string()),
        ("released", b.released.to_string()),
        ("sealed", b.sealed.to_string()),
        ("listing", key(&b.listing)),
        ("escrow", key(&b.escrow)),
        ("winner", key(&b.winner)),
        ("reservePx", q(b.reserve_px)),
        ("openedAt", q(b.opened_at)),
        ("releasedAt", q(b.released_at)),
        ("nonce", q(hex(&b.nonce))),
        ("custodyNonce", q(hex(&b.custody_nonce))),
        ("entries", list(&entries)),
    ])
}

fn ref_values(board: &RefBoard) -> String {
    let slots: Vec<String> = board
        .slots
        .iter()
        .enumerate()
        .filter(|(_, s)| s.mint != [0; 32])
        .map(|(index, s)| {
            obj(&[
                ("index", index.to_string()),
                ("mint", key(&s.mint)),
                ("midPx", q(s.slot.value)),
                ("confidence", q(s.slot.confidence)),
                ("publishTime", q(s.slot.publish_time)),
                ("sequence", q(s.slot.sequence)),
                ("rToken", q(s.r_token)),
                ("rUsdc", q(s.r_usdc)),
                ("feeBps", s.fee_bps.to_string()),
            ])
        })
        .collect();
    obj(&[("slots", list(&slots))])
}

fn sample(name: &str, bytes: &[u8], values: String) -> String {
    format!("\"{name}\": {{\"hex\": \"{}\", \"values\": {values}}}", hex(bytes))
}

/// Instructions that succeeded, with what the client's builder is given to
/// rebuild each.
#[derive(Default)]
struct Tape(Vec<String>);

impl Tape {
    /// Records the last instruction the world sent to the program.
    fn take(&mut self, world: &World, name: &str, args: &[(&str, String)]) {
        let ix = world.env.sent.last().expect("an instruction was sent");
        let accounts: Vec<String> = ix
            .accounts
            .iter()
            .map(|m| format!("[\"{}\", {}, {}]", m.pubkey, m.is_signer, m.is_writable))
            .collect();
        self.0.push(format!(
            "{{\"name\": \"{name}\", \"args\": {}, \"data\": \"{}\", \"accounts\": {}}}",
            obj(args),
            hex(&ix.data),
            list(&accounts)
        ));
    }
}

fn quote_args(quote: &Quote, publish_time: i64) -> Vec<(&'static str, String)> {
    vec![
        ("index", quote.index.to_string()),
        ("mint", q(quote.mint)),
        ("midPx", q(quote.mid_px)),
        ("confidence", q(quote.confidence)),
        ("rToken", q(quote.r_token)),
        ("rUsdc", q(quote.r_usdc)),
        ("feeBps", quote.fee_bps.to_string()),
        ("publishTime", q(publish_time)),
    ]
}

/// The maths the client mirrors, on inputs that cover the rounding and the
/// refusals.
fn vectors() -> String {
    let costs: Vec<String> = [
        (TOKEN, 2_500_000),
        (1, PX),
        (1_000, PX),
        (1_001, PX),
        (0, PX),
        (123_456_789_012, 987_654),
        (u64::MAX, PX_SCALE),
        (u64::MAX, PX_SCALE + 1),
    ]
    .iter()
    .map(|&(qty, px)| list(&[q(qty), q(px), optional(cost(qty, px))]))
    .collect();
    let dumps: Vec<String> = [
        (100 * TOKEN, 1_000 * TOKEN, 1_000 * USD, 30u16),
        (TOKEN, 1_000 * TOKEN, 1_000 * USD, 0),
        (BLOCK, 10_000 * TOKEN, 10_000 * USD, 30),
        (1, 1, u64::MAX, 0),
        (0, 1_000 * TOKEN, 1_000 * USD, 30),
        (1, 0, 1_000 * USD, 30),
        (u64::MAX, u64::MAX, u64::MAX, 25),
    ]
    .iter()
    .map(|&(qty, r_token, r_usdc, fee)| {
        list(&[
            q(qty),
            q(r_token),
            q(r_usdc),
            fee.to_string(),
            optional(dump_out(qty, r_token, r_usdc, fee)),
            optional(dump_px(qty, r_token, r_usdc, fee)),
        ])
    })
    .collect();
    let mins: Vec<String> = [
        (2 * TOKEN, 3 * USD, 1_500_000),
        (2 * TOKEN, 3 * USD - 1, 1_500_000),
        (1_001, 1, PX),
        (1_001, 2, PX),
        (u64::MAX, u64::MAX, u64::MAX),
        (0, 0, u64::MAX),
    ]
    .iter()
    .map(|&(qty, out, min_px)| list(&[q(qty), q(out), q(min_px), meets_min(qty, out, min_px).to_string()]))
    .collect();
    let min_bids: Vec<String> = [1_600u64, 1_615, 15, 1, u64::MAX]
        .iter()
        .map(|&block_qty| list(&[q(block_qty), q(min_bid_qty(block_qty))]))
        .collect();
    let (listing, bidder, salt) = ([1u8; 32], [2u8; 32], [3u8; 32]);
    let hash = commitment(&listing, &bidder, 1_000, 50, &salt);
    let commit = obj(&[
        ("listing", key(&listing)),
        ("bidder", key(&bidder)),
        ("px", q(1_000)),
        ("qty", q(50)),
        ("salt", q(hex(&salt))),
        ("hash", q(hex(&hash))),
    ]);
    block(&[
        format!("\"cost\": {}", list(&costs)),
        format!("\"dump\": {}", list(&dumps)),
        format!("\"meetsMin\": {}", list(&mins)),
        format!("\"minBidQty\": {}", list(&min_bids)),
        format!("\"commitment\": {commit}"),
    ])
}

fn build() -> String {
    let mut tape = Tape::default();

    // Rollup mode, direct bids: one block sale from listing to payout, then
    // a slice, with the tails every rollup-mode instruction carries.
    let mut world = World::new();
    world.env.load_mock_delegation_program();
    world.env.load_mock_magic_program();
    let admin = world.admin();
    let reporter = world.reporter.pubkey();
    let agent_key = world.agent.insecure_clone();
    let agent = agent_key.pubkey();
    let validator = Address::new_from_array(VALIDATOR);

    world.init(VALIDATOR, bid_mode::DIRECT, 0).unwrap();
    tape.take(
        &world,
        "initConfig",
        &[
            ("admin", q(admin)),
            ("validator", q(validator)),
            ("reporter", q(reporter)),
            ("usdcMint", q(USDC)),
            ("swapProgram", q(SWAP)),
            ("bidMode", bid_mode::DIRECT.to_string()),
            ("revealSecs", "0".into()),
        ],
    );
    let config_bytes = world.env.data(&config());
    let config_state = world.env.get::<Config>(&config());

    world.env.enter_rollup(&[payer_pda()]);
    world.init_ref().unwrap();
    tape.take(&world, "initRef", &[("reporter", q(reporter)), ("nonce", q(hex(&REF_NONCE)))]);
    world.post(Quote::new());
    let mut args = quote_args(&Quote::new(), world.now());
    args.insert(0, ("reporter", q(reporter)));
    args.push(("refNonce", q(hex(&REF_NONCE))));
    tape.take(&world, "postRef", &args);

    let terms = Terms::default();
    let expiry = world.now() + terms.lifetime;
    let (owner_key, m) = world.owner_with_mandate(11, terms);
    let owner = owner_key.pubkey();
    tape.take(
        &world,
        "createMandate",
        &[
            ("owner", q(owner)),
            ("id", q(0)),
            ("agent", q(agent)),
            ("mint", q(MINT)),
            ("usdcMint", q(USDC)),
            ("qtyTotal", q(terms.qty_total)),
            ("minPx", q(terms.min_px)),
            ("maxSliceQty", q(terms.max_slice_qty)),
            ("minGap", terms.min_gap.to_string()),
            ("expiry", q(expiry)),
        ],
    );

    let deadline = world.now() + 5 * MINUTE;
    let l = world.list(&m, BLOCK, 5);
    tape.take(
        &world,
        "listBlock",
        &[
            ("agent", q(agent)),
            ("mandate", q(m)),
            ("n", "0".into()),
            ("mint", q(MINT)),
            ("usdcMint", q(USDC)),
            ("blockQty", q(BLOCK)),
            ("deadline", q(deadline)),
            ("nonce", q(hex(&LIST_NONCE))),
        ],
    );
    world.delegate_as(&agent_key, &m, &l).unwrap();
    tape.take(
        &world,
        "delegateListing",
        &[
            ("agent", q(agent)),
            ("mandate", q(m)),
            ("listing", q(l)),
            ("rollup", "true".into()),
        ],
    );
    world.env.enter_rollup(&[l, book(&l)]);
    world.open(&m, &l);
    tape.take(
        &world,
        "openAuction",
        &[
            ("agent", q(agent)),
            ("mandate", q(m)),
            ("listing", q(l)),
            ("index", "0".into()),
            ("refNonce", q(hex(&REF_NONCE))),
        ],
    );
    let ref_bytes = world.env.data(&ref_board());
    let ref_state = world.env.get::<RefBoard>(&ref_board());

    let bob = world.wallet(21, 0, 1_000 * USD);
    let carol = world.wallet(22, 0, 1_000 * USD);
    world.bid(&bob, &l, 1_100_000, 300 * TOKEN).unwrap();
    world.advance(3);
    world.bid(&carol, &l, 1_200_000, BLOCK).unwrap();
    tape.take(
        &world,
        "placeBid",
        &[
            ("bidder", q(carol.pubkey())),
            ("listing", q(l)),
            ("usdcMint", q(USDC)),
            ("px", q(1_200_000)),
            ("qty", q(BLOCK)),
        ],
    );
    let book_bytes = world.env.data(&book(&l));
    let book_state = world.book_state(&l);
    let open_listing_bytes = world.env.data(&l);
    let open_listing_state = world.listing_state(&l);

    world.env.set_time(deadline);
    world.clear(&m, &l).unwrap();
    tape.take(&world, "clear", &[("mandate", q(m)), ("listing", q(l))]);
    world.settle(&m, &l).unwrap();
    tape.take(
        &world,
        "settle",
        &[
            ("mandate", q(m)),
            ("listing", q(l)),
            ("winner", q(carol.pubkey())),
            ("mint", q(MINT)),
            ("usdcMint", q(USDC)),
            ("validator", q(validator)),
        ],
    );
    let listing_bytes = world.env.data(&l);
    let listing_state = world.listing_state(&l);
    let payer_bytes = world.env.data(&payer_pda());
    let payer_state = world.env.get::<Payer>(&payer_pda());

    world.env.leave_rollup(&[l]);
    world
        .env
        .mock_undelegate(&l, &[LISTING_SEED, m.as_ref(), &0u32.to_le_bytes()])
        .unwrap();
    world.withdraw(&m, &l).unwrap();
    tape.take(
        &world,
        "withdrawListing",
        &[
            ("mandate", q(m)),
            ("listing", q(l)),
            ("mint", q(MINT)),
            ("usdcMint", q(USDC)),
            ("agent", q(agent)),
        ],
    );
    world.refund(&l, &bob.pubkey()).unwrap();
    tape.take(
        &world,
        "claimRefund",
        &[
            ("listing", q(l)),
            ("bidder", q(bob.pubkey())),
            ("usdcMint", q(USDC)),
        ],
    );
    let close_args = |validator: Option<Address>| {
        vec![
            ("mandate", q(m)),
            ("listing", q(l)),
            ("sink", q(vault(&m, &USDC))),
            ("agent", q(agent)),
            ("validator", validator.map(q).unwrap_or("null".into())),
        ]
    };
    world.close_book(&m, &l).unwrap();
    tape.take(&world, "closeBookInRollup", &close_args(Some(validator)));
    world.env.leave_rollup(&[book(&l)]);
    world
        .env
        .mock_undelegate(&book(&l), &[BOOK_SEED, l.as_ref()])
        .unwrap();
    world.close_book(&m, &l).unwrap();
    tape.take(&world, "closeBook", &close_args(None));

    let (slice_qty, slice_out) = (50 * TOKEN, 45 * USD);
    world.fund_pool(1_000 * USD);
    world.slice(&m, slice_qty, slice_out).unwrap();
    tape.take(
        &world,
        "sliceSwap",
        &[
            ("agent", q(agent)),
            ("mandate", q(m)),
            ("mint", q(MINT)),
            ("usdcMint", q(USDC)),
            ("qty", q(slice_qty)),
            ("swapProgram", q(SWAP)),
            ("pool", q(pool())),
            ("routeData", q(hex(&World::swap_data(slice_qty, slice_out, 0)))),
        ],
    );
    let mandate_bytes = world.env.data(&m);
    let mandate_state = world.mandate_state(&m);

    let new_admin = Address::new_from_array([33; 32]);
    let admin_key = world.env.payer.insecure_clone();
    world
        .set_config_as(&admin_key, new_admin, 1, bid_mode::COMMIT_REVEAL, REVEAL)
        .unwrap();
    tape.take(
        &world,
        "setConfig",
        &[
            ("admin", q(admin)),
            ("newAdmin", q(new_admin)),
            ("reporter", q(reporter)),
            ("swapProgram", q(SWAP)),
            ("pause", "1".into()),
            ("bidMode", bid_mode::COMMIT_REVEAL.to_string()),
            ("revealSecs", REVEAL.to_string()),
        ],
    );
    world.cancel(&owner_key, &m).unwrap();
    tape.take(&world, "cancelMandate", &[("owner", q(owner)), ("mandate", q(m))]);
    world.close(&owner_key, &m).unwrap();
    tape.take(
        &world,
        "closeMandate",
        &[
            ("caller", q(owner)),
            ("mandate", q(m)),
            ("owner", q(owner)),
            ("mint", q(MINT)),
            ("usdcMint", q(USDC)),
        ],
    );

    // Local mode, commit and reveal: the two instructions the fallback adds,
    // and the forms without a tail.
    let mut local = World::new();
    local.init(LOCAL, bid_mode::COMMIT_REVEAL, REVEAL).unwrap();
    local.init_ref().unwrap();
    local.post(Quote::new());
    let (_, lm) = local.owner_with_mandate(11, terms);
    let ll = local.list(&lm, BLOCK, 5);
    let local_deadline = local.listing_state(&ll).deadline;
    local.delegate_as(&agent_key, &lm, &ll).unwrap();
    tape.take(
        &local,
        "delegateListingLocal",
        &[
            ("agent", q(agent)),
            ("mandate", q(lm)),
            ("listing", q(ll)),
            ("rollup", "false".into()),
        ],
    );
    local.open(&lm, &ll);
    let dave = local.wallet(23, 0, 1_000 * USD);
    let (px, qty, salt) = (1_050_000u64, 320 * TOKEN, [0x5A; 32]);
    let locked = cost(qty, px).unwrap() + 7 * USD;
    let hash = commitment(&ll.to_bytes(), &dave.pubkey().to_bytes(), px, qty, &salt);
    local.bid_sealed(&dave, &ll, hash, locked).unwrap();
    tape.take(
        &local,
        "placeSealedBid",
        &[
            ("bidder", q(dave.pubkey())),
            ("listing", q(ll)),
            ("usdcMint", q(USDC)),
            ("px", q(px)),
            ("qty", q(qty)),
            ("salt", q(hex(&salt))),
            ("locked", q(locked)),
        ],
    );
    local.env.set_time(local_deadline);
    local.reveal(&ll, &dave.pubkey(), px, qty, salt).unwrap();
    tape.take(
        &local,
        "revealBid",
        &[
            ("listing", q(ll)),
            ("bidder", q(dave.pubkey())),
            ("px", q(px)),
            ("qty", q(qty)),
            ("salt", q(hex(&salt))),
        ],
    );
    let sealed_book_bytes = local.env.data(&book(&ll));
    let sealed_book_state = local.book_state(&ll);
    local.env.set_time(local_deadline + i64::from(REVEAL));
    local.clear(&lm, &ll).unwrap();
    local.settle(&lm, &ll).unwrap();
    tape.take(
        &local,
        "settleLocal",
        &[
            ("mandate", q(lm)),
            ("listing", q(ll)),
            ("winner", q(dave.pubkey())),
            ("mint", q(MINT)),
            ("usdcMint", q(USDC)),
            ("validator", "null".into()),
        ],
    );

    let pdas = [
        ("config", config()),
        ("payer", payer_pda()),
        ("ref", ref_board()),
        ("mandate", m),
        ("vaultT", vault(&m, &MINT)),
        ("vaultUsdc", vault(&m, &USDC)),
        ("listing", l),
        ("book", book(&l)),
        ("blockT", block_t(&l)),
        ("proceeds", proceeds(&l)),
        ("escrow", escrow(&l)),
        ("feeVault", fee_vault_address(&VALIDATOR)),
        ("ownerToken", world.env.ata(&owner, &MINT)),
    ];
    let pdas: Vec<String> = pdas.iter().map(|(name, address)| format!("\"{name}\": \"{address}\"")).collect();
    let errors: Vec<String> = ERRORS
        .iter()
        .map(|e| format!("\"{}\": {}", error_name(*e), *e as u32))
        .collect();
    let opcodes: Vec<String> = OPCODES.iter().map(|(name, code)| format!("\"{name}\": {code}")).collect();
    let constants = [
        ("PX_SCALE", q(PX_SCALE)),
        ("MAX_BIDS", MAX_BIDS.to_string()),
        ("MIN_BID_DIVISOR", q(MIN_BID_DIVISOR)),
        ("REF_SLOTS", REF_SLOTS.to_string()),
        ("REF_MAX_AGE", REF_MAX_AGE.to_string()),
        ("MAX_MANDATE_SECONDS", MAX_MANDATE_SECONDS.to_string()),
        ("MAX_AUCTION_SECONDS", MAX_AUCTION_SECONDS.to_string()),
        ("COMMIT_RETRY_SECONDS", COMMIT_RETRY_SECONDS.to_string()),
        ("MAX_REVEAL_SECONDS", MAX_REVEAL_SECONDS.to_string()),
        ("MAX_ROUTE_ACCOUNTS", MAX_ROUTE_ACCOUNTS.to_string()),
        ("COMMITMENT_TAG", q(std::str::from_utf8(broker::auction::COMMITMENT_TAG).unwrap())),
        ("STATUS_OPEN", mandate_status::OPEN.to_string()),
        ("STATUS_LISTED", mandate_status::LISTED.to_string()),
        ("STATUS_WORKING", mandate_status::WORKING.to_string()),
        ("STATUS_CANCELLED", mandate_status::CANCELLED.to_string()),
        ("STATUS_CLOSED", mandate_status::CLOSED.to_string()),
        ("LISTING_OPEN", listing_status::OPEN.to_string()),
        ("LISTING_CLEARED", listing_status::CLEARED.to_string()),
        ("LISTING_UNSOLD", listing_status::UNSOLD.to_string()),
        ("LISTING_SETTLED", listing_status::SETTLED.to_string()),
        ("BID_DIRECT", bid_mode::DIRECT.to_string()),
        ("BID_COMMIT_REVEAL", bid_mode::COMMIT_REVEAL.to_string()),
        ("CUSTODY_SPL", custody_kind::SPL.to_string()),
        ("CUSTODY_EPHEMERAL", custody_kind::EPHEMERAL.to_string()),
    ];
    let constants: Vec<String> = constants.iter().map(|(name, value)| format!("\"{name}\": {value}")).collect();
    let layouts = [
        format!(
            "\"Config\": {}",
            layout!(Config, [pause, bid_mode, reveal_secs, admin, reporter, validator, usdc_mint, swap_program])
        ),
        format!("\"Payer\": {}", layout!(Payer, [commits, ref_nonce])),
        format!(
            "\"Mandate\": {}",
            layout!(
                Mandate,
                [
                    status, live, min_gap, owner, agent, mint, vault_t, vault_usdc, id, qty_total,
                    qty_sold, proceeds, min_px, max_slice_qty, expiry, last_slice_at, listings,
                    slices, created_at
                ]
            )
        ),
        format!(
            "\"Listing\": {}",
            layout!(
                Listing,
                [
                    status, withdrawn, mode, custody, delegated, delivered, mandate, winner, block_t,
                    proceeds_account, block_qty, min_px, clear_px, clear_qty, proceeds,
                    min_bid_qty, deadline, reveal_until, n, committed_at, bid_lock, custody_nonce
                ]
            )
        ),
        format!(
            "\"Book\": {}",
            layout!(
                Book,
                [count, phase, delegated, released, sealed, listing, escrow, winner, reserve_px, opened_at, released_at, nonce, custody_nonce, entries]
            )
        ),
        format!("\"Bids\": {}", layout!(Bids, [book, reserve_px, entries])),
        format!(
            "\"Entry\": {}",
            obj(&[
                ("size", size_of::<Entry>().to_string()),
                ("fields", fields!(Entry, [bidder, px, qty, locked, at, commitment])),
            ])
        ),
        format!("\"RefBoard\": {}", layout!(RefBoard, [slots])),
        format!(
            "\"RefSlot\": {}",
            obj(&[
                ("size", size_of::<RefSlot>().to_string()),
                ("fields", fields!(RefSlot, [mint, slot, r_token, r_usdc, fee_bps])),
            ])
        ),
    ];
    let samples = [
        sample("config", &config_bytes, config_values(&config_state)),
        sample("payer", &payer_bytes, obj(&[("commits", q(payer_state.commits)), ("refNonce", q(hex(&payer_state.ref_nonce)))])),
        sample("mandate", &mandate_bytes, mandate_values(&mandate_state)),
        sample("listingOpen", &open_listing_bytes, listing_values(&open_listing_state)),
        sample("listingSettled", &listing_bytes, listing_values(&listing_state)),
        sample("book", &book_bytes, book_values(&book_state)),
        sample("bookSealed", &sealed_book_bytes, book_values(&sealed_book_state)),
        sample("refBoard", &ref_bytes, ref_values(&ref_state)),
    ];

    format!(
        concat!(
            "{{\n",
            "  \"programId\": \"{program}\",\n",
            "  \"errors\": {{\n{errors}\n  }},\n",
            "  \"opcodes\": {{\n{opcodes}\n  }},\n",
            "  \"constants\": {{\n{constants}\n  }},\n",
            "  \"layouts\": {{\n{layouts}\n  }},\n",
            "  \"inputs\": {{\"owner\": \"{owner}\", \"mandateId\": \"0\", \"listingN\": 0, \"mint\": \"{mint}\", \"usdcMint\": \"{usdc}\", \"validator\": \"{validator}\", \"refNonce\": \"{ref_nonce}\"}},\n",
            "  \"pdas\": {{\n{pdas}\n  }},\n",
            "  \"samples\": {{\n{samples}\n  }},\n",
            "  \"vectors\": {{\n{vectors}\n  }},\n",
            "  \"instructions\": [\n{instructions}\n  ]\n",
            "}}\n"
        ),
        program = ID,
        errors = block(&errors),
        opcodes = block(&opcodes),
        constants = block(&constants),
        layouts = block(&layouts),
        owner = owner,
        mint = MINT,
        usdc = USDC,
        validator = validator,
        ref_nonce = hex(&REF_NONCE),
        pdas = block(&pdas),
        samples = block(&samples),
        vectors = vectors(),
        instructions = block(&tape.0),
    )
}

#[test]
fn client_fixtures_are_current() {
    let json = build();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../clients/broker/fixtures/broker.json");
    if std::env::var("GENERATE_FIXTURES").is_ok() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, json).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&path).expect("run with GENERATE_FIXTURES=1 first");
    assert!(
        committed == json,
        "clients/broker/fixtures/broker.json is stale: rerun with GENERATE_FIXTURES=1"
    );
}

/// The fixture covers every opcode, so a new instruction cannot ship without
/// a client builder that is checked against it.
#[test]
fn every_opcode_is_in_the_fixture() {
    let json = build();
    let recorded: Vec<u8> = json
        .lines()
        .filter_map(|line| line.split("\"data\": \"").nth(1))
        .map(|data| u8::from_str_radix(&data[..2], 16).unwrap())
        .collect();
    for (name, code) in OPCODES {
        assert!(recorded.contains(&code), "no recorded instruction for {name}");
    }
}
