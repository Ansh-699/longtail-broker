# broker-agent HTTP contract

Written 14 Dec 2026 by lane BR-A. The Worker and the web app code against this
file. A change to a shape is made here first, with a dated line under this
paragraph saying what changed.

Changes:
- 14 Dec 2026, 11:03 UTC. `GET /mandates/{mandate}/trail` gained `"pending"` (transactions found and not read yet; ask again). A long history is read 8 transactions per request so the RPC's limit on `getTransaction` cannot fail it; only a whole trail is cached for 15 seconds. `POST /faucet` can also answer `500 {"error","reason":"internal"}`. A `wait` row's `"detail"` is present only when a measurement failed. Nothing else moved.
- 14 Dec 2026, 16:15 UTC. Additions only; no field was removed or renamed. A report fill gained `"source"` (`chain` or `log`), and a slice's `usdc` in the report is now what its own transaction paid the mandate's vault, whatever the logged row says. A trail entry gained `"vault_usdc_change"`. A `failed` row's `output` gained `"error"`. A `slice` row's `output.usdc` can be `null`. A second `done` row is no longer written for a mandate. The sentence in `text` writes amounts in whole units with the token's symbol (`0.002023 devUSDC`), no longer in atoms; the JSON beside it is unchanged, in atoms. A step's transaction is now waited for until `confirmed`, not `processed`.

Two processes of the same binary serve HTTP:

| Process | Listens on | Hosted at |
| --- | --- | --- |
| `broker-agent --role seller` | `BROKER_API_ADDR` (default `127.0.0.1:8790`; the VM unit sets `127.0.0.1:8803`) | `https://api.ansht.in/broker/` |
| `broker-agent --role house` (also `--role buyer`) | `BROKER_BUYER_API_ADDR` (no default: unset means no HTTP server; the VM unit sets `127.0.0.1:8804`) | `https://api.ansht.in/broker/house/` |

Caddy strips the prefix, so the paths below are what the process sees and what
follows the hosted prefix.

## Conventions

- **Auth.** Routes marked *token* need the header `x-service-token: <WORKER_SERVICE_TOKEN>`.
  Without it, or with a wrong one, the answer is `401 {"error":"unauthorised"}`.
  A process started without `WORKER_SERVICE_TOKEN` authorises nobody. Routes
  marked *open* ignore the header, so the Worker may send it on every call.
- **Errors.** Every non-2xx answer except `/healthz` is JSON
  `{"error": "<one sentence>"}`; some add `"reason": "<code>"` (listed per route).
  One exception: a `POST` whose body is not the JSON object the route takes is
  refused by the HTTP framework with `400`, `415` or `422` and a plain-text body.
- **Numbers.** Amounts are integers in atoms (token atoms, USDC atoms, lamports).
  Any integer of 2^53 or more is sent as a decimal **string**; smaller ones as
  JSON numbers. Read every amount with `BigInt(String(x))`.
- **Prices** (`*_px`) are USDC atoms per 1,000,000,000 token atoms (`PX_SCALE`).
- **Times** (`ts`, `*_at`, `block_time`, `deadline`) are unix seconds, UTC.
- **Addresses, mints, signatures** are base58 strings.
- `null` means "not known yet" or "does not apply"; a field is never left out
  unless this file says so.
- **CORS.** None. Browsers reach these routes only through the Worker.
- The quote token is the mint in the program's config (`usdc_mint`). On devnet
  that is Orca's devUSDC, a test token, not Circle USDC.

## Seller (`BROKER_API_ADDR`)

### `GET /healthz` (open)

`200`, body `ok` (text/plain). Says the process is up, nothing more.

### `GET /status` (open)

Served from memory (what the last tick read) and the agent's SQLite. It makes
no RPC call in single-ledger mode.

```json
{
  "role": "seller",
  "program": "<address>",
  "cluster": "devnet",
  "mode": "local",
  "build_sha": "unknown",
  "usdc_mint": "<mint>",
  "addresses": {
    "agent":    {"address": "<address>", "lamports": 812345678, "low_sol": false},
    "reporter": {"address": "<address>", "lamports": 99000000, "low_sol": false}
  },
  "low_sol": false,
  "venue": "orca",
  "venue_name": "Orca Whirlpools",
  "markets": [ Market ],
  "last_tick_at": 1797243000,
  "tick_seconds": 15,
  "mandates_live": 2,
  "listings_live": 1,
  "caps": {
    "live_listings":    {"cap": 6, "used": 1},
    "listings_per_day": {"cap": 20, "used": 3, "resets_at": 1797292800},
    "min_mandate_usdc_atoms": 50000,
    "min_sol_lamports": 50000000
  },
  "payer": null
}
```

