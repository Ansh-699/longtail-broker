//! Broker's own test helpers on top of `rollup_kit_test::Env`: PDAs and one
//! method per instruction. Each method appends the rollup tails when the
//! world was initialised with a validator.
#![allow(dead_code, unused_imports)]

pub use broker::{
    auction::{best_bid, commitment, cost, min_bid_qty, QUIET},
    opcode::*,
    reference::{dump_out, dump_px},
    slice::meets_min,
    state::*,
    Error, ID,
};
pub use rollup_kit::{account::program_data_address, pinocchio::error::ProgramError, reference::Slot, Error as KitError};
pub use rollup_kit_test::*;

pub const LOCAL: [u8; 32] = [0; 32];
pub const VALIDATOR: [u8; 32] = [7; 32];
/// The thin token being sold, 9 decimals.
pub const MINT: Address = Address::new_from_array([2; 32]);
/// 6 decimals.
pub const USDC: Address = Address::new_from_array([3; 32]);
/// Where the mock swap program is loaded.
pub const SWAP: Address = Address::new_from_array([9; 32]);
/// One whole token and one whole dollar, in atoms.
pub const TOKEN: u64 = 1_000_000_000;
pub const USD: u64 = 1_000_000;
pub const MINUTE: i64 = 60;
pub const HOUR: i64 = 3_600;
pub const DAY: i64 = 86_400;
/// A price of one dollar per token.
pub const PX: u64 = USD;

pub fn pda(seeds: &[&[u8]]) -> Address {
    Address::find_program_address(seeds, &ID).0
}
pub fn config() -> Address {
    pda(&[CONFIG_SEED])
}
pub fn payer_pda() -> Address {
    pda(&[PAYER_SEED])
}
/// The nonce the helpers list blocks with (in ephemeral custody the
/// custodians' addresses end with it).
pub const LIST_NONCE: [u8; 8] = [4; 8];
/// The nonce the helpers make the reference board at.
pub const REF_NONCE: [u8; 8] = [9; 8];
/// The reference board at `nonce`: `["ref", nonce]`.
pub fn ref_at(nonce: &[u8; 8]) -> Address {
    pda(&[REF_SEED, nonce])
}
/// The board the helpers make, at [`REF_NONCE`].
pub fn ref_board() -> Address {
    ref_at(&REF_NONCE)
}
pub fn mandate(owner: &Address, id: u64) -> Address {
    pda(&[MANDATE_SEED, owner.as_ref(), &id.to_le_bytes()])
}
pub fn vault(mandate: &Address, mint: &Address) -> Address {
    pda(&[VAULT_SEED, mandate.as_ref(), mint.as_ref()])
}
pub fn listing(mandate: &Address, n: u32) -> Address {
    pda(&[LISTING_SEED, mandate.as_ref(), &n.to_le_bytes()])
}
pub fn book(listing: &Address) -> Address {
    pda(&[BOOK_SEED, listing.as_ref()])
}
pub fn block_t(listing: &Address) -> Address {
    pda(&[BLOCK_SEED, listing.as_ref()])
}
pub fn proceeds(listing: &Address) -> Address {
    pda(&[PROCEEDS_SEED, listing.as_ref()])
}
pub fn escrow(listing: &Address) -> Address {
    pda(&[ESCROW_SEED, listing.as_ref()])
}
/// A private listing's sealed bids: `["bids", book, nonce]`.
pub fn bids_at(book: &Address, nonce: &[u8; 8]) -> Address {
    pda(&[BIDS_SEED, book.as_ref(), nonce])
}
/// The mock swap program's pool authority.
pub fn pool() -> Address {
    Address::find_program_address(&[b"pool"], &SWAP).0
}

pub type Sent = Result<TransactionMetadata, String>;

/// What `create_mandate` takes besides the owner and the id.
#[derive(Clone, Copy, Debug)]
pub struct Terms {
    pub qty_total: u64,
    pub min_px: u64,
    pub max_slice_qty: u64,
    pub min_gap: u32,
    /// Seconds from now.
    pub lifetime: i64,
}

impl Default for Terms {
    /// 1,000 tokens, at least 0.80 a token, slices of at most 50 every
    /// minute, for a week.
    fn default() -> Self {
        Self {
            qty_total: 1_000 * TOKEN,
            min_px: PX * 8 / 10,
            max_slice_qty: 50 * TOKEN,
            min_gap: 60,
            lifetime: 7 * DAY,
        }
    }
}

