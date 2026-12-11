import { address, appendTransactionMessageInstructions, createTransactionMessage, getTransactionMessageSize, pipe, setTransactionMessageFeePayer, setTransactionMessageLifetimeUsingBlockhash, type Blockhash, type Instruction } from "@solana/kit";
import { computeUnitLimit } from "rollup-kit-web";
import { describe, expect, it } from "vitest";

import * as broker from "../src/index.ts";

/** A legacy transaction's limit, which the agent and the scripts send. */
const LIMIT = 1232;
const program = address("7dJANDkWDDN93tYiC5N7sfbWZEUWD1kGgky7vPfhjDaw");
const [agent, owner, mint, usdcMint, validator] = [
  "8SFqwqnq4whPhs8icwHA2hQg3hUoN1qrCLK1SBx3WKwe",
  "9tx4seFJySyuKkR9TyJJYdrvejBnJWVDSwBSKFCxXFxk",
  "8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR",
  "CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8",
  "mAGicPQYBMvcYveUZA5F5UNNwyHvfYh5xkLS2Fr1mev",
].map((key) => address(key));

/** The bytes of a transaction carrying `instructions` as the agent sends them: its compute limit first, the agent paying. */
function size(instructions: Instruction[]): number {
  return getTransactionMessageSize(
    pipe(
      createTransactionMessage({ version: "legacy" }),
      (m) => setTransactionMessageFeePayer(agent, m),
      (m) => setTransactionMessageLifetimeUsingBlockhash({ blockhash: "11111111111111111111111111111111" as Blockhash, lastValidBlockHeight: 0n }, m),
      (m) => appendTransactionMessageInstructions([computeUnitLimit(400_000), ...instructions], m),
    ),
  );
}

const keys = (instructions: Instruction[]) => new Set(instructions.flatMap((ix) => [ix.programAddress, ...(ix.accounts ?? []).map((a) => a.address)])).size;

describe("a private listing's transactions fit Solana's 1,232 bytes", () => {
  // The block has to be deposited into an eata in the transaction that
  // delegates it: anyone may delegate an undelegated eata, balance and all,
  // to a validator nobody runs. list_block and delegate_listing together are
  // 39 accounts, 1,473 bytes when the deposit was in list_block (measured
  // 11 Dec 2026): too many for one transaction. So delegate_listing makes
  // the deposit itself, and must keep fitting.
  it("deposits in the transaction that delegates, which fits; listing and delegating together would not", async () => {
    const mandate = await broker.mandatePda(program, owner, 0);
    const nonce = "0102030405060708";
    const list = await broker.listBlockPrivate(program, { agent, mandate, n: 0, mint, usdcMint, blockQty: 400n, deadline: 1n, bidLock: 640n, nonce });
    const delegate = await broker.delegateListingPrivate(program, { agent, mandate, n: 0, mint, usdcMint, custodyNonce: nonce });
    const [one, two, both] = [size([list]), size([delegate]), size([list, delegate])];
    console.log(`list_block ${one} bytes (${keys([list])} keys), delegate_listing with the deposit ${two} bytes (${keys([delegate])} keys), both ${both} bytes (${keys([list, delegate])} keys); the limit ${LIMIT}`);
    expect(one).toBeLessThanOrEqual(LIMIT);
    expect(two).toBeLessThanOrEqual(LIMIT);
    expect(both).toBeGreaterThan(LIMIT);
    void validator;
  });
});
