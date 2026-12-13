# Broker: runbook

How to bring Broker up, keep it running and recover it. Nothing here has run on devnet or mainnet: the commands are the ones the local runs used, with the cluster flags a deployment would change. The initialization script is a dry run until given `--send`. The seller service can send transactions as soon as it starts.

**Use disposable test tokens only.** Private listing custody can freeze on the current ephemeral token program. The README describes the affected states and the limits of recovery.

## Private custody restrictions

Use single-ledger SPL custody with commit and reveal. Leave `BROKER_LOCAL_CUSTODY_TESTS` unset and omit `--validator`. For builds with a real program ID, the default binary refuses a validator with `NeedsPrivateBuild` (0x701B) and the `per` binary refuses one with `PrivateCustodyDisabled` (0x701C).

For a previously initialized rollup, keep the `per` feature in any recovery build. The guarded build refuses new mandates, listings, delegations and bids on that rollup. Owners can still cancel. Clearing, settlement, refund, withdrawal and closure retain their existing checks. Closing a mandate still requires every live listing to be resolved. This restriction cannot bring back a frozen external account. Stop new submissions and inspect the listing and its vault balances before retrying a failed operation.

Run `bash scripts/check-custody.sh` for an isolated LiteSVM check. To reproduce the private validator rehearsal with disposable tokens, prefix only its `per` build command with `BROKER_LOCAL_CUSTODY_TESTS=1` as shown in the README. That opt-in is compiled into the binary. It does not check the cluster at runtime. Keep the artifact separate and never deploy it to a public network. The LiteSVM placeholder requires no opt-in.

## Signed checks on a disposable Solana validator

Install the client and web dependencies as in the README, plus Chrome, the Solana CLI with `solana-test-validator`, the SBF toolchain, Rust and libsqlite3. Run from the repository root.

```sh
bash scripts/browser-validator.sh --recovery
bash scripts/browser-validator.sh
```

The first command uses port 19699. It kills the Rust buyer after its bid lands, then starts it again before reveal. It checks premature withdrawal, an altered reveal, authority checks, duplicate refunds, replay, price and size limits and a forbidden route. It also tests a second sale with the house buyer and an overlapping auction. The house restarts after commitment, stays offline through settlement and book closure, then starts again to fund its resale. A final restart verifies that the resale still counts against the inventory cap. The Rust client independently checks all four closed mandates and the final balances, then retries the first withdrawal. Allow three minutes.

The second command uses port 19999 and 18790–18793. Chrome signs with a disposable Wallet Standard account. Next.js serves the UI. The Worker handler proxies the seller's SQLite report. Two Rust buyers and one seller run through a five-minute auction and two slices. The browser cancels, closes, downloads the fills and reconnects. The check verifies confirmed transactions and final SPL balances. Allow ten minutes. Both commands remove their temporary keys and ledger when they exit.

Only test assets, generated wallets and synthetic prices enter these ledgers. The swap program and external market services are fixtures. These checks exercise the single-ledger configuration. They do not exercise Privy, live Jupiter swaps, private custody or a hosted Worker.

## Keys and secrets

| Key | Held by | Used for |
| --- | --- | --- |
| Program upgrade authority | the deployer, offline | `solana program deploy`; never on a server |
| Admin | the deployer | `init_config`, `set_config` (pause, reporter, swap program, bid mode) |
| Reporter | the agent's box (`REPORTER_KEYPAIR_JSON`) | the reference board in the rollup, and topping up the program's fee payer from mainnet in rollup mode |
| Agent | a Privy server wallet (policy: this program and the compute budget), or `AGENT_KEYPAIR_JSON` for a local run | listing, delegation, opening, settling, slicing |
| Worker secrets | Cloudflare (`wrangler secret put`) | `COINGECKO_API_KEY`, `SERVICE_TOKEN`, `PRIVY_VERIFICATION_KEY` |

Keys are passed in the environment, never read from files by the services. `.env.example` names every variable; `pnpm check:secrets` scans the tree for key material before a commit.

## Agent configuration

* For buyer and house roles on the public ledger, put `BROKER_DB` on a writable persistent volume. The default is `broker.sqlite`. Before submitting a commitment the agent saves its encrypted price, quantity and salt. Keep the same wallet and database across restarts. The buyer recovers the opening against the confirmed book and must be online for the reveal window. It purges expired openings on the next tick. A lost database or missed window cannot be repaired by changing the bid. The losing lock can still be refunded after clearing. Private direct bids skip this store.

