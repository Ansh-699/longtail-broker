# Broker: architecture

```
Browser (Next.js, Privy embedded wallet) --> mainnet: create / cancel / close mandate
Rust agent --Privy wallet (policy: this program only)--> mainnet: list_block, delegate_listing, slice_swap
           --> rollup: post_ref, open_auction, settle     SQLite decision log     language model (words only)
Buyer agents and the house (local keys) --> rollup: place_bid, reveal_bid, claim_refund
Crank (private rollup) or anyone --> clear
Worker --> CoinGecko (holds the key); parse, decisions and report proxied to the agent
```

## Accounts

Prices are USDC atoms per 1e9 token atoms (`PX_SCALE`). Sizes are asserted at compile time and mirrored in `clients/broker/src/accounts.ts`.

| Account | Seeds | Size | Layer |
| --- | --- | --- | --- |
| `Config` | `"config"` | 256 | mainnet |
| `Payer` | `"payer"` | 24 | delegated in rollup mode |
| `Mandate` | `"mandate", owner, id u64` | 256 | mainnet, never delegated |
| vaults | `"vault", mandate, mint` | token accounts | mainnet |
| `Listing` | `"listing", mandate, n u32` | 224 | delegated for the auction |
| `Book` | `"book", listing` | 1,664 | delegated; sealed in the private rollup |
| block, proceeds, escrow | `"block"` / `"proceeds"` / `"escrow"`, listing | token accounts | with the listing (SPL custody) |
| `RefBoard` | `"ref"` | 1,424 | rollup only (ephemeral) |

`Mandate.status`: Open, Listed, Working, Cancelled, Closed. `Listing.status`: Open, Cleared, Unsold, Settled.

## Instructions

| Op | Name | Layer | Signer | Checks |
| --- | --- | --- | --- | --- |
| 0, 1 | `init_config`, `set_config` | mainnet | admin | bid mode and reveal window valid; validator and USDC mint fixed at init |
| 2 | `create_mandate` | mainnet | owner | `min_px > 0`, expiry within 30 days, classic SPL mints, not paused |
| 3 | `cancel_mandate` | mainnet | owner | always available, also when paused |
| 4 | `close_mandate` | mainnet | owner; anyone after expiry | no block out; pays only the owner's associated token accounts |
| 5 | `list_block` | mainnet | agent | Open or Working, before expiry, block within what is left, auction can clear before expiry and within 24 h |
| 6 | `delegate_listing` | mainnet | agent | auction not opened; a check only in local mode |
| 7, 8 | `init_ref`, `post_ref` | rollup | reporter | the kit's `check_post` with 5% confidence and a move cap; a slot changes token only when stale |
| 9 | `open_auction` | rollup | agent | reference at most 120 s old; reserve `max(min_px, dump_px(block))` |
| 10 | `place_bid` | rollup | bidder | before the deadline, one bid each, at or above `min_px` and a sixteenth of the block; locks the full cost |
| 17 | `reveal_bid` | rollup | anyone with the opening | commit-and-reveal only, between the deadline and the end of the reveal window; hash, minimums and lock must fit |
| 11 | `clear` | rollup | anyone | from the deadline (or reveal end); cancelled or expired mandates clear unsold |
| 12 | `settle` | rollup | anyone | pays only the winner's own accounts; commits and undelegates with action 14; repeatable after 60 s if the commit did not land |
| 13 | `claim_refund` | rollup | anyone | after clearing; paid to the bidder |
| 14 | `withdraw_listing` | mainnet | anyone, or the action | settled or unsold; idempotent |
| 15 | `slice_swap` | mainnet | agent | Working, before expiry, within `max_slice_qty` and what is left, gap respected, the configured swap program; vaults checked afterwards |
| 16 | `close_book` | rollup then mainnet | anyone | cleared and empty |

```
dump_px(q) = r_usdc*q/(r_token+q) * (10000-fee_bps)/10000 * PX_SCALE / q     (each division rounded down)
cost(q,px) = ceil(q*px/PX_SCALE)                                             (the seller is never paid less than the price)
clear:   best = highest px >= reserve, earliest wins ties; clear_qty = min(best.qty, block_qty)
settle:  block -> winner : clear_qty ; escrow -> proceeds : cost(clear_qty, clear_px) ; escrow -> winner : the rest of its lock
slice:   vault_t fell by exactly qty  and  vault_usdc rose by >= qty*min_px/PX_SCALE  and  no delegate or new authority on either vault
```