/// One post to the reference board.
#[derive(Clone, Copy, Debug)]
pub struct Quote {
    pub index: u8,
    pub mint: Address,
    pub mid_px: u64,
    pub confidence: u64,
    pub r_token: u64,
    pub r_usdc: u64,
    pub fee_bps: u16,
}

impl Quote {
    /// Slot 0, the test token at one dollar, in a pool of 10,000 tokens
    /// against 10,000 dollars with a 0.30% fee.
    pub fn new() -> Self {
        Self {
            index: 0,
            mint: MINT,
            mid_px: PX,
            confidence: 0,
            r_token: 10_000 * TOKEN,
            r_usdc: 10_000 * USD,
            fee_bps: 30,
        }
    }
}

pub struct World {
    pub env: Env,
    pub reporter: Keypair,
    pub agent: Keypair,
    pub validator: [u8; 32],
    /// The `bid_lock` the next `list_block` asks for; 0: bids lock their cost.
    pub bid_lock: u64,
    /// The token being sold: [`MINT`] unless a test brings its own.
    pub mint: Address,
    /// The quote token the config is initialised with: [`USDC`] by default.
    pub usdc: Address,
    /// The swap program the config is initialised with: [`SWAP`] by default.
    pub swap: Address,
}

impl World {
    /// The program and the mock swap program loaded, both mints created,
    /// nothing initialised. The admin is `env.payer`.
    pub fn new() -> Self {
        let mut env = Env::new(ID, program_so!("broker"));
        env.add_program(SWAP, program_so!("mock_swap"));
        env.create_mint(MINT, 9);
        env.create_mint(USDC, 6);
        let reporter = env.funded(Keypair::new_from_array([4; 32]));
        let agent = env.funded(Keypair::new_from_array([5; 32]));
        // LiteSVM loads the program with no upgrade authority; the admin
        // deployed it.
        let admin = env.payer.pubkey();
        env.set_upgrade_authority(Some(admin));
        Self {
            env,
            reporter,
            agent,
            validator: LOCAL,
            bid_lock: 0,
            mint: MINT,
            usdc: USDC,
            swap: SWAP,
        }
    }

    /// Initialised in local mode with direct bids, a reference board and a
    /// fresh quote for the test token.
    pub fn local() -> Self {
        let mut world = Self::new();
        world
            .init(LOCAL, bid_mode::DIRECT, 0)
            .expect("init_config");
        world.init_ref().expect("init_ref");
        world.post(Quote::new());
        world
    }

    pub fn rollup(&self) -> bool {
        self.validator != LOCAL
    }

    pub fn admin(&self) -> Address {
        self.env.payer.pubkey()
    }

    pub fn now(&self) -> i64 {
        self.env.now
    }

    pub fn advance(&mut self, seconds: i64) {
        self.env.set_time(self.env.now + seconds);
    }

    pub fn init_data(validator: [u8; 32], reporter: &Address, mode: u8, reveal_secs: u32) -> Vec<u8> {
        Self::init_data_for(validator, reporter, &USDC, &SWAP, mode, reveal_secs)
    }

    /// `init_config`'s data with the quote token and the swap program named.
    pub fn init_data_for(
        validator: [u8; 32],
        reporter: &Address,
        usdc: &Address,
        swap: &Address,
        mode: u8,
        reveal_secs: u32,
    ) -> Vec<u8> {
        let mut data = vec![INIT_CONFIG];
        data.extend_from_slice(&validator);
        data.extend_from_slice(reporter.as_ref());
        data.extend_from_slice(usdc.as_ref());
        data.extend_from_slice(swap.as_ref());
        data.push(mode);
        data.extend_from_slice(&reveal_secs.to_le_bytes());
        data
    }

    /// `init_config`'s accounts before the delegation tail.
    pub fn init_accounts(&self) -> Vec<AccountMeta> {
        vec![ws(self.admin()), w(config()), w(payer_pda()), r(SYSTEM), r(self.env.program_data())]
    }

    pub fn init(&mut self, validator: [u8; 32], mode: u8, reveal_secs: u32) -> Sent {
        self.validator = validator;
        let data =
            Self::init_data_for(validator, &self.reporter.pubkey(), &self.usdc, &self.swap, mode, reveal_secs);
        let mut accounts = self.init_accounts();
        if self.rollup() {
            accounts.extend(self.env.delegation_tail(&payer_pda()));
        }
        self.env.send_payer(self.env.ix(data, accounts))
    }

