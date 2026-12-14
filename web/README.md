# Broker web app

Next.js app router pages, exported as static files. The sale pages run on Solana devnet with test tokens; the planner page reads mainnet data from CoinGecko and signs nothing. Every page talks only to its own origin: `POST /rpc` for the chain and `/v1/*` for the two hosted agents, both served by the Worker ([`worker/CONTRACT.md`](../worker/CONTRACT.md), shapes in [`agent/API.md`](../agent/API.md)). There is no simulator in the app: when a service does not answer, the panel that needs it says which one.

| Page | File | Shows |
| --- | --- | --- |
| Overview `/` | `app/page.tsx` | the hero with its three links ("Start a sale", "See the markets", "Plan on CoinGecko mainnet data"); the connected wallet's mandates; the seller and house agents (last tick, balances, the Worker's heartbeat with a "down since" line); the devnet markets with pool links; open auctions read from the program's accounts; the latest ten agent transactions; the planner's panel ("Plan a sale on mainnet data"): the live CoinGecko reading for JUP or PRCL and a link into the planner |
| Planner `/plan` | `app/plan/page.tsx` | a plan on mainnet data, never a sale: for JUP or PRCL (`/plan?symbol=PRCL&size=60000` preselects) and a block, a floor as a percentage under the price, a slice cap and a deadline, it shows the dump estimate with its direction of error, the reserve the auction would open with, the first slice the rules would allow with each limit and the one that binds (or that the rules would wait, and why), how many slices and how long the rest would take or that it cannot finish in time, and when CoinGecko was read. First line: "Plan only. Mainnet data from CoinGecko. Nothing is signed or sent. The hosted agent executes on Solana devnet with test tokens." No wallet control, in the header or the page |
| New mandate `/new` | `app/new/page.tsx` | a token chosen from the agent's markets (`/new?mint=<address>` preselects one), pool price, virtual depth, five-minute net buying, the dump estimate and the slice preflight from the same measurement, the starter kit for an empty wallet, one Sign button |
| Mandate `/m?id=<address>` | `app/m/page.tsx` | totals, the live auction as a countdown with its bid count, the agent's decisions (each labelled "Rule text", a failed step with its cause or "Cause not recorded."), and the buttons the program would accept in the mandate's state, each with what it does to the tokens and the proceeds |
| Report `/m/report?id=<address>` | `app/m/report/page.tsx` | achieved price against the dump estimate, each fill against the pool price line, the fills the agent logged, the table "Every transaction, read from Solana", the fills as CSV |

`features/chain.ts` reads the program through `/rpc` and the agents through `/v1`, and builds the three transactions an owner signs. `features/model.ts` is everything the pages say, as pure functions. `features/plan.ts` is the planner: it runs the rule code the mandate form runs (`readForm`, `dumpNow`, `inspectSlice` from `worker/src/watch.ts`, `slicePace`) on the Worker's CoinGecko reading and holds no rule of its own beyond the reserve, `max(floor, dump price)`, which is `open_auction`'s. `features/execution.ts` checks the agent's report against the mandate account before it is shown (below). `features/wallets.ts` finds Wallet Standard wallets. `features/use-broker.ts` are the polling hooks.

## The report and the mandate account

The mandate account on Solana is the figure that counts. `reconcile` compares the agent's report with it and `readReport` decides what the page shows:

| The report | The page |
| --- | --- |
| agrees with the account | the report |
| lacks a fill for some of what was sold | the report, with "Some fills are missing from the agent's log" |
| gives other totals than the account, or its fills' devUSDC do not add up to the account's proceeds, while the mandate is open | the account's totals only, both figures, and "Checking again every 15 seconds": the report can be a step behind |
| the same after 45 seconds (three polls), or on a closed mandate | no promise. Totals that differ: the account's totals only, with both sets of totals. Fills that do not add up: the report drawn from the account's totals, with the two figures and their difference, the fills listed as logged and no fill price on the chart |
| contradicts itself (a malformed figure, a price that does not follow from its totals) | the account's totals only, and that the report is not shown |

The price comparison rests on the account's totals and the estimate made at listing, never on the fills, which is why fills that do not add up do not hide it.

## Buttons on a mandate