- `cluster`: `devnet`, `mainnet-beta`, `testnet`, or `unknown`, from the RPC's genesis hash read at start.
- `mode`: `local` (single ledger) or `rollup`. `payer` is `null` in `local`; in `rollup` it is the existing `{"address","rollup_lamports","floor_lamports","low"}` (or `{"address","rollup_lamports":null,"floor_lamports","error"}`).
- `build_sha`: the `BROKER_BUILD_SHA` the binary was compiled with, else `"unknown"`.
- `addresses.reporter` is `null` when the process has no reporter key. `lamports` is `null` until the first tick has read it.
- `addresses.agent.low_sol`: the agent holds its reserve or less (`lamports <= min_sol_lamports`): it lists and sells nothing new and only winds down. `addresses.reporter.low_sol`: under 5,000,000 lamports. Top-level `low_sol` is true when either is.
- `venue`: `orca`, `fixture` or `coingecko` (what `BROKER_VENUE` selected). `markets` is `[]` unless the venue is `orca`.
- `last_tick_at`: when the last tick that read the chain finished; `null` before the first. The seller is alive when `now - last_tick_at` is under about `4 × tick_seconds`.
- `mandates_live`: mandates naming this agent that the last tick did not find finished. `listings_live`: listings of the agent whose book is not closed yet (the same number as `caps.live_listings.used`).
- `caps.*.used` are counted in the agent's SQLite. `listings_per_day` counts listings made since 00:00 UTC; `resets_at` is the next 00:00 UTC.

**Market** (also the element of `GET /markets`):

```json
{
  "mint": "<mint>",
  "symbol": "devSAMO",
  "name": "Orca devnet SAMO",
  "pool": "<Whirlpool address>",
  "decimals": 9,
  "measured_at": 1797242990,
  "mid_px": 10038,
  "r_token": "31290000000000000",
  "r_usdc": 268110000000,
  "fee_bps": 20,
  "net_buy_qty": 0,
  "error": null
}
```

- `mint`, `symbol`, `name`, `pool` come from `BROKER_MARKETS_JSON`.
- `measured_at` and the five figures after it are `null` until the pool has been measured once. They are the **last successful** measurement: when a later one fails, they stay and `error` holds one sentence saying why (for example `"the RPC is rate limiting the agent (HTTP 429)"`). `error` is `null` when the latest attempt succeeded.
- `r_token`, `r_usdc`: the pool's virtual reserves at the current price (token atoms, USDC atoms), the constant-product view the rules and the dump estimate use. `fee_bps`: the pool fee, rounded up.
- `net_buy_qty`: buys less sells in the pool over the last 300 seconds, token atoms, floored at 0.
- `decimals`: the token mint's decimals; `null` until read.

### `GET /markets` (open)

```json
{"venue": "orca", "venue_name": "Orca Whirlpools", "usdc_mint": "<mint>", "markets": [ Market ]}
```

The same objects as `/status.markets`, from memory.

### `GET /activity?limit=N` (token)

Recent decisions across every mandate, **newest first**. `limit` defaults to 50; values are clamped to 1..200; a `limit` that is not a number is `400`.

```json
{"decisions": [ Decision ]}
```

**Decision:**

```json
{
  "id": 412,
  "mandate": "<mandate address>",
  "ts": 1797243000,
  "kind": "slice",
  "inputs": {},
  "rule": "Slice: a tenth of net buying, ...",
  "output": {"action": "slice", "qty": 1000000000, "usdc": 9950},
  "tx_sig": "<signature or null>",
  "text": "Rule text for the card."
}
```

