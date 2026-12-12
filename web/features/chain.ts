/** Reads and writes for the pages: the program on Solana, and the Worker for everything else. */
import { address, createSolanaRpc, getBase58Decoder, type Address, type Instruction } from "@solana/kit";
import { ATA_PROGRAM_ID, SYSTEM_PROGRAM_ID, TOKEN_PROGRAM_ID, ataPda, execute, fetchAccounts, instruction, r, tryDecode, w, ws, type SigningWallet } from "rollup-kit-web";
import * as broker from "../../clients/broker/src/index.ts";
import type { Decision, Depth, Report } from "./model.ts";

const env = (value: string | undefined, name: string) => {
  if (!value) throw new Error(`${name} is not set for this build.`);
  return value;
};

// The static simulation captures no host in its assets. Only the browser
// reads sample accounts, from the matching read-only Worker on this origin.
const sampleOrigin = process.env.NEXT_PUBLIC_BROKER_SAME_ORIGIN === "1"
  && process.env.NEXT_PUBLIC_BROKER_REHEARSAL === "1"
  ? (typeof window === "undefined" ? "https://sample.invalid" : window.location.origin)
  : undefined;

/** Everything here is public and set at build time. */
export const CONFIG = {
  get program() {
    return address(env(process.env.NEXT_PUBLIC_BROKER_PROGRAM_ID, "NEXT_PUBLIC_BROKER_PROGRAM_ID"));
  },
  get usdcMint() {
    return address(env(process.env.NEXT_PUBLIC_USDC_MINT, "NEXT_PUBLIC_USDC_MINT"));
  },
  /** The agent wallet every new mandate names. */
  get agent() {
    return address(env(process.env.NEXT_PUBLIC_AGENT_ADDRESS, "NEXT_PUBLIC_AGENT_ADDRESS"));
  },
  get worker() {
    return sampleOrigin ?? env(process.env.NEXT_PUBLIC_WORKER_URL, "NEXT_PUBLIC_WORKER_URL").replace(/\/+$/, "");
  },
  l1Rpc: sampleOrigin ? `${sampleOrigin}/rpc` : process.env.NEXT_PUBLIC_L1_RPC_URL ?? "https://api.devnet.solana.com",
  cluster: process.env.NEXT_PUBLIC_CLUSTER ?? "devnet",
};

export const rpc = createSolanaRpc(CONFIG.l1Rpc);

const base58 = (bytes: Uint8Array) => getBase58Decoder().decode(bytes);
const fromBase64 = (text: string) => Uint8Array.from(atob(text), (c) => c.charCodeAt(0));

export interface MandateRow {
  address: Address;
  mandate: broker.Mandate;
}

/** The wallet's mandates, newest first. */
export async function fetchMandates(owner: Address): Promise<MandateRow[]> {
  const { size, disc, fields } = broker.LAYOUTS.Mandate;
  const found = await rpc
    .getProgramAccounts(CONFIG.program, {
      encoding: "base64",
      filters: [
        { dataSize: BigInt(size) },
        { memcmp: { offset: 0n, bytes: base58(new TextEncoder().encode(disc)) as never, encoding: "base58" } },
        { memcmp: { offset: BigInt(fields.owner), bytes: owner as never, encoding: "base58" } },
      ],
    })
    .send();
  const rows: MandateRow[] = [];
  for (const { pubkey, account } of found) {
    const mandate = tryDecode(fromBase64(account.data[0]), broker.decodeMandate);
    if (mandate) rows.push({ address: pubkey, mandate });
  }
  return rows.sort((a, b) => Number(b.mandate.createdAt - a.mandate.createdAt));
}

export interface MandateView {
  mandate: broker.Mandate;
  /** The latest listing, as mainnet last saw it. While it is in the rollup this is its state when it left. */
  listing: broker.Listing | null;
}

export async function fetchMandate(key: Address): Promise<MandateView | null> {
  const [account] = await fetchAccounts(rpc, [key]);
  const mandate = account?.owner === CONFIG.program ? tryDecode(account, broker.decodeMandate) : null;
  if (!mandate || await broker.mandatePda(CONFIG.program, mandate.owner, mandate.id) !== key) throw new Error("Mandate not found on this network.");
  if (mandate.listings === 0) return { mandate, listing: null };
  const [listing] = await fetchAccounts(rpc, [await broker.listingPda(CONFIG.program, key, mandate.listings - 1)]);
  return { mandate, listing: tryDecode(listing, broker.decodeListing) };
}

async function worker<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(`${CONFIG.worker}${path}`, { signal: AbortSignal.timeout(30_000), ...init });
  const body = (await response.json().catch(() => ({}))) as T & { error?: string };
  if (!response.ok && response.status !== 422) throw new Error(body.error ?? `The service answered ${response.status}.`);
  return body;
}

export interface TokenInfo {
  mint: string;
  name: string | null;
  symbol: string | null;
  decimals: number | null;
  priceUsd: number | null;
  attribution: string;
}

