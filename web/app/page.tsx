"use client";

import Link from "next/link";
import { CONFIG, type AuctionRow, type MandateRow } from "../features/chain.ts";
import { useActivity, useAgentStatus, useAuctions, useHeartbeat, useHouseStatus, useMandates, useMarkets, useNow } from "../features/use-broker.ts";
import { BOOK_NOTE, QUOTE, atoms, countdown, decisionTitle, explorerAddress, explorerTx, formatQuote, formatQuotePx, formatUnits, heartbeatLine, kitsLeft, readMarket, saleProgress, statusChip, tick, utc, type Amount, type Heartbeat, type Market } from "../features/model.ts";
import { BlockStack } from "./block-stack.tsx";
import { Reference } from "./market.tsx";
import { useSession } from "./providers.tsx";

const short = (address: string) => `${address.slice(0, 4)}…${address.slice(-4)}`;
const sol = (lamports: Amount | null | undefined) => {
  const value = atoms(lamports);
  return value === null ? "not read yet" : `${formatUnits(value, 9, 4)} SOL`;
};
const Account = ({ address }: { address: string }) => <a className="mono" href={explorerAddress(address, CONFIG.cluster)} target="_blank" rel="noreferrer" title={address}>{short(address)}</a>;

function Sale({ row: { address, mandate }, market, now }: { row: MandateRow; market?: Market; now: number }) {
  const chip = statusChip(mandate, now);
  const { bar, sold } = saleProgress(mandate, null);
  return (
    <Link href={`/m?id=${address}`} className="mandate">
      <div className="row">
        <strong>{market?.symbol ?? "Token"}</strong>
        <span className="mono grow">{mandate.mint}</span>
        <span className={`chip ${chip.tone}`}>{chip.label}</span>
      </div>
      <div className="bar" role="img" aria-label={`${sold}, ${bar.remaining}% remaining`}>
        <div className="auction" style={{ width: `${bar.auction}%` }} />
      </div>
      <div className="row muted">
        <span className="grow">{sold} · Remaining {bar.remaining}%</span>
        <span>{formatQuote(mandate.proceeds, 6)} received</span>
        {chip.tone !== "done" && chip.tone !== "stopped" && <span>Expires in {countdown(mandate.expiry, now)}</span>}
      </div>
    </Link>
  );
}

/** One hosted process: what its own status says now, and what the Worker's five-minute checks saw. */
function Agent({ title, what, lastTickAt, known, error, heartbeat, who, now, children }: {
  title: string; what: string; lastTickAt: number | null; known: boolean; error: string | null;
  heartbeat: Heartbeat | null; who: "seller" | "house"; now: number; children?: React.ReactNode;
}) {
  const state = tick(lastTickAt, now, `The ${title.toLowerCase()}`);
  const beat = heartbeatLine(heartbeat, who, now);
  return <article className="agent">
    <div className="row">
      <h3 className="grow">{title}</h3>
      {known ? <span className={`chip ${state.live ? "done" : "stopped"}`}>{state.live ? "Live" : "Silent"}</span> : <span className="chip">{error ? "Unreachable" : "Reading…"}</span>}
    </div>
    <p className="muted">{what}</p>
    {error && <p className="error" role="status">{error}{known && " Showing its last answer."}</p>}
    {known && <p className={state.live ? undefined : "error"}>{state.text}.</p>}
    {children}
    <p className={beat.tone === "down" ? "error" : "muted"}>{beat.text}</p>
  </article>;
}

