# Broker

An agent that sells a block of a thinly traded Solana token without dumping it. The owner moves tokens into a vault and states limits (minimum price, largest slice, deadline). The agent offers the whole block in a sealed-bid auction, settles with the winner, then works what is left into the market's own buying in small slices. A report sets the price it achieved against what dumping everything at once was estimated to fetch.

Long Tail hackathon, AI Agents track. Built from 9 Dec 2026 on [rollup-kit](../rollup-kit): a Pinocchio program, a Rust agent, a MagicBlock rollup, Privy, CoinGecko data, a Cloudflare Worker.

**The agent cannot take the tokens.** The program, not the agent, enforces every limit: no sale below the owner's minimum price (at clearing and on every slice), no slice larger or sooner than the owner allowed, nothing after expiry, and the owner can cancel at any time. Tokens and proceeds only ever sit in the mandate's vaults, and only `close_mandate` pays out, to the owner. The language model writes words and never holds a key.

## Status

Nothing has touched devnet or mainnet: there were no keys. "Verified" below means a command in this README ran and passed on 9 Dec 2026. The furthest it has gone is a local `solana-test-validator`, where the program, the client and the agent binary ran a whole mandate.

| Claim | How it was checked |
| --- | --- |
| The program builds for SBF | `pnpm build:program` (cargo-build-sbf 4.5.0, platform-tools v1.57; Equinox pins 4.1.0 and v1.54, not tried here) |
| Every instruction works and refuses what it should, in local mode | `cargo test -p broker --features runtime-tests`: 39 auction, 17 mandate and 15 slice tests in LiteSVM on the built `.so`, with a mock swap program that can misbehave four ways |
| The money adds up over random histories | `runtime_property`: 8 seeded walks of 500 steps (direct and commit-and-reveal bids, hostile callers, a dishonest swap venue). After every step tokens and USDC are accounted to the atom and proceeds are at or above `sold * min_px` |
| Rollup mode is well formed | 15 `runtime_rollup` tests: delegation of the payer, the listing and the book against the **real** delegation program binary (3 tests; they pass silently without it, so run with `DLP_SO` set as below), commits and the follow-up action against rollup-kit's **mock** Magic program, byte-compared with the official crate |
| The one MagicBlock call this repo encodes itself matches the official crate | `tests/encodings.rs`: 3 tests against `magicblock-magic-program-api` 0.10.1 |
| The TypeScript client matches the program byte for byte | `pnpm test`: 9 tests reproduce errors, opcodes, limits, layouts, PDAs, live account bytes, the price maths and one accepted instruction of every opcode from a fixture a LiteSVM run writes. `abi_fixtures.rs` fails when the fixture is stale or an opcode is missing from it |
| The agent's rules, form validation, log, report, pool measurement and instruction builders | `cargo test` in `agent/`: 68 tests. Its builders reproduce 18 recorded instructions from the same fixture |
| A whole mandate on a real validator, in local mode with commit-and-reveal bids | `node scripts/devnet-e2e.mjs ... --l1 localnet --send` on solana-test-validator 4.4.1 with the built `.so`: 26 transactions through the TypeScript client, 11 of 11 checks. Mints, mandate, listing, two sealed bids, reveals, clearing, settlement, refund, withdrawal, a slice through the mock venue, four refusals (clearing early, a slice under the minimum, a slice over the cap, a stranger closing), payout; every balance to the atom |
| The agent binary runs a mandate unattended | `node scripts/agents-e2e.mjs`: the seller and two buyer processes against that validator, with CoinGecko and Jupiter replaced by an HTTP server in the script that serves **made-up** data. 13 of 13 checks: listed, reference posted, auction opened, sealed bids and reveals, cleared, settled, withdrawn, loser refunded, book closed, two slices 30 seconds apart, the decision log and the report through the agent's API. The first run found a real bug (a slice asked for a signature from the mandate and the validator refused the transaction); fixed, with a test |
| The agent's RPC calls and local signer on a real ledger | `cargo test --test local_validator -- --ignored` after the script above: 1 test |
| The Worker's routes, proxy allowlist, caching and Privy token check | `pnpm test`: 18 tests on the handler with the outside world injected |
| The web app's arithmetic, its form rules and what the owner signs | `pnpm test`: 18 tests. The create, cancel and close transactions the pages build equal the instructions the program accepted. `pnpm typecheck` in `web/` passes against Next 16.3.5 and Privy 3.42.0 |
| The program's rules are tested, not just present | `python3 scripts/mutate.py`: 59 one-rule mutations of the program (drop a check, widen a comparison, round the other way), each built for SBF and run against the LiteSVM suites. All 59 make a test fail. The first run left one alive (USDC as the token to sell was refused only by accident of an address); a test was added for it |