    /// `set_config` signed by `admin`, keeping the reporter and the swap
    /// program.
    pub fn set_config_as(
        &mut self,
        admin: &Keypair,
        new_admin: Address,
        pause: u8,
        mode: u8,
        reveal_secs: u32,
    ) -> Sent {
        let state = self.env.get::<Config>(&config());
        let mut data = vec![SET_CONFIG];
        data.extend_from_slice(new_admin.as_ref());
        data.extend_from_slice(&state.reporter);
        data.extend_from_slice(&state.swap_program);
        data.push(pause);
        data.push(mode);
        data.extend_from_slice(&reveal_secs.to_le_bytes());
        let accounts = vec![rs(admin.pubkey()), w(config())];
        self.env.send(self.env.ix(data, accounts), &[admin])
    }

    /// Points the config at another swap program.
    pub fn set_swap(&mut self, swap: Address) {
        let state = self.env.get::<Config>(&config());
        let mut data = vec![SET_CONFIG];
        data.extend_from_slice(&[0; 32]);
        data.extend_from_slice(&state.reporter);
        data.extend_from_slice(swap.as_ref());
        data.push(state.pause);
        data.push(state.bid_mode);
        data.extend_from_slice(&state.reveal_secs.to_le_bytes());
        let accounts = vec![rs(self.admin()), w(config())];
        self.env
            .send_payer(self.env.ix(data, accounts))
            .expect("set_config");
    }

    pub fn pause(&mut self, pause: u8) {
        let admin = self.env.payer.insecure_clone();
        let state = self.env.get::<Config>(&config());
        self.set_config_as(&admin, SYSTEM, pause, state.bid_mode, state.reveal_secs)
            .expect("set_config");
    }

    pub fn bid_mode(&mut self, mode: u8, reveal_secs: u32) {
        let admin = self.env.payer.insecure_clone();
        self.set_config_as(&admin, SYSTEM, 0, mode, reveal_secs)
            .expect("set_config");
    }

    /// A funded wallet holding `tokens` of the test token and an empty USDC
    /// account, both at their associated addresses.
    pub fn wallet(&mut self, seed: u8, tokens: u64, usdc: u64) -> Keypair {
        let keypair = self.env.funded(Keypair::new_from_array([seed; 32]));
        self.env.mint_to(&self.mint, &keypair.pubkey(), tokens);
        self.env.mint_to(&self.usdc, &keypair.pubkey(), usdc);
        keypair
    }

    /// A plain token transfer from `from`'s associated account to the token
    /// account `to`: what a stranger can always do to any token account.
    pub fn give(&mut self, from: &Keypair, mint: &Address, to: &Address, amount: u64) {
        let source = self.env.ata(&from.pubkey(), mint);
        let ix = spl_token_interface::instruction::transfer(
            &TOKEN_PROGRAM,
            &source,
            to,
            &from.pubkey(),
            &[],
            amount,
        );
        self.env.send(ix.unwrap(), &[from]).expect("token transfer");
    }

    /// The authority (owner field) of a token account.
    pub fn token_authority(&self, account: &Address) -> Address {
        Address::new_from_array(self.env.data(account)[32..64].try_into().unwrap())
    }

    pub fn tokens(&self, owner: &Address) -> u64 {
        self.env.token_balance(&self.env.ata(owner, &self.mint))
    }

    pub fn usdc(&self, owner: &Address) -> u64 {
        self.env.token_balance(&self.env.ata(owner, &self.usdc))
    }

    pub fn create_mandate_ix(&self, owner: &Address, id: u64, terms: Terms) -> Instruction {
        let m = mandate(owner, id);
        let mut data = vec![CREATE_MANDATE];
        data.extend_from_slice(&id.to_le_bytes());
        data.extend_from_slice(self.agent.pubkey().as_ref());
        data.extend_from_slice(&terms.qty_total.to_le_bytes());
        data.extend_from_slice(&terms.min_px.to_le_bytes());
        data.extend_from_slice(&terms.max_slice_qty.to_le_bytes());
        data.extend_from_slice(&terms.min_gap.to_le_bytes());
        data.extend_from_slice(&(self.env.now + terms.lifetime).to_le_bytes());
        let accounts = vec![
            ws(*owner),
            r(config()),
            w(m),
            r(self.mint),
            r(self.usdc),
            w(vault(&m, &self.mint)),
            w(vault(&m, &self.usdc)),
            w(self.env.ata(owner, &self.mint)),
            r(TOKEN_PROGRAM),
            r(SYSTEM),
        ];
        self.env.ix(data, accounts)
    }

