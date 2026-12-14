# Broker: architecture

```
Browser (static Next.js site, a Wallet Standard wallet on devnet)
   --> its own origin only: POST /rpc and /v1/* on the Worker
Worker (Cloudflare; holds no key that can sign)
   /rpc        --> Solana devnet RPC: a short list of reads, and transactions only when they call Broker
   /v1/*       --> the two agents on the VM: status, markets, activity, decisions, report, trail, faucet
   /v1/market  --> CoinGecko's onchain API (holds the key): mainnet JUP and PRCL depth for the planner page, a plan only
   cron        --> both agents' /status every five minutes (the heartbeat)
Owner's wallet --> Solana: create_mandate, cancel_mandate, close_mandate
Seller agent (Rust; agent key, reporter key)
   --> Solana: list_block, post_ref, open_auction, clear, settle, claim_refund, withdraw_listing, close_book
   --> Solana: slice_swap --the mandate account signs--> Orca's Whirlpool program
   reads the Whirlpool pools on chain     SQLite decision log     GET /status
House agent (Rust; house key) --> Solana: place_bid, reveal_bid
Faucet (the house process; faucet key) --> Solana: one starter kit transaction per address
```

This is the single-ledger devnet instance: `Config.validator` is all zeros and no MagicBlock call is made. It has run on devnet since 14 Dec 2026: the program `7GCzW4qVR6PHfD5h7SeNJN7qcseaVPBnc12ER7FPM55D`, the two agents on a VM and the Worker on `broker.ansht.in` (README, "Deployed state"). The routes are in `worker/CONTRACT.md` and `agent/API.md`.

The program also has a rollup mode with private bids on a MagicBlock private rollup ("Modes and custody" below). Deployable builds refuse it. Wherever this document says "mainnet" it means the base Solana ledger as opposed to the rollup; for the hosted instance that ledger is devnet. In rollup mode the picture differs in three places: the agent sends `delegate_listing` on the base ledger and `post_ref`, `open_auction` and `settle` to the rollup, a Hydra crank or anyone sends `clear`, and the reporter key tops up the program's fee payer.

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

With `Config.validator` all zeros, one ledger runs every instruction and the reference board persists as an ordinary account. The seller needs `BROKER_VENUE` in this mode. `orca` (the hosted instance) reads Orca's Whirlpool pools on chain and slices through the Whirlpool program. `fixture` (the local scripts) reads synthetic prices from a test server's `/v1/fixtures`, which the deployed Worker does not serve. On a rollup, with no venue named, the seller verifies its own and the reporter's RPC identities against the validator and then reads CoinGecko through `WORKER_URL/v1/cg`, a proxy the Worker no longer has: that reader is kept for the private path and reaches nothing in this build.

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
| Language model (not configured in this build: the rules write every sentence) | when a key is set, suggest a form, an auction length and wording | set any number without a rule checking it, or sign anything |
| Worker | forward listed RPC reads and transactions that call Broker; proxy the agents' answers; hold the CoinGecko key and the service token | sign anything; change a proxied answer; forward a transaction that does not call Broker |
| House agent | bid on the hosted seller's listings at the pool's price for the whole block plus 0.5%, reveal, hold what it wins up to its inventory cap | win below the reserve; see other bids before the deadline (they are hashes) |
| Faucet | send one starter kit of test tokens per address, within its hourly and daily caps | touch a mandate, a listing or a bid |
| Admin | pause new exposure, change reporter, swap program, bid mode | stop cancels, clearing, settlement, refunds or payouts; change the validator or the USDC mint |

## The agent

`seller::decide` is a pure function from what the chain says to one next step; `runner.rs` executes it. `rules.rs` holds every number the agent chooses: slices, auction lengths, and at most three auctions per mandate (an auction that sold nothing is run again while one fits before the expiry). `log.rs` is the decision log. `api.rs` serves the Worker: `/status`, `/markets`, the decisions, the report and the trail.

Measuring a token on devnet (`orca.rs`): the agent decodes the token's Whirlpool account (653 bytes) and takes the virtual reserves at the current price, `L·2^64/√P` and `L·√P/2^64`, as one constant-product pool with the pool's fee. That gives the reference price it posts, the price for selling the whole block at once, and a slice's impact. Net buying is read from the pool's own transactions of the last 300 seconds: for each, the change in the pool's two vault balances. A slice is not quoted from that estimate, which is too high once a swap crosses a tick where liquidity ends. `walk.rs` ports the Whirlpool program's swap arithmetic and walks the initialized ticks of the three tick arrays the swap names; its tests reproduce what the dumped program paid in LiteSVM for 16 swaps on the captured pool (`agent/tests/fixtures/orca/walk.json`). A slice that would run past those arrays is refused. The swap route for a slice is built from the same account: the mandate as token authority, the pool, the mandate's two vaults, the pool's two vaults, three tick arrays and the oracle address. `programs/broker/tests/runtime_orca.rs` proves that route in LiteSVM against the Whirlpool program and a pool captured from devnet, and the agent's unit tests reproduce its instruction byte for byte from `tests/fixtures/orca/slice.json`.

