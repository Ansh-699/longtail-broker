"use client";

import { useId } from "react";
import { useSession } from "./providers.tsx";

const INSTALL = [["Phantom", "https://phantom.com"], ["Solflare", "https://solflare.com"], ["Backpack", "https://backpack.app"]];

/** The connected wallet, or a button that opens the list of wallets this browser has. */
export function WalletMenu({ wide = false }: { wide?: boolean }) {
  const { owner, wallets, connect, disconnect, error, email } = useSession();
  const id = useId();
  if (owner || email?.authenticated) return (
    <span className="row wallet">
      <span className="mono" title={owner ?? ""}>{owner ? `${owner.slice(0, 4)}…${owner.slice(-4)}` : "creating wallet…"}</span>
      <button onClick={disconnect}>Disconnect</button>
    </span>
  );
  return <>
    <button className={wide ? "primary wide" : undefined} popoverTarget={id}>Connect wallet</button>
    <div id={id} popover="auto" className="wallets">
      <h2>Connect a wallet</h2>
      {wallets.map((option) => (
        <button key={option.name} className="wide" onClick={() => void connect(option)}>
          {option.icon.startsWith("data:image/") && <img src={option.icon} alt="" width={24} height={24} />}
          {option.name}
        </button>
      ))}
      {wallets.length === 0 && <p>
        No Solana wallet was found in this browser. Install {INSTALL.map(([name, href], at) => <span key={name}>{at > 0 && (at === INSTALL.length - 1 ? " or " : ", ")}<a href={href} target="_blank" rel="noreferrer">{name}</a></span>)}, then reload this page.
      </p>}
      {email && <button className="wide" onClick={email.login} disabled={!email.ready}>Email login (Privy)</button>}
      {error && <p role="alert" className="error">{error}</p>}
      <p className="muted">Switch the wallet to devnet first. Broker runs on Solana devnet and moves test tokens only.</p>
    </div>
  </>;
}
