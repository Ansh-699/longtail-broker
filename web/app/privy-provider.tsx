"use client";

import { useMemo } from "react";
import { ownerSigner } from "../features/signer.ts";
import { EmailLoginContext, type EmailLogin } from "./providers.tsx";
import { PrivyProvider, usePrivy } from "@privy-io/react-auth";
import { useSignTransaction, useWallets } from "@privy-io/react-auth/solana";

function PrivySession({ children }: { children: React.ReactNode }) {
  const { ready, authenticated, user, login, logout } = usePrivy();
  const { wallets, ready: walletsReady } = useWallets();
  const { signTransaction } = useSignTransaction();
  const wallet = useMemo(
    () => ownerSigner(ready && authenticated && walletsReady, user?.linkedAccounts, wallets, signTransaction),
    [ready, authenticated, walletsReady, user?.linkedAccounts, wallets, signTransaction],
  );
  const email = useMemo<EmailLogin>(
    () => ({ ready, authenticated, wallet, login, logout: () => void logout() }),
    [ready, authenticated, wallet, login, logout],
  );
  return <EmailLoginContext.Provider value={email}>{children}</EmailLoginContext.Provider>;
}

export default function PrivyLogin({ children, appId }: { children: React.ReactNode; appId: string }) {
  return (
    <PrivyProvider appId={appId} config={{ loginMethods: ["email"], appearance: { walletChainType: "solana-only" }, embeddedWallets: { solana: { createOnLogin: "all-users" } } }}>
      <PrivySession>{children}</PrivySession>
    </PrivyProvider>
  );
}
