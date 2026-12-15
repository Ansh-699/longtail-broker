<p align="center">
  <img src="docs/media/banner.jpg" alt="Broker" width="600">
</p>

<h1 align="center">Broker</h1>

<p align="center">
  Sell a big token block without dumping it.<br>
  <sub>CoinGecko Long Tail · AI Agents track</sub>
</p>

<p align="center">
  <a href="https://broker.ansht.in"><b>Live app</b></a> &nbsp;·&nbsp;
  <a href="https://broker.ansht.in/plan"><b>Planner</b></a> &nbsp;·&nbsp;
  <a href="docs/README.md"><b>Docs</b></a>
</p>

Broker sells a block of a thin token without dumping it into the pool. A seller signs one mandate that names a hosted agent and sets four limits: a minimum price, a largest slice, a minimum gap between slices and a deadline. The agent first offers the whole block in a sealed-bid auction. Bids are commitments (hashes) until the deadline and are revealed after it. What the auction does not sell, the agent works through a real exchange on Solana devnet, Orca Whirlpools, in slices. The program checks every slice after the swap: exactly the slice left the vault, at least the minimum price arrived, and nobody gained authority over a vault. Every action is a devnet transaction that a visitor can open in the explorer.

Every sale runs on Solana devnet with test tokens. The quote token is devUSDC, Orca's devnet test dollar, not Circle USDC. One page, the planner at https://broker.ansht.in/plan, applies the same selling rules to CoinGecko's live on-chain pool data for JUP and PRCL on Solana mainnet. It is a plan only: it signs nothing and has no wallet control. The agent follows written rules (`agent/src/rules.rs`). No language model writes or decides anything in this build, and the site labels every sentence from the agent "Rule text".

## How it works, in short

1. **Plan.** The planner reads CoinGecko's onchain `pools/multi` for mainnet JUP and PRCL pools. Depth and fee estimate a sale at once, which sets the auction reserve, and five minute net buying sizes the first slice. It signs nothing.
2. **Mandate.** The seller connects a devnet wallet, sets a floor price, a deadline, the largest slice and a minimum gap, and signs `create_mandate` once. The tokens move into a vault the mandate account owns.
3. **Auction.** The hosted agent lists the block and opens a sealed bid auction. Bids are hashes with a lock in escrow, revealed after the deadline, and then the agent clears and settles.
4. **Slices.** Whatever is left is sold in bounded slices through Orca's Whirlpool, and the program checks that exactly the slice left the vault and at least the minimum price arrived.
5. **Report.** Every decision is logged as Rule text with its inputs and its transaction, and the report compares the price with selling at once. Closing the mandate pays the proceeds to the wallet.

```mermaid
flowchart LR
  subgraph Browser["Visitor's browser"]
    Wallet["Wallet Standard wallet on devnet"]
    Site["Static Next.js site"]
  end
  subgraph CF["Cloudflare Worker longtail-broker"]
    Assets["Static pages and assets"]
    RPC["POST /rpc: listed reads, Broker transactions only"]
    API["/v1/*: proxy to the two agents"]
    Market["/v1/market: CoinGecko reading for the planner"]
    Cron["Cron every 5 minutes: heartbeat in KV"]
  end
  subgraph VM["VM behind api.ansht.in"]
    Seller["Seller agent and reporter key"]
    House["House agent and faucet"]
  end
  CG["CoinGecko onchain API, pools/multi"]
  subgraph Devnet["Solana devnet"]
    Program["Broker program 7GCzW4qV..."]
    Orca["Orca Whirlpool program and pools"]
  end
  MB["MagicBlock private rollup mode: disabled in deployable builds"]
  Site --> Assets
  Site --> API
  Site --> Market
  Site --> RPC
  Wallet -->|"signed create, cancel, close"| RPC
  RPC --> Program
  API --> Seller
  API --> House
  Cron --> Seller
  Cron --> House
  Market --> CG
  Seller -->|"list, open, clear, settle, slice"| Program
  House -->|"place_bid, reveal_bid"| Program
  Seller -->|"reads the pools on chain"| Orca
  Program -->|"slice_swap CPI"| Orca
  Program -.->|"not used on devnet"| MB
```

More diagrams, covering the user journey, the data path, the program and the deployment, are in [the docs hub](docs/README.md) and on the site at https://broker.ansht.in/docs.

## What a visitor does

On https://broker.ansht.in, the site built from `web/`. "Deployed state" below says what runs there and since when.

