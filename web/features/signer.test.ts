import { describe, expect, it, vi } from "vitest";
import {
  appendTransactionMessageInstruction, blockhash, compileTransaction, createTransactionMessage,
  generateKeyPairSigner, getTransactionDecoder, getTransactionEncoder, pipe,
  setTransactionMessageFeePayer, setTransactionMessageLifetimeUsingBlockhash, verifySignature,
} from "@solana/kit";
import { keyPairSigner } from "rollup-kit-web";
import { cancelMandate } from "../../clients/broker/src/index.ts";
import { ownerSigner } from "./signer.ts";

const linked = (address: string) => ({ type: "wallet", chainType: "solana", walletClientType: "privy", address });
const connected = (address: string) => ({ address, standardWallet: { isPrivyWallet: true } });

describe("Broker's Privy owner", () => {
  it("signs a cancellation only with this user's embedded Solana account, regardless of extension order", async () => {
    const [owner, other, program, mandate] = await Promise.all(Array.from({ length: 4 }, () => generateKeyPairSigner()));
    const embedded = connected(owner.address);
    const accounts = [
      { ...linked(other.address), walletClientType: "phantom" },
      { ...linked(other.address), chainType: "ethereum" },
      linked(owner.address),
    ];
    const wallets = [
      { address: other.address, standardWallet: {} },
      { address: owner.address, standardWallet: {} },
      connected(other.address),
      embedded,
    ];
    const signer = ownerSigner(true, accounts, wallets, async ({ transaction, wallet, chain }) => {
      expect(wallet).toBe(embedded);
      expect(chain).toBe("solana:devnet");
      return { signedTransaction: await keyPairSigner(owner).signTransaction(transaction) };
    });
    expect(signer.address).toBe(owner.address);
    const message = pipe(
      createTransactionMessage({ version: 0 }),
      m => setTransactionMessageFeePayer(owner.address, m),
      m => setTransactionMessageLifetimeUsingBlockhash({ blockhash: blockhash(other.address), lastValidBlockHeight: 1n }, m),
      m => appendTransactionMessageInstruction(cancelMandate(program.address, { owner: owner.address, mandate: mandate.address }), m),
    );
    const bytes = new Uint8Array(getTransactionEncoder().encode(compileTransaction(message)));
    const tx = getTransactionDecoder().decode(await signer.signTransaction(bytes, "solana:devnet"));
    expect(await verifySignature(owner.keyPair.publicKey, tx.signatures[owner.address]!, tx.messageBytes)).toBe(true);
    expect(tx.signatures[other.address]).toBeUndefined();
  });

  it("never falls back to a browser extension or previous user while the account is changing", async () => {
    const sign = vi.fn();
    const wallets = [connected("previous"), { address: "current", standardWallet: {} }];
    for (const signer of [
      ownerSigner(false, [linked("previous")], wallets, sign),
      ownerSigner(true, undefined, wallets, sign),
      ownerSigner(true, [linked("current")], wallets, sign),
      ownerSigner(true, [{ ...linked("previous"), walletClientType: "phantom" }], wallets, sign),
    ]) {
      expect(signer.address).toBeNull();
      await expect(signer.signTransaction(new Uint8Array([1]))).rejects.toThrow("No wallet selected");
    }
    expect(sign).not.toHaveBeenCalled();
  });
});