function Agents({ now }: { now: number }) {
  const seller = useAgentStatus();
  const house = useHouseStatus();
  const { data: heartbeat } = useHeartbeat();
  const [s, h] = [seller.data, house.data];
  const wallet = h?.addresses?.house;
  return <section className="band" aria-labelledby="agents">
    <h2 id="agents">Hosted agents</h2>
    <div className="agents">
      <Agent title="Seller agent" what="Lists each mandate’s block, opens and clears its auction, then sells slices into the pool. Every step is a devnet transaction it signs." lastTickAt={s?.last_tick_at ?? null} known={!!s} error={seller.error} heartbeat={heartbeat} who="seller" now={now}>
        {s && <dl className="terms">
          <div><dt>Agent wallet</dt><dd><Account address={s.addresses.agent.address} /> · {sol(s.addresses.agent.lamports)}</dd></div>
          {s.addresses.reporter && <div><dt>Reporter key</dt><dd><Account address={s.addresses.reporter.address} /> · {sol(s.addresses.reporter.lamports)}</dd></div>}
          <div><dt>Listings out</dt><dd>{s.caps.live_listings.used} of {s.caps.live_listings.cap}</dd></div>
          <div><dt>Listings today</dt><dd>{s.caps.listings_per_day.used} of {s.caps.listings_per_day.cap}</dd></div>
          <div><dt>Mandates it works</dt><dd>{s.mandates_live}</dd></div>
        </dl>}
        {s?.addresses.agent.low_sol && <p className="risk">The agent is at its SOL reserve: it lists and sells nothing new, and only winds down what is out.</p>}
        {s && s.addresses.agent.address !== CONFIG.agent && <p className="error">This agent is not the one this page names in new mandates ({short(CONFIG.agent)}). New mandates are refused.</p>}
      </Agent>
      <Agent title="House agent" what="A hosted bidder. It bids the pool’s dump price plus 0.5% on the seller agent’s listings and on nothing else." lastTickAt={h?.last_tick_at ?? null} known={!!h} error={house.error} heartbeat={heartbeat} who="house" now={now}>
        {h && wallet && <dl className="terms">
          <div><dt>House wallet</dt><dd><Account address={wallet.address} /> · {sol(wallet.lamports)}</dd></div>
          <div><dt>{QUOTE} to bid with</dt><dd>{atoms(wallet.usdc_atoms) === null ? "not read yet" : formatQuote(atoms(wallet.usdc_atoms)!)}</dd></div>
          <div><dt>Bids open</dt><dd>{h.house?.bids_open ?? 0}</dd></div>
          {h.faucet && <div><dt>Starter kits left today</dt><dd>{kitsLeft(h.faucet)} of {h.faucet.kits.per_day.cap}</dd></div>}
        </dl>}
        {h?.faucet && !h.faucet.available && <p className="risk">No starter kit right now: {h.faucet.unavailable ?? "the faucet is unavailable"}.</p>}
      </Agent>
    </div>
  </section>;
}

function Markets({ markets, error, loading, now }: { markets: Market[] | null; error: string | null; loading: boolean; now: number }) {
  return <section className="band" aria-labelledby="markets">
    <h2 id="markets">Devnet markets</h2>
    <p className="muted">Orca Whirlpools on devnet, measured by the seller agent on every tick. The tokens are Orca’s devnet test tokens and the liquidity is not Broker’s.</p>
    {error && <p className="error" role="status">{error}{markets && " Showing the last answer."}</p>}
    {loading && <p className="muted">Reading the agent’s markets…</p>}
    {markets?.length === 0 && <p>The seller agent measures no market.</p>}
    {!!markets?.length && <table className="cards markets">
      <thead><tr><th>Token</th><th>Pool price</th><th>Virtual depth</th><th>Net buying, 5 min</th><th>Pool</th><th /></tr></thead>
      <tbody>{markets.map((market) => {
        const pool = readMarket(market, now);
        const [mid, rToken, rUsdc, flow] = [market.mid_px, market.r_token, market.r_usdc, market.net_buy_qty].map(atoms);
        const d = market.decimals;
        const known = d !== null && mid !== null && rToken !== null && rUsdc !== null && flow !== null;
        return <tr key={market.mint}>
          <td data-label="Token"><strong>{market.symbol}</strong> <span className="muted">{market.name}</span></td>
          <td data-label="Pool price">{known ? formatQuotePx(mid, d) : "–"}</td>
          <td data-label="Virtual depth">{known ? `${formatUnits(rToken, d, 0)} ${market.symbol} against ${formatQuote(rUsdc, 0)}` : "–"}</td>
          <td data-label="Net buying, 5 min">{known ? `${formatUnits(flow, d, 2)} ${market.symbol}` : "–"}
            {typeof pool === "string" && <div className="error">{pool}</div>}</td>
          <td data-label="Pool"><Account address={market.pool} /></td>
          <td><Link className="action" href={`/new?mint=${market.mint}`}>Sell {market.symbol}</Link></td>
        </tr>;
      })}</tbody>
    </table>}
  </section>;
}

function Auction({ row: { listing, mandate }, market, now }: { row: AuctionRow; market?: Market; now: number }) {
  const d = market?.decimals ?? null;
  const symbol = market?.symbol ?? "tokens";
  const phase = BigInt(now) < listing.deadline ? `Bids close in ${countdown(listing.deadline, now)}`
    : BigInt(now) < listing.revealUntil ? `Bids are closed. Reveals end in ${countdown(listing.revealUntil, now)}`
    : "Bids and reveals are closed. Waiting for the agent to clear";
  return <Link className="mandate" href={`/m?id=${listing.mandate}`}>
    <div className="row">
      <strong className="grow">{d === null ? "A block" : `${formatUnits(listing.blockQty, d, d)} ${symbol}`}</strong>
      <span className="chip">{phase}</span>
    </div>
    <div className="row muted">
      <span className="grow">Floor {d === null ? "not shown: token unknown" : formatQuotePx(listing.minPx, d)} per token</span>
      {mandate && <span>Seller <span className="mono">{short(mandate.owner)}</span></span>}
    </div>
  </Link>;
}