Not verified, because it needs devnet, a key or a mainnet venue:

* Everything a real rollup does: that a commit lands, that the `withdraw_listing` action runs after the undelegation, its cost, what a failed action leaves behind (the program lets anyone replay it; that path is tested against the mock).
* **The private rollup.** `programs/broker/src/sealed.rs` (cargo feature `per`: sealing the book, the Hydra crank that clears at the deadline, ephemeral token accounts) compiles for SBF and has never run. The local suites pass against a `per` build because local mode never enters it.
* **Token custody in a rollup.** The rollup tests keep the listing's tokens in ordinary SPL token accounts, which one LiteSVM ledger lets every instruction write. A real rollup writes only delegated accounts. Until the sealed-swap spike passes, the working configuration is local mode (one ledger) with commit-and-reveal bids.
* The agent against the real services: CoinGecko's onchain endpoints (its decoders have only seen hand-written samples and the made-up server), Jupiter (a real route has intermediate accounts the mock does not), Privy, Workers AI. The house buyer's loop has not run at all, and neither has rollup mode in the agent.
* The Worker deployed. The web app built, opened in a browser, or signed in through Privy: it is type-checked only.

## Setup

```sh
export CARGO_TARGET_DIR=<shared target directory>   # optional
export CARGO_INCREMENTAL=0
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"

# Program
pnpm build:program && pnpm build:mock-swap
DLP_SO=<path to a delegation program dlp.so> cargo test -p broker --features runtime-tests   # 106 tests
pnpm generate:fixtures      # after changing a layout, an error or an instruction
pnpm check:fixtures
python3 scripts/mutate.py   # about ten minutes; restores the source after every mutant

# A private-rollup build, and the local suites against it
cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint,per --sbf-out-dir target/deploy-per

# Client and Worker
(cd ../rollup-kit && pnpm install)    # builds rollup-kit-web's dist/
pnpm install && pnpm test && pnpm typecheck    # 45 tests: client 9, Worker 18, web 18
(cd web && pnpm install && pnpm typecheck)     # about 1.1 GB of node_modules

# Agent (its own workspace; links the system libsqlite3)
(cd agent && cargo test && cargo clippy --all-targets)        # 68 tests, 1 ignored

# End to end on a local validator (throwaway keys, a ledger you delete afterwards)
solana-test-validator --reset --ledger <dir> --rpc-port 18899 \
  --bpf-program <broker id> target/deploy/broker.so --bpf-program <any address> target/deploy/mock_swap.so
node scripts/devnet-e2e.mjs --program <broker id> --swap <that address> --l1 http://127.0.0.1:18899 --send
(cd agent && BROKER_E2E_RPC=http://127.0.0.1:18899 BROKER_PROGRAM_ID=<broker id> cargo test --test local_validator -- --ignored)
# on a fresh ledger, about eight minutes:
(cd agent && cargo build)
node scripts/agents-e2e.mjs --program <broker id> --swap <that address> --l1 http://127.0.0.1:18899 \
  --agent-bin <target dir>/debug/broker-agent --data-dir <empty directory>
pnpm check:secrets
```

Without `BROKER_PROGRAM_ID` the program is built for the placeholder address `7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw`, which a local validator can load with `--bpf-program`. Both scripts are a dry run without `--send` (the agents script is local only and always sends).

