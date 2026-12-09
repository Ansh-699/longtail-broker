/** The wallet that signs the owner's three transactions: Privy's embedded wallet, once the person is logged in. */
import { noSigner, privySigner, type PrivySignTransaction, type SigningWallet } from "rollup-kit-web";

export function ownerSigner<W extends { address: string }>(authenticated: boolean, sign: PrivySignTransaction<W>, wallet: W | null | undefined): SigningWallet {
  return authenticated ? privySigner(sign, wallet) : noSigner;
}
