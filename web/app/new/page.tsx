"use client";

import { Suspense, useEffect, useRef, useState } from "react";
import { useRouter, useSearchParams } from "next/navigation";
import { address } from "@solana/kit";
import { cost, mandatePda } from "../../../clients/broker/src/index.ts";
import { CONFIG, createMandateInstructions } from "../../features/chain.ts";
import { QUOTE, agentRefusal, belowMinimum, dumpNow, formatQuote, formatQuotePx, formatUnits, needsKit, parseUnits, readForm, readMarket, span, type FormInput, type FormProblem, type Market } from "../../features/model.ts";
import { useAction, useAgentStatus, useHoldings, useMarkets, useNow } from "../../features/use-broker.ts";
import { DepthChart } from "../depth-chart.tsx";
import { SliceCheck } from "../market.tsx";
import { useSession } from "../providers.tsx";
import { StarterKit } from "../starter-kit.tsx";
import { WalletMenu } from "../wallet-menu.tsx";

const EMPTY: FormInput = { quantity: "", minPrice: "", deadlineHours: "", maxSlice: "", minGapSeconds: "" };
const FIELDS: { key: keyof FormInput; problem: FormProblem; label: string; unit: "token" | string; placeholder: string; error: string }[] = [
  { key: "quantity", problem: "quantity", label: "Quantity to sell", unit: "token", placeholder: "5", error: "Enter a positive quantity within the mint’s precision." },
  { key: "minPrice", problem: "minPrice", label: "Minimum price", unit: QUOTE, placeholder: "Price floor", error: "Enter a positive price per token with up to 12 decimals." },
  { key: "deadlineHours", problem: "deadline", label: "Deadline", unit: "hours", placeholder: "48", error: "Choose over five minutes and up to 720 hours." },
  { key: "maxSlice", problem: "maxSlice", label: "Largest slice", unit: "token", placeholder: "5% of quantity", error: "Enter a number from zero to the sale quantity." },
  { key: "minGapSeconds", problem: "minGap", label: "Minimum gap", unit: "seconds", placeholder: "60", error: "Use a whole number of seconds, zero or more." },
];

export default function NewMandate() {
  const { data: markets, error, loading } = useMarkets();
  return <>
    <h1>New mandate</h1>
    <p className="risk">Devnet test tokens only. The venue is Orca Whirlpools on devnet and the quote token is {QUOTE}, Orca’s devnet test dollar, not Circle USDC. Private custody is disabled in this build: bids are commitments on a public ledger.</p>
    {error && <p className="error" role="status">{error}{markets ? " Showing the last answer." : " Without the agent’s markets no sale can be priced or opened."}</p>}
    {loading && <p className="muted" role="status">Reading the agent’s markets…</p>}
    {markets?.length === 0 && <p>The seller agent measures no market, so no sale can be opened.</p>}
    {/* The static page has no query string: the form reads `?mint=` once it runs in the browser. */}
    {!!markets?.length && <Suspense fallback={<p role="status">Opening the sale form…</p>}><MandateForm markets={markets} /></Suspense>}
  </>;
}