A deployable build needs a program id: `BROKER_PROGRAM_ID=<base58> pnpm build:program`. `.env.example` lists every variable by name. Without `DLP_SO` the three tests against the real delegation program print a notice and pass; rollup-kit's README says where to get the binary.

## How it works

1. **Mandate.** The owner signs `create_mandate`: tokens move into a vault owned by the mandate account, which records the agent's key and the limits.
2. **Listing.** The agent measures the token's pools and lists everything left as one block (`list_block`). In rollup mode the listing and its book are delegated.
3. **Auction.** `open_auction` sets a hidden reserve: the higher of the owner's minimum and what a constant-product pool would pay for the whole block. Buyers lock their full cost in escrow when they bid. In the private rollup the book is sealed and a bid is a price and a quantity; on a ledger everyone can read, a bid is a hash that is opened after the deadline.
4. **Clearing.** `clear` (anyone; a crank in the private rollup) picks the highest price at or above the reserve, earliest first. A cancelled or expired mandate clears as unsold whatever the bids were.
5. **Settlement.** `settle` pays tokens to the winner and the payment to the listing, returns the winner's change, and in rollup mode commits the listing back to mainnet with `withdraw_listing` as the action that follows. That action is permissionless and idempotent, so anyone can replay it if it is dropped. Losers claim their locks back; anyone can send a refund and it is always paid to the bidder.
6. **Slices.** The agent sells the remainder through the one swap program the config allows. The program checks the vaults afterwards: exactly the slice left, at least `qty * min_px` arrived, and nobody else gained any authority over a vault.
7. **Close.** The owner (or anyone, after expiry) closes the mandate and both vaults pay out to the owner's own token accounts.

The agent's rules (`agent/src/rules.rs`): a slice is the smallest of the owner's cap, a tenth of net buying over the last five minutes, and what is left; it fires only if it would move a constant-product pool by at most 50 bps and the route's quote after slippage clears the minimum price. The model may suggest an auction length of 5, 15 or 60 minutes; the rules take it only if it fits before the expiry.

`docs/architecture.md` has the accounts, the instruction table, the trust boundaries and the open questions.

## How CoinGecko API is used

CoinGecko's onchain (GeckoTerminal) endpoints are the agent's only view of the market:

| Endpoint | Used for | Every |
| --- | --- | --- |
| `/onchain/networks/solana/tokens/{mint}/pools?include_composition=true` | Pool reserves on both sides, prices and fees: the token's pools are summed into one constant-product pool. That gives the dump estimate, the auction's reserve and the impact of a slice | 30 s per live token |
| `/onchain/networks/solana/pools/{pool}/trades` | Net buying over five minutes, which sizes each slice | 30 s per live token |
| `/onchain/networks/solana/tokens/{mint}` | Name, symbol and decimals in the mandate form | on demand, 30 s cache |

The key lives only in the Worker (`worker/src/coingecko.ts`), which proxies those paths for the agent and refuses any other. The agent uses rollup-kit's `feed-kit` client through it: call budget, retries, `Retry-After`, and a refusal to start when the polling plan would outrun the month's quota.

Data rule, following CoinGecko's terms (nothing kept or derived beyond a 24 hour cache):

* API responses live in memory only: 30 seconds in the agent and in the Worker.
* Reference values (mid price, reserves, fee) go to the reference board, a rollup-only account that cannot be committed and is overwritten on every post. The one value derived from it that the program stores, the book's reserve price, is zeroed when the auction clears, before the book can reach mainnet.
* Mainnet holds only the product's own outcomes: what the owner agreed, what was sold, for how much, to whom.
* The decision log keeps market inputs and the reason text for 24 hours, then blanks them and keeps the rule, the outcome and the transaction (`agent/src/log.rs`). The report therefore shows the dump estimate for 24 hours after a listing and says so afterwards.

"Powered by CoinGecko" is on every Worker answer that carries data and on every page that shows it.

The dump estimate assumes constant-product pools. Concentrated liquidity pays more near the current price, so the estimate is low for such pools and the reported improvement is flattering to that extent. The report page states this next to the number.

