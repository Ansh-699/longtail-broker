# Broker: runbook

How to bring Broker up, keep it running and recover it. Nothing here has run on devnet or mainnet: the commands are the ones the local runs used, with the cluster flags a deployment would change. Every script is a dry run until given `--send`.

## Keys and secrets

| Key | Held by | Used for |
| --- | --- | --- |
| Program upgrade authority | the deployer, offline | `solana program deploy`; never on a server |
| Admin | the deployer | `init_config`, `set_config` (pause, reporter, swap program, bid mode) |
| Reporter | the agent's box (`REPORTER_KEYPAIR_JSON`) | the reference board in the rollup, and topping up the program's fee payer from mainnet in rollup mode |
| Agent | a Privy server wallet (policy: this program and the compute budget), or `AGENT_KEYPAIR_JSON` for a local run | listing, delegation, opening, settling, slicing |
| Worker secrets | Cloudflare (`wrangler secret put`) | `COINGECKO_API_KEY`, `SERVICE_TOKEN`, `PRIVY_VERIFICATION_KEY` |

Keys are passed in the environment, never read from files by the services. `.env.example` names every variable; `pnpm check:secrets` scans the tree for key material before a commit.

## Bring up

1. **Build** (README, "Setup"). A deployable program needs its id at build time: `BROKER_PROGRAM_ID=<id> pnpm build:program` for local mode (one ledger, commit-and-reveal bids), or the `per` build for a rollup: `BROKER_PROGRAM_ID=<id> cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint,per --sbf-out-dir <dir>`. Only the `per` build can run in a rollup (the default build keeps the listing's tokens in mainnet accounts, which a rollup does not write), so a deployable build without `per` refuses a validator at `init_config` with `NeedsPrivateBuild` (0x701B).
2. **Deploy** the `.so` with the Solana CLI.
3. **Initialise**: `node scripts/init.mjs --program <id> --usdc <mint> --swap <program> [--validator <rollup validator>] --keypair <admin file> --send`. In rollup mode this delegates the fee payer, sends its first top-up (a payer with only its rent cannot commit) and creates the reference board in the rollup.
4. **Worker**: `cd worker && wrangler secret put ...` for each secret, then deploy. `GET /v1/token/<mint>` answering with a name is the check.
5. **Agent**: `broker-agent --role seller` with the environment of `.env.example`; demo buyers with `--role buyer`, the house with `--role house`. `GET /healthz` answers `ok`; `GET /status` shows the mode and, in rollup mode, the fee payer.
6. **App**: build `web/` with the `NEXT_PUBLIC_` values, deploy, and run `bash scripts/smoke-web.sh <url>` against it.

## Watch

* `GET /status` on the agent: `payer.low` true means the fee payer is under `PAYER_FLOOR_SOL` in the rollup. The top-up job (every 60 s) sends `PAYER_TOPUP_SOL` from the reporter key; if `low` stays true, the reporter key itself is short of SOL on mainnet (the job logs "the keeper ... holds only ...").
* The agent's log: one line per failed step, with the mandate. A failed step is tried again on the next 15-second tick.
* The decision log (`BROKER_DB`): every step that sent a transaction, with its signature. Market inputs and reasons are blanked after 24 hours by design.
* CoinGecko budget: the agent refuses to start when its polling plan (per live token: the pool list every five minutes, composition and trades every 30 s) would outrun `CG_MONTHLY_BUDGET` or `CG_PER_MINUTE`. The paid plan's 500,000 calls a month carry two live tokens (`BROKER_MAX_TOKENS`, default 2).

## Recover

| Symptom | Cause | What to do |
| --- | --- | --- |
| A settled listing stays in the rollup | the commit that hands it back did not land | nothing: the agent sends `settle` again after 60 s (`COMMIT_RETRY_SECONDS`); anyone may |
| The listing is back on mainnet but the mandate's totals did not move | the post-commit action (`withdraw_listing`) was dropped, or the listing is in ephemeral custody, where there is no action | send `withdraw_listing` by hand; it is permissionless and does nothing the second time |
| Commits fail with `InsufficientFundsForRent` | the fee payer ran down to its rent | top it up: `topUp` (rollup-kit-web) or wait for the agent's job; check the reporter key's mainnet balance |
| A book will not close | a bidder has not claimed a refund | `claim_refund` for each bidder, by anyone; the refund always goes to the bidder |
| `settle` fails in the private rollup on the winner's token account | the winner has no associated token account the rollup shows: none on mainnet when the rollup first looked, or its eata was taken back out | the winner opens its associated account on mainnet and delegates its eata again; nobody else can. Until then the listing waits in the rollup |
| `withdraw_listing` refuses a private listing that is back on mainnet | one of its two eatas has not landed yet (each undelegation is its own commit) | send it again a second later |
| An auction sold nothing | no bid at or above the reserve | nothing: the agent relists, up to three auctions per mandate, then slices |
| The reference cannot be posted ("the pools disagree too much") | the pools' prices differ by more than 5% | wait; the agent tries every tick. No auction opens on a reference it cannot post |
| Something is wrong with the program or a venue | | the admin pauses (`set_config` with `pause = 1`): no new mandates, listings, bids or slices; cancels, clearing, settlement, refunds and payouts go on |
| An owner wants out | | `cancel_mandate`, then `close_mandate` once the block is back; always available, also when paused |

## Local runs

* Local mode on a plain validator: README, "Local end to end" (`scripts/devnet-e2e.mjs`, `scripts/agents-e2e.mjs`).
* The private path on a local private rollup: `LOCAL_ROLLUP_PRIVATE=1 ../rollup-kit/scripts/local-rollup.sh "<id>=<per broker.so>" "<swap id>=<mock_swap.so>" -- node scripts/local-e2e.mjs --program <id> --swap <swap id> --send` (README, "Local end to end"; add `LOCAL_ROLLUP_CRANKER=1` and `--crank` for the Hydra crank). It needs about 8.6 GB of free disk and the fixed ports 8899, 7799 and 6699, so one at a time on a machine. Ran on 10 Dec 2026: 49 of 49 checks, 51 of 51 with the crank; `docs/cost.md` has what it measured.
* A bidder in the private rollup: open the associated token accounts for the dollar and for the token on sale on mainnet, then initialise, fund and delegate the two eatas (the client's `espl.ts`). The rollup shows an eata's balance only at an associated account that exists when it first looks. To leave: undelegate each eata in the rollup (only its owner may), then withdraw it on mainnet.
