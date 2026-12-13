"use client";

import { useEffect, useRef, useState } from "react";
import { useRouter } from "next/navigation";
import { address, isAddress } from "@solana/kit";
import { cost, mandatePda } from "../../../clients/broker/src/index.ts";
import { CONFIG, createMandateInstructions, parseSentence } from "../../features/chain.ts";
import { dumpNow, formatPx, formatUnits, formatUsdc, inputFromParsed, parseUnits, readForm, type FormInput, type FormProblem } from "../../features/model.ts";
import { DEFAULT_TERMS, DEPTH, EXAMPLE, LIVE, PRACTICE, TOKEN, exampleSentence, readShorthand, validQuote } from "../../features/rehearsal.ts";
import { useAction, useDepth, useToken } from "../../features/use-broker.ts";
import { TOKENS, isMarketSymbol, type MarketSymbol } from "../../../worker/src/coingecko.ts";
import { SliceCheck, MarketPicker, MarketStats, MarketUnavailable } from "../market.tsx";
import { savePractice, useMarket } from "../../features/use-practice.ts";
import { Attribution } from "../attribution.tsx";
import { DepthChart } from "../depth-chart.tsx";
import { useSession } from "../providers.tsx";

const EMPTY: FormInput = { quantity: "", minPrice: "", deadlineHours: "", maxSlice: "", minGapSeconds: "" };
const FIELDS: { key: keyof FormInput; problem: FormProblem; label: string; unit: string; placeholder: string; error: string }[] = [
  { key: "quantity", problem: "quantity", label: "Quantity to sell", unit: "tokens", placeholder: "1,000", error: "Enter a positive quantity within the mint’s precision." },
  { key: "minPrice", problem: "minPrice", label: "Minimum price", unit: "USDC", placeholder: LIVE ? "Price floor" : "0.90", error: "Enter a positive price per token with up to 12 decimals." },
  { key: "deadlineHours", problem: "deadline", label: "Deadline", unit: "hours", placeholder: "48", error: "Choose over five minutes and up to 720 hours." },
  { key: "maxSlice", problem: "maxSlice", label: "Largest slice", unit: "tokens", placeholder: "5% of quantity", error: "Enter a number from zero to the sale quantity." },
  { key: "minGapSeconds", problem: "minGap", label: "Minimum gap", unit: "seconds", placeholder: "60", error: "Use a whole number of seconds, zero or more." },
];

export default function NewMandate() {
  // Static HTML has no query string. Resolve the requested pair before
  // rendering any mint, seeding a floor or starting the first market read.
  const [initial, setInitial] = useState<MarketSymbol | null>(LIVE ? null : "JUP");
  useEffect(() => {
    if (!LIVE) return;
    const selected = new URLSearchParams(window.location.search).get("symbol");
    setInitial(isMarketSymbol(selected) ? selected : "JUP");
  }, []);
  return initial ? <MandateForm initial={initial} /> : <p role="status">Opening the sale form…</p>;
}