## How Solana is used

One Pinocchio program (`programs/broker`, `no_std`, no allocator) on rollup-kit.

| Account | Where | Holds |
| --- | --- | --- |
| `Config`, `Mandate`, two vaults | mainnet, never delegated | roles, the allowed swap program; the owner's limits and running totals; the tokens and the proceeds |
| `Payer` | delegated | pays commit fees, sponsors the reference board |
| `Listing`, `Book` | created on mainnet, delegated for the auction | one block sale and its outcome; the hidden reserve and up to 16 bids |
| block, proceeds, escrow | token accounts of the listing and the book | the block on sale, the winner's payment, every bid's lock |
| `RefBoard` | rollup only (ephemeral) | per token: mid price, pool reserves, fee |

Mainnet instructions: create, cancel and close a mandate; list and delegate a block; `withdraw_listing`; `slice_swap`. Rollup instructions: the reference board, `open_auction`, `place_bid`, `reveal_bid`, `clear`, `settle`, `claim_refund`. `Config.validator` picks the mode: all zeros is local mode, where no MagicBlock call is made and one ledger runs everything.

MagicBlock: delegate-on-demand for the listing and its book, an ephemeral account for the reference board, commit-and-undelegate with a post-undelegation action, and (feature `per`, unproven) a sealed book, a Hydra crank and ephemeral token accounts. Privy: the owner's embedded wallet signs three mainnet transactions (create, cancel, close); the agent's server wallet is limited by policy to this program, and the agent enforces the same rule before asking for a signature (`agent/src/privy.rs`).

## Layout

```
programs/broker/src/      lib, state, error, config, mandate, listing, auction, slice, reference, token, sealed (per), kit_gaps
programs/broker/tests/    common, runtime_{mandate,auction,slice,property,rollup}, encodings, abi_fixtures, mock_swap/
clients/broker/           src/{constants,pda,accounts,instructions,errors,math}.ts  fixtures/broker.json  test/
agent/src/                rules, seller, chain, llm, log, report, depth, jupiter, privy, api | net, runner, bidder, main
worker/                   src/{index,coingecko,auth}.ts  test/  wrangler.jsonc
web/                      the app (see web/README.md for its state)
scripts/                  devnet-e2e.mjs, agents-e2e.mjs (local validator), mutate.py, secret-scan.sh
docs/architecture.md
```

## Kit gaps

`programs/broker/src/kit_gaps.rs` holds what rollup-kit lacks: a commit-and-undelegate intent that carries an action to run after the account is handed back (the kit has each half, not the two together). Byte-checked against the official crate; it belongs in the kit.

## What changed from the design

* Bids have a second mode, commit and reveal (`reveal_bid`, opcode 17), because the private rollup is unproven: a sealed book needs it, a public ledger needs the fallback.
* A bid must be for at least a sixteenth of the block, and one bid per bidder, so sixteen entries cannot be stuffed with dust.
* The book's reserve is zeroed at clearing and the auction is at most 24 hours, so nothing derived from CoinGecko data outlives a day on chain.
* `settle` can be sent again a minute later for a delegated listing whose commit never landed.
* Vaults are PDAs `["vault", mandate, mint]`, not associated token accounts.
* The language model is Cloudflare Workers AI behind a trait, not Claude: there is no Anthropic key. Variables: `CLOUDFLARE_ACCOUNT_ID`, `CLOUDFLARE_AI_TOKEN`, `BROKER_MODEL`.
* One agent wallet serves every mandate (app-owned Privy server wallet or a local key). Per-user agent wallets and Privy authorization signatures are not built.
* The agent lists the whole remainder once, then slices. It does not relist.
* The agent is `agent/` with its own lockfile, as Equinox keeps its services.

## Risks

Buyers from a cold start (the house buyer covers a demo). The depth estimate understates concentrated pools. Arranging block sales and running a house buyer may count as regulated dealing. Reference data from one source: before real money, anything that sets a price needs a second source or an agreement with CoinGecko.