- `kind` is one of `list`, `delegate`, `open`, `clear`, `settle`, `withdraw`, `close_book`, `refund`, `refund_failed`, `slice`, `release`, `wait`, `done`, `failed`.
- `tx_sig` is the confirmed transaction of the step, `null` for steps that sent none (`wait`, `done`, `failed`, `refund_failed`). The row is written once the cluster reports the transaction `confirmed` or `finalized`.
- `text` is rule-written ("Rule text"). No model writes it in this build. It is a sentence for a person: the rule, then the figures it used. Amounts in it are in whole units with the token's symbol (`0.201988162 devSAMO`, `0.002023 devUSDC`, `0.010018 devUSDC per devSAMO`, `0.05 SOL`): the sold token's symbol is its market's in `BROKER_MARKETS_JSON`, the quote token's is known for Orca's devUSDC and Circle's USDC by their mints, and a token without a symbol is "tokens" or "quote tokens". Until the agent has read a mint's decimals the amount is in atoms and says so (`5000000000 devSAMO atoms`). Rows written by a build older than this change say `<n> token atoms` and `<n> USDC atoms`. Do not parse `text`: every figure in it is in `output` or `inputs`, in atoms.
- `inputs` is what the agent read (the view of the mandate, `mid_px`, `dump_px`). After 24 hours it is replaced by `{"purged": true}`, and so is the `output` of `wait` and `failed` rows.
- `output` by kind (every one has `"action"`):
  - `list`: `{"action":"list","block_qty","minutes","deadline","auction","bid_lock"}`
  - `open`, `clear`, `delegate`: `{"action","listing"}`
  - `settle`: `{"action":"settle","listing","winner"}`; `winner` is `null` when nothing sold. The same transaction first creates the winner's two token accounts if they are missing, paid by the agent.
  - `withdraw`: `{"action":"withdraw","listing","qty","usdc"}` (what the auction sold and fetched)
  - `refund`: `{"action":"refund","listing","bidder"}`, one row per refund that landed, `tx_sig` set.
  - `refund_failed`: `{"action":"refund","listing","bidder","failed":true}`, written once per bidder whose refund could not be paid (no token account for the quote token); the others are still paid. Its `text` ends with why the first attempt failed (`because <one line>`, as `failed.error` below).
  - `close_book`: `{"action":"close_book","listing","in_rollup"}`
  - `slice`: `{"action":"slice","qty","usdc"}` (token atoms sold, USDC atoms received). `usdc` is what the slice's own confirmed transaction says the mandate's USDC vault gained (`meta.postTokenBalances` less `preTokenBalances`), which is also what the program added to the mandate's proceeds. It is `null` when the agent could not read that transaction within about five seconds of confirming it; the row's `text` then says "proceeds not read yet", and the report takes the figure from the chain. Rows written by a build older than this change can hold a `usdc` that is too low (one on the hosted instance holds 0): there the agent compared two balance reads, and the second was answered from before the swap.
  - `wait`: `{"action":"wait","why":{"why":"<code>", ...}}`. When the code is `no_market_data` because a measurement failed, there is also `"detail":"<one sentence>"` (`"the RPC is rate limiting the agent (HTTP 429)"` or `"the token's market could not be read"`); otherwise `detail` is left out. While the RPC rate limits, the agent goes on with its last measurement for up to 60 seconds before it waits. Codes: `no_market_data`, `no_market`, `below_minimum_size {usdc, minimum}`, `listing_cap {live, cap}`, `daily_listing_cap {made, cap}`, `sol_reserve {lamports, reserve}`, `refund_unpaid {unpaid}`, `auction_running {until}`, `commit_pending {retry_in}`, `no_slice {...}`.
  - `done`: `{"action":"done","why":{"why":"sold|expired|cancelled|closed|no_time_for_auction"}}`. Written once: it is the mandate's last row, and its reason is the one that held then (a mandate that sold out says `sold`, also after its owner closed it).
  - `failed`: `{"attempted": {"action": ...}, "retry_in": 30, "error": "<one line>"}`: the step failed and is not tried again for `retry_in` seconds (15, doubling to 900). `error` is the RPC's own message when it refused (`"sendTransaction: Transaction simulation failed: Error processing Instruction 1: custom program error: 0x7011 (StaleRef)"`), else the first line of what went wrong, at most 300 characters; a custom program error is followed by its name in brackets when it is one of the program's or the kit's (`kit AddressTaken`). The same line is in `text` after "because". Like the rest of a `failed` row's `output`, it is gone after 24 hours.

### `GET /mandates/{mandate}/decisions` (token)

`{"decisions": [ Decision ]}`, that mandate's rows, **oldest first**. An unknown mandate gives an empty list.

### `GET /mandates/{mandate}/report` (token)

`400` when `{mandate}` is not an address, `404` when the program has no such mandate, `502` when the chain could not be read.

```json
{"report": {
  "qty_total": 5000000000, "qty_sold": 5000000000, "proceeds": 50100,
  "sold_in_auction": 4000000000, "sold_in_slices": 1000000000,
  "achieved_px": 10020, "dump_px": 9980, "dump_qty": 5000000000, "difference_bps": 40,
  "fills": [{"ts": 1797243000, "kind": "auction", "qty": 4000000000, "usdc": 40100, "tx_sig": "<signature>", "source": "log"}],
  "line": [[1797242000, 10038], [1797242060, 10040]],
  "note": "The dump estimate assumes ..."
}}
```

