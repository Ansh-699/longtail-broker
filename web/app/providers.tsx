"use client";

import { createContext, useContext, lazy, Suspense, useState } from "react";
import { address, type Address } from "@solana/kit";
import { getWallets } from "@wallet-standard/app";
import { noSigner, walletStandardSigner, type SigningWallet } from "rollup-kit-web";
import { PRACTICE } from "../features/rehearsal.ts";

// Keep the embedded wallet SDK out of the simulation and wallet-standard bundles.
const PrivyLogin = process.env.NEXT_PUBLIC_PRIVY_APP_ID ? lazy(() => import("./privy-provider.tsx")) : null;

export interface Session {
  ready: boolean;
  authenticated: boolean;
  /** The embedded wallet: the owner of this person's mandates. */
  owner: Address | null;
  wallet: SigningWallet;
  loginLabel: string | null;
  login: () => void;
  logout: () => void;
  /** Privy's access token, for the one route that needs a logged-in person. */
  accessToken: () => Promise<string | null>;
}

const SIGNED_OUT: Session = { ready: true, authenticated: false, owner: null, wallet: noSigner, loginLabel: null, login: () => undefined, logout: () => undefined, accessToken: async () => null };
export const SessionContext = createContext<Session>(SIGNED_OUT);
export const useSession = () => useContext(SessionContext);

// The local validator and devnet can run without Privy. A wallet can
// sign transactions here, but it cannot authenticate to the AI endpoint.
function StandardSession({ children }: { children: React.ReactNode }) {
  const [wallet, setWallet] = useState(noSigner);
  const [error, setError] = useState("");
  async function login() {
    setError("");
    try {
      const selected = getWallets().get().find((w) => w.features["standard:connect"] && w.features["solana:signTransaction"]);
      if (!selected) throw new Error("Install a Solana wallet to sign. You can still preview a sale.");
      const connect = selected.features["standard:connect"] as { connect(): Promise<{ accounts: readonly { address: string; features: readonly string[] }[] }> };
      const { accounts } = await connect.connect();
      const account = accounts.find((a) => a.features.includes("solana:signTransaction"));
      if (!account) throw new Error("The connected account cannot sign Solana transactions.");
      address(account.address);
      setWallet(walletStandardSigner(selected, account));
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not connect this wallet.");
    }
  }
  return (
    <SessionContext.Provider value={{ ...SIGNED_OUT, wallet, login, loginLabel: "Connect wallet", logout: () => setWallet(noSigner), authenticated: !!wallet.address, owner: wallet.address ? address(wallet.address) : null }}>
      {error && <p role="alert" className="error">{error}</p>}
      {children}
    </SessionContext.Provider>
  );
}

export function Providers({ children }: { children: React.ReactNode }) {
  if (PRACTICE) return <SessionContext.Provider value={SIGNED_OUT}>{children}</SessionContext.Provider>;
  const appId = process.env.NEXT_PUBLIC_PRIVY_APP_ID;
  if (!appId && ["devnet", "localnet"].includes(process.env.NEXT_PUBLIC_CLUSTER ?? "")) {
    return <StandardSession>{children}</StandardSession>;
  }
  if (!appId || !PrivyLogin) return <SessionContext.Provider value={SIGNED_OUT}>{children}</SessionContext.Provider>;
  return <Suspense fallback={<p role="status">Connecting to Privy…</p>}>
    <PrivyLogin appId={appId}>{children}</PrivyLogin>
  </Suspense>;
}
