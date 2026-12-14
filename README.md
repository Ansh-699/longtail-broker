# Broker · Long Tail AI Agents

**A seller sets a minimum price and a deadline. Broker can decline to sell.** A sealed block auction tries to find a buyer for size. The remaining sale can proceed in slices only when net demand, modeled impact and the price floor allow it.

[Open Broker](https://broker.ansht.in) · [Review a mandate](https://broker.ansht.in/new) · [Read recent decisions](https://broker.ansht.in/v1/watch) · [Review the devnet evidence](#what-is-verified-and-what-is-not)

## What the agent does with the browser closed

**Agent watch** runs every five minutes on Cloudflare. A single CoinGecko pool request covers JUP and PRCL. For each available market it evaluates an independent 1,000-token example with a 50-token slice ceiling and a floor 5% below the observed midpoint. Expand a row to see the demand, impact and modeled proceeds. Each observation stands alone. The monitor has no wallet and never executes an order.

**Your own limits** stay in the browser simulator. On the mandate page, edit the floor, slice size and minimum gap. **Next slice** displays the first failing rule and warns if even a full-size slicing schedule after a five-minute auction misses the deadline. A zero slice cap disables swaps. Change tokens to clear the old price floor.

**Signed execution** is a separate Rust seller and buyer workflow. The seller reads a funded mandate, checks the chain, logs the decision and can resume after a restart. Privy server wallets, Jupiter execution and optional model-based language features require separate configuration. The hosted example uses deterministic rules and a narrow sentence parser. No language model can authorize a transfer.

**Use test funds only.** Normal builds with a real program ID refuse private custody because the current ephemeral token program can leave balances frozen. Use single-ledger SPL custody with commit and reveal for rehearsals. The [runbook](docs/runbook.md#private-custody-restrictions) covers the separate local test build and recovery limits. Real-money use also requires independent price validation and live tests of the signing and swap services.

The program enforces the owner's minimum price, maximum slice size, minimum gap and expiry. The owner can cancel a mandate and close it when its listings have settled. Only the owner receives the remaining vault balances. The language model can suggest terms and write explanations. It has no signing key.

## Test a signed sale

The [validator runbook](docs/runbook.md#signed-checks-on-a-disposable-solana-validator) covers Chrome, the Worker handler, a Rust seller, two Rust buyers and the compiled Solana programs. Run `bash scripts/browser-validator.sh` for the full sale, owner payout and downloadable report. Run `bash scripts/browser-validator.sh --recovery` to restart a buyer mid-auction, verify its original bid, check the house inventory limit across overlapping sales and reconcile all balances on chain. Both runs use disposable local wallets. Prices, test tokens and swap liquidity are synthetic.

## Simulate a sale

The [hosted calculator](https://broker.ansht.in) opens on Jupiter (JUP). Select Parcl (PRCL) beside **Order size** to compare a thinner Orca pool. Choose **Simulate a sale**, review your price floor and start the run. A snapshot fixes the opening reserves and the observed five-minute demand so you can replay the result. Negative net demand pauses slices. Use the scenario menu to test a price drop or stronger buying. The report compares simulated fills with an immediate sale at the opening depth.

### Offline example

With Node 24.10+, pnpm 10 and a sibling `rollup-kit` checkout, run these commands from the Broker folder.

```sh
(cd ../rollup-kit && pnpm install --frozen-lockfile)
pnpm install --frozen-lockfile
(cd web && pnpm install --frozen-lockfile && NEXT_PUBLIC_BROKER_REHEARSAL=1 pnpm dev --webpack --hostname 127.0.0.1 --port 3100)
```

At [localhost](http://127.0.0.1:3100/), choose **Simulate a sale**. Edit the example sentence or enter limits directly. **Start simulation** opens a 1,000 FIXT order by default. **Clear auction** sells 400 in the steady market. Switch to **Price drop** to see the price floor stop a sale. Choose **Steady demand** and **Run until sold or paused** to continue. **Close and pay out** returns the balances to the simulated owner.

The browser replays one simulation from the inputs and steps saved in this tab. The parser accepts only the example format. Market presets, bids and fills are synthetic. Each step assumes fresh reserves. The clock advances to the next decision, including the gap between slices. After 120 decisions the owner can finish via cancellation or expiry. Replacing a simulation clears the previous one. The report supports decision filters and an export of logged fills. The CSV excludes market data and explanations.

Run `SITE=http://127.0.0.1:3100 node scripts/practice.mjs` in another terminal with Chrome installed. This mode makes no wallet, agent or model calls. For a separate recorded example alongside the simulator, set the fixture values below and add `NEXT_PUBLIC_BROKER_REHEARSAL=1` at build time.

## Screenshots

These examples use invented market data. The recorded mandate uses account bytes from LiteSVM. To capture the screens, set `BROKER_SCREENSHOTS=1` before running `scripts/practice.mjs` on the rehearsal build or `scripts/browser.mjs` on the signed fixture build.

| | |
| --- | --- |
| ![Planner](docs/screenshots/home.png) | **Planner**. Move the slider to size the 3D block and see how an immediate sale changes the average price. The preview has a pause control and respects reduced motion. |
| ![Draft](docs/screenshots/draft.png) | **Example sentence**. Edit the numbers and check the terms before starting. |
| ![Simulation](docs/screenshots/simulation.png) | **Rehearsal**. The price drop stops the first slice. |
| ![The report: achieved price against the dump estimate, with the market line](docs/screenshots/report.png) | **Report** (fixture data). The +21.69% compares the average per token for 450 FIXT sold with an estimate for selling 1,000 at once. The remaining 550 are unsold. Use the arrows below the chart to inspect each fill against the deepest pool’s 15-minute closes and the estimate. |

## What is verified and what is not

On 13 December 2026, [Broker deployed on Solana devnet](https://explorer.solana.com/tx/3YkpJYSfCG4zXbPDioqpsyPFujcrHZXW4nuFxdh3d6UP9ijhJNeY2z8hWNKmx2EHWZvv54XcoPzfgWekRFisnXRH?cluster=devnet) in commit-and-reveal mode. The downloaded program matched the tested binary. The run passed 17 of 17 checks, including full loser refund, three route refusals and [owner payout](https://explorer.solana.com/tx/2cUY57FTbuTB4amMjCepsCsavr3mDbZQCFZSZ55ojV2LXPGmGbXaAdQiQH57HLMSLQj3Fsksa1TyXb3md2otRAbU?cluster=devnet). The owner received 525 test dollars and 550 unsold tokens. The four temporary wallets [returned their unused test SOL](https://explorer.solana.com/tx/EnnHwjXCk7QBrGseiwhjwZaZVRbGKCg9ZMpX6D6k16iZdqoXib415R8i5Hspqh11YvvjN9aWtYJLsD4QJiLnHKc?cluster=devnet). This dedicated instance uses test mints, controlled prices and a mock swap program. The browser practice site separately reads live markets. Mainnet trading and private token custody remain disabled.

 "Verified" means a command in this README ran and passed on the date given; "local" means on this machine. Counts are from 11 Dec 2026 (round 5, after rollup-kit 6885d94) unless a row says otherwise. "The local rollup" is MagicBlock's own software run on this machine through `rollup-kit/scripts/local-rollup.sh`: a Solana test validator carrying MagicBlock's delegation, permission, Hydra and ephemeral SPL token programs, the rollup validator (`@magicblock-labs/ephemeral-validator` 2.0.3), its query filtering service (the private rollup's token-gated front door) and, when asked, Hydra's crank runner. Every rollup number here is local, not devnet.

| Claim | How it was checked |
| --- | --- |
| The program builds for SBF, with and without the private-rollup feature | `pnpm build:program`, and the `per` build below (cargo-build-sbf 4.5.0, platform-tools v1.57; Equinox pins 4.1.0 and v1.54, not tried here) |
| Every instruction works and refuses what it should, in local mode | `REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests`: **113 passed** (43 auction, 19 mandate, 16 slice, 17 rollup, 1 property, 2 fixture, 15 unit) |
| **Addresses nobody can block** (round 5) | Every account Broker has the rollup create, and the custodians whose eatas a stranger could prepare, sat at addresses anyone could work out first; funding one on Solana (about 0.001 SOL) blocked it for good. Each block was shown first, in LiteSVM: the reference board `["ref"]`, the clearing crank `["crank", payer, listing]` and the book's permission refused with `AddressTaken` (ef7c158); a stranger's eatas at the custodians `["custody", listing]` of listings 0 and 1, delegated to a validator nobody runs, made `delegate_listing` refuse every listing of the mandate, against the ephemeral token and delegation programs MagicBlock ships (aed5004). Now the board is `["ref", nonce]` (the payer keeps it), the crank's seed ends with the auction's nonce, the bids and the reserve are in `Bids` at `["bids", book, nonce]`, made and sealed in one instruction (the delegated book's own permission cannot be protected, its address following from the book's), and the custodians are `["custody", listing or book, nonce]`. On the local rollup (`local-e2e.mjs --crank --squat`, **68 of 68**, at this round's code): a stranger funded the old board, permission and crank addresses and prepared delegated eatas at the old custodians, and funded the board's and the sealed bids' addresses at the nonce the client tried first; both of those were refused with `AddressTaken` (0x6B0A) and `withFreshNonce` took the next, and everything else passed |
| **No eata holds the block on Solana undelegated** (round 5) | `list_block` deposited the block into an eata that `delegate_listing` delegated a transaction later, and anyone may delegate an undelegated eata, balance and all, to a validator nobody runs. The two in one transaction would be 1,473 bytes against Solana's 1,232 (`clients/broker/test/size.test.ts`, as the agent sends them), so `delegate_listing` now makes the deposit itself, in the instruction that delegates the eatas: 1,204 bytes; 169,076 compute units against the real programs in LiteSVM, 160,027 on the local rollup. The ignored `a_stranger_cannot_lock_a_private_listing` now passes: a stranger's delegated empty eata makes `delegate_listing` refuse, the block is still in the vault, and the owner closes the mandate with every token |
| **Retries Broker no longer refuses** (round 5) | Round 4's review suspected both; the local rollup showed them: settle's three undelegations (the listing, two eatas) and close_book's two land in separate Solana transactions, the rollup refuses to undelegate an eata already home (`ReadonlyDataModified`), and a second `close_book` in the rollup is refused (0x6b01, `released` set). So settle's retry, which sent the eatas again, could never re-commit a listing whose eatas had landed, and `close_book` had no retry. Now settle's retry schedules only the listing's commit and `close_book` has a retry form, a minute after the last (LiteSVM tests of each). The rollup cannot be made to drop a commit, so neither retry ran there, and whether the rollup takes one is not shown: see "Not verified". The release forms added for an eata whose undelegation did not land were **refused** on the local rollup (`--strand`, below) |
| `init_config` only by the upgrade authority; rollup mode only for the `per` build | `only_the_upgrade_authority_inits` (wrong ProgramData, none, another signer, the authority not signing, upgrades disabled). `a_deployable_build_needs_the_private_build_for_a_rollup`, run once against a default build for a real id (`BROKER_PROGRAM_ID=<id>`, `SBF_OUT_DIR` at it): refused with `NeedsPrivateBuild`, nothing written |
| Rollup mode is well formed, against the **real** delegation program | 3 of the 15 `runtime_rollup` tests delegate the payer, a listing and a book with the real binary (from MagicBlock's validator package; `REQUIRE_REAL_DLP=1` fails rather than skips without it). Commits and the follow-up action go to rollup-kit's mock Magic program and are byte-compared with the official crate |
| **The private path runs on the local rollup**, end to end | `LOCAL_ROLLUP_PRIVATE=1 ../rollup-kit/scripts/local-rollup.sh ... -- node scripts/local-e2e.mjs ... --send`: **63 of 63** checks; with Hydra's crank runner (`LOCAL_ROLLUP_CRANKER=1`, `--crank`) **65 of 65**, the crank clearing 1.30 to 2.05 s after the deadline in seven runs (scheduled for 1 s after), without a failure or a parked crank; `--crank --squat` **68 of 68** (above); `--stranger-permission` **45 of 45**; `--crank --strand` **48 of 49**, the one failure being the release form (below). Each twice at this round's code (11 and 12 Dec 2026), except `--squat` and `--strand`, run apart once each after a run with both crashed at the release form | Fresh wallets to final balances, every rollup transaction through the query filtering service with the sender's login token: bidders' dollars into the rollup through MagicBlock's ephemeral token program, a bid refused before the seal, a sealed book that no other wallet, not even the agent that opened it, can read, nor a bid from its transaction, every bid locking the same 640 dollars (an outsider reads the escrow at 2 x 640), the winner taking its token account and its dollars out of the rollup after bidding and settlement going through anyway (with round 3's settle the same case failed: `Account is immutable`), clearing, refunds, the listing and its token accounts back on mainnet, `withdraw_listing` paying the winner there and its replay, the custodians' three eatas closed and their rent back, the book's two-step close, a slice, the bidders closing their own eatas, every balance to the atom. A lamport ledger shows where `delegate_listing`'s spend goes. Round 3's first runs stopped at the eata delegation, at settlement and at the book's close, and probes found more mismatches; each fix is its own commit (see "What the local rollup settled"). Numbers in `docs/cost.md` |
| The private path's account checks | `runtime_sealed.rs` against the `per` build: **24 passed**. Listing in ephemeral custody (the associated token program really runs), delegation of the listing, the book and three eatas (once against the real delegation program), the seal before the reserve, the Hydra crank or none, a bid refused on an unsealed book, settlement, refunds, the withdrawal from the eatas and their closing, the winner paid on mainnet or later when its accounts open (also after a stranger reopened and delegated a closed eata), a private listing refusing commit and reveal, a stranger's deposit into the escrow coming home, the book's two-step close, a relist, and the refusal of any token account, eata, mint or custodian that is not the listing's or the book's own wherever the mandate or a custodian signs for it (one test sends `withdraw_listing`, `settle` and `close_book` with every account in turn replaced by 32 others). The permission program, Hydra and the ephemeral token program are **recorders** here: every call is compared with the encoding the deployed programs took on the local rollup |
| The local suites hold for the `per` build | `SBF_OUT_DIR=$PWD/target/deploy-per REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests,per`: **122 passed** (24 sealed, 4 against MagicBlock's programs, 43 auction, 19 mandate, 16 slice, 1 property, 15 unit); nothing ignored |
| The private path against the ephemeral token program MagicBlock ships | `runtime_espl.rs`: its binary from the validator package (`bin/local-dumps`), run in LiteSVM with the real delegation program on its mainnet side, not a recorder. A stranger may open another owner's eata and delegate it, balance and all, to any validator; a deposit into another token account than the vault's is refused |
| The money adds up over random histories | `runtime_property`: 8 seeded walks of 500 steps (direct and commit-and-reveal bids, hostile callers, a dishonest swap venue); tokens and USDC accounted to the atom after every step |
| The program's rules are tested, not just present | `python3 scripts/mutate.py`: **65 of 65** one-rule mutations of the default build (drop a check, widen a comparison, round the other way), each built for SBF and run against the suites, make a test fail. `python3 scripts/mutate.py --per`: **34 of 34** mutations of the private path (the fixed lock, the winner paid on mainnet, the eatas closed among them), re-run in full after the round 4 review's fixes; the default build's 65 were run after round 4's changes. The one check they cannot reach is the refusal of rollup mode by a deployable build without `per`: the suites run the placeholder build, so that one is shown by the run in the row on `init_config` |
| The TypeScript client matches the program byte for byte, SPL and private path, and fits a transaction | `pnpm test`: the client rebuilds one accepted instruction of every opcode (`fixtures/broker.json`) and every private-path instruction and ephemeral-token call the `per` build made (`fixtures/private.json`); both fixtures fail their Rust test when stale |
| The client, the Worker and the web view-model, on `@solana/kit` 8.6.0 | `pnpm test`: **75 passed** on 12 Dec 2026, 3 skipped (the Worker's live tests); `pnpm typecheck` and `(cd web && pnpm typecheck)` clean |
| CoinGecko's shapes are the ones the code reads | Verified again on 12 Dec 2026 using read-only API requests. `cargo test --test live -- --ignored` in `agent/` (**2 passed**) and `COINGECKO_LIVE=1 pnpm vitest run worker/test/live.test.ts` (**3 passed**). They found two real faults, fixed (see "How CoinGecko API is used") |
| The agent's rules, form validation, log, report, measurement, feed routing, polling plan, top-up status and instruction builders | In `agent/`, `cargo test` passed **86 tests** on 12 Dec 2026. Its private builders reproduce all fourteen instructions of `fixtures/private.json` byte for byte. `cargo clippy --all-targets -- -D warnings` passed. |
| **The agent drives a private listing** on the local rollup | `LOCAL_ROLLUP_PRIVATE=1 LOCAL_ROLLUP_CRANKER=1 ../rollup-kit/scripts/local-rollup.sh ... -- node scripts/agents-e2e.mjs --private ...`: the agent binary as seller and two buyer processes, unattended against made-up market data, every key logged in to the door itself: **11 of 11** (listed in ephemeral custody with a lock of the block at the market price, delegated, opened with the crank, the crank cleared it and the agent never sent `clear`, settled, withdrawn with the winner paid on mainnet, the book closed in two calls, the log in that order, the report: 990,000 against a dump estimate of 987,128) |
| The app builds, serves and attributes CoinGecko | `next build --webpack` (on `@solana/kit` 8.6.0) and `next start` against the fixture server; `bash scripts/smoke-web.sh`: **7 of 7** routes with the right status and both attribution links. `web/features/attribution.test.ts` fails if a page that shows CoinGecko data lacks them |
| Offline rehearsal on 12 Dec 2026 | `node scripts/practice.mjs` passed on both a Next production build and the extracted offline package in Chrome at 1440 and 375 pixels. It covered draft validation, clearing, price rejection, slicing, reload, cancellation, payout, filters, the recorded example and CSV output. |
| Chrome and a Solana validator on 13 Dec 2026 | `bash scripts/browser-validator.sh` passed the browser checks and **13 of 13** agent checks. Chrome signed funding, cancellation and payout using Wallet Standard. The program settled a five-minute auction, executed two slices and returned 434.949494950 test tokens and 557 test dollars to the owner. The browser checked all three fill signatures against the downloaded CSV and confirmed the final state after reconnecting. |
| Buyer and house recovery on 13 Dec 2026 | `bash scripts/browser-validator.sh --recovery` passed **23 of 23** checks. The buyer recovered its original bid after a forced restart. A second sale filled 100 of 200 tokens under the house cap. The house restarted after settlement and book closure and opened one resale at its cost. The competing auction received no bid while that inventory was committed or in a resale vault. The Rust verifier checked all four closed mandates on the validator and confirmed that a repeated withdrawal left the payout unchanged. |
| Signed browser flow on 12 Dec 2026 | `node scripts/browser.mjs` with Chrome and a disposable Wallet Standard signer. The test verifies signatures, program and instruction bytes for create, cancel and close, then checks the sample auction, chart, six decisions and mobile width. Local RPC fixtures intercept writes. |
| No key in the client bundle | the grep in "Verification": no server secret's name, no CoinGecko host or header, no key-shaped value |
| A whole mandate on a local validator, local mode | On the launcher's Solana validator (11 Dec), a default build at its own id: `node scripts/devnet-e2e.mjs ... --send`, 26 transactions through the client, **11 of 11** checks, every balance to the atom; `node scripts/agents-e2e.mjs`, the agent binary and two buyer processes running a mandate unattended against made-up market data, **13 of 13** (listed, opened, cleared, settled, withdrawn, book closed, two slices, the log and the report). The Rust verifier was rerun on 13 Dec with the additional house auctions described above |

Not verified:

* **MagicBlock's TEE endpoint.** Every rollup fact here is from the local rollup. Its own port is open, and the run uses it to check the sealed book and to read failed transactions' logs; on the TEE endpoint that port is inside the enclave, so nothing here shows that the operator cannot read the book. Devnet's commit fees and sponsorship limits, latencies and program versions may differ.
* The agent's fee payer top-up job against a rollup: the same instruction sent from JavaScript reached the payer in the local rollup about 250 ms after it confirmed on mainnet; the agent's Rust job ran only against a JSON-RPC stand-in, and `scripts/init.mjs` only as a dry run.
* **What an observer of the private rollup learns**, measured through the front door by any wallet and by a caller with no token: token balances are readable, so it sees the escrow grow by the listing's `bid_lock` for each bid (the number of bids), each bidder's dollar account drop by the same amount (who bid; their rollup signatures are listed too), and `bid_lock` itself on the listing (the block at the reference price). It does not see a bid's price or quantity: not in the sealed book (answered as absent, also to the agent), not in the transaction (no instructions come back), not in the balances. Once the auction clears, the listing's mainnet record shows the winner, its price and quantity, and the winner's change is paid on mainnet; losing bids are never shown. The reserve is not hidden: the book holds it sealed, but it is `max(min_px, dump_px(block))` over the listing and the public reference board. An eata can carry a permission that hides its balance, but the door then refuses every transaction that touches the account through another program, so neither the escrow nor a bidder's account can use one. The app says all of this.
* The default build in rollup mode (SPL custody) cannot work on a rollup: its token accounts are ordinary mainnet accounts, which the rollup does not write. A deployable build without `per` refuses a validator at `init_config`.
* **An outsider can still freeze a private listing, and with it the owner's mandate** (MagicBlock's ephemeral token program, found in the round 4 review; Broker cannot fix it). The program MagicBlock ships takes any payer for three calls on another owner's eata: opening it, delegating it to any validator, and giving it a permission (flag 0), a delegated eata included (`runtime_espl.rs`, its binary in LiteSVM). What is left after round 5:
  * The permission. On the local private rollup an outsider gave the escrow's eata a permission while two bids were in: the door then answered the escrow as absent and HTTP 403 to bob's refund and to `settle`, while the rollup's own port, which a TEE endpoint does not expose, still took both (`local-e2e.mjs --stranger-permission`, 45 of 45 at this round's code). The locks, the block and the listing stay in the rollup, `withdraw_listing` never comes and `close_mandate` is refused (`ListingLive`).
  * The delegation, in one window: from `settle`'s undelegation of the custodian's two eatas, which then hold the block and the winner's lock on mainnet, to `withdraw_listing`. An outsider who delegates either eata to a validator nobody runs in that window freezes what it holds for good, and `withdraw_listing` waits for it, so the mandate stays live and `close_mandate` is refused; an empty eata delegated that way (the proceeds' eata of an unsold listing) holds the mandate up the same way. The eatas' undelegations land in other Solana transactions than the listing's commit (three transactions in one slot, local rollup), so no action on that commit could withdraw them as they land (and `withdraw_listing` needs 20 accounts where an action carries 12). On the local rollup, with the script sending `withdraw_listing` as soon as it saw them, the window was 1 slot (217 and 419 ms); the agent sends it on its next tick, every 15 seconds. An eata delegated again cannot be brought home whatever validator it names: with one delegated back to the rollup's own validator (`--strand`), the rollup still held the custodian's associated token account as `settle`'s undelegation had left it, owned by the delegation program with carol's 640 dollars in it, and refused `settle`'s release form for 21 s: "account ... is required to be writable and delegated in order to be undelegated" (the Magic program, under the ephemeral token program's `UndelegateEphemeralAta`). In the run before (which crashed there), a read of the rollup about two minutes later still found it so.
  * Closed in round 5: the window after `list_block` (the block is deposited in the instruction that delegates the eatas, and a delegated eata cannot be delegated again), and the preparation of a future listing's eatas (the custodians' addresses end with a nonce from `list_block`). An outsider can still delegate a listing's empty eatas in the slot between `list_block` and `delegate_listing`: `delegate_listing` is then refused, nothing is frozen (the block is still in the vault) and that listing ends unsold; the next has a fresh nonce.

  The program cannot undo any of this: an eata delegated to another validator, or a permission it did not make, is out of its reach. The token program would have to take the owner's signature for these calls; until it does, the private path is not safe for real money.
* The retries of a dropped commit: the local rollup cannot drop one, so settle's and `close_book`'s retries ran only in LiteSVM. Once the rollup schedules an account's undelegation it shows it owned by the delegation program, and the one such account a run could ask for again, an eata a stranger delegated back (`--strand`), it refused; whether it takes again a listing, a book or an eata whose undelegation never landed is not known. The release forms stay (they are the only way the custodians can ask), refused in the one state a run could make; the agent sends them and logs the refusal. A rollup restart that drops ephemeral accounts was never seen: `init_ref` makes the board again at a fresh nonce, but a lost `Bids` account would take its bids with it while the book still counts them, and nothing recovers that.
* Not done on the private path: the sealed bids, their permission and the crank keep their ephemeral rent in the rollup (68,160 lamports an auction, local); each delegated account costs 3,000,000 lamports at undelegation (the delegation program's fee, five a listing); a loser that takes its dollars out of the rollup before claiming its refund must bring an eata back to be refunded, and the book waits for it.
* Live Jupiter, Privy server wallets, Claude, Workers AI and the house buyer on a public network. The Privy tests use a local HTTP server to verify signed requests, transaction signatures and challenge login. The complete private validator flow has run with local keys only.
* The hosted calculator serves live market data. Signing through Privy and running a publicly hosted auction with a connected seller remain unverified.


## Built from 1 Dec 2026

From 9 December we built the Pinocchio mandate, sealed auction, Rust seller and buyers, recovery log, quote checks and web app. On 13 December we added scheduled market checks and the preflight for user-defined limits. The public repository is a reviewed source snapshot.

## Setup

```sh
git clone https://github.com/Ansh-699/longtail-rollup-kit.git rollup-kit
git -C rollup-kit checkout 393ccc8f37169e34152902b6f7e5bac47e758cb0
git clone https://github.com/Ansh-699/longtail-broker.git broker
cd broker
```

See the [environment example](.env.example) for service settings. The [Cloudflare guide](deploy/cloudflare/README.md) includes the command to exercise a scheduled observation locally.

From a clean clone, with rollup-kit beside this repository (the path dependencies point at `../rollup-kit`):

```sh
# Tools: Rust stable; the Agave toolchain (cargo-build-sbf 4.5.0 here; toolchain/runtime.env); Node 24.10+; pnpm 10;
# libsqlite3 (the agent links it); Google Chrome for screenshots and browser tests.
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
bash scripts/check-custody.sh  # three non-placeholder builds in LiteSVM, no wallet or cluster
REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests                                              # 113
SBF_OUT_DIR=$PWD/target/deploy-per REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests,per        # 122
pnpm test && pnpm typecheck                                                                                   # 75, 3 skipped
(cd agent && cargo test && cargo clippy --all-targets -- -D warnings)                                         # 86
(cd web && pnpm typecheck)
```

Without `BROKER_PROGRAM_ID` the program is built for the placeholder `7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw`, which LiteSVM and a local validator load at any address. For a real program ID use `BROKER_PROGRAM_ID=<base58> pnpm build:program` and omit the validator at initialization. Both standard and `per` builds reject new rollup custody with a real program ID by default. The placeholder fixtures exercise the original private path. TypeScript runs on `@solana/kit` 8.6.0. `.env.example` names every variable, with no values. `docs/runbook.md` covers deploying, initialising (`scripts/init.mjs`), watching and recovering.

### The app, with no chain or services

```sh
node scripts/fixture-server.mjs --port 8788 &          # fixture JSON-RPC and Worker routes
cd web
NEXT_TELEMETRY_DISABLED=1 NEXT_PUBLIC_BROKER_PROGRAM_ID=7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw \
NEXT_PUBLIC_WORKER_URL=http://127.0.0.1:8788 NEXT_PUBLIC_L1_RPC_URL=http://127.0.0.1:8788/rpc \
NEXT_PUBLIC_USDC_MINT=CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8 NEXT_PUBLIC_AGENT_ADDRESS=8SFqwqnq4whPhs8icwHA2hQg3hUoN1qrCLK1SBx3WKwe \
NEXT_PUBLIC_SAMPLE_MANDATE=9tx4seFJySyuKkR9TyJJYdrvejBnJWVDSwBSKFCxXFxk NEXT_PUBLIC_CLUSTER=localnet pnpm build --webpack
./node_modules/.bin/next start -p 3100 -H 127.0.0.1 &
cd .. && bash scripts/smoke-web.sh                     # 7 of 7
node scripts/browser.mjs                               # signed flow with intercepted writes
```

Open `http://127.0.0.1:3100/m/9tx4seFJySyuKkR9TyJJYdrvejBnJWVDSwBSKFCxXFxk/report` or `/new?mint=8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR`. Without `NEXT_PUBLIC_PRIVY_APP_ID`, Wallet Standard is available only for an explicit `localnet` or `devnet` build. Sentence parsing requires a Privy session. The fixture server serves sample data and cannot settle an actual transaction.

### Local end to end

```sh
# Throwaway ids and the upgrade authority init_config requires (gitignored)
for k in broker mock_swap authority; do solana-keygen new --no-bip39-passphrase --silent -o target/e2e/$k-keypair.json; done
ID=$(solana-keygen pubkey target/e2e/broker-keypair.json); SWAP=$(solana-keygen pubkey target/e2e/mock_swap-keypair.json)
AUTH=target/e2e/authority-keypair.json
cp target/deploy/mock_swap.so target/e2e/
(cd agent && cargo build)
export LOCAL_ROLLUP_DIR=<a directory outside the repository>
# Validators only through the kit's launcher: one run at a time on a machine (a second waits on its lock),
# 8.1 GB of disk plus 0.17 GB a minute of LOCAL_ROLLUP_MINUTES. Each run below wants a fresh id.

# Local mode (default build) on the launcher's Solana validator
BROKER_PROGRAM_ID=$ID cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint --sbf-out-dir target/e2e
LOCAL_ROLLUP_MINUTES=12 ../rollup-kit/scripts/local-rollup.sh "$ID=target/e2e/broker.so@$AUTH" "$SWAP=target/e2e/mock_swap.so" -- sh -c "
  node scripts/devnet-e2e.mjs --program $ID --swap $SWAP --l1 localnet --keypair $AUTH --send"         # 11 of 11
# (agents-e2e.mjs in local mode the same way, on another id: 13 of 13)

# Disposable tokens only. Keep this test binary separate from deployment builds.
BROKER_LOCAL_CUSTODY_TESTS=1 BROKER_PROGRAM_ID=$ID cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint,per --sbf-out-dir target/e2e
LOCAL_ROLLUP_PRIVATE=1 LOCAL_ROLLUP_CRANKER=1 LOCAL_ROLLUP_MINUTES=12 ../rollup-kit/scripts/local-rollup.sh "$ID=target/e2e/broker.so@$AUTH" "$SWAP=target/e2e/mock_swap.so" -- \
  node scripts/local-e2e.mjs --program $ID --swap $SWAP --authority $AUTH --send [--crank]     # 63 of 63, 65 of 65 with --crank
# --squat: a stranger funds the old fixed addresses first (68 of 68); --strand: it sends the custodian's eata
# back into the rollup (48 of 49: the release form is refused); --stranger-permission: it puts a permission on
# the escrow's eata (45 of 45). Each wants a fresh program id
# The agent driving it (another fresh id):
#   node scripts/agents-e2e.mjs --private --program $ID --swap $SWAP --l1 localnet --authority $AUTH \
#     --agent-bin <target dir>/debug/broker-agent --data-dir <empty directory>                    # 11 of 11
```

The `.so` must be built with the id it is loaded at: the program checks its own id. Round 5's runs (11 Dec 2026) went through three launcher sessions, each loading several programs at their own ids (`"<id>=<so>@<authority>"` each).

### What the local rollup settled

The private path had never run outside LiteSVM, where MagicBlock's programs are recorders. On the local rollup it stopped three times before it passed (10 Dec), and probes of the ephemeral token program with plain wallets (scratch scripts, not kept) showed the rest; round 4 (11 Dec) added rows (c) to (i) and its review (j); round 5 (11 Dec) the rest. Each fix is a commit that says what the rollup showed.

| Question | What the rollup showed | What changed |
| --- | --- | --- |
| Does the listing's eata delegation go through? | No: the ephemeral token program pays the delegation record's rent from its payer, and the official builder (`ephemeral-rollups-pinocchio` 0.18.2, also 0.20.1) passes the payer read-only: "writable privilege escalated" | Broker makes that call itself with the payer writable |
| (a) Who must sign `UndelegateEphemeralAta`? | The eata's owner and nobody else: the program derives the eata from its signer (`require_eq_keys!(&derived_pda, ...) failed, undelegate_ephemeral_ata.rs:55`, InvalidSeeds). And the owner must not be an account the rollup holds as delegated: with the listing as owner, the undelegation failed in the Magic program ("An account required by the instruction is missing"), which takes a delegated payer's commit for a paid one and wants a fee vault the token program does not pass. A wallet, or an owner with no account at all, is sponsored | The block and the proceeds belong to the custodian PDA `["custody", listing]`, the escrow to `["custody", book]`: never created, never delegated, signing through the program. Checked on every run: an undelegation signed by another wallet is refused |
| (b) May `settle` undelegate two eatas and commit the listing in one transaction? | Yes: one transaction of 152,006 compute units, the listing back on mainnet 358 to 766 ms later and both eatas with it | nothing to split |
| (c) Where does a delegated eata's balance show, and does the undelegation write it back? | In the rollup at the owner's associated token account, as an ordinary token account that SPL transfers move (the eata itself keeps its old balance there), if that account exists on mainnet when the rollup first loads it: an eata delegated without one stayed invisible, and a transfer to it failed. Undelegating writes the balance into the eata on mainnet, 80 bytes (owner, mint, amount, then its bump), not the crate's 72; `WithdrawSplTokens` then pays it out, with the owner first, not sixth as the official builder has it | Bidders open their associated accounts before their eatas go in; `withdraw_listing` makes the withdrawal itself in the deployed order and reads an 80-byte eata |
| (d) Which vault token account does the ephemeral token program use? | The vault PDA's associated token account, recorded in the 65-byte vault (mint, token account, bump); initialising a vault with any other account fails ("Associated address does not match seed derivation") | none: the client already used it; now checked |
| (e) What can another wallet read through the door? | Not the book (reserve and bids: answered as if it did not exist, also to the agent that opened it) and not a bid's instruction data. Token balances, yes: see "Not verified" above | the app already says so |
| Anything else? | `close_book`'s call in the rollup was refused after it ran, because it sent the mandate's USDC vault, a mainnet account the rollup does not hold, writable ("Immutable account ... has been modified") | it goes read-only in that call |
| (f) Can an eata carry a permission that hides its balance? | (A round 4 probe whose log a disk cleanup removed; commit 291f0e5 records what it saw.) Yes, but Broker cannot use one: `CreateEphemeralAtaPermission` plus `DelegateEphemeralAtaPermission` made the door answer the account as absent (getTokenAccountBalance 0) to everyone but its owner, and plain token transfers still went through, but the door then answered HTTP 403 to any transaction that touched the account through another program: a bid from a permissioned dollar account, a refund into it, and every bid, settlement and refund once the escrow had one | every bid locks the same amount instead (below) |
| (g) Does a winner that leaves the rollup block settlement? | It did: with carol's token account and dollars undelegated after she bid, `settle` paying her in the rollup failed for everyone (`{"InstructionError":[0,"Immutable"]}`, "Program Tokenkeg... failed: Account is immutable") | `settle` pays nobody in the rollup; `withdraw_listing` pays the winner on mainnet. The same scenario now passes |
| (h) Can the listing's eatas be closed? | Yes, with `CloseEphemeralAta` (10) in the order the deployed program checks: the owner signing, the eata, a recipient, for an empty eata; the official builder's order (owner read-only, a payer signing) is refused (`require!(owner_info.is_signer()) failed, close_ephemeral_ata.rs:26`), a non-empty eata too (`ephemeral_ata.amount == 0`, line 39), and another signer (`IncorrectAuthority`). The recipient got the eata's 1,447,680 lamports | the custodians close their eatas in `withdraw_listing` and `close_book`; bidders close theirs |
| (i) Where did 15,000,000 lamports of `delegate_listing`'s spend go? | To the delegation program's fees: each undelegation keeps 3,000,000 lamports of the delegation record's and metadata's rent (300,000 to its fees vault, 2,700,000 to the validator's) and returns the rest to whoever paid it: 1,286,400 of the 16,286,400 for the listing's five | nothing to recover: it is the price of five delegations (`docs/cost.md`) |
| (j) Can an outsider give the escrow's eata a permission mid-auction? (review, 11 Dec) | Yes: `CreateEphemeralAtaPermission` with flag 0 and `DelegateEphemeralAtaPermission`, sent by a wallet with no role, on the delegated escrow's eata with two bids in. The door then answered the escrow as absent and HTTP 403 to a refund and to `settle`; the rollup's own port took both | none possible in Broker: see "Not verified" |
| (k) Does an address funded on Solana before the rollup creates there still block it? (round 5) | Yes before: the kit's spike showed the Magic, Hydra and permission programs refusing a funded address, and Broker's board, crank and the book's permission sat at addresses anyone could work out. At this round's code (`--squat`): a stranger funded the old board, crank and permission addresses and the board's and the sealed bids' addresses at the nonce the client tried first; those two were refused with `AddressTaken` (0x6B0A) before anything was created and the next nonce made them; the old addresses changed nothing | nonces everywhere the rollup creates (see "Verification") |
| (l) Does an account made and sealed in one instruction stay unreadable? (round 5) | Yes: `Bids`, made by `create_ephemeral` and sealed by the same `open_auction`, was answered as missing through the door to an outsider, to the agent that opened the auction and to a caller with no token; the book, unsealed now, read back with no reserve and no bid; the bids went into `Bids`, the book counting them | the book's bids and reserve moved there |
| (m) Do `settle`'s undelegations land in one Solana transaction? (round 5) | No: the listing's and its two eatas' each in their own transaction, all three in one slot (`close_book`'s two likewise) | no action could withdraw the eatas as they land: the window is stated in "Not verified" |
| (n) Does the rollup undelegate again an eata already home? (round 5) | No: "instruction modified data of a read-only account" (`ReadonlyDataModified`, the Magic program), so settle's retry, which sent the eatas again with the listing's commit, could never re-commit a listing whose eatas had landed | the retry sends only the listing's commit |
| (o) Can `close_book`'s call in the rollup be sent again? (round 5) | No: a second one, sent as soon as the first was confirmed there, was refused (0x6b01), the book marked released | the retry form, a minute after the last |
| (p) What do the deposit and the delegations cost in one instruction? (round 5) | `delegate_listing` with the deposit: 1,166 bytes as the script sent it and 160,027 compute units on the local rollup (the agent adds a compute-limit instruction: 1,204 bytes) | `list_block` no longer deposits |
| (q) Can an eata that went home be sent home again after a stranger delegates it back? (round 5) | No: the custodian's proceeds eata, home with the winner's lock, delegated back to the rollup's own validator by a stranger: the rollup kept its associated token account as `settle`'s undelegation left it (owned by the delegation program) and refused `settle`'s release form for 21 s, "required to be writable and delegated in order to be undelegated"; `withdraw_listing` waits for that eata (0x6b01), so the mandate stays live (`--crank --strand`, 48 of 49) | none in Broker: see "Not verified" |

## How it works

1. **Mandate.** The owner signs `create_mandate`: tokens move into a vault owned by the mandate account, which records the agent's key and the limits.
2. **Listing.** The agent measures the token's pools and lists everything left as one block (`list_block`). In rollup mode the listing and its book are delegated; in the private rollup the block's, the proceeds' and the escrow's token accounts go with them through MagicBlock's ephemeral token program, the block deposited in the very instruction that delegates them (`delegate_listing`), so no eata holds it undelegated. Those belong to two custodian PDAs of the program that are never delegated: only an eata's owner may take it back out of the rollup, and the rollup will not take that from an owner it holds as delegated. Their addresses end with a nonce from `list_block`, so nobody can prepare their eatas before the listing exists.
3. **Auction.** `open_auction` makes the listing's sealed bids (private rollup: an ephemeral account at a fresh nonce, sealed in the same instruction), then sets the reserve there: the higher of the owner's minimum and what the pools would pay for the whole block. The reserve is not secret: it follows from the listing and the public reference board. In the private rollup a bid is a price and a quantity in a book no wallet can read, and every bid locks the same amount in escrow, the listing's `bid_lock` (the agent sets the whole block at the reference price), whatever it offers: token balances there are readable, so a lock of the bid's own cost would give it away. On a ledger everyone reads, a bid is a hash opened after the deadline and locks what the bidder chooses.
4. **Clearing.** `clear` (no signer: a Hydra crank at the deadline, the agent, or anyone) picks the highest price at or above the reserve, earliest first. A cancelled or expired mandate clears as unsold whatever the bids were.
5. **Settlement.** `settle` swaps tokens and dollars and in rollup mode commits the listing back to mainnet; `withdraw_listing` then returns the unsold tokens and the proceeds to the vaults (as a post-commit action where it fits, by hand otherwise; it is permissionless and idempotent). In the private rollup the winner is paid on mainnet, by `withdraw_listing`, at its own associated token accounts: its tokens and the rest of its lock. Paying it in the rollup failed for everyone when the winner had taken its accounts out after bidding. If its accounts are not open, its part waits in the listing's accounts and any later call pays it. Losers claim their locks back; anyone can send a refund and it is always paid to the bidder. A commit that does not land is asked for again a minute later (`settle`, and `close_book`'s retry form), and an eata whose undelegation did not land by the release forms; the agent sends both. The local rollup refused a release form, and whether it takes the others is not shown (see "Not verified").
6. **Relist or slice.** An auction that sold nothing is run again, up to three per mandate. Otherwise the agent sells the remainder through the one swap program the config allows; the program checks the vaults afterwards: exactly the slice left, at least `qty * min_px` arrived, nobody gained authority over a vault.
7. **Close.** The owner (or anyone, after expiry) closes the mandate and both vaults pay out to the owner's own token accounts.

The agent's rules (`agent/src/rules.rs`): a slice is the smallest of the owner's cap, a tenth of net buying over the last five minutes and what is left; it fires only if it would move the measured pool by at most 50 bps and the route's quote after slippage clears the minimum price. The model may suggest an auction length of 5, 15 or 60 minutes; the rules take it only if it fits before the expiry. In the private rollup every bid locks the whole block at the reference price (`rules::bid_lock`), the agent leaves clearing to the Hydra crank for 30 s after the deadline, and each of its keys logs in to the rollup's front door by signing the door's challenge (`agent/src/net.rs`). `docs/architecture.md` has the accounts, the instructions, the trust boundaries, what the private rollup hides and what it does not, and the open questions.

## How CoinGecko API is used

CoinGecko's onchain GeckoTerminal endpoints supply the hosted simulator, connected app and rollup seller. The public Worker serves `GET /v1/market` from three allowlisted JUP/USDC pools and `GET /v1/market?symbol=PRCL` from a direct Orca PRCL/USDC pool. One upstream request covers both. For each token separately, it weights prices by USDC-side liquidity and nets the pools’ signed five-minute USD buying before converting it to token units. The model assumes a dollar equals one USDC and uses a 30 bps fee when a pool omits its fee. A missing or stale observation disables new simulations. [Build, cache and replay details](deploy/cloudflare/README.md) cover how the public version works. The offline build and local on-chain rehearsals use synthetic prices.

| Endpoint | Used for | Every |
| --- | --- | --- |
| `/onchain/networks/solana/tokens/{mint}/pools` | the token's pools and their reserves: which pools to measure | 5 min per live token (agent); 30 s cache (Worker) |
| `/onchain/networks/solana/pools/multi/{pools}?include_composition=true` | both sides' liquidity, the pools' own prices and fees: the token's pools seen as one constant-product pool at the market's price. That gives the reference price, the dump estimate, the auction's reserve and a slice's impact | 30 s per live token |
| `/onchain/networks/solana/pools/{pool}/trades` | net buying over five minutes, which sizes each slice | 30 s per live token |
| `/onchain/networks/solana/tokens/{mint}` | name, symbol, decimals and price in the mandate form | on demand, 30 s cache |
| `/onchain/networks/solana/pools/{pool}/ohlcv/minute?aggregate=15&token={mint}` | the report's market line | on demand, 30 s cache |

The key lives only in the Worker (`worker/src`), which proxies the onchain paths for the agent and refuses any other. The agent uses rollup-kit's `feed-kit` client and its decoders through it: a call budget, retries, `Retry-After`, and a refusal to start when its polling plan would outrun the month's quota (two live tokens fit the paid plan's 500,000 calls a month; `runner::polls` is tested).

**What the live tests found** (10 Dec, `agent/tests/live.rs`, `worker/test/live.test.ts`): a token's pool list carries no composition and no fee, even with `include_composition=true`, so round 1's measurement, made from that list, would have measured no real token; it now reads composition from `pools/multi`, which has both sides and `pool_fee_percentage` (null where a venue states no fee: 0.30% is used). And summing the pools' token sides priced BONK at 0.60 of its market price with a 70% spread between pools, which the program's 5% confidence cap refuses; the token is now priced at the pools' own price, weighted by the dollars on their other side, with those dollars as the depth. On BONK's real pools the reference is then within 0.5% of the deepest pool's price with a 0.7% spread. Fixtures keep the confirmed shapes with invented values.

**Single-ledger rehearsals must use synthetic prices.** The board is a regular account and the transaction history persists. The seller requests only `/v1/fixtures` in this mode. The test server in `scripts/agents-e2e.mjs` supplies the samples. The real Worker returns 404 on that route. Never proxy live data through it.

In rollup mode the seller verifies its RPC identity and the reporter’s against the configured validator at startup. Confirm data rights and retention before connecting a live feed.

* API responses live in memory only: 30 seconds in the agent and the Worker.
* Each post overwrites a slot on the ephemeral reference board. The board is never committed. Clearing removes the reserve from the book.
* The base ledger records the mandate, locks and settlement. A private listing's lock depends on the measured price. Confirm permission to record that derived amount before using live data.
* The decision log expires market inputs, explanations and estimates for unexecuted steps at 24 hours. The seller checks expiry on each tick and before serving decisions or reports. Fills and transaction signatures remain available (`agent/src/log.rs`).

Attribution: "Data by CoinGecko API" (linked to https://www.coingecko.com/en/api) and "On-chain data provided by GeckoTerminal" (linked to https://www.geckoterminal.com) are in the footer of every page and beside every card and chart that shows CoinGecko data, and in every display answer of the Worker. `web/features/attribution.test.ts` fails if a page that uses a CoinGecko data hook lacks them; `scripts/smoke-web.sh` checks the served pages.

The report compares the average price on all sold tokens with the estimated price per token for the latest listed block. The agent records the quoted amount as `dump_qty` in token atoms. A relisted block may be smaller than the original order. Different sale sizes can affect the price, so the report labels both quantities and warns when they differ. The percentage excludes the unsold balance. Missing or invalid size metadata hides the comparison. The estimate expires after 24 hours. Missing fill rows are flagged separately and do not change the vault totals.

The dump estimate treats the pools as constant-product. Concentrated liquidity pays more near the current price, so the estimate is low for such pools and the reported improvement is flattering to that extent. The app says so next to the number.

## How Solana is used

One Pinocchio program (`programs/broker`, `no_std`, no allocator) on rollup-kit.

| Account | Where | Holds |
| --- | --- | --- |
| `Config`, `Mandate`, two vaults | mainnet, never delegated | roles, the allowed swap program; the owner's limits and running totals; the tokens and the proceeds |
| `Payer` | delegated | pays commit fees, sponsors the reference board, the sealed bids, their permission and the crank, and keeps the board's nonce; topped up from mainnet |
| `Listing`, `Book` | created on mainnet, delegated for the auction | one block sale and its outcome; the book counts the bids, and outside the private rollup holds the reserve and up to 16 bids |
| `Bids` | rollup only (ephemeral, private rollup) | the reserve and up to 16 bids, sealed in the instruction that makes it, at `["bids", book, nonce]` (the reserve can still be worked out from the public reference board) |
| block, proceeds, escrow | token accounts of the listing and the book: program PDAs (local mode), or in the private rollup associated accounts of the custodians `["custody", listing, nonce]` and `["custody", book, nonce]`, backed by ephemeral token accounts | the block on sale, the winner's payment, every bid's lock |
| `RefBoard` | ephemeral on the rollup, persistent in synthetic single-ledger tests, at `["ref", nonce]` | price, pool reserves and fee for each token |

Mainnet instructions: create, cancel and close a mandate; list and delegate a block; `withdraw_listing`; `slice_swap`. Rollup instructions: the reference board, `open_auction`, `place_bid`, `reveal_bid`, `clear`, `settle`, `claim_refund`, `close_book`. `Config.validator` picks the mode: all zeros is local mode, where no MagicBlock call is made and one ledger runs everything.

MagicBlock: delegation of the payer, the listing and its book; ephemeral accounts for the reference board and the sealed bids, each at a nonce nobody can know before it exists (rollup-kit's rule against an address funded first); commit-and-undelegate with a post-commit action (rollup-kit's, byte-checked against the official crate); the top-up of a delegated fee payer; and in the private rollup (cargo feature `per`, through `ephemeral-rollups-pinocchio` 0.18.2) a permission with no members that seals the bids, a Hydra crank that clears at the deadline, and the ephemeral SPL token program for the listing's tokens. Privy: the owner's embedded wallet signs three mainnet transactions (create, cancel, close); the agent's server wallet is limited by policy to this program, and the agent enforces the same rule before asking for a signature (`agent/src/privy.rs`).

## Verification

The commands behind "What is verified", beyond the test commands in "Setup":

```sh
python3 scripts/mutate.py            # default build: 65 of 65 killed (about 8 minutes on a busy machine)
python3 scripts/mutate.py --per      # the private path: 34 of 34 killed (about 8 minutes)
pnpm check:secrets                   # no key material in the tree
# live CoinGecko checks, with a key in the environment of one command:
(cd agent && cargo test --test live -- --ignored)
COINGECKO_LIVE=1 pnpm vitest run worker/test/live.test.ts
# no key in the client bundle (after the build above): the first two print 0; the third prints only
# "-----BEGIN PUBLIC KEY-----" and "-----BEGIN PRIVATE KEY-----", the prefixes the jose library (via Privy)
# checks a key string against in importSPKI and importPKCS8, and no CoinGecko key:
grep -rlE "COINGECKO_API_KEY|PRIVY_APP_SECRET|PRIVY_AUTHORIZATION_KEY|SERVICE_TOKEN|CLOUDFLARE_AI_TOKEN|ANTHROPIC_API_KEY|JUPITER_API_KEY|KEYPAIR_JSON|PRIVY_VERIFICATION_KEY" web/.next/static | wc -l
grep -rl "x-cg-pro-api-key\|pro-api.coingecko.com" web/.next/static | wc -l
grep -rhoE "CG-[A-Za-z0-9]{20,}|-----BEGIN [A-Z ]*KEY-----" web/.next/static
```

The third grep's wider form, which also looks for 64-byte base58 secrets and byte-array keypairs, matched only library constants (zero buffers, curve constants, a hex-encoded URL, and a base64 image inside the `x402` package Privy depends on).

## Layout

```
programs/broker/src/      lib, state, error, config, mandate, listing, auction, slice, reference, token, sealed (per)
programs/broker/tests/    common, runtime_{mandate,auction,slice,property,rollup,sealed}, abi_fixtures, mock_swap/
clients/broker/           src/{constants,pda,accounts,instructions,private,errors,math}.ts  fixtures/{broker,private}.json  test/
agent/src/                rules, seller, chain, llm, log, report, depth, jupiter, privy, api | net, runner, bidder, main   tests/{live,local_validator}.rs
worker/                   src/{index,coingecko,auth}.ts  test/{worker,live}.test.ts  wrangler.jsonc
web/                      app/ (pages, attribution), features/ (chain, model, hooks, tests)
scripts/                  practice.mjs, init, local-e2e (private rollup), devnet-e2e (local mode), agents-e2e (local mode, or --private), fixture-server, smoke-web.sh, browser.mjs, mutate.py, secret-scan.sh
docs/                     architecture.md, runbook.md, screenshots/
```

## Kit gaps

What Broker carried in round 4, rollup-kit now has, and Broker uses it (round 5): `per::spl::CloseEphemeralAta` and `closeEphemeralAta`, feed-kit's `door_login` and `door_rpc`, `load_espl_programs`, the Hydra id and `crankPda`, `read_nonce`, `crank::nonce_seed`, `withFreshNonce`. What the kit does not answer, Broker works around rather than copies:

* **A delegated account's permission** can be blocked by funding its address (it follows from the account's, public once the account is on Solana), and the kit has no fix. Broker no longer seals a delegated account: the private bids live in an ephemeral account made and sealed in one instruction at a fresh nonce (the pattern the kit argues is safe; this is its first run on a local private rollup in Broker).
* **Release forms**: nothing in the kit sends again an eata whose undelegation did not land; Broker's `settle` and `close_book` have their own (`sealed::release_listing`, `sealed::release_escrow`), and the local rollup refused them in the one such state a run could make (`--strand`). The kit's notes on eatas do not say that the rollup keeps an eata's associated account as an undelegation left it, so that an eata delegated again after going home cannot be undelegated.

## What changed from the design

* Bids have a second mode, commit and reveal (`reveal_bid`), for a ledger everyone reads. A private listing refuses it: its bidders choose their locks, which the rollup's balances would show.
* A bid must be for at least a sixteenth of the block, one bid per bidder.
* Each auction lasts at most 24 hours. Clearing removes its reserve. A stalled auction still needs a clearing call.
* In the private rollup the reserve and the bids are not in the book but in `Bids`, an ephemeral account `open_auction` makes and seals in one instruction at a fresh nonce (`Book.sealed` says it exists); `place_bid` refuses a private listing before that (`NotSealed`). The book itself is not sealed: a delegated account's permission can be blocked by funding its address first.
* Every account the rollup creates, and the custodians, are at a nonce: the board `["ref", nonce]` (the payer keeps it), `Bids` and the crank (the book keeps the auction's), the custodians (the listing and the book keep `list_block`'s).
* `delegate_listing`, not `list_block`, deposits the block, in the instruction that delegates the eatas.
* `settle`'s retry schedules only the listing's commit; `settle` and `close_book` have release forms, and `close_book` a retry form.
* The Hydra crank is optional: `clear` takes no signer, so the agent or anyone clears at the deadline when no cranker runs.
* In ephemeral custody `settle` schedules no action: `withdraw_listing` needs 18 accounts and an action carries 12. It is sent by hand.
* In ephemeral custody the token accounts belong to two custodian PDAs, not to the listing and the book (the local rollup showed why: "What the local rollup settled").
* The market is measured from `pools/multi` at the pools' own price (live tests, above).
* The agent relists after an auction that sold nothing, up to three auctions.
* In the private rollup every bid locks the listing's `bid_lock`, not its own cost, and may cost no more than that (`OverLock`); the winner gets the difference back. Token balances there are readable, so the exact cost would give each bid away.
* In the private rollup the winner is paid on mainnet by `withdraw_listing`, not in the rollup by `settle`.
* With a real program ID, an ordinary build refuses a validator with `NeedsPrivateBuild`. A `per` build returns `PrivateCustodyDisabled` unless explicitly compiled for a local custody test. This prevents new exposure and cannot release funds that are already frozen.
* Vaults are PDAs `["vault", mandate, mint]`, not associated token accounts.
* The agent uses Claude if configured, otherwise Workers AI if configured. Without a model the owner fills in the form and the rules supply the explanation.
* One preconfigured agent wallet serves every mandate. A Privy authorization key can sign requests for it. Per-user wallet provisioning is still open.
* The agent is `agent/` with its own lockfile, as Equinox keeps its services.

## Risks

Buyers from a cold start (the house buyer covers a demo). The depth estimate is rough for concentrated pools. In the private rollup a watcher of token balances learns how many bids there are and who sent them, and a bidder needs the whole lock to bid at all. Arranging block sales and running a house buyer may count as regulated dealing. Reference data from one source: before real money, anything that sets a price needs a second source or an agreement with CoinGecko.

### Private CI

GitHub Actions checks out [rollup-kit](https://github.com/Ansh-699/rollup-kit) as a sibling directory at `653b91a022e0a3da1eba3ff4c58be076f8f50b1f`. The repository secret `ROLLUP_KIT_SSH_KEY` holds a dedicated read-only key. To reproduce locally, clone the kit beside this project, check out the pinned revision and run `pnpm install --frozen-lockfile` in the kit first.
