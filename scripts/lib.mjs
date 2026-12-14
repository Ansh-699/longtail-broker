// What scripts/devnet-setup.mjs and scripts/real-journey.mjs share: Orca's
// devnet addresses, amounts as text, command-line flags, and a JSON-RPC
// client for the public devnet endpoints. The client spaces its calls,
// hands a call to the next endpoint when one refuses for load (HTTP 429),
// and sends a transaction only after its simulation passed.
//
// Nothing here reads a key file or a secret, and importing it does nothing.
import { address, appendTransactionMessageInstructions, compileTransaction, createTransactionMessage, getAddressDecoder, getBase64EncodedWireTransaction, getSignatureFromTransaction, pipe, setTransactionMessageFeePayer, setTransactionMessageFeePayerSigner, setTransactionMessageLifetimeUsingBlockhash, signTransactionMessageWithSigners } from "@solana/kit";
import { Data, TOKEN_PROGRAM_ID, ataPda, createAtaInstruction, instruction, rs, w } from "rollup-kit-web";
import { attach } from "rollup-kit-web/scripts";
import * as broker from "../clients/broker/src/index.ts";

export const DEVNET_GENESIS = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
/** Orca's devnet test dollar (classic SPL, 6 decimals; Orca holds the mint authority). Not Circle USDC. */
export const DEV_USDC = address("BRjpCHtyQLNCo8gqRUr8jtdAj5AjPYQaoqbvcZiHok1k");
export const USDC_DECIMALS = 6;
/** Orca's SOL/devUSDC pool on devnet. */
export const SOL_POOL = address("3KBZiL2g8C7tiJ32hTv5v3KM7aK9htpqTw4cTXz1HvPt");
/** The tokens Broker sells on devnet, each with its Orca pool against devUSDC. Orca's mints, not ours. */
export const MARKETS = [
  { symbol: "devSAMO", name: "Orca devnet SAMO", mint: "Jd4M8bfJG3sAkd82RsGWyEXoaBXQP7njFzBwEaCTuDa", pool: "EgxU92G34jw6QDG9RuTX9StFg1PmHuDqkRKAE5kVEiZ4", decimals: 9 },
  { symbol: "devTMAC", name: "Orca devnet TMAC", mint: "Afn8YB1p4NsoZeS5XJBZ18LTfEy5NFPwN46wapZcBQr6", pool: "H3xhLrSEyDFm6jjG42QezbvhSxF5YHW75VdGUnqeEg5y", decimals: 6 },
];
// MagicBlock's devnet endpoint first: the public Solana node answers 429 to several reads these scripts make.
export const DEVNET_RPC = "https://rpc.magicblock.app/devnet";
export const DEVNET_RPC_FALLBACK = "https://api.devnet.solana.com";

export const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
/** JSON with bigints as decimal strings. */
export const json = (value, indent) => JSON.stringify(value, (_, v) => (typeof v === "bigint" ? v.toString() : v), indent);
export const explorer = (signature) => `https://explorer.solana.com/tx/${signature}?cluster=devnet`;

/** A whole number given as text. */
export function whole(text, what) {
  if (!/^\d+$/.test(text)) throw new Error(`${what} is a whole number: ${text}`);
  return Number(text);
}
/** A decimal amount of whole units as atoms: `atoms("0.25", 9)` is 250,000,000n. */
export function atoms(text, decimals, what) {
  const match = /^(\d+)(?:\.(\d+))?$/.exec(text);
  if (!match || (match[2] ?? "").length > decimals) throw new Error(`${what} is an amount with at most ${decimals} decimals: ${text}`);
  return BigInt(match[1]) * 10n ** BigInt(decimals) + BigInt((match[2] ?? "").padEnd(decimals, "0") || "0");
}
/** Atoms as whole units, for people. */
export function units(amount, decimals) {
  const text = BigInt(amount).toString().padStart(decimals + 1, "0");
  const fraction = text.slice(text.length - decimals).replace(/0+$/, "");
  return `${text.slice(0, text.length - decimals)}${fraction ? `.${fraction}` : ""}`;
}

/**
 * Every occurrence of each `--name` of `takes` (`{ name: how many values
 * follow it }`), each with its values. An argument that is not in `takes`,
 * or a flag short of its values, throws.
 */