- `achieved_px`, `dump_px`, `dump_qty`, `difference_bps` are `null` when unknown (nothing sold yet; estimate older than 24 hours).
- `fills[].kind` is `auction` or `slice`.
- `fills[].source` says where that fill's `usdc` comes from. `chain`: the change of the mandate's USDC vault in the fill's own transaction, read with `getTransaction` (once, then kept for 24 hours with the trail's entries; at most 8 new ones per request). `log`: the figure in the agent's decision row. A slice is `chain` as soon as its transaction has been read, whatever its row says, so a row logged with a wrong or missing amount does not break the totals; until then it is `log`, and a slice whose row holds no amount (`usdc: null`) is left out of `fills` until the chain has been read (ask again): it is never listed as 0. An auction is always `log`: its row holds the listing account's own count of the proceeds, which is what the program added to the mandate's.
- `sold_in_slices` is the quantity of every slice that landed, listed in `fills` or not; `sold_in_auction` is the rest of `qty_sold`.
- `line` is new: `[ts, mid_px]` pairs, oldest first, at most 240 points, the token's measured pool price from the mandate's first decision to its last (or to now while it is live). `[]` when nothing was sampled.

### `GET /mandates/{mandate}/trail` (token)

Built from chain reads only: `getSignaturesForAddress` for the mandate, each of its listings and each listing's book, then `getTransaction` for each signature, decoded here. `400` when `{mandate}` is not an address, `404` when the program has no such mandate, `502` when the chain could not be read at all (a rate limit included).

Each transaction is read from the RPC once and remembered. One request reads at most 8 new ones, half a second apart (so it can take about 4 seconds), and reports the rest in `pending`: **while `pending` is above 0, ask again** (every few seconds) and the trail fills in. A whole trail (`pending` 0) is served from memory for 15 seconds.

```json
{
  "mandate": "<mandate address>",
  "read_at": 1797243000,
  "truncated": false,
  "pending": 0,
  "trail": [
    {
      "signature": "<signature>",
      "slot": 532937029,
      "block_time": 1797242000,
      "signer": "<fee payer address>",
      "ok": true,
      "actions": ["settle"],
      "vault_usdc_change": null
    }
  ]
}
```

- `trail` is oldest first, one entry per transaction, each signature once.
- `signer` is the transaction's fee payer (its first signer). Label it by comparing with the mandate's owner, `/status.addresses.agent.address`, the house address, or else bidder/other.
- `ok`: the transaction succeeded on chain. Failed ones are listed with `ok: false`.
- `actions`: the Broker instructions in the transaction, top level, in order, by name: `init_config`, `set_config`, `create_mandate`, `cancel_mandate`, `close_mandate`, `list_block`, `delegate_listing`, `init_ref`, `post_ref`, `open_auction`, `place_bid`, `clear`, `settle`, `claim_refund`, `withdraw_listing`, `slice_swap`, `close_book`, `reveal_bid`; an opcode this build does not know is `unknown_<n>`. Transactions that touch the accounts without a Broker instruction (a plain token transfer into a vault) have `actions: []`.
- `block_time` is `null` when the RPC does not have it.
- `vault_usdc_change`: what the transaction changed the mandate's USDC vault by, in atoms, signed: the vault's balance after less its balance before, both from the transaction's own record. Positive for a slice (its proceeds) and for `withdraw_listing` (what the auction brought in), negative for `close_mandate` (the payout). `null` when the transaction does not touch the vault.
- `truncated`: more than 60 transactions were found and only the latest 60 are listed.
- `pending`: transactions found on chain and not in `trail` yet. They are missing from `trail`, wherever they belong in it, until a later request has read them.
- `read_at`: when this answer was built (up to 15 seconds ago).

### `POST /parse` (token)

Unchanged. Body `{"text","mint","decimals"}`. This build runs without a language model, so the answer is `503 {"error":"no language model is configured; fill the form by hand"}`.

## House (`BROKER_BUYER_API_ADDR`)

### `GET /healthz` (open)

`200`, body `ok`.

### `GET /status` (open)

`last_tick_at` and `bids_open` come from memory. What each address holds is read from the chain when asked, at most once a minute, so a balance can be up to 60 seconds old (also right after a kit).

