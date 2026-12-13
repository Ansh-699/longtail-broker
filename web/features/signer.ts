/** Privy's Solana hook can return extensions and wallets from a previous session. */
import { embeddedSolanaWallet, noSigner, privySigner, type PrivySignTransaction, type SigningWallet } from "rollup-kit-web";

type WalletInputs = Parameters<typeof embeddedSolanaWallet>;

export function ownerSigner<W extends WalletInputs[1][number]>(
  authenticated: boolean,
  linked: WalletInputs[0],
  wallets: readonly W[],
  sign: PrivySignTransaction<W>,
): SigningWallet {
  return authenticated ? privySigner(sign, embeddedSolanaWallet(linked, wallets)) : noSigner;
}