export function flags(argv, takes) {
  const given = Object.fromEntries(Object.keys(takes).map((name) => [name, []]));
  for (let i = 0; i < argv.length; i++) {
    const name = argv[i].startsWith("--") ? argv[i].slice(2) : null;
    if (name === null || !Object.hasOwn(takes, name)) throw new Error(`unknown argument ${argv[i]}`);
    const values = argv.slice(i + 1, i + 1 + takes[name]);
    if (values.length !== takes[name] || values.some((value) => value.startsWith("--"))) throw new Error(`--${name} takes ${takes[name]} value${takes[name] === 1 ? "" : "s"}`);
    given[name].push(values);
    i += takes[name];
  }
  return given;
}

export const bytes = (account) => new Uint8Array(Buffer.from(account.data[0], "base64"));
/** The amount in a token account as `accounts` returns it; 0 for none. */
export const tokenAmount = (found) => (found && found.data.length >= 72 ? new DataView(found.data.buffer, found.data.byteOffset).getBigUint64(64, true) : 0n);
export const key32 = (data, at) => getAddressDecoder().decode(data.subarray(at, at + 32));

/** `amount` atoms of `mint` from `from`'s associated token account to `to`'s, which `from` pays to create if it is missing. */
export const tokenTransfer = async (from, to, mint, amount) => [await createAtaInstruction(from, to, mint), instruction(TOKEN_PROGRAM_ID, new Data(3).u64(amount), [w(await ataPda(from, mint)), w(await ataPda(to, mint)), rs(from)])];

/** The transaction error of a simulation with the program's sentence for it and the end of its logs. */
export function failure(label, value) {
  const logs = value.logs ?? [];
  const sentence = broker.explain(value.err) ?? broker.explain(logs.join("\n"));
  return Object.assign(new Error(`${label}: ${sentence ? `${sentence} ` : ""}${json(value.err)}\n${logs.slice(-12).join("\n")}`), { err: value.err, logs });
}