* Use one house process per wallet. `HOUSE_INVENTORY_CAP` applies to each token mint in atoms. Before bidding, the house counts its wallet balance, unsold tokens in its mandates and possible purchases from outstanding bids. It skips its own sales. A pending resale record contains the public bidder and listing addresses. It is removed after a loss or after the house opens the resale. The listing determines the resale ID so a retry targets the same mandate. This protection is local to the bidding service. It cannot coordinate simultaneous independent operators with the same key.

* Set `WORKER_URL` to the server origin. In single-ledger mode the seller uses only `/v1/fixtures`, served by the synthetic market in `scripts/agents-e2e.mjs`. The reference board and transaction history persist on that ledger. Never point this route at live data. The regular Worker returns 404, so no new sales proceed there. Clearing and refunds can continue without a quote.
* In rollup mode the seller and reporter RPC sessions must both return the configured validator from `getIdentity` before the seller starts. This checks the destination. Verify hardware attestation and data rights separately.
* For a local signer, set `AGENT_KEYPAIR_JSON` and leave every agent-side Privy setting empty. To use a provisioned server wallet, set `PRIVY_APP_ID`, `PRIVY_APP_SECRET`, `PRIVY_WALLET_ID` and `PRIVY_WALLET_ADDRESS` together. Configure the wallet policy to restrict transactions to Broker and the compute budget program. The private endpoint also needs permission to sign its login challenge. A wallet with an authorization key takes a base64 PKCS#8 P-256 key in `PRIVY_AUTHORIZATION_KEY` with an optional `wallet-auth:` prefix. Keep the agent clock synchronized.
* `ANTHROPIC_API_KEY` selects Claude Messages. Otherwise set both `CLOUDFLARE_ACCOUNT_ID` and `CLOUDFLARE_AI_TOKEN` for Workers AI. `BROKER_MODEL` can override the selected provider's model. Leave both providers unset to enter terms manually and use the rules for decisions and explanations.
* For a fixture swap server, set only `JUPITER_API_URL`. A configured `JUPITER_API_KEY` selects Jupiter Swap V2 by default. The agent only sends this key to `https://api.jup.ag`. A working mainnet route with the mandate's vaults still needs verification.
* The seller reads the authenticated rollup RPC from `TEE_RPC_URL`. Set the public query filtering service root here and let each signer obtain its own token. The agent's `WORKER_SERVICE_TOKEN` must match the Worker's `SERVICE_TOKEN`.

## Bring up

