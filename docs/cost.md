# Broker: what it costs to run

Two parts. The first is the devnet instance: rent as Solana devnet answers it, and what each key needs, computed from that rent and from the agents' caps. No transaction of the new instance has been sent, so nothing in that part is measured from one. The second part is the private path, measured on a local rollup on 10 to 12 Dec 2026. It is local only and the private path is disabled.

## Devnet rent

`getMinimumBalanceForRentExemption` on Solana devnet, asked on 14 Dec 2026 through `https://rpc.magicblock.app/devnet`: 2,575 lamports per byte over the account's size plus 128. Eight sizes from 0 to 1,688 bytes all gave that rate.

| Account | Bytes | Rent (lamports) | Paid by | Comes back |
| --- | --- | --- | --- | --- |
| Config | 256 | 988,800 | admin | no |
| Payer | 32 | 412,000 | admin | no |
| RefBoard | 1,424 | 3,996,400 | reporter (the setup script lends it the amount) | no |
| Mandate | 256 | 988,800 | owner | no: it stays as the record |
| Two vaults (token accounts) | 165 | 754,475 each | owner | at `close_mandate`, to the owner |
| Listing | 240 | 947,600 | agent | no: it is the record of the sale |
| Book | 1,688 | 4,676,200 | agent | at `close_book`, to the agent |
| Block, proceeds, escrow (token accounts) | 165 | 754,475 each | agent | at `withdraw_listing` and `close_book`, to the agent |
| A wallet's token account | 165 | 754,475 | the agent for a winner's two when they are missing; the faucet for a kit's two | no: it belongs to the wallet |
| ProgramData | the program plus 45 | (bytes + 128) x 2,575 | the deployer | when the program is closed |

The first instance's ProgramData (`GcB45C6maKEgi6WbBuCnv5cPJKMdCfebGwun1Yqmcdx`) holds 269,069,475 lamports for 104,365 bytes, read on 14 Dec 2026. A build of this tree with cargo-build-sbf 4.5.0 is 110,496 bytes, which would need 284,972,675 lamports. The second instance is built in CI with the pinned toolchain, so its size may differ.

A transaction costs 5,000 lamports per signature. The agent sets no priority fee.

## One sale on devnet, computed

| Who | Lamports | What |
| --- | --- | --- |
| Owner, at `create_mandate` | 2,497,750 | the mandate (988,800, kept) and two vaults (1,508,950, back at close) |
| Agent, per listing while it is out | 7,887,225 | the listing, the book and three token accounts. 6,939,625 comes back when the book is closed; 947,600 stays as the record |
| Agent, when a sale settles | up to 1,508,950 | the winner's two token accounts, only when they are missing |
| Faucet, per starter kit | 5,513,950 | 4,000,000 to the wallet, its two token accounts, one signature. Plus 5 devSAMO and 0.08 devUSDC |

Bounds from the caps in `deploy/vm/broker.env.example`: at most 20 listings a day keep 18,952,000 lamports (0.019 SOL) of listing rent, and at most 6 listings out at once hold 47,323,350 lamports (0.047 SOL) of the agent's SOL. At most 8 kits a day cost the faucet 44,111,600 lamports (0.044 SOL), 40 devSAMO and 0.64 devUSDC. The house pays fees and locks devUSDC, which comes back unless it wins. The seller keeps 0.05 SOL in reserve for winding down (`BROKER_MIN_SOL_LAMPORTS`).

## Funding the devnet instance

The plan of `docs/runbook.md`, "Setup on devnet". Nothing in it has been sent. Purchases are the pools' estimates on 14 Dec 2026.

| Step | SOL | Tokens |
| --- | --- | --- |
| Deploy the program | about 0.27 to 0.29 (ProgramData rent, above) plus upload fees | |
| `init_config` and `init_ref` | 0.0054 (Config, Payer, RefBoard) | |
| Buy devUSDC in Orca's SOL/devUSDC pool | 0.55 | about 12.32 devUSDC |
| Buy devSAMO in the devSAMO/devUSDC pool | | 4 devUSDC buys about 398 devSAMO |
| Seller agent | 0.25 | |
| Reporter | 0.03 | |
| House | 0.10 | 4 devUSDC |
| Faucet | 0.20 | 3 devUSDC, 150 devSAMO |
| Journey funder | 0.10 | 0.2 devUSDC, 8 devSAMO |
| **Total** | **about 1.5** | about 1.12 devUSDC and 240 devSAMO stay with the admin |

The house holds devUSDC and no token: in this build it only bids, and what its wallet holds counts against `HOUSE_INVENTORY_CAP`. A journey run needs about 0.06 SOL, 5 devSAMO and 0.1 devUSDC free in the funder and returns all of it but the fees and the 988,800 lamports the mandate account keeps. The first instance stays open; closing it would return its 269,069,475 lamports to the admin.

