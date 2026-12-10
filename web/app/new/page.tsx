"use client";

import { useEffect, useState } from "react";
import { useRouter } from "next/navigation";
import { address, isAddress } from "@solana/kit";
import { mandatePda } from "../../../clients/broker/src/index.ts";
import { CONFIG, createMandateInstructions, parseSentence } from "../../features/chain.ts";
import { dumpNow, formatPx, formatUnits, formatUsdc, inputFromParsed, readForm, type FormInput, type FormProblem } from "../../features/model.ts";
import { useAction, useDepth, useToken } from "../../features/use-broker.ts";
import { Attribution } from "../attribution.tsx";
import { useSession } from "../providers.tsx";

const EMPTY: FormInput = { quantity: "", minPrice: "", deadlineHours: "", maxSlice: "", minGapSeconds: "" };
const FIELDS: { key: keyof FormInput; problem: FormProblem; label: string; hint: string }[] = [
  { key: "quantity", problem: "quantity", label: "Quantity to sell (tokens)", hint: "" },
  { key: "minPrice", problem: "minPrice", label: "Minimum price (US dollars per token)", hint: "No sale is ever made below this." },
  { key: "deadlineHours", problem: "deadline", label: "Deadline (hours from now)", hint: "At most 30 days." },
  { key: "maxSlice", problem: "maxSlice", label: "Largest single market sale (tokens)", hint: "Blank: a twentieth of the quantity." },
  { key: "minGapSeconds", problem: "minGap", label: "Seconds between market sales", hint: "Blank: 60." },
];

/** New mandate: a sentence, the form it becomes, what dumping now would fetch, and one signature. */
export default function NewMandate() {
  const router = useRouter();
  const { authenticated, owner, wallet, login, accessToken } = useSession();
  const [mint, setMint] = useState("");
  const [sentence, setSentence] = useState("");
  const [input, setInput] = useState<FormInput>(EMPTY);
  const [reading, setReading] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const action = useAction(wallet);
  // `/new?mint=<address>` starts with that token chosen.
  useEffect(() => {
    const given = new URLSearchParams(window.location.search).get("mint");
    if (given && isAddress(given)) setMint(given);
  }, []);

  const validMint = isAddress(mint) ? mint : null;
  const { data: token, error: tokenError } = useToken(validMint);
  const decimals = token?.decimals ?? null;
  const { data: depth } = useDepth(validMint, decimals);
  const now = Math.floor(Date.now() / 1000);
  const read = decimals === null ? null : readForm(input, decimals, now);
  const values = read && "values" in read ? read.values : null;
  const problems = read && "problems" in read ? read.problems : [];
  const dump = depth && values ? dumpNow(depth, values.qtyTotal) : null;

  async function readSentence() {
    if (!validMint || decimals === null) return;
    setReading(true);
    setNote(null);
    try {
      const token = await accessToken();
      if (!token) throw new Error("Log in first.");
      const answer = await parseSentence(token, sentence, validMint, decimals);
      if (answer.form) {
        setInput(inputFromParsed(answer.form, decimals, Math.floor(Date.now() / 1000)));
        setNote("Read into the form below. Check every field before signing: the form is what you sign, not the sentence.");
      } else {
        setNote(`The sentence did not say: ${(answer.problems ?? []).join(", ")}. Fill those fields in.`);
      }
    } catch (e) {
      setNote(`${e instanceof Error ? e.message : String(e)} You can fill the form by hand.`);
    } finally {
      setReading(false);
    }
  }

  async function sign() {
    if (!owner || !validMint || !values) return;
    const id = BigInt(Date.now());
    const signature = await action.run(() => createMandateInstructions(owner, id, { mint: address(validMint), ...values }));
    if (signature) router.push(`/m/${await mandatePda(CONFIG.program, owner, id)}`);
  }

  return (
    <>
      <h1>New mandate</h1>
      <div className="columns">
        <div>
          <div className="card">
            <label htmlFor="mint">Token (mint address)</label>
            <input id="mint" className="mono" value={mint} onChange={(e) => setMint(e.target.value.trim())} aria-invalid={mint !== "" && !validMint} />
            {token && <p className="muted">{token.name ?? "Unknown"} ({token.symbol ?? "?"}), {token.decimals ?? "?"} decimals{token.priceUsd !== null ? `, about $${token.priceUsd}` : ""}.</p>}
            {token && <Attribution />}
            {tokenError && validMint && <p className="error">{tokenError}</p>}

            <label htmlFor="sentence">Say what you want in plain words</label>
            <textarea id="sentence" rows={3} value={sentence} onChange={(e) => setSentence(e.target.value)} placeholder="Sell 50,000 over three days, not under 1.2 cents, at most 2,000 at a time" />
            <div className="row" style={{ marginTop: 8 }}>
              <button onClick={readSentence} disabled={!authenticated || !validMint || decimals === null || !sentence.trim() || reading}>{reading ? "Reading…" : "Read it into the form"}</button>
              <span className="muted">A language model fills the form. It does not decide anything and cannot sign.</span>
            </div>
            {note && <p className="muted">{note}</p>}
          </div>

          <div className="card">
            <h2 style={{ marginTop: 0 }}>The mandate you sign</h2>
            {FIELDS.map(({ key, problem, label, hint }) => (
              <div key={key}>
                <label htmlFor={key}>{label}</label>
                <input id={key} inputMode="decimal" value={input[key]} onChange={(e) => setInput({ ...input, [key]: e.target.value })} aria-invalid={input[key] !== "" && problems.includes(problem)} />
                {hint && <span className="muted">{hint}</span>}
              </div>
            ))}
            {values && decimals !== null && (
              <p className="muted">
                Sell {formatUnits(values.qtyTotal, decimals)} tokens, never below {formatPx(values.minPx, decimals)} each, in market sales of at most {formatUnits(values.maxSliceQty, decimals)} at least {values.minGap} seconds apart. Agent: <span className="mono">{CONFIG.agent}</span>. You can cancel at any time.
              </p>
            )}
            <div className="row" style={{ marginTop: 12 }}>
              {authenticated ? (
                <button className="primary" onClick={sign} disabled={!values || !validMint || action.busy}>{action.busy ? "Signing…" : "Sign and fund the mandate"}</button>
              ) : (
                <button className="primary" onClick={login}>Log in to sign</button>
              )}
            </div>
            {action.error && <p className="error">{action.error}</p>}
          </div>
        </div>

        <aside className="card">
          <h2 style={{ marginTop: 0 }}>The market now</h2>
          {!validMint && <p className="muted">Enter a token to see its pools.</p>}
          {validMint && !depth && <p className="muted">No pool with liquidity on both sides was found yet.</p>}
          {depth && decimals !== null && (
            <>
              <p>Pools hold about {formatUnits(BigInt(depth.rToken), decimals, 0)} tokens against {formatUsdc(BigInt(depth.rUsdc))}, at {formatPx(BigInt(depth.midPx), decimals)}.</p>
              {dump ? (
                <p>
                  Dumping {formatUnits(values!.qtyTotal, decimals)} tokens now would return about <strong>{formatUsdc(dump.usdc)}</strong>, {formatPx(dump.px, decimals)} each: {(dump.belowMidBps / 100).toFixed(2)}% under the current price.
                </p>
              ) : (
                <p className="muted">Enter a quantity to see what dumping it at once would return.</p>
              )}
              <p className="muted">The estimate treats the pools as constant-product. Concentrated liquidity pays more near the current price, so a real dump would likely return somewhat more than this.</p>
              <Attribution />
            </>
          )}
        </aside>
      </div>
    </>
  );
}