function Activity() {
  const { data, error, loading } = useActivity();
  // An action is a step that put a transaction on Solana; waits and retries are on each mandate's own page.
  const actions = data?.filter((decision) => decision.tx_sig).slice(0, 10);
  return <section className="band" aria-labelledby="activity">
    <h2 id="activity">Latest agent actions</h2>
    {error && <p className="error" role="status">{error}{data && " Showing the last answer."}</p>}
    {loading && <p className="muted">Asking the agent…</p>}
    <p className="muted">The steps among the seller agent’s last 50 decisions that put a transaction on Solana devnet.</p>
    {actions?.length === 0 && <p>None of them sent a transaction.</p>}
    {!!actions?.length && <table className="cards tabular">
      <thead><tr><th>When</th><th>Action</th><th>Mandate</th><th>Transaction</th></tr></thead>
      <tbody>{actions.map((decision) => <tr key={decision.id}>
        <td data-label="When">{utc(decision.ts)}</td>
        <td data-label="Action"><strong>{decisionTitle(decision.kind)}</strong></td>
        <td data-label="Mandate">{decision.mandate ? <Link className="mono" href={`/m?id=${decision.mandate}`}>{short(decision.mandate)}</Link> : "–"}</td>
        <td data-label="Transaction"><a className="mono" href={explorerTx(decision.tx_sig!, CONFIG.cluster)} target="_blank" rel="noreferrer">{decision.tx_sig!.slice(0, 8)}…</a></td>
      </tr>)}</tbody>
    </table>}
  </section>;
}

export default function Home() {
  const { owner } = useSession();
  const now = useNow();
  const markets = useMarkets();
  const mandates = useMandates(owner);
  const auctions = useAuctions();
  const market = (mint: string) => markets.data?.find((candidate) => candidate.mint === mint);
  return <>
    <div className="planner">
      <section className="intro">
        <div className="eyebrow"><span aria-hidden="true" />Block sales on Solana devnet</div>
        <h1>Sell a block.<br />Set the pace<span>.</span></h1>
        <p>Set a price floor and a deadline. A hosted agent runs a sealed-bid auction, then sells the rest in small slices into an Orca pool as buyers arrive. Devnet, with test tokens.</p>
        <div className="row actions">
          <Link href="/new" className="button primary">
            Start a sale
            <svg aria-hidden="true" width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.8">
              <path d="M2 10H18M11 3L18 10L11 17" />
            </svg>
          </Link>
          <a className="action" href="#markets">See the markets</a>
          <Link className="action" href="/plan">Plan on CoinGecko mainnet data</Link>
        </div>
      </section>
      <BlockStack size={1000} symbol={markets.data?.[0]?.symbol ?? "BLOCK"} />
    </div>

    {owner && <section className="band" aria-labelledby="mine">
      <div className="row">
        <h2 className="grow" id="mine">Your mandates</h2>
        <Link className="button" href="/new">New mandate</Link>
      </div>
      {mandates.error && <p className="error" role="status">{mandates.error}</p>}
      {mandates.loading && <p className="muted">Reading Solana devnet…</p>}
      {mandates.data?.length === 0 && <p>This wallet has no mandate on devnet.</p>}
      {mandates.data?.map((row) => <Sale key={row.address} row={row} market={market(row.mandate.mint)} now={now} />)}
    </section>}

    <Agents now={now} />
    <Markets markets={markets.data} error={markets.error} loading={markets.loading} now={now} />

    <section className="band" aria-labelledby="auctions">
      <h2 id="auctions">Open auctions</h2>
      <p className="muted">Read from the program’s accounts on Solana devnet. {BOOK_NOTE}</p>
      {auctions.error && <p className="error" role="status">{auctions.error}</p>}
      {auctions.loading && <p className="muted">Reading Solana devnet…</p>}
      {auctions.data?.length === 0 && <p>No auction is open.</p>}
      {auctions.data?.map((row) => <Auction key={row.address} row={row} market={row.mandate ? market(row.mandate.mint) : undefined} now={now} />)}
    </section>

    <Activity />
    <Reference />
  </>;
}