1. **Build** the single-ledger program with `BROKER_PROGRAM_ID=<id> pnpm build:program`. Private validator rehearsals are covered under [private custody restrictions](#private-custody-restrictions).
2. **Deploy** the `.so` with the Solana CLI.
3. **Initialise**: `node scripts/init.mjs --program <id> --usdc <mint> --swap <program> [--validator <rollup validator>] --keypair <admin file> --send`. Omit `--send` for the dry run. Local mode defaults to commit and reveal. Only the explicit local private test build accepts a validator and uses direct bids inside the sealed book. Set `TEE_RPC_URL` or pass `--er <query filtering service root>` and provide `--reporter-keypair <file>` to keep the reporter separate from the upgrade authority. The script logs in as the reporter before it initializes the base chain, delegates the fee payer, sends its first top-up and creates the reference board in the rollup.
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
| A settled listing stays in the rollup | the commit that hands it back did not land | nothing: the agent sends `settle` again after 60 s (`COMMIT_RETRY_SECONDS`), which schedules only the listing's commit; anyone may |
| `withdraw_listing` is refused (0x6B01) for a private listing back on mainnet, one of its eatas still owned by the delegation program a minute later | that eata's undelegation did not land (each of settle's three lands in its own Solana transaction), or a stranger delegated it again | the agent sends `settle`'s release form (`settlePrivate { release: 1, 2 or 3 }`) once a minute has passed; anyone may. On the local rollup it was refused for an eata a stranger had delegated back (the rollup keeps the custodian's associated account as `settle` left it, owned by the delegation program): nothing else is known to bring such an eata home, and the listing and the mandate stay live (README, "Not verified") |
| `init_ref` or `open_auction` refused with `AddressTaken` (0x6B0A) | someone funded the address the nonce gives on Solana | nothing: send again with a fresh nonce (the agent, `init.mjs` and the scripts do, `withFreshNonce`) |
| The reference board is gone from the rollup (a restart that dropped ephemeral accounts; never seen locally) | | `init_ref` at a fresh nonce with the old board's address after the fixed accounts: the payer keeps the new nonce. The agent does it when it finds no board at the payer's nonce |
| The listing is back on mainnet but the mandate's totals did not move | the post-commit action (`withdraw_listing`) was dropped, or the listing is in ephemeral custody, where there is no action | send `withdraw_listing` by hand; it is permissionless and does nothing the second time |
| Commits fail with `InsufficientFundsForRent` | the fee payer ran down to its rent | top it up: `topUp` (rollup-kit-web) or wait for the agent's job; check the reporter key's mainnet balance |
| A book will not close | a bidder has not claimed a refund | `claim_refund` for each bidder, by anyone; the refund always goes to the bidder |
| A book is still in the rollup a minute after `close_book`'s first call there | that call's commit did not land | `close_book`'s retry form (`closeBookPrivate { validator, retry: true }`), 60 s after the last; the agent sends it |
| `close_book` on mainnet refused (0x6B01), the escrow's eata still owned by the delegation program | its undelegation did not land, or a stranger delegated it again | `close_book`'s release form in the rollup (`closeBookPrivate { validator, release: true }`); the agent sends it. Never shown to work: `settle`'s, in the same state, was refused by the local rollup |
| A private listing's winner was not paid by `withdraw_listing` (the listing shows `delivered` 0) | one of the winner's two associated token accounts on mainnet is missing or frozen | open them (anyone may, the associated token program takes any payer) and send `withdraw_listing` again: it pays the winner and closes the listing's two token accounts. The seller's part went home on the first call |
| A private listing's book will not close in the rollup (`BookNotEmpty`) | a losing bidder took its dollars out of the rollup before claiming its refund, so the refund cannot be paid there | the bidder brings an eata for its dollars back into the rollup (initialise if closed, delegate) and claims; nobody else can |
| `withdraw_listing` refuses a private listing that is back on mainnet, or `close_book` on mainnet a book that is | one of the listing's two eatas, or the escrow's, has not landed yet (each undelegation is its own commit) | send it again a second later |
| An auction sold nothing | no bid at or above the reserve | nothing: the agent relists, up to three auctions per mandate, then slices |
| The reference cannot be posted ("the pools disagree too much") | the pools' prices differ by more than 5% | wait; the agent tries every tick. No auction opens on a reference it cannot post |
| Something is wrong with the program or a venue | | the admin pauses (`set_config` with `pause = 1`): no new mandates, listings, bids or slices; cancels, clearing, settlement, refunds and payouts go on |
| An owner wants out | | `cancel_mandate`, then `close_mandate` once the block is back; always available, also when paused |

## Local runs

* Local mode on a plain validator: README, "Local end to end" (`scripts/devnet-e2e.mjs`, `scripts/agents-e2e.mjs`).
* The private path on a local private rollup: `LOCAL_ROLLUP_PRIVATE=1 ../rollup-kit/scripts/local-rollup.sh "<id>=<per broker.so>@<authority file>" "<swap id>=<mock_swap.so>" -- node scripts/local-e2e.mjs --program <id> --swap <swap id> --authority <authority file> --send` (README, "Local end to end"; add `LOCAL_ROLLUP_CRANKER=1` and `--crank` for the Hydra crank, and `scripts/agents-e2e.mjs --private` for the agent driving it). The launcher runs one at a time on a machine (the ports 8899, 7799 and 6699 are fixed; a second caller waits on its lock) and wants 8.1 GB of disk plus 0.17 GB a minute of `LOCAL_ROLLUP_MINUTES`; the launcher's exit 73 (not enough free disk to start), 74 (its disk watchdog stopped the run), 75 (gave up waiting for the lock) and 70 (a validator or helper did not come up) are launcher outcomes, not failed checks. Ran at round 5's code (11 and 12 Dec 2026): 63 of 63 checks, 65 of 65 with the crank, 68 of 68 with `--squat`, 45 of 45 with `--stranger-permission`, 48 of 49 with `--strand` (the release form refused), and the agent's run 11 of 11; `docs/cost.md` has what they measured.
* A bidder in the private rollup needs only dollars there: open the associated token account for the dollar on mainnet, then initialise, fund and delegate the dollar eata (rollup-kit-web's `espl` builders), at least the listing's `bid_lock`. The rollup shows an eata's balance only at an associated account that exists when it first looks. A winner is paid on mainnet, at its associated accounts for the token and the dollar. To leave: undelegate the eata in the rollup (only its owner may), withdraw it on mainnet, and close the empty eata to get its rent back (`closeEphemeralAta` in the client).
* Once per mint and cluster, before the first private listing of a token: the ephemeral token program's vault for that mint (`initializeGlobalVault`; anyone may). The agent's wallet policy allows only this program, so it does not open one itself.