function MandateForm({ markets }: { markets: Market[] }) {
  const router = useRouter();
  const asked = useSearchParams().get("mint");
  const { owner, wallet } = useSession();
  const [mint, setMint] = useState(() => (markets.find((candidate) => candidate.mint === asked) ?? markets[0]).mint);
  const [input, setInput] = useState<FormInput>(EMPTY);
  const [kit, setKit] = useState<string | null>(null);
  const now = useNow();
  const action = useAction(wallet);
  const market = markets.find((candidate) => candidate.mint === mint) ?? markets[0];
  const measured = readMarket(market, now);
  const pool = typeof measured === "string" ? null : measured;
  const decimals = market.decimals;
  const status = useAgentStatus();
  const holdings = useHoldings(owner, address(market.mint));

  // The suggested floor is 5% under the first pool price seen for this token; a typed floor is never replaced.
  const seeded = useRef("");
  const floor = pool && formatQuotePx(BigInt(pool.depth.midPx) * 95n / 100n, pool.decimals, 12).split(" ")[0].replace(/,/g, "");
  useEffect(() => {
    if (!floor || seeded.current === market.mint) return;
    seeded.current = market.mint;
    setInput((previous) => ({ ...previous, minPrice: previous.minPrice || floor }));
  }, [floor, market.mint]);

  const read = decimals === null ? null : readForm(input, decimals, now);
  const values = read && "values" in read ? read.values : null;
  const problems = read && "problems" in read ? read.problems : [];
  const typed = decimals === null ? null : parseUnits(input.quantity, decimals);
  const quantity = typed && typed < 1n << 64n ? typed : null;
  const dump = pool && quantity ? dumpNow(pool.depth, quantity) : null;
  const nominal = values && cost(values.qtyTotal, values.minPx);
  const tokens = (atoms: bigint) => decimals === null ? "…" : `${formatUnits(atoms, decimals, decimals)} ${market.symbol}`;
  const short = !!holdings.data && !!quantity && quantity > holdings.data.token;
  const refusal = status.loading ? null : agentRefusal(status.data, CONFIG, now);
  const minimum = belowMinimum(status.data, nominal ?? null);

  async function sign() {
    if (!owner || !values || decimals === null) return;
    const id = BigInt(Date.now());
    const fresh = readForm(input, decimals, Math.floor(Date.now() / 1000));
    if (!("values" in fresh)) return;
    const signature = await action.run(() => createMandateInstructions(owner, id, { mint: address(market.mint), ...fresh.values }, decimals));
    if (signature) router.push(`/m?id=${await mandatePda(CONFIG.program, owner, id)}`);
  }

  return (
    <div className="columns">
      <section className="ticket">
        <div className="row"><h2 className="grow">Token</h2><span className="ticker">{market.name}</span></div>
        <label htmlFor="token">Devnet market</label>
        <select id="token" disabled={action.busy} value={market.mint} onChange={(event) => { setMint(event.target.value); setInput((previous) => ({ ...previous, minPrice: "" })); }}>
          {markets.map((option) => <option key={option.mint} value={option.mint}>{option.symbol} against {QUOTE}</option>)}
        </select>
        <p className="mono">{market.mint}</p>
        <p className="muted">Only tokens with a pool the seller agent measures can be sold here.</p>
        {owner && holdings.data && <p role="status">This wallet holds {formatUnits(holdings.data.lamports, 9, 4)} SOL, {tokens(holdings.data.token)} and {formatQuote(holdings.data.usdc)}.</p>}
        {owner && holdings.error && <p className="error" role="status">{holdings.error} The wallet’s balances are unknown.</p>}
        {owner && holdings.data && (kit || needsKit(holdings.data.lamports, holdings.data.token)) &&
          <StarterKit owner={owner} holdings={holdings.data} market={market} sent={kit} onSent={(signature) => { setKit(signature); holdings.refresh(); }} />}
        {!owner && <p className="muted">No devnet SOL or {market.symbol}? Connect a wallet: an empty one is offered a starter kit here.</p>}
        <h2>Sale limits</h2>
        <div className="fields">
          {FIELDS.map(({ key, problem, label, unit, placeholder, error }) => {
            const invalid = input[key] !== "" && problems.includes(problem);
            return <div key={key}>
              <label htmlFor={key}>{label}</label>
              <div className="field">
                <input id={key} inputMode={key === "minGapSeconds" ? "numeric" : "decimal"} disabled={action.busy} value={input[key]} placeholder={placeholder} maxLength={80}
                  onChange={(e) => setInput({ ...input, [key]: e.target.value })} aria-invalid={invalid} aria-describedby={invalid ? `${key}Error` : undefined} />
                <span>{unit === "token" ? market.symbol : unit}</span>
              </div>
              {invalid && <div className="error" id={`${key}Error`}>{error}</div>}
            </div>;
          })}
        </div>
        {short && holdings.data && <p className="error" role="status">This wallet holds {tokens(holdings.data.token)}: less than the quantity.</p>}
        <p className="muted">The suggested floor starts 5% below the pool price first read here. You can change it.</p>
        <p className="muted">Leave the slice blank for 5% of the quantity or use zero for auction only. The default gap is 60 seconds.</p>
        <p className="muted">Agent wallet <span className="mono">{CONFIG.agent}</span></p>
      </section>

      <aside>
        <div className="ink">
          {pool && dump && quantity
            ? <DepthChart depth={pool.depth} qty={quantity} decimals={pool.decimals} devnet />
            : <h2>{pool ? "Enter a quantity to estimate a sale" : "No current pool measurement"}</h2>}
          {pool
            ? <p>Pool price {formatQuotePx(BigInt(pool.depth.midPx), pool.decimals)}. Virtual depth {formatUnits(BigInt(pool.depth.rToken), pool.decimals, 0)} {market.symbol} against {formatQuote(BigInt(pool.depth.rUsdc), 0)}. Net buying in the last five minutes: {tokens(pool.flow)}. Measured by the agent {span(now - pool.measuredAt)} ago.</p>
            : <p role="status">{measured as string} Estimates and signing wait for a fresh one.</p>}
        </div>
        {pool && quantity && dump && <p className="muted">Dumping {tokens(quantity)} at once would return about {formatQuote(dump.usdc)}: a constant-product estimate on the pool’s virtual reserves at its current price, the same numbers the agent’s rules use.</p>}
        {pool && values && nominal !== null && <SliceCheck pool={pool} symbol={market.symbol} values={values} now={now} />}
        {values && nominal === null && <p className="error">The total at your price floor exceeds the {QUOTE} limit. Reduce the quantity or price.</p>}
        {values && nominal !== null && decimals !== null && <dl className="terms">
          <div><dt>Floor per token</dt><dd>{formatQuotePx(values.minPx, decimals, 15)}</dd></div>
          <div><dt>Full sale at floor</dt><dd>{formatQuote(nominal, 6)}</dd></div>
          <div><dt>Slice cap</dt><dd>{values.maxSliceQty ? `${tokens(values.maxSliceQty)} every ${values.minGap}s` : "Auction only"}</dd></div>
        </dl>}
        {pool && values && values.minPx > BigInt(pool.depth.midPx) && <p className="risk">Your minimum is above the pool price. Some or all tokens may remain unsold.</p>}
        {minimum && <p className="error" role="status">{minimum}</p>}
        {refusal && <p className="error" role="alert">{refusal}</p>}
        {owner
          ? <button className="primary wide" onClick={sign} disabled={!values || !nominal || !pool || !dump || short || action.busy || !!refusal || !!minimum || status.loading}>
            {action.busy ? "Signing…" : "Sign and fund the mandate"}
          </button>
          : <WalletMenu wide />}
        <p className="muted">Signing moves the tokens into the mandate’s vault and names the agent. Your wallet pays the rent for the mandate and its two vaults. You can cancel at any time, and close once no block is out at auction.</p>
        {action.error && <p role="alert" className="error">{action.error}</p>}
      </aside>
    </div>
  );
}
