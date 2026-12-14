# Broker · Long Tail AI Agents

Broker sells a block of a thin token without dumping it into the pool. A seller signs one mandate that names a hosted agent and sets four limits: a minimum price, a largest slice, a minimum gap between slices and a deadline. The agent first offers the whole block in a sealed-bid auction. Bids are commitments (hashes) until the deadline and are revealed after it. What the auction does not sell, the agent works through a real exchange on Solana devnet, Orca Whirlpools, in slices. The program checks every slice after the swap: exactly the slice left the vault, at least the minimum price arrived, and nobody gained authority over a vault. Every action is a devnet transaction that a visitor can open in the explorer.

Everything runs on Solana devnet with test tokens. The quote token is devUSDC, Orca's devnet test dollar, not Circle USDC. The agent follows written rules (`agent/src/rules.rs`). No language model writes or decides anything in this build, and the site labels every sentence from the agent "Rule text".

## What a visitor does

On the site built from `web/`. "Deployed state" below says where it runs today.

1. **Connect.** Any Wallet Standard wallet (Phantom, Solflare, Backpack) switched to devnet. An empty wallet takes one starter kit from the faucet: 0.004 SOL, 5 devSAMO and 0.08 devUSDC in one transaction. One kit per address, at most 8 a day and 2 an hour.
2. **Set the limits and sign once.** On "New mandate" the visitor picks devSAMO or devTMAC and sets the quantity, the floor price, the deadline, the largest slice and the minimum gap. The page shows the pool price, the depth and the five-minute net buying the agent measured, what selling the block at once would return, and whether a slice would pass the rules now. One signature moves the tokens into the mandate's vault and names the hosted agent.
3. **Watch the agent work.** The mandate page shows each step with its rule, its inputs and its transaction: the block listed, the auction opened, bids counted, the auction cleared and settled, losers refunded, then slices sold into the pool when the pool shows net buying. The site has no bid form yet. The hosted house agent bids on the seller agent's auctions, and anyone can bid with the program's client (`clients/broker`).
4. **Read the report, cancel or close.** The report compares the achieved price with the estimate for selling at once and lists "Every transaction, read from Solana", each with an explorer link. The owner can cancel at any time and closes the mandate to get the unsold tokens and the proceeds back.

The site refuses to build a mandate when the hosted agent has not ticked in the last 60 seconds, so a visitor cannot lock tokens that nobody works.

## Deployed state

