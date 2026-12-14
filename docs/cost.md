# Broker: what it costs to run

Two parts. The first is the devnet instance: rent as Solana devnet answers it, what the bring-up of 14 Dec 2026 spent, what one real sale cost each key that day, and bounds computed from the agents' caps. The spent figures are read from the transactions themselves (`getTransaction` on devnet, between 15:25 and 15:30 UTC on 14 Dec 2026). The second part is the private path, measured on a local rollup on 10 to 12 Dec 2026. It is local only and the private path is disabled.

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

The hosted instance (`7GCzW4qVR6PHfD5h7SeNJN7qcseaVPBnc12ER7FPM55D`) is 104,320 bytes. Its ProgramData account `E6sDTTtZJJqrF4bPBsZb3jEhzUkumXmsSZprEZXycjjc` is 104,365 bytes and holds 269,069,475 lamports, and its program account holds 422,300. Both were read from devnet at 15:36 UTC on 14 Dec 2026. The workflow's build with the same toolchain (cargo-build-sbf 4.5.0, platform-tools v1.57) is the same 104,320 bytes, byte for byte. The first instance's ProgramData (`GcB45C6maKEgi6WbBuCnv5cPJKMdCfebGwun1Yqmcdx`) is the same size and holds the same amount. The binary the pinned toolchain built (cargo-build-sbf 4.1.0, platform-tools v1.54) was 115,312 bytes and would have needed 297,373,875 lamports. Devnet refused it, and that amount came back when its upload buffer was closed.

A transaction costs 5,000 lamports per signature. The agent sets no priority fee.

## One sale on devnet, computed

| Who | Lamports | What |
| --- | --- | --- |
| Owner, at `create_mandate` | 2,497,750 | the mandate (988,800, kept) and two vaults (1,508,950, back at close) |
| Agent, per listing while it is out | 7,887,225 | the listing, the book and three token accounts. 6,939,625 comes back when the book is closed; 947,600 stays as the record |
| Agent, when a sale settles | up to 1,508,950 | the winner's two token accounts, only when they are missing |
| Faucet, per starter kit | 5,513,950 | 4,000,000 to the wallet, its two token accounts, one signature. Plus 5 devSAMO and 0.08 devUSDC |

Bounds from the caps in `deploy/vm/broker.env.example`: at most 20 listings a day keep 18,952,000 lamports (0.019 SOL) of listing rent, and at most 6 listings out at once hold 47,323,350 lamports (0.047 SOL) of the agent's SOL. At most 8 kits a day cost the faucet 44,111,600 lamports (0.044 SOL), 40 devSAMO and 0.64 devUSDC. The house pays fees and locks devUSDC, which comes back unless it wins. The seller keeps 0.05 SOL in reserve for winding down (`BROKER_MIN_SOL_LAMPORTS`).

