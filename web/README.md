# Broker web app

Next.js app router pages on Privy and `clients/broker`.

| Page | File | Shows |
| --- | --- | --- |
| Home | `app/page.tsx` | the wallet's mandates: progress bar, status chip |
| New mandate | `app/new/page.tsx` | a sentence, the form it becomes, pool depth and "dumping now would return about X", one Sign button. `/new?mint=<address>` starts with that token |
| Mandate | `app/m/[id]/page.tsx` | totals, the live auction as a countdown (what its bid mode hides, and what it does not), the agent's decisions as cards, Cancel and Close |
| Report | `app/m/[id]/report/page.tsx` | achieved price, dump estimate, difference; each sale against the market line and the estimate; every decision in a table |

`features/model.ts` holds everything the pages compute and is unit-tested (`pnpm test` at the repository root). `features/chain.ts` reads the program and the Worker; `features/use-broker.ts` are the polling hooks. `app/attribution.tsx` is CoinGecko's attribution, in the footer and beside every card and chart with CoinGecko data; `features/attribution.test.ts` checks it is there.

State (10 Dec 2026): type-checked, built with `next build` (Next 16.3.5, Privy 3.42.0), served with `next start` against `scripts/fixture-server.mjs`, every route fetched by `scripts/smoke-web.sh` (7 of 7), screenshots in `docs/screenshots`. The build needed the `@solana/kit` 5 lines of Privy's optional Solana peers (`@solana-program/token` 0.9.0, `system` 0.10.0, `memo` 0.10.0): the newer ones import `extendClient` from kit 6. Never run against Privy (Solana login is off in its dashboard) or a deployed program.

vinext is not set up: `dev:vinext` and `build:vinext` need `vinext`, `vite` and `@cloudflare/vite-plugin` added as Equinox has them. Not built: creating the agent wallet and attaching its policy at signing time (one agent wallet is configured for the whole app).