function MandateForm({ initial }: { initial: MarketSymbol }) {
  const router = useRouter();
  const { authenticated, owner, wallet, login, loginLabel, accessToken } = useSession();
  const [symbol, setSymbol] = useState(initial);
  const [customMint, setMint] = useState("");
  const practiceToken = LIVE ? TOKENS[symbol] : TOKEN;
  const mint = PRACTICE ? practiceToken.mint : customMint;
  const [sentence, setSentence] = useState(PRACTICE ? EXAMPLE : "");
  const [input, setInput] = useState<FormInput>(PRACTICE ? DEFAULT_TERMS : EMPTY);
  const [reading, setReading] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [storageError, setStorageError] = useState(false);
  const action = useAction(wallet);
  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const given = params.get("mint");
    const qty = params.get("quantity");
    if (!PRACTICE && given && isAddress(given)) setMint(given);
    if (PRACTICE && qty && parseUnits(qty, TOKEN.decimals)) {
      setInput({ ...DEFAULT_TERMS, quantity: qty });
      setSentence(EXAMPLE.replace("1,000", qty));
    }
  }, []);
  const validMint = isAddress(mint) ? mint : null;
  const { data, error: tokenError } = useToken(PRACTICE ? null : validMint);
  const token = PRACTICE ? practiceToken : data;
  const decimals = token?.decimals ?? null;
  const market = useDepth(PRACTICE ? null : validMint, decimals);
  const live = useMarket(symbol);
  const depth = LIVE ? live.quote : PRACTICE ? DEPTH : market.data;
  const seeded = useRef(false);
  const floor = live.quote && formatPx(BigInt(live.quote.midPx) * 95n / 100n, TOKEN.decimals).slice(1).replace(/,/g, "");
  const example = floor ? exampleSentence(input.quantity, floor) : EXAMPLE;
  useEffect(() => {
    if (seeded.current || !floor) return;
    seeded.current = true;
    setInput(previous => ({ ...previous, minPrice: previous.minPrice || floor }));
    setSentence(previous => previous || example);
  }, [example, floor]);
  const now = Math.floor(Date.now() / 1000);
  const read = decimals === null ? null : readForm(input, decimals, now);
  const values = read && "values" in read ? read.values : null;
  const problems = read && "problems" in read ? read.problems : [];
  const typed = decimals === null ? null : parseUnits(input.quantity, decimals);
  const quantity = typed && typed < 1n << 64n ? typed : null;
  const dump = depth && quantity ? dumpNow(depth, quantity) : null;
  const nominal = values && cost(values.qtyTotal, values.minPx);
  const busy = reading || action.busy;

  function switchMarket(next: MarketSymbol) {
    // Keep the order size and schedule, but never apply one market's floor
    // or sentence to the other token.
    seeded.current = false;
    setInput(previous => ({ ...previous, minPrice: "" }));
    setSentence("");
    setNote(null);
    setSymbol(next);
    const url = new URL(window.location.href);
    url.searchParams.set("symbol", next);
    window.history.replaceState(null, "", url);
  }

  async function readSentence() {
    if (!validMint || decimals === null) return;
    setReading(true);
    setNote(null);
    try {
      if (PRACTICE) {
        const terms = readShorthand(sentence, practiceToken.symbol);
        if (!terms) throw new Error("Use the example format with numeric amounts.");
        setInput(terms);
      } else {
        const token = await accessToken();
        if (!token) throw new Error("Log in first.");
        const answer = await parseSentence(token, sentence, validMint, decimals);
        if (!answer.form) throw new Error(`Complete these terms manually — ${(answer.problems ?? []).join(", ")}.`);
        if (answer.form.mint !== validMint) throw new Error("The agent returned a different token.");
        setInput(inputFromParsed(answer.form, decimals, Math.floor(Date.now() / 1000)));
      }
      setNote("Draft applied. Check every limit before continuing.");
    } catch (e) {
      setNote(`${e instanceof Error ? e.message : String(e)} You can fill the form by hand.`);
    } finally { setReading(false); }
  }

  async function start() {
    if (!validMint || !values || decimals === null) return;
    const started = Math.floor(Date.now() / 1000);
    if (PRACTICE) {
      if (LIVE && (!validQuote(live.quote, started) || live.quote.mint !== mint)) return live.retry();
      if (!savePractice({ input, started, steps: [], quote: live.quote ?? undefined })) return setStorageError(true);
      return router.push("/m/practice");
    }
    if (!owner) return;
    const id = BigInt(Date.now());
    const fresh = readForm(input, decimals, started);
    if (!("values" in fresh)) return;
    const signature = await action.run(() => createMandateInstructions(owner, id, { mint: address(validMint), ...fresh.values }, decimals));
    if (signature) router.push(`/m/${await mandatePda(CONFIG.program, owner, id)}`);
  }

  return (
    <>
      <h1>New mandate</h1>
      {PRACTICE
        ? <p className="lead">Test a sale with synthetic buyers. No wallet or funds required.</p>
        : <p className="risk">Use test tokens only. Private rollup withdrawals can freeze indefinitely.</p>}
      <div className="columns">
        <section className="ticket">
          <div className="row"><h2 className="grow">Token</h2>{token && <span className="ticker">{token.name ?? "Unknown"} ({token.symbol ?? "?"})</span>}
            {LIVE && <MarketPicker symbol={symbol} onChange={switchMarket} />}</div>
          <label htmlFor="mint">Solana mint address</label>
          <input id="mint" className="mono" readOnly={PRACTICE} disabled={busy} value={mint} onChange={(e) => { setMint(e.target.value.trim()); setInput(EMPTY); setNote(null); }} aria-invalid={mint !== "" && !validMint} />
          {mint && !validMint && <p className="error">Enter a valid Solana mint address.</p>}
          {tokenError && validMint && <p className="error">{tokenError}</p>}
          {(PRACTICE || process.env.NEXT_PUBLIC_PRIVY_APP_ID) &&
            <details className="draft">
              <summary>{PRACTICE ? "Draft from a sample sentence" : "Describe your sale"}</summary>
              <label htmlFor="sentence">{PRACTICE ? "Edit the numbers in this example. The offline parser uses a fixed format." : "The model drafts a form. Only you can sign."}</label>
              <textarea id="sentence" rows={3} disabled={busy} value={sentence} onChange={(e) => setSentence(e.target.value)} placeholder={example} />
              <div className="row">
                <button onClick={readSentence} disabled={(!authenticated && !PRACTICE) || !validMint || decimals === null || !sentence.trim() || busy}>{reading ? "Reading…" : "Apply draft"}</button>
                {PRACTICE && <button className="plain" onClick={() => setSentence(example)}>Restore example</button>}
              </div>
              {note && <p role="status" className="muted">{note}</p>}
            </details>}
          <h2>Sale limits</h2>
          <div className="fields">
            {FIELDS.map(({ key, problem, label, unit, placeholder, error }) => {
              const invalid = input[key] !== "" && problems.includes(problem);
              return <div key={key}>
                <label htmlFor={key}>{label}</label>
                <div className="field">
                  <input id={key} inputMode={key === "minGapSeconds" ? "numeric" : "decimal"} disabled={busy} value={input[key]} placeholder={placeholder} maxLength={80}
                    onChange={(e) => setInput({ ...input, [key]: e.target.value })} aria-invalid={invalid} aria-describedby={invalid ? `${key}Error` : undefined} />
                  <span>{LIVE && unit === "tokens" ? symbol : unit}</span>
                </div>
                {invalid && <div className="error" id={`${key}Error`}>{error}</div>}
              </div>;
            })}
          </div>
          {LIVE && <p className="muted">The suggested floor starts 5% below the first observed mid price. You can change it.</p>}
          <p className="muted">Leave the slice blank for 5% of the quantity or use zero for auction only. The default gap is 60 seconds.</p>
          {!PRACTICE && <p className="muted">Agent wallet <span className="mono">{CONFIG.agent}</span></p>}
        </section>

        <aside>
          {depth && decimals !== null ? (
            <>
              <div className="ink">
                {dump && quantity
                  ? <DepthChart depth={depth} qty={quantity} decimals={decimals} />
                  : <h2>Enter a quantity to estimate a sale</h2>}
                <p>Estimated reserves of {formatUnits(BigInt(depth.rToken), decimals, 0)} tokens against {formatUsdc(BigInt(depth.rUsdc))} in USDC.</p>
              </div>
              {live.quote && <MarketStats quote={live.quote} />}
              {live.quote && values && nominal !== null && <SliceCheck quote={live.quote} values={values} now={now} />}
              {market.error && <p className="error">Market data is stale. Wait for the next refresh.</p>}
              {quantity && dump && <p className="muted">Dumping {formatUnits(quantity, decimals, decimals)} tokens at once could return about {formatUsdc(dump.usdc)}. Constant-product estimates can understate returns from concentrated liquidity.</p>}
              {!PRACTICE && <Attribution />}
              {values && nominal === null && <p className="error">The total at your price floor exceeds the USDC limit. Reduce the quantity or price.</p>}
              {values && nominal !== null && <dl className="terms">
                <div><dt>Floor per token</dt><dd>{formatPx(values.minPx, decimals, 15)}</dd></div>
                <div><dt>Full sale at floor</dt><dd>{formatUsdc(nominal)}</dd></div>
                <div><dt>Slice cap</dt><dd>{values.maxSliceQty ? `${formatUnits(values.maxSliceQty, decimals, decimals)} every ${values.minGap}s` : "Auction only"}</dd></div>
              </dl>}
              {values && values.minPx > BigInt(depth.midPx) && <p className="risk">Your minimum is above the current market price. Some or all tokens may remain unsold.</p>}
            </>
          ) : LIVE ? <MarketUnavailable {...live} /> : <div className="ink"><h2>Market depth</h2><p>{!validMint ? "Enter a token to estimate proceeds." : market.error ?? (market.loading ? "Reading pool reserves…" : "No eligible pool found.")}</p></div>}
          {PRACTICE || authenticated ? (
            <button className="primary wide" onClick={start} disabled={(LIVE && (!live.quote || !dump)) || !values || !nominal || !validMint || busy || !!tokenError || (!PRACTICE && (!owner || !dump || !!market.error))}>
              {PRACTICE ? "Start simulation" : action.busy ? "Signing…" : "Sign and fund the mandate"}
            </button>
          ) : loginLabel ? <button className="primary wide" onClick={login}>{loginLabel}</button> : <p>Signing is unavailable in this preview.</p>}
          {PRACTICE && <p className="muted">Starting a new simulation replaces this tab’s previous run.{LIVE && " It freezes the current market snapshot for up to four hours."}</p>}
          {storageError && <p className="error">Enable tab storage to run the simulation.</p>}
          {action.error && <p role="alert" className="error">{action.error}</p>}
        </aside>
      </div>
    </>
  );
}