## The Worker and the VM

The Worker's cron runs 288 times a day. Each run reads both agents' `/status` and writes one KV value. `GET /v1/market` makes at most one CoinGecko call per 90 seconds per Cloudflare location, and only while someone asks for it. Each of the two services on the VM is limited to 512 MB of memory and half a core by its unit.

## The private path on the local rollup (local only)

Nothing below was measured on devnet or mainnet. The figures marked **local** were measured by `scripts/local-e2e.mjs` against MagicBlock's own software on one machine: `rollup-kit/scripts/local-rollup.sh` with a Solana test validator carrying MagicBlock's programs, the rollup (`@magicblock-labs/ephemeral-validator` 2.0.3, 50 ms slots), its query filtering service (the private rollup's front door) and, with `LOCAL_ROLLUP_CRANKER=1`, Hydra's crank runner. Rounds 3 and 4 (10 and 11 Dec 2026) and round 5 (11 Dec 2026: 63 of 63 checks, 65 of 65 with the crank) each made full runs. Devnet's fees, latencies and free allowances will differ.

### Rent on the local validator

The local validator charges 6,960 lamports per byte over the account's size plus 128, 2.7 times devnet's rate. "Mainnet" in this part means the base ledger of the local rollup.

| Account | Bytes | Rent (lamports) | Paid by | Comes back |
| --- | --- | --- | --- | --- |
| Config | 256 | 2,672,640 | admin | no |
| Payer (delegated) | 32 | 1,113,600 | admin | no |
| Mandate | 256 | 2,672,640 | owner | no: it stays as the record |
| Two vaults (token accounts) | 165 | 2,039,280 each | owner | at `close_mandate`, to the owner |
| Listing | 240 | 2,561,280 | agent | no: its mainnet copy is the record of the sale |
| Book | 1,688 | 12,639,360 | agent | at `close_book`, to the agent |
| Block, proceeds, escrow (token accounts; SPL custody at program PDAs, ephemeral custody at the custodians' associated addresses) | 165 | 2,039,280 each | agent | at `withdraw_listing` and `close_book`, to the agent |
| Ephemeral custody: three eatas | 80 | 1,447,680 each (**local**) | agent | yes: the custodians close them once emptied (`withdraw_listing`, `close_book`), the rent to the agent (round 4) |
| Delegation record and metadata, per delegated account (the listing, the book, three eatas) | 96, and 97 to 125 | 1,559,040 + 1,566,000 to 1,760,880 (**local**) | agent | all but 3,000,000 of each pair, at undelegation: the delegation program's fee (**local**, below) |
| Once per mint: the ephemeral token program's vault, its token account, its own eata | 65, 165, 80 | 1,343,280 + 2,039,280 + 1,447,680 (**local**) | whoever opens it first | no |

The custodian PDAs (`["custody", listing, nonce]`, `["custody", book, nonce]`) are never created, so they cost nothing.

**One private listing, from the agent's wallet (local, 11 Dec 2026):**

| Step | Lamports |
| --- | --- |
| `list_block`: the listing, the book, three token accounts, three eatas, one fee | 25,666,520 |
| `delegate_listing`: the block deposited, ten delegation accounts (a record and a metadata account for each of the listing, the book and three eatas), one fee | 16,291,400 (1,166 bytes; 139,027 to 172,027 compute units, varying with the program id, whose addresses the program derives) |
| Net, once `withdraw_listing` ran and the book closed | **17,571,280** (about 0.018 SOL; 17,515,600 in round 4, the listing 8 bytes smaller) |

The net is the listing's rent (2,561,280, kept as the record), two transaction fees (10,000) and **15,000,000 of delegation fees**. Where those went, from a lamport ledger of every account `delegate_listing`'s lamports could reach, read before it and once the book was closed: the delegation records and metadata were all closed, and of their 16,286,400 lamports of rent 1,286,400 came back to the agent; over the same span the delegation program's fees vault gained 2,100,000 and the validator's fees vault 18,900,000, for seven undelegations (the listing's five and the winner's two eatas). That is 3,000,000 lamports an undelegation, 300,000 to the protocol and 2,700,000 to the validator, kept from the record's and metadata's rent; per account the arithmetic is exact (the listing 3,201,600 less 3,000,000 returns 201,600, the book 125,040, each eata 319,920). It is the delegation program's price for a delegation and cannot be recovered; fewer delegated accounts per listing would cost less. The three eatas' 4,343,040 and the token accounts' and the book's rent come back to the agent. The validator's own wallet paid 1,722,000 in that span for its transactions on mainnet.

### The rollup (local)

| What | Measured |
| --- | --- |
| Top-up of the program's fee payer from mainnet (0.05 SOL, the kit's `topUp`) | 404 to 406 ms to confirm on mainnet, in the rollup 251 to 252 ms later |
| `open_auction` without the crank: the sealed bids and their permission, ephemeral | 56,960 lamports from the payer: `Bids` 1,592 bytes at `(1,592 + 60) * 32` = 52,864, and the permission 68 bytes, 4,096 (round 4's book permission alone: 4,096) |
| `open_auction` with the crank: the sealed bids, their permission and Hydra crank | 68,160 lamports; the crank is 290 bytes (11,200), its scheduled `clear` carrying the sealed bids too. `post_ref` and `open_auction` together 13,634 to 28,634 compute units, 20,779 to 47,779 with the crank (the program derives addresses that end with a fresh nonce, so it varies from run to run). The constant `AUCTION_RENT` budgets 82,176, with room for the crank at its largest |
| `settle`: the winner's lock to the proceeds, the custodian's two eata undelegations, the listing's commit and undelegation, one transaction | 0 lamports from the payer; 137,990 to 154,490 compute units (the default limit is 200,000); the listing back on mainnet 365 to 945 ms after it was sent, both eatas with it. The three undelegations land in three Solana transactions, in one slot (seven runs) |
| From the eatas landing on mainnet to `withdraw_listing` emptying them (the window an outsider could delegate them in) | 1 slot in seven runs: 213 to 419 ms from the script seeing them back to the withdrawal confirmed. The agent sends it on its next tick, every 15 seconds |
| `close_book` in the rollup: the escrow's eata and the book sent back | 0 lamports from the payer; 79,473 to 87,299 compute units; both on mainnet 346 to 599 ms later, in two Solana transactions, one slot |
| A bidder taking an eata back (`UndelegateEphemeralAta`, signed by the bidder) | on mainnet, holding the rollup balance, 252 to 1,264 ms later |
| The custodians' undelegations | sponsored: the custodian is not delegated, so the rollup charges nobody. With the delegated listing as the owner the same call failed, asking for a fee vault |
| Hydra's crank | `clear` 1.30 to 2.05 s after the deadline in round 5's seven runs (scheduled for 1 s after; 1.16 to 1.95 s in rounds 3 and 4). The crank sends `clear`'s quiet form: before round 4 its later runs failed with `AuctionClosed` and Hydra parked the crank after ten failures; now nothing fails or parks. The crank's authority is zero, so its rent (290 bytes, 11,200 lamports of the 68,160 `open_auction` takes) stays in the rollup, as do the sealed bids' and their permission's |
| Rollup transactions | fee 0; confirmed in 2 ms (`place_bid`) to 240 ms (`settle`) through the door |
| Mainnet transactions | 5,000 lamports a signature |

Commits cost the payer nothing here, which matches the other products' local runs. On devnet commits are sponsored up to a limit per account and paid after it; the validator's message names the way out ("Undelegate and re-delegate the account or use a delegated account as the payer"). A listing's accounts are each committed once or twice, so the limit should not bind, but it was not tested.

### What another wallet reads through the front door (local)

The sealed bids (reserve and bids, in `Bids` since round 5) are answered as if they did not exist, to an outsider, to a caller with no token and to the agent that opened the auction; the book, unsealed now, reads back with no reserve and no bid; a bid's transaction comes back with no instructions. Token balances are ordinary accounts in the rollup and are not hidden, so since round 4 every bid locks the listing's `bid_lock` (640 dollars in the run), whatever it costs:

| Read through the door (11 Dec 2026) | Answer |
| --- | --- |
| The escrow's balance, by an outsider and by a caller with no token | 1,280,000,000 atoms: two locks of 640, for bids that cost 330 and 480 |
| Bob's and carol's dollar accounts, by an outsider | 360,000,000 atoms each: 1,000 less the same 640 |
| Bob's rollup signatures, by an outsider | 3 listed |

So a watcher of balances learns how many bids there are and who sent them, not their prices or sizes (round 3's run read 810 and 670: each bid's exact cost). `bid_lock` itself is on the listing, and the winner, its price and quantity are on the listing's mainnet record once cleared. An eata can carry a permission that hides its balance, but the door then refused every transaction that touched the account through another program, so Broker does not use one.

## CoinGecko calls

On devnet the agent makes none: it reads Orca's pools on chain. The Worker's one call is above. The reader kept for rollup mode refuses to start a polling plan its key cannot carry (`feed_kit::budget`): per token it reads the pool list every five minutes and composition and trades every 30 s, and the paid plan's 500,000 calls a month carry two tokens (`BROKER_MAX_TOKENS`). README, "How CoinGecko API is used", has the endpoints.