```json
{
  "role": "house",
  "program": "<address>",
  "cluster": "devnet",
  "mode": "local",
  "build_sha": "unknown",
  "usdc_mint": "<mint>",
  "addresses": {
    "house":  {"address": "<address>", "lamports": 500000000, "low_sol": false, "usdc_atoms": 20000000,
               "tokens": [{"mint": "<mint>", "symbol": "devSAMO", "atoms": 0}]},
    "faucet": {"address": "<address>", "lamports": 300000000, "low_sol": false, "usdc_atoms": 4000000,
               "tokens": [{"mint": "<mint>", "symbol": "devSAMO", "atoms": 250000000000}]}
  },
  "low_sol": false,
  "last_tick_at": 1797243000,
  "tick_seconds": 5,
  "house": {"agent": "<address>", "resale": false, "inventory_cap": 100000000000, "bids_open": 0},
  "faucet": {
    "token_mint": "<mint>",
    "token_symbol": "devSAMO",
    "kit": {"sol_lamports": 4000000, "token_atoms": 5000000000, "usdc_atoms": 80000},
    "kits": {
      "per_day":  {"cap": 8, "used": 1, "resets_at": 1797292800},
      "per_hour": {"cap": 2, "used": 1},
      "total": 12
    },
    "available": true,
    "unavailable": null
  }
}
```