Two rows of this table have since been measured, on the first two of the three mandates a recording script made on the site on 14 Dec 2026 (README, "The second mandate" and "The third mandate"). For those the faucet sent two kits, at 15:48:31 and 16:48:07 UTC, and each cost it exactly 5,513,950 lamports, 5 devSAMO and 0.08 devUSDC ([first](https://explorer.solana.com/tx/2PkR4djT1eCo4kXKu3ecctK4RNGAHGs9xX634XbiTzhYCv3K92BGzGxLix31di3KYDnvvkSckzkAJCMtGnkT2fnT?cluster=devnet), [second](https://explorer.solana.com/tx/4ixZwkSC21FDAfpVPzGJeSnRJYqkgnYzk3j8xmXqVjAmTUWbmw3RQb3yvwY8Jx7k3BF52bJt2e33MCKRQUg5T48R?cluster=devnet)). Each owner's wallet fell by 2,502,750 lamports at `create_mandate`, the 2,497,750 of the first row plus the fee of 5,000. It rose by 1,503,950 at `close_mandate`, the two vaults' 1,508,950 less the fee. The transactions were read from devnet RPC at 16:37 and 16:59 UTC.

## One sale on devnet, measured

The journey of 14 Dec 2026, 15:09 to 15:21 UTC (README, "The journey on devnet"): one mandate of 5 devSAMO, one auction with three bids, one slice. Every transaction paid 5,000 lamports a signature and no priority fee.

| Who | Net lamports | What it is |
| --- | --- | --- |
| Seller agent | 1,742,075 spent | the listing's rent, kept as the record (947,600); the winner's devSAMO token account, created in the `settle` transaction (754,475); 8 signatures (40,000). While the listing was out it held 7,887,225 of the agent's SOL, and 6,939,625 came back at `withdraw_listing` and `close_book`. Read back from its balance: 250,000,000 at funding, 248,257,925 at 15:23 UTC |
| House agent | 774,475 spent | its own devSAMO token account, opened once before its first bid and kept (754,475); 4 signatures (20,000). Its lock of 0.050345 devUSDC came back whole |
| Reporter | 5,000 spent | one `post_ref` |
| Owner (the journey's seller wallet) | 998,800 spent | the mandate account's rent, kept as the record (988,800); 2 signatures. At `create_mandate` it paid 2,502,750, and the two vaults' 1,508,950 came back at `close_mandate` |
| The journey's funder, over all four of its wallets | 329,325 spent | the mandate's 988,800 and 19 signatures (95,000), less the 754,475 the agent had paid for bidder A's token account, which came to the funder when that account was closed |

Compute units, as the cluster counted them in that run:

| Instruction | Compute units |
| --- | --- |
| `create_mandate` | 17,750 |
| `list_block` | 31,615 |
| `post_ref` | 1,496 |
| `open_auction` | 2,730 |
| `place_bid`, three of them | 2,771 to 2,916 |
| `reveal_bid`, three of them | 1,425 to 1,569 |
| `clear` | 1,511 |
| `claim_refund`, two of them | 3,454 and 4,966 |
| `settle`, with the winner's token account created first | 31,314 |
| `withdraw_listing` | 5,685 |
| `close_book` | 2,633 |
| `slice_swap` through the Whirlpool program | 37,014 |
| `close_mandate` | 8,318 |

Every one is well under the default limit of 200,000. One run only: these are not averages.

The slice sold 0.201988162 devSAMO for 0.002023 devUSDC. The pool's fee of 20 bps is inside that price. The funder's tokens after the run: 1.817893459 devSAMO more than it started with and 0.018294 devUSDC less (read from its accounts at 15:36 UTC). That is the market buyer's purchase from the pool, 0.020317 devUSDC for 2.019881621 devSAMO, less the slice sold back into it. The auction only moved tokens between the funder's own wallets.

## Funding the devnet instance

What `docs/runbook.md`, "Setup on devnet", spent on 14 Dec 2026. Every row is one transaction signed by the admin (the upgrade authority), read back from devnet.

| UTC | Step | Lamports the admin paid | Tokens | Transaction |
| --- | --- | --- | --- | --- |
| 14:38:53 | Deploy the program | 432,300: the program account's 422,300 and a fee of 10,000. The ProgramData's 269,069,475 moved over from the upload buffer, which the admin had funded |  | [`4dsq3sB3…`](https://explorer.solana.com/tx/4dsq3sB3GdxN4teLdFdxXpvaiYhQcZeoL3EBqVnJqTfv23LYdu28Ey6D9u11FWWsWuu5Xo7H7zM1g1xyoxXqrxrG?cluster=devnet) |
| 14:40:43 | `init_config` | 1,405,800: Config 988,800, Payer 412,000, fee 5,000 |  | [`4EGScTid…`](https://explorer.solana.com/tx/4EGScTiduazjyxxzStDWXxj7teVpetN9qRfPY3GbqcPsxwzgKccn4gBqDt3WFQHN2GcPhLB3oFyvRV2CpnHhrdce?cluster=devnet) |
| 14:40:55 | `init_ref` | 4,336,000: RefBoard 3,996,400, the reporter's wallet minimum 329,600, fee 10,000 for two signatures |  | [`aQpvZ3MN…`](https://explorer.solana.com/tx/aQpvZ3MNuxpsmsANrQLnwqT92nHpBnyzhoHKoRMLcRWNTHPTHGSc8cFkFstNr6Vi88KEJnxoTrTMPbzKrur5ewn?cluster=devnet) |
| 14:43:32 | Buy devUSDC in Orca's SOL/devUSDC pool | 550,759,475: 0.55 SOL in, a token account 754,475, fee 5,000 | 12.323223 devUSDC received | [`HFrKJtdq…`](https://explorer.solana.com/tx/HFrKJtdqnjDHarks7PdXD9kq3QEMDWWGp4QN1oxwFoQMHuG66P2T2iLyYZyiL1PXWJqGdzBRaKXvyy1cT7aNpZF?cluster=devnet) |
| 14:45:37 | Buy devSAMO in the devSAMO/devUSDC pool | 759,475: a token account and the fee | 4 devUSDC paid, 397.681471829 devSAMO received | [`AMPdrEM3…`](https://explorer.solana.com/tx/AMPdrEM3edwiLqvNS1hbxesaDRysccnSVU4WLMkxpohYoAhE1b3aFdasa3NuPqaghzgX9fZ7Q6fJT9i1rHjbody?cluster=devnet) |
| 14:46:28 | Fund the seller agent with 0.25 SOL | 250,005,000 |  | [`4ywzUq5J…`](https://explorer.solana.com/tx/4ywzUq5JCy6n4Gyv2uT7m5teAH4bLdaTRqk9uziD4xfBeFJzBpUVJoHvNxHDepX8h27jLMuu2g6EhTYmQsHYCNLe?cluster=devnet) |
| 14:46:33 | Fund the reporter with 0.03 SOL | 30,005,000 |  | [`AZrRYKNr…`](https://explorer.solana.com/tx/AZrRYKNr6KS9NA8wYzWPYhkRhouk5XBFrjJuVNCpPm36Mji34Hr48z4oae5DDBgczYaV9AQDanZk1txZLBqeiR7?cluster=devnet) |
| 14:46:37 | Fund the house with 0.1 SOL | 100,759,475, a token account included | 4 devUSDC | [`3Qm6pDc6…`](https://explorer.solana.com/tx/3Qm6pDc6jPyuidg4ASs6Vezt1qjWbjL3yffg965SoYSjN3JHsJygR9aLo7Cz6mN93v3C7XxoEqZeBLXBoRRUgrwf?cluster=devnet) |
| 14:46:42 | Fund the faucet with 0.2 SOL | 201,513,950, two token accounts included | 3 devUSDC, 150 devSAMO | [`478vhiyT…`](https://explorer.solana.com/tx/478vhiyTKFCn1N4v6JpJ51NudcbDvLozZnx7EmohuovMfdF8U59UUw7hgAPCUkHpjAUrAes1i9c7brpuKqphtscx?cluster=devnet) |
| 14:46:47 | Fund the journey's funder with 0.1 SOL | 101,513,950, two token accounts included | 0.2 devUSDC, 8 devSAMO | [`2wbxxHSL…`](https://explorer.solana.com/tx/2wbxxHSLCpCv6Vy5APcq46oP1uXrGp3WKEqeBKmcLSWFdopA3XQfdEb8s1Yrgm3Y45ZVKKgMtmnbeQ4U62nSKA7i?cluster=devnet) |

The nine setup transactions took 1,241,058,125 lamports (1.241 SOL) from the admin. The deployment took the ProgramData's 269,069,475 and the program account's 422,300 on top, plus a 5,000 fee for each upload write. The upload fees were not added up here. After the fundings the admin kept 1.123223 devUSDC and 239.681471829 devSAMO, and held 14.350977752 SOL at 15:36 UTC.

The purchases went through Orca's devnet pools at the pools' own prices: 22.4059 devUSDC per SOL and 0.010058 devUSDC per devSAMO, fees included. Both tokens are Orca's devnet test tokens.

The house holds devUSDC and no token: in this build it only bids, and what its wallet holds counts against `HOUSE_INVENTORY_CAP`. A journey run needs about 0.06 SOL, 5 devSAMO and 0.1 devUSDC free in the funder. The run of 14 Dec left the funder 329,325 lamports and 0.018294 devUSDC down and 1.817893459 devSAMO up (above). The first instance stays open; closing it would return its 269,069,475 lamports to the admin.

An idle instance sends nothing: with no mandate to work, the seller agent's, the reporter's and the house's balances were the same at 15:23 and at 15:44 UTC.

## The Worker and the VM

The Worker's cron runs 288 times a day. Each run reads both agents' `/status` and writes one KV value. `GET /v1/market` makes about one CoinGecko call every 90 seconds per Cloudflare location, and only while someone asks for it: about 960 calls a day per location if visitors never stop. It can be a little more: an answer that arrives already aged is kept for less than 90 seconds, a failed call is tried again after 20 seconds, and two isolates that miss the cache in the same moment each make one call (`worker/CONTRACT.md`). The planner page added no call of its own. Each of the two services on the VM is limited to 512 MB of memory and half a core by its unit.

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
