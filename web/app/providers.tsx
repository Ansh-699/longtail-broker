"use client";

import { createContext, useContext, useMemo, useState } from "react";
import { PrivyProvider, usePrivy } from "@privy-io/react-auth";
import { useSignTransaction, useWallets } from "@privy-io/react-auth/solana";
import { address, type Address } from "@solana/kit";
import { getWallets } from "@wallet-standard/app";
import { noSigner, walletStandardSigner, type SigningWallet } from "rollup-kit-web";
import { PRACTICE } from "../features/rehearsal.ts";
import { ownerSigner } from "../features/signer.ts";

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
const SessionContext = createContext<Session>(SIGNED_OUT);
export const useSession = () => useContext(SessionContext);

function PrivySession({ children }: { children: React.ReactNode }) {
  const { ready, authenticated, login, logout, getAccessToken } = usePrivy();
  const { wallets } = useWallets();
  const { signTransaction } = useSignTransaction();
  const wallet = wallets[0] ?? null;
  const session = useMemo<Session>(
    () => ({
      ready,
      authenticated,
      owner: authenticated && wallet ? address(wallet.address) : null,
      wallet: ownerSigner(authenticated, signTransaction as never, wallet),
      loginLabel: "Log in",
      login,
      logout: () => void logout(),
      accessToken: async () => {
        try {
          return await getAccessToken();
        } catch {
          return null;
        }
      },
    }),
    [ready, authenticated, wallet, signTransaction, login, logout, getAccessToken],
  );
  return <SessionContext.Provider value={session}>{children}</SessionContext.Provider>;
}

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
  if (!appId) return <SessionContext.Provider value={SIGNED_OUT}>{children}</SessionContext.Provider>;
  return (
    <PrivyProvider appId={appId} config={{ loginMethods: ["email"], appearance: { walletChainType: "solana-only" }, embeddedWallets: { solana: { createOnLogin: "users-without-wallets" } } }}>
      <PrivySession>{children}</PrivySession>
    </PrivyProvider>
  );
}
