"use client";

import Link from "next/link";
import { useMandates, useNow } from "../features/use-broker.ts";
import { countdown, formatUsdc, progress, statusChip } from "../features/model.ts";
import { useSession } from "./providers.tsx";

/** Home: the wallet's mandates, each with how much is sold and where it stands. */
export default function Home() {
  const { authenticated, owner, login } = useSession();
  const { data: mandates, error, loading } = useMandates(owner);
  const now = useNow();

  if (!authenticated) {
    return (
      <div className="card">
        <h1>Sell a thin token without dumping it</h1>
        <p>You set a minimum price, a largest slice and a deadline. An agent offers the whole block in a sealed-bid auction, then works what is left into the market's own buying. The program enforces your limits; the agent cannot take the tokens.</p>
        <button className="primary" onClick={login}>Log in to start</button>
      </div>
    );
  }
  return (
    <>
      <div className="row">
        <h1 className="grow">Your mandates</h1>
        <Link className="button" href="/new">New mandate</Link>
      </div>
      {error && <p className="error">{error}</p>}
      {loading && !mandates && <p className="muted">Reading the chain…</p>}
      {mandates?.length === 0 && <p className="muted">No mandates yet.</p>}
      {mandates?.map(({ address, mandate }) => {
        const chip = statusChip(mandate, now);
        // The list shows sold against remaining; the split by auction and slices is on the mandate's own page.
        const bar = progress(mandate.qtyTotal, mandate.qtySold, null);
        return (
          <Link key={address} href={`/m/${address}`} className="card" style={{ display: "block", textDecoration: "none", color: "inherit" }}>
            <div className="row">
              <span className="mono grow">{mandate.mint}</span>
              <span className={`chip ${chip.tone}`}>{chip.label}</span>
            </div>
            <div className="bar" role="img" aria-label={`${bar.auction}% sold, ${bar.remaining}% remaining`}>
              <div className="auction" style={{ width: `${bar.auction}%` }} />
            </div>
            <div className="row muted">
              <span>{bar.auction}% sold</span>
              <span>{formatUsdc(mandate.proceeds)} received</span>
              <span>expires in {countdown(mandate.expiry, now)}</span>
            </div>
          </Link>
        );
      })}
    </>
  );
}
