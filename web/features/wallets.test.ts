import { describe, expect, it, vi } from "vitest";

// The Wallet Standard registry announces itself on `window`, and the remembered wallet lives in localStorage: give the module both before it loads.
const stored = new Map<string, string>();
vi.stubGlobal("window", { addEventListener: () => undefined, dispatchEvent: () => true });
vi.stubGlobal("localStorage", { getItem: (key: string) => stored.get(key) ?? null, setItem: (key: string, value: string) => void stored.set(key, value), removeItem: (key: string) => void stored.delete(key) });
const { getWallets } = await import("@wallet-standard/app");
const { connectWallet, listWallets, onAccountChange, rememberWallet, rememberedWallet, subscribeWallets, walletsSnapshot } = await import("./wallets.ts");

const account = (address: string, features = ["solana:signTransaction"], chains = ["solana:devnet"]) => ({ address, publicKey: new Uint8Array(32), chains, features });
function wallet(name: string, accounts: ReturnType<typeof account>[], { chains = ["solana:devnet"], signs = true } = {}) {
  const connect = vi.fn(async (_input?: { silent?: boolean }) => ({ accounts }));
  let changed: (change: { accounts?: unknown[] }) => void = () => undefined;
  const features: Record<string, unknown> = {
    "standard:connect": { version: "1.0.0", connect },
    "standard:events": { version: "1.0.0", on: (_event: string, listener: typeof changed) => { changed = listener; return () => { changed = () => undefined; }; } },
    ...(signs ? { "solana:signTransaction": { version: "1.0.0", signTransaction: vi.fn() } } : {}),
  };
  return { standard: { version: "1.0.0", name, icon: "data:image/svg+xml;base64,AA==", chains, accounts: [], features } as never, connect, change: (accounts?: unknown[]) => changed({ accounts }) };
}

describe("the wallet picker's list", () => {
  it("holds every Solana wallet that can sign, once per name, and follows wallets that register late or leave", () => {
    const registry = getWallets();
    registry.register(wallet("Phantom", []).standard, wallet("Phantom", []).standard, wallet("MetaMask", [], { chains: ["eip155:1"] }).standard, wallet("View only", [], { signs: false }).standard);
    expect(listWallets().map((option) => option.name)).toEqual(["Phantom"]);
    expect(walletsSnapshot()).toBe(walletsSnapshot());

    const heard = vi.fn();
    const stop = subscribeWallets(heard);
    const before = walletsSnapshot();
    // An extension that loads after the page: the list grows and the page is told.
    const leave = registry.register(wallet("Backpack", []).standard);
    expect(walletsSnapshot().map((option) => option.name)).toEqual(["Phantom", "Backpack"]);
    expect(walletsSnapshot()).not.toBe(before);
    expect(heard).toHaveBeenCalledTimes(1);
    // A wallet that cannot be used changes nothing, so nothing re-renders.
    registry.register(wallet("Another EVM", [], { chains: ["eip155:1"] }).standard);
    expect(heard).toHaveBeenCalledTimes(1);
    leave();
    expect(walletsSnapshot().map((option) => option.name)).toEqual(["Phantom"]);
    expect(heard).toHaveBeenCalledTimes(2);
    stop();
    registry.register(wallet("Solflare", []).standard);
    expect(heard).toHaveBeenCalledTimes(2);
  });
});

describe("connecting", () => {
  it("takes the account that can sign a Solana transaction, and asks without a popup when reconnecting", async () => {
    const phantom = wallet("Phantom", [account("0xabc", ["eip155:signTransaction"], ["eip155:1"]), account("Watch", []), account("Signer1")]);
    expect((await connectWallet(phantom.standard)).address).toBe("Signer1");
    expect(phantom.connect).toHaveBeenLastCalledWith(undefined);
    await connectWallet(phantom.standard, true);
    expect(phantom.connect).toHaveBeenLastCalledWith({ silent: true });
  });

  it("refuses a wallet that shares no such account, which is also how a silent reconnect ends when the site is not trusted", async () => {
    await expect(connectWallet(wallet("Empty", []).standard, true)).rejects.toThrow("Empty shared no account that can sign Solana transactions.");
    await expect(connectWallet(wallet("Watcher", [account("Watch", [])]).standard)).rejects.toThrow("Watcher shared no account");
  });

  it("follows the account the person switches to inside the wallet, and signs out when there is none", () => {
    const phantom = wallet("Phantom", []);
    const heard = vi.fn();
    const stop = onAccountChange(phantom.standard, heard);
    phantom.change([account("Signer2")]);
    expect(heard.mock.calls[0][0].address).toBe("Signer2");
    phantom.change([]);
    expect(heard).toHaveBeenLastCalledWith(null);
    // A change of something else (the chain, a feature) is not an account change.
    phantom.change(undefined);
    expect(heard).toHaveBeenCalledTimes(2);
    stop();
    phantom.change([account("Signer3")]);
    expect(heard).toHaveBeenCalledTimes(2);
  });

  it("remembers the wallet picked last under broker:wallet, and forgets it on disconnect", () => {
    expect(rememberedWallet()).toBeNull();
    rememberWallet("Phantom");
    expect(stored.get("broker:wallet")).toBe("Phantom");
    expect(rememberedWallet()).toBe("Phantom");
    rememberWallet(null);
    expect(stored.has("broker:wallet")).toBe(false);
  });
});