- `addresses.faucet` and `faucet` are `null` when the process has no faucet key.
- `tokens` lists the balance of each market in `BROKER_MARKETS_JSON` (for the faucet: only the kit's token); `[]` when no market is configured. `lamports`, `usdc_atoms` and `atoms` are `null` when the chain could not be read; a token account that does not exist reads as `0`.
- `low_sol`: house under 20,000,000 lamports; faucet under 50,000,000. Top-level `low_sol` is true when either is.
- `house.agent`: `HOUSE_AGENT`. The house bids only on listings of mandates whose agent is this address. `house.resale`: whether it opens a mandate to sell what it wins (`HOUSE_RESALE`; hosted: false, it keeps what it wins). `house.bids_open`: bids placed and not yet finished.
- `faucet.kits.per_day` counts kits since 00:00 UTC (`resets_at` is the next one), `per_hour` the last 3,600 seconds, `total` every address ever served.
- `last_tick_at` is `null` before the first look at the listings.
- `faucet.available` is false when a kit would be refused for everyone right now; `faucet.unavailable` is then the sentence `/faucet` would answer (cap reached, or the faucet is short of SOL or tokens).
- `--role buyer` (local test buyers) answers the same shape with `"role":"buyer"`, `addresses` keyed `buyer_0`, `buyer_1`, ..., and `house` and `faucet` both `null`.

### `POST /faucet` (token)

Body `{"address": "<wallet address>"}`. One transaction, signed and paid by the faucet key: creates the address's token account for the kit token and for the quote token if missing, transfers `kit.token_atoms` and `kit.usdc_atoms` from the faucet's own token accounts, and `kit.sol_lamports`. One kit per address, ever.

| Status | Body | When |
| --- | --- | --- |
| `200` | `{"signature":"<signature>","address":"<address>","kit":{"sol_lamports","token_mint","token_atoms","usdc_mint","usdc_atoms"}}` | Confirmed on chain |
| `400` | `{"error","reason":"bad_address"}` | Not a 32-byte base58 address, or it is the faucet or house itself |
| `401` | `{"error":"unauthorised"}` | No or wrong service token |
| `429` | `{"error","reason":"already_served"}` | The address had a kit before |
| `429` | `{"error","reason":"hourly_cap","retry_at":<unix>}` | `FAUCET_KITS_PER_HOUR` kits in the last hour |
| `429` | `{"error","reason":"daily_cap","retry_at":<unix>}` | `FAUCET_KITS_PER_DAY` kits since 00:00 UTC |
| `502` | `{"error","reason":"send_refused"}` | The RPC refused the transaction in simulation, or it failed on chain. Nothing was delivered and the kit is not counted: the address may ask again |
| `503` | `{"error","reason":"low_sol"}` | The faucet holds under 20,000,000 lamports |
| `503` | `{"error","reason":"low_tokens"}` | The faucet holds under one kit of the kit token or of the quote token |
| `503` | `{"error","reason":"not_configured"}` | The process has no faucet key or no market |
| `504` | `{"error","reason":"unconfirmed","signature":"<signature>"}` | Sent, and not confirmed in 45 seconds. It may still land, so the kit stays counted |
| `500` | `{"error","reason":"internal"}` | The faucet could not read or write its own records |

`error` is always a sentence fit to show a visitor. A place is reserved (in SQLite, in one transaction) before anything is sent, so two requests at once cannot both take the last one; it is given back when nothing was delivered. A repeat address or a full hour or day is refused without any RPC call. `200` can take up to 45 seconds (it waits for the confirmation).

## Environment

Names and defaults. "Required" means the process refuses to start without it.

### Every role

| Name | Default | Meaning |
| --- | --- | --- |
| `BROKER_PROGRAM_ID` | required | The Broker program |
| `L1_RPC_URL` | required | Solana JSON-RPC for reads and sends. Every send is simulated first (preflight on) |
| `L1_RPC_FALLBACK_URL` | unset | A send the first RPC refuses is tried once here |
| `TEE_RPC_URL` | unset | Rollup mode only |
| `BROKER_DB` | `broker.sqlite` | SQLite file. Seller: decisions, listing counts, price samples. House: bid openings, faucet kits. Must survive restarts; one file per process |
| `WORKER_SERVICE_TOKEN` | seller: required; house: unset means `/faucet` refuses everyone | The token of the *token* routes |
| `BROKER_MARKETS_JSON` | seller with `BROKER_VENUE=orca`: required; house: optional | `[{"mint","symbol","name","pool"}]`. The first entry is the faucet's kit token |
| `RUST_LOG` | `info` | Log filter |
| `BROKER_BUILD_SHA` | `unknown` | **Build time**, not run time: set it in the environment of `cargo build` |

### Seller

| Name | Default | Meaning |
| --- | --- | --- |
| `AGENT_KEYPAIR_FILE` or `AGENT_KEYPAIR_JSON` | one required (unless a Privy wallet is configured) | The agent key. A file must not be readable by group or others. Both set is an error |
| `REPORTER_KEYPAIR_FILE` or `REPORTER_KEYPAIR_JSON` | unset: no reference is posted, so no auction opens | The reporter key (the config's reporter) |
| `BROKER_VENUE` | required on a single ledger | `orca` or `fixture` |
| `BROKER_API_ADDR` | `127.0.0.1:8790` | Listen address |
| `SELLER_MAX_LIVE_LISTINGS` | `6` | Listings out at once |
| `SELLER_LISTINGS_PER_DAY` | `20` | Listings made per UTC day |
| `SELLER_MIN_MANDATE_USDC_ATOMS` | `50000` | A mandate worth less than this at its own floor is left alone |
| `BROKER_MIN_SOL_LAMPORTS` | `50000000` | The agent's reserve: at or under it, only winding down is paid for. The default holds in local runs too: fund the agent above 0.05 SOL there, or set `0` |

Unchanged and not used by the hosted unit: `PRIVY_*`, `WORKER_URL`, `JUPITER_API_URL`, `JUPITER_API_KEY`, `BROKER_MAX_TOKENS`, `PAYER_FLOOR_SOL`, `PAYER_TOPUP_SOL`, and the model variables.

### House (and its faucet)

| Name | Default | Meaning |
| --- | --- | --- |
| `HOUSE_KEYPAIR_FILE` or `HOUSE_KEYPAIR_JSON` | one required | The house key |
| `HOUSE_AGENT` | required | The hosted seller's agent address. The house bids only on its listings |
| `HOUSE_INVENTORY_CAP` | required | Token atoms per mint the house will hold, pending bids included |
| `HOUSE_RESALE` | `1` | `1`: open a mandate to sell what it wins. `0` (hosted): keep it |
| `BROKER_BUYER_API_ADDR` | unset: no HTTP server | Listen address |
| `BROKER_BIDDER_TICK_SECS` | `5` | Seconds between two looks at the listings (hosted: 15) |
| `FAUCET_KEYPAIR_FILE` or `FAUCET_KEYPAIR_JSON` | unset: no faucet | The faucet key |
| `FAUCET_SOL_LAMPORTS` | `4000000` | SOL in a kit |
| `FAUCET_TOKEN_ATOMS` | `5000000000` | Kit token atoms in a kit (5 devSAMO) |
| `FAUCET_USDC_ATOMS` | `80000` | Quote token atoms in a kit (0.08 devUSDC) |
| `FAUCET_KITS_PER_DAY` | `8` | Kits per UTC day |
| `FAUCET_KITS_PER_HOUR` | `2` | Kits per rolling hour |

`--role buyer` reads `BUYER_KEYPAIRS_JSON` as before.
