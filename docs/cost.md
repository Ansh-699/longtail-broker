# Broker: what it costs to run

Nothing here was measured on devnet or mainnet. Rent figures are the standard rent-exempt minimum, `(size + 128) * 6,960` lamports. Figures marked **local** were measured by `scripts/local-e2e.mjs` against MagicBlock's own software on one machine: `rollup-kit/scripts/local-rollup.sh` with a Solana test validator carrying MagicBlock's programs, the rollup (`@magicblock-labs/ephemeral-validator` 2.0.3, 50 ms slots), its query filtering service (the private rollup's front door) and, with `LOCAL_ROLLUP_CRANKER=1`, Hydra's crank runner. Round 3 (10 Dec 2026) and round 4 (11 Dec 2026, the code at this commit: 57 of 57 checks, 59 of 59 with the crank, in one launcher session) each made full runs. Devnet's fees, latencies and free allowances will differ.

## Mainnet rent

| Account | Bytes | Rent (lamports) | Paid by | Comes back |
| --- | --- | --- | --- | --- |
| Config | 256 | 2,672,640 | admin | no |
| Payer (delegated) | 24 | 1,057,920 | admin | no |
| Mandate | 256 | 2,672,640 | owner | no: it stays as the record |
| Two vaults (token accounts) | 165 | 2,039,280 each | owner | at `close_mandate`, to the owner |
| Listing | 232 | 2,505,600 | agent | no: its mainnet copy is the record of the sale |
| Book | 1,664 | 12,472,320 | agent | at `close_book`, to the agent |
| Block, proceeds, escrow (token accounts; SPL custody at program PDAs, ephemeral custody at the custodians' associated addresses) | 165 | 2,039,280 each | agent | at `withdraw_listing` and `close_book`, to the agent |
| Ephemeral custody: three eatas | 80 | 1,447,680 each (**local**) | agent | yes: the custodians close them once emptied (`withdraw_listing`, `close_book`), the rent to the agent (round 4) |
| Delegation record and metadata, per delegated account (the listing, the book, three eatas) | 96, and 97 to 125 | 1,559,040 + 1,566,000 to 1,760,880 (**local**) | agent | all but 3,000,000 of each pair, at undelegation: the delegation program's fee (**local**, below) |
| Once per mint: the ephemeral token program's vault, its token account, its own eata | 65, 165, 80 | 1,343,280 + 2,039,280 + 1,447,680 (**local**) | whoever opens it first | no |

The custodian PDAs (`["custody", listing]`, `["custody", book]`) are never created, so they cost nothing.

**One private listing, from the agent's wallet (local, 11 Dec 2026):**

| Step | Lamports |
| --- | --- |
| `list_block`: the listing, the book, three token accounts, three eatas, one fee | 25,443,800 |
| `delegate_listing`: ten delegation accounts (a record and a metadata account for each of the listing, the book and three eatas), one fee | 16,291,400 |
| Net, once `withdraw_listing` ran and the book closed | **17,515,600** (about 0.018 SOL; 21,802,960 in round 3) |

The net is the listing's rent (2,505,600, kept as the record), two transaction fees (10,000) and **15,000,000 of delegation fees**. Where those went, from a lamport ledger of every account `delegate_listing`'s lamports could reach, read before it and once the book was closed: the delegation records and metadata were all closed, and of their 16,286,400 lamports of rent 1,286,400 came back to the agent; over the same span the delegation program's fees vault gained 2,100,000 and the validator's fees vault 18,900,000, for seven undelegations (the listing's five and the winner's two eatas). That is 3,000,000 lamports an undelegation, 300,000 to the protocol and 2,700,000 to the validator, kept from the record's and metadata's rent; per account the arithmetic is exact (the listing 3,201,600 less 3,000,000 returns 201,600, the book 125,040, each eata 319,920). It is the delegation program's price for a delegation and cannot be recovered; fewer delegated accounts per listing would cost less. The three eatas' 4,343,040 and the token accounts' and the book's rent come back to the agent. The validator's own wallet paid 1,722,000 in that span for its transactions on mainnet.

## The rollup (local)

| What | Measured |
| --- | --- |
| Top-up of the program's fee payer from mainnet (0.05 SOL, the kit's `topUp`) | 404 to 406 ms to confirm on mainnet, in the rollup 251 to 252 ms later |
| `open_auction` without the crank: the book's permission, ephemeral | 4,096 lamports from the payer: 68 bytes at `(68 + 60) * 32` |
| `open_auction` with the crank: permission and Hydra crank | 14,240 lamports (14,208 in round 3); the crank is 257 bytes (10,144) since its instruction carries the quiet flag, owned by Hydra. The constant `AUCTION_RENT` budgets 29,312, with room for the crank at its largest |
| `settle`: the winner's lock to the proceeds, the custodian's two eata undelegations, the listing's commit and undelegation, one transaction | 0 lamports from the payer; 146,304 to 153,804 compute units (the default limit is 200,000; round 3's three transfers took 152,006); the listing back on mainnet 312 to 366 ms after it was sent, both eatas with it (315 to 371 ms) |
| `close_book` in the rollup: the escrow's eata and the book sent back | 0 lamports from the payer; 79,456 to 88,456 compute units; both on mainnet 446 to 451 ms later |
| A bidder taking an eata back (`UndelegateEphemeralAta`, signed by the bidder) | on mainnet, holding the rollup balance, 252 to 1,264 ms later |
| The custodians' undelegations | sponsored: the custodian is not delegated, so the rollup charges nobody. With the delegated listing as the owner the same call failed, asking for a fee vault |
| Hydra's crank | `clear` 1.80 s after the deadline (scheduled for 1 s after; 1.16 to 1.95 s in round 3). The crank sends `clear`'s quiet form: before round 4 its later runs failed with `AuctionClosed` and Hydra parked the crank after ten failures; now nothing fails or parks. The crank's authority is zero, so its rent (257 bytes, 10,144 lamports of the 14,240 `open_auction` takes) stays in the rollup |
| Rollup transactions | fee 0; confirmed in 2 ms (`place_bid`) to 240 ms (`settle`) through the door |
| Mainnet transactions | 5,000 lamports a signature |