    pub fn create_mandate(&mut self, owner: &Keypair, id: u64, terms: Terms) -> Sent {
        let ix = self.create_mandate_ix(&owner.pubkey(), id, terms);
        self.env.send(ix, &[owner])
    }

    /// A wallet with exactly `terms.qty_total` tokens and its mandate 0.
    pub fn owner_with_mandate(&mut self, seed: u8, terms: Terms) -> (Keypair, Address) {
        let owner = self.wallet(seed, terms.qty_total, 0);
        self.create_mandate(&owner, 0, terms)
            .expect("create_mandate");
        let address = mandate(&owner.pubkey(), 0);
        (owner, address)
    }

    pub fn cancel(&mut self, owner: &Keypair, mandate: &Address) -> Sent {
        let accounts = vec![rs(owner.pubkey()), w(*mandate)];
        self.env
            .send(self.env.ix(vec![CANCEL_MANDATE], accounts), &[owner])
    }

    pub fn close_ix(&self, caller: &Address, mandate: &Address) -> Instruction {
        let owner = Address::new_from_array(self.env.get::<Mandate>(mandate).owner);
        let accounts = vec![
            rs(*caller),
            w(*mandate),
            w(owner),
            w(vault(mandate, &self.mint)),
            w(vault(mandate, &self.usdc)),
            w(self.env.ata(&owner, &self.mint)),
            w(self.env.ata(&owner, &self.usdc)),
            r(TOKEN_PROGRAM),
        ];
        self.env.ix(vec![CLOSE_MANDATE], accounts)
    }

    pub fn close(&mut self, caller: &Keypair, mandate: &Address) -> Sent {
        let ix = self.close_ix(&caller.pubkey(), mandate);
        self.env.send(ix, &[caller])
    }

    pub fn list_ix(&self, agent: &Address, mandate: &Address, block_qty: u64, deadline: i64) -> Instruction {
        let l = listing(mandate, self.env.get::<Mandate>(mandate).listings);
        let mut data = vec![LIST_BLOCK];
        data.extend_from_slice(&block_qty.to_le_bytes());
        data.extend_from_slice(&deadline.to_le_bytes());
        data.extend_from_slice(&self.bid_lock.to_le_bytes());
        data.extend_from_slice(&LIST_NONCE);
        let accounts = vec![
            ws(*agent),
            r(config()),
            w(*mandate),
            w(l),
            w(book(&l)),
            w(vault(mandate, &self.mint)),
            w(block_t(&l)),
            w(proceeds(&l)),
            w(escrow(&l)),
            r(self.mint),
            r(self.usdc),
            r(TOKEN_PROGRAM),
            r(SYSTEM),
        ];
        self.env.ix(data, accounts)
    }

    /// `list_block` signed by `agent`; the listing is the mandate's next one.
    pub fn list_as(&mut self, agent: &Keypair, mandate: &Address, block_qty: u64, deadline: i64) -> Sent {
        let ix = self.list_ix(&agent.pubkey(), mandate, block_qty, deadline);
        self.env.send(ix, &[agent])
    }

    /// Lists a block for `minutes` and returns the listing's address.
    pub fn list(&mut self, mandate: &Address, block_qty: u64, minutes: i64) -> Address {
        let agent = self.agent.insecure_clone();
        let l = listing(mandate, self.env.get::<Mandate>(mandate).listings);
        let deadline = self.env.now + minutes * MINUTE;
        self.list_as(&agent, mandate, block_qty, deadline)
            .expect("list_block");
        l
    }

    pub fn delegate_as(&mut self, agent: &Keypair, mandate: &Address, listing: &Address) -> Sent {
        let mut accounts = vec![
            ws(agent.pubkey()),
            r(config()),
            r(*mandate),
            w(*listing),
            w(book(listing)),
            r(SYSTEM),
        ];
        if self.rollup() {
            accounts.extend(self.env.delegation_tail(listing));
            accounts.extend(self.env.delegation_tail(&book(listing)));
        }
        self.env
            .send(self.env.ix(vec![DELEGATE_LISTING], accounts), &[agent])
    }

