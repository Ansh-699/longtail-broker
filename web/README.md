# Broker web app

Next.js app router pages on Privy and `clients/broker`. [Run the local sale simulator](../README.md#simulate-a-sale) with no keys.

The [hosted simulator](../deploy/cloudflare/README.md) sets `NEXT_PUBLIC_BROKER_REHEARSAL=1` and `NEXT_PUBLIC_BROKER_SAME_ORIGIN=1`. It polls `GET /v1/market` for JUP/USDC or `GET /v1/market?symbol=PRCL` for PRCL/USDC. Both tokens have six decimals. The hosted home page also reads `GET /v1/watch` for the last 30 minutes of scheduled checks. Expand a decision to see the buy flow and price limit. The draft tests the next slice and the shortest possible schedule before opening a simulation. Switching tokens clears the old draft and floor. Saved runs validate their own mint and pool addresses before replay. The market calculator and sale form reject stale prices. Auction and slice decisions reuse the opening snapshot for a replay of up to four hours. Buyers, transactions and alternate scenarios are simulated. The local offline build retains a separate nine-decimal FIXT example.

| Page | File | Shows |
| --- | --- | --- |
| Home | `app/page.tsx` | the wallet’s mandates, showing auction sales, slice sales and remaining amounts |
| New mandate | `app/new/page.tsx` | a sentence, the form it becomes, pool depth and "dumping now would return about X", one Sign button. `/new?mint=<address>` starts with that token |
| Mandate | `app/m/[id]/page.tsx` | totals, the live auction as a countdown (what its bid mode hides, and what it does not), the agent's decisions as cards, Cancel and Close |
| Report | `app/m/[id]/report/page.tsx` | achieved price, dump estimate, difference; each sale against the market line and the estimate; every decision in a table |

`features/model.ts` handles prices, forms and balances. `features/rehearsal.ts` runs the auction and slice rules for both market-backed and offline simulations. `features/execution.ts` checks the agent report against the vault totals before display and exports logged fills as CSV. Run `pnpm test` at the repository root to check all three. `features/chain.ts` reads the program and the Worker; `features/use-broker.ts` are the polling hooks. `app/attribution.tsx` is CoinGecko's attribution, in the footer and beside every card and chart with CoinGecko data; `features/attribution.test.ts` checks it is there.

On 12 Dec 2026 the app passed type checking and a production build with `next build --webpack` (Next 16.3.5, Privy 3.42.0 and Solana Kit 8.6.0). Against the fixture server, all seven route and attribution checks in `scripts/smoke-web.sh` passed. The [devnet exercise](../README.md#what-is-verified-and-what-is-not) used test wallets. Live Privy login remains unverified.

One provisioned agent wallet serves the app. Per-user wallet and policy creation remain open. The verified build uses Next.js. The optional vinext commands require additional dependencies.

The root README gives the build values for the fixture server. Set `NEXT_PUBLIC_SAMPLE_MANDATE` to link a sample from Home. The browser test uses Chrome and verifies real Ed25519 signatures over create, cancel and close messages, intercepting all RPC writes locally. It also checks report decisions, chart points and mobile width.

With `NEXT_PUBLIC_PRIVY_APP_ID`, the app uses Privy email login and its Solana wallet. Without that ID, explicit `localnet` or `devnet` builds allow a Wallet Standard signer. Those wallets cannot call the authenticated sentence parser. Other configured builds without a Privy ID stay read-only. A missing program, Worker, USDC mint or agent address switches to the simulation. Set `NEXT_PUBLIC_BROKER_REHEARSAL=1` to force this mode even with complete settings. This disables wallet login. Browser replay uses session storage and synthetic offers. A separate sample mandate can still load from the local fixture server.

The connected app checks the program config, token mint and precision, pause flag, price data and deadline before requesting funding. Default custody requires a single ledger with commit and reveal. Only a disposable test build should set `NEXT_PUBLIC_TEST_VALIDATOR`. The configured validator address must match and the network must be localnet or devnet. This prevents unintended private custody through this interface. It cannot recover stuck funds or protect a different client.