Commits cost the payer nothing here, which matches the other products' local runs. On devnet commits are sponsored up to a limit per account and paid after it; the validator's message names the way out ("Undelegate and re-delegate the account or use a delegated account as the payer"). A listing's accounts are each committed once or twice, so the limit should not bind, but it was not tested.

## What another wallet reads through the front door (local)

The sealed book (reserve and bids) is answered as if it did not exist, to an outsider, to a caller with no token and to the agent that opened the auction; a bid's transaction comes back with no instructions. Token balances are ordinary accounts in the rollup and are not hidden, so since round 4 every bid locks the listing's `bid_lock` (640 dollars in the run), whatever it costs:

| Read through the door (11 Dec 2026) | Answer |
| --- | --- |
| The escrow's balance, by an outsider and by a caller with no token | 1,280,000,000 atoms: two locks of 640, for bids that cost 330 and 480 |
| Bob's and carol's dollar accounts, by an outsider | 360,000,000 atoms each: 1,000 less the same 640 |
| Bob's rollup signatures, by an outsider | 3 listed |

So a watcher of balances learns how many bids there are and who sent them, not their prices or sizes (round 3's run read 810 and 670: each bid's exact cost). `bid_lock` itself is on the listing, and the winner, its price and quantity are on the listing's mainnet record once cleared. An eata can carry a permission that hides its balance, but the door then refused every transaction that touched the account through another program, so Broker does not use one.

## CoinGecko calls

The agent refuses to start a polling plan its key cannot carry (`feed_kit::budget`). Per live token it reads the pool list every five minutes, composition and trades every 30 s; the paid plan's 500,000 calls a month carry two live tokens (`BROKER_MAX_TOKENS`). README, "How CoinGecko API is used", has the endpoints.
