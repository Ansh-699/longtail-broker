/** Browser wallets found through the Wallet Standard (Phantom, Solflare, Backpack, …): list, late registration, connect, silent reconnect. */
import { getWallets } from "@wallet-standard/app";

export type Wallet = ReturnType<ReturnType<typeof getWallets>["get"]>[number];
export type WalletAccount = Wallet["accounts"][number];
export interface WalletOption { name: string; icon: string; wallet: Wallet }

interface ConnectFeature { connect(input?: { silent?: boolean }): Promise<{ accounts: readonly WalletAccount[] }> }
interface DisconnectFeature { disconnect(): Promise<void> }
interface EventsFeature { on(event: "change", listener: (changed: { accounts?: readonly WalletAccount[] }) => void): () => void }

const feature = <T>(wallet: Wallet, name: string) => (wallet.features as Record<string, unknown>)[name] as T | undefined;
const solana = (item: { chains: readonly string[] }) => item.chains.some((chain) => chain.startsWith("solana:"));
const canSign = (wallet: Wallet) => solana(wallet) && !!feature(wallet, "standard:connect") && !!feature(wallet, "solana:signTransaction");
/** The account a signature is asked of: the first one on Solana that signs transactions. */
const signing = (accounts: readonly WalletAccount[]) => accounts.find((account) => solana(account) && account.features.includes("solana:signTransaction")) ?? null;

/** Installed Solana wallets that can sign a transaction, one per name. */
export function listWallets(): WalletOption[] {
  if (typeof window === "undefined") return [];
  const seen = new Set<string>();
  return getWallets().get().filter(canSign).filter((wallet) => !seen.has(wallet.name) && seen.add(wallet.name)).map((wallet) => ({ name: wallet.name, icon: wallet.icon, wallet }));
}

// One cached list for useSyncExternalStore, replaced only when a wallet registers or leaves.
const NONE: WalletOption[] = [];
let snapshot: WalletOption[] | null = null;
export function subscribeWallets(listener: () => void): () => void {
  const refresh = () => {
    const next = listWallets();
    if (snapshot && snapshot.length === next.length && snapshot.every((option, at) => option.wallet === next[at].wallet)) return;
    snapshot = next;
    listener();
  };
  const api = getWallets();
  const off = [api.on("register", refresh), api.on("unregister", refresh)];
  // An extension that registered between the first render and this subscription fired no event we could hear.
  refresh();
  return () => off.forEach((dispose) => dispose());
}
export const walletsSnapshot = () => (snapshot ??= listWallets());
export const noWallets = () => NONE;

/** `silent` reconnects only when the wallet already trusts this site: no popup. */
export async function connectWallet(wallet: Wallet, silent = false): Promise<WalletAccount> {
  const { accounts } = await feature<ConnectFeature>(wallet, "standard:connect")!.connect(silent ? { silent: true } : undefined);
  const account = signing(accounts);
  if (!account) throw new Error(`${wallet.name} shared no account that can sign Solana transactions.`);
  return account;
}

export const disconnectWallet = (wallet: Wallet) => feature<DisconnectFeature>(wallet, "standard:disconnect")?.disconnect().catch(() => undefined);

/** Calls `listener` when the person switches or removes the account inside the wallet. */
export function onAccountChange(wallet: Wallet, listener: (account: WalletAccount | null) => void): () => void {
  return feature<EventsFeature>(wallet, "standard:events")?.on("change", ({ accounts }) => { if (accounts) listener(signing(accounts)); }) ?? (() => undefined);
}

const REMEMBERED = "broker:wallet";
/** The wallet picked last time, for a silent reconnect on the next visit. */
export function rememberedWallet(): string | null {
  try { return localStorage.getItem(REMEMBERED); } catch { return null; }
}
export function rememberWallet(name: string | null) {
  try { if (name) localStorage.setItem(REMEMBERED, name); else localStorage.removeItem(REMEMBERED); } catch { /* Storage is blocked. */ }
}
