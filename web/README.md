# Broker web app

Next.js app router pages on Privy and `clients/broker`.

| Page | File | Shows |
| --- | --- | --- |
| Home | `app/page.tsx` | the wallet's mandates: progress bar, status chip |
| New mandate | `app/new/page.tsx` | a sentence, the form it becomes, pool depth and "dumping now would return about X", one Sign button |
| Mandate | `app/m/[id]/page.tsx` | totals, the live auction as a countdown with bids hidden, the agent's decisions as cards, Cancel and Close |
| Report | `app/m/[id]/report/page.tsx` | achieved price, dump estimate, difference, sales chart, every decision in a table |

`features/model.ts` holds everything the pages compute and is unit-tested (`pnpm test` at the repository root). `features/chain.ts` reads the program and the Worker; `features/use-broker.ts` are the polling hooks.

State: type-checked (`pnpm install && pnpm typecheck` here). **Never built, never opened in a browser, never run against Privy or a deployed program.** vinext is not set up: `next.config.ts` is all there is, and `dev:vinext`/`build:vinext` need `vinext`, `vite` and `@cloudflare/vite-plugin` added as Equinox has them.

Not built: creating the agent wallet and attaching its policy at signing time (one agent wallet is configured for the whole app), and a market price line on the report chart (it plots the mandate's own sales against the estimate).