**Plan on mainnet data.** No wallet is needed. On "Planner" the visitor picks JUP or PRCL, enters a block size, a floor, a slice cap and a deadline, and reads what the agent's rules would do on CoinGecko's live numbers. Nothing is signed. ["How CoinGecko API is used"](#how-coingecko-api-is-used) has the page and a picture of it.

A sale on devnet takes four steps:

1. **Connect.** Any Wallet Standard wallet (Phantom, Solflare, Backpack) switched to devnet. An empty wallet takes one starter kit from the faucet: 0.004 SOL, 5 devSAMO and 0.08 devUSDC in one transaction. One kit per address, at most 8 a day and 2 an hour.
2. **Set the limits and sign once.** On "New mandate" the visitor picks devSAMO or devTMAC and sets the quantity, the floor price, the deadline, the largest slice and the minimum gap. The page shows the pool price, the depth and the five-minute net buying the agent measured, what selling the block at once would return, and whether a slice would pass the rules now. One signature moves the tokens into the mandate's vault and names the hosted agent.
3. **Watch the agent work.** The mandate page shows each step with its rule, its inputs and its transaction: the block listed, the auction opened, bids counted, the auction cleared and settled, losers refunded, then slices sold into the pool when the pool shows net buying. The hosted house agent bids on the seller agent's auctions, and anyone can bid with the program's client (`clients/broker`).
4. **Read the report, cancel or close.** The report compares the achieved price with the estimate for selling at once and lists "Every transaction, read from Solana", each with an explorer link. The owner can cancel at any time and closes the mandate to get the unsold tokens and the proceeds back.

The site refuses to build a mandate when the hosted agent has not ticked in the last 60 seconds, so a visitor cannot lock tokens that nobody works.

## Deployed state

<!-- deployed-state:start. This block is the only place that says what is deployed. Replace it whole after each deployment. -->
As of 14 Dec 2026, 23:23 UTC. Every sale and every account below is on Solana devnet, with test tokens that have no value. The planner page reads mainnet data from CoinGecko and sends nothing. "The operator's record" marks a fact taken from the record of whoever ran the deployment. Commit ids and CI run numbers in this document belong to the private development history. The public repository is a source snapshot with a history of its own.

| Piece | State |
| --- | --- |
| Program | [`7GCzW4qVR6PHfD5h7SeNJN7qcseaVPBnc12ER7FPM55D`](https://explorer.solana.com/address/7GCzW4qVR6PHfD5h7SeNJN7qcseaVPBnc12ER7FPM55D?cluster=devnet), deployed at 14:38:53 UTC ([transaction](https://explorer.solana.com/tx/4dsq3sB3GdxN4teLdFdxXpvaiYhQcZeoL3EBqVnJqTfv23LYdu28Ey6D9u11FWWsWuu5Xo7H7zM1g1xyoxXqrxrG?cluster=devnet)). 104,320 bytes, SHA-256 `96441753fa0e916e299f6711f3210b583ccc2a2da4c50c6e03d6d36f845f9d0a`, hashed from the cluster's copy at 15:36 UTC. Upgrade authority [`A5sV4Pkk…`](https://explorer.solana.com/address/A5sV4PkkVM4gm3rejACvKFgxEMmj8ouGsffSKT5qYVc8?cluster=devnet). It was built on the deployer's machine with cargo-build-sbf 4.5.0 and platform-tools v1.57 (SBPF v3). |
| Program build in CI | `program.yml` installs Agave 4.4.1 (cargo-build-sbf 4.5.0, platform-tools v1.57) and checks the ELF. Run 49318140757 at commit `1d6a99e` passed at 15:14 UTC. Its `broker.so` is byte for byte the deployed program (`cmp` against the deployed bytes at about 15:40 UTC). |
| Config | [`9eaKSPaL…`](https://explorer.solana.com/address/9eaKSPaLU2achjKrDRsY4U2JsRwdRHY7GHh9VToHtMiG?cluster=devnet), set by [`init_config`](https://explorer.solana.com/tx/4EGScTiduazjyxxzStDWXxj7teVpetN9qRfPY3GbqcPsxwzgKccn4gBqDt3WFQHN2GcPhLB3oFyvRV2CpnHhrdce?cluster=devnet) at 14:40:43 UTC: single ledger, quote token devUSDC (`BRjpCHtyQLNCo8gqRUr8jtdAj5AjPYQaoqbvcZiHok1k`, Orca's devnet test dollar, not Circle USDC), swap program Orca's Whirlpool program, commit and reveal, 180 s to reveal. The reference board [`287w26EZ…`](https://explorer.solana.com/address/287w26EZsDjk6TZ9HcRT9DfZMyyaM7Yz9VzygFJR8SQm?cluster=devnet) was made by [`init_ref`](https://explorer.solana.com/tx/aQpvZ3MNuxpsmsANrQLnwqT92nHpBnyzhoHKoRMLcRWNTHPTHGSc8cFkFstNr6Vi88KEJnxoTrTMPbzKrur5ewn?cluster=devnet) at 14:40:55 UTC. |
| Seller agent and house agent | Two systemd units on a VM, `longtail-broker-seller` and `longtail-broker-buyer`. They answer behind `https://api.ansht.in/broker/` and `https://api.ansht.in/broker/house/`. They were first started at about 14:55 UTC on build `ab4ae4b` (binary `broker-agent-6c8bd3f0`). Both were restarted at 16:30 UTC on build `ad176fe` (binary `broker-agent-e482a2ff`), while no mandate and no listing was live. The earlier binary stays on the VM for a rollback. At 16:35, 17:00, 18:37, 22:26 and 23:17 UTC both status routes reported build `ad176fe298a020be57c43ff06faec3e5701c59e0`, and `agent/src` has not changed since that commit. Agent [`8CPqCujb…`](https://explorer.solana.com/address/8CPqCujbKYWaTHsjNnaksVMVTasUq2sH2UJmbYj3rWR9?cluster=devnet), reporter [`44wXCkXu…`](https://explorer.solana.com/address/44wXCkXuELA56g8ReCo4i7DYd8kgrUSGeDMAQ99nnaLr?cluster=devnet), house [`5VS7Yycc…`](https://explorer.solana.com/address/5VS7YyccNvGKEWpr6K7RuXCEXmUmqpZcv3q6tPfLHnQB?cluster=devnet), faucet [`9BfZ5TdT…`](https://explorer.solana.com/address/9BfZ5TdTDt97WYo1gE7ZANY8YRtzHekSTFF3faLfqpXm?cluster=devnet). Both tick every 15 s. The seller leaves a mandate alone when it is worth less than 0.03 devUSDC at its floor (`SELLER_MIN_MANDATE_USDC_ATOMS=30000`). The house keeps what it wins (`HOUSE_RESALE=0`). At 22:26 UTC [`/v1/agent/status`](https://broker.ansht.in/v1/agent/status) showed the agent with 0.245325125 SOL, 4 of 20 listings used that day and none out. [`/v1/house/status`](https://broker.ansht.in/v1/house/status) showed the house with 3.848965 devUSDC and the 15 devSAMO it won from the second, third and fourth mandates, and the faucet with 0.18345815 SOL, 2.76 devUSDC, 135 devSAMO and three kits sent. Both routes gave the same figures at 23:17 UTC. |
| Site and Worker | https://broker.ansht.in has served the devnet site since about 15:00 UTC (Worker `longtail-broker`). The version now live is `089758d7-d9f2-4f21-bff3-e0de544e4afb`, built from commit `ea650dc` and deployed at 23:09:58 UTC (the operator's record). It names CoinGecko in the hero's third link, "Plan on CoinGecko mainnet data", and gives back whole the fee that the pools state (`worker/test/worker.test.ts` has the case). `node deploy/cloudflare/verify.mjs https://broker.ansht.in` passed 9 of 9 and `bash scripts/smoke-web.sh https://broker.ansht.in` passed 6 of 6, both at 23:12 UTC (the operator's record). Read from outside after that: at 23:17 UTC the overview's HTML held the new link text, and each of the five pages answered with the content security policy quoted in `deploy/cloudflare/README.md`, which admits Cloudflare's analytics script from `https://static.cloudflareinsights.com`. At 23:17 and again at 23:21 UTC `GET /v1/market` answered a `feeBps` of 30 for JUP, whose three pools each state 30, and for PRCL, whose one pool states 30. At 23:18 UTC the five pages named the same 16 script and style files as the package that `prepare.mjs` left in `deploy/cloudflare/public`. At 23:19 UTC the smoke check passed 6 of 6 again, the five pages and a 404 for an unknown page, and the overview's own script file held the new link text. The version before it, `a091d057-a1ad-4510-8cb0-7c44877f5f7b`, built from commit `1d0a1b8`, was deployed at 18:13 UTC, served until 23:09 UTC and is what a rollback returns to (the operator's record). It added the planner page, [`/plan`](https://broker.ansht.in/plan), "Plan a sale on mainnet data", and wording fixes on the devnet pages. `9d885255-9832-4ba3-abde-8021121a9fef`, built from commit `000b488`, served from about 16:35 to 18:13 UTC (the operator's record). `4e894756-efea-4e3d-a8a2-8e30417d5103` served from about 15:00 to about 16:35 UTC. `49a48dcd-d7f8-41fd-bc04-92575aa81d41`, older still, is the browser simulation. |
| One real sale | [The journey](#the-journey-on-devnet-14-dec-2026) below, 15:09 to 15:21 UTC: 61 checks, none failed. |
| A second mandate, made on the site | 15:48 to 15:58 UTC. A recording script drove headless Chrome on the live site with a wallet it made in memory. The wallet took a starter kit, signed `create_mandate` for 5 devSAMO, and signed `close_mandate` after the hosted house agent had won all 5 at auction. See [the second mandate](#the-second-mandate-made-on-the-site). |
| A third mandate, the first on the fixed build | 16:48 to 16:58 UTC. The same script ran again with a new wallet, against site version `9d885255…` and agents of build `ad176fe`. The agent opened the auction at its first attempt, logged no failed step, wrote its sentences in whole tokens and wrote one `done` row. See [the third mandate](#the-third-mandate-the-first-on-the-fixed-build). |
| A fourth mandate, the one in the video | 19:21 to 19:32 UTC. The recording script made the take that is the demo video, with a new wallet, on the site version deployed at 18:13 UTC and agents of build `ad176fe`. The agent opened the auction at its first attempt. One step was tried again: the agent's first `withdraw_listing` transaction was not confirmed in 45 seconds, and the second landed at 19:31:15 UTC. See [the fourth mandate](#the-fourth-mandate-the-one-in-the-video). |
| The first slice's defect | Fixed, and the fix is deployed. Build `ab4ae4b` logged the journey's slice with proceeds of 0, although its transaction paid 0.002023 devUSDC. Until about 16:35 UTC the report page hid the price comparison for that mandate. The agent of `ad176fe` reads a slice's proceeds from the slice's own transaction, and the site of `000b488` shows the comparison. At 16:38 UTC the journey's report page showed 0.010224 devUSDC per devSAMO against an estimate of 0.010018, and fills that add up to the mandate account's 0.03274 devUSDC. The other symptom, a first `open_auction` refused in simulation, did not recur on the two mandates the new build has worked. The fix for the logged proceeds rests on unit tests that replay the recorded slice transaction and on that repaired report. See the journey's notes. |
| What the pages keep | 24 hours after a row was logged the agent drops the row's inputs, the figures in its sentence and a failed row's cause, and the report loses its estimate for selling at once (`KEEP_SECONDS` in `agent/src/log.rs`). The mandate page says "The agent keeps a decision's inputs for 24 hours." and the report page then says "Immediate sale estimates are available for 24 hours after listing." For the journey that is from 15:10 UTC on 15 Dec 2026, and for the fourth mandate from 19:21 UTC. The answers of `/decisions` and `/report` for those two mandates, as the routes gave them at 22:24 UTC on 14 Dec 2026, are kept in [`docs/evidence/`](docs/evidence), and the pictures under "Screenshots" show the journey's two pages at 20:30 UTC. |
| Stopping it | Stopping the two units stops the agents. An owner can always cancel and close. |
| First program | [`GcB45C6maKEgi6WbBuCnv5cPJKMdCfebGwun1Yqmcdx`](https://explorer.solana.com/address/GcB45C6maKEgi6WbBuCnv5cPJKMdCfebGwun1Yqmcdx?cluster=devnet), the instance of the 13 Dec rehearsal with test mints of its own and a mock swap program, stays on devnet. The site and the agents do not use it. |
<!-- deployed-state:end -->

## The journey on devnet, 14 Dec 2026

`node scripts/real-journey.mjs --send` ran once against the hosted services, from 15:09:14 to 15:21:12 UTC, and passed 61 of 61 checks. The script signed as its funder and as four wallets it made: a seller, bidders A and B, and a market buyer. The hosted seller agent, the reporter key and the hosted house agent sent their own transactions, and the script read those from the chain. Times are block times in UTC. devSAMO and devUSDC are Orca's devnet test tokens.

| Time | Step | Signed by | Transaction |
| --- | --- | --- | --- |
| 15:09:33 to 15:09:53 | The funder sends each of the four wallets 0.012 SOL and its test tokens: 5 devSAMO to the seller, 0.030717 devUSDC to bidder A, 0.04768 to bidder B, 0.020317 to the market buyer | funder (script) | [`2V14bYwv…`](https://explorer.solana.com/tx/2V14bYwvFho5TEx64d4nrJpCStYsMiJYxTMDyHsTgsG35tjxyKXGtCg4prPCbZWCttSiKUfTrZUnV7uzA8pvHe7C?cluster=devnet), [`3qU47jFQ…`](https://explorer.solana.com/tx/3qU47jFQP3PuDsgMccK8cFN36WRCoWURWRL9YzWtrmW3k4Y6tHTTaeuwCSr18yeKvnTe6i37rBhft4pfZ2yEv1fH?cluster=devnet), [`4sZMitoU…`](https://explorer.solana.com/tx/4sZMitoUZFhpEcpceeZtuTLhFvhnChB6RmbjjWpRnuPs4VFbWVg4BVcab1U58EbHSieMDgyA2hA7tUrEPm898wGJ?cluster=devnet), [`xp24wHFN…`](https://explorer.solana.com/tx/xp24wHFNdBLEA69ZRj5jstSc46vUoZhP54rurEGVRvHr7xxA7e1ru1VCTnXW9gpMvUC4t3gtWXCs9JRS6bcdT7n?cluster=devnet) |
| 15:10:05 | `create_mandate`: 5 devSAMO, floor 0.009536 devUSDC, slices of at most 0.5 devSAMO at least 30 s apart, expiry in 16 minutes | seller wallet (script) | [`4mSqEZkN…`](https://explorer.solana.com/tx/4mSqEZkNM9MG89zKgHy4WQeNSBJe72Z18De18dQ1GRng8kD9Kf9bLHab8Lbjb4wbnY4aad9pe7bZ9fGYg3JWBhVC?cluster=devnet) |
| 15:10:09 | `list_block`: the whole 5 devSAMO as one block, in an auction of 5 minutes | hosted seller agent | [`2Wgt7sMk…`](https://explorer.solana.com/tx/2Wgt7sMkZhfgViMUbv4fCo53Ln7jghEU3sYSpNwRn2ogAPnHUmitdcvbb1PSKsrsBaWfE79HXhGaC5kUzkizV81w?cluster=devnet) |
| 15:10:26 | `post_ref`: the pool's price, reserves and fee on the reference board | hosted reporter key | [`Fnz8v33N…`](https://explorer.solana.com/tx/Fnz8v33Nao3MuQzryLYpQrjk6gzgWBNu439GTSQrqAjvxnfQBnrvzDHhqng4s36W1zAHwmCGTHD1hybnPX4Qo9u?cluster=devnet) |
| 15:10:42 | `open_auction`: reserve 0.010018 devUSDC, the price for selling the block at once, above the floor | hosted seller agent | [`cXs5BYJW…`](https://explorer.solana.com/tx/cXs5BYJWopSMFroEAYrdmVVia1NyyNVj1c4XWBGkq7Yshb9YGdKBjgQmwvimBYfmRDLG1a3Ssojfx9rGf8kUKdK?cluster=devnet) |
| 15:10:57 | `place_bid`, sealed: 0.050345 devUSDC locked (5 devSAMO at 0.010069, shown at the reveal) | hosted house agent | [`2DphfK1H…`](https://explorer.solana.com/tx/2DphfK1HeREMTvoV39ZAsn44Zi8EwJPaWs1VVajm4NjzLmBUqEPnBa3tV1oqgvDQiHmHkPUAQGFJYLGFeUXCZz6n?cluster=devnet) |
| 15:10:59 | `place_bid`, sealed: 0.030717 devUSDC locked (3 devSAMO at 0.010239) | bidder A (script) | [`261tat5C…`](https://explorer.solana.com/tx/261tat5CpvvpqL91hSzNkNh7e9RcwAF1HRoVgMpjqN8SMZ3Cz2e8tw5Cf152NvCoLT3Xus2FJCSYpWwC2GBk3FM5?cluster=devnet) |
| 15:11:07 | `place_bid`, sealed: 0.04768 devUSDC locked (5 devSAMO at 0.009536) | bidder B (script) | [`4B9BiT4Z…`](https://explorer.solana.com/tx/4B9BiT4ZvGoxCgwjsreRptN5yQKvunHM7F3AgG5ZaATn6XrNUTNGG8jsWFS8vN1AFSvMF9edgNc1EkeWgqm88hJ8?cluster=devnet) |
| 15:15:13 | `reveal_bid` | hosted house agent | [`4wo4zhHV…`](https://explorer.solana.com/tx/4wo4zhHVB565fxwSu3CXCrnBXacyeZkqpzJPTp4G1EYb5CdgtMeJ3a4eyqjRyWKw4ipm47ze1JtdcK9jdJ4YZ6rb?cluster=devnet) |
| 15:15:18 | `reveal_bid` | bidder A (script) | [`3tfyizdh…`](https://explorer.solana.com/tx/3tfyizdhvULyhSa76itLRbXaoGjJk7BTGR8hQ96MfRfdDXQyGo9vnxUrvWUQn2oxHeDXswjwReJjZeoQGqXcL55g?cluster=devnet) |
| 15:15:24 | `reveal_bid` | bidder B (script) | [`4dbN3kMZ…`](https://explorer.solana.com/tx/4dbN3kMZPrZP2Mho1rZxHqronGejZCsjTxLvZzQr5dsQTkKL9XCSs6tebSwM4i4rA8JYz6ze6ABtyoSr5xayeSXA?cluster=devnet) |
| 15:18:24 | `clear`: bidder A has the highest revealed price at or above the reserve | hosted seller agent | [`65JgkN8G…`](https://explorer.solana.com/tx/65JgkN8GEsfyyJmpYr2fmzREheteruB7Xs3foWcXJwch1vBV6eHqzXpKhBgVgnhsHCeYwKBGwJZtShRu4BSsUG5B?cluster=devnet) |
| 15:18:30 | `claim_refund`: the house agent's 0.050345 devUSDC back | hosted house agent | [`4G83JnxQ…`](https://explorer.solana.com/tx/4G83JnxQpxUcDm3Lykhqioeqzb1G2GGnbvg3AcX5p2stbXrMKVuZD4GFW4YDJFAZCZ3zaiwgcbVV8aos3HkXv57T?cluster=devnet) |
| 15:18:39 | `settle`: 3 devSAMO to bidder A and its 0.030717 devUSDC to the listing. The transaction first creates bidder A's devSAMO account | hosted seller agent | [`589qDt4D…`](https://explorer.solana.com/tx/589qDt4DUaMjn7JLF6mzb2Vuzj65YUbTus61wwHATuVV8QZ4riLWBXLts69VeTEijdS1xwewg3b5YwNpsrcVVHGY?cluster=devnet) |
| 15:18:56 | `withdraw_listing`: 2 unsold devSAMO and 0.030717 devUSDC to the mandate's vaults | hosted seller agent | [`5YArxAZg…`](https://explorer.solana.com/tx/5YArxAZghHRq56Un5XtfE57LDpmHd1GvkmbknLL2NadLz66mRrMndfNdxwHmLu4pakuHgJrVyFLRP1s1dLjC3hwq?cluster=devnet) |
| 15:19:12 | `claim_refund`: bidder B's 0.04768 devUSDC back | hosted seller agent | [`5NCzkP4s…`](https://explorer.solana.com/tx/5NCzkP4sp6LXAPTXgwtzUC1XbrLxKLupopRHKZqkAoVpPvbWE8Hn7bzsLpixBaViw5Ui3Xc2nYLzQCKLEfUGVF4u?cluster=devnet) |
| 15:19:13 | `close_book` | hosted seller agent | [`8riMmGdb…`](https://explorer.solana.com/tx/8riMmGdbR7oj1pdyQGs5EMo8ceM88yfbGY2FKUwrz5jYRRgfdjTXuFdS8BEqdEtXneuSTyLFL2cSEhuqdXevnBY?cluster=devnet) |
| 15:19:26 | A swap in Orca's pool: 0.020317 devUSDC for 2.019881621 devSAMO | market buyer (script) | [`5et96Mfr…`](https://explorer.solana.com/tx/5et96Mfrg3dEVtLWu8fZVkHuvGqZiMgsAVinowyusWAt29kSJQL5RFkcsKjbARBjSrBGFTUVQtLaSiVJzvojUUyn?cluster=devnet) |
| 15:19:31 | `slice_swap`: 0.201988162 devSAMO for 0.002023 devUSDC through the Whirlpool program | hosted seller agent | [`4cvcsiEL…`](https://explorer.solana.com/tx/4cvcsiEL1rxrKRzK3N5DQmxSBHSuNop2e7XV7gKuZ1ce4GdKDYmsptkZkTd5Tj2A7JLNJaZZUzCEBctk97XcyVyz?cluster=devnet) |
| 15:19:54 | `close_mandate`: 0.03274 devUSDC and 1.798011838 unsold devSAMO to the seller | seller wallet (script) | [`7cNDoYk8…`](https://explorer.solana.com/tx/7cNDoYk8C9E4zR4P5oo2RqTLBeHuYBNV1ZNy98D8VJ5Aw6QxDWYdWfoAXKekBQTX1ahBKDza18xv1o7nGRPtiWY?cluster=devnet) |
| 15:20:57 to 15:21:10 | The four wallets close their token accounts and send everything to the funder | funder and each wallet (script) | [`2CXhuhuW…`](https://explorer.solana.com/tx/2CXhuhuWMKgt9VtMBknUKEwr6W2bpCntEKaih7fWFXdYtddTJLJq7i7FtGX45dke4yhctV8FaYGMdCBx8ohWRi8b?cluster=devnet), [`5Dru7FkB…`](https://explorer.solana.com/tx/5Dru7FkBEKuxv7t62KQudpZY74E9yDoQthgAdwyxE4c3kdkHT3YHhZiybP4EunMk5YR98ZMeP2iSTuNaoedU9E3K?cluster=devnet), [`5qUMCyZA…`](https://explorer.solana.com/tx/5qUMCyZAHHxBQUDLcyd5t96nmD7p1bBZr8C8D1QSvuXiyhNfba1nzoc7Lv4UK2vK4dn8ZsKDap3BCJ2ZFuxrWRjm?cluster=devnet), [`5KQd6uSS…`](https://explorer.solana.com/tx/5KQd6uSSB2ykVVy7UFGMGhS5gCm4DKZ6LFXYH8fkziJ5iWgWn3rGnRbRciyRevaQv8yARpoW7QZiD2Q2ndTcGY2r?cluster=devnet) |

* Mandate [`yuRCCm3Z…`](https://explorer.solana.com/address/yuRCCm3Z3eLL4VeQsQjAFjiuTgVF2yGHxgHjmPR5ir6?cluster=devnet), listing [`G9yikh6K…`](https://explorer.solana.com/address/G9yikh6Ks5dahLqkgtxV4WCRpxfLhK2AFgUrxjbsgjmf?cluster=devnet), funder [`5RUA4TWq…`](https://explorer.solana.com/address/5RUA4TWqBKfterdk8z7kpKTuYs2egrnb6DLg9YzFm8Mk?cluster=devnet). The pool is Orca's devSAMO/devUSDC Whirlpool [`EgxU92G3…`](https://explorer.solana.com/address/EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4?cluster=devnet).
* **The auction.** Bids closed at 15:15:09 UTC and reveals at 15:18:09 UTC. The reserve was 0.010018 devUSDC per devSAMO, what the pool would pay for the whole block at once, and it was above the seller's floor of 0.009536. The escrow held exactly the three locks, 0.128742 devUSDC. Bidder A won 3 devSAMO at its own price of 0.010239. Bidder B bid below the reserve. The house agent bid 0.010069. Both got their whole lock back.
* **The slice.** This was the first `slice_swap` on the live program. The agent measured 2.019881621 devSAMO of net buying in the last five minutes and sold a tenth of it, 0.201988162 devSAMO, under the mandate's cap of 0.5. The vault fell by exactly that amount and received 0.002023 devUSDC, which is 0.010015 per devSAMO.
* **What the slice shows.** The market buyer is a wallet of the script. Its purchase is a real trade on the pool, made so that the pool has net buying to slice into. The run shows the slice path executing on a real pool.
* **The result.** The seller closed with 0.03274 devUSDC for 3.201988162 devSAMO, an average of 0.010224 rounded down, and took back 1.798011838 devSAMO unsold.
* **What the script used of the site.** `GET /v1/agent/status` and `GET /v1/house/status` before it made a wallet. `POST /v1/parse` once, which answered 404: no model route exists. `GET /v1/mandates/<mandate>/report`, `/decisions` and `/trail` at the end. It compared the report's totals with the mandate account and checked all 12 decision rows and the trail's 17 transactions against `getTransaction`. Its own transactions went straight to the RPC endpoints (`rpc.magicblock.app/devnet`, then `api.devnet.solana.com`). They did not go through the site's `/rpc`.
* **Cost.** The funder ended 0.000329325 SOL down. The seller agent spent 0.001742075 SOL, the house agent 0.000774475 and the reporter 0.000005. `docs/cost.md` breaks each down.
* **Two things went wrong.** The agent's first attempt to open the auction failed at 15:10:26 UTC, and the attempt 15 seconds later worked. The decision log kept the failed step and not its cause. Second, the agent logged the slice as "received 0 USDC atoms", although the slice's [transaction](https://explorer.solana.com/tx/4cvcsiEL1rxrKRzK3N5DQmxSBHSuNop2e7XV7gKuZ1ce4GdKDYmsptkZkTd5Tj2A7JLNJaZZUzCEBctk97XcyVyz?cluster=devnet) paid the vault 0.002023 devUSDC.
* **Why.** Both had one cause. The agent of build `ab4ae4b` counted a transaction as landed at the first status the RPC reported, `processed`. It reads accounts and simulates its next transaction at `confirmed`, which comes later. So the vault balance it read after the swap was the balance from before the swap, and the difference it logged was 0. And it simulated `open_auction` before the reporter's reference post of 15:10:26 was visible, so the simulation refused it. While the cause was traced on 14 Dec 2026, a probe sent 8 fresh devnet transactions: 7 were still `processed` at the first ask and turned `confirmed` 0.9 s to 7.1 s later.
* **What it did to the report.** The mandate account's totals were right throughout. But the report's slice fill carried 0, so the fills did not add up to the mandate's proceeds. Until about 16:35 UTC the report page said "The agent's figures and the mandate account do not agree yet, so the agent's report is not shown. Checking again every 15 seconds." in place of the price comparison.
* **What was changed.** In the agent, commit `ad176fe`: a transaction has landed only when the cluster reports it `confirmed`. A slice's proceeds are read from the slice's own transaction, as the change of the mandate's devUSDC vault in `getTransaction`. A row whose amount could not be read says "proceeds not read yet" and never 0. The report takes a slice fill's amount from the chain and marks every fill `chain` or `log`. A failed step's row carries the first line of the error, with the program error's name. Sentences give amounts in whole tokens with their symbols, and a finished mandate gets one `done` row. In the site, commit `000b488`: when the logged fills do not add up, the page says which two figures disagree and by how much, and takes the totals and the price comparison from the mandate account. For an open mandate, whose report can be a step behind, it still holds the report back for up to 45 seconds. Both units were restarted on the new build at 16:30 UTC, and the site went out at about 16:35 UTC.
* **How this mandate's report read on 14 Dec, after the fix.** The stored log was not rewritten. At 16:35 UTC [the report route](https://broker.ansht.in/v1/mandates/yuRCCm3Z3eLL4VeQsQjAFjiuTgVF2yGHxgHjmPR5ir6/report) gave the auction fill as 3 devSAMO for 0.030717 devUSDC, marked `log`, and the slice fill as 0.201988162 devSAMO for 0.002023 devUSDC, marked `chain`. Together that is 0.03274 devUSDC, the mandate account's proceeds. The average is 0.010224 devUSDC per devSAMO against an estimate of 0.010018 for selling the block at once, 205 bps better. At 16:38 UTC the [report page](https://broker.ansht.in/m/report?id=yuRCCm3Z3eLL4VeQsQjAFjiuTgVF2yGHxgHjmPR5ir6) showed that comparison and, under the fills, "These fills add up to 3.201988162 devSAMO for 0.03274 devUSDC. The mandate account on Solana: 3.201988162 devSAMO sold for 0.03274 devUSDC." The slice's stored sentence still ends "received 0 USDC atoms". The [mandate page](https://broker.ansht.in/m?id=yuRCCm3Z3eLL4VeQsQjAFjiuTgVF2yGHxgHjmPR5ir6) prints it as "received 0 devUSDC" and adds a line under it with the chain's 0.002023 devUSDC. The failed row of 15:10:26 has no stored cause, and the page says "Cause not recorded." All of this is as read on 14 Dec 2026: once its rows are 24 hours old the agent drops their inputs and figures ("Deployed state", "What the pages keep"), and [`journey-decisions.json`](docs/evidence/journey-decisions.json) and [`journey-report.json`](docs/evidence/journey-report.json) in `docs/evidence/` keep the two route answers of 22:24 UTC.
* **What is shown on the new build.** The new build has worked two mandates, the third from 16:48 to 16:58 UTC and the fourth from 19:21 to 19:32 UTC. It opened both auctions at the first attempt. On the third it logged no failed step. On the fourth it logged one: its first `withdraw_listing` transaction was not confirmed in 45 seconds, and the second landed at 19:31:15 UTC ("The fourth mandate"). The fix for the logged proceeds rests on unit tests that replay this slice's recorded transaction (`agent/tests/fixtures/trail/journey.json`) and on the repaired report above.
* **Read back.** All 27 of the journey's transactions were read from devnet RPC between 15:25 and 15:29 UTC on 14 Dec 2026. None carries an error. One more transaction belongs to the run and is not in the script's record: at 15:10:56 the house agent opened its devSAMO token account ([transaction](https://explorer.solana.com/tx/59GzVheJWGqMztPFbZ7hktoPK96LpYaxHWWg7eKL256QvXyEQeHPAdpAY1DsjMKpTbUsD1noTpiwyhjY8KJQVnKh?cluster=devnet)).

### The second mandate, made on the site

On 14 Dec 2026, from 15:48 to 15:58 UTC, a script recorded an earlier take of the demo video on the live site. It drove headless Chrome with a Wallet Standard wallet whose key it made in memory, and it clicked through the site's own pages. The site was version `4e894756…` and the agents were build `ab4ae4b`, both from before the fix. Times are block times in UTC.

| Time | Step | Signed by | Transaction |
| --- | --- | --- | --- |
| 15:48:31 | Starter kit, asked for by the "New mandate" page: 0.004 SOL, 5 devSAMO and 0.08 devUSDC, with the wallet's two token accounts | hosted faucet | [`2PkR4djT…`](https://explorer.solana.com/tx/2PkR4djT1eCo4kXKu3ecctK4RNGAHGs9xX634XbiTzhYCv3K92BGzGxLix31di3KYDnvvkSckzkAJCMtGnkT2fnT?cluster=devnet) |
| 15:48:53 | `create_mandate`: 5 devSAMO, floor 0.0096 devUSDC, slices of at most 0.5 devSAMO at least 60 s apart | browser wallet (script) | [`34cTp8PZ…`](https://explorer.solana.com/tx/34cTp8PZNSgz3nChSPMtwaKCXbKn24rq6S5zbQEthUiNv6aDVTcUgCGoaTEXppj1FyoTZpYXCiDD5bsPR8rUDzYK?cluster=devnet) |
| 15:49:02 | `list_block`: the whole 5 devSAMO, in an auction of 5 minutes | hosted seller agent | [`yyvPYipq…`](https://explorer.solana.com/tx/yyvPYipqSBero3u6kv7uVuV4cJY8gUCrViEqhUJfejBWnvDg5wMJiYvzrSZnALrPzib8FyzgVe64MGhFtvBPYjv?cluster=devnet) |
| 15:49:35 | `open_auction`: reserve 0.010018 devUSDC | hosted seller agent | [`463Q6Gbd…`](https://explorer.solana.com/tx/463Q6GbdEymqSFqH2EhbfAFr7kpT48vDMVKaqLz9YCNiNyFAA1taWy6ur3aVDpgksppUW37KBiux7fBGih8J2eMu?cluster=devnet) |
| 15:49:37 | `place_bid`, sealed: 5 devSAMO at 0.010069, shown at the reveal | hosted house agent | [`35ADiQCX…`](https://explorer.solana.com/tx/35ADiQCXzEKGZJ5o68qbGYTPi22dupztMKjCAceFtCggg34fPizzoE8DB1dFg6YdaBwf4oA5vMAB8YWysfMY8J3a?cluster=devnet) |
| 15:54:09 | `reveal_bid` | hosted house agent | [`67RswR5v…`](https://explorer.solana.com/tx/67RswR5v2DFcjSBxycf2ybNBzdmBn54RCAuiUK3BqzhEog4Z6jNjKvGaFs2k61rYaQr9F3pNLMQCVA2eVdtT5ZsL?cluster=devnet) |
| 15:57:01 | `clear` | hosted seller agent | [`JTs95sNy…`](https://explorer.solana.com/tx/JTs95sNyL3TkqV1fuw8ekbatSh41cUjSWNCKdrMR6p775NN7e11BTtaGUmLWJwGtNsncayZ2DXquhmBy9RMCkzS?cluster=devnet) |
| 15:57:18 | `settle`: 5 devSAMO to the house agent | hosted seller agent | [`4uus9P49…`](https://explorer.solana.com/tx/4uus9P49tBfcgTvjhXqS36HJRN7eCEZdoB1qMHRuaVva8h4LHCaxjJ8LURVyLG3iG57sRbphTJofT9TpAM5o4D9h?cluster=devnet) |
| 15:57:34 | `withdraw_listing`: 0.050345 devUSDC to the mandate's vault | hosted seller agent | [`4ZiazXDz…`](https://explorer.solana.com/tx/4ZiazXDzQ8MkPbDWJJFDdpH31D2YnF9rAUFpg3GH21YmVm21xx3AXGQvirWCzetbqa8NzeJCRqJfzz7q8nT7xYMf?cluster=devnet) |
| 15:57:51 | `close_book` | hosted seller agent | [`NcqZ1rPg…`](https://explorer.solana.com/tx/NcqZ1rPg9uqb3NAmGSGJ9S3oxioJJLoMGQGZSmuXjzFci38A7DA9Q1pckCvoFwb3uSg59MDexSenCpTS4AxFwXd?cluster=devnet) |
| 15:58:46 | `close_mandate`: 0.050345 devUSDC to the wallet | browser wallet (script) | [`4NTn6yPP…`](https://explorer.solana.com/tx/4NTn6yPPX1symbhcWVkkLZKDmLJ4UDwEmsU2nVj28TKX6oVWC8wWW27gyMRaudwiAzZcinLNUtHVkxcxBfPGb275?cluster=devnet) |

* Mandate [`3jU6pcBM…`](https://explorer.solana.com/address/3jU6pcBMAxJXjoTXH7E1vSKx1gfz4u4dg5fnc2gT7bW8?cluster=devnet), listing [`bAYi4DSa…`](https://explorer.solana.com/address/bAYi4DSadUNskzibnk3uiUuiFUq7Ebzu9VVQsPJK3ps?cluster=devnet), wallet [`5iFjzMsJ…`](https://explorer.solana.com/address/5iFjzMsJ4411KpgBRtvGccBoEiiiwjmwt1fzH7Hyyv5S?cluster=devnet). The status of all 11 transactions was read from devnet RPC at 17:02 UTC on 14 Dec 2026, and none carries an error.
* **What it shows.** The faucet sent its first kit when a page of the site asked for one. The page built `create_mandate` and `close_mandate`, the wallet signed them in the browser, and the page sent them through the site's `/rpc`, the only way the site's code reaches Solana. The recording's log has both requests answered 200 with those signatures. So the Worker has forwarded two signed Broker transactions.
* **The result.** The hosted house agent won all 5 devSAMO at 0.010069 devUSDC each, 50 bps above the estimate of 0.010018 for selling at once. The wallet closed with 0.050345 devUSDC.
* **The same first failure.** The agent's first attempt to open this auction failed too, in the row of 15:49:18 UTC, and the next attempt worked. It is the fault described in the journey's notes, on the build from before the fix. That build also wrote two `done` rows for this mandate. Build `ad176fe` writes one.

### The third mandate, the first on the fixed build

On 14 Dec 2026, from 16:48 to 16:58 UTC, the same recording script ran again on the live site, with a new wallet made in memory. This time the site was version `9d885255…` and the agents were build `ad176fe`. Times are block times in UTC.

| Time | Step | Signed by | Transaction |
| --- | --- | --- | --- |
| 16:48:07 | Starter kit: 0.004 SOL, 5 devSAMO and 0.08 devUSDC | hosted faucet | [`4ixZwkSC…`](https://explorer.solana.com/tx/4ixZwkSC21FDAfpVPzGJeSnRJYqkgnYzk3j8xmXqVjAmTUWbmw3RQb3yvwY8Jx7k3BF52bJt2e33MCKRQUg5T48R?cluster=devnet) |
| 16:48:29 | `create_mandate`: 5 devSAMO, floor 0.0096 devUSDC, slices of at most 0.5 devSAMO at least 60 s apart | browser wallet (script) | [`4fc7eUfH…`](https://explorer.solana.com/tx/4fc7eUfHp95jHH8tDW1DD9pYxNFRsQb1TY9p189zK6TDcumbGJ7mqCuqYdQUWKnB7Kc65VQ9jbcvwd6ftWU6eAzc?cluster=devnet) |
| 16:48:35 | `list_block`: the whole 5 devSAMO, in an auction of 5 minutes | hosted seller agent | [`2EBaFajb…`](https://explorer.solana.com/tx/2EBaFajbLpAgZwRKA3aF49SBeUFDMjmnAaxJXzG1pmWY9JFwLc9RDDNVmu4UcxzPsTq6c29MKLd7SmBLmWxm68Dk?cluster=devnet) |
| 16:48:54 | `open_auction`, at the first attempt: reserve 0.010018 devUSDC | hosted seller agent | [`4pvcCrn4…`](https://explorer.solana.com/tx/4pvcCrn4aTGYHicpNC6FXoi3Nr8CKvKxvDvPWSbyh9vYwmrCsDoQyr4WfTNPF1xrpMMfndLLR6T8ewW9j4qgxH9q?cluster=devnet) |
| 16:49:07 | `place_bid`, sealed: 5 devSAMO at 0.010069, shown at the reveal | hosted house agent | [`5Sr8RECf…`](https://explorer.solana.com/tx/5Sr8RECfe9tspAVhfGvwR4yCCC79FbhgtbFsUCnbiekg9kLsxr2BrinFa3mQa66bYaE9mzrd3u6tK7HZbiyiSWYs?cluster=devnet) |
| 16:53:39 | `reveal_bid` | hosted house agent | [`btrciPFE…`](https://explorer.solana.com/tx/btrciPFEeXoZL3mzzWNpfSuus7PfEL212FBTjWbucoM1NUF6mzKg9eVcDknstMiGFM7daTXBRAGZBGUyJXsjPhj?cluster=devnet) |
| 16:56:46 | `clear` | hosted seller agent | [`2jP58vZr…`](https://explorer.solana.com/tx/2jP58vZr18xKmAy4LhQ5CqXK4kWzLHtVjFYKGzS5MEDDQEzVtGNCsbEDTvTwdoetNETPpPxyw3nW88TyrBh8bvDQ?cluster=devnet) |
| 16:57:02 | `settle`: 5 devSAMO to the house agent | hosted seller agent | [`49hC8kB3…`](https://explorer.solana.com/tx/49hC8kB3Q5EBSLxgvSff7sH7AXuioFMG3vFkPbTWgPiTn6EuAQdvbfxPVJVEQH6VaG3CcMj1HxmLYkiGF3Syoix4?cluster=devnet) |
| 16:57:20 | `withdraw_listing`: 0.050345 devUSDC to the mandate's vault | hosted seller agent | [`4VD1vxeg…`](https://explorer.solana.com/tx/4VD1vxegRdwuWT7X7RFNraMdEhYDvvLkzTHBMwZfLaDkcFwgRuxUemoAuAdniq3BvXv4howHRNcS53eGUAVyW5my?cluster=devnet) |
| 16:57:36 | `close_book` | hosted seller agent | [`zXmQ63HN…`](https://explorer.solana.com/tx/zXmQ63HNVWXGsf7kqXRCoXqPY1Ugy61SWr3APs4TVgACrPNwQ9FpdWUGGXFdhBawz1AddEpGaqtaLRscf5RWJqw?cluster=devnet) |
| 16:58:48 | `close_mandate`: 0.050345 devUSDC to the wallet | browser wallet (script) | [`3wjVYnTU…`](https://explorer.solana.com/tx/3wjVYnTUnJK4BDQkjvRQDmPRFtQEdW2YsM3g2tK4pB4x3rzXvcufZ79LiCsYP3xJBWbT1YmdKK2N1RzBNV5qbyX5?cluster=devnet) |

* Mandate [`8oCwVuFS…`](https://explorer.solana.com/address/8oCwVuFSDxvztv6CGYELp2nVBdCdoFgHqgR9o1vP9B1X?cluster=devnet), listing [`GtX6t3Qf…`](https://explorer.solana.com/address/GtX6t3Qf2VNY28eZCrZ312dWXDkoJwnH5wDoN7cv64Gg?cluster=devnet), wallet [`BeLGtUbW…`](https://explorer.solana.com/address/BeLGtUbWhq175xHKEEVaiTjXFHr9GWVyPhUJMkzzmuWZ?cluster=devnet). The status of all 11 transactions was read from devnet RPC at 17:02 UTC on 14 Dec 2026, and none carries an error.
* **What the new build did differently.** The agent listed at 16:48:35 and opened the auction at 16:48:54, at the first attempt. Its log for this mandate has 8 rows and no failed step. Both mandates worked by the old build have a failed first `open_auction`. The sentences give amounts in whole tokens ("sold in the auction 5 devSAMO; received 0.050345 devUSDC"). When the agent had finished it wrote one `done` row.

### The fourth mandate, the one in the video

On 14 Dec 2026, from 19:21 to 19:32 UTC, the recording script ran on the live site a third time, with a new wallet made in memory. That take is the demo video. The site was the version deployed at 18:13 UTC and the agents were build `ad176fe`. Times are block times in UTC.

| Time | Step | Signed by | Transaction |
| --- | --- | --- | --- |
| 19:21:04 | Starter kit: 0.004 SOL, 5 devSAMO and 0.08 devUSDC | hosted faucet | [`3CBH6gTh…`](https://explorer.solana.com/tx/3CBH6gThvVX3C1HfnffEyThgWpMMb5KPZUFB3RXHmwttVUpPMoTpBTjo5C6m8vGrCE7afSrtCe6zWmzXEh28vWKA?cluster=devnet) |
| 19:21:25 | `create_mandate`: 5 devSAMO, floor 0.0096 devUSDC, slices of at most 0.5 devSAMO at least 60 s apart | browser wallet (script) | [`2cHfc9kj…`](https://explorer.solana.com/tx/2cHfc9kj3MnU2cBYfVCgiuBC78KYViaqBdhpZXdzS9kkNVEeK7Wzf4BDCE7gUfYyyLEPRairXDj8mo1N1F2skRaq?cluster=devnet) |
| 19:21:30 | `list_block`: the whole 5 devSAMO, in an auction of 5 minutes | hosted seller agent | [`56WTYB83…`](https://explorer.solana.com/tx/56WTYB83FdzWVB6MnTd2P9EEXqbqeKKRPA5tsZNMzaAS8v6Vd9UNBTiPzgvuA7FbdNxjHTfkb3Ze6qpuPY2KqgaG?cluster=devnet) |
| 19:21:48 | `open_auction`, at the first attempt | hosted seller agent | [`zexSsfCd…`](https://explorer.solana.com/tx/zexSsfCdwReQmBSGP4EsR8RDc5b6NzBdZn1LWrfURwMMKnYtUJGVNbxX2VniTNhNnV2VoWS3thnhrbr8GraK8rk?cluster=devnet) |
| 19:21:53 | `place_bid`, sealed: 0.050345 devUSDC locked (5 devSAMO at 0.010069, shown at the reveal) | hosted house agent | [`22atABqW…`](https://explorer.solana.com/tx/22atABqWTvr54vM1T44VLzdBxmNWVhWsfcLBX3JtaWRjqU4Y7PrujifhzuJYMZZ9F3XUgKK8YKzMWHR5pKtch7yt?cluster=devnet) |
| 19:26:39 | `reveal_bid` | hosted house agent | [`5V3X5ZLN…`](https://explorer.solana.com/tx/5V3X5ZLNzcwThjZ9YEjLLk1hWvaZsUC5kamcUThz4BU3bpDRGni9ym7vrUgqXqbZUqS8MwJ378gkvJko6X7ws5Lw?cluster=devnet) |
| 19:29:40 | `clear` | hosted seller agent | [`2RGaMyoS…`](https://explorer.solana.com/tx/2RGaMyoSi87gcVYCeDCS5NTpfYPs7ntQBZP5j8Yd5qNDwHM1FRQdtWw5zGRCFM3iQPuBYVbnTw8ShLTMQF49SPWW?cluster=devnet) |
| 19:29:58 | `settle`: 5 devSAMO to the house agent and its 0.050345 devUSDC to the listing | hosted seller agent | [`kTqE5hbQ…`](https://explorer.solana.com/tx/kTqE5hbQMS1WxA3a97PHFLTVw4q5QJgRpPN7MzUyRf7GSv7jFbJwXQCbmf2miPSfQHHTk9tD3Sd6NDhFSwDwHjK?cluster=devnet) |
| 19:31:15 | `withdraw_listing`, the second attempt: 0.050345 devUSDC to the mandate's vault | hosted seller agent | [`48fS6j2h…`](https://explorer.solana.com/tx/48fS6j2hZWwecK9JUUtnd8x84JEke8q5j38x6ZrMe6kj3b5uoagRmvGQzjKyUtHmxkykJZyrbmqLrorhBdfSz8g5?cluster=devnet) |
| 19:31:31 | `close_book` | hosted seller agent | [`2CY3Zhms…`](https://explorer.solana.com/tx/2CY3ZhmsMuuMNRngd8HFykNDw5T7qiJ6fVnahpJy1BdHexPoGogcUtYVy34n2zUeB98zKHP4WvEx5bj6mDBWwjCV?cluster=devnet) |
| 19:32:39 | `close_mandate`: 0.050345 devUSDC to the wallet | browser wallet (script) | [`5MTGC9Ee…`](https://explorer.solana.com/tx/5MTGC9Ee2HNdi54Np5DaBhSgWJBJj6HzhvjQTzjWJg13E4H1b3cGsXcJz8iKRkWZtYQi19CXnz2mj5qWsfN62Wpq?cluster=devnet) |

* Mandate [`CRCUMtWX…`](https://explorer.solana.com/address/CRCUMtWXQ7LkRew9Y1iATRbPu1yzuaDYbAUC2pSzPPzr?cluster=devnet), listing [`4Zj9Gx5b…`](https://explorer.solana.com/address/4Zj9Gx5bKE7pYnoGHujL2m6xGARwanxsVK858xdZRbVb?cluster=devnet), wallet [`F2ffWyDK…`](https://explorer.solana.com/address/F2ffWyDKjJhYqeCuNbtybcF1iMBNQyRYvWtnw1fneGPM?cluster=devnet). All 11 transactions were read from devnet RPC at 22:27 UTC on 14 Dec 2026, and none carries an error.
* **The step that was tried again.** After `settle` the agent sent `withdraw_listing` as transaction `2RSfdz6oitJxbTJy8TVYRXEz1yXNRSbCkcdRWz64JQovFQhTQK5xA9Jo615XudWMgMD1FmXcGqQNXAdbwcLmdNgw`. It never landed: at 22:27 UTC neither `rpc.magicblock.app/devnet` nor `api.devnet.solana.com` knew that signature. The agent waited 45 seconds for it, logged a row stamped 19:30:13 UTC whose cause reads "transaction 2RSfdz6o…LmdNgw was not confirmed in 45 s; tried again in 15 seconds", and sent the step again. The second transaction landed at 19:31:15 UTC, and the vault was paid its 0.050345 devUSDC once. The mandate page titles the row "A step failed and will be tried again", and the video shows it in two scenes.
* **What it shows.** The fixed build has now worked two mandates. On both it opened the auction at its first attempt, wrote its sentences in whole tokens and wrote one `done` row. This mandate's log has 9 rows: the third mandate's eight kinds and one `failed` row between `settle` and `withdraw`. The page built `create_mandate` and `close_mandate`, the wallet signed them in the browser, and the recording's log has both requests answered 200 with those signatures.
* **The result.** The hosted house agent won all 5 devSAMO at 0.010069 devUSDC each, 50 bps above the agent's estimate of 0.010018 for selling at once. The wallet closed with 0.050345 devUSDC.
* **Kept.** [`fourth-mandate-decisions.json`](docs/evidence/fourth-mandate-decisions.json) and [`fourth-mandate-report.json`](docs/evidence/fourth-mandate-report.json) in `docs/evidence/` are this mandate's `/decisions` and `/report` answers of 22:24 UTC on 14 Dec 2026, with the failed row's cause and the estimate. The live pages drop both 24 hours after the rows ("Deployed state", "What the pages keep").

## Screenshots

From the live site, https://broker.ansht.in, on 14 Dec 2026. Headless Chrome, 1280 px wide, the whole page, no wallet connected, each page captured after its live data had arrived. The agents were on build `ad176fe` throughout.

Two captures are from 23:18 UTC, on the site version deployed at 23:09:58 UTC: the overview below, and the planner, which is shown under ["How CoinGecko API is used"](#how-coingecko-api-is-used). They replace the pictures of 18:30 UTC, taken on the version before it. Neither page logged a console error or warning, no request failed and none was answered 400 or above.

The other two, the mandate and its report, were retaken at 20:30 UTC on the site version deployed at 18:13 UTC, in headless Chrome at 1280 px with no wallet connected. Neither page logged a console error. The deployment of 23:09:58 UTC changed neither page: between commits `1d0a1b8` and `ea650dc` the web app's source differs in one line, the overview's link. The mandate is the journey's, closed at 15:19:54 UTC. The live pages drop a row's inputs and figures and the report's estimate 24 hours after the row, and say so. These two pictures and the route answers saved at 22:24 UTC on 14 Dec 2026, [`journey-decisions.json`](docs/evidence/journey-decisions.json) and [`journey-report.json`](docs/evidence/journey-report.json), hold the figures as they were.

| | |
| --- | --- |
| ![The live overview: a third link in the hero that names CoinGecko, both hosted agents marked Live, the two devnet markets, no open auction, the seller agent's latest ten transactions and the planner's panel with a CoinGecko reading for JUP](docs/screenshots/overview.png) | **Overview.** Captured at 23:18:06 UTC. The hero's third link, "Plan on CoinGecko mainnet data", on a line of its own under the first two. Both hosted agents with their last tick and balances, 4 of 20 listings used and 5 of 8 starter kits left that day, the devnet markets as the seller agent measured them, no open auction, and the seller agent's latest ten transactions (six for the fourth mandate, four for the third). Last comes the planner's panel, "Plan a sale on mainnet data": a CoinGecko reading for JUP made at 23:17:17 UTC, $78,395.24 on the pools' dollar side, net buying of $450.82 in five minutes, and an estimate of $185.93 for selling 1,000 JUP at once. Those are mainnet figures. Every other amount on the page is in devnet test tokens. |
| ![The journey's closed mandate: 3.201988162 of 5 devSAMO sold, the auction result and twelve agent decisions labelled Rule text](docs/screenshots/mandate.png) | **Mandate.** Captured at 20:30:24 UTC. The journey's mandate after it closed: what sold at auction and in the slice, the auction result, and the agent's 12 decisions, each labelled "Rule text" with its transaction. Amounts are in whole tokens. The slice's sentence ends "received 0 devUSDC": that is the 0 the old build stored, as the page prints it. The line under it gives the chain's 0.002023 devUSDC. The failed step says "Cause not recorded." The mandate is closed, so the page offers neither Cancel nor Close and says why. |
| ![The journey's report page: the price comparison, the two fills marked log and chain, seventeen transactions read from Solana and twelve decisions](docs/screenshots/report.png) | **Report.** Captured at 20:30:31 UTC. The same mandate's report page: an average of 0.010224 devUSDC per devSAMO against an immediate sale estimate of 0.010018, a difference of +2.05%. Under it are the two fills the agent logged, the auction's marked "log" and the slice's marked "chain". They add up to the mandate account's 0.03274 devUSDC. Then come all 17 transactions read from Solana with their signers, and the 12 decisions. |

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

The report compares the average price of everything sold with the estimated price per token for selling the listed block at once. A relisted block can be smaller than the original order, so the report names both quantities and warns when they differ. The percentage excludes the unsold balance. The estimate treats the pool as constant-product at its virtual reserves. Inside the current tick's liquidity that is within atoms of what the Whirlpool program pays (two atoms in the LiteSVM proof). The comparison rests on the mandate account's totals and on the estimate made at listing, never on the logged fills. Until about 16:35 UTC on 14 Dec 2026 the live site hid it for the one mandate that had sold a slice, because the old build had logged that slice's proceeds as 0. That is fixed (see "Deployed state", "The first slice's defect"), and the report pages of all three mandates showed it at 16:38 and 17:00 UTC.

## What is verified

"Verified" means the command ran and passed on the date given. Rows without a date ran on 14 Dec 2026.

### On the deployed instance, 14 Dec 2026

| Claim | How it was checked |
| --- | --- |
| The program on devnet is the one this tree builds | Its ProgramData account, read from devnet at 15:36 UTC: 104,365 bytes (the program plus 45), 269,069,475 lamports, deployed in slot 533,014,337, upgrade authority `A5sV4Pkk…`. The 104,320 program bytes hash to the SHA-256 in "Deployed state". `program.yml` run 49318140757 at `1d6a99e` built the same bytes (`cmp`, about 15:40 UTC) |
| A whole sale through the hosted services | `scripts/real-journey.mjs --send`, once, 15:09 to 15:21 UTC: 61 checks, none failed. The hosted seller agent listed, opened, cleared, settled, refunded, withdrew, closed the book and sold one slice. The hosted house agent bid, revealed and took its refund. "The journey" has every transaction |
| `slice_swap` through Orca's Whirlpool program on devnet | The journey's one slice: signed by the hosted agent, the swap ran inside the Whirlpool program, the vault fell by exactly the slice (201,988,162 atoms), the proceeds were above the floor, and the slice was 10% of the net buying the agent had measured |
| The setup script's `--send` path | `scripts/devnet-setup.mjs --send` in four invocations, 14:40 to 14:47 UTC: `init_config`, `init_ref`, two purchases in Orca's pools and five fundings. `docs/cost.md` lists the nine transactions |
| The first slice's defect is repaired in the live report | `GET /v1/mandates/yuRCCm3Z…/report` at 16:35 UTC: the slice fill is 2,023 atoms of devUSDC with `source: "chain"`, the two fills add up to the mandate account's 32,740 atoms, `achieved_px` is 10224, `dump_px` 10018 and `difference_bps` 205. The slice's transaction, read from devnet RPC at 16:37 UTC, moves the mandate's devUSDC vault from 30,717 to 32,740 atoms. The report page at 16:38 UTC showed the comparison and no "checking again" line. `/decisions` still returned the same 12 stored rows, the slice's with `usdc` 0 |
| A mandate made, sold at auction and closed from the site's pages, with a starter kit | Three times, by a script's wallet in headless Chrome: the recordings of 15:48 to 15:58 UTC, of 16:48 to 16:58 UTC and of 19:21 to 19:32 UTC ("The second mandate", "The third mandate", "The fourth mandate"). Read from devnet RPC at 16:37 and 16:59 UTC, and for the last recording at 22:27 UTC: each kit took 5,513,950 lamports, 5 devSAMO and 0.08 devUSDC from the faucet, and each `create_mandate` and `close_mandate` carries its browser wallet's signature. The faucet's status showed two kits sent at 17:00 UTC and three at 22:26 UTC. At 17:00 UTC the program owned nine accounts: its config, its `Payer` account, the reference board, three mandates and three listings |
| The fixed build opens an auction at its first attempt and writes one `done` row | The third mandate, read from `/v1/mandates/8oCwVuFS…/decisions` at 17:00 UTC, after its owner had closed it: 8 rows (`list`, `open`, `wait`, `clear`, `settle`, `withdraw`, `close_book`, `done`), no `failed` row. The fourth mandate, read from `/v1/mandates/CRCUMtWX…/decisions` at 22:33 UTC: 9 rows, those eight kinds and one `failed` row between `settle` and `withdraw`, for a transaction that was never confirmed ("The fourth mandate"). The second mandate, worked by the old build, has 10 rows, among them a `failed` row before `open` and two `done` rows |
| The site and the Worker from outside | On the version deployed at 23:09:58 UTC, the one live now: `node deploy/cloudflare/verify.mjs https://broker.ansht.in`, 9 of 9 at 23:12 UTC (the operator's record). `bash scripts/smoke-web.sh https://broker.ansht.in`, 6 of 6 at 23:12 UTC (the operator's record) and again at 23:19 UTC. The overview and the planner loaded in headless Chrome without a wallet at 23:18 UTC: no console error or warning, no failed request and no response of 400 or above. On the version deployed at 18:13 UTC, which served until 23:09 UTC: `verify.mjs`, 9 of 9 at 18:15 UTC (the operator's record). The smoke check, 6 of 6 at 18:34 UTC. All five pages loaded in headless Chrome without a wallet between 18:30 and 18:41 UTC, the mandate and report pages with the journey's mandate: no console error or warning, no failed request and no response of 400 or above. On the overview and the planner Cloudflare's analytics beacon posted to the site's own `/cdn-cgi/rum` and to no other host. On the version before it, live from about 16:35 to 18:13 UTC: the smoke check, 5 of 5 at 16:37 UTC, when it listed four pages. Its four pages loaded in headless Chrome without a wallet between 16:38 and 17:00 UTC, and so did the second and third mandates' pages at 17:00 UTC, with no console error and no response of 400 or above. On the first version: `verify.mjs`, 9 of 9 at about 15:05 UTC, and the smoke check, 5 of 5, again at 15:37 UTC |
| The planner plans from CoinGecko's live reading | `/plan` in headless Chrome without a wallet, twice. At 18:30:48 UTC the page printed a reading made at 18:30:18 UTC: JUP at $0.195749, virtual depth 413,036 JUP against $80,851.66, net selling of $939.24 in five minutes. From it the page planned a block of 8,000 JUP: an estimate of $1,531.63 for selling at once, a reserve of $0.191453 per JUP set by that estimate over a floor of $0.185961, a cap of 400 JUP, and "The rules would wait" for the first slice, because nobody bought on balance. The estimate, the floor and the cap were worked again by hand from the printed reading and agree. At 23:18:09 UTC, on the site version deployed at 23:09:58 UTC, the page printed a reading made at 23:17:17 UTC: JUP at $0.186938, virtual depth 419,363 JUP against $78,395.24, net buying of $450.82 in five minutes (the picture under "How CoinGecko API is used"). From it the page planned the same 8,000 JUP: an estimate of $1,463.11, a reserve of $0.182888 per JUP over a floor of $0.177591, a cap of 400 JUP, a first slice "Allowed on this reading" of 241.160844 JUP for about $44.92, sized by a tenth of net buying, and 34 slices that fit the deadline. The estimate, the floor, the cap, the slice's payout and the count of slices were worked again from the printed reading and agree. The slice's size agrees to 0.001 JUP, because the page prints the reading rounded. Neither load's header had a wallet control. At 18:29 UTC `GET /v1/market?symbol=JUP` answered `no-store` with the three JUP pools, the attribution field and no key |
| CI | At `ad176fe`, the commit the hosted agent binary is built from: `ci.yml` run 49334237907, all four jobs passed (`program`, `agent`, `typescript`, `broker-agent-release`). At `1d6a99e`: `ci.yml` run 49318114881, all four jobs passed, the last at 15:15 UTC, and `program.yml` run 49318140757 passed at 15:14 UTC |

### From this source tree

| Claim | How it was checked |
| --- | --- |
| `slice_swap` sells through Orca's Whirlpool program with the mandate account signing for its vaults | `programs/broker/tests/runtime_orca.rs`, 4 tests in LiteSVM. The built `broker.so` calls the Whirlpool program as dumped from devnet (1,917,440 bytes, deployed at slot 439,560,432) on the devSAMO/devUSDC pool, its vaults, tick arrays and mints as captured at slot 532,937,029 on 14 Dec 2026. A slice of 50 devSAMO left the vault to the atom and 0.500903 devUSDC arrived, what Whirlpool's own arithmetic gives for that state. A threshold the pool cannot meet is refused by Whirlpool, a swap under the minimum price by Broker, and a signer that is not the mandate's agent by Broker. The ledger is local. The swap program and the pool state are the captured bytes |
| The TypeScript Orca client builds the same instruction | `clients/broker/test/orca.test.ts`: the route and the data are compared byte for byte with what that proof recorded (`programs/broker/tests/fixtures/orca/slice.json`). Read-only on devnet, `ORCA_LIVE=1 pnpm exec vitest run clients/broker/test/orca.test.ts`: 12 passed. It simulates a wallet's swap of 0.01 SOL for devUSDC in Orca's SOL/devUSDC pool with `sigVerify: false` and compares the payout with the client's estimate. Nothing is signed or sent |
| Every instruction works and refuses what it should, on a single ledger | `REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests`: **117 passed** (43 auction, 19 mandate, 16 slice, 4 Orca, 17 rollup, 1 property, 2 fixture, 15 unit), built with cargo-build-sbf 4.5.0 |
| The money adds up over random histories | `runtime_property`, in that run: 8 seeded walks of 500 steps with commit-and-reveal bids, hostile callers and a dishonest swap venue. The tokens and the test quote token are accounted to the atom after every step |
| A deployable build refuses private custody | `bash scripts/check-custody.sh`: three builds for a non-placeholder address (default, `per`, and `per` with the local test opt-in), 19 tests each. Run at its default address and at an address from `BROKER_PROGRAM_ID` |
| The client, the Worker and the web view-model | `pnpm test`: **161 passed**, 1 skipped (the read-only devnet check above), at 22:33 UTC on 14 Dec 2026, on this tree's 14 test files. 88 of them, on 8 files, are the web view-model's (`pnpm exec vitest run web/features`). They cover the planner (the first slice sized by net buying or by the cap, the three reasons the rules wait, auction only, a block too slow for its deadline, a reading three minutes old or older) and what the report page says when the logged fills do not add up, when the report is a step behind, and when that has lasted 45 seconds. `pnpm typecheck` and `(cd web && pnpm typecheck)` both passed on that tree at 22:32 UTC. The client rebuilds one accepted instruction of every opcode from `fixtures/broker.json`. The Worker's 30 tests (`pnpm exec vitest run worker/`) cover the CoinGecko reading and its model fee, the `/rpc` method list, the refusal of a transaction that does not call Broker, the proxied routes and the heartbeat, with the outside world injected |
| The site builds as static files and attributes CoinGecko on every page | `next build --webpack` writes `web/out` with 5 pages (`/`, `/new`, `/plan`, `/m`, `/m/report`), built for the fixture's addresses at 22:33 UTC on 14 Dec 2026. `bash scripts/smoke-web.sh`: 6 of 6, both attribution links in each page's HTML and no page at an unknown path. `web/features/attribution.test.ts` fails if a component that shows CoinGecko data lacks them |
| The pages and the three owner transactions, in a browser | `node scripts/browser.mjs`: 45 scenes (15 at each of 320, 768 and 1280 px) in headless Chrome against canned replies, run at 22:33 UTC on 14 Dec 2026. Four of the 15 are the planner's: a slice allowed, a block too slow for its deadline, the rules waiting, and no reading. Three came with the fix of the report: a closed mandate's report whose fills do not add up, an open mandate's report a step behind the account, and the same report 50 seconds on. Then the starter kit, the wallet picker, a silent reconnect and a signed create, cancel and close. The script verifies each signature and decodes each instruction. The wallet is a Wallet Standard wallet the script injects with a key made for the run |
| No server secret in the client files | The grep in CI over `web/out`: no server secret's name and no CoinGecko host. `pnpm check:secrets`: no key material in the tree |
| The journey script's planning and readers | `clients/broker/test/journey.test.mjs` (in `pnpm test`): the command line, the plan's text, the amounts from the captured pool, and the checks it applies to a slice and to a trail. `node scripts/real-journey.mjs` prints the plan and reads nothing. Its `--send` path ran once on 14 Dec 2026 (the table above) |
| The setup script's read-only mode | `node scripts/devnet-setup.mjs --program GcB45… --reporter <address> --check` reads devnet and stops at the old instance's config, which names another test quote mint and the mock swap program. Its `--send` path ran on 14 Dec 2026 against the second instance (the table above) |
| The agent's unit tests | `cd agent && cargo test && cargo clippy --all-targets -- -D warnings`, the `agent` job in CI. **169 passed**: 167 in the library and 2 in the binary, at `ad176fe`, the commit the hosted binary is built from (run 49334237907 on 14 Dec 2026). Six tests under `agent/tests` are marked ignored: five need the network and one a local validator. The tests the fix added include: a transaction that is only `processed` has not landed; a slice is logged with what its own transaction paid the vault, replayed from the journey's recorded slice; a failed step's row names the program error; a finished mandate gets one `done` row. At `ab4ae4b`, the build that worked the first two mandates, the job printed 155 (run 49278522974, 11:46 UTC on 14 Dec 2026) |
| The reader the agent used for CoinGecko before the Orca venue | `cargo test --test live -- --ignored` in `agent/`: 2 passed on 12 Dec 2026 with read-only API requests. See "How CoinGecko API is used" |
| Buyer and house recovery on a local validator, 13 Dec 2026 | `bash scripts/validator-recovery.sh` (then a mode of another script): 23 of 23. The buyer recovered its original bid after a forced restart, the house kept its inventory cap through overlapping auctions, and the Rust verifier checked all four closed mandates |
| A whole mandate on a local validator, 11 Dec 2026 | `node scripts/devnet-e2e.mjs ... --send`: 26 transactions through the client, 11 of 11 checks. `node scripts/agents-e2e.mjs`: the agent binary and two buyer processes against made-up market data, 13 of 13 |
| The 13 Dec 2026 rehearsal on devnet | [Deployed](https://explorer.solana.com/tx/3YkpJYSfCG4zXbPDioqpsyPFujcrHZXW4nuFxdh3d6UP9ijhJNeY2z8hWNKmx2EHWZvv54XcoPzfgWekRFisnXRH?cluster=devnet) in commit-and-reveal mode; 17 of 17 checks of `scripts/devnet-e2e.mjs`, with a full loser refund, three route refusals and the [owner payout](https://explorer.solana.com/tx/2cUY57FTbuTB4amMjCepsCsavr3mDbZQCFZSZ55ojV2LXPGmGbXaAdQiQH57HLMSLQj3Fsksa1TyXb3md2otRAbU?cluster=devnet); the four temporary wallets [returned their test SOL](https://explorer.solana.com/tx/EnnHwjXCk7QBrGseiwhjwZaZVRbGKCg9ZMpX6D6k16iZdqoXib415R8i5Hspqh11YvvjN9aWtYJLsD4QJiLnHKc?cluster=devnet). It used generated keys, a test quote token the admin minted, a mock swap program and prices set by the script. It shows the program's instructions on a public cluster |

## Setup

Tools: Rust stable; the Agave toolchain (`ci.yml` installs the release pinned in `toolchain/runtime.env`, and `program.yml` installs Agave 4.4.1, whose cargo-build-sbf 4.5.0 writes the ELF devnet accepts; the counts above are from cargo-build-sbf 4.5.0); Node 24.10 or newer; pnpm 10; Google Chrome for the browser test. The agent builds SQLite in and uses rustls, so it needs neither libsqlite3 nor OpenSSL.

```sh
git clone https://github.com/Ansh-699/longtail-rollup-kit.git rollup-kit
git -C rollup-kit checkout 653b91a022e0a3da1eba3ff4c58be076f8f50b1f
git clone https://github.com/Ansh-699/longtail-broker.git broker
cd broker
```

Broker's path dependencies point at `../rollup-kit`, and this tree needs the kit as of 14 Dec 2026 (feed-kit with key files and simulated sends): the revision checked out above, which is the one CI pins.

In the block below, the commands after the installs come in four groups, each after a blank line: the program; the client, the Worker and the web view-model; the agent; and the site, against canned replies.

* The install in `../rollup-kit` builds rollup-kit-web's `dist/`. The install in `web` comes to about 1.1 GB of `node_modules`.
* The global npm install is MagicBlock's validator package. It carries the real delegation program the rollup tests load.
* `capture.py fetch` downloads Orca's Whirlpool program for the 4 Orca tests if it is absent, with read-only RPC and no key.
* `bash scripts/check-custody.sh` runs three builds in LiteSVM, with no wallet or cluster.
* The `ORCA_LIVE=1` test is read-only, on Solana devnet.

```sh
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"
export CARGO_INCREMENTAL=0

(cd ../rollup-kit && pnpm install --frozen-lockfile)
pnpm install --frozen-lockfile
(cd web && pnpm install --frozen-lockfile)
npm install --global @magicblock-labs/ephemeral-validator@2.0.3

pnpm build:program && pnpm build:mock-swap
python3 programs/broker/tests/fixtures/orca/capture.py fetch
REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests
bash scripts/check-custody.sh

pnpm test && pnpm typecheck
(cd web && pnpm typecheck)
ORCA_LIVE=1 pnpm exec vitest run clients/broker/test/orca.test.ts

(cd agent && cargo test && cargo clippy --all-targets -- -D warnings)

(cd web && NEXT_TELEMETRY_DISABLED=1 NEXT_PUBLIC_BROKER_PROGRAM_ID=7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw \
  NEXT_PUBLIC_USDC_MINT=CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8 NEXT_PUBLIC_AGENT_ADDRESS=8SFqwqnq4whPhs8icwHA2hQg3hUoN1qrCLK1SBx3WKwe \
  NEXT_PUBLIC_HOUSE_ADDRESS=6TcyBfPdBt1kjsvDZLzmBFnuMaLWiTaAt4RjUr9VA5YD NEXT_PUBLIC_PRIVY_APP_ID= pnpm build --webpack)
bash scripts/smoke-web.sh
node scripts/browser.mjs
pnpm check:secrets
```

Expected counts:

* `REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests`: 117.
* `pnpm test && pnpm typecheck`: 161, 1 skipped.
* `ORCA_LIVE=1 pnpm exec vitest run clients/broker/test/orca.test.ts`: 12.
* `bash scripts/smoke-web.sh`: 6 of 6.
* `node scripts/browser.mjs`: 45 scenes, then a signed create, cancel and close.

The four addresses in the site build are those of `clients/broker/fixtures/broker.json`, which `scripts/browser.mjs` answers for. Nobody holds their keys. Without `BROKER_PROGRAM_ID` the program is built for the placeholder `7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw`, which LiteSVM and a local validator load at any address. For a real address use `BROKER_PROGRAM_ID=<base58> pnpm build:program`.

To bring up an instance on devnet (the program built for its address, the setup script, the two services on a VM, the Worker and the journey script), follow `docs/runbook.md`, "Hosted devnet instance". It says what each step did on 14 Dec 2026. `docs/cost.md` has the rent, what that bring-up spent and the SOL each key needs.

### Environment

[`.env.example`](.env.example) names every variable the program build, the agents, the Worker, the web build, the scripts and the tests read, grouped by process, with no values. The definitions are kept where the code is: [`agent/API.md`](agent/API.md) for the two agent services (routes, defaults, which names are required), [`deploy/cloudflare/README.md`](deploy/cloudflare/README.md) and [`worker/CONTRACT.md`](worker/CONTRACT.md) for the Worker, [`web/README.md`](web/README.md) for the site's public build values, and [`deploy/vm/broker.env.example`](deploy/vm/broker.env.example) for the hosted units. On the hosted units a key is a file only its owner can read, and no key is in the env file.

## How CoinGecko API is used

One page of the site, the planner, works from CoinGecko data. That data is in no execution path.

**Where it decides.** [`/plan`](https://broker.ansht.in/plan), "Plan a sale on mainnet data". It is linked from the navigation ("Planner"), from the third link of the overview's hero and from the overview's panel of the same name. The visitor picks JUP or PRCL and enters a block size, a floor as a percentage under the current price, a slice cap and a deadline. From CoinGecko's live pool depth, fee and five-minute net buying the page works out four things:

* What selling the whole block at once would return, and at what average price.
* The reserve the agent's auction would open with: the higher of the floor and that price.
* The first slice. The page shows the cap, a tenth of net buying, the 50 bps impact limit and the floor, and marks the one that decides. When a slice passes, the chip reads "Allowed on this reading" and the sentence starts "Once the auction is over, the slice rules would allow a first slice of", because the agent sells no slice before its auction is over. Otherwise the chip reads "The rules would wait" and the sentence gives the reason.
* How many slices the whole block needs ("N slices of up to X") and whether that fits the deadline.

The page runs the rule code the mandate form runs (`web/features/plan.ts` calls `readForm`, `dumpNow`, `inspectSlice` and `slicePace`). Its first line is "Plan only. Mainnet data from CoinGecko. Nothing is signed or sent. The hosted agent executes on Solana devnet with test tokens." It has no wallet control. It shows the UTC time CoinGecko was read, asks again every 60 seconds and shows no plan from a reading 180 seconds old or older. The pool line starts "Virtual depth:" because the token side is what the pools' dollars buy at the price, not tokens counted in the pools. The dump estimate and the pace say which way they err. The first slice's figures are marked "modelled" and called an estimate. Every sale on the site runs on devnet with test tokens.

![The live planner at 1280 px: a CoinGecko reading for JUP on the left with its UTC time, the sale limits under it, and on the right the estimate for selling 8,000 JUP at once, the auction reserve, a first slice allowed on this reading and sized by a tenth of net buying, and the remainder in 34 slices that fit the deadline](docs/screenshots/plan.png)

**The planner on the live site**, captured at 23:18:09 UTC on 14 Dec 2026 in headless Chrome, 1280 px wide, the whole page, no wallet, on the site version deployed at 23:09:58 UTC. Every dollar figure in it is a mainnet figure from CoinGecko's reading of 23:17:17 UTC, and nothing in it was sold. The block of 8,000 JUP is the page's own starting size, about 2% of the pools' depth. At that minute a slice was allowed. The pools showed net buying of $450.82 over five minutes, so the first slice reads "Allowed on this reading": 241.160844 JUP, sized by a tenth of that net buying and under the cap of 400 JUP. The remainder reads "Fits the deadline": 34 slices, one every 60 seconds, which with the shortest auction of 5 minutes need at least 38 minutes, against a deadline 48 hours away. All of it is an estimate on that one reading. The picture this one replaced, from 18:30:48 UTC, showed another outcome: on net selling of $939.24 the first slice read "The rules would wait" and the remainder had no pace to show.

**On the overview.** The last panel, "Plan a sale on mainnet data", shows the CoinGecko reading for JUP or PRCL, an estimate for selling 50 to 5,000 tokens at once, and a button into the planner with that token and size. It is marked "Mainnet data from CoinGecko. Not used for execution."

**The call.** The Worker serves `GET /v1/market?symbol=JUP|PRCL` from one upstream request to CoinGecko's onchain (GeckoTerminal) API:

| Endpoint | Used for | How often |
| --- | --- | --- |
| `/onchain/networks/solana/pools/multi/{pools}?include_composition=true&include_volume_breakdown=true` | Both sides' liquidity, each pool's own price and fee, and its five-minute net buying, for three allowlisted JUP/USDC pools and one Orca PRCL/USDC pool. For each token the pools are seen as one constant-product pool at the pools' own price, weighted by the USDC on their other side | On demand. One answer is reused for up to 90 seconds per Cloudflare location. An observation 180 seconds old or older is refused with 503, and so is a token whose pools disagree by more than 5%. The planner adds no endpoint and no call. A location makes about one request every 90 seconds while visitors ask, which is about 960 requests a day per Cloudflare location while visitors keep asking, and none while nobody asks |

The model counts a dollar as one USDC and uses a 30 bps fee when a pool states none. The key is a Worker secret (`COINGECKO_API_KEY`) and is in no client file.

**What prices execution.** The devnet pool, not CoinGecko. The seller agent reads the token's Whirlpool account from Solana devnet (`agent/src/orca.rs`). The virtual reserves at the current price and the pool fee give the reference price, the estimate for selling at once, the auction's reserve and a slice's impact. A slice's quote is computed from the pool's ticks. The pool's own transactions of the last 300 seconds give the net buying. The site's devnet figures are that measurement (`/v1/markets`), and the report's price line is the agent's samples of it.

**Where CoinGecko code remains in the agent.** `agent/src/runner.rs` and `agent/src/depth.rs` keep the reader the agent used before the Orca venue: per token the pool list (`/onchain/networks/solana/tokens/{mint}/pools`) every five minutes, and composition (`pools/multi`) and trades (`pools/{pool}/trades`) every 30 seconds, through rollup-kit's `feed-kit` client with a call budget. It is selected only when the program runs in rollup mode and `BROKER_VENUE` is unset. Deployable builds refuse rollup mode, and the Worker no longer serves the `/v1/cg` proxy that reader calls. So no CoinGecko data reaches an agent decision in this build.

**What that reader's live tests found** (10 Dec 2026, `agent/tests/live.rs`): a token's pool list carries no composition and no fee, even with `include_composition=true`, so a measurement made from that list would have measured no real token. The reader takes composition from `pools/multi`, which has both sides and `pool_fee_percentage` (null where a venue states no fee: 0.30% is used). Summing the pools' token sides priced BONK at 0.60 of its market price with a 70% spread between pools. The token is now priced at the pools' own price, weighted by the dollars on their other side, with those dollars as the depth. On BONK's real pools the reference was then within 0.5% of the deepest pool's price. The Worker's mainnet reading, which the planner works from, uses the same model.

Attribution: "Data by CoinGecko API" (linked to https://www.coingecko.com/en/api) and "On-chain data provided by GeckoTerminal" (linked to https://www.geckoterminal.com) are in the footer of every page, beside the reading and under the plan on `/plan`, beside the overview's panel, and in the `attribution` field of `/v1/market`. `web/features/attribution.test.ts` fails if a component that shows CoinGecko data lacks them, and `scripts/smoke-web.sh` checks both links in every exported page.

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

`slice_swap` is a cross-program call. The mandate account signs for its two vaults, the configured swap program moves them, and Broker checks the vaults afterwards. On the hosted devnet instance that program is Orca's Whirlpool program `whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc`, and the pools are Orca's own devSAMO/devUSDC and devTMAC/devUSDC pools. The journey's slice ran there, in the devSAMO pool. The tokens are Orca's test tokens and the liquidity is not Broker's.

The owner signs three transactions in the browser through the Wallet Standard: create, cancel and close. The site reaches Solana only through its own origin. The Worker's `POST /rpc` passes a short list of read methods and forwards a transaction only when it calls the Broker program (`worker/CONTRACT.md`). Every signature the site shows is a link to `explorer.solana.com` with `?cluster=devnet`. The report's transaction table is read from the chain by the seller agent, not from its own log.

The program also has a rollup mode on MagicBlock with private bids. It is disabled in deployable builds and described under "The private rollup path".

## Local tests

Local tests use generated keys, test mints, synthetic prices and a mock swap venue (`programs/broker/tests/mock_swap`).

* `scripts/browser.mjs`: the site against canned replies (see "Setup").
* `scripts/validator-recovery.sh`: one disposable `solana-test-validator`. The Rust buyer is killed after its bid lands and started again before the reveal, the house buyer restarts through an overlapping auction, and the Rust verifier checks every closed mandate. About three minutes.
* `scripts/devnet-e2e.mjs`, `scripts/agents-e2e.mjs`, `scripts/local-e2e.mjs`: whole mandates on local validators, below.

The counts below are from 11 to 13 Dec 2026.

### Local end to end

Start validators only through the kit's launcher: one run at a time on a machine, and a second waits on its lock. A run takes 8.1 GB of disk plus 0.17 GB a minute of `LOCAL_ROLLUP_MINUTES`. Each run below wants a fresh id.

The first lines make throwaway ids and the upgrade authority that `init_config` requires (gitignored). Two runs follow, each after a blank line:

* Local mode (default build) on the launcher's Solana validator.
* The private path, in a test build with `BROKER_LOCAL_CUSTODY_TESTS=1`. It is for disposable tokens only. Keep this test binary separate from deployment builds.

```sh
for k in broker mock_swap authority; do solana-keygen new --no-bip39-passphrase --silent -o target/e2e/$k-keypair.json; done
ID=$(solana-keygen pubkey target/e2e/broker-keypair.json); SWAP=$(solana-keygen pubkey target/e2e/mock_swap-keypair.json)
AUTH=target/e2e/authority-keypair.json
cp target/deploy/mock_swap.so target/e2e/
(cd agent && cargo build)
export LOCAL_ROLLUP_DIR=<a directory outside the repository>

BROKER_PROGRAM_ID=$ID cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint --sbf-out-dir target/e2e
LOCAL_ROLLUP_MINUTES=12 ../rollup-kit/scripts/local-rollup.sh "$ID=target/e2e/broker.so@$AUTH" "$SWAP=target/e2e/mock_swap.so" -- sh -c "
  node scripts/devnet-e2e.mjs --program $ID --swap $SWAP --l1 localnet --keypair $AUTH --send"

BROKER_LOCAL_CUSTODY_TESTS=1 BROKER_PROGRAM_ID=$ID cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint,per --sbf-out-dir target/e2e
LOCAL_ROLLUP_PRIVATE=1 LOCAL_ROLLUP_CRANKER=1 LOCAL_ROLLUP_MINUTES=12 ../rollup-kit/scripts/local-rollup.sh "$ID=target/e2e/broker.so@$AUTH" "$SWAP=target/e2e/mock_swap.so" -- \
  node scripts/local-e2e.mjs --program $ID --swap $SWAP --authority $AUTH --send [--crank]
```

Local mode gave 11 of 11 with `devnet-e2e.mjs`. `agents-e2e.mjs` runs in local mode the same way, on another id: 13 of 13. The private path gave 63 of 63 with `local-e2e.mjs`, and 65 of 65 with `--crank`. Three more flags of `local-e2e.mjs` each want a fresh program id:

* `--squat`: a stranger funds the old fixed addresses first. 68 of 68.
* `--strand`: a stranger sends the custodian's eata back into the rollup. 48 of 49: the release form is refused.
* `--stranger-permission`: a stranger puts a permission on the escrow's eata. 45 of 45.

The agent drives the private path through `node scripts/agents-e2e.mjs --private --program $ID --swap $SWAP --l1 localnet --authority $AUTH --agent-bin <target dir>/debug/broker-agent --data-dir <empty directory>`, on another fresh id: 11 of 11.

The `.so` must be built with the id it is loaded at: the program checks its own id. Round 5's runs (11 Dec 2026) went through three launcher sessions, each loading several programs at their own ids (`"<id>=<so>@<authority>"` each).

## The private rollup path

The program has a second mode: on a MagicBlock private rollup the bids are a price and a quantity in a sealed account no other wallet can read, instead of hashes on a public ledger. **It is disabled.** Normal builds with a real program ID refuse private custody because the current ephemeral token program can leave balances frozen. The [runbook](docs/runbook.md#private-custody-restrictions) covers the separate local test build.

This section is the record of that work. Every rollup fact in it is from "the local rollup": MagicBlock's own software run on one machine through `rollup-kit/scripts/local-rollup.sh` (a Solana test validator carrying MagicBlock's delegation, permission, Hydra and ephemeral SPL token programs, the rollup validator `@magicblock-labs/ephemeral-validator` 2.0.3, its query filtering service and, when asked, Hydra's crank runner). Counts are from 11 and 12 Dec 2026 (round 5, after rollup-kit 6885d94) unless another date is given. In this section "mainnet" means the base Solana ledger as opposed to the rollup.

| Claim | How it was checked |
| --- | --- |
| The program builds for SBF, with and without the private-rollup feature | `pnpm build:program`, and the `per` build below (cargo-build-sbf 4.5.0, platform-tools v1.57) |
| **Addresses nobody can block** (round 5) | Every account Broker has the rollup create, and the custodians whose eatas a stranger could prepare, sat at addresses anyone could work out first; funding one on Solana (about 0.001 SOL) blocked it for good. Each block was shown first, in LiteSVM: the reference board `["ref"]`, the clearing crank `["crank", payer, listing]` and the book's permission refused with `AddressTaken` (ef7c158); a stranger's eatas at the custodians `["custody", listing]` of listings 0 and 1, delegated to a validator nobody runs, made `delegate_listing` refuse every listing of the mandate, against the ephemeral token and delegation programs MagicBlock ships (aed5004). Now the board is `["ref", nonce]` (the payer keeps it), the crank's seed ends with the auction's nonce, the bids and the reserve are in `Bids` at `["bids", book, nonce]`, made and sealed in one instruction (the delegated book's own permission cannot be protected, its address following from the book's), and the custodians are `["custody", listing or book, nonce]`. On the local rollup (`local-e2e.mjs --crank --squat`, **68 of 68**, at this round's code): a stranger funded the old board, permission and crank addresses and prepared delegated eatas at the old custodians, and funded the board's and the sealed bids' addresses at the nonce the client tried first; both of those were refused with `AddressTaken` (0x6B0A) and `withFreshNonce` took the next, and everything else passed |
| **No eata holds the block on Solana undelegated** (round 5) | `list_block` deposited the block into an eata that `delegate_listing` delegated a transaction later, and anyone may delegate an undelegated eata, balance and all, to a validator nobody runs. The two in one transaction would be 1,473 bytes against Solana's 1,232 (`clients/broker/test/size.test.ts`, as the agent sends them), so `delegate_listing` now makes the deposit itself, in the instruction that delegates the eatas: 1,204 bytes; 169,076 compute units against the real programs in LiteSVM, 160,027 on the local rollup. The ignored `a_stranger_cannot_lock_a_private_listing` now passes: a stranger's delegated empty eata makes `delegate_listing` refuse, the block is still in the vault, and the owner closes the mandate with every token |
| **Retries Broker no longer refuses** (round 5) | Round 4's review suspected both; the local rollup showed them: settle's three undelegations (the listing, two eatas) and close_book's two land in separate Solana transactions, the rollup refuses to undelegate an eata already home (`ReadonlyDataModified`), and a second `close_book` in the rollup is refused (0x6b01, `released` set). So settle's retry, which sent the eatas again, could never re-commit a listing whose eatas had landed, and `close_book` had no retry. Now settle's retry schedules only the listing's commit and `close_book` has a retry form, a minute after the last (LiteSVM tests of each). The release forms added for an eata whose undelegation did not land were **refused** on the local rollup (`--strand`, below) |
| `init_config` only by the upgrade authority; rollup mode only for the `per` build | `only_the_upgrade_authority_inits` (wrong ProgramData, none, another signer, the authority not signing, upgrades disabled). `a_deployable_build_needs_the_private_build_for_a_rollup`, run once against a default build for a real id (`BROKER_PROGRAM_ID=<id>`, `SBF_OUT_DIR` at it): refused with `NeedsPrivateBuild`, nothing written |
| Rollup mode is well formed, against the **real** delegation program | 3 of the 17 `runtime_rollup` tests delegate the payer, a listing and a book with the real binary (from MagicBlock's validator package; `REQUIRE_REAL_DLP=1` fails rather than skips without it). Commits and the follow-up action go to rollup-kit's mock Magic program and are byte-compared with the official crate |
| **The private path runs on the local rollup**, end to end | `LOCAL_ROLLUP_PRIVATE=1 ../rollup-kit/scripts/local-rollup.sh ... -- node scripts/local-e2e.mjs ... --send`: **63 of 63** checks; with Hydra's crank runner (`LOCAL_ROLLUP_CRANKER=1`, `--crank`) **65 of 65**, the crank clearing 1.30 to 2.05 s after the deadline in seven runs (scheduled for 1 s after), without a failure or a parked crank; `--crank --squat` **68 of 68** (above); `--stranger-permission` **45 of 45**; `--crank --strand` **48 of 49**, the one failure being the release form (below). Each twice at this round's code (11 and 12 Dec 2026), except `--squat` and `--strand`, run apart once each after a run with both crashed at the release form. Fresh wallets to final balances, every rollup transaction through the query filtering service with the sender's login token: bidders' test quote tokens into the rollup through MagicBlock's ephemeral token program, a bid refused before the seal, a sealed book that no other wallet, not even the agent that opened it, can read, nor a bid from its transaction, every bid locking the same 640 of the test quote token (an outsider reads the escrow at 2 x 640), the winner taking its token account and its test quote tokens out of the rollup after bidding and settlement going through anyway (with round 3's settle the same case failed: `Account is immutable`), clearing, refunds, the listing and its token accounts back on mainnet, `withdraw_listing` paying the winner there and its replay, the custodians' three eatas closed and their rent back, the book's two-step close, a slice, the bidders closing their own eatas, every balance to the atom. A lamport ledger shows where `delegate_listing`'s spend goes. Round 3's first runs stopped at the eata delegation, at settlement and at the book's close, and probes found more mismatches; each fix is its own commit (see "What the local rollup settled"). Numbers in `docs/cost.md` |
| The private path's account checks | `runtime_sealed.rs` against the `per` build: **24 passed**. Listing in ephemeral custody (the associated token program really runs), delegation of the listing, the book and three eatas (once against the real delegation program), the seal before the reserve, the Hydra crank or none, a bid refused on an unsealed book, settlement, refunds, the withdrawal from the eatas and their closing, the winner paid on mainnet or later when its accounts open (also after a stranger reopened and delegated a closed eata), a private listing refusing commit and reveal, a stranger's deposit into the escrow coming home, the book's two-step close, a relist, and the refusal of any token account, eata, mint or custodian that is not the listing's or the book's own wherever the mandate or a custodian signs for it (one test sends `withdraw_listing`, `settle` and `close_book` with every account in turn replaced by 32 others). The permission program, Hydra and the ephemeral token program are **recorders** here: every call is compared with the encoding the deployed programs took on the local rollup |
| The local suites hold for the `per` build | `SBF_OUT_DIR=$PWD/target/deploy-per REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests,per`: **126 passed** on 15 Dec 2026 (24 sealed, 4 against MagicBlock's programs, 43 auction, 19 mandate, 16 slice, 4 Orca, 1 property, 15 unit); nothing ignored. On 11 Dec 2026 it was 122, before the 4 Orca tests were added on 14 Dec |
| The private path against the ephemeral token program MagicBlock ships | `runtime_espl.rs`: its binary from the validator package (`bin/local-dumps`), run in LiteSVM with the real delegation program on its mainnet side, not a recorder. A stranger may open another owner's eata and delegate it, balance and all, to any validator; a deposit into another token account than the vault's is refused |
| The program's rules are tested, not just present | `python3 scripts/mutate.py`: **65 of 65** one-rule mutations of the default build (drop a check, widen a comparison, round the other way), each built for SBF and run against the suites, make a test fail. `python3 scripts/mutate.py --per`: **34 of 34** mutations of the private path (the fixed lock, the winner paid on mainnet, the eatas closed among them), re-run in full after the round 4 review's fixes; the default build's 65 were run after round 4's changes. The one check they cannot reach is the refusal of rollup mode by a deployable build without `per`: the suites run the placeholder build, so that one is shown by the run in the row on `init_config` |
| **The agent drives a private listing** on the local rollup | `LOCAL_ROLLUP_PRIVATE=1 LOCAL_ROLLUP_CRANKER=1 ../rollup-kit/scripts/local-rollup.sh ... -- node scripts/agents-e2e.mjs --private ...`: the agent binary as seller and two buyer processes, unattended against made-up market data, every key logged in to the door itself: **11 of 11** (listed in ephemeral custody with a lock of the block at the market price, delegated, opened with the crank, the crank cleared it and the agent never sent `clear`, settled, withdrawn with the winner paid on mainnet, the book closed in two calls, the log in that order, the report: 990,000 against a dump estimate of 987,128) |

The mutation runs above predate the custody guard of 12 Dec 2026 (the program's last source change). `scripts/mutate.py` now defines 68 mutants of the default build and 52 of the private path. On 15 Dec 2026 a run on a clean copy of this tree killed all 68 (3 min 58 s) and, with `--per`, all 52 (8 min 57 s).

How the private path differs from the steps in "How it works": the listing and its book are delegated, and the block's, the proceeds' and the escrow's token accounts go with them through MagicBlock's ephemeral token program, the block deposited in the very instruction that delegates them (`delegate_listing`). Those accounts belong to two custodian PDAs of the program that are never delegated. `open_auction` makes the sealed bids in an ephemeral account at a fresh nonce and seals it in the same instruction. Every bid locks the same amount, the listing's `bid_lock`, because token balances in the rollup are readable. `settle` commits the listing back, and `withdraw_listing` pays the winner on the base ledger. `docs/architecture.md` has the accounts, what the private rollup hides and what it does not.

MagicBlock pieces used: delegation of the payer, the listing and its book; ephemeral accounts for the reference board and the sealed bids, each at a nonce nobody can know before it exists; commit-and-undelegate with a post-commit action (rollup-kit's, byte-checked against the official crate); the top-up of a delegated fee payer; and with the cargo feature `per` (through `ephemeral-rollups-pinocchio` 0.18.2) a permission with no members that seals the bids, a Hydra crank that clears at the deadline, and the ephemeral SPL token program for the listing's tokens.

The private-rollup build and its suites:

```sh
cargo build-sbf --manifest-path programs/broker/Cargo.toml --features bpf-entrypoint,per --sbf-out-dir target/deploy-per
cp target/deploy/mock_swap.so target/deploy-per/
SBF_OUT_DIR=$PWD/target/deploy-per REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests,per
python3 scripts/mutate.py
python3 scripts/mutate.py --per
```

Results on 15 Dec 2026:

* `SBF_OUT_DIR=$PWD/target/deploy-per REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests,per`: 126.
* `python3 scripts/mutate.py`: the default build, 68 of 68 killed in a clean copy (3 min 58 s).
* `python3 scripts/mutate.py --per`: the private path, 52 of 52 killed in a clean copy (8 min 57 s).

### What the local rollup settled

The private path had never run outside LiteSVM, where MagicBlock's programs are recorders. On the local rollup it stopped three times before it passed (10 Dec), and probes of the ephemeral token program with plain wallets (scratch scripts, not kept) showed the rest; round 4 (11 Dec) added rows (c) to (i) and its review (j); round 5 (11 Dec) the rest. Each fix is a commit that says what the rollup showed.

| Question | What the rollup showed | What changed |
| --- | --- | --- |
| Does the listing's eata delegation go through? | No: the ephemeral token program pays the delegation record's rent from its payer, and the official builder (`ephemeral-rollups-pinocchio` 0.18.2, also 0.20.1) passes the payer read-only: "writable privilege escalated" | Broker makes that call itself with the payer writable |
| (a) Who must sign `UndelegateEphemeralAta`? | The eata's owner and nobody else: the program derives the eata from its signer (`require_eq_keys!(&derived_pda, ...) failed, undelegate_ephemeral_ata.rs:55`, InvalidSeeds). And the owner must not be an account the rollup holds as delegated: with the listing as owner, the undelegation failed in the Magic program ("An account required by the instruction is missing"), which takes a delegated payer's commit for a paid one and wants a fee vault the token program does not pass. A wallet, or an owner with no account at all, is sponsored | The block and the proceeds belong to the custodian PDA `["custody", listing]`, the escrow to `["custody", book]`: never created, never delegated, signing through the program. Checked on every run: an undelegation signed by another wallet is refused |
| (b) May `settle` undelegate two eatas and commit the listing in one transaction? | Yes: one transaction of 152,006 compute units, the listing back on mainnet 358 to 766 ms later and both eatas with it | nothing to split |
| (c) Where does a delegated eata's balance show, and does the undelegation write it back? | In the rollup at the owner's associated token account, as an ordinary token account that SPL transfers move (the eata itself keeps its old balance there), if that account exists on mainnet when the rollup first loads it: an eata delegated without one stayed invisible, and a transfer to it failed. Undelegating writes the balance into the eata on mainnet, 80 bytes (owner, mint, amount, then its bump), not the crate's 72; `WithdrawSplTokens` then pays it out, with the owner first, not sixth as the official builder has it | Bidders open their associated accounts before their eatas go in; `withdraw_listing` makes the withdrawal itself in the deployed order and reads an 80-byte eata |
| (d) Which vault token account does the ephemeral token program use? | The vault PDA's associated token account, recorded in the 65-byte vault (mint, token account, bump); initialising a vault with any other account fails ("Associated address does not match seed derivation") | none: the client already used it; now checked |
| (e) What can another wallet read through the door? | Not the book (reserve and bids: answered as if it did not exist, also to the agent that opened it) and not a bid's instruction data. Token balances, yes | the app already says so |
| Anything else? | `close_book`'s call in the rollup was refused after it ran, because it sent the mandate's USDC vault, a mainnet account the rollup does not hold, writable ("Immutable account ... has been modified") | it goes read-only in that call |
| (f) Can an eata carry a permission that hides its balance? | (A round 4 probe whose log a disk cleanup removed; commit 291f0e5 records what it saw.) Yes, but Broker cannot use one: `CreateEphemeralAtaPermission` plus `DelegateEphemeralAtaPermission` made the door answer the account as absent (getTokenAccountBalance 0) to everyone but its owner, and plain token transfers still went through, but the door then answered HTTP 403 to any transaction that touched the account through another program: a bid from a permissioned quote token account, a refund into it, and every bid, settlement and refund once the escrow had one | every bid locks the same amount instead (below) |
| (g) Does a winner that leaves the rollup block settlement? | It did: with carol's token account and test quote tokens undelegated after she bid, `settle` paying her in the rollup failed for everyone (`{"InstructionError":[0,"Immutable"]}`, "Program Tokenkeg... failed: Account is immutable") | `settle` pays nobody in the rollup; `withdraw_listing` pays the winner on mainnet. The same scenario now passes |
| (h) Can the listing's eatas be closed? | Yes, with `CloseEphemeralAta` (10) in the order the deployed program checks: the owner signing, the eata, a recipient, for an empty eata; the official builder's order (owner read-only, a payer signing) is refused (`require!(owner_info.is_signer()) failed, close_ephemeral_ata.rs:26`), a non-empty eata too (`ephemeral_ata.amount == 0`, line 39), and another signer (`IncorrectAuthority`). The recipient got the eata's 1,447,680 lamports | the custodians close their eatas in `withdraw_listing` and `close_book`; bidders close theirs |
| (i) Where did 15,000,000 lamports of `delegate_listing`'s spend go? | To the delegation program's fees: each undelegation keeps 3,000,000 lamports of the delegation record's and metadata's rent (300,000 to its fees vault, 2,700,000 to the validator's) and returns the rest to whoever paid it: 1,286,400 of the 16,286,400 for the listing's five | nothing to recover: it is the price of five delegations (`docs/cost.md`) |
| (j) Can an outsider give the escrow's eata a permission mid-auction? (review, 11 Dec) | Yes: `CreateEphemeralAtaPermission` with flag 0 and `DelegateEphemeralAtaPermission`, sent by a wallet with no role, on the delegated escrow's eata with two bids in. The door then answered the escrow as absent and HTTP 403 to a refund and to `settle`; the rollup's own port took both | none possible in Broker |
| (k) Does an address funded on Solana before the rollup creates there still block it? (round 5) | Yes before: the kit's spike showed the Magic, Hydra and permission programs refusing a funded address, and Broker's board, crank and the book's permission sat at addresses anyone could work out. At this round's code (`--squat`): a stranger funded the old board, crank and permission addresses and the board's and the sealed bids' addresses at the nonce the client tried first; those two were refused with `AddressTaken` (0x6B0A) before anything was created and the next nonce made them; the old addresses changed nothing | nonces everywhere the rollup creates (see the table above) |
| (l) Does an account made and sealed in one instruction stay unreadable? (round 5) | Yes: `Bids`, made by `create_ephemeral` and sealed by the same `open_auction`, was answered as missing through the door to an outsider, to the agent that opened the auction and to a caller with no token; the book, unsealed now, read back with no reserve and no bid; the bids went into `Bids`, the book counting them | the book's bids and reserve moved there |
| (m) Do `settle`'s undelegations land in one Solana transaction? (round 5) | No: the listing's and its two eatas' each in their own transaction, all three in one slot (`close_book`'s two likewise) | no action could withdraw the eatas as they land |
| (n) Does the rollup undelegate again an eata already home? (round 5) | No: "instruction modified data of a read-only account" (`ReadonlyDataModified`, the Magic program), so settle's retry, which sent the eatas again with the listing's commit, could never re-commit a listing whose eatas had landed | the retry sends only the listing's commit |
| (o) Can `close_book`'s call in the rollup be sent again? (round 5) | No: a second one, sent as soon as the first was confirmed there, was refused (0x6b01), the book marked released | the retry form, a minute after the last |
| (p) What do the deposit and the delegations cost in one instruction? (round 5) | `delegate_listing` with the deposit: 1,166 bytes as the script sent it and 160,027 compute units on the local rollup (the agent adds a compute-limit instruction: 1,204 bytes) | `list_block` no longer deposits |
| (q) Can an eata that went home be sent home again after a stranger delegates it back? (round 5) | No: the custodian's proceeds eata, home with the winner's lock, delegated back to the rollup's own validator by a stranger: the rollup kept its associated token account as `settle`'s undelegation left it (owned by the delegation program) and refused `settle`'s release form for 21 s, "required to be writable and delegated in order to be undelegated"; `withdraw_listing` waits for that eata (0x6b01), so the mandate stays live (`--crank --strand`, 48 of 49) | none in Broker |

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
* With a real program ID, an ordinary build refuses a validator with `NeedsPrivateBuild`. A `per` build returns `PrivateCustodyDisabled` unless explicitly compiled for a local custody test. This prevents new exposure.
* Vaults are PDAs `["vault", mandate, mint]`, not associated token accounts.
* One preconfigured agent wallet serves every mandate. A Privy authorization key can sign requests for it.
* The agent is `agent/` with its own lockfile, as Equinox keeps its services.
* On devnet the market is not read from CoinGecko. The agent reads Orca's Whirlpool accounts on chain and slices through the Whirlpool program (14 Dec 2026).
* The browser simulation is gone. The site talks only to its own origin, and a panel says which service is silent when one is (14 Dec 2026).
* The site has a planner page, `/plan`: the selling rules applied to CoinGecko's live mainnet pool data for JUP and PRCL, as a plan only (14 Dec 2026).
* The agent's model code stays in the binary and is not configured. Without a model the owner fills in the form and the rules write every sentence.

## Built from 1 Dec 2026

The first commit is from 9 December 2026. From that day we built the Pinocchio mandate, the sealed auction, the Rust seller and buyers, the recovery log, the quote checks and the web app. On 13 December we ran the rehearsal on devnet. On 14 December we added the Orca Whirlpool venue with its LiteSVM proof, the hosted agents' caps, key files and faucet, the Worker's RPC and API proxy, and the site without the simulation. The same day we deployed the second program instance to devnet (14:38 UTC), started the two hosted agents (about 14:55 UTC), put the devnet site on https://broker.ansht.in (about 15:00 UTC) and ran one real sale through them (15:09 to 15:21 UTC). That sale's one slice was logged with proceeds of 0. We found the cause, fixed it in the agent and in the site, and deployed both the same day (16:30 and about 16:35 UTC). The planner page, which applies the selling rules to CoinGecko's live mainnet pool data, went out at 18:13 UTC (the operator's record) and answered from outside at 18:28 UTC.

## Layout

```
programs/broker/src/      lib, state, error, config, mandate, listing, auction, slice, reference, token, sealed (per)
programs/broker/tests/    common, runtime_{mandate,auction,slice,orca,property,rollup,sealed,espl}, abi_fixtures, fixtures/orca/, mock_swap/
clients/broker/           src/{constants,pda,accounts,instructions,orca,private,errors,math}.ts  fixtures/{broker,private}.json  test/
agent/                    src/ (rules, seller, runner, orca, bidder, faucet, caps, backoff, trail, api, house_api, log, report, ...)  tests/  API.md
worker/                   src/{index,rpc,coingecko,watch}.ts  test/worker.test.ts  CONTRACT.md
web/                      app/ (pages: /, /new, /plan, /m, /m/report), features/ (chain, model, plan, execution, wallets, hooks, tests)  README.md
deploy/cloudflare/        worker.mjs, wrangler.json, prepare.mjs, verify.mjs  README.md
deploy/vm/                the two systemd units, broker.env.example, Caddyfile.broker, install.sh
scripts/                  devnet-setup, real-journey, lib (devnet); browser.mjs, smoke-web.sh (site); validator-recovery.sh,
                          devnet-e2e, agents-e2e, local-e2e (local validators); init, check-custody.sh, mutate.py, secret-scan.sh
docs/                     architecture.md, runbook.md, cost.md, screenshots/, evidence/ (saved route answers)
```

## Private CI

GitHub Actions checks out [rollup-kit](https://github.com/Ansh-699/longtail-rollup-kit) as a sibling directory at `653b91a022e0a3da1eba3ff4c58be076f8f50b1f`. The repository secret `ROLLUP_KIT_SSH_KEY` holds a dedicated read-only key. To reproduce locally, clone the kit beside this project, check out the pinned revision and run `pnpm install --frozen-lockfile` in the kit first. `ci.yml` runs the program, agent and TypeScript jobs and builds the agent binary the VM runs. `program.yml` builds the program for one address on request.