/** A JSON-RPC client over `urls`, the first preferred. */
export function connect(urls) {
  const endpoints = urls.filter(Boolean);

  /**
   * One JSON-RPC call, spaced. An endpoint that refuses for load (429) or
   * cannot be reached hands the call to the next one; anything else the RPC
   * answers is the answer.
   */
  async function call(method, params = []) {
    let last;
    for (let attempt = 0; attempt < 3 * endpoints.length; attempt++) {
      const url = endpoints[attempt % endpoints.length];
      await wait(attempt < endpoints.length ? 150 : 1_000 * attempt);
      let body;
      try {
        const response = await fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: json({ jsonrpc: "2.0", id: 1, method, params }) });
        if (response.status === 429 || response.status >= 500) throw new Error(`HTTP ${response.status}`);
        body = await response.json();
        if (body.error?.code === 429) throw new Error(body.error.message);
      } catch (error) {
        last = new Error(`${method} at ${new URL(url).host}: ${error.message}`);
        continue;
      }
      if (body.error) throw Object.assign(new Error(`${method}: ${json(body.error)}`), { rpc: body.error });
      return body.result;
    }
    throw last ?? new Error("no RPC endpoint is left to ask");
  }

  /** `[{ owner, lamports, executable, data } | null]` for every address, a hundred to a call. */
  async function accounts(addresses) {
    const found = [];
    for (let at = 0; at < addresses.length; at += 100) {
      const { value } = await call("getMultipleAccounts", [addresses.slice(at, at + 100), { encoding: "base64", commitment: "confirmed" }]);
      found.push(...value.map((account) => (account ? { owner: account.owner, lamports: BigInt(account.lamports), executable: account.executable, data: bytes(account) } : null)));
    }
    return found;
  }
  const account = async (key) => (await accounts([key]))[0];

  /** A version 0 message of `instructions` on the latest blockhash; `payer` sets who pays (an address, or a signer). */
  async function message(instructions, payer) {
    const { value: latest } = await call("getLatestBlockhash", [{ commitment: "confirmed" }]);
    const lifetime = { blockhash: latest.blockhash, lastValidBlockHeight: BigInt(latest.lastValidBlockHeight) };
    return pipe(createTransactionMessage({ version: 0 }), payer, (m) => setTransactionMessageLifetimeUsingBlockhash(lifetime, m), (m) => appendTransactionMessageInstructions(instructions, m));
  }

  /** Simulates `instructions` paid by the address `payer`. Nothing is signed: the RPC is told not to look at signatures. */
  async function simulate(instructions, payer, read = []) {
    const unsigned = getBase64EncodedWireTransaction(compileTransaction(await message(instructions, (m) => setTransactionMessageFeePayer(payer, m))));
    const { value } = await call("simulateTransaction", [unsigned, { encoding: "base64", sigVerify: false, replaceRecentBlockhash: true, commitment: "confirmed", ...(read.length ? { accounts: { encoding: "base64", addresses: read } } : {}) }]);
    return value;
  }

  /**
   * Keeps only the endpoints that answer as Solana devnet. Throws when the
   * first one is another cluster, or when none is left.
   */
  async function devnetOnly() {
    for (const url of [...endpoints]) {
      const ask = () => fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: json({ jsonrpc: "2.0", id: 1, method: "getGenesisHash", params: [] }) }).then((answer) => answer.json()).catch((error) => ({ error: error.message }));
      let response = await ask();
      for (let again = 1; again <= 3 && !response.result; again++) {
        await wait(1_000 * again);
        response = await ask();
      }
      if (response.result === DEVNET_GENESIS) continue;
      if (url === urls[0] && response.result) throw new Error(`${new URL(url).origin} is not Solana devnet (genesis ${response.result}): this script only runs there`);
      // An endpoint that cannot say it is devnet is not asked anything else.
      endpoints.splice(endpoints.indexOf(url), 1);
      console.log(`not using ${new URL(url).origin}: it did not answer as devnet (${json(response.error ?? response.result)})`);
      await wait(150);
    }
    if (!endpoints.length) throw new Error("no RPC answered as Solana devnet");
  }

  /**
   * Sends one transaction paid by the signer `payer` (plus `extra` signers)
   * and returns its signature once confirmed. It is simulated first, and
   * only a transaction that passes is signed and sent, once: the same bytes
   * again while the cluster has not seen them. A failure throws with the
   * program's sentence for it.
   */
  async function send(label, instructions, payer, extra = []) {
    const simulated = await simulate(instructions, payer.address);
    if (simulated.err) throw failure(`${label} was not sent: its simulation failed`, simulated);
    const signers = [payer, ...extra];
    const signed = await signTransactionMessageWithSigners(await message(instructions.map((ix) => attach(ix, signers)), (m) => setTransactionMessageFeePayerSigner(payer, m)));
    const [signature, encoded] = [getSignatureFromTransaction(signed), getBase64EncodedWireTransaction(signed)];
    const submit = () => call("sendTransaction", [encoded, { encoding: "base64", preflightCommitment: "confirmed" }]);
    await submit();
    for (let poll = 0; poll < 60; poll++) {
      await wait(1_500);
      const status = await call("getSignatureStatuses", [[signature]]).then((found) => found.value[0]).catch(() => undefined);
      if (status?.err) throw Object.assign(new Error(`${label} failed on chain: ${broker.explain(status.err) ?? ""} ${json(status.err)} (${signature})`), { err: status.err, signature });
      if (status?.confirmationStatus === "confirmed" || status?.confirmationStatus === "finalized") return signature;
      // A duplicate is refused once the first is being processed: that is fine.
      if (status === null && poll % 3 === 2) await submit().catch(() => {});
    }
    throw Object.assign(new Error(`${label}: not confirmed after 90 s. Look up ${signature} before running this again: it may still land.`), { signature });
  }

  /** A Whirlpool as it is now, with the tick arrays that exist for a swap paying in `mintIn`. */
  async function pool(key, mintIn) {
    const found = await account(key);
    if (!found) throw new Error(`no account at pool ${key}`);
    if (found.owner !== broker.WHIRLPOOL_PROGRAM_ID) throw new Error(`pool ${key} is owned by ${found.owner}, not the Whirlpool program`);
    const state = broker.decodeWhirlpool(found.data);
    const candidates = await broker.tickArrays(key, state, broker.sellsA(state, mintIn));
    const exists = (await accounts(candidates)).map((array) => array?.owner === broker.WHIRLPOOL_PROGRAM_ID);
    return { state, tickArrays: broker.usableTickArrays(candidates, exists) };
  }

  return { endpoints, call, accounts, account, simulate, send, devnetOnly, pool };
}
