# Broker: runbook

How to bring Broker up, keep it running and recover it. The hosted devnet instance below was brought up on 14 Dec 2026, between 14:38 and 15:21 UTC. What each step did that day is said under it, and the README's "Deployed state" has the addresses. The setup script and the journey script print a plan until given `--send`. The seller service can send transactions as soon as it starts.

To stop the hosted instance: `sudo systemctl disable --now longtail-broker-seller longtail-broker-buyer` on the VM. There is no other stop switch. The program has a pause flag, and no script sends the `set_config` that sets it.

**Use disposable test tokens only.** Private listing custody can freeze on the current ephemeral token program. The README ("The private rollup path") describes the affected states and the limits of recovery.

## Private custody restrictions

Use single-ledger SPL custody with commit and reveal. Leave `BROKER_LOCAL_CUSTODY_TESTS` unset and omit `--validator`. For builds with a real program ID, the default binary refuses a validator with `NeedsPrivateBuild` (0x701B) and the `per` binary refuses one with `PrivateCustodyDisabled` (0x701C).

For a previously initialized rollup, keep the `per` feature in any recovery build. The guarded build refuses new mandates, listings, delegations and bids on that rollup. Owners can still cancel. Clearing, settlement, refund, withdrawal and closure retain their existing checks. Closing a mandate still requires every live listing to be resolved. This restriction cannot bring back a frozen external account. Stop new submissions and inspect the listing and its vault balances before retrying a failed operation.

Run `bash scripts/check-custody.sh` for an isolated LiteSVM check. To reproduce the private validator run with disposable tokens, prefix only its `per` build command with `BROKER_LOCAL_CUSTODY_TESTS=1` as shown in the README. That opt-in is compiled into the binary. It does not check the cluster at runtime. Keep the artifact separate and never deploy it to a public network. The LiteSVM placeholder requires no opt-in.

## Checks on a disposable Solana validator

LOCAL TEST: generated keys, test mints, a mock swap venue and prices set by the script. Install the client dependencies as in the README, plus the Solana CLI with `solana-test-validator`, the SBF toolchain and Rust. Run from the repository root.

```sh
bash scripts/validator-recovery.sh
```

It uses port 19699. It kills the Rust buyer after its bid lands, then starts it again before reveal. It checks premature withdrawal, an altered reveal, authority checks, duplicate refunds, replay, price and size limits and a forbidden route. It also tests a second sale with the house buyer and an overlapping auction. The house restarts after commitment, stays offline through settlement and book closure, then starts again to fund its resale. A final restart verifies that the resale still counts against the inventory cap. The Rust client independently checks all four closed mandates and the final balances, then retries the first withdrawal. Allow three minutes. It removes its temporary keys and ledger when it exits. Last run on 13 Dec 2026 (23 of 23, as a mode of the script this one replaces); not rerun since the agent changed on 14 Dec.

The house resale it tests is the agent's default (`HOUSE_RESALE=1`). The hosted house runs with `HOUSE_RESALE=0` and keeps what it wins.

The second check of 13 Dec, Chrome signing against the validator with the seller and two buyers, drove the previous web app and was removed with it. The current site sells only tokens with an Orca pool the seller agent measures, and the fixture venue of the local scripts reports no market, so that check needs a Whirlpool pool on a local validator before it can come back. Signing in Chrome is covered against canned replies by `node scripts/browser.mjs` (README, "Setup").

These checks exercise the single-ledger configuration. They do not exercise Orca, Privy, Jupiter, private custody or a hosted Worker.

## Keys and secrets

| Key | Held by | Used for |
| --- | --- | --- |
| Program keypair and upgrade authority | the deployer, offline | `solana program deploy`; never on a server |
| Admin (the upgrade authority) | the deployer | `init_config`, `set_config` (pause, reporter, swap program, bid mode) |
| Agent | the VM, `/etc/longtail/broker/agent.json` | listing, opening, clearing, settling, refunds, slicing |
| Reporter | the VM, `/etc/longtail/broker/reporter.json` | the reference board (`post_ref`). In rollup mode also the top-up of the program's fee payer |
| House | the VM, `/etc/longtail/broker/house.json` | the house agent's bids and reveals |
| Faucet | the VM, `/etc/longtail/broker/faucet.json` | starter kits |
| Journey funder | whoever runs `scripts/real-journey.mjs`, a key of its own | funds the journey's four wallets and takes everything back. Never the admin, the agent, the reporter or the house |
| Service token | the VM's env file (`WORKER_SERVICE_TOKEN`) and the Worker (`SERVICE_TOKEN`, `wrangler secret put`) | the Worker's calls to the agents' token routes |
| CoinGecko key | the Worker only (`COINGECKO_API_KEY`, `wrangler secret put`) | `GET /v1/market`, the mainnet reading the planner page works from |

The hosted services read keys from files, never from the environment. A key file belongs to root with mode 0600, in a directory only root can enter. systemd hands each unit its own two as credentials (`LoadCredential=`): the seller unit gets the agent and the reporter, the buyer unit the house and the faucet, and neither can read the other's. On the VM systemd hands a credential over as mode 0440 owned by root (probed there on 14 Dec 2026, systemd 255), and the agent refuses a key file that group or others can read. So each unit first copies its two credentials into its private `/tmp` with mode 0600 (`ExecStartPre`, `PrivateTmp=true`) and points `<ROLE>_KEYPAIR_FILE` at the copies. No key and no path of a key file is in the env file.