What the hosted agent will spend is bounded, because anyone can name it in a mandate (`caps.rs`): listings out at once, listings per day, a minimum mandate size, and a SOL reserve that only winding down may spend. A step that fails backs off from 15 seconds to 15 minutes per mandate and kind of step (`backoff.rs`), every send is simulated first, and a refund that cannot be paid is logged and skipped so the rest of the book's refunds go on. Before `settle` pays a winner the same transaction creates the winner's two token accounts if they are missing. `trail.rs` builds a mandate's transaction history from chain reads alone, for the report's table.

A transaction has landed for the agent only when the cluster reports it `confirmed`, the level at which the agent reads accounts and simulates (`net.rs`). A slice's proceeds are the change of the mandate's quote vault in the slice's own transaction, read with `getTransaction`. The report takes each slice fill's amount from there and marks the fill `chain`; an auction fill is marked `log`, and its row holds the listing account's own count. Both rules date from commit `ad176fe` (14 Dec 2026). The build before it took the first status the RPC reported, `processed`, as landed. That is why the first live slice was logged with proceeds of 0 and why the first `open_auction` of both its mandates was refused in simulation (README, "The journey on devnet", last notes).

The house (`bidder.rs`, `house_api.rs`) bids only on listings of mandates whose agent is `HOUSE_AGENT`, saves each sealed bid's opening encrypted in its SQLite file before it commits, and reveals in the window. The faucet (`faucet.rs`) is the same process: one kit per address, with hourly and daily caps counted in SQLite before anything is sent.

Keys are files only their owner can read, or for tests a value in the environment (`<ROLE>_KEYPAIR_FILE`, `<ROLE>_KEYPAIR_JSON`). `privy.rs` can use a Privy server wallet as the agent key instead: it restricts transaction instructions to Broker and the compute budget program, verifies the returned message and Ed25519 signature against the configured wallet, and accepts only a Query Filtering Service challenge for this wallet within 60 seconds for message signing. It has been verified against a local HTTP signer only.