export async function fetchToken(mint: string): Promise<TokenInfo> {
  const token = await worker<TokenInfo>(`/v1/token/${mint}`);
  if (token.mint !== mint || token.decimals === null || !Number.isInteger(token.decimals) || token.decimals < 0 || token.decimals > 18) {
    throw new Error("Token metadata is missing or unsupported. Check the mint address.");
  }
  return token;
}
export async function fetchDepth(mint: string, decimals: number) {
  const pool = await worker<Depth & { attribution: string }>(`/v1/pools/${mint}?decimals=${decimals}`);
  if (![pool.rUsdc, pool.rToken, pool.midPx].every(n => typeof n === "string" && /^\d{1,20}$/.test(n) && BigInt(n) > 0n && BigInt(n) < 1n << 64n) ||
      !Number.isInteger(pool.feeBps) || pool.feeBps < 0 || pool.feeBps >= 10_000) {
    throw Error("No reliable pool estimate. Wait for a fresh quote.");
  }
  return pool;
}
/** The report's market line: 15-minute closes of the token's deepest pool, in dollars per whole token. */
export const fetchChart = (mint: string) => worker<{ pool: string; points: [number, number][] }>(`/v1/chart/${mint}`);
export const fetchDecisions = async (mandate: string) => (await worker<{ decisions: Decision[] }>(`/v1/mandates/${mandate}/decisions`)).decisions;
export const fetchReport = async (mandate: string) => (await worker<{ report: Report }>(`/v1/mandates/${mandate}/report`)).report;

export interface ParsedForm {
  mint: string;
  qty_total: number | string;
  min_px: number | string;
  max_slice_qty: number | string;
  min_gap: number;
  expiry: number;
}

/** The agent's reading of a sentence: a form to confirm, or the fields it could not fill. */
export const parseSentence = (accessToken: string, text: string, mint: string, decimals: number) =>
  worker<{ form?: ParsedForm; problems?: string[] }>("/v1/parse", {
    method: "POST",
    headers: { authorization: `Bearer ${accessToken}`, "content-type": "application/json" },
    body: JSON.stringify({ text, mint, decimals }),
  });

/** The Associated Token program's `CreateIdempotent`: makes sure `owner` can be paid in `mint`. */
async function ensureTokenAccount(payer: Address, owner: Address, mint: Address): Promise<Instruction> {
  return instruction(ATA_PROGRAM_ID, new Uint8Array([1]), [ws(payer), w(await ataPda(owner, mint)), r(owner), r(mint), r(SYSTEM_PROGRAM_ID), r(TOKEN_PROGRAM_ID)]);
}

export interface NewMandate {
  mint: Address;
  qtyTotal: bigint;
  minPx: bigint;
  maxSliceQty: bigint;
  minGap: number;
  expiry: bigint;
}

/** The safe default is the single-ledger SPL path with commit and reveal.
 * In a test build only, a pinned validator enables experimental custody.
 * This preflight cannot protect other clients or recover a frozen listing. */
export function checkFunding(config: broker.Config | null, secondsLeft: number, expectedValidator = process.env.NEXT_PUBLIC_TEST_VALIDATOR) {
  if (!config || config.usdcMint !== CONFIG.usdcMint) throw new Error("Broker configuration or USDC mint mismatch. Check the network.");
  if (config.pause) throw new Error("The operator paused new sales. You can still cancel or close an existing mandate.");
  if (config.validator !== SYSTEM_PROGRAM_ID) {
    if (!["devnet", "localnet"].includes(CONFIG.cluster) || config.validator !== expectedValidator || config.bidMode !== broker.BidMode.Direct) {
      throw new Error("Private custody can freeze withdrawals. Use a single-ledger deployment with commit and reveal.");
    }
  } else if (config.bidMode !== broker.BidMode.CommitReveal || !config.revealSecs || config.revealSecs > broker.MAX_REVEAL_SECONDS) {
    throw new Error("This public ledger needs commit and reveal before funding a sale.");
  }
  if (secondsLeft <= 300 + config.revealSecs) throw new Error("Extend the deadline so a five-minute auction and disclosure window can finish.");
}

/** The one transaction that starts a mandate: tokens into the vault, the agent named. */
export async function createMandateInstructions(owner: Address, id: bigint, form: NewMandate, expectedDecimals: number): Promise<Instruction[]> {
  const [mint, settings] = await fetchAccounts(rpc, [form.mint, await broker.configPda(CONFIG.program)]);
  if (mint?.owner !== TOKEN_PROGRAM_ID || mint.data.length !== 82 || mint.data[45] !== 1 || mint.data[44] !== expectedDecimals) {
    throw new Error("Token details disagree with the mint on Solana. Check the address before signing.");
  }
  const config = settings?.owner === CONFIG.program ? tryDecode(settings, broker.decodeConfig) : null;
  checkFunding(config, Number(form.expiry) - Math.floor(Date.now() / 1000));
  return [
    // So that closing can always pay the proceeds out.
    await ensureTokenAccount(owner, owner, CONFIG.usdcMint),
    await broker.createMandate(CONFIG.program, { owner, id, agent: CONFIG.agent, usdcMint: CONFIG.usdcMint, ...form }),
  ];
}

export const cancelInstructions = (owner: Address, mandate: Address): Instruction[] => [broker.cancelMandate(CONFIG.program, { owner, mandate })];

export async function closeInstructions(caller: Address, mandate: Address, state: broker.Mandate): Promise<Instruction[]> {
  return [
    await ensureTokenAccount(caller, state.owner, state.mint),
    await ensureTokenAccount(caller, state.owner, CONFIG.usdcMint),
    await broker.closeMandate(CONFIG.program, { caller, mandate, owner: state.owner, mint: state.mint, usdcMint: CONFIG.usdcMint }),
  ];
}

/** Signs and sends on mainnet; a program refusal comes back as a sentence. */
export const send = (wallet: SigningWallet, instructions: Instruction[]) =>
  execute(rpc as never, wallet, instructions, { chain: CONFIG.cluster === "mainnet" ? "solana:mainnet" : "solana:devnet", explain: broker.explain, pollMs: 500, resendEvery: 6, timeoutMs: 45_000 });
