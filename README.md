# Broker

An agent that sells a block of a thinly traded Solana token without dumping it. The owner moves tokens into a vault and states limits: a minimum price, a largest slice, a deadline. The agent offers the whole block in a sealed-bid auction, settles with the winner, relists if nobody met the reserve, then works what is left into the market's own buying in small slices. A report sets the price it achieved against what dumping everything at once was estimated to fetch.

Long Tail hackathon, AI Agents track. A Pinocchio program, a Rust agent, a MagicBlock rollup, Privy, CoinGecko's onchain data, a Cloudflare Worker and a Next.js app, built on [rollup-kit](../rollup-kit).

**The agent cannot take the tokens.** The program, not the agent, enforces every limit: no sale below the owner's minimum price (at clearing and on every slice), no slice larger or sooner than the owner allowed, nothing after expiry, and the owner can cancel at any time. Tokens and proceeds only ever sit in the mandate's vaults, and only `close_mandate` pays out, to the owner. The language model writes words and never holds a key.

## Screenshots

All three show **fixture data**: account bytes the program wrote in a LiteSVM run, and invented token, market and decision data served by `scripts/fixture-server.mjs`. None of it is CoinGecko data. Taken headless (`google-chrome --headless --screenshot --window-size=1440,900`) of the production build.

| | |
| --- | --- |
| ![New mandate: the form and the market panel](docs/screenshots/new-mandate.png) | **New mandate** (fixture data). A sentence becomes the form the owner signs; beside it, the pools as one pool and what dumping now would return. |
| ![A mandate: progress, the auction result and the agent's decisions](docs/screenshots/mandate.png) | **Mandate** (fixture data). Sold in the auction, sold in slices, what is left; every decision as a card with its rule and transaction. |
| ![The report: achieved price against the dump estimate, with the market line](docs/screenshots/report.png) | **Report** (fixture data). Achieved average price against the dump estimate; each sale against the market (the deepest pool's 15-minute closes) and the estimate. |

## What is verified and what is not

Nothing has touched devnet or mainnet: there are no deploy keys. "Verified" means a command in this README ran and passed on the date given; "local" means on this machine. Counts are from 10 Dec 2026. "The local rollup" is MagicBlock's own software run on this machine through `rollup-kit/scripts/local-rollup.sh`: a Solana test validator carrying MagicBlock's delegation, permission, Hydra and ephemeral SPL token programs, the rollup validator (`@magicblock-labs/ephemeral-validator` 2.0.3), its query filtering service (the private rollup's token-gated front door) and, when asked, Hydra's crank runner. Every rollup number here is local, not devnet.

| Claim | How it was checked |
| --- | --- |
| The program builds for SBF, with and without the private-rollup feature | `pnpm build:program`, and the `per` build below (cargo-build-sbf 4.5.0, platform-tools v1.57; Equinox pins 4.1.0 and v1.54, not tried here) |
| Every instruction works and refuses what it should, in local mode | `REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests`: **104 passed** (39 auction, 17 mandate, 16 slice, 15 rollup, 1 property, 2 fixture, 14 unit) |
| Rollup mode is well formed, against the **real** delegation program | 3 of the 15 `runtime_rollup` tests delegate the payer, a listing and a book with the real binary (from MagicBlock's validator package; `REQUIRE_REAL_DLP=1` fails rather than skips without it). Commits and the follow-up action go to rollup-kit's mock Magic program and are byte-compared with the official crate |
| **The private path runs on the local rollup**, end to end | `LOCAL_ROLLUP_PRIVATE=1 ../rollup-kit/scripts/local-rollup.sh ... -- node scripts/local-e2e.mjs ... --send`: **49 of 49** checks; with Hydra's crank runner (`LOCAL_ROLLUP_CRANKER=1`, `--crank`) **51 of 51**, the crank clearing 1.16 s after the deadline (1.95 s on a loaded machine; it is scheduled for 1 s after). Fresh wallets to final balances, every rollup transaction through the query filtering service with the sender's login token: bidders' dollars into the rollup through MagicBlock's ephemeral token program, a bid refused before the seal, a sealed book that no other wallet, not even the agent that opened it, can read, nor a bid from its transaction, clearing, settlement, refunds, the listing and its token accounts back on mainnet, `withdraw_listing` and its replay, the book's two-step close, a slice, everyone's tokens back in their wallets, every balance to the atom. The first runs stopped at the eata delegation, at settlement and at the book's close, and probes of the token program with plain wallets found three more mismatches; each fix is its own commit (see "What the local rollup settled"). Numbers in `docs/cost.md` |
| The private path's account checks | `runtime_sealed.rs` against the `per` build: **13 passed**. Listing in ephemeral custody (the associated token program really runs), delegation of the listing, the book and three eatas (once against the real delegation program), the seal before the reserve, the Hydra crank or none, a bid refused on an unsealed book, settlement, refunds, the withdrawal from the eatas, the book's two-step close, a relist, and the refusal of any token account, eata, mint or custodian that is not the listing's or the book's own wherever the mandate or a custodian signs for it (one test sends `withdraw_listing`, `settle` and `close_book` with every account in turn replaced by 32 others). The permission program, Hydra and the ephemeral token program are **recorders** here: every call is compared with the encoding the deployed programs took on the local rollup |
| The local suites hold for the `per` build | `SBF_OUT_DIR=$PWD/target/deploy-per REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests,per`: **100 passed** |
| The money adds up over random histories | `runtime_property`: 8 seeded walks of 500 steps (direct and commit-and-reveal bids, hostile callers, a dishonest swap venue); tokens and USDC accounted to the atom after every step |
| The program's rules are tested, not just present | `python3 scripts/mutate.py`: **60 of 60** one-rule mutations of the default build (drop a check, widen a comparison, round the other way), each built for SBF and run against the suites, make a test fail. `python3 scripts/mutate.py --per`: **21 of 21** mutations of the private path, re-run after the local rollup changed it (its first run, before the rollup, left one alive and a test was added) |
| The TypeScript client matches the program byte for byte, SPL and private path | `pnpm test`: the client rebuilds one accepted instruction of every opcode (`fixtures/broker.json`) and every private-path instruction and ephemeral-token call the `per` build made (`fixtures/private.json`); both fixtures fail their Rust test when stale |
| The client, the Worker and the web view-model | `pnpm test`: **59 passed**, 3 skipped (the Worker's live tests) |
| CoinGecko's shapes are the ones the code reads | Live, with the key: `cargo test --test live -- --ignored` in `agent/` (**2 passed**) and `COINGECKO_LIVE=1 pnpm vitest run worker/test/live.test.ts` (**3 passed**), about 25 calls in all. They found two real faults, fixed (see "How CoinGecko API is used") |
| The agent's rules, form validation, log, report, measurement, polling plan, top-up status and instruction builders | `cargo test` in `agent/`: **75 passed**; `cargo clippy --all-targets -- -D warnings` clean |
| The app builds, serves and attributes CoinGecko | `next build` and `next start` against the fixture server; `bash scripts/smoke-web.sh`: **7 of 7** routes with the right status and both attribution links. `web/features/attribution.test.ts` fails if a page that shows CoinGecko data lacks them |
| No key in the client bundle | the grep in "Verification": no server secret's name, no CoinGecko host or header, no key-shaped value |
| A whole mandate on a local validator, local mode | `node scripts/devnet-e2e.mjs ... --send` on solana-test-validator: 26 transactions through the client, **11 of 11** checks, every balance to the atom (run again on 10 Dec after the private path's fixes, same result); on the same ledger `cargo test --test local_validator -- --ignored` in `agent/`: 1 passed. `node scripts/agents-e2e.mjs` on a fresh ledger: the agent binary and two buyer processes ran a mandate unattended against made-up market data, **13 of 13** (listed, opened, cleared, settled, withdrawn, book closed, two slices, the log and the report). Its first run on this round's code failed: the seller refused to start because its polling plan was over the paid plan's monthly calls; fixed by refreshing the pool list every five minutes |

Not verified:

* **Devnet and MagicBlock's TEE endpoint.** Every rollup fact here is from the local rollup. Its own port is open, and the run uses it to check the sealed book and to read failed transactions' logs; on the TEE endpoint that port is inside the enclave, so nothing here shows that the operator cannot read the book. Devnet's commit fees and sponsorship limits, latencies and program versions may differ.
* The agent's fee payer top-up job against a rollup: the same instruction sent from JavaScript reached the payer in the local rollup about 250 ms after it confirmed on mainnet; the agent's Rust job ran only against a JSON-RPC stand-in, and `scripts/init.mjs` only as a dry run.
* Token balances in the private rollup are **not hidden**, measured: through the front door any wallet, and a caller with no token, read the escrow's 810 dollars (both bids' locks) and a bidder's 670 left after his 330 lock. A bid's lock is its exact cost, so a watcher of balances learns `px * qty`. Who bid is not hidden either (an outsider listed the bidder's rollup signatures). Nor is the reserve: the book holds it sealed, but it is `max(min_px, dump_px(block))` over the listing and the reference board, and neither is sealed, so anyone who reads the board when the auction opens can work it out. The app says all three.
* The default build in rollup mode (SPL custody) never ran on a rollup and cannot work there: its token accounts are ordinary mainnet accounts, which the rollup does not write. The rollup path is the `per` build.
* Not done on the private path: a listing's three eatas stay on mainnet with their rent (4,343,040 lamports); tokens a stranger sends to the escrow in the rollup end in its eata, which nothing withdraws; and a winner that takes its token account back out of the rollup after bidding blocks `settle`, which pays it only there (its own lock waits in the escrow with the block).
* The agent against Jupiter, Privy and Workers AI; the house buyer's loop; the agent driving the private path (the scripts do).
* The Worker deployed; the app deployed or signed in through Privy (Solana login is switched off in the Privy dashboard).
* CI (`.github/workflows/ci.yml`): there is no remote, so it has never run.

## Built from 1 Dec 2026

Everything in this repository was written in the hackathon window: the first commit is from 9 Dec 2026 and `git log` shows each step. That covers the program and its tests, the TypeScript client, the agent, the Worker, the app and the scripts. It is built on rollup-kit (`../rollup-kit`), written in the same window and, as its README says, extracted from the author's earlier Equinox v2.

## Setup

From a clean clone, with rollup-kit beside this repository (the path dependencies point at `../rollup-kit`):

```sh
# Tools: Rust stable; the Agave toolchain (cargo-build-sbf 4.5.0 here; toolchain/runtime.env); Node 24.10+; pnpm 10;
# libsqlite3 (the agent links it); google-chrome only for screenshots.
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"
export CARGO_INCREMENTAL=0          # and CARGO_TARGET_DIR=<a shared directory> if you like

(cd ../rollup-kit && pnpm install)  # builds rollup-kit-web's dist/
pnpm install
(cd web && pnpm install)            # about 1.1 GB of node_modules

# MagicBlock's validator package carries the real delegation program the rollup tests load
npm install --global @magicblock-labs/ephemeral-validator@2.0.3

# Program: the default build and the private-rollup build
pnpm build:program && pnpm build:mock-swap
cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint,per --sbf-out-dir target/deploy-per
cp target/deploy/mock_swap.so target/deploy-per/

# Tests
REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests                                              # 104
SBF_OUT_DIR=$PWD/target/deploy-per REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests,per        # 100
pnpm test && pnpm typecheck                                                                                   # 59, 3 skipped
(cd agent && cargo test && cargo clippy --all-targets -- -D warnings)                                         # 75
(cd web && pnpm typecheck)
```

Without `BROKER_PROGRAM_ID` the program is built for the placeholder `7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw`, which LiteSVM and a local validator load at any address. A deployable build is `BROKER_PROGRAM_ID=<base58> pnpm build:program`. `.env.example` names every variable, with no values. `docs/runbook.md` covers deploying, initialising (`scripts/init.mjs`), watching and recovering.

### The app, with no chain or services

```sh
node scripts/fixture-server.mjs --port 8788 &          # fixture JSON-RPC and Worker routes
cd web
NEXT_TELEMETRY_DISABLED=1 NEXT_PUBLIC_BROKER_PROGRAM_ID=7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw \
NEXT_PUBLIC_WORKER_URL=http://127.0.0.1:8788 NEXT_PUBLIC_L1_RPC_URL=http://127.0.0.1:8788/rpc \
NEXT_PUBLIC_USDC_MINT=CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8 NEXT_PUBLIC_AGENT_ADDRESS=8SFqwqnq4whPhs8icwHA2hQg3hUoN1qrCLK1SBx3WKwe \
NEXT_PUBLIC_CLUSTER=localnet pnpm build
./node_modules/.bin/next start -p 3100 -H 127.0.0.1 &
cd .. && bash scripts/smoke-web.sh                     # 7 of 7
```

Open `http://127.0.0.1:3100/m/9tx4seFJySyuKkR9TyJJYdrvejBnJWVDSwBSKFCxXFxk/report` or `/new?mint=8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR`. Without `NEXT_PUBLIC_PRIVY_APP_ID` the pages render signed out.

### Local end to end

```sh
# Local mode on a plain validator (throwaway keys; delete the ledger afterwards)
solana-test-validator --reset --ledger target/ledger --rpc-port 18899 \
  --bpf-program 7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw target/deploy/broker.so --bpf-program <any address> target/deploy/mock_swap.so
node scripts/devnet-e2e.mjs --program 7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw --swap <that address> --l1 http://127.0.0.1:18899 --send
(cd agent && cargo build)
node scripts/agents-e2e.mjs --program 7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw --swap <that address> --l1 http://127.0.0.1:18899 \
  --agent-bin <target dir>/debug/broker-agent --data-dir <empty directory>

# The private path on a local private rollup (needs 8.6 GB free; one rollup at a time on a machine)
solana-keygen new --no-bip39-passphrase -o target/e2e/broker-keypair.json      # throwaway ids, gitignored
solana-keygen new --no-bip39-passphrase -o target/e2e/mock_swap-keypair.json
ID=$(solana-keygen pubkey target/e2e/broker-keypair.json); SWAP=$(solana-keygen pubkey target/e2e/mock_swap-keypair.json)
BROKER_PROGRAM_ID=$ID cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint,per --sbf-out-dir target/e2e
cp target/deploy/mock_swap.so target/e2e/
export LOCAL_ROLLUP_DIR=<a directory outside the repository>
LOCAL_ROLLUP_PRIVATE=1 ../rollup-kit/scripts/local-rollup.sh "$ID=target/e2e/broker.so" "$SWAP=target/e2e/mock_swap.so" -- \
  node scripts/local-e2e.mjs --program $ID --swap $SWAP --send                                  # 49 of 49
LOCAL_ROLLUP_PRIVATE=1 LOCAL_ROLLUP_CRANKER=1 ../rollup-kit/scripts/local-rollup.sh "$ID=target/e2e/broker.so" "$SWAP=target/e2e/mock_swap.so" -- \
  node scripts/local-e2e.mjs --program $ID --swap $SWAP --send --crank                          # 51 of 51
```

The `.so` must be built with the id it is loaded at: the program checks its own id.

### What the local rollup settled

The private path had never run outside LiteSVM, where MagicBlock's programs are recorders. On the local rollup it stopped three times before it passed, and probes of the ephemeral token program with plain wallets (a scratch script, not kept) showed the rest; each fix is a commit that says what the rollup showed.

| Question | What the rollup showed | What changed |
| --- | --- | --- |
| Does the listing's eata delegation go through? | No: the ephemeral token program pays the delegation record's rent from its payer, and the official builder (`ephemeral-rollups-pinocchio` 0.18.2, also 0.20.1) passes the payer read-only: "writable privilege escalated" | Broker makes that call itself with the payer writable |
| (a) Who must sign `UndelegateEphemeralAta`? | The eata's owner and nobody else: the program derives the eata from its signer (`require_eq_keys!(&derived_pda, ...) failed, undelegate_ephemeral_ata.rs:55`, InvalidSeeds). And the owner must not be an account the rollup holds as delegated: with the listing as owner, the undelegation failed in the Magic program ("An account required by the instruction is missing"), which takes a delegated payer's commit for a paid one and wants a fee vault the token program does not pass. A wallet, or an owner with no account at all, is sponsored | The block and the proceeds belong to the custodian PDA `["custody", listing]`, the escrow to `["custody", book]`: never created, never delegated, signing through the program. Checked on every run: an undelegation signed by another wallet is refused |
| (b) May `settle` undelegate two eatas and commit the listing in one transaction? | Yes: one transaction of 152,006 compute units, the listing back on mainnet 358 to 766 ms later and both eatas with it | nothing to split |
| (c) Where does a delegated eata's balance show, and does the undelegation write it back? | In the rollup at the owner's associated token account, as an ordinary token account that SPL transfers move (the eata itself keeps its old balance there), if that account exists on mainnet when the rollup first loads it: an eata delegated without one stayed invisible, and a transfer to it failed. Undelegating writes the balance into the eata on mainnet, 80 bytes (owner, mint, amount, then its bump), not the crate's 72; `WithdrawSplTokens` then pays it out, with the owner first, not sixth as the official builder has it | Bidders open their associated accounts before their eatas go in; `withdraw_listing` makes the withdrawal itself in the deployed order and reads an 80-byte eata |
| (d) Which vault token account does the ephemeral token program use? | The vault PDA's associated token account, recorded in the 65-byte vault (mint, token account, bump); initialising a vault with any other account fails ("Associated address does not match seed derivation") | none: the client already used it; now checked |
| (e) What can another wallet read through the door? | Not the book (reserve and bids: answered as if it did not exist, also to the agent that opened it) and not a bid's instruction data. Token balances, yes: see "Not verified" above | the app already says so |
| Anything else? | `close_book`'s call in the rollup was refused after it ran, because it sent the mandate's USDC vault, a mainnet account the rollup does not hold, writable ("Immutable account ... has been modified") | it goes read-only in that call |

## How it works

1. **Mandate.** The owner signs `create_mandate`: tokens move into a vault owned by the mandate account, which records the agent's key and the limits.
2. **Listing.** The agent measures the token's pools and lists everything left as one block (`list_block`). In rollup mode the listing and its book are delegated; in the private rollup the block's, the proceeds' and the escrow's token accounts go with them through MagicBlock's ephemeral token program. Those belong to two custodian PDAs of the program that are never delegated: only an eata's owner may take it back out of the rollup, and the rollup will not take that from an owner it holds as delegated.
3. **Auction.** `open_auction` seals the book (private rollup), then sets the reserve: the higher of the owner's minimum and what the pools would pay for the whole block. The reserve is not secret: it follows from the listing and the public reference board. Buyers lock their full cost in escrow when they bid. In the private rollup a bid is a price and a quantity in a book no wallet can read; on a ledger everyone reads, a bid is a hash opened after the deadline.
4. **Clearing.** `clear` (no signer: a Hydra crank at the deadline, the agent, or anyone) picks the highest price at or above the reserve, earliest first. A cancelled or expired mandate clears as unsold whatever the bids were.
5. **Settlement.** `settle` pays tokens to the winner and the payment to the listing, returns the winner's change, and in rollup mode commits the listing back to mainnet; `withdraw_listing` then returns the unsold tokens and the proceeds to the vaults (as a post-commit action where it fits, by hand otherwise; it is permissionless and idempotent). Losers claim their locks back; anyone can send a refund and it is always paid to the bidder.
6. **Relist or slice.** An auction that sold nothing is run again, up to three per mandate. Otherwise the agent sells the remainder through the one swap program the config allows; the program checks the vaults afterwards: exactly the slice left, at least `qty * min_px` arrived, nobody gained authority over a vault.
7. **Close.** The owner (or anyone, after expiry) closes the mandate and both vaults pay out to the owner's own token accounts.

The agent's rules (`agent/src/rules.rs`): a slice is the smallest of the owner's cap, a tenth of net buying over the last five minutes and what is left; it fires only if it would move the measured pool by at most 50 bps and the route's quote after slippage clears the minimum price. The model may suggest an auction length of 5, 15 or 60 minutes; the rules take it only if it fits before the expiry. `docs/architecture.md` has the accounts, the instructions, the trust boundaries, what the private rollup hides and what it does not, and the open questions.

## How CoinGecko API is used

CoinGecko's onchain (GeckoTerminal) endpoints are the agent's only view of the market and the source of every market figure the app shows.

| Endpoint | Used for | Every |
| --- | --- | --- |
| `/onchain/networks/solana/tokens/{mint}/pools` | the token's pools and their reserves: which pools to measure | 5 min per live token (agent); 30 s cache (Worker) |
| `/onchain/networks/solana/pools/multi/{pools}?include_composition=true` | both sides' liquidity, the pools' own prices and fees: the token's pools seen as one constant-product pool at the market's price. That gives the reference price, the dump estimate, the auction's reserve and a slice's impact | 30 s per live token |
| `/onchain/networks/solana/pools/{pool}/trades` | net buying over five minutes, which sizes each slice | 30 s per live token |
| `/onchain/networks/solana/tokens/{mint}` | name, symbol, decimals and price in the mandate form | on demand, 30 s cache |
| `/onchain/networks/solana/pools/{pool}/ohlcv/minute?aggregate=15&token={mint}` | the report's market line | on demand, 30 s cache |

The key lives only in the Worker (`worker/src`), which proxies the onchain paths for the agent and refuses any other. The agent uses rollup-kit's `feed-kit` client and its decoders through it: a call budget, retries, `Retry-After`, and a refusal to start when its polling plan would outrun the month's quota (two live tokens fit the paid plan's 500,000 calls a month; `runner::polls` is tested).

**What the live tests found** (10 Dec, `agent/tests/live.rs`, `worker/test/live.test.ts`): a token's pool list carries no composition and no fee, even with `include_composition=true`, so round 1's measurement, made from that list, would have measured no real token; it now reads composition from `pools/multi`, which has both sides and `pool_fee_percentage` (null where a venue states no fee: 0.30% is used). And summing the pools' token sides priced BONK at 0.60 of its market price with a 70% spread between pools, which the program's 5% confidence cap refuses; the token is now priced at the pools' own price, weighted by the dollars on their other side, with those dollars as the depth. On BONK's real pools the reference is then within 0.5% of the deepest pool's price with a 0.7% spread. Fixtures keep the confirmed shapes with invented values.

Data rule, following CoinGecko's terms (nothing kept or derived beyond a 24 hour cache):

* API responses live in memory only: 30 seconds in the agent and the Worker.
* Reference values (price, reserves, fee) go to the reference board, a rollup-only account that is overwritten on every post and never committed. The one value derived from it that the program stores, the book's reserve, is zeroed when the auction clears, before the book can reach mainnet.
* Mainnet holds only the product's own outcomes: what the owner agreed, what was sold, for how much, to whom.
* The decision log keeps market inputs and reasons for 24 hours, then blanks them and keeps the rule, the outcome and the transaction (`agent/src/log.rs`).

Attribution: "Data by CoinGecko API" (linked to https://www.coingecko.com/en/api) and "On-chain data provided by GeckoTerminal" (linked to https://www.geckoterminal.com) are in the footer of every page and beside every card and chart that shows CoinGecko data, and in every display answer of the Worker. `web/features/attribution.test.ts` fails if a page that uses a CoinGecko data hook lacks them; `scripts/smoke-web.sh` checks the served pages.

The dump estimate treats the pools as constant-product. Concentrated liquidity pays more near the current price, so the estimate is low for such pools and the reported improvement is flattering to that extent. The app says so next to the number.

## How Solana is used

One Pinocchio program (`programs/broker`, `no_std`, no allocator) on rollup-kit.

| Account | Where | Holds |
| --- | --- | --- |
| `Config`, `Mandate`, two vaults | mainnet, never delegated | roles, the allowed swap program; the owner's limits and running totals; the tokens and the proceeds |
| `Payer` | delegated | pays commit fees, sponsors the reference board, the book's permission and the crank; topped up from mainnet |
| `Listing`, `Book` | created on mainnet, delegated for the auction | one block sale and its outcome; the reserve and up to 16 bids, sealed in the private rollup (the reserve can still be worked out from the public reference board) |
| block, proceeds, escrow | token accounts of the listing and the book: program PDAs (local mode), or in the private rollup associated accounts of the custodians `["custody", listing]` and `["custody", book]`, backed by ephemeral token accounts | the block on sale, the winner's payment, every bid's lock |
| `RefBoard` | rollup only (ephemeral) | per token: price, pool reserves, fee |

Mainnet instructions: create, cancel and close a mandate; list and delegate a block; `withdraw_listing`; `slice_swap`. Rollup instructions: the reference board, `open_auction`, `place_bid`, `reveal_bid`, `clear`, `settle`, `claim_refund`, `close_book`. `Config.validator` picks the mode: all zeros is local mode, where no MagicBlock call is made and one ledger runs everything.

MagicBlock: delegation of the payer, the listing and its book; an ephemeral account for the reference board; commit-and-undelegate with a post-commit action (rollup-kit's, byte-checked against the official crate); the top-up of a delegated fee payer; and in the private rollup (cargo feature `per`, through `ephemeral-rollups-pinocchio` 0.18.2) a permission with no members that seals the book, a Hydra crank that clears at the deadline, and the ephemeral SPL token program for the listing's tokens. Privy: the owner's embedded wallet signs three mainnet transactions (create, cancel, close); the agent's server wallet is limited by policy to this program, and the agent enforces the same rule before asking for a signature (`agent/src/privy.rs`).

## Verification

The commands behind "What is verified", beyond the test commands in "Setup":

```sh
python3 scripts/mutate.py            # default build: 60 of 60 killed (about 3 minutes here)
python3 scripts/mutate.py --per      # the private path: 21 of 21 killed (about 4 minutes)
pnpm check:secrets                   # no key material in the tree
# live CoinGecko checks, with a key in the environment of one command:
(cd agent && cargo test --test live -- --ignored)
COINGECKO_LIVE=1 pnpm vitest run worker/test/live.test.ts
# no key in the client bundle (after the build above): the first two print 0; the third prints only
# "-----BEGIN PUBLIC KEY-----" and "-----BEGIN PRIVATE KEY-----", the prefixes the jose library (via Privy)
# checks a key string against in importSPKI and importPKCS8, and no CoinGecko key:
grep -rlE "COINGECKO_API_KEY|PRIVY_APP_SECRET|PRIVY_AUTHORIZATION_KEY|SERVICE_TOKEN|CLOUDFLARE_AI_TOKEN|ANTHROPIC_API_KEY|KEYPAIR_JSON|PRIVY_VERIFICATION_KEY" web/.next/static | wc -l
grep -rl "x-cg-pro-api-key\|pro-api.coingecko.com" web/.next/static | wc -l
grep -rhoE "CG-[A-Za-z0-9]{20,}|-----BEGIN [A-Z ]*KEY-----" web/.next/static
```

The third grep's wider form, which also looks for 64-byte base58 secrets and byte-array keypairs, matched only library constants (zero buffers, curve constants, a hex-encoded URL, and a base64 image inside the `x402` package Privy depends on).

## Layout

```
programs/broker/src/      lib, state, error, config, mandate, listing, auction, slice, reference, token, sealed (per)
programs/broker/tests/    common, runtime_{mandate,auction,slice,property,rollup,sealed}, abi_fixtures, mock_swap/
clients/broker/           src/{constants,pda,accounts,instructions,private,espl,errors,math}.ts  fixtures/{broker,private}.json  test/
agent/src/                rules, seller, chain, llm, log, report, depth, jupiter, privy, api | net, runner, bidder, main   tests/{live,local_validator}.rs
worker/                   src/{index,coingecko,auth}.ts  test/{worker,live}.test.ts  wrangler.jsonc
web/                      app/ (pages, attribution), features/ (chain, model, hooks, tests)
scripts/                  init, local-e2e (private rollup), devnet-e2e and agents-e2e (local validator), fixture-server, smoke-web.sh, mutate.py, secret-scan.sh
docs/                     architecture.md, runbook.md, screenshots/
```

## Kit gaps

Round 1's `kit_gaps.rs` (commit-and-undelegate with an action) moved into rollup-kit and is used from there. The local rollup found these in the kit's `per` module, which re-exports the official `ephemeral-rollups-pinocchio` 0.18.2 builders for MagicBlock's ephemeral SPL token program:

* `DelegateEphemeralAta` passes its payer read-only and `WithdrawSplTokens` puts the owner sixth; the deployed program needs a writable payer and the owner first. Broker's own versions are in `sealed::deployed`.
* `EphemeralAta::LEN` is 72 and `GlobalVault::LEN` 32; the deployed accounts are 80 and 65 bytes.
* Nothing in the kit says that only an eata's owner may undelegate it, nor that an owner the rollup holds as delegated cannot: a program that keeps tokens in the private rollup needs an owner PDA it never delegates.

The kit could also take the TypeScript builders (`clients/broker/src/{private,espl}.ts`, which match the deployed program) and the query filtering service's login (in `scripts/local-e2e.mjs`). The agent does not log in to a private rollup yet.

## What changed from the design

* Bids have a second mode, commit and reveal (`reveal_bid`), for a ledger everyone reads.
* A bid must be for at least a sixteenth of the block, one bid per bidder.
* The book's reserve is zeroed at clearing and an auction lasts at most 24 hours, so nothing derived from CoinGecko data outlives a day on chain.
* `open_auction` seals the book before it writes the reserve and records it (`Book.sealed`); `place_bid` refuses a private listing's unsealed book (`NotSealed`).
* The Hydra crank is optional: `clear` takes no signer, so the agent or anyone clears at the deadline when no cranker runs.
* In ephemeral custody `settle` schedules no action: `withdraw_listing` needs 18 accounts and an action carries 12. It is sent by hand.
* In ephemeral custody the token accounts belong to two custodian PDAs, not to the listing and the book (the local rollup showed why: "What the local rollup settled").
* The market is measured from `pools/multi` at the pools' own price (live tests, above).
* The agent relists after an auction that sold nothing, up to three auctions.
* Vaults are PDAs `["vault", mandate, mint]`, not associated token accounts.
* The language model is Cloudflare Workers AI behind a trait, not Claude: there is no Anthropic key.
* One agent wallet serves every mandate. Per-user agent wallets and Privy authorization signatures are not built.
* The agent is `agent/` with its own lockfile, as Equinox keeps its services.

## Risks

Buyers from a cold start (the house buyer covers a demo). The depth estimate is rough for concentrated pools. Token balances in the private rollup show what each bid locked. A winner can hold up its own settlement in the private rollup by taking its token account back out before `settle` runs. Arranging block sales and running a house buyer may count as regulated dealing. Reference data from one source: before real money, anything that sets a price needs a second source or an agreement with CoinGecko.