As of 14 Dec 2026: the program [`GcB45C6maKEgi6WbBuCnv5cPJKMdCfebGwun1Yqmcdx`](https://explorer.solana.com/address/GcB45C6maKEgi6WbBuCnv5cPJKMdCfebGwun1Yqmcdx?cluster=devnet) is on Solana devnet. It is the instance of the 13 Dec rehearsal, with test mints of its own and a mock swap program. https://broker.ansht.in still serves the earlier browser simulation. The hosted agents, the second program instance (devUSDC and the Orca Whirlpool program) and the site this README describes are built and tested locally. They are not deployed yet.

## Screenshots

Local captures from 14 Dec 2026, not the deployed site. `scripts/browser.mjs` serves a static build of `web/` together with canned replies: account bytes the program wrote in LiteSVM, invented prices and signatures, and a token called devTEST. The "Mainnet reference" panel in the first capture also shows a canned reply, not CoinGecko data. Headless Chrome, 1280 px wide. `SHOTS=<directory> node scripts/browser.mjs` takes them again.

| | |
| --- | --- |
| ![The overview: both hosted agents, the devnet markets, an open auction, the latest agent actions and the mainnet reference panel](docs/screenshots/overview.png) | **Overview.** The seller and house agents with their last tick and balances, the devnet markets as the agent measured them, open auctions read from the program's accounts, and the latest agent transactions. |
| ![The new mandate form with the starter kit, refusing to sign while the agent is silent](docs/screenshots/new-mandate.png) | **New mandate.** An empty wallet is offered the starter kit. In this capture the canned agent has been silent for five minutes, so the page refuses to sign and says why. |
| ![A mandate: sold and remaining quantities, the auction result and six agent decisions labelled Rule text](docs/screenshots/mandate.png) | **Mandate.** What sold at auction and in slices, the auction result, and each decision labelled "Rule text" with its rule and its transaction. |
| ![The report: achieved price against the estimate, fills on the pool price line, and every transaction of the mandate](docs/screenshots/report.png) | **Report.** The average sale price against the estimate for selling at once, each fill against the pool price line, and every transaction of the mandate with its signer. |

## How it works

1. **Mandate.** The owner signs `create_mandate`. The tokens move into a vault owned by the mandate account, which records the agent's key and the limits. The owner pays the rent of the mandate and its two vaults, 2,497,750 lamports on devnet.
2. **Listing.** The agent reads the token's Whirlpool account from the chain: the virtual reserves at the current price and the pool fee. It reads the pool's transactions of the last 300 seconds for net buying. It lists everything left as one block (`list_block`).
3. **Auction.** The reporter key posts the pool's price and reserves to the reference board (`post_ref`), and `open_auction` sets the reserve: the higher of the owner's minimum and what the pool would pay for the whole block at once. The auction runs 15 minutes, or 5 when 15 does not fit before the deadline. A bid is a hash plus a lock in escrow (`place_bid`). The bidder opens it with `reveal_bid` between the deadline and the end of the reveal window. A book holds at most 16 bids, one per bidder, each for at least a sixteenth of the block. A bid that is not revealed cannot win and its lock is refunded. The house agent bids what the pool would pay for the whole block at once plus 0.5%, only on listings of the hosted seller agent, and not at all when the owner's minimum is above that.
4. **Clearing.** `clear` takes no signer. It picks the highest revealed price at or above the reserve, the earliest first. A cancelled or expired mandate clears as unsold.
5. **Settlement.** `settle` pays the winner its tokens and the listing its payment. The agent's transaction first creates the winner's two token accounts when they are missing. The agent sends each loser's refund (`claim_refund`, always paid to the bidder), returns the unsold tokens and the proceeds to the mandate's vaults (`withdraw_listing`) and closes the book (`close_book`).
6. **Relist or slice.** An auction that sold nothing is run again, up to three auctions per mandate. Otherwise the agent sells the remainder in slices with `slice_swap`, which calls the one swap program the config allows. A slice is the smallest of the owner's cap, a tenth of the net buying of the last five minutes and what is left. It goes out only when it would move the measured pool by at most 50 bps and the pool's quote less 1% clears the minimum price. The quote is the Whirlpool program's own arithmetic walked over the pool's ticks (`agent/src/walk.rs`). With no net buying the agent waits and says so.
7. **Close.** The owner closes the mandate (anyone may after the deadline) and both vaults pay out to the owner's own token accounts.

What the program enforces whatever the agent does: the minimum price, the largest slice, the gap, the deadline, the one allowed swap program, and that payments go only to accounts derived from the mandate, the listing and the bidder. The agent key cannot send funds anywhere else. `docs/architecture.md` has the accounts, the instructions and the trust boundaries.

What the hosted agent will not do: anyone can name it in a mandate, so it has spending caps. It keeps at most 6 listings out and makes at most 20 a day, leaves a mandate worth less than its minimum size alone, and below its SOL reserve it only winds down what is already listed. A step that fails is tried again after 15 seconds, doubling to 15 minutes, and every transaction is simulated before it is sent (`agent/API.md`).

The report compares the average price of everything sold with the estimated price per token for selling the listed block at once. A relisted block can be smaller than the original order, so the report names both quantities and warns when they differ. The percentage excludes the unsold balance. The estimate treats the pool as constant-product at its virtual reserves. Inside the current tick's liquidity that is within atoms of what the Whirlpool program pays (two atoms in the LiteSVM proof). It is too high once a sale crosses a tick where liquidity ends: on the captured devSAMO/devUSDC pool it overstates a sale that runs through tick -116,928 by 3.1% (`agent/src/walk.rs`). So for a large block the estimate flatters selling at once and the reported difference is understated to that extent. The note the report prints says this (`agent/src/report.rs`).

## What is verified and what is not

"Verified" means the command ran and passed on this machine on the date given. Rows without a date ran on 14 Dec 2026 at this tree. Nothing in this table ran on a deployed instance.

| Claim | How it was checked |
| --- | --- |
| `slice_swap` sells through Orca's Whirlpool program with the mandate account signing for its vaults | `programs/broker/tests/runtime_orca.rs`, 4 tests in LiteSVM. The built `broker.so` calls the Whirlpool program as dumped from devnet (1,917,440 bytes, deployed at slot 439,560,432) on the devSAMO/devUSDC pool, its vaults, tick arrays and mints as captured at slot 532,937,029 on 14 Dec 2026. A slice of 50 devSAMO left the vault to the atom and 0.500903 devUSDC arrived, what Whirlpool's own arithmetic gives for that state. A threshold the pool cannot meet is refused by Whirlpool, a swap under the minimum price by Broker, and a signer that is not the mandate's agent by Broker. The ledger is local. The swap program and the pool state are the captured bytes |
| The TypeScript Orca client builds the same instruction | `clients/broker/test/orca.test.ts`: the route and the data are compared byte for byte with what that proof recorded (`programs/broker/tests/fixtures/orca/slice.json`). Read-only on devnet, `ORCA_LIVE=1 pnpm exec vitest run clients/broker/test/orca.test.ts`: 12 passed. It simulates a wallet's swap of 0.01 SOL for devUSDC in Orca's SOL/devUSDC pool with `sigVerify: false` and compares the payout with the client's estimate. Nothing is signed or sent |
| Every instruction works and refuses what it should, on a single ledger | `REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests`: **117 passed** (43 auction, 19 mandate, 16 slice, 4 Orca, 17 rollup, 1 property, 2 fixture, 15 unit), built with cargo-build-sbf 4.5.0 |
| The money adds up over random histories | `runtime_property`, in that run: 8 seeded walks of 500 steps with commit-and-reveal bids, hostile callers and a dishonest swap venue. Tokens and dollars are accounted to the atom after every step |
| A deployable build refuses private custody | `bash scripts/check-custody.sh`: three builds for a non-placeholder address (default, `per`, and `per` with the local test opt-in), 19 tests each. Run at its default address and at an address from `BROKER_PROGRAM_ID` |
| The client, the Worker and the web view-model | `pnpm test`: **131 passed**, 1 skipped (the read-only devnet check above). `pnpm typecheck` and `(cd web && pnpm typecheck)` clean. The client rebuilds one accepted instruction of every opcode from `fixtures/broker.json`. The Worker's 28 tests cover the `/rpc` method list, the refusal of a transaction that does not call Broker, the proxied routes and the heartbeat, with the outside world injected |
| The site builds as static files and attributes CoinGecko on every page | `next build --webpack` writes `web/out` (4 pages). `bash scripts/smoke-web.sh`: 5 of 5, both attribution links in each page's HTML. `web/features/attribution.test.ts` fails if a component that shows CoinGecko data lacks them |
| The pages and the three owner transactions, in a browser | `node scripts/browser.mjs`: 24 scenes in headless Chrome at 320, 768 and 1280 px against canned replies, then the starter kit, the wallet picker, a silent reconnect and a signed create, cancel and close. The script verifies each signature and decodes each instruction. The wallet is a Wallet Standard wallet the script injects with a key made for the run |
| No server secret in the client files | The grep in CI over `web/out`: no server secret's name and no CoinGecko host. `pnpm check:secrets`: no key material in the tree |
| The journey script's planning and readers | `clients/broker/test/journey.test.mjs` (in `pnpm test`): the command line, the plan's text, the amounts from the captured pool, and the checks it applies to a slice and to a trail. `node scripts/real-journey.mjs` prints the plan and reads nothing. Its `--send` path has never run |
| The setup script's read-only mode | `node scripts/devnet-setup.mjs --program GcB45… --reporter <address> --check` reads devnet and stops at the old instance's config, which names another dollar mint and the mock swap program. Its `--send` path has never run |
| The agent's unit tests | `cd agent && cargo test && cargo clippy --all-targets -- -D warnings`, the `agent` job in CI. Not counted here: the agent was still changing on 14 Dec 2026 when this table was written |
| The reader the agent used for CoinGecko before the Orca venue | `cargo test --test live -- --ignored` in `agent/`: 2 passed on 12 Dec 2026 with read-only API requests. Not rerun on 14 Dec. See "How CoinGecko API is used" |
| Buyer and house recovery on a local validator, 13 Dec 2026 | `bash scripts/validator-recovery.sh` (then a mode of another script): 23 of 23. The buyer recovered its original bid after a forced restart, the house kept its inventory cap through overlapping auctions, and the Rust verifier checked all four closed mandates. Not rerun since the agent changed on 14 Dec |
| A whole mandate on a local validator, 11 Dec 2026 | `node scripts/devnet-e2e.mjs ... --send`: 26 transactions through the client, 11 of 11 checks. `node scripts/agents-e2e.mjs`: the agent binary and two buyer processes against made-up market data, 13 of 13. Not rerun since the agent changed on 14 Dec |
| The 13 Dec 2026 rehearsal on devnet | [Deployed](https://explorer.solana.com/tx/3YkpJYSfCG4zXbPDioqpsyPFujcrHZXW4nuFxdh3d6UP9ijhJNeY2z8hWNKmx2EHWZvv54XcoPzfgWekRFisnXRH?cluster=devnet) in commit-and-reveal mode; 17 of 17 checks of `scripts/devnet-e2e.mjs`, with a full loser refund, three route refusals and the [owner payout](https://explorer.solana.com/tx/2cUY57FTbuTB4amMjCepsCsavr3mDbZQCFZSZ55ojV2LXPGmGbXaAdQiQH57HLMSLQj3Fsksa1TyXb3md2otRAbU?cluster=devnet); the four temporary wallets [returned their test SOL](https://explorer.solana.com/tx/EnnHwjXCk7QBrGseiwhjwZaZVRbGKCg9ZMpX6D6k16iZdqoXib415R8i5Hspqh11YvvjN9aWtYJLsD4QJiLnHKc?cluster=devnet). It used generated keys, a dollar the admin minted, a mock swap program and prices set by the script. It shows the program's instructions on a public cluster. It is not evidence for the hosted product: no hosted agent and no Orca pool took part |

Not verified:

* **Nothing of the new instance has run on devnet.** The second program is not deployed. `devnet-setup.mjs --send` and `real-journey.mjs --send` have never run. The agents have never run as hosted services, and the Worker has never been deployed in this form. The two GitHub workflows have not run at this tree.
* **`slice_swap` through Whirlpool on a cluster.** The proof is LiteSVM on captured state. On devnet only a wallet's own Whirlpool swap was simulated.
* **What the journey will show, once it runs.** Its market buyer is a wallet of the script, and its purchase is a real trade made so that the pool has net buying. The claim it supports is "the slice path executed on a real pool", not "the agent responded to the market".
* **A real wallet extension.** No Phantom, Solflare or Backpack run on devnet. The browser test signs with an injected Wallet Standard wallet.
* **A language model.** None is called. Every sentence is written by the rules. `agent/src/llm.rs` can call Claude or a Cloudflare-hosted model when a key is set; the hosted units set none, the agent's `POST /parse` answers 503, the Worker does not serve `/v1/parse`, and the code has never run against either provider.
* **Private token custody.** Disabled. Normal builds with a real program ID refuse it because the current ephemeral token program can leave balances frozen. The site says "Private custody is disabled in this build: bids are commitments on a public ledger." See "The private rollup path".
* **Chrome against a validator with the Rust agents.** The 13 Dec test (13 of 13 agent checks, three signed transactions) drove the previous web app and was removed with it. The current site sells only tokens that have an Orca pool the agent measures, and no local validator carries one yet.
* **A bid from the site.** There is no bid form. Bids come from the house agent and from the program's client.
* **Privy.** Email login is optional, off in the hosted build, and its content security policy does not allow Privy's hosts. Neither the browser login nor the agent's server wallet has run against Privy. The agent's Privy tests use a local HTTP server.
* **Jupiter.** `agent/src/jupiter.rs` is unverified mainnet code. It is not used on devnet.

## Setup

Tools: Rust stable; the Agave toolchain (CI installs the release pinned in `toolchain/runtime.env`; the counts above are from cargo-build-sbf 4.5.0); Node 24.10 or newer; pnpm 10; Google Chrome for the browser test. The agent builds SQLite in and uses rustls, so it needs neither libsqlite3 nor OpenSSL.

```sh
git clone https://github.com/Ansh-699/longtail-rollup-kit.git rollup-kit
git clone https://github.com/Ansh-699/longtail-broker.git broker
cd broker
```

Both are source snapshots. Broker's path dependencies point at `../rollup-kit`, and this tree needs the kit as of 14 Dec 2026 (feed-kit with key files and simulated sends).

```sh
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"
export CARGO_INCREMENTAL=0

(cd ../rollup-kit && pnpm install --frozen-lockfile)   # builds rollup-kit-web's dist/
pnpm install --frozen-lockfile
(cd web && pnpm install --frozen-lockfile)             # about 1.1 GB of node_modules
# MagicBlock's validator package carries the real delegation program the rollup tests load
npm install --global @magicblock-labs/ephemeral-validator@2.0.3

# The program
pnpm build:program && pnpm build:mock-swap
REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests          # 117
bash scripts/check-custody.sh                                             # three builds in LiteSVM, no wallet or cluster

# The client, the Worker and the web view-model
pnpm test && pnpm typecheck                                               # 131, 1 skipped
(cd web && pnpm typecheck)
ORCA_LIVE=1 pnpm exec vitest run clients/broker/test/orca.test.ts         # read-only, Solana devnet: 12

# The agent
(cd agent && cargo test && cargo clippy --all-targets -- -D warnings)

# The site, against canned replies
(cd web && NEXT_TELEMETRY_DISABLED=1 NEXT_PUBLIC_BROKER_PROGRAM_ID=7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw \
  NEXT_PUBLIC_USDC_MINT=CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8 NEXT_PUBLIC_AGENT_ADDRESS=8SFqwqnq4whPhs8icwHA2hQg3hUoN1qrCLK1SBx3WKwe \
  NEXT_PUBLIC_HOUSE_ADDRESS=6TcyBfPdBt1kjsvDZLzmBFnuMaLWiTaAt4RjUr9VA5YD NEXT_PUBLIC_PRIVY_APP_ID= pnpm build --webpack)
bash scripts/smoke-web.sh                                                 # 5 of 5
node scripts/browser.mjs                                                  # 24 scenes, then a signed create, cancel and close
pnpm check:secrets
```

The four addresses in the site build are those of `clients/broker/fixtures/broker.json`, which `scripts/browser.mjs` answers for. Nobody holds their keys. Without `BROKER_PROGRAM_ID` the program is built for the placeholder `7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw`, which LiteSVM and a local validator load at any address. For a real address use `BROKER_PROGRAM_ID=<base58> pnpm build:program`.

To bring up an instance on devnet (the program built in CI for its address, the setup script, the two services on a VM, the Worker and the journey script), follow `docs/runbook.md`, "Hosted devnet instance". `docs/cost.md` has the rent and the SOL each key needs.

### Environment

[`.env.example`](.env.example) names every variable the program build, the agents, the Worker, the web build, the scripts and the tests read, grouped by process, with no values. The definitions are kept where the code is: [`agent/API.md`](agent/API.md) for the two agent services (routes, defaults, which names are required), [`deploy/cloudflare/README.md`](deploy/cloudflare/README.md) and [`worker/CONTRACT.md`](worker/CONTRACT.md) for the Worker, [`web/README.md`](web/README.md) for the site's public build values, and [`deploy/vm/broker.env.example`](deploy/vm/broker.env.example) for the hosted units. On the hosted units a key is a file only its owner can read, and no key is in the env file.

## How CoinGecko API is used

CoinGecko data is on one panel of the site and in no execution path.

**Where it is shown.** The overview's "Mainnet reference" panel: the depth of the JUP/USDC and PRCL/USDC pools on Solana mainnet, and what selling an order into them at once would cost. It is there to show the cost of a block sale in a real thin pool. The panel is marked "Mainnet data from CoinGecko. Not used for execution." Every sale on the site runs on devnet with test tokens.

**The call.** The Worker serves `GET /v1/market?symbol=JUP|PRCL` from one upstream request to CoinGecko's onchain (GeckoTerminal) API:

| Endpoint | Used for | How often |
| --- | --- | --- |
| `/onchain/networks/solana/pools/multi/{pools}?include_composition=true&include_volume_breakdown=true` | Both sides' liquidity, each pool's own price and fee, and its five-minute net buying, for three allowlisted JUP/USDC pools and one Orca PRCL/USDC pool. For each token the pools are seen as one constant-product pool at the pools' own price, weighted by the USDC on their other side | On demand. One answer is reused for up to 90 seconds per Cloudflare location. An observation 180 seconds old or older is refused with 503, and so is a token whose pools disagree by more than 5% |

The model counts a dollar as one USDC and uses a 30 bps fee when a pool states none. The key is a Worker secret (`COINGECKO_API_KEY`) and is in no client file.

**What prices execution.** The devnet pool, not CoinGecko. The seller agent reads the token's Whirlpool account from Solana devnet (`agent/src/orca.rs`). The virtual reserves at the current price and the pool fee give the reference price, the estimate for selling at once, the auction's reserve and a slice's impact. A slice's quote is computed from the pool's ticks. The pool's own transactions of the last 300 seconds give the net buying. The site's devnet figures are that measurement (`/v1/markets`), and the report's price line is the agent's samples of it.

**Where CoinGecko code remains in the agent.** `agent/src/runner.rs` and `agent/src/depth.rs` keep the reader the agent used before the Orca venue: per token the pool list (`/onchain/networks/solana/tokens/{mint}/pools`) every five minutes, and composition (`pools/multi`) and trades (`pools/{pool}/trades`) every 30 seconds, through rollup-kit's `feed-kit` client with a call budget. It is selected only when the program runs in rollup mode and `BROKER_VENUE` is unset. Deployable builds refuse rollup mode, and the Worker no longer serves the `/v1/cg` proxy that reader calls. So no CoinGecko data reaches an agent decision in this build.

**What that reader's live tests found** (10 Dec 2026, `agent/tests/live.rs`): a token's pool list carries no composition and no fee, even with `include_composition=true`, so a measurement made from that list would have measured no real token. The reader takes composition from `pools/multi`, which has both sides and `pool_fee_percentage` (null where a venue states no fee: 0.30% is used). Summing the pools' token sides priced BONK at 0.60 of its market price with a 70% spread between pools. The token is now priced at the pools' own price, weighted by the dollars on their other side, with those dollars as the depth. On BONK's real pools the reference was then within 0.5% of the deepest pool's price. The Worker's mainnet reference uses the same model.

Attribution: "Data by CoinGecko API" (linked to https://www.coingecko.com/en/api) and "On-chain data provided by GeckoTerminal" (linked to https://www.geckoterminal.com) are in the footer of every page, beside the reference panel, and in the `attribution` field of `/v1/market`. `web/features/attribution.test.ts` fails if a component that shows CoinGecko data lacks them, and `scripts/smoke-web.sh` checks both links in every exported page.

## How Solana is used

One Pinocchio program (`programs/broker`, `no_std`, no allocator) built on rollup-kit. On devnet it runs on a single ledger: `Config.validator` is all zeros, no MagicBlock call is made, and every instruction is an ordinary Solana transaction.

| Account | Bytes | Devnet rent (lamports) | Holds |
| --- | --- | --- | --- |
| `Config` | 256 | 988,800 | the admin, the reporter, the quote mint, the one allowed swap program, the bid mode and the reveal window |
| `Mandate` | 256 | 988,800 | the owner, the agent's key, the four limits and the running totals |
| two vaults | 165 each | 754,475 each | the tokens for sale and the proceeds, owned by the mandate account |
| `Listing` | 240 | 947,600 | one block sale and its outcome |
| `Book` | 1,688 | 4,676,200 | the reserve and up to 16 bids |
| block, proceeds, escrow | 165 each | 754,475 each | the block on sale, the winner's payment, every bid's lock |
| `RefBoard` | 1,424 | 3,996,400 | price, pool reserves and fee for each token, posted by the reporter |

Rent is the cluster's own figure, 2,575 lamports per byte over the account's size plus 128, asked on 14 Dec 2026. `docs/cost.md` says who pays each and what comes back.

Instructions, by signer. Admin: `init_config`, `set_config`. Owner: `create_mandate`, `cancel_mandate`, `close_mandate`. Agent: `list_block`, `open_auction`, `slice_swap`. Reporter: `init_ref`, `post_ref`. Bidder: `place_bid`, and `reveal_bid` by anyone who holds the opening. Anyone: `clear`, `settle`, `claim_refund`, `withdraw_listing`, `close_book`, because every destination is derived from the accounts and none is passed in.

`slice_swap` is a cross-program call. The mandate account signs for its two vaults, the configured swap program moves them, and Broker checks the vaults afterwards. On the planned devnet instance that program is Orca's Whirlpool program `whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc`, and the pools are Orca's own devSAMO/devUSDC and devTMAC/devUSDC pools. The tokens are Orca's test tokens and the liquidity is not Broker's.

The owner signs three transactions in the browser through the Wallet Standard: create, cancel and close. The site reaches Solana only through its own origin. The Worker's `POST /rpc` passes a short list of read methods and forwards a transaction only when it calls the Broker program (`worker/CONTRACT.md`). Every signature the site shows is a link to `explorer.solana.com` with `?cluster=devnet`. The report's transaction table is read from the chain by the seller agent, not from its own log.

The program also has a rollup mode on MagicBlock with private bids. It is disabled in deployable builds and described under "The private rollup path".

## Local tests

Local tests use generated keys, test mints, synthetic prices and a mock swap venue (`programs/broker/tests/mock_swap`). None of them is evidence about devnet.

* `scripts/browser.mjs`: the site against canned replies (see "Setup").
* `scripts/validator-recovery.sh`: one disposable `solana-test-validator`. The Rust buyer is killed after its bid lands and started again before the reveal, the house buyer restarts through an overlapping auction, and the Rust verifier checks every closed mandate. About three minutes.
* `scripts/devnet-e2e.mjs`, `scripts/agents-e2e.mjs`, `scripts/local-e2e.mjs`: whole mandates on local validators, below.

The counts in the comments below are from 11 to 13 Dec 2026. These runs were not repeated after the agent changed on 14 Dec.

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

## The private rollup path

The program has a second mode: on a MagicBlock private rollup the bids are a price and a quantity in a sealed account no other wallet can read, instead of hashes on a public ledger. **It is disabled.** Normal builds with a real program ID refuse private custody because the current ephemeral token program can leave balances frozen: an outsider can freeze a private listing, and with it the owner's mandate (first bullets below). The [runbook](docs/runbook.md#private-custody-restrictions) covers the separate local test build and the limits of recovery.

This section is the record of that work. Every rollup fact in it is from "the local rollup": MagicBlock's own software run on one machine through `rollup-kit/scripts/local-rollup.sh` (a Solana test validator carrying MagicBlock's delegation, permission, Hydra and ephemeral SPL token programs, the rollup validator `@magicblock-labs/ephemeral-validator` 2.0.3, its query filtering service and, when asked, Hydra's crank runner). None of it is devnet. Counts are from 11 and 12 Dec 2026 (round 5, after rollup-kit 6885d94) and were not rerun on 14 Dec. In this section "mainnet" means the base Solana ledger as opposed to the rollup.

| Claim | How it was checked |
| --- | --- |
| The program builds for SBF, with and without the private-rollup feature | `pnpm build:program`, and the `per` build below (cargo-build-sbf 4.5.0, platform-tools v1.57; Equinox pins 4.1.0 and v1.54, not tried here) |
| **Addresses nobody can block** (round 5) | Every account Broker has the rollup create, and the custodians whose eatas a stranger could prepare, sat at addresses anyone could work out first; funding one on Solana (about 0.001 SOL) blocked it for good. Each block was shown first, in LiteSVM: the reference board `["ref"]`, the clearing crank `["crank", payer, listing]` and the book's permission refused with `AddressTaken` (ef7c158); a stranger's eatas at the custodians `["custody", listing]` of listings 0 and 1, delegated to a validator nobody runs, made `delegate_listing` refuse every listing of the mandate, against the ephemeral token and delegation programs MagicBlock ships (aed5004). Now the board is `["ref", nonce]` (the payer keeps it), the crank's seed ends with the auction's nonce, the bids and the reserve are in `Bids` at `["bids", book, nonce]`, made and sealed in one instruction (the delegated book's own permission cannot be protected, its address following from the book's), and the custodians are `["custody", listing or book, nonce]`. On the local rollup (`local-e2e.mjs --crank --squat`, **68 of 68**, at this round's code): a stranger funded the old board, permission and crank addresses and prepared delegated eatas at the old custodians, and funded the board's and the sealed bids' addresses at the nonce the client tried first; both of those were refused with `AddressTaken` (0x6B0A) and `withFreshNonce` took the next, and everything else passed |
| **No eata holds the block on Solana undelegated** (round 5) | `list_block` deposited the block into an eata that `delegate_listing` delegated a transaction later, and anyone may delegate an undelegated eata, balance and all, to a validator nobody runs. The two in one transaction would be 1,473 bytes against Solana's 1,232 (`clients/broker/test/size.test.ts`, as the agent sends them), so `delegate_listing` now makes the deposit itself, in the instruction that delegates the eatas: 1,204 bytes; 169,076 compute units against the real programs in LiteSVM, 160,027 on the local rollup. The ignored `a_stranger_cannot_lock_a_private_listing` now passes: a stranger's delegated empty eata makes `delegate_listing` refuse, the block is still in the vault, and the owner closes the mandate with every token |
| **Retries Broker no longer refuses** (round 5) | Round 4's review suspected both; the local rollup showed them: settle's three undelegations (the listing, two eatas) and close_book's two land in separate Solana transactions, the rollup refuses to undelegate an eata already home (`ReadonlyDataModified`), and a second `close_book` in the rollup is refused (0x6b01, `released` set). So settle's retry, which sent the eatas again, could never re-commit a listing whose eatas had landed, and `close_book` had no retry. Now settle's retry schedules only the listing's commit and `close_book` has a retry form, a minute after the last (LiteSVM tests of each). The rollup cannot be made to drop a commit, so neither retry ran there, and whether the rollup takes one is not shown: see "Not verified". The release forms added for an eata whose undelegation did not land were **refused** on the local rollup (`--strand`, below) |
| `init_config` only by the upgrade authority; rollup mode only for the `per` build | `only_the_upgrade_authority_inits` (wrong ProgramData, none, another signer, the authority not signing, upgrades disabled). `a_deployable_build_needs_the_private_build_for_a_rollup`, run once against a default build for a real id (`BROKER_PROGRAM_ID=<id>`, `SBF_OUT_DIR` at it): refused with `NeedsPrivateBuild`, nothing written |
| Rollup mode is well formed, against the **real** delegation program | 3 of the 15 `runtime_rollup` tests delegate the payer, a listing and a book with the real binary (from MagicBlock's validator package; `REQUIRE_REAL_DLP=1` fails rather than skips without it). Commits and the follow-up action go to rollup-kit's mock Magic program and are byte-compared with the official crate |
| **The private path runs on the local rollup**, end to end | `LOCAL_ROLLUP_PRIVATE=1 ../rollup-kit/scripts/local-rollup.sh ... -- node scripts/local-e2e.mjs ... --send`: **63 of 63** checks; with Hydra's crank runner (`LOCAL_ROLLUP_CRANKER=1`, `--crank`) **65 of 65**, the crank clearing 1.30 to 2.05 s after the deadline in seven runs (scheduled for 1 s after), without a failure or a parked crank; `--crank --squat` **68 of 68** (above); `--stranger-permission` **45 of 45**; `--crank --strand` **48 of 49**, the one failure being the release form (below). Each twice at this round's code (11 and 12 Dec 2026), except `--squat` and `--strand`, run apart once each after a run with both crashed at the release form. Fresh wallets to final balances, every rollup transaction through the query filtering service with the sender's login token: bidders' dollars into the rollup through MagicBlock's ephemeral token program, a bid refused before the seal, a sealed book that no other wallet, not even the agent that opened it, can read, nor a bid from its transaction, every bid locking the same 640 dollars (an outsider reads the escrow at 2 x 640), the winner taking its token account and its dollars out of the rollup after bidding and settlement going through anyway (with round 3's settle the same case failed: `Account is immutable`), clearing, refunds, the listing and its token accounts back on mainnet, `withdraw_listing` paying the winner there and its replay, the custodians' three eatas closed and their rent back, the book's two-step close, a slice, the bidders closing their own eatas, every balance to the atom. A lamport ledger shows where `delegate_listing`'s spend goes. Round 3's first runs stopped at the eata delegation, at settlement and at the book's close, and probes found more mismatches; each fix is its own commit (see "What the local rollup settled"). Numbers in `docs/cost.md` |
| The private path's account checks | `runtime_sealed.rs` against the `per` build: **24 passed**. Listing in ephemeral custody (the associated token program really runs), delegation of the listing, the book and three eatas (once against the real delegation program), the seal before the reserve, the Hydra crank or none, a bid refused on an unsealed book, settlement, refunds, the withdrawal from the eatas and their closing, the winner paid on mainnet or later when its accounts open (also after a stranger reopened and delegated a closed eata), a private listing refusing commit and reveal, a stranger's deposit into the escrow coming home, the book's two-step close, a relist, and the refusal of any token account, eata, mint or custodian that is not the listing's or the book's own wherever the mandate or a custodian signs for it (one test sends `withdraw_listing`, `settle` and `close_book` with every account in turn replaced by 32 others). The permission program, Hydra and the ephemeral token program are **recorders** here: every call is compared with the encoding the deployed programs took on the local rollup |
| The local suites hold for the `per` build | `SBF_OUT_DIR=$PWD/target/deploy-per REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests,per`: **122 passed** (24 sealed, 4 against MagicBlock's programs, 43 auction, 19 mandate, 16 slice, 1 property, 15 unit); nothing ignored |
| The private path against the ephemeral token program MagicBlock ships | `runtime_espl.rs`: its binary from the validator package (`bin/local-dumps`), run in LiteSVM with the real delegation program on its mainnet side, not a recorder. A stranger may open another owner's eata and delegate it, balance and all, to any validator; a deposit into another token account than the vault's is refused |
| The program's rules are tested, not just present | `python3 scripts/mutate.py`: **65 of 65** one-rule mutations of the default build (drop a check, widen a comparison, round the other way), each built for SBF and run against the suites, make a test fail. `python3 scripts/mutate.py --per`: **34 of 34** mutations of the private path (the fixed lock, the winner paid on mainnet, the eatas closed among them), re-run in full after the round 4 review's fixes; the default build's 65 were run after round 4's changes. The one check they cannot reach is the refusal of rollup mode by a deployable build without `per`: the suites run the placeholder build, so that one is shown by the run in the row on `init_config` |
| **The agent drives a private listing** on the local rollup | `LOCAL_ROLLUP_PRIVATE=1 LOCAL_ROLLUP_CRANKER=1 ../rollup-kit/scripts/local-rollup.sh ... -- node scripts/agents-e2e.mjs --private ...`: the agent binary as seller and two buyer processes, unattended against made-up market data, every key logged in to the door itself: **11 of 11** (listed in ephemeral custody with a lock of the block at the market price, delegated, opened with the crank, the crank cleared it and the agent never sent `clear`, settled, withdrawn with the winner paid on mainnet, the book closed in two calls, the log in that order, the report: 990,000 against a dump estimate of 987,128) |

The mutation runs above predate the custody guard of 12 Dec 2026 (the program's last source change). `scripts/mutate.py` now defines 68 mutants of the default build and 52 of the private path, and the full runs were not repeated.

Not verified, on this path:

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

How the private path differs from the steps in "How it works": the listing and its book are delegated, and the block's, the proceeds' and the escrow's token accounts go with them through MagicBlock's ephemeral token program, the block deposited in the very instruction that delegates them (`delegate_listing`). Those accounts belong to two custodian PDAs of the program that are never delegated. `open_auction` makes the sealed bids in an ephemeral account at a fresh nonce and seals it in the same instruction. Every bid locks the same amount, the listing's `bid_lock`, because token balances in the rollup are readable. `settle` commits the listing back, and `withdraw_listing` pays the winner on the base ledger. `docs/architecture.md` has the accounts, what the private rollup hides and what it does not.

MagicBlock pieces used: delegation of the payer, the listing and its book; ephemeral accounts for the reference board and the sealed bids, each at a nonce nobody can know before it exists; commit-and-undelegate with a post-commit action (rollup-kit's, byte-checked against the official crate); the top-up of a delegated fee payer; and with the cargo feature `per` (through `ephemeral-rollups-pinocchio` 0.18.2) a permission with no members that seals the bids, a Hydra crank that clears at the deadline, and the ephemeral SPL token program for the listing's tokens.

```sh
# The private-rollup build and its suites
cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint,per --sbf-out-dir target/deploy-per
cp target/deploy/mock_swap.so target/deploy-per/
SBF_OUT_DIR=$PWD/target/deploy-per REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests,per        # 122 on 11 Dec 2026
python3 scripts/mutate.py            # default build: 65 of 65 killed on 11 Dec 2026 (about 8 minutes)
python3 scripts/mutate.py --per      # the private path: 34 of 34 killed on 11 Dec 2026
```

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
| (k) Does an address funded on Solana before the rollup creates there still block it? (round 5) | Yes before: the kit's spike showed the Magic, Hydra and permission programs refusing a funded address, and Broker's board, crank and the book's permission sat at addresses anyone could work out. At this round's code (`--squat`): a stranger funded the old board, crank and permission addresses and the board's and the sealed bids' addresses at the nonce the client tried first; those two were refused with `AddressTaken` (0x6B0A) before anything was created and the next nonce made them; the old addresses changed nothing | nonces everywhere the rollup creates (see the table above) |
| (l) Does an account made and sealed in one instruction stay unreadable? (round 5) | Yes: `Bids`, made by `create_ephemeral` and sealed by the same `open_auction`, was answered as missing through the door to an outsider, to the agent that opened the auction and to a caller with no token; the book, unsealed now, read back with no reserve and no bid; the bids went into `Bids`, the book counting them | the book's bids and reserve moved there |
| (m) Do `settle`'s undelegations land in one Solana transaction? (round 5) | No: the listing's and its two eatas' each in their own transaction, all three in one slot (`close_book`'s two likewise) | no action could withdraw the eatas as they land: the window is stated in "Not verified" |
| (n) Does the rollup undelegate again an eata already home? (round 5) | No: "instruction modified data of a read-only account" (`ReadonlyDataModified`, the Magic program), so settle's retry, which sent the eatas again with the listing's commit, could never re-commit a listing whose eatas had landed | the retry sends only the listing's commit |
| (o) Can `close_book`'s call in the rollup be sent again? (round 5) | No: a second one, sent as soon as the first was confirmed there, was refused (0x6b01), the book marked released | the retry form, a minute after the last |
| (p) What do the deposit and the delegations cost in one instruction? (round 5) | `delegate_listing` with the deposit: 1,166 bytes as the script sent it and 160,027 compute units on the local rollup (the agent adds a compute-limit instruction: 1,204 bytes) | `list_block` no longer deposits |
| (q) Can an eata that went home be sent home again after a stranger delegates it back? (round 5) | No: the custodian's proceeds eata, home with the winner's lock, delegated back to the rollup's own validator by a stranger: the rollup kept its associated token account as `settle`'s undelegation left it (owned by the delegation program) and refused `settle`'s release form for 21 s, "required to be writable and delegated in order to be undelegated"; `withdraw_listing` waits for that eata (0x6b01), so the mandate stays live (`--crank --strand`, 48 of 49) | none in Broker: see "Not verified" |

### Kit gaps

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
* The agent relists after an auction that sold nothing, up to three auctions.
* In the private rollup every bid locks the listing's `bid_lock`, not its own cost, and may cost no more than that (`OverLock`); the winner gets the difference back. Token balances there are readable, so the exact cost would give each bid away.
* In the private rollup the winner is paid on mainnet by `withdraw_listing`, not in the rollup by `settle`.
* With a real program ID, an ordinary build refuses a validator with `NeedsPrivateBuild`. A `per` build returns `PrivateCustodyDisabled` unless explicitly compiled for a local custody test. This prevents new exposure and cannot release funds that are already frozen.
* Vaults are PDAs `["vault", mandate, mint]`, not associated token accounts.
* One preconfigured agent wallet serves every mandate. A Privy authorization key can sign requests for it. Per-user wallet provisioning is still open.
* The agent is `agent/` with its own lockfile, as Equinox keeps its services.
* On devnet the market is not read from CoinGecko. The agent reads Orca's Whirlpool accounts on chain and slices through the Whirlpool program (14 Dec 2026).
* The browser simulation is gone. The site talks only to its own origin, and a panel says which service is silent when one is (14 Dec 2026).
* The agent's model code stays in the binary and is not configured. Without a model the owner fills in the form and the rules write every sentence.

## Built from 1 Dec 2026

The first commit is from 9 December 2026. From that day we built the Pinocchio mandate, the sealed auction, the Rust seller and buyers, the recovery log, the quote checks and the web app. On 13 December we ran the rehearsal on devnet. On 14 December we added the Orca Whirlpool venue with its LiteSVM proof, the hosted agents' caps, key files and faucet, the Worker's RPC and API proxy, and the site without the simulation. The public repository is a reviewed source snapshot.

## Layout

```
programs/broker/src/      lib, state, error, config, mandate, listing, auction, slice, reference, token, sealed (per)
programs/broker/tests/    common, runtime_{mandate,auction,slice,orca,property,rollup,sealed,espl}, abi_fixtures, fixtures/orca/, mock_swap/
clients/broker/           src/{constants,pda,accounts,instructions,orca,private,errors,math}.ts  fixtures/{broker,private}.json  test/
agent/                    src/ (rules, seller, runner, orca, bidder, faucet, caps, backoff, trail, api, house_api, log, report, ...)  tests/  API.md
worker/                   src/{index,rpc,coingecko,watch}.ts  test/worker.test.ts  CONTRACT.md
web/                      app/ (pages), features/ (chain, model, execution, wallets, hooks, tests)  README.md
deploy/cloudflare/        worker.mjs, wrangler.json, prepare.mjs, verify.mjs  README.md
deploy/vm/                the two systemd units, broker.env.example, Caddyfile.broker, install.sh
scripts/                  devnet-setup, real-journey, lib (devnet); browser.mjs, smoke-web.sh (site); validator-recovery.sh,
                          devnet-e2e, agents-e2e, local-e2e (local validators); init, check-custody.sh, mutate.py, secret-scan.sh
docs/                     architecture.md, runbook.md, cost.md, screenshots/
```

## Risks

The devSAMO and devTMAC pools see little outside trading: on 14 Dec 2026 their last successful transactions were 9.7 and 65 days old. Slices go out only when someone buys, so a visitor may see the agent wait. Buyers from a cold start: on devnet the house agent is the only standing bidder. The estimate for selling at once is too high for a block that crosses a tick where liquidity ends. A bidder who misses the reveal window cannot win. Orca could change or retire its devnet pools or tokens; the agent checks them at start and reports a pool it cannot read. The public devnet RPC rate limits. Arranging block sales and running a house buyer may count as regulated dealing. Before real money, anything that sets a price needs a second source, and the signing and swap services need tests against the real services.

### Private CI

GitHub Actions checks out [rollup-kit](https://github.com/Ansh-699/rollup-kit) as a sibling directory at `653b91a022e0a3da1eba3ff4c58be076f8f50b1f`. The repository secret `ROLLUP_KIT_SSH_KEY` holds a dedicated read-only key. To reproduce locally, clone the kit beside this project, check out the pinned revision and run `pnpm install --frozen-lockfile` in the kit first. `ci.yml` runs the program, agent and TypeScript jobs and builds the agent binary the VM runs. `program.yml` builds the program for one address on request.
