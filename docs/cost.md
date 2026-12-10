# Broker: what it costs to run

Nothing here was measured on devnet or mainnet. Rent figures are the standard rent-exempt minimum, `(size + 128) * 6,960` lamports. Figures marked **local** were measured on 10 Dec 2026 by `scripts/local-e2e.mjs` against MagicBlock's own software on one machine: `rollup-kit/scripts/local-rollup.sh` with a Solana test validator carrying MagicBlock's programs, the rollup (`@magicblock-labs/ephemeral-validator` 2.0.3, 50 ms slots), its query filtering service (the private rollup's front door) and, with `LOCAL_ROLLUP_CRANKER=1`, Hydra's crank runner. Four full runs, two with the crank (49 of 49 and 51 of 51 checks each). Devnet's fees, latencies and free allowances will differ.

## Mainnet rent

| Account | Bytes | Rent (lamports) | Paid by | Comes back |
| --- | --- | --- | --- | --- |
| Config | 256 | 2,672,640 | admin | no |
| Payer (delegated) | 24 | 1,057,920 | admin | no |
| Mandate | 256 | 2,672,640 | owner | no: it stays as the record |
| Two vaults (token accounts) | 165 | 2,039,280 each | owner | at `close_mandate`, to the owner |
| Listing | 224 | 2,449,920 | agent | no: its mainnet copy is the record of the sale |
| Book | 1,664 | 12,472,320 | agent | at `close_book`, to the agent |
| Block, proceeds, escrow (token accounts; SPL custody at program PDAs, ephemeral custody at the custodians' associated addresses) | 165 | 2,039,280 each | agent | at `withdraw_listing` and `close_book`, to the agent |
| Ephemeral custody: three eatas | 80 | 1,447,680 each (**local**) | agent | **no**: nothing closes them |
| Once per mint: the ephemeral token program's vault, its token account, its own eata | 65, 165, 80 | 1,343,280 + 2,039,280 + 1,447,680 (**local**) | whoever opens it first | no |

The custodian PDAs (`["custody", listing]`, `["custody", book]`) are never created, so they cost nothing.

**One private listing, from the agent's wallet (local):**

| Step | Lamports |
| --- | --- |
| `list_block`: the listing, the book, three token accounts, three eatas, one fee | 25,388,120 |
| `delegate_listing`: the listing, the book and three eatas delegated, one fee | 16,291,400 (3,257,280 a delegation) |
| Net, once `withdraw_listing` ran and the book closed | **21,802,960** (about 0.022 SOL) |

The net is the listing's rent (2,449,920, kept as the record), the three eatas (4,343,040, left behind), two fees (10,000) and 15,000,000 of the delegations: of the 16,286,400 they took, 1,286,400 had come back to the agent by the end of the run and 3,000,000 a delegated account had not. Where that went (a delegation fee, or records the delegation program had not closed yet) was not broken down.

## The rollup (local)

| What | Measured |
| --- | --- |
| Top-up of the program's fee payer from mainnet (0.05 SOL, the kit's `topUp`) | 404 to 406 ms to confirm on mainnet, in the rollup 251 to 252 ms later |
| `open_auction` without the crank: the book's permission, ephemeral | 4,096 lamports from the payer: 68 bytes at `(68 + 60) * 32` |
| `open_auction` with the crank: permission and Hydra crank | 14,208 lamports; the crank is 256 bytes (10,112), owned by Hydra. The constant `AUCTION_RENT` budgets 29,312, with room for the crank at its largest |
| `settle`: three transfers, the custodian's two eata undelegations, the listing's commit and undelegation, one transaction | 0 lamports from the payer; 152,006 compute units (the default limit is 200,000); the listing back on mainnet 358 to 766 ms after it was sent, both eatas with it (360 to 785 ms) |
| `close_book` in the rollup: the escrow's eata and the book sent back | 0 lamports from the payer; 79,456 to 86,956 compute units; both on mainnet 447 to 451 ms later |
| A bidder taking an eata back (`UndelegateEphemeralAta`, signed by the bidder) | on mainnet, holding the rollup balance, 252 to 1,264 ms later |
| The custodians' undelegations | sponsored: the custodian is not delegated, so the rollup charges nobody. With the delegated listing as the owner the same call failed, asking for a fee vault |
| Hydra's crank | `clear` 1.16 s after the deadline (scheduled for 1 s after); 1.95 s in a run where a build loaded the machine and the runner measured 55 ms slots. It ran once; its four later runs find the auction closed. The crank's authority is zero, so its rent stays in the rollup |
| Rollup transactions | fee 0; confirmed in 2 ms (`place_bid`) to 240 ms (`settle`) through the door |
| Mainnet transactions | 5,000 lamports a signature |

Commits cost the payer nothing here, which matches the other products' local runs. On devnet commits are sponsored up to a limit per account and paid after it; the validator's message names the way out ("Undelegate and re-delegate the account or use a delegated account as the payer"). A listing's accounts are each committed once or twice, so the limit should not bind, but it was not tested.

## What another wallet reads through the front door (local)

The sealed book (reserve and bids) is answered as if it did not exist, to an outsider, to a caller with no token and to the agent that opened the auction; a bid's transaction comes back with no instructions. Token balances are ordinary accounts in the rollup and are not hidden:

| Read through the door | Answer |
| --- | --- |
| The escrow's balance, by an outsider and by a caller with no token | 810,000,000 atoms: both bids' locks, 330 + 480 dollars |
| Bob's dollar account, by an outsider | 670,000,000 atoms: his 1,000 less the 330 he locked |
| Bob's rollup signatures, by an outsider | 3 listed |

A lock is the bid's exact cost (`px * qty`), so a watcher of balances learns it. The app says so.

## CoinGecko calls

The agent refuses to start a polling plan its key cannot carry (`feed_kit::budget`). Per live token it reads the pool list every five minutes, composition and trades every 30 s; the paid plan's 500,000 calls a month carry two live tokens (`BROKER_MAX_TOKENS`). README, "How CoinGecko API is used", has the endpoints.