    /// `init_ref` at `nonce`, with the board at the payer's nonce when it
    /// holds one.
    pub fn init_ref_ix(&self, reporter: &Address, nonce: [u8; 8]) -> Instruction {
        let kept = self.env.get::<Payer>(&payer_pda()).ref_nonce;
        let mut data = vec![INIT_REF];
        data.extend_from_slice(&nonce);
        let mut accounts = vec![
            ws(*reporter),
            r(config()),
            w(payer_pda()),
            w(ref_at(&nonce)),
            r(SYSTEM),
            w(MAGIC_VAULT),
            r(MAGIC_PROGRAM),
        ];
        if kept != [0; 8] {
            accounts.push(r(ref_at(&kept)));
        }
        self.env.ix(data, accounts)
    }

    pub fn init_ref_at(&mut self, reporter: &Keypair, nonce: [u8; 8]) -> Sent {
        // The mock Magic program hands over an account the test staged.
        if self.rollup() && !self.env.exists(&ref_at(&nonce)) {
            self.env.stage_ephemeral(ref_at(&nonce), size_of::<RefBoard>());
        }
        let ix = self.init_ref_ix(&reporter.pubkey(), nonce);
        self.env.send(ix, &[reporter])
    }

    pub fn init_ref_as(&mut self, reporter: &Keypair) -> Sent {
        self.init_ref_at(reporter, REF_NONCE)
    }

    pub fn init_ref(&mut self) -> Sent {
        let reporter = self.reporter.insecure_clone();
        self.init_ref_as(&reporter)
    }

    pub fn post_data(quote: &Quote, publish_time: i64) -> Vec<u8> {
        let mut data = vec![POST_REF, quote.index];
        data.extend_from_slice(quote.mint.as_ref());
        data.extend_from_slice(&quote.mid_px.to_le_bytes());
        data.extend_from_slice(&quote.confidence.to_le_bytes());
        data.extend_from_slice(&quote.r_token.to_le_bytes());
        data.extend_from_slice(&quote.r_usdc.to_le_bytes());
        data.extend_from_slice(&quote.fee_bps.to_le_bytes());
        data.extend_from_slice(&publish_time.to_le_bytes());
        data
    }

    pub fn post_as(&mut self, reporter: &Keypair, quote: Quote, publish_time: i64) -> Sent {
        let accounts = vec![rs(reporter.pubkey()), r(config()), w(ref_board()), r(payer_pda())];
        self.env.send(
            self.env.ix(Self::post_data(&quote, publish_time), accounts),
            &[reporter],
        )
    }

    /// Advances the clock one second and posts `quote` as of now.
    pub fn post(&mut self, quote: Quote) {
        self.advance(1);
        let reporter = self.reporter.insecure_clone();
        self.post_as(&reporter, quote, self.env.now)
            .expect("post_ref");
    }

    pub fn open_as(&mut self, agent: &Keypair, mandate: &Address, listing: &Address, index: u8) -> Sent {
        let accounts = vec![
            rs(agent.pubkey()),
            r(config()),
            r(*mandate),
            r(*listing),
            w(book(listing)),
            r(ref_board()),
            r(payer_pda()),
        ];
        self.env
            .send(self.env.ix(vec![OPEN_AUCTION, index], accounts), &[agent])
    }

    /// Posts a fresh default quote and opens the auction on it.
    pub fn open(&mut self, mandate: &Address, listing: &Address) {
        self.post(Quote::new());
        let agent = self.agent.insecure_clone();
        self.open_as(&agent, mandate, listing, 0)
            .expect("open_auction");
    }

    pub fn bid_ix(&self, bidder: &Address, listing: &Address, data: Vec<u8>) -> Instruction {
        let accounts = vec![
            rs(*bidder),
            r(config()),
            r(*listing),
            w(book(listing)),
            w(self.env.ata(bidder, &self.usdc)),
            w(escrow(listing)),
            r(TOKEN_PROGRAM),
        ];
        self.env.ix(data, accounts)
    }

    /// A direct bid.
    pub fn bid(&mut self, bidder: &Keypair, listing: &Address, px: u64, qty: u64) -> Sent {
        let mut data = vec![PLACE_BID];
        data.extend_from_slice(&px.to_le_bytes());
        data.extend_from_slice(&qty.to_le_bytes());
        let ix = self.bid_ix(&bidder.pubkey(), listing, data);
        self.env.send(ix, &[bidder])
    }

