"use client";

import { useMemo } from "react";
import { address } from "@solana/kit";
import { ownerSigner } from "../features/signer.ts";
import { SessionContext, type Session } from "./providers.tsx";
import { PrivyProvider, usePrivy } from "@privy-io/react-auth";
import { useSignTransaction, useWallets } from "@privy-io/react-auth/solana";

function PrivySession({ children }: { children: React.ReactNode }) {
  const { ready, authenticated, user, login, logout, getAccessToken } = usePrivy();
  const { wallets, ready: walletsReady } = useWallets();
  const { signTransaction } = useSignTransaction();
  const wallet = useMemo(
    () => ownerSigner(ready && authenticated && walletsReady, user?.linkedAccounts, wallets, signTransaction),
    [ready, authenticated, walletsReady, user?.linkedAccounts, wallets, signTransaction],
  );
  const session = useMemo<Session>(
    () => ({
      ready,
      authenticated,
      owner: wallet.address ? address(wallet.address) : null,
      wallet,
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
    [ready, authenticated, wallet, login, logout, getAccessToken],
  );
  return <SessionContext.Provider value={session}>{children}</SessionContext.Provider>;
}

export default function PrivyLogin({ children, appId }: { children: React.ReactNode; appId: string }) {
  return (
    <PrivyProvider appId={appId} config={{ loginMethods: ["email"], appearance: { walletChainType: "solana-only" }, embeddedWallets: { solana: { createOnLogin: "all-users" } } }}>
      <PrivySession>{children}</PrivySession>
    </PrivyProvider>
  );
}