Kept in the binary and not used by the hosted instance: `llm.rs` (Claude or a model hosted by Cloudflare can fill in a draft, suggest an allowed auction length and explain a decision; the seller checks the length against the expiry, validates numeric claims and falls back to the rule's sentence; no key is set, so the rules write everything); `depth.rs` and the CoinGecko reader for rollup mode (the token's pool list names the pools, `pools/multi` with `include_composition` gives both sides of the ten largest, and the five deepest by dollars are seen as one constant-product pool at the pools' own price; live-tested on 12 Dec 2026); and `jupiter.rs` (a Swap V2 build rewritten to use the vaults; a live Jupiter transaction remains unverified).

In rollup mode (the private rollup: only the `per` build takes a validator) every key logs in to the rollup's front door for itself, by signing its challenge (`net.rs`); the seller lists in ephemeral custody with `bid_lock` set to the block at the reference price (`rules::bid_lock`), opens with the clearing crank and clears by hand only 30 s after the deadline, settles, withdraws (paying the winner) and closes the book in its two calls; the buyers bid within the lock and claim their refunds on a book they cannot read. `scripts/agents-e2e.mjs --private` runs it on a local private rollup.

## What has run where

As of 14 Dec 2026, 18:37 UTC, after the bring-up of that day, the fix deployed at 16:30 and about 16:35 UTC, and the planner page deployed at 18:13 UTC. Counts and dates are in the README, "What is verified and what is not", and the transactions in its "The journey on devnet".

| | LiteSVM | local validator | devnet | a deployed service |
| --- | --- | --- | --- | --- |
| Program, single ledger | every instruction, refusals, the property test, the mutation runs of 11 Dec | whole mandates with a mock swap venue (client script; agent binary) | the 13 Dec rehearsal on the first instance: test mints of its own, a mock swap program, prices set by the script. The second instance (devUSDC, Whirlpool), deployed 14 Dec: three mandates. The journey's has 17 transactions, with an auction of three bids and one slice. The two made on the site by a recording script have 10 each and sold whole at auction | the second instance is the one the hosted agents and the site use |
| `slice_swap` through Orca | the Whirlpool program and a pool captured from devnet on 14 Dec | no | one slice of 0.201988162 devSAMO in Orca's devSAMO/devUSDC pool, 14 Dec. No second slice, no devTMAC | that slice was sent by the hosted seller agent |
| Program, rollup mode, SPL custody | delegation against the real delegation program; commits against a mock Magic program | no | no | no |
| Program, `per` build, private path | listing, delegation, seal, crank, bids, settlement, withdrawal, close, retries and release forms against recorders; the ephemeral token and delegation programs MagicBlock ships for the deposit and delegation | a local private rollup of MagicBlock's validators: the whole sale, with and without the crank, and driven by the agent | no, and not the TEE endpoint | disabled in deployable builds |
| TypeScript client | byte-for-byte fixtures, SPL and private path; the Orca route against the program test's record | 26 transactions | the Orca client by read-only simulation; the setup script's `--check`; on 14 Dec the setup script's `--send` (nine transactions) and the journey script's `--send` (once) | the journey script read the hosted agents' status, report, decisions and trail through the site. It sent its transactions to the RPC endpoints, not through the site's `/rpc` |
| Agent: seller, house, faucet | pure rules and builders; the Orca reader and route on the captured pool | unattended runs with made-up market data (11 and 13 Dec, before the hosted-run changes) | read-only Orca reads (`live_orca.rs`) | two systemd units since about 14:55 UTC on 14 Dec: build `ab4ae4b` until 16:30 UTC, build `ad176fe` since. The old build worked two mandates: the journey's from listing to slice, where the house bid, revealed and was refunded, and one that the house won whole. It logged the one slice's proceeds as 0 and failed the first `open_auction` of both. The new build fixes both and has worked one mandate, which the house won whole: its auction opened at the first attempt, and no slice has run on it. The faucet has sent two kits, both to a recording script's wallets |
| Agent integrations | Jupiter and model response checks; the Privy signer against a local HTTP server | | the CoinGecko reader against the real API (12 Dec) | no call to Jupiter, Privy or a model provider has been made |
| Worker | handler tests with the outside world injected | | | on `broker.ansht.in` since about 15:00 UTC on 14 Dec: version `4e894756-efea-4e3d-a8a2-8e30417d5103` until about 16:35 UTC, version `9d885255-9832-4ba3-abde-8021121a9fef` until 18:13 UTC, version `a091d057-a1ad-4510-8cb0-7c44877f5f7b` since (the last id and time are the operator's record). `verify.mjs` passed 9 of 9 from outside against the first version and again against the third at 18:15 UTC (the operator's record): its reads, its refusals and its proxied routes. Each of the first two versions forwarded one signed `create_mandate` and one signed `close_mandate` through `/rpc`, from a recording script's browser wallet. `/v1/market` answered with the CoinGecko reading for JUP and for PRCL at 18:29 and 18:30 UTC |
| Web app | view-model tests; attribution check | | | served by that Worker. Its five pages loaded in headless Chrome with no wallet between 18:30 and 18:41 UTC on 14 Dec, on the version with the planner (the README's screenshots: the overview and the planner are from 18:30 UTC, the other three from the version before). The planner showed a plan worked out from CoinGecko's live reading for JUP. A static build was walked against canned replies, the planner's four scenes among them, with signed create, cancel and close. On the live site a recording script's wallet, injected into headless Chrome, has twice taken a starter kit and signed create and close. No person and no real wallet extension has used it |

## Open

1. On the hosted devnet instance: a slice on the fixed agent build. The old build logged 0 for a swap that paid 0.002023 devUSDC, which hid the report page's price comparison until 14 Dec, about 16:35 UTC. The fix is deployed and no slice has run since. Also open: a mandate created from the site by a person with a real wallet extension (a script's browser wallet has done it twice, with a starter kit each time); a second run of `real-journey.mjs --send`; a script that sends `set_config`, so that the pause flag can be used (runbook, "Hosted devnet instance").
2. A bid form on the site, and a language model behind the form draft and the explanations. Neither is in this build.
3. A Whirlpool pool on a local validator, so that Chrome can again be tested against a validator with the Rust agents.

The private path, and code the devnet instance does not use:

1. The private path on MagicBlock's TEE endpoint (devnet): it ran end to end only on a local private rollup, where the operator's own port is open.
2. A loser that takes its dollars out of the rollup before claiming its refund cannot be refunded there until it brings an eata back, and the book cannot close until then (the agent's book rent waits; nobody else's money does).
3. Each delegation costs 3,000,000 lamports at undelegation (the delegation program's fee, measured locally), five a private listing. Fewer delegated accounts per listing would cost less.
4. The sealed bids, their permission and the crank keep their ephemeral rent in the rollup (68,160 lamports an auction, local).
5. Jupiter through a program-signed route with vault accounts.
6. Confirm Privy plan support and exercise the configured wallet policy, authorization key, private login and signed transaction through the live provider.
7. Whether CoinGecko accepts reference values in rollup accounts and a 24 hour decision log for hackathon entries.
8. `close_mandate` needs the owner's associated token accounts to exist; the app creates them. In SPL custody `settle` needs the winner's, which the agent's transaction creates first, and a refund needs the loser's own account for the quote token. In the private rollup the winner's are needed only on mainnet, when `withdraw_listing` pays it, and anyone may open them.
9. An outsider can still freeze a private listing, and the mandate with it, through the ephemeral token program, which takes any payer for a permission on, or a delegation of, another owner's eata: in the window after `settle`, and through the escrow's permission (README, "The private rollup path"). Broker cannot undo either, even an eata delegated back to the rollup's own validator: the rollup keeps its associated account as the first undelegation left it and refuses the release form. This round closed the windows before the rollup has the block.
10. A delegated account's own permission can be blocked by funding its address (rollup-kit's open item): Broker keeps nothing secret in a delegated account any more.
