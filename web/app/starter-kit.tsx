"use client";

import { useState } from "react";
import { CONFIG, requestKit, type Holdings } from "../features/chain.ts";
import { KIT_BELOW_LAMPORTS, QUOTE, atoms, explorerTx, formatQuote, formatUnits, kitsLeft, type Market } from "../features/model.ts";
import { useHouseStatus } from "../features/use-broker.ts";

/**
 * The faucet's kit, offered to a wallet that cannot pay for a mandate or has
 * nothing to sell. What it holds, how many are left and why one is refused
 * all come from the house agent; the transaction is the faucet's own.
 */
export function StarterKit({ owner, holdings, market, sent, onSent }: { owner: string; holdings: Holdings; market: Market; sent: string | null; onSent: (signature: string) => void }) {
  const { data: house, error } = useHouseStatus();
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const faucet = house?.faucet;
  const kit = faucet && { sol: atoms(faucet.kit.sol_lamports), token: atoms(faucet.kit.token_atoms), usdc: atoms(faucet.kit.usdc_atoms) };
  const kitToken = faucet?.token_mint === market.mint ? market : null;

  async function ask() {
    setBusy(true);
    setRefusal(null);
    try {
      onSent((await requestKit(owner)).signature);
    } catch (e) {
      setRefusal(e instanceof Error ? e.message : String(e));
    } finally { setBusy(false); }
  }

  return <section className="kit" aria-labelledby="kit">
    <h3 id="kit">Devnet starter kit</h3>
    {sent ? <p role="status">The faucet sent a kit to this wallet: <a href={explorerTx(sent, CONFIG.cluster)} target="_blank" rel="noreferrer">transaction {sent.slice(0, 8)}…</a>. The balances above update within a few seconds.</p> : <>
      <p>{holdings.lamports < KIT_BELOW_LAMPORTS
        ? `This wallet holds ${formatUnits(holdings.lamports, 9, 4)} SOL, under the ${formatUnits(KIT_BELOW_LAMPORTS, 9, 4)} SOL a mandate needs for rent and fees.`
        : `This wallet holds no ${market.symbol} to sell.`}</p>
      {faucet && kit ? <>
        <p>One kit per wallet{kit.sol !== null && kit.token !== null && kit.usdc !== null && <>: {formatUnits(kit.sol, 9, 4)} SOL, {kitToken?.decimals != null ? formatUnits(kit.token, kitToken.decimals, 4) : "some"} {faucet.token_symbol} and {formatQuote(kit.usdc)}</>}, in one devnet transaction the faucet signs and pays for. These are test tokens with no value.</p>
        {!kitToken && <p className="risk">The kit holds {faucet.token_symbol}, not {market.symbol}. Choose {faucet.token_symbol} above to sell what the kit gives.</p>}
        <p className="muted">{kitsLeft(faucet)} of {faucet.kits.per_day.cap} kits left today, at most {faucet.kits.per_hour.cap} an hour.</p>
        {!faucet.available && <p className="error" role="status">No kit right now: {faucet.unavailable ?? "the faucet is unavailable"}</p>}
        <button className="wide" onClick={ask} disabled={busy || !faucet.available}>{busy ? "Waiting for the faucet’s transaction…" : "Get a devnet starter kit"}</button>
      </> : house ? <p className="error">The house agent runs without a faucet, so no kit can be sent. You need devnet SOL, {market.symbol} and {QUOTE} from elsewhere.</p>
        : error ? <p className="error" role="status">{error} No kit can be requested until the house agent answers.</p>
        : <p className="muted">Asking the faucet…</p>}
      {refusal && <p role="alert" className="error">The faucet refused: {refusal}</p>}
    </>}
  </section>;
}
