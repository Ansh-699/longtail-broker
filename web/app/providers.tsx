"use client";

import { createContext, useContext, useMemo } from "react";
import { PrivyProvider, usePrivy } from "@privy-io/react-auth";
import { useSignTransaction, useWallets } from "@privy-io/react-auth/solana";
import { address, type Address } from "@solana/kit";
import { noSigner, type SigningWallet } from "rollup-kit-web";
import { ownerSigner } from "../features/signer.ts";

export interface Session {
  ready: boolean;
  authenticated: boolean;
  /** The embedded wallet: the owner of this person's mandates. */
  owner: Address | null;
  wallet: SigningWallet;
  login: () => void;
  logout: () => void;
  /** Privy's access token, for the one route that needs a logged-in person. */
  accessToken: () => Promise<string | null>;
}

const SIGNED_OUT: Session = { ready: true, authenticated: false, owner: null, wallet: noSigner, login: () => undefined, logout: () => undefined, accessToken: async () => null };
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

export function Providers({ children }: { children: React.ReactNode }) {
  const appId = process.env.NEXT_PUBLIC_PRIVY_APP_ID;
  // Without a Privy app the pages still render, signed out.
  if (!appId) return <SessionContext.Provider value={SIGNED_OUT}>{children}</SessionContext.Provider>;
  return (
    <PrivyProvider appId={appId} config={{ loginMethods: ["email"], appearance: { walletChainType: "solana-only" }, embeddedWallets: { solana: { createOnLogin: "users-without-wallets" } } }}>
      <PrivySession>{children}</PrivySession>
    </PrivyProvider>
  );
}
