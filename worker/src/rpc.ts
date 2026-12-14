/**
 * `POST /rpc`: the browser's only way to Solana devnet. One JSON-RPC call
 * per request, from a short list of methods, and a transaction only when it
 * calls Broker, so the proxy cannot be used as a general devnet sender.
 */
import { getCompiledTransactionMessageDecoder, getTransactionDecoder } from "@solana/kit";

/** Read-only methods forwarded whatever their parameters. `getTransaction` is here for `rollup-kit-web`'s `execute`, which reads a failed transaction's logs. */
const READS = new Set([
  "getAccountInfo", "getMultipleAccounts", "getBalance", "getTokenAccountBalance", "getLatestBlockhash",
  "getSignatureStatuses", "getSlot", "getBlockTime", "getMinimumBalanceForRentExemption", "getTransaction",
]);
const TRANSACTIONS = new Set(["sendTransaction", "simulateTransaction"]);

/** Bytes of request body: any call, and a call carrying a transaction (4,096 of base64 plus 2,048 of envelope). */
export const MAX_BODY = 4_096;
export const MAX_TX_BODY = 6_144;

/** True when a top-level instruction of this base64 wire transaction (legacy or version 0) calls `program`. */
export function callsProgram(wire: string, program: string): boolean {
  try {
    const { messageBytes } = getTransactionDecoder().decode(Uint8Array.from(atob(wire), (c) => c.charCodeAt(0)));
    const message = getCompiledTransactionMessageDecoder().decode(messageBytes);
    // Legacy and version 0 carry `instructions`; the newer version 1 layout is not accepted here.
    return "instructions" in message && message.instructions.some((ix) => message.staticAccounts[ix.programAddressIndex] === program);
  } catch {
    return false;
  }
}

export interface Refusal {
  status: number;
  code: number;
  message: string;
}

/** The request's id, and why it is not forwarded if it is not. `program` is the Broker program; unset refuses everything that names it. */
export function screen(text: string, program: string): { id: unknown; refusal?: Refusal } {
  let call: any;
  try {
    call = JSON.parse(text);
  } catch {
    return { id: null, refusal: { status: 400, code: -32600, message: "the request is not JSON" } };
  }
  if (Array.isArray(call)) return { id: null, refusal: { status: 400, code: -32600, message: "batches are not accepted: send one call per request" } };
  if (call === null || typeof call !== "object" || typeof call.method !== "string") return { id: null, refusal: { status: 400, code: -32600, message: "not a JSON-RPC call" } };
  const id = call.id ?? null;
  const params: unknown[] = Array.isArray(call.params) ? call.params : [];
  const refuse = (status: number, code: number, message: string) => ({ id, refusal: { status, code, message } });

  if (!TRANSACTIONS.has(call.method) && text.length > MAX_BODY) return refuse(413, -32600, "the request is too large");
  if (READS.has(call.method)) return { id };
  if (call.method === "getProgramAccounts") {
    return program && params[0] === program ? { id } : refuse(403, -32602, "getProgramAccounts is served for the Broker program only");
  }
  if (TRANSACTIONS.has(call.method)) {
    if ((params[1] as { encoding?: unknown } | undefined)?.encoding !== "base64" || typeof params[0] !== "string") return refuse(403, -32602, "send the transaction as base64, with encoding set to base64");
    return program && callsProgram(params[0], program) ? { id } : refuse(403, -32602, "only transactions that call the Broker program are forwarded");
  }
  return refuse(403, -32601, `${call.method.slice(0, 40)} is not served here`);
}
