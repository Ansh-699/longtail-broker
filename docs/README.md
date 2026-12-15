# Broker docs

Broker sells a block of a thin token without dumping it into the pool. The owner signs one mandate that names a hosted agent and sets four limits: a minimum price, a largest slice, a minimum gap between slices and a deadline. The agent first offers the whole block in a sealed-bid auction, then works whatever is left through Orca Whirlpools on Solana devnet, in slices. The program checks every slice after the swap. Every action is a devnet transaction a visitor can open in the explorer.

Every sale runs on Solana devnet with test tokens. The quote token is devUSDC, Orca's devnet test dollar, not Circle USDC. One page, the planner, applies the same selling rules to CoinGecko's live onchain pool data for JUP and PRCL on Solana mainnet, as a plan only: it signs nothing. The agent follows written rules (`agent/src/rules.rs`). No language model writes or decides anything in this build, and the site labels every sentence from the agent "Rule text".

This page is the map. The facts behind it, with dates and counts, are in the root [README](../README.md), "Deployed state" and "What is verified and what is not".

| Live | Where |
| --- | --- |
| Site | <https://broker.ansht.in> |
| Planner on mainnet data | <https://broker.ansht.in/plan> |
| Seller agent status | <https://broker.ansht.in/v1/agent/status> |
| House agent and faucet status | <https://broker.ansht.in/v1/house/status> |
| Heartbeat (the Worker's cron) | <https://broker.ansht.in/v1/heartbeat> |
| Program on devnet | [`7GCzW4qVR6PHfD5h7SeNJN7qcseaVPBnc12ER7FPM55D`](https://explorer.solana.com/address/7GCzW4qVR6PHfD5h7SeNJN7qcseaVPBnc12ER7FPM55D?cluster=devnet) |
| Public source | <https://github.com/Ansh-699/longtail-broker> |

## System overview

The browser talks only to its own origin. The Worker serves the static pages, forwards a short list of devnet RPC reads and only those transactions that call Broker, proxies the two agents on the VM, and serves the planner's CoinGecko reading. The agents sign their own transactions on devnet. The program calls Orca's Whirlpool program for a slice.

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

| Piece | What it is | Code |
| --- | --- | --- |
| Site | Next.js 16 app exported as static files: `/`, `/new`, `/plan`, `/m`, `/m/report` and this page, `/docs` | `web/` |
| Worker | `longtail-broker` on `broker.ansht.in`. Runs only for `/rpc` and `/v1/*`. Holds no key that can sign | `deploy/cloudflare/worker.mjs`, `worker/src` |
| Seller agent | Rust, `broker-agent --role seller`. Lists, opens, clears, settles, slices, and posts the reference with the reporter key | `agent/src` (`seller.rs`, `runner.rs`, `rules.rs`, `orca.rs`) |
| House agent and faucet | Rust, `broker-agent --role house`. Bids on the hosted seller's listings, reveals, and sends starter kits | `agent/src` (`bidder.rs`, `house_api.rs`, `faucet.rs`) |
| Program | Pinocchio, `no_std`, built on rollup-kit. On devnet it runs on a single ledger: `Config.validator` is all zeros and no MagicBlock call is made | `programs/broker` |
| Client | TypeScript instruction builders, PDAs and account readers | `clients/broker` |

## End to end

### A sale, as the owner sees it

The owner signs three kinds of transaction in the browser: create, cancel and close. Everything between them is the agents' work, and each step lands as its own devnet transaction.

```mermaid
sequenceDiagram
  autonumber
  actor Owner as Owner wallet
  participant Site as Site and Worker
  participant Faucet as House faucet
  participant Prog as Broker program
  participant Seller as Seller agent
  participant House as House agent
  participant Orca as Orca Whirlpool
  Owner->>Site: Connect a Wallet Standard wallet on devnet
  opt The wallet holds nothing
    Site->>Faucet: POST /v1/faucet
    Faucet->>Owner: Starter kit, 0.004 SOL, 5 devSAMO, 0.08 devUSDC
  end
  Owner->>Prog: create_mandate, signed once, sent through /rpc
  Note over Prog: The tokens move into the mandate's vault
  Seller->>Prog: list_block, the whole remainder as one block
  Seller->>Prog: post_ref with the reporter key, then open_auction
  House->>Prog: place_bid, a hash plus a lock in escrow
  House->>Prog: reveal_bid, after the bid deadline
  Seller->>Prog: clear, settle, claim_refund, withdraw_listing, close_book
  alt Tokens left and the pool shows net buying
    Seller->>Prog: slice_swap
    Prog->>Orca: swap, the mandate account signs for its vaults
    Prog->>Prog: check both vaults after the swap
  else No net buying
    Seller-->>Site: a wait row that gives the reason
  end
  Site->>Seller: GET decisions, report and trail for the mandate
  Owner->>Prog: close_mandate
  Prog->>Owner: unsold tokens and proceeds
```

1. **Connect.** Any Wallet Standard wallet (Phantom, Solflare, Backpack) switched to devnet. An empty wallet takes one starter kit from the faucet: 0.004 SOL, 5 devSAMO and 0.08 devUSDC in one transaction. One kit per address, at most 8 a day and 2 an hour.
2. **Set the limits and sign once.** On "New mandate" the owner picks devSAMO or devTMAC and sets the quantity, the floor price, the deadline, the largest slice and the minimum gap. One signature moves the tokens into the mandate's vault and names the hosted agent.
3. **Watch the agent work.** The mandate page shows each step with its rule, its inputs and its transaction. The site has no bid form: the hosted house agent bids on the seller agent's auctions, and anyone can bid with the program's client (`clients/broker`).
4. **Read the report, cancel or close.** The report compares the achieved price with the estimate for selling at once and lists "Every transaction, read from Solana". The owner can cancel at any time and closes the mandate to get the unsold tokens and the proceeds back.

### The data path

Two separate paths. CoinGecko's mainnet data feeds the planner page and nothing else. Execution on devnet is priced from the Orca pool itself, which the seller agent reads on chain. The hosted instance has no rollup in either path.

```mermaid
sequenceDiagram
  participant CG as CoinGecko onchain API
  participant W as Worker /v1/market
  participant P as Planner page /plan
  participant Pool as Orca pool on devnet
  participant S as Seller agent
  participant Prog as Broker program
  Note over CG,P: Mainnet data, a plan only, nothing is signed
  P->>W: GET /v1/market?symbol=JUP or PRCL, every 60 s
  alt An answer under 90 s old in this location
    W-->>P: the cached reading
  else
    W->>CG: pools/multi for the 4 allowlisted pools
    CG-->>W: liquidity, price, fee, 5 minute net buying
    W-->>P: rToken, rUsdc, feeBps, midPx, flow, asOf, attribution
  end
  P->>P: dump estimate, reserve, first slice, pace
  Note over Pool,Prog: Devnet execution, priced from the pool
  S->>Pool: read the Whirlpool account and the last 300 s of its transactions
  S->>Prog: post_ref, price, reserves and fee on the reference board
  S->>Prog: open_auction, reserve is max(min_px, dump_px(block))
  S->>Prog: slice_swap when a slice passes every rule
  Prog->>Pool: swap through the Whirlpool program
```

The seller agent decodes the token's Whirlpool account and takes the virtual reserves at the current price as one constant-product pool with the pool's fee. That gives the reference price it posts, the price for selling the whole block at once, and a slice's impact. Net buying is read from the pool's own transactions of the last 300 seconds. A slice's quote is the Whirlpool program's own arithmetic walked over the pool's ticks (`agent/src/walk.rs`), not the constant-product estimate.

## On chain

### Addresses

All on Solana devnet.

| What | Address |
| --- | --- |
| Broker program | [`7GCzW4qVR6PHfD5h7SeNJN7qcseaVPBnc12ER7FPM55D`](https://explorer.solana.com/address/7GCzW4qVR6PHfD5h7SeNJN7qcseaVPBnc12ER7FPM55D?cluster=devnet) |
| Upgrade authority | [`A5sV4PkkVM4gm3rejACvKFgxEMmj8ouGsffSKT5qYVc8`](https://explorer.solana.com/address/A5sV4PkkVM4gm3rejACvKFgxEMmj8ouGsffSKT5qYVc8?cluster=devnet) |
| `Config` | [`9eaKSPaLU2achjKrDRsY4U2JsRwdRHY7GHh9VToHtMiG`](https://explorer.solana.com/address/9eaKSPaLU2achjKrDRsY4U2JsRwdRHY7GHh9VToHtMiG?cluster=devnet) |
| Reference board | [`287w26EZsDjk6TZ9HcRT9DfZMyyaM7Yz9VzygFJR8SQm`](https://explorer.solana.com/address/287w26EZsDjk6TZ9HcRT9DfZMyyaM7Yz9VzygFJR8SQm?cluster=devnet) |
| Seller agent key | [`8CPqCujbKYWaTHsjNnaksVMVTasUq2sH2UJmbYj3rWR9`](https://explorer.solana.com/address/8CPqCujbKYWaTHsjNnaksVMVTasUq2sH2UJmbYj3rWR9?cluster=devnet) |
| Reporter key | [`44wXCkXuELA56g8ReCo4i7DYd8kgrUSGeDMAQ99nnaLr`](https://explorer.solana.com/address/44wXCkXuELA56g8ReCo4i7DYd8kgrUSGeDMAQ99nnaLr?cluster=devnet) |
| House agent key | [`5VS7YyccNvGKEWpr6K7RuXCEXmUmqpZcv3q6tPfLHnQB`](https://explorer.solana.com/address/5VS7YyccNvGKEWpr6K7RuXCEXmUmqpZcv3q6tPfLHnQB?cluster=devnet) |
| Faucet key | [`9BfZ5TdTDt97WYo1gE7ZANY8YRtzHekSTFF3faLfqpXm`](https://explorer.solana.com/address/9BfZ5TdTDt97WYo1gE7ZANY8YRtzHekSTFF3faLfqpXm?cluster=devnet) |
| Quote token, devUSDC (Orca's devnet test dollar) | `BRjpCHtyQLNCo8gqRUr8jtdAj5AjPYQaoqbvcZiHok1k` |
| Swap program, Orca Whirlpool | `whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc` |
| devSAMO mint and its devUSDC pool | `Jd4M8bfJG3sAkd82RsGWyEXoaBXQP7njFzBwEaCTuDa`, pool [`EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4`](https://explorer.solana.com/address/EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4?cluster=devnet) |
| devTMAC mint and its devUSDC pool | `Afn8YB1p4NsoZeS5XJBZ18LTfEy5NFPwN46wapZcBQr6`, pool `H3xhLrSEyDFm6jjG42QezbvhSxF5YHW75VdGUnqeEg5y` |

### Accounts

Prices are USDC atoms per 1e9 token atoms (`PX_SCALE`). Rent is the cluster's figure for each size, asked on 14 Dec 2026.

| Account | Seeds | Bytes | Devnet rent (lamports) | Holds |
| --- | --- | --- | --- | --- |
| `Config` | `"config"` | 256 | 988,800 | the admin, the reporter, the quote mint, the one allowed swap program, the bid mode and the reveal window |
| `Mandate` | `"mandate", owner, id u64` | 256 | 988,800 | the owner, the agent's key, the four limits and the running totals |
| two vaults | `"vault", mandate, mint` | 165 each | 754,475 each | the tokens for sale and the proceeds, owned by the mandate account |
| `Listing` | `"listing", mandate, n u32` | 240 | 947,600 | one block sale and its outcome |
| `Book` | `"book", listing` | 1,688 | 4,676,200 | the reserve and up to 16 bids |
| block, proceeds, escrow | `"block"`, `"proceeds"`, `"escrow"` with the listing | 165 each | 754,475 each | the block on sale, the winner's payment, every bid's lock |
| `RefBoard` | `"ref", nonce` | 1,424 | 3,996,400 | price, pool reserves and fee for each token, posted by the reporter |

### Instructions

| Signer | Instructions | What they do |
| --- | --- | --- |
| Admin | `init_config`, `set_config` | `init_config` sets the reporter, the quote mint, the allowed swap program, the bid mode and the reveal window. `set_config` can pause new exposure and change the reporter, the swap program and the bid mode, never the quote mint |
| Owner | `create_mandate`, `cancel_mandate`, `close_mandate` | Fund the mandate's vault and name the agent; stop it at any time; take both vaults back (anyone may close after the deadline) |
| Agent | `list_block`, `open_auction`, `slice_swap` | List the remainder as one block; open the auction with its reserve; sell one slice through the allowed swap program |
| Reporter | `init_ref`, `post_ref` | Make the reference board; post a pool's price, reserves and fee |
| Bidder | `place_bid`, and `reveal_bid` by anyone who holds the opening | A hash plus a lock in escrow; the opening between the deadline and the end of the reveal window |
| Anyone | `clear`, `settle`, `claim_refund`, `withdraw_listing`, `close_book` | Every destination is derived from the accounts and none is passed in |

```
dump_px(q) = r_usdc*q/(r_token+q) * (10000-fee_bps)/10000 * PX_SCALE / q     (each division rounded down)
clear:   best = highest px >= reserve, earliest wins ties; clear_qty = min(best.qty, block_qty)
slice:   vault_t fell by exactly qty  and  vault_usdc rose by >= qty*min_px/PX_SCALE  and  no delegate or new authority on either vault
```

What the program enforces whatever the agent does: the minimum price, the largest slice, the gap, the deadline, the one allowed swap program, and that payments go only to accounts derived from the mandate, the listing and the bidder. The agent key cannot send funds anywhere else.

### States

A mandate moves through five states (`programs/broker/src/state.rs`). `close_mandate` is refused while a block is out at auction.

```mermaid
stateDiagram-v2
  [*] --> Open: create_mandate
  Open --> Listed: list_block
  Listed --> Working: withdraw_listing
  Working --> Listed: list_block again
  Working --> Working: slice_swap
  Open --> Cancelled: cancel_mandate
  Listed --> Cancelled: cancel_mandate
  Working --> Cancelled: cancel_mandate
  Open --> Closed: close_mandate
  Working --> Closed: close_mandate
  Cancelled --> Closed: close_mandate, once no block is out
  Closed --> [*]
```

A listing has four. `clear` takes no signer: it picks the highest revealed price at or above the reserve, the earliest first, and a cancelled or expired mandate clears as unsold. The agent runs at most three auctions per mandate.

```mermaid
stateDiagram-v2
  state "Open" as ListingOpen
  [*] --> ListingOpen: list_block
  ListingOpen --> Cleared: clear, a bid at or above the reserve
  ListingOpen --> Unsold: clear, no such bid, or the mandate ended
  Cleared --> Settled: settle
  Unsold --> Settled: settle
  Unsold --> [*]: withdraw_listing
  Settled --> [*]: withdraw_listing, then close_book
```

The program also has a rollup mode on a MagicBlock private rollup, with private bids. It is disabled: normal builds with a real program ID refuse private custody, because the current ephemeral token program can leave balances frozen. The root README's "The private rollup path" is the record of that work, all of it on a local rollup.

## CoinGecko usage

| Endpoint | Cadence | What it drives |
| --- | --- | --- |
| `/onchain/networks/solana/pools/multi/{pools}?include_composition=true&include_volume_breakdown=true`, one call for three allowlisted JUP/USDC pools and one Orca PRCL/USDC pool | On demand. One answer is reused for up to 90 seconds per Cloudflare location, so a location makes about one call every 90 seconds while visitors ask and none while nobody asks. After a failed call an isolate waits 20 seconds | The planner, `/plan`, and its panel on the overview: what selling the block at once would return, the auction's reserve (the higher of the floor and that price), the first slice (the cap, a tenth of five-minute net buying, the 50 bps impact limit and the floor, with the one that decides marked), and how many slices the block needs |

* **Model.** For each token the pools are seen as one constant-product pool at the pools' own price, weighted by the USDC on their other side. A dollar counts as one USDC, and a pool that states no fee counts as 30 bps.
* **Freshness.** An observation 180 seconds old or older is refused with 503, and so is a token whose pools disagree by more than 5%. The planner asks again every 60 seconds and shows no plan from a reading 180 seconds old or older.
* **Not execution.** No CoinGecko data reaches an agent decision in this build. The seller agent prices devnet sales from the Orca pool on chain. `agent/src/runner.rs` and `agent/src/depth.rs` keep the reader the agent used before the Orca venue, selected only in rollup mode, which deployable builds refuse.
* **Attribution.** "Data by CoinGecko API" (linked to <https://www.coingecko.com/en/api>) and "On-chain data provided by GeckoTerminal" (linked to <https://www.geckoterminal.com>) are in the footer of every page, beside the reading and under the plan on `/plan`, beside the overview's panel, and in the `attribution` field of `/v1/market`. `web/features/attribution.test.ts` and `scripts/smoke-web.sh` check them.
* **The key** is a Worker secret, `COINGECKO_API_KEY`, and is in no client file. CI greps the built site for it.

## Off-chain services

| Service | What it does | Where it runs | Status route |
| --- | --- | --- | --- |
| Seller agent | Ticks every 15 s. Reads the Orca pools on chain, lists, posts the reference with the reporter key, opens, clears, settles, refunds, withdraws, closes the book and slices. Keeps an SQLite decision log and builds each mandate's report and transaction trail from chain reads | systemd unit `longtail-broker-seller` on a VM, loopback port 8803, behind Caddy at `https://api.ansht.in/broker/` | `GET /v1/agent/status` on the site; `/healthz` and `/status` on the agent |
| House agent | Bids on the hosted seller's listings at what the pool would pay for the whole block at once plus 0.5%, saves each sealed bid's opening encrypted before it commits, reveals in the window, keeps what it wins (`HOUSE_RESALE=0`) | systemd unit `longtail-broker-buyer`, loopback port 8804, behind Caddy at `https://api.ansht.in/broker/house/` | `GET /v1/house/status` |
| Faucet | The house process. One starter kit per address, with hourly and daily caps counted in SQLite before anything is sent | Same unit as the house | `POST /v1/faucet`; its balances are in `/v1/house/status` |
| Worker | Static pages, `/rpc`, the `/v1/*` proxy, `/v1/market`, and a cron that reads both `/status` routes every five minutes and keeps the last 12 rows in KV | Cloudflare, Worker `longtail-broker` on `broker.ansht.in` | `GET /v1/heartbeat` |

The agent's spending is capped because anyone can name it in a mandate: at most 6 listings out and 20 a day, a mandate worth less than its minimum size at its floor is left alone, and below its SOL reserve it only winds down what is already listed. The routes and fields are in [`agent/API.md`](../agent/API.md) and [`worker/CONTRACT.md`](../worker/CONTRACT.md).

## Guards and failure modes

```mermaid
flowchart LR
  Need["A page or the agent needs data or a step"] --> Which{"Which part?"}
  Which -->|"Planner"| M1{"Reading 180 s old or older, or pools apart by more than 5%?"}
  M1 -->|"yes"| M2["/v1/market answers 503 and the page shows no plan"]
  M1 -->|"no"| M3["Plan shown, marked mainnet data and plan only"]
  Which -->|"New mandate"| N1{"Agent ticked in the last 60 s and serves this program?"}
  N1 -->|"no"| N2["The site does not build the mandate and says which check failed"]
  N1 -->|"yes"| N3["The owner signs create_mandate"]
  Which -->|"Agent step"| A1{"Simulation passes and the transaction is confirmed?"}
  A1 -->|"no"| A2["Failed row with the error, tried again after 15 s, doubling to 15 min"]
  A1 -->|"yes"| A3["Row logged with its transaction"]
  Which -->|"Slice"| S1{"Net buying in 300 s, impact at most 50 bps, quote less 1% clears the floor?"}
  S1 -->|"no"| S2["Wait row with the reason"]
  S1 -->|"yes"| S3["slice_swap, then the program checks both vaults"]
  Which -->|"A VM service is down"| V1["Worker answers 502 naming the agent, the heartbeat marks it down"]
  Which -->|"Devnet RPC fails"| R1["Worker tries the fallback RPC, then answers 502"]
```

| When | What happens |
| --- | --- |
| The CoinGecko reading is 180 s old or older, or the pools disagree by more than 5% | `/v1/market` answers 503. The planner shows no plan and says why |
| The seller agent has not ticked in the last 60 s | The site does not build a mandate, so a visitor cannot lock tokens that nobody works |
| A mandate is worth less at its floor than the agent's minimum | The site refuses it with both numbers. The hosted agent would leave it alone |
| A pool measurement is older than 120 s | The site does not price from it |
| The public devnet RPC rate limits the agent's reads | The agent goes on with its last measurement for up to 60 s, then waits and says so in its `wait` row |
| A step fails in simulation or is not confirmed | A `failed` row with the first line of the error, and a retry after 15 s, doubling to 15 minutes, per mandate and kind of step |
| No net buying in the last five minutes | No slice. A `wait` row gives the reason |
| A VM service is down | The Worker answers `502` and names the agent. The cron's heartbeat keeps an hour of rows and a "down since" time |
| The first devnet RPC fails, times out or answers 429 or 5xx | The Worker asks the fallback RPC, and answers `502` when neither answers |
| The agent's SOL is at its reserve | It lists and sells nothing new and only winds down |
| The report and the mandate account disagree | The page shows the account's totals, both figures and their difference. The price comparison rests on the account, never on the logged fills |
| A transaction does not call Broker | `/rpc` refuses it with `403` |

There is no pause switch in use: no script sends `set_config`. Stopping the two units is the only stop. An owner can always cancel and close.

## Deployment and configuration

```mermaid
flowchart TB
  User["Browser"] -->|"https://broker.ansht.in"| Edge["Cloudflare custom domain"]
  Edge -->|"every other path"| Static["Static assets from deploy/cloudflare/public"]
  Edge -->|"run_worker_first: /rpc and /v1/*"| Worker["Worker longtail-broker: per-IP rate limits, KV heartbeat, cron every 5 minutes"]
  Worker -->|"SOLANA_RPC_URL, then the fallback"| RPCs["Devnet RPC: rpc.magicblock.app/devnet, api.devnet.solana.com"]
  Worker -->|"/v1/market"| CG["CoinGecko onchain API"]
  Worker -->|"BROKER_API_URL, BROKER_HOUSE_API_URL"| Caddy["Caddy on the VM, api.ansht.in"]
  subgraph VM["VM"]
    Caddy -->|"/broker/*"| SellerU["longtail-broker-seller, role seller, port 8803"]
    Caddy -->|"/broker/house/*"| Buyer["longtail-broker-buyer, role house, port 8804"]
    SellerU --- DB1[("seller.sqlite")]
    Buyer --- DB2[("buyer.sqlite")]
  end
  SellerU -->|"L1_RPC_URL"| RPCs
  Buyer -->|"L1_RPC_URL"| RPCs
```

[`.env.example`](../.env.example) names every variable, grouped by process, with no values. The main ones:

| Process | Variables | Purpose |
| --- | --- | --- |
| Program build | `BROKER_PROGRAM_ID` | The address the program is built for |
| Every agent role | `L1_RPC_URL`, `L1_RPC_FALLBACK_URL`, `BROKER_DB`, `WORKER_SERVICE_TOKEN`, `BROKER_MARKETS_JSON`, `BROKER_BUILD_SHA` | RPC and its fallback, the SQLite file, the token of the token routes, the markets and their Orca pools, the build the status route reports |
| Seller | `AGENT_KEYPAIR_FILE`, `REPORTER_KEYPAIR_FILE`, `BROKER_VENUE`, `BROKER_API_ADDR`, `SELLER_MAX_LIVE_LISTINGS`, `SELLER_LISTINGS_PER_DAY`, `SELLER_MIN_MANDATE_USDC_ATOMS`, `BROKER_MIN_SOL_LAMPORTS` | Its two keys as files only their owner can read, `orca` on the hosted instance, the listen address, the spending caps |
| House and faucet | `HOUSE_KEYPAIR_FILE`, `HOUSE_AGENT`, `HOUSE_INVENTORY_CAP`, `HOUSE_RESALE`, `BROKER_BUYER_API_ADDR`, `BROKER_BIDDER_TICK_SECS`, `FAUCET_KEYPAIR_FILE`, `FAUCET_SOL_LAMPORTS`, `FAUCET_TOKEN_ATOMS`, `FAUCET_USDC_ATOMS`, `FAUCET_KITS_PER_DAY`, `FAUCET_KITS_PER_HOUR` | Its keys, the seller it bids for, its inventory cap, the kit and its caps |
| Worker, plain values | `BROKER_PROGRAM_ID`, `BROKER_API_URL`, `BROKER_HOUSE_API_URL`, `SOLANA_RPC_URL`, `SOLANA_RPC_FALLBACK_URL` | In `deploy/cloudflare/wrangler.json` under `vars` |
| Worker, secrets | `SERVICE_TOKEN`, `COINGECKO_API_KEY` | The VM's service token and the CoinGecko key, set with `wrangler secret put` |
| Web build | `NEXT_PUBLIC_BROKER_PROGRAM_ID`, `NEXT_PUBLIC_USDC_MINT`, `NEXT_PUBLIC_AGENT_ADDRESS`, `NEXT_PUBLIC_HOUSE_ADDRESS` | Public build values: the program, the quote token, the agent named in every mandate, the house for labels |

On the hosted units a key is a file only its owner can read, handed to each unit with systemd's `LoadCredential=`, and no key is in the env file (`docs/runbook.md`, "Hosted services on the VM").

**Production build and deploy** (`deploy/cloudflare/README.md`):

```sh
NEXT_PUBLIC_AGENT_ADDRESS=<seller agent address> \
NEXT_PUBLIC_HOUSE_ADDRESS=<house address> \
node deploy/cloudflare/prepare.mjs
```

```sh
export WRANGLER_SEND_METRICS=false
wrangler deploy --config deploy/cloudflare/wrangler.json --dry-run
wrangler deploy --config deploy/cloudflare/wrangler.json --keep-vars
node deploy/cloudflare/verify.mjs https://broker.ansht.in
```

The agents are built by CI (`ci.yml`, job `broker-agent-release`) and installed with `deploy/vm/install.sh`. `docs/runbook.md` has every step.

## Run it locally, tests and CI

Tools: Rust stable, the Agave toolchain, Node 24.10 or newer, pnpm 10, and Google Chrome for the browser test. Broker's path dependencies point at `../rollup-kit`.

```sh
git clone https://github.com/Ansh-699/longtail-rollup-kit.git rollup-kit
git clone https://github.com/Ansh-699/longtail-broker.git broker
git -C rollup-kit checkout "$(sed -n 's/^ *ref: //p' broker/.github/workflows/ci.yml | head -1)"
cd broker
```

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

Expected counts, from the root README: `REQUIRE_REAL_DLP=1 cargo test -p broker --features runtime-tests` 117; `pnpm test && pnpm typecheck` 161, 1 skipped; `ORCA_LIVE=1 pnpm exec vitest run clients/broker/test/orca.test.ts` 12; `bash scripts/smoke-web.sh` 6 of 6; `node scripts/browser.mjs` 45 scenes, then a signed create, cancel and close. The four addresses in the site build are those of `clients/broker/fixtures/broker.json`, which `scripts/browser.mjs` answers for.

CI: `ci.yml` runs the `program`, `agent` and `typescript` jobs and `broker-agent-release`, which builds the agent binary the VM runs. `program.yml` builds the program for one address on request. Both check out rollup-kit as a sibling directory at the pinned revision.

To regenerate the site's copy of this page and its diagrams after editing this file: `python3 scripts/docs-page.py`.

## Limits

* Everything runs on Solana devnet with test tokens. Nothing here has handled real money.
* No person with a wallet extension (Phantom, Solflare, Backpack) has run against the live site. The mandates made on the site were signed by a script's wallets in headless Chrome.
* One slice has run on devnet, in the devSAMO pool. No slice has run on the fixed agent build, and no sale of devTMAC has run on devnet.
* The house agent is the only standing bidder, and it won the whole block on every mandate made on the site. There is no bid form on the site.
* The devSAMO and devTMAC pools see little outside trading, so a visitor may see the agent wait.
* The estimate for selling at once is too high for a block that crosses a tick where liquidity ends, so the reported difference can be understated.
* The MagicBlock private rollup path is disabled, and it ran only on a local rollup. It is not safe for real money until the ephemeral token program takes the owner's signature for the calls that can freeze a listing.
* No language model is called. `agent/src/llm.rs` stays in the binary with no key set.

## Deeper docs

| Document | What it holds |
| --- | --- |
| [Root README](../README.md) | Deployed state, every devnet transaction of the four mandates, what is verified and what is not, the private rollup path |
| [Architecture](architecture.md) | Accounts, instructions and their checks, modes and custody, trust boundaries, the agent, what has run where |
| [Runbook](runbook.md) | Keys, bring up of the hosted devnet instance, watch, recover, local runs |
| [Cost](cost.md) | Rent, what one sale costs, funding, the Worker and the VM, CoinGecko calls |
| [Evidence](evidence/) | The `/decisions` and `/report` answers of two mandates, saved on 14 Dec 2026 |
| [Agent API](../agent/API.md) | The two agents' routes, fields and environment |
| [Worker contract](../worker/CONTRACT.md) | Every Worker route, limit, cache time and answer shape |
| [Cloudflare deploy](../deploy/cloudflare/README.md) | Configuration, build, content security policy, deploy and verify |