Invariant, tested after every step of the property test: `vault + block out + sold == qty_total`; the USDC vault holds exactly the mandate's proceeds; every escrow holds exactly its book's locks; proceeds are at or above `sold * min_px`.

## Modes and custody

`Config.validator` all zeros is **local mode**: no MagicBlock call, the reference board is an ordinary account, one ledger runs every instruction. This is what LiteSVM runs and what works today.

**Rollup mode** delegates the payer, each listing and its book; the reference board is an ephemeral account; `settle` and `close_book` schedule commits.

Token custody is one small module (`listing.rs`, `custody`) with two implementations:

* **SPL**: token accounts at the program's own PDAs. Used in local mode and in every test.
* **Ephemeral** (`sealed.rs`, cargo feature `per`): ephemeral token accounts that can enter the private rollup, with the book sealed by a permission with no members and `clear` scheduled on a Hydra crank. Compiles; has never run. Its header lists every assumption the devnet spike has to prove.

Bids likewise: `bid_mode::DIRECT` for a book only the program reads, `bid_mode::COMMIT_REVEAL` for a ledger everyone reads. If the private rollup fails its spike the product still works, with commit and reveal on an ordinary rollup or on mainnet.

## Trust boundaries

| Who | Can | Cannot |
| --- | --- | --- |
| Owner | create, cancel at any time, close | |
| Agent key | list a block, open the auction, slice through the allowed program | sell below `min_px`, exceed `max_slice_qty` or the gap, act after expiry or cancel, send funds anywhere but the vaults |
| Swap program (the configured one) | move the vaults during a slice as the mandate | leave with more than the slice, pay less than the minimum, keep a delegate or authority on a vault |
| Reporter | post reference values inside the caps | touch funds. A wrong reference can only set the reserve too low (never below `min_px`) or too high (the block goes unsold and slices follow) |
| Bidder | bid, reveal, claim its refund | probe the reserve (a bid below it is accepted and simply loses), take another's refund |
| Anyone | clear at the deadline, settle, withdraw, refund others, close an empty book | redirect any payment: destinations are derived from the accounts, not passed in |
| Language model | suggest a form, an auction length and wording | set any number without a rule checking it, or sign anything |
| Admin | pause new exposure, change reporter, swap program, bid mode | stop cancels, clearing, settlement, refunds or payouts; change the validator or the USDC mint |

## The agent

`seller::decide` is a pure function from what the chain says to one next step; `runner.rs` executes it. `rules.rs` holds every number the agent chooses. `llm.rs` puts the model behind a trait with three guarded uses: `validate` on the parsed form, `choose_preset` on the auction length, `grounded` on every reason (a number the rules did not use sends the text back to the rule's own sentence). `log.rs` is the decision log. `privy.rs` refuses to request a signature for anything but this program and the compute budget, and refuses to send bytes that are not the message it built.

Slices need a swap venue that takes the mandate's vaults. `jupiter.rs` rewrites Jupiter's swap instruction (built for a wallet's associated token accounts) to use the vaults, and refuses a route that needs any signature other than the mandate's. Unproven until mainnet.

## What has run where

| | LiteSVM | local validator | devnet, rollup, mainnet |
| --- | --- | --- | --- |
| Program, local mode | every instruction, refusals, property test | a whole mandate, twice (client script; agent binary) | no |
| Program, rollup mode | delegation against the real delegation program; commits against a mock Magic program | no | no |
| Program, `per` build | compiles; local suites pass | no | no |
| TypeScript client | byte-for-byte fixture | 26 transactions | no |
| Agent: seller and buyers | pure rules and builders | unattended run with made-up market data | no |
| Agent: house, rollup mode, real CoinGecko, Jupiter, Privy, Workers AI | pure parts only | no | no |
| Worker | handler tests with the outside world injected | no | not deployed |
| Web app | view-model and transaction tests; type check | no | no |

## Open

1. Spike 2 (sealed account and tokens in the private rollup). Until it passes: local mode or an ordinary rollup, commit and reveal.
2. Whether a post-undelegation action runs as encoded here (`kit_gaps.rs`), and what funds its escrow.
3. Jupiter through a program-signed route with vault accounts.
4. Privy server wallet policies on the plan in use; owner-keyed wallets need an authorization signature that is not built.
5. Whether CoinGecko accepts reference values in rollup accounts and a 24 hour decision log for hackathon entries.
6. `close_mandate` and `settle` need the recipient's associated token accounts to exist; the app creates the owner's, bidders create their own.