    /// A commit-and-reveal bid.
    pub fn bid_sealed(&mut self, bidder: &Keypair, listing: &Address, commitment: [u8; 32], locked: u64) -> Sent {
        let mut data = vec![PLACE_BID];
        data.extend_from_slice(&commitment);
        data.extend_from_slice(&locked.to_le_bytes());
        let ix = self.bid_ix(&bidder.pubkey(), listing, data);
        self.env.send(ix, &[bidder])
    }

    pub fn reveal(&mut self, listing: &Address, bidder: &Address, px: u64, qty: u64, salt: [u8; 32]) -> Sent {
        let mut data = vec![REVEAL_BID];
        data.extend_from_slice(bidder.as_ref());
        data.extend_from_slice(&px.to_le_bytes());
        data.extend_from_slice(&qty.to_le_bytes());
        data.extend_from_slice(&salt);
        let accounts = vec![r(*listing), w(book(listing))];
        self.env.send_payer(self.env.ix(data, accounts))
    }

    pub fn clear_ix(&self, mandate: &Address, listing: &Address) -> Instruction {
        let mut accounts = vec![r(*mandate), w(*listing), w(book(listing))];
        // A private listing's sealed bids, once its auction opened.
        let data = self.env.data(&book(listing));
        if data.len() >= size_of::<Book>() {
            let state = read::<Book>(&data);
            if state.sealed != 0 {
                accounts.push(w(bids_at(&book(listing), &state.nonce)));
            }
        }
        self.env.ix(vec![CLEAR], accounts)
    }

    pub fn clear(&mut self, mandate: &Address, listing: &Address) -> Sent {
        self.env.send_payer(self.clear_ix(mandate, listing))
    }

    fn commit_tail(&self, delegated: bool) -> Vec<AccountMeta> {
        if delegated {
            commit_tail(&self.validator)
        } else {
            vec![]
        }
    }

    pub fn settle_ix(&self, mandate: &Address, listing: &Address) -> Instruction {
        let state = self.env.get::<Listing>(listing);
        // An unsold listing moves nothing: any two accounts do for the winner.
        let winner = Address::new_from_array(state.winner);
        let mut accounts = vec![
            r(config()),
            w(payer_pda()),
            r(*mandate),
            w(*listing),
            w(book(listing)),
            w(block_t(listing)),
            w(proceeds(listing)),
            w(escrow(listing)),
            w(self.env.ata(&winner, &self.mint)),
            w(self.env.ata(&winner, &self.usdc)),
            r(TOKEN_PROGRAM),
        ];
        accounts.extend(self.commit_tail(state.delegated != 0));
        self.env.ix(vec![SETTLE], accounts)
    }

    pub fn settle(&mut self, mandate: &Address, listing: &Address) -> Sent {
        self.env.send_payer(self.settle_ix(mandate, listing))
    }

    pub fn refund_ix(&self, listing: &Address, bidder: &Address) -> Instruction {
        let mut data = vec![CLAIM_REFUND];
        data.extend_from_slice(bidder.as_ref());
        let accounts = vec![
            w(book(listing)),
            w(escrow(listing)),
            w(self.env.ata(bidder, &self.usdc)),
            r(TOKEN_PROGRAM),
        ];
        self.env.ix(data, accounts)
    }

    pub fn refund(&mut self, listing: &Address, bidder: &Address) -> Sent {
        self.env.send_payer(self.refund_ix(listing, bidder))
    }

    pub fn withdraw_ix(&self, mandate: &Address, listing: &Address) -> Instruction {
        let accounts = vec![
            w(*mandate),
            w(*listing),
            w(vault(mandate, &self.mint)),
            w(vault(mandate, &self.usdc)),
            w(block_t(listing)),
            w(proceeds(listing)),
            w(self.agent.pubkey()),
            r(TOKEN_PROGRAM),
        ];
        self.env.ix(vec![WITHDRAW_LISTING], accounts)
    }

    pub fn withdraw(&mut self, mandate: &Address, listing: &Address) -> Sent {
        self.env.send_payer(self.withdraw_ix(mandate, listing))
    }