`<ROLE>_KEYPAIR_JSON`, the key itself in the environment, remains for tests and local runs with throwaway keys; setting both forms of one key is an error. `.env.example` names every variable; `pnpm check:secrets` scans the tree for key material before a commit.

## Agent configuration

* For buyer and house roles on the public ledger, put `BROKER_DB` on a writable persistent volume. The default is `broker.sqlite`. Before submitting a commitment the agent saves its encrypted price, quantity and salt. Keep the same wallet and database across restarts. The buyer recovers the opening against the confirmed book and must be online for the reveal window. It purges expired openings on the next tick. A lost database or missed window cannot be repaired by changing the bid. The losing lock can still be refunded after clearing. Private direct bids skip this store.

* Use one house process per wallet. The house bids only on listings of mandates whose agent is `HOUSE_AGENT`. `HOUSE_INVENTORY_CAP` applies to each token mint in atoms. Before bidding, the house counts its wallet balance, unsold tokens in its mandates and possible purchases from outstanding bids. It skips its own sales. With `HOUSE_RESALE=0` (hosted) it keeps what it wins; the rest of this paragraph is the default, `HOUSE_RESALE=1`. A pending resale record contains the public bidder and listing addresses. It is removed after a loss or after the house opens the resale. The listing determines the resale ID so a retry targets the same mandate. This protection is local to the bidding service. It cannot coordinate simultaneous independent operators with the same key.

* On a single ledger the seller refuses to start without `BROKER_VENUE`. `orca` (hosted) reads the pools of `BROKER_MARKETS_JSON` on chain and checks at start that the program's config names the Whirlpool program and that every pool is a Whirlpool of its token against the config's quote mint. `fixture` is for the local scripts: the seller reads synthetic prices from `WORKER_URL/v1/fixtures`, served by the test server in `scripts/agents-e2e.mjs`. The deployed Worker answers 404 there.
* The seller's spending caps (`SELLER_MAX_LIVE_LISTINGS`, `SELLER_LISTINGS_PER_DAY`, `SELLER_MIN_MANDATE_USDC_ATOMS`, `BROKER_MIN_SOL_LAMPORTS`) are counted in its SQLite file and shown in `/status`. The reserve holds in local runs too: fund the agent above 0.05 SOL there, or set `BROKER_MIN_SOL_LAMPORTS=0`.
* In rollup mode the seller and reporter RPC sessions must both return the configured validator from `getIdentity` before the seller starts. This checks the destination. Verify hardware attestation and data rights separately.
* For a local signer, set `AGENT_KEYPAIR_FILE` or `AGENT_KEYPAIR_JSON` and leave every agent-side Privy setting empty. The Privy server wallet below has never run against Privy. To use a provisioned server wallet, set `PRIVY_APP_ID`, `PRIVY_APP_SECRET`, `PRIVY_WALLET_ID` and `PRIVY_WALLET_ADDRESS` together. Configure the wallet policy to restrict transactions to Broker and the compute budget program. The private endpoint also needs permission to sign its login challenge. A wallet with an authorization key takes a base64 PKCS#8 P-256 key in `PRIVY_AUTHORIZATION_KEY` with an optional `wallet-auth:` prefix. Keep the agent clock synchronized.
* Leave the model variables unset, as the hosted units do: the owner fills in the form and the rules write every sentence. The binary still reads `ANTHROPIC_API_KEY` (Claude Messages), or `CLOUDFLARE_ACCOUNT_ID` with `CLOUDFLARE_AI_TOKEN` (a model hosted by Cloudflare), and `BROKER_MODEL`. That code has never run against either provider, and the Worker has no route for it.
* Jupiter is not used with `BROKER_VENUE=orca`. With the fixture venue, set only `JUPITER_API_URL` for the test server's swap API. A configured `JUPITER_API_KEY` selects Jupiter Swap V2 by default. The agent only sends this key to `https://api.jup.ag`. A working mainnet route with the mandate's vaults still needs verification.
* The seller reads the authenticated rollup RPC from `TEE_RPC_URL`. Set the public query filtering service root here and let each signer obtain its own token. The agent's `WORKER_SERVICE_TOKEN` must match the Worker's `SERVICE_TOKEN`.

## Bring up

The hosted devnet instance is the next section, step by step. For a local run in rollup mode (the private path, disposable tokens only):

