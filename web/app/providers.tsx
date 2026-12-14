"use client";

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, lazy, Suspense } from "react";
import { address, type Address } from "@solana/kit";
import { noSigner, walletStandardSigner, type SigningWallet } from "rollup-kit-web";
import { MISSING } from "../features/chain.ts";
import { connectWallet, disconnectWallet, noWallets, onAccountChange, rememberWallet, rememberedWallet, subscribeWallets, walletsSnapshot, type Wallet, type WalletAccount, type WalletOption } from "../features/wallets.ts";

// Keep the embedded wallet SDK out of the bundle unless the build names a Privy app.
const PrivyLogin = process.env.NEXT_PUBLIC_PRIVY_APP_ID ? lazy(() => import("./privy-provider.tsx")) : null;

/** The optional email login: Privy's embedded wallet. Not yet verified on the hosted build. */
export interface EmailLogin {
  ready: boolean;
  authenticated: boolean;
  wallet: SigningWallet;
  login: () => void;
  logout: () => void;
}
export const EmailLoginContext = createContext<EmailLogin | null>(null);

export interface Session {
  /** The connected wallet's address: the owner of this person's mandates. */
  owner: Address | null;
  wallet: SigningWallet;
  /** Every Wallet Standard wallet this browser has registered so far. */
  wallets: WalletOption[];
  connect: (option: WalletOption) => Promise<void>;
  disconnect: () => void;
  /** Why the last connection attempt failed. */
  error: string | null;
  /** `null` unless the build names a Privy app. */
  email: EmailLogin | null;
}

const SIGNED_OUT: Session = { owner: null, wallet: noSigner, wallets: [], connect: async () => undefined, disconnect: () => undefined, error: null, email: null };
const SessionContext = createContext<Session>(SIGNED_OUT);
export const useSession = () => useContext(SessionContext);

function WalletSession({ children }: { children: React.ReactNode }) {
  const wallets = useSyncExternalStore(subscribeWallets, walletsSnapshot, noWallets);
  const email = useContext(EmailLoginContext);
  const [connected, setConnected] = useState<{ wallet: Wallet; account: WalletAccount } | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Extensions register after the page loads, so the remembered wallet is tried once it shows up.
  const tried = useRef(false);
  useEffect(() => {
    const option = wallets.find((candidate) => candidate.name === rememberedWallet());
    if (tried.current || !option) return;
    tried.current = true;
    connectWallet(option.wallet, true).then((account) => setConnected((now) => now ?? { wallet: option.wallet, account }), () => undefined);
  }, [wallets]);

  useEffect(() => {
    if (!connected) return;
    return onAccountChange(connected.wallet, (account) => setConnected(account && { wallet: connected.wallet, account }));
  }, [connected]);

  const connect = useCallback(async (option: WalletOption) => {
    setError(null);
    try {
      const account = await connectWallet(option.wallet);
      rememberWallet(option.name);
      setConnected({ wallet: option.wallet, account });
    } catch (e) {
      setError(e instanceof Error && e.message ? e.message : `${option.name} did not connect.`);
    }
  }, []);

  const session = useMemo<Session>(() => {
    const wallet = connected ? walletStandardSigner(connected.wallet, connected.account) : email?.wallet ?? noSigner;
    return {
      owner: wallet.address ? address(wallet.address) : null,
      wallet,
      wallets,
      connect,
      disconnect: () => {
        if (!connected) return email?.logout();
        rememberWallet(null);
        void disconnectWallet(connected.wallet);
        setConnected(null);
      },
      error,
      email,
    };
  }, [connected, email, wallets, connect, error]);
  return <SessionContext.Provider value={session}>{children}</SessionContext.Provider>;
}

/** Wallet Standard is always on. A build with `NEXT_PUBLIC_PRIVY_APP_ID` adds the email login beside it. */
export function Providers({ children }: { children: React.ReactNode }) {
  const appId = process.env.NEXT_PUBLIC_PRIVY_APP_ID;
  if (!appId || !PrivyLogin) return <WalletSession>{children}</WalletSession>;
  return <Suspense fallback={<p role="status">Loading the email login…</p>}>
    <PrivyLogin appId={appId}><WalletSession>{children}</WalletSession></PrivyLogin>
  </Suspense>;
}

/** A build without its program, quote token and agent can show nothing true: say which value is missing. */
export function Configured({ children }: { children: React.ReactNode }) {
  if (MISSING.length === 0) return children;
  return <p role="alert" className="error">This build is not configured: {MISSING.join(", ")} {MISSING.length === 1 ? "is" : "are"} not set. No page can read Solana devnet without {MISSING.length === 1 ? "it" : "them"}.</p>;
}