    /// `close_book` with `sink` as the place a stranger's deposit goes.
    pub fn close_book_ix(&self, mandate: &Address, listing: &Address, sink: &Address) -> Instruction {
        // A delegated book that is still in the rollup commits on its way out.
        let commits = self.env.exists(&book(listing)) && {
            let state = self.env.get::<Book>(&book(listing));
            state.delegated != 0 && state.released == 0
        };
        let mut accounts = vec![
            r(config()),
            w(payer_pda()),
            r(*mandate),
            r(*listing),
            w(book(listing)),
            w(escrow(listing)),
            w(*sink),
            w(self.agent.pubkey()),
            r(TOKEN_PROGRAM),
        ];
        accounts.extend(self.commit_tail(commits));
        self.env.ix(vec![CLOSE_BOOK], accounts)
    }

    pub fn close_book(&mut self, mandate: &Address, listing: &Address) -> Sent {
        let ix = self.close_book_ix(mandate, listing, &vault(mandate, &self.usdc));
        self.env.send_payer(ix)
    }

    /// Gives the mock swap pool something to pay with.
    pub fn fund_pool(&mut self, usdc: u64) {
        self.env.mint_to(&MINT, &pool(), 0);
        self.env.mint_to(&USDC, &pool(), usdc);
    }

    /// The route the mock swap program expects, for this mandate.
    pub fn route(&self, mandate: &Address, extra: &Address) -> Vec<AccountMeta> {
        vec![
            r(*mandate),
            w(vault(mandate, &MINT)),
            w(vault(mandate, &USDC)),
            w(self.env.ata(&pool(), &MINT)),
            w(self.env.ata(&pool(), &USDC)),
            r(pool()),
            r(TOKEN_PROGRAM),
            w(*extra),
        ]
    }

    pub fn slice_ix(
        &self,
        agent: &Address,
        mandate: &Address,
        qty: u64,
        program: &Address,
        route: Vec<AccountMeta>,
        route_data: &[u8],
    ) -> Instruction {
        let mut data = vec![SLICE_SWAP];
        data.extend_from_slice(&qty.to_le_bytes());
        data.extend_from_slice(route_data);
        let mut accounts = vec![
            rs(*agent),
            r(config()),
            w(*mandate),
            w(vault(mandate, &self.mint)),
            w(vault(mandate, &self.usdc)),
            r(*program),
        ];
        accounts.extend(route);
        self.env.ix(data, accounts)
    }

    /// What the mock swap program reads: take `amount_in`, pay `amount_out`,
    /// then misbehave as `mode` says (0 = behave).
    pub fn swap_data(amount_in: u64, amount_out: u64, mode: u8) -> Vec<u8> {
        let mut data = amount_in.to_le_bytes().to_vec();
        data.extend_from_slice(&amount_out.to_le_bytes());
        data.push(mode);
        data
    }

    /// `slice_swap` of `qty` through the mock: it takes `amount_in` and pays
    /// `amount_out`.
    pub fn slice_as(
        &mut self,
        agent: &Keypair,
        mandate: &Address,
        qty: u64,
        amount_in: u64,
        amount_out: u64,
        mode: u8,
    ) -> Sent {
        let extra = self.env.ata(&pool(), &USDC);
        let ix = self.slice_ix(
            &agent.pubkey(),
            mandate,
            qty,
            &SWAP,
            self.route(mandate, &extra),
            &Self::swap_data(amount_in, amount_out, mode),
        );
        self.env.send(ix, &[agent])
    }

    /// An honest slice of `qty` that pays `out`.
    pub fn slice(&mut self, mandate: &Address, qty: u64, out: u64) -> Sent {
        let agent = self.agent.insecure_clone();
        self.slice_as(&agent, mandate, qty, qty, out, 0)
    }

    pub fn mandate_state(&self, address: &Address) -> Mandate {
        self.env.get::<Mandate>(address)
    }

    pub fn listing_state(&self, address: &Address) -> Listing {
        self.env.get::<Listing>(address)
    }

    pub fn book_state(&self, listing: &Address) -> Book {
        self.env.get::<Book>(&book(listing))
    }

    /// A whole auction round that ends unsold, leaving the mandate in the
    /// working status with every token back in the vault.
    pub fn idle_round(&mut self, mandate: &Address) {
        let l = self.list(mandate, TOKEN, 5);
        self.advance(5 * MINUTE);
        self.clear(mandate, &l).expect("clear");
        self.withdraw(mandate, &l).expect("withdraw_listing");
        self.close_book(mandate, &l).expect("close_book");
    }
}