`mandateActions` in `features/model.ts`, by the program's rules (`programs/broker/src/mandate.rs`): close is for the owner at any time and for any wallet once the mandate has expired, never while a block is out at auction and never twice. The program accepts a cancel in every state but closed; the page offers it only where it stops something (tokens unsold, not cancelled already, not expired). A fully sold, cancelled, expired or closed mandate has no Cancel button and says why.

## What the app refuses

- A mandate is not built, so nothing reaches the wallet, unless `/v1/agent/status` read at that moment names the agent of `NEXT_PUBLIC_AGENT_ADDRESS`, serves this program, and ticked in the last 60 seconds (`createMandateInstructions`). The page says which of these failed.
- A mandate worth less at its floor than the agent's `min_mandate_usdc_atoms` is refused with both numbers: the hosted agent would leave it alone.
- A pool measurement older than 120 seconds is not priced from.
- The planner shows no plan from a CoinGecko reading 180 seconds old or older, or from an answer that is not a pool with both sides. It says which.
- Only tokens in `/v1/markets` can be sold. There is no free mint field.

## Wording

Amounts are written in devUSDC, Orca's devnet test dollar, never with a dollar sign; the dollar sign appears only on the planner page and in its panel on the overview, which is marked "Mainnet data from CoinGecko. Not used for execution." The dump estimate and the pace say which way they err. The first slice's figures are marked "modelled" and called an estimate. Every sentence from the agent is labelled "Rule text": no model writes any text in this build, and the sentence-to-form draft is not in it. Amounts are in whole tokens with the token's symbol, never in atoms. The agent's sentences written before 14 Dec 2026 count in atoms ("2002 USDC atoms"); `decisionText` rewrites those phrases exactly for display and leaves every other word alone, and the stored record under "Inputs and outcome" stays as the agent wrote it. A slice whose row was logged with another amount than its transaction paid (the report's fill for that transaction, marked `chain`) gets a line under it with both figures. Bidding from the site is not in it either: the mandate page says so.

## Build values

Set at build time; all public.

| Name | Needed | Meaning |
| --- | --- | --- |
| `NEXT_PUBLIC_BROKER_PROGRAM_ID` | yes | the Broker program on devnet |
| `NEXT_PUBLIC_USDC_MINT` | yes | the program's quote token (Orca's devUSDC) |
| `NEXT_PUBLIC_AGENT_ADDRESS` | yes | the hosted seller agent's wallet, named in every new mandate |
| `NEXT_PUBLIC_HOUSE_ADDRESS` | no | the house agent's wallet, to label its transactions in a report; without it the label comes from `/v1/house/status` |
| `NEXT_PUBLIC_PRIVY_APP_ID` | no | adds "Email login (Privy)" beside the wallets. Not verified, and the hosted site's content security policy does not allow Privy's hosts |
| `NEXT_PUBLIC_TEST_VALIDATOR` | no | leave empty. A disposable test build may pin a validator for private custody |

A build missing one of the first three renders a line naming it instead of the pages. The cluster is devnet and is not configurable.

```sh
cd web && pnpm install --frozen-lockfile
NEXT_PUBLIC_BROKER_PROGRAM_ID=… NEXT_PUBLIC_USDC_MINT=… NEXT_PUBLIC_AGENT_ADDRESS=… NEXT_PUBLIC_HOUSE_ADDRESS=… pnpm build --webpack   # writes web/out
```

`out/` is what Cloudflare serves (`deploy/cloudflare/prepare.mjs` runs this build and copies it). `next start` does not serve an export; any static file server does, with `/rpc` and `/v1` on the same origin.

## Checks

```sh
cd web && pnpm typecheck && pnpm test    # the unit tests under features/
node scripts/browser.mjs                 # from the repository root, after a build for the fixture's addresses (the script prints them)
```

`scripts/browser.mjs` is a local test: one server serves `web/out` and answers the contract's routes with canned replies and LiteSVM account bytes; a headless Chrome walks the overview (live, silent and unreachable agent), the planner (a slice allowed, too slow for the deadline, the rules waiting, no reading; no wallet control even with a wallet connected), the refused form, the starter kit, a mandate and a report at 320, 768 and 1280 px, and signs create, cancel and close through the Wallet Standard with a key made for that run. It verifies each signature and instruction. It does not prove a real wallet extension on devnet, and it sends nothing to a cluster.
