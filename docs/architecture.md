# Broker: architecture

```
Browser (Next.js, Privy embedded wallet) --> mainnet: create / cancel / close mandate
Rust agent --Privy wallet (Broker and compute budget)--> mainnet: list_block, delegate_listing, slice_swap
           --> rollup: post_ref, open_auction, settle     SQLite decision log     language model (words only)
           --> mainnet: top-up of the program's fee payer (rollup mode)       GET /status
Buyer agents and the house (local keys) --> rollup: place_bid, reveal_bid, claim_refund
Hydra crank (private rollup, optional) or anyone --> clear
Worker --> CoinGecko onchain endpoints (holds the key); parse, decisions and report proxied to the agent
```

## Accounts

Prices are USDC atoms per 1e9 token atoms (`PX_SCALE`). Sizes are asserted at compile time and mirrored in `clients/broker/src/accounts.ts`.

| Account | Seeds | Size | Layer |
| --- | --- | --- | --- |
| `Config` | `"config"` | 256 | mainnet |
| `Payer` | `"payer"` | 32 | delegated in rollup mode; keeps the reference board's nonce |
| `Mandate` | `"mandate", owner, id u64` | 256 | mainnet, never delegated |
| vaults | `"vault", mandate, mint` | token accounts | mainnet |
| `Listing` | `"listing", mandate, n u32` | 240 | delegated for the auction; keeps the custody nonce |
| `Book` | `"book", listing` | 1,688 | delegated; in the private rollup it holds no bid (they are in `Bids`) and has no permission; keeps the auction's and the custody nonce |
| `Bids` | `"bids", book, nonce` | 1,592 | private rollup only (ephemeral), sealed in the instruction that makes it: the reserve and the bids |
| block, proceeds, escrow (SPL custody) | `"block"` / `"proceeds"` / `"escrow"`, listing | token accounts | with the listing |
| custodians (ephemeral custody) | `"custody", listing, nonce` and `"custody", book, nonce` (the listing's custody nonce) | never created | never delegated: they own the three accounts below and sign for them |
| block, proceeds, escrow (ephemeral custody) | associated token accounts of the listing's custodian (block, proceeds) and the book's (escrow) | token accounts backed by eatas of the ephemeral SPL token program | mainnet, delegated through their eata |
| `RefBoard` | `"ref", nonce` (the payer's) | 1,424 | ephemeral on a rollup, persistent in single-ledger tests |

**Addresses nobody can block.** Anyone who funds an address on Solana before the rollup creates an account there blocks it for good: the rollup shows a system account, and the Magic, Hydra and permission programs refuse to create over it (rollup-kit's spike 4). So every account Broker has the rollup create, and every address whose eatas a stranger could prepare, ends with a nonce picked in the instruction that first makes it public, kept by a parent that instruction writes (rollup-kit's rule): the board (`init_ref`, the payer), the sealed bids, their permission and the clearing crank (`open_auction`, the book: one nonce for the three, made in one instruction), the custodians (`list_block`, the listing and the book). A create at a funded address is refused with `AddressTaken` (0x6B0A) and the client sends again at a fresh nonce. A delegated account's own permission follows from its address, public once it is on Solana, and cannot be protected that way, which is why the book is no longer sealed: the bids moved into `Bids`.

`Mandate.status`: Open, Listed, Working, Cancelled, Closed. `Listing.status`: Open, Cleared, Unsold, Settled.

## Instructions

| Op | Name | Layer | Signer | Checks |
| --- | --- | --- | --- | --- |
| 0, 1 | `init_config`, `set_config` | mainnet | admin | bid mode and reveal window valid; validator and USDC mint fixed at init |
| 2 | `create_mandate` | mainnet | owner | `min_px > 0`, expiry within 30 days, classic SPL mints, not paused |
| 3 | `cancel_mandate` | mainnet | owner | always available, also when paused |
| 4 | `close_mandate` | mainnet | owner; anyone after expiry | no block out; pays only the owner's associated token accounts |
| 5 | `list_block` | mainnet | agent | Open or Working, before expiry, block within what is left, auction can clear before expiry and within 24 h; a fresh nonce (the custodians' addresses end with it). Ephemeral custody: the three accounts are the custodians' associated accounts and their eatas are opened, empty: the block stays in the vault |
| 6 | `delegate_listing` | mainnet | agent | auction not opened; a check only in local mode. Ephemeral custody deposits the block into the listing custodian's eata and delegates the three eatas, in this one instruction (1,204 bytes as the agent sends it; listing and delegating together would be 1,473, over Solana's 1,232) |
| 7, 8 | `init_ref`, `post_ref` | rollup | reporter | `init_ref` makes the board at a fresh nonce the payer keeps, one board at a time (one that is gone is made again at a fresh nonce); `post_ref`: the kit's `check_post` with 5% confidence and a move cap; a slot changes token only when stale |
| 9 | `open_auction` | rollup | agent | reference at most 120 s old; reserve `max(min_px, dump_px(block))`. Private rollup: a fresh nonce; makes the sealed bids at it and seals them in the same instruction, the reserve there, and optionally schedules `clear` on a Hydra crank whose seed ends with the nonce |
| 10 | `place_bid` | rollup | bidder | a private listing's auction must be open with its sealed bids (`NotSealed`), which the bid goes into; before the deadline, one bid each, at or above `min_px` and a sixteenth of the block. Locks the listing's `bid_lock` and may cost no more (`OverLock`); with none (local mode), its exact cost |
| 17 | `reveal_bid` | rollup | anyone with the opening | commit-and-reveal only, between the deadline and the end of the reveal window; hash, minimums and lock must fit |
| 11 | `clear` | rollup | anyone (no signer) | from the deadline (or reveal end); cancelled or expired mandates clear unsold |
| 12 | `settle` | rollup | anyone | SPL custody: pays only the winner's own accounts. Ephemeral custody: pays nobody, the winner's whole lock moves to the proceeds (the winner's accounts are only named, read-only), the two eatas go back, signed by the listing's custodian. Commits and undelegates (with action 14 in SPL custody, none in ephemeral); after 60 s, if the commit did not land, sent again it schedules only the listing's commit. Release form `[RELEASE, mask]`: the eatas of a settled listing whose undelegation did not land, sent back again (reads the listing only); the local rollup refused it for an eata a stranger had delegated back, holding its associated account as the first undelegation left it |
| 13 | `claim_refund` | rollup | anyone | after clearing; paid to the bidder; in ephemeral custody the book's custodian signs |
| 14 | `withdraw_listing` | mainnet | anyone, or the action | settled or unsold; idempotent. Ephemeral custody first withdraws the eata balances and closes the eatas (rent to the agent), and pays the winner its tokens and change at its associated accounts once both are open (a later call pays it otherwise) |
| 15 | `slice_swap` | mainnet | agent | Working, before expiry, within `max_slice_qty` and what is left, gap respected, the configured swap program; vaults checked afterwards |
| 16 | `close_book` | rollup then mainnet | anyone | cleared and empty; in ephemeral custody the book's custodian sends the escrow's eata back (the sink and the agent go read-only in that call), and on mainnet empties it into the escrow (a stranger's deposit), sweeps that to the sink and closes the eata and the escrow. Retry form `[RETRY]`: the book's commit scheduled again 60 s after the last; release form `[RELEASE]`: the escrow's eata sent back again once the book is released (reads the book only); not reached on the local rollup, and refused there in settle's form |

```
dump_px(q) = r_usdc*q/(r_token+q) * (10000-fee_bps)/10000 * PX_SCALE / q     (each division rounded down)
cost(q,px) = ceil(q*px/PX_SCALE)                                             (the seller is never paid less than the price)
clear:   best = highest px >= reserve, earliest wins ties; clear_qty = min(best.qty, block_qty)
settle:  block -> winner : clear_qty ; escrow -> proceeds : cost(clear_qty, clear_px) ; escrow -> winner : the rest of its lock
         (ephemeral custody: escrow -> proceeds : the winner's whole lock; withdraw_listing pays the winner on mainnet)
slice:   vault_t fell by exactly qty  and  vault_usdc rose by >= qty*min_px/PX_SCALE  and  no delegate or new authority on either vault
```

Invariant, tested after every step of the property test: `vault + block out + sold == qty_total`; the USDC vault holds exactly the mandate's proceeds; every escrow holds exactly its book's locks; proceeds are at or above `sold * min_px`.

## Modes and custody

**Build policy.** The placeholder accepts both modes for LiteSVM. A real program ID requires both the `per` feature and a build-time `BROKER_LOCAL_CUSTODY_TESTS=1` for rollup custody. The same check protects initialization, new mandates, listings, delegation and bids after an upgrade. It leaves the existing recovery paths available. A guarded `per` binary can process old private settlements and refunds where the underlying accounts remain accessible. See the [operator guide](runbook.md#private-custody-restrictions).

With `Config.validator` all zeros, one ledger runs every instruction and the reference board persists as an ordinary account. The seller requests synthetic prices from `/v1/fixtures` in this mode. The live Worker does not serve that path. On the rollup, the seller verifies its own and the reporter's RPC identities against the validator before using `/v1/cg`.

**Rollup mode** delegates the payer, each listing and its book; the reference board is an ephemeral account; `settle` and `close_book` schedule commits. A delegated payer holding only its rent cannot commit, so it is topped up from mainnet before the first commit (`scripts/init.mjs`) and whenever it runs low (the agent's top-up job).

Token custody is decided once per listing, in `list_block`:

* **SPL**: token accounts at the program's own PDAs. Local mode, and any build without the `per` feature. In a real rollup this cannot work: the rollup writes only delegated accounts, and these are not. So a deployable build without `per` refuses a validator at `init_config` (`NeedsPrivateBuild`); only the placeholder build, which nobody can deploy, keeps this path for the LiteSVM tests of rollup mode.
* **Ephemeral** (`sealed.rs`, a `per` build in rollup mode): associated token accounts of two custodian PDAs, `["custody", listing, nonce]` for the block and the proceeds and `["custody", book, nonce]` for the escrow, backed by eatas of MagicBlock's ephemeral SPL token program and delegated with the listing; the block is deposited in the instruction that delegates them. The reserve and the bids are in `Bids`, an ephemeral account `open_auction` makes and seals with a permission with no members in one instruction, and `place_bid` refuses a private listing before it exists. `runtime_sealed.rs` runs it in LiteSVM with recorders at the permission program, Hydra and the ephemeral token program, `runtime_espl.rs` against the ephemeral token and delegation programs MagicBlock ships; `scripts/local-e2e.mjs` runs it on a local private rollup of MagicBlock's own validators, and `scripts/agents-e2e.mjs --private` has the agent run it unattended (counts in the README).

  What that run showed about ephemeral tokens, and why the custodians exist: a delegated eata's balance shows in the rollup at its owner's associated token account, if that account exists on mainnet when the rollup first loads it, and ordinary SPL transfers move it there. Only the eata's owner may undelegate it (the program derives the eata from the signer), and the undelegation, a commit, fails in the Magic program when that owner is itself delegated: the rollup takes a delegated payer's commit for a paid one and wants a fee vault the token program does not pass. So the owners are PDAs the rollup never holds, as a wallet is. Undelegating writes the balance into the eata on mainnet (80 bytes: owner, mint, amount, bump), from where the owner withdraws it through the token program's vault for the mint, whose token account is the vault PDA's associated one. The official `ephemeral-rollups-pinocchio` builders disagree with the deployed program on three calls (the delegation's payer must be writable; a withdrawal takes the owner first; a close takes the owner first, signing): rollup-kit's `per::spl` now carries all three.

Bids likewise: `bid_mode::DIRECT` for a sealed book, `bid_mode::COMMIT_REVEAL` for a ledger everyone reads (a private listing refuses it: a lock its bidder chose would show in the escrow's balance). Direct bids on a public ledger are a test configuration: everything in the book is readable there.

### What the private rollup hides, and what it does not

| | Hidden from other wallets | Shown by |
| --- | --- | --- |
| Every bid's price and quantity | yes: they are in `Bids`, sealed in the instruction that makes it (answered as missing to an outsider, to the agent that opened the auction and to a caller with no token, local rollup 11 Dec 2026); the book, which anyone reads, holds only how many bids there are | `runtime_sealed.rs` (the seal call); `local-e2e.mjs` checks it through the door |
| The reserve | **no**: `Bids` holds it sealed, but it is `max(min_px, dump_px(block))` over the listing's `min_px` and `block_qty` and the reference board's reserves and fee, and neither account is sealed. Anyone who reads the board when the auction opens can work it out | `runtime_sealed.rs` (the reserve is that formula over the quote posted) |
| A bid's instruction data | yes: `getTransaction` returns no instructions to another caller (spike 2) | `local-e2e.mjs` |
| That a wallet sent a transaction, and when | **no**: a wallet's rollup signatures are listed to others | spike 2; the app never claims who bid is hidden |
| Token balances (the escrow, a bidder's dollar account) | **no**: they are ordinary token accounts in the rollup, readable through the door by any wallet and by a caller with no token. So every bid locks the same `bid_lock`: the escrow moves by that much per bid and a bidder's account drops by it, which tells how many bids there are and who bid, not at what price or for how much. On the local run (11 Dec) an outsider read the escrow at 1,280 dollars (two locks of 640, for bids costing 330 and 480) and both bidders' accounts at 360 | `local-e2e.mjs` checks it. An eata can carry a permission that hides its balance, but the door then refused every transaction that touched it through another program (round 4 probe), so Broker cannot use one |
| What a bid could have cost at most | **no**: `bid_lock` is on the listing (the agent sets the whole block at the reference price, itself public) | the listing |
| The winner, the clearing price and quantity | **no, once cleared**: the listing holds them and is committed to mainnet as the record of the sale, and the winner's change is paid there. Losing bids are never shown: their entries are zeroed, and `Bids` never leaves the rollup | `local-e2e.mjs` |

## Trust boundaries

| Who | Can | Cannot |
| --- | --- | --- |
| Owner | create, cancel at any time, close | |
| Agent key | list a block, open the auction, slice through the allowed program | sell below `min_px`, exceed `max_slice_qty` or the gap, act after expiry or cancel, send funds anywhere but the vaults |
| Swap program (the configured one) | move the vaults during a slice as the mandate | leave with more than the slice, pay less than the minimum, keep a delegate or authority on a vault |
| Reporter | post reference values inside the caps; top up the fee payer | touch funds. A wrong reference can only set the reserve too low (never below `min_px`) or too high (the block goes unsold and slices follow) |
| Bidder | bid, reveal, claim its refund; work out the reserve from the public reference board | learn the reserve from a refusal (a bid below it is accepted and simply loses), take another's refund, bid before the book is sealed in the private rollup |
| Anyone | clear at the deadline, settle, withdraw, refund others, close an empty book | redirect any payment: destinations are derived from the accounts, not passed in |
| Language model | suggest a form, an auction length and wording | set any number without a rule checking it, or sign anything |
| Admin | pause new exposure, change reporter, swap program, bid mode | stop cancels, clearing, settlement, refunds or payouts; change the validator or the USDC mint |

## The agent

`seller::decide` is a pure function from what the chain says to one next step; `runner.rs` executes it. `rules.rs` holds every number the agent chooses: slices, presets, and at most three auctions per mandate (an auction that sold nothing is run again while one fits before the expiry). `llm.rs` selects Claude or Workers AI. A model can fill in a draft, suggest an allowed auction length and explain a decision. The seller checks the suggested length against the expiry, validates numeric claims in explanations and uses a rule-based fallback on failure. `log.rs` is the decision log. `privy.rs` restricts transaction instructions to Broker and the compute budget program. It verifies the returned message and Ed25519 signature against the configured wallet. A separate message-signing path accepts only a Query Filtering Service challenge for this wallet within 60 seconds of the current time. When configured, a P-256 authorization key signs the request with an expiry of 60 seconds. `api.rs` serves the Worker (token required) and `GET /status` (the mode and, in rollup mode, the fee payer's rollup balance against its floor).

Measuring a token (`depth.rs`, live-tested): the token's pool list (asked every five minutes) names the pools (it carries no composition, whatever the query says); `pools/multi` with `include_composition` gives both sides of the ten largest; the five deepest by dollars are seen as one constant-product pool at the pools' own price (weighted by their dollars), with the dollar side as depth. The reference posted is that price, with the pools' disagreement as its confidence.

Slices need a swap venue that takes the mandate's vaults. `jupiter.rs` requests a Swap V2 build, checks the input and output mints and input quantity, rewrites the swap instruction to use the vaults and rejects other required signers. The older two-request flow remains available for the local mock venue. A live Jupiter transaction remains unverified.

The agent drives both paths. In rollup mode (the private rollup: only the `per` build takes a validator) every key logs in to the rollup's front door for itself, by signing its challenge (`net.rs`); the seller lists in ephemeral custody with `bid_lock` set to the block at the reference price (`rules::bid_lock`), opens with the clearing crank and clears by hand only 30 s after the deadline, settles, withdraws (paying the winner) and closes the book in its two calls; the buyers bid within the lock and claim their refunds on a book they cannot read. The Privy challenge path has been verified against a local HTTP signer. `scripts/agents-e2e.mjs --private` runs it on a local private rollup.

## What has run where

| | LiteSVM | local validator | live API | devnet, rollup, mainnet |
| --- | --- | --- | --- | --- |
| Program, local mode | every instruction, refusals, property test, 65 mutants | whole mandates (client script; agent binary) | | no |
| Program, rollup mode, SPL custody | delegation against the real delegation program; commits against a mock Magic program | no | | no |
| Program, `per` build, private path | listing, delegation, seal, crank, bids, settlement, withdrawal, close, retries and release forms against recorders; the ephemeral token and delegation programs MagicBlock ships for the deposit and delegation; 53 mutants | | | local private rollup of MagicBlock's validators: the whole sale, with and without the crank, and driven by the agent. Devnet and the TEE endpoint: no |
| TypeScript client | byte-for-byte fixtures, SPL and private path | 26 transactions | | the private path's builders on the local private rollup |
| Agent: seller and buyers | pure rules and builders | unattended run with made-up market data | measurement and trades on BONK's pools | no |
| Agent: private rollup | builders byte-for-byte against the `per` build's fixture; lock and crank rules | | | the seller and two buyers unattended on a local private rollup (`agents-e2e.mjs --private`) |
| Agent integrations | house rules, Jupiter and model response checks | local signer verifies P-256 authorization, Ed25519 signatures and login | no external provider calls in these checks | no |
| Worker | handler tests with the outside world injected | | token, pools, chart through the handler | not deployed |
| Web app | view-model tests; attribution check | production build, route checks, screenshots and signed browser flow (fixtures) | | not deployed |

## Open

1. The private path on MagicBlock's TEE endpoint (devnet): it ran end to end only on a local private rollup, where the operator's own port is open.
2. A loser that takes its dollars out of the rollup before claiming its refund cannot be refunded there until it brings an eata back, and the book cannot close until then (the agent's book rent waits; nobody else's money does).
3. Each delegation costs 3,000,000 lamports at undelegation (the delegation program's fee, measured locally), five a private listing. Fewer delegated accounts per listing would cost less.
4. The sealed bids, their permission and the crank keep their ephemeral rent in the rollup (68,160 lamports an auction, local).
5. Jupiter through a program-signed route with vault accounts.
6. Confirm Privy plan support and exercise the configured wallet policy, authorization key, private login and signed transaction through the live provider.
7. Whether CoinGecko accepts reference values in rollup accounts and a 24 hour decision log for hackathon entries.
8. `close_mandate`, and in SPL custody `settle`, need the recipient's associated token accounts to exist; the app creates the owner's and bidders create their own. In the private rollup the winner's are needed only on mainnet, when `withdraw_listing` pays it, and anyone may open them.
9. An outsider can still freeze a private listing, and the mandate with it, through the ephemeral token program, which takes any payer for a permission on, or a delegation of, another owner's eata: in the window after `settle`, and through the escrow's permission (README, "Not verified"). Broker cannot undo either, even an eata delegated back to the rollup's own validator: the rollup keeps its associated account as the first undelegation left it and refuses the release form. This round closed the windows before the rollup has the block.
10. A delegated account's own permission can be blocked by funding its address (rollup-kit's open item): Broker keeps nothing secret in a delegated account any more.