1. **Build** the program for its address with `BROKER_PROGRAM_ID=<id>` and the `per` feature, as under [private custody restrictions](#private-custody-restrictions).
2. **Initialise**: `node scripts/init.mjs --program <id> --usdc <mint> --swap <program> --validator <rollup validator> --keypair <admin file> --send`. Omit `--send` for the dry run. Only the explicit local private test build accepts a validator and uses direct bids inside the sealed book. Set `TEE_RPC_URL` or pass `--er <query filtering service root>` and provide `--reporter-keypair <file>` to keep the reporter separate from the upgrade authority. The script logs in as the reporter before it initializes the base chain, delegates the fee payer, sends its first top-up and creates the reference board in the rollup.
3. **Agent**: `broker-agent --role seller`, local buyers with `--role buyer`, the house with `--role house`. `GET /healthz` answers `ok`; `GET /status` shows the mode and, in rollup mode, the fee payer.

## Hosted devnet instance (Orca Whirlpools)

The hosted instance is a second program on Solana devnet whose quote token is devUSDC (`BRjpCHtyQLNCo8gqRUr8jtdAj5AjPYQaoqbvcZiHok1k`, Orca's devnet test dollar, not Circle USDC) and whose swap program is Orca's Whirlpool program. Single ledger, commit and reveal. The five steps below are in order. All five ran on 14 Dec 2026: what happened is said under each.

### 1. The program, built for its address

```sh
gh workflow run program.yml -f program_id=<address>
gh run download <run id> -n broker-program -D <directory>
(cd <directory> && sha256sum -c broker.so.sha256 && cat BUILD)
```

`.github/workflows/program.yml` builds `broker.so` for that address and uploads it with its SHA-256 and `BUILD` (commit, address, byte size, toolchain). It installs the Agave release named by `DEPLOY_AGAVE_VERSION` in `toolchain/runtime.env` (4.4.1: cargo-build-sbf 4.5.0, platform-tools v1.57), not the release `ci.yml` tests with, and it fails unless the ELF is SBPF v3 (`e_machine` 247, `e_flags` 3). It deploys nothing and holds no key: deploying is done by hand with the program's keypair.

Before the upload it runs the unit tests and the LiteSVM suites of a single-ledger build against that binary at that address (`runtime_auction`, `runtime_mandate`, `runtime_orca`, `runtime_property`, `runtime_slice`), then `scripts/check-custody.sh`, which takes the address from the job's `BROKER_PROGRAM_ID` and checks that the default build, the `per` build and the `per` build with the local test opt-in each treat private custody as they must at that address. Two suites are left out because a build for a real address fails them by design, with `NeedsPrivateBuild` (0x701B): `runtime_rollup` (it initialises in rollup mode) and `abi_fixtures` (it also compares a file written for the placeholder address). The uploaded binary's own refusal of a validator is checked by `runtime_mandate`.

Run locally with the machine's toolchain (cargo-build-sbf 4.5.0, not the pinned one) and the address `11111111111111111111111111111112`: those five suites and the unit tests pass (98 tests), `abi_fixtures` (2) and `runtime_rollup` (17) fail as described. `check-custody.sh` passes at its default address and at one given in `BROKER_PROGRAM_ID` (three builds, 19 tests each, 14 Dec 2026).

What happened on 14 Dec 2026:

* The workflow first ran at commit `92cb03f` (run 49275849607, 11:28 UTC) with the pinned toolchain, cargo-build-sbf 4.1.0 and platform-tools v1.54. It passed and uploaded a binary of 115,312 bytes.
* Devnet refused that binary at deployment: "sbpf_version required by the executable which are not enabled". Its ELF has `e_machine` 263 and `e_flags` 0. The upload buffer was closed and its 297,373,875 lamports came back to the deployer ([transaction](https://explorer.solana.com/tx/34VojJuJstG7T1aFoMeS9GbvYEaxcxfPG9krBBipmGX9iHZLmEwd7zVbMW8nprk8c7YvcCNwt7y1dEYUyo1JkVDQ?cluster=devnet), 14:39:20 UTC).
* The program that is on devnet was built on the deployer's machine with cargo-build-sbf 4.5.0 and platform-tools v1.57: 104,320 bytes, SHA-256 `96441753fa0e916e299f6711f3210b583ccc2a2da4c50c6e03d6d36f845f9d0a`. It was deployed at 14:38:53 UTC ([transaction](https://explorer.solana.com/tx/4dsq3sB3GdxN4teLdFdxXpvaiYhQcZeoL3EBqVnJqTfv23LYdu28Ey6D9u11FWWsWuu5Xo7H7zM1g1xyoxXqrxrG?cluster=devnet)). Its upgrade authority is `A5sV4PkkVM4gm3rejACvKFgxEMmj8ouGsffSKT5qYVc8`.
* The workflow was then moved to that toolchain (commit `1d6a99e`). Run 49318140757 passed at 15:14 UTC, and its `broker.so` is byte for byte the deployed program (`cmp` against the deployed bytes at about 15:40 UTC). So the next deployment can take the workflow's artifact.

### 2. Setup on devnet: `scripts/devnet-setup.mjs`

Three modes. Without a flag it prints the plan and reads nothing. `--check` reads devnet and simulates every transaction (signatures are not verified, so no key is read) and sends nothing. `--send` signs with `--keypair`. Every transaction is simulated first and sent only if the simulation passes. The last thing printed is one JSON object: the signatures with explorer links, the preflight results and the balances.

```sh
# 1. The upgrade authority initialises: config, reference board, and a simulated swap of a slice in each market's pool.
node scripts/devnet-setup.mjs --program <id> --reporter <reporter address> --keypair <upgrade authority key file> --reporter-keypair <reporter key file> --send
# 2. It buys devUSDC with SOL, then the token with devUSDC, each bounded by --slippage-bps (100).
node scripts/devnet-setup.mjs --program <id> --keypair <upgrade authority key file> --buy-usdc 0.55 --send
node scripts/devnet-setup.mjs --program <id> --keypair <upgrade authority key file> --buy-token Jd4M8bfJG3sAkd82RsGWyEXoaBXQP7njFzBwEaCTuDa 4 --send
# 3. It funds the service keys and the journey's funder: <address>:<sol>[:<devUSDC>[:<token mint>:<token>]], one transaction each.
node scripts/devnet-setup.mjs --program <id> --keypair <upgrade authority key file> --from-admin \
  --fund <agent>:0.25 --fund <reporter>:0.03 --fund <house>:0.1:4 \
  --fund <faucet>:0.2:3:Jd4M8bfJG3sAkd82RsGWyEXoaBXQP7njFzBwEaCTuDa:150 \
  --fund <funder>:0.1:0.2:Jd4M8bfJG3sAkd82RsGWyEXoaBXQP7njFzBwEaCTuDa:8 --send
```

* Steps 1 to 4 of the script (cluster, `init_config`, `init_ref`, preflight) change nothing when they are already done, so every invocation repeats them as checks. A buy or a transfer is done again each time it is asked for: do not repeat a command that printed its signature.
* `init_config` takes only the program's upgrade authority. An existing config that differs is an error; the script sends no `set_config`.
* `init_ref` is signed by the reporter. `--keypair` pays the fee and lends the reporter the board's rent, which the program takes from the reporter.
* The preflight simulates the Whirlpool swap a slice sends. With a Working mandate of this program holding the token it is that mandate's real `slice_swap`. Before the first sale none exists (a mandate is sliced only after an auction round), so it is the same swap with a wallet that holds the token in the mandate's place, and the line says so. A refused route stops the run before anything is bought or funded.
* `--fund` from the program's upgrade authority is refused unless `--from-admin` is given: the journey's funder is a key of its own, and the admin funds it once.
* The amounts above are the plan's, with two changes. The first purchase is 0.55 SOL, not 0.5: by the pool's estimate on 14 Dec 2026, 0.5 SOL buys about 11.20 devUSDC, which after the 4 spent on devSAMO and the 7.2 handed out leaves 0.004, less than the purchase's own 1% bound; 0.55 SOL buys about 12.32. And the house is given devUSDC and no token: in this pass it only bids, and what its wallet holds counts against `HOUSE_INVENTORY_CAP`. The 4 devUSDC buy about 398 devSAMO, of which 158 are handed out.

Run on 14 Dec 2026 with `--send`, in the four invocations above, from 14:40 to 14:47 UTC, against `7GCzW4qVR6PHfD5h7SeNJN7qcseaVPBnc12ER7FPM55D`: `init_config` and `init_ref`, 0.55 SOL for 12.323223 devUSDC, 4 devUSDC for 397.681471829 devSAMO, and the five fundings with the amounts shown. Nine transactions, none repeated. `docs/cost.md`, "Funding the devnet instance", links each one and says what it cost. Before that day the script had run only as a plan and with `--check` against the old program's address.

### 3. Hosted services on the VM

`ci.yml`'s job `broker-agent-release` builds `agent/` on `ubuntu-24.04` (`cargo build --release --locked`, `BROKER_BUILD_SHA` set to the commit, which `/status` reports) and uploads the artifact `broker-agent-linux-x86_64`: the binary, `broker-agent.sha256`, `BUILD` and the files of `deploy/vm/`. Nothing is compiled on the VM.

```sh
gh run download <run id> -n broker-agent-linux-x86_64 -D <directory>
sudo bash <directory>/install.sh <directory>
```

`install.sh` checks the binary against its checksum and stops if they differ, installs it as `/opt/longtail/broker/broker-agent-<sha8>`, moves the symlink `/opt/longtail/broker/broker-agent` to it, installs both units and reloads systemd. It does not start or enable anything, read or write the env file or a key file, create the `longtail` user or touch Caddy; it prints what is left. Running it again with the same artifact changes nothing.

| What | Where |
| --- | --- |
| Seller agent | `longtail-broker-seller.service`, `--role seller`, `127.0.0.1:8803`, `/var/lib/longtail/broker/seller.sqlite` |
| House buyer and faucet | `longtail-broker-buyer.service`, `--role house`, `127.0.0.1:8804`, `/var/lib/longtail/broker/buyer.sqlite` |
| Environment | `/etc/longtail/broker.env` (0640 root:longtail), from `broker.env.example`; fill in `BROKER_PROGRAM_ID`, `HOUSE_AGENT`, `WORKER_SERVICE_TOKEN` |
| Keys | `/etc/longtail/broker/{agent,reporter,house,faucet}.json`, 0600 root, in a directory only root can enter |
| Public paths | `Caddyfile.broker` inside the existing `api.ansht.in` block: `/broker/house/*` to 8804, `/broker/*` to 8803 |

* **Keys per unit.** The key files are root's. systemd hands each unit its own two with `LoadCredential=` (the seller: agent and reporter; the buyer: house and faucet). Neither service can read the other's keys, and no key or key path is in the env file.
* **Credentials are copied before the start.** The agent refuses a key file that group or others can read (`Keypair::from_file`: `mode & 0o077`). On the VM systemd hands a credential over as mode 0440 owned by root, with an ACL entry for the service user. That was probed there on 14 Dec 2026 (systemd 255) with `sudo systemd-run --wait --pipe --quiet -p User=longtail -p LoadCredential=probe:/etc/hostname sh -c 'stat -c "%a %U" "$CREDENTIALS_DIRECTORY/probe"'`, which printed `440 root`. So each unit copies its two credentials into its private `/tmp` with mode 0600 (`ExecStartPre=/usr/bin/install -m 0600 ...`, `PrivateTmp=true`) and points `<ROLE>_KEYPAIR_FILE` at the copies. The better fix is for feed-kit to accept a file under `$CREDENTIALS_DIRECTORY`; the copy goes when it does. Both units were started this way on the VM at about 14:55 UTC on 14 Dec 2026, from build `ab4ae4b`. Each `/status` names the two addresses of its own key files (agent and reporter on the seller, house and faucet on the buyer), and the seller and the house signed the journey's transactions with those keys.
* **Both databases must survive restarts.** The buyer's holds the openings of the house's sealed bids: a bid whose opening is lost cannot be revealed and cannot win.
* **Minimum mandate size.** `SELLER_MIN_MANDATE_USDC_ATOMS` is 30000 in `broker.env.example`. At the service's default (50000) a starter kit's 5 devSAMO, about 50,200 atoms at the pool's price on 14 Dec 2026, is refused as soon as its floor is more than 0.4% under that price, and so is the journey's mandate (47,680 atoms).
* **Health.** `curl -fsS http://127.0.0.1:8803/status` and `:8804/status` on the VM; `https://api.ansht.in/broker/healthz` and `/broker/house/healthz` answer `ok` through Caddy. `agent/API.md` has every route and field.
* **Upgrade and roll back.** A new artifact through `install.sh`, then `systemctl restart` both units. To go back: `ln -sfn broker-agent-<older sha8> /opt/longtail/broker/broker-agent` and restart. The upgrade was done once, on 14 Dec 2026: `broker-agent-e482a2ff` (build `ad176fe`) was installed and both units were restarted at 16:30 UTC, while no mandate and no listing was live. Both `/status` routes reported the new build at 16:35 UTC. `broker-agent-6c8bd3f0` (build `ab4ae4b`) stays in `/opt/longtail/broker` as the binary to go back to. Going back has not been tried.

Checked here: `bash -n install.sh`, its refusals without root (a wrong checksum, a missing unit), and `systemd-analyze verify` on both units, whose only complaint is the binary that is not on this machine.

### 4. The Worker and the site

[`deploy/cloudflare/README.md`](../deploy/cloudflare/README.md) has the commands: set `BROKER_PROGRAM_ID` in `wrangler.json`, set the two secrets, run `prepare.mjs` with the agent's and the house's addresses (it builds the site for devnet and refuses a build that still carries the simulator's strings), `wrangler deploy`, then `node deploy/cloudflare/verify.mjs https://broker.ansht.in`. `SERVICE_TOKEN` must equal the VM's `WORKER_SERVICE_TOKEN`. After that, `bash scripts/smoke-web.sh https://broker.ansht.in` checks that each of the five pages answers 200 with both CoinGecko attribution links.

Run on 14 Dec 2026: the Worker was deployed at about 15:00 UTC as version `4e894756-efea-4e3d-a8a2-8e30417d5103`, with `BROKER_PROGRAM_ID` set to the second program and `SERVICE_TOKEN` set to the VM's value. `verify.mjs` passed 9 of 9 at about 15:05 UTC and `smoke-web.sh` 5 of 5, again at 15:37 UTC. `https://api.ansht.in/broker/healthz` and `/broker/house/healthz` answered `ok` at 15:23 UTC. To go back to the earlier browser simulation: `wrangler rollback 49a48dcd-d7f8-41fd-bc04-92575aa81d41 --name longtail-broker`.

Run again the same day: the site of commit `000b488` went out at about 16:35 UTC as version `9d885255-9832-4ba3-abde-8021121a9fef`. At 16:35 UTC the site answered with that commit's content security policy, and `smoke-web.sh` passed 5 of 5 at 16:37 UTC. At 16:43 UTC, in headless Chrome, Cloudflare's analytics script loaded from `https://static.cloudflareinsights.com` and posted to the site's own `/cdn-cgi/rum`. No request went to `https://cloudflareinsights.com`, and the console logged no policy error. No run of `verify.mjs` against this version is recorded here. To go back to the version before it: `wrangler rollback 4e894756-efea-4e3d-a8a2-8e30417d5103 --name longtail-broker`.

Run a third time the same day: the site of commit `1d0a1b8`, with the planner page `/plan`, went out at 18:13 UTC as version `a091d057-a1ad-4510-8cb0-7c44877f5f7b`, and `verify.mjs` passed 9 of 9 against it at 18:15 UTC, with `/plan` among its five pages. Those four facts are the operator's record. Read from outside afterwards: `smoke-web.sh` passed 6 of 6 at 18:34 UTC. At 18:37 UTC each of the five pages answered with the content security policy of `deploy/cloudflare/README.md`. In headless Chrome at 18:30 UTC the overview and the planner logged no console error or warning, the planner showed a plan from a CoinGecko reading 29 seconds old, and the analytics beacon posted only to the site's own `/cdn-cgi/rum`. To go back to the version before it: `wrangler rollback 9d885255-9832-4ba3-abde-8021121a9fef --name longtail-broker`.

Run a fourth time the same day: the site of commit `ea650dc` went out at 23:09:58 UTC as version `089758d7-d9f2-4f21-bff3-e0de544e4afb`, and `verify.mjs` passed 9 of 9 against it and `smoke-web.sh` 6 of 6, both at 23:12 UTC. Those facts are the operator's record. The deployment changed two things: the hero's third link on the overview reads "Plan on CoinGecko mainnet data", and `/v1/market` gives back whole the fee that the pools state. Read from outside afterwards: at 23:17 UTC the overview's HTML held the new link text, and each of the five pages answered with the content security policy of `deploy/cloudflare/README.md`. At 23:17 and at 23:21 UTC `/v1/market` answered a fee of 30 bps for JUP and for PRCL, the fee each of their pools states. `smoke-web.sh` passed 6 of 6 again at 23:19 UTC. In headless Chrome at 23:18 UTC the overview and the planner logged no console error or warning, and the analytics beacon posted only to the site's own `/cdn-cgi/rum`. To go back to the version before it: `wrangler rollback a091d057-a1ad-4510-8cb0-7c44877f5f7b --name longtail-broker`. No rollback is recorded as tried, for this deployment or an earlier one.

### 5. The real journey: `scripts/real-journey.mjs`

```sh
node scripts/real-journey.mjs --site https://broker.ansht.in --program <id> --agent <agent address> --house <house address> --funder <funder key file> --out <evidence file> --send
```

Without `--send` it prints the plan (every step, address and endpoint) and reads nothing. With `--send` it refuses to start unless `--site`, `--program`, `--agent`, `--house` and `--funder` are all on the command line; it never prints the key file's path. Step 0 is read only and checks everything the run needs (the config, both services' `/status`, the agent's minimum mandate size, the funder's balances, and that the funder is not the agent, the reporter, the house, the admin or the upgrade authority): a failure there ends the run before a wallet is made.

It makes four wallets in memory (seller, bidders A and B, market buyer), has the funder send each 0.012 SOL and its tokens, and signs only as those five keys. The seller creates a mandate of 5 devSAMO naming the hosted agent; the script waits for the agent to list and open, has A and B bid sealed and reveal, waits for the house agent's bid and reveal, and for the agent to clear, settle, refund, withdraw and close the book. The market buyer then buys about 2 devSAMO from the pool, the script waits for at least one slice, and the seller closes. Every step is checked on chain, and the report, the decisions and the trail from the site are checked against `getTransaction`. The last step returns every token and lamport to the funder, also when an earlier step failed (a mandate still open is cancelled and closed first). The run of 14 Dec 2026 took 12 minutes. The funder needs about 0.06 SOL, 5 devSAMO and 0.1 devUSDC free (that run's own check asked for 0.052772375 SOL, 5 devSAMO and 0.098714 devUSDC) and gets all of it back but the fees and the rent the mandate account keeps.

The evidence file is rewritten after every step: the addresses, every signature with its explorer link, each check as pass, fail or skipped, what the parse route answered, and the SOL the funder spent. Exit code 1 when a check fails.

What it shows and what it does not: the market buyer is a wallet of the script, and its purchase is a real trade on the pool, made so that the pool has net buying to slice into. The run shows the slice path executing on a real pool. It does not show the agent answering to a market.

Run once with `--send`, on 14 Dec 2026 from 15:09:14 to 15:21:12 UTC, with `--l1 https://rpc.magicblock.app/devnet --fallback https://api.devnet.solana.com`: exit 0, 61 checks, none failed. The README's "The journey on devnet" has every transaction and what the run found. Two things went wrong in it. Both had one cause, and both were fixed in the agent of `ad176fe`, which has run on the VM since 16:30 UTC the same day:

* The agent's first attempt to open the auction failed and its retry 15 seconds later worked. The decision log of that build did not keep the cause. The agent had taken the reporter's reference post as landed when the RPC first reported it `processed`, and it simulated `open_auction` at `confirmed`, where the post was not yet visible. It now waits for `confirmed`, and a failed row carries the first line of the error.
* The agent logged the slice's proceeds as 0 although the swap paid 0.002023 devUSDC. It read the mandate's devUSDC vault as soon as the swap was `processed`, and that read, made at `confirmed`, returned the balance from before the swap. Because of it the report page hid the price comparison for that mandate until the site of `000b488` went out at about 16:35 UTC. The agent now reads a slice's proceeds from the slice's own transaction, and the report takes a slice's amount from the chain whatever the stored row says. The journey's checks do not compare a fill's proceeds with the chain, so the run passed.

The stored rows of that run were not rewritten. The live report for its mandate now adds up to the mandate account (README, "The journey on devnet", last notes). The new build has worked two mandates since, from 16:48 to 16:58 UTC and from 19:21 to 19:32 UTC: both auctions opened at the first attempt, and both sold whole at auction. On the second, one `withdraw_listing` transaction was never confirmed and the agent sent the step again (README, "The fourth mandate"). So no slice has run on the new build.

The script reaches the chain through `--l1` and `--fallback`, not through the site: the site's `/rpc` took no part in the run. A second run has not been made. The site's `/rpc` has since forwarded the `create_mandate` and `close_mandate` of three mandates that a recording script made on the site with a browser wallet of its own, at 15:48, 16:48 and 19:21 UTC on 14 Dec 2026 (README, "The second mandate", "The third mandate" and "The fourth mandate"). Before that day the script had run only as a plan, in `clients/broker/test/journey.test.mjs` (the command line, the plan's text, the amounts from the captured pool, and the checks it applies to a slice and to a trail), and with its chain readers pointed at devnet read-only.

## Watch

* `GET /status` on each agent (`agent/API.md` has every field). The seller is alive when `now - last_tick_at` is under about four ticks (60 seconds). `low_sol` true on the seller means the agent is at its reserve (`BROKER_MIN_SOL_LAMPORTS`): it lists and sells nothing new and only winds down. On the house it means under 0.02 SOL for the house or 0.05 SOL for the faucet. `caps` shows the listings out and the listings made today. `markets[].error` holds a sentence when the last pool measurement failed.
* `GET /v1/heartbeat` on the site: the Worker's cron reads both `/status` every five minutes and keeps an hour of rows, with `seller_down_since` and `house_down_since`. If the newest row is more than 11 minutes old the cron itself is not running.
* Top up from the admin with `scripts/devnet-setup.mjs --from-admin --fund <address>:<sol>`. `docs/cost.md` has what each key spends.
* The agent's log: one line per failed step, with the mandate. A failed step is not retried every tick: it waits 15 seconds, doubling to 15 minutes, per mandate and kind of step, and the wait is in the `failed` row's `retry_in`. Since build `ad176fe` the row's `error` holds the first line of the cause, with the program error's name where there is one. Rows written before that build have no cause, and the site says "Cause not recorded."
* The decision log (`BROKER_DB`): every step that sent a transaction, with its signature. Market inputs and reasons are blanked after 24 hours by design.
* The public devnet RPC rate limits `getTransaction` (it answered 429 at 2.5 calls a second on 14 Dec 2026). The seller goes on with its last measurement for up to 60 seconds, then waits and says so in the `wait` row's `detail`. A trail is read 8 transactions per request.
* Rollup mode only: `payer.low` true means the fee payer is under `PAYER_FLOOR_SOL` in the rollup. The top-up job (every 60 s) sends `PAYER_TOPUP_SOL` from the reporter key; if `low` stays true, the reporter key itself is short of SOL (the job logs "the keeper ... holds only ..."). And the CoinGecko budget: without `BROKER_VENUE` the agent refuses to start when its polling plan (per token: the pool list every five minutes, composition and trades every 30 s) would outrun `CG_MONTHLY_BUDGET` or `CG_PER_MINUTE`.

## Recover

In this table "mainnet" means the base Solana ledger as opposed to the rollup. Rows that name the rollup, an eata or a commit apply to the private path only.

| Symptom | Cause | What to do |
| --- | --- | --- |
| The site says the seller agent is silent or unreachable, and refuses new mandates | the service is down, or the VM, or Caddy | `systemctl status longtail-broker-seller.service`, `journalctl -u` it, `curl http://127.0.0.1:8803/status` on the VM. Nothing is lost meanwhile. The owner can still cancel. Closing needs any listing that is out to be cleared, settled and withdrawn first, and anyone may send those |
| `wait` rows with `sol_reserve` | the agent is at its SOL reserve | fund the agent key. Winding down (settle, refunds, withdraw, close book) goes on meanwhile |
| `wait` rows with `listing_cap` or `daily_listing_cap` | the seller's caps | wait for books to close or for 00:00 UTC, or raise the cap in the env file and restart |
| `wait` rows with `no_market_data` and a `detail` | the RPC rate limits the agent, or the pool could not be read | wait. If it lasts, point `L1_RPC_URL` at another devnet RPC and restart |
| A `refund_failed` row, then `wait` with `refund_unpaid` | a losing bidder has no token account for the quote token, so the refund cannot be paid | the bidder opens its associated token account for devUSDC (anyone may pay for it), then `claim_refund`, by anyone. The book cannot close until then |
| The faucet answers 503 `low_sol` or `low_tokens` | the faucet key is short | fund it (`--fund <faucet>:<sol>:<devUSDC>:<mint>:<tokens>`) |
| A house bid was placed and never revealed | the buyer service was down through the reveal window, or its SQLite file was lost | nothing brings that bid back. Its lock is refunded after clearing. Keep `buyer.sqlite` across restarts |
| A settled listing stays in the rollup | the commit that hands it back did not land | nothing: the agent sends `settle` again after 60 s (`COMMIT_RETRY_SECONDS`), which schedules only the listing's commit; anyone may |
| `withdraw_listing` is refused (0x6B01) for a private listing back on mainnet, one of its eatas still owned by the delegation program a minute later | that eata's undelegation did not land (each of settle's three lands in its own Solana transaction), or a stranger delegated it again | the agent sends `settle`'s release form (`settlePrivate { release: 1, 2 or 3 }`) once a minute has passed; anyone may. On the local rollup it was refused for an eata a stranger had delegated back (the rollup keeps the custodian's associated account as `settle` left it, owned by the delegation program): nothing else is known to bring such an eata home, and the listing and the mandate stay live (README, "The private rollup path") |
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
| The reference cannot be posted ("the pools disagree too much") | rollup mode with the CoinGecko reader: the pools' prices differ by more than 5% | wait; the agent tries again. No auction opens on a reference it cannot post |
| Something is wrong with the program or a venue | | stop the two units (`sudo systemctl disable --now longtail-broker-seller longtail-broker-buyer`): nothing new is listed, bid on or sliced by the hosted agents. The program also has a pause flag (`set_config` with `pause = 1`: no new mandates, listings, bids or slices; cancels, clearing, settlement, refunds and payouts go on), but no script sends it. The admin would have to build that instruction with the client (`setConfig` in `clients/broker`). It has not been sent to the hosted instance |
| The report page says the fills in the seller agent's log add up to more or less than the mandate account has received | an amount in the agent's log is not what the chain paid. Seen once, on 14 Dec 2026, with build `ab4ae4b`: it logged a slice's proceeds as 0, because it read the vault before the RPC showed the swap at `confirmed` | nothing needs repair. The totals and the price comparison on the page come from the mandate account. Since build `ad176fe` the report takes a slice's amount from the slice's own transaction, so a wrong stored slice row no longer causes this. Before the site of `000b488` the page said "The agent's figures and the mandate account do not agree yet" and hid the comparison for as long as the row stayed wrong |
| The report page says "Checking again every 15 seconds" | the mandate is open and the agent's report is a step behind the mandate account, or a fill is not logged yet | wait. After 45 seconds, or once the mandate is closed, the page stops checking and says which two figures disagree |
| A `slice` row says "proceeds not read yet" | the agent could not read the slice's transaction within about five seconds of confirming it | nothing: the report reads the amount from the chain on a later request and marks the fill `chain`. The stored row is not rewritten |
| A `failed` row right after another step landed, and the next attempt works | the RPC node that simulated the step lagged the node that confirmed the step before it. This is the residual the fix leaves. It has not been seen on build `ad176fe`, which had worked two mandates by 19:32 UTC on 14 Dec 2026. That build's one `failed` row is of another kind, a transaction that was never confirmed (README, "The fourth mandate"). Build `ab4ae4b` failed the first `open_auction` of both its mandates for a different reason: it did not wait for `confirmed` | nothing: the row names the error and the step is tried again 15 seconds later |
| The report page's first load is answered 502 and its next poll works | seen once, on 14 Dec 2026, after the agent's restart. A cold report reads up to 8 transactions from the RPC before it answers. The cause was not pinned down | wait for the page's next poll, or load it again |
| An owner wants out | | `cancel_mandate`, then `close_mandate` once the block is back; always available, also when paused |

## Local runs

* Local mode on a plain validator, with synthetic prices and the mock swap venue: README, "Local end to end" (`scripts/devnet-e2e.mjs`, `scripts/agents-e2e.mjs`).
* The private path on a local private rollup: `LOCAL_ROLLUP_PRIVATE=1 ../rollup-kit/scripts/local-rollup.sh "<id>=<per broker.so>@<authority file>" "<swap id>=<mock_swap.so>" -- node scripts/local-e2e.mjs --program <id> --swap <swap id> --authority <authority file> --send` (README, "Local end to end"; add `LOCAL_ROLLUP_CRANKER=1` and `--crank` for the Hydra crank, and `scripts/agents-e2e.mjs --private` for the agent driving it). The launcher runs one at a time on a machine (the ports 8899, 7799 and 6699 are fixed; a second caller waits on its lock) and wants 8.1 GB of disk plus 0.17 GB a minute of `LOCAL_ROLLUP_MINUTES`; the launcher's exit 73 (not enough free disk to start), 74 (its disk watchdog stopped the run), 75 (gave up waiting for the lock) and 70 (a validator or helper did not come up) are launcher outcomes, not failed checks. Ran at round 5's code (11 and 12 Dec 2026): 63 of 63 checks, 65 of 65 with the crank, 68 of 68 with `--squat`, 45 of 45 with `--stranger-permission`, 48 of 49 with `--strand` (the release form refused), and the agent's run 11 of 11; `docs/cost.md` has what they measured.
* A bidder in the private rollup needs only dollars there: open the associated token account for the dollar on mainnet, then initialise, fund and delegate the dollar eata (rollup-kit-web's `espl` builders), at least the listing's `bid_lock`. The rollup shows an eata's balance only at an associated account that exists when it first looks. A winner is paid on mainnet, at its associated accounts for the token and the dollar. To leave: undelegate the eata in the rollup (only its owner may), withdraw it on mainnet, and close the empty eata to get its rent back (`closeEphemeralAta` in the client).
* Once per mint and cluster, before the first private listing of a token: the ephemeral token program's vault for that mint (`initializeGlobalVault`; anyone may). The agent's wallet policy allows only this program, so it does not open one itself.
