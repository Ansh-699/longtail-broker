"use client";

import { useMemo } from "react";
import { address } from "@solana/kit";
import { ownerSigner } from "../features/signer.ts";
import { SessionContext, type Session } from "./providers.tsx";
import { PrivyProvider, usePrivy } from "@privy-io/react-auth";
import { useSignTransaction, useWallets } from "@privy-io/react-auth/solana";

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

export default function PrivyLogin({ children, appId }: { children: React.ReactNode; appId: string }) {
  return (
    <PrivyProvider appId={appId} config={{ loginMethods: ["email"], appearance: { walletChainType: "solana-only" }, embeddedWallets: { solana: { createOnLogin: "users-without-wallets" } } }}>
      <PrivySession>{children}</PrivySession>
    </PrivyProvider>
  );
}
