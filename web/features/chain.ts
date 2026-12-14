/**
 * Reads and writes for the pages. Both go to the page's own origin, where
 * the Worker proxies Solana devnet (`/rpc`) and the two hosted agents
 * (`/v1/*`): `worker/CONTRACT.md`.
 */
import { address, createSolanaRpc, getBase58Decoder, type Address, type Instruction } from "@solana/kit";
import { ATA_PROGRAM_ID, SYSTEM_PROGRAM_ID, TOKEN_PROGRAM_ID, ataPda, execute, fetchAccounts, instruction, r, tryDecode, w, ws, type SigningWallet } from "rollup-kit-web";
import * as broker from "../../clients/broker/src/index.ts";
import type { MarketSymbol, Snapshot } from "../../worker/src/coingecko.ts";
import { agentRefusal, belowMinimum, type AgentStatus, type Decision, type Heartbeat, type HouseStatus, type Market, type Report, type Trail } from "./model.ts";

const BUILD = {
  NEXT_PUBLIC_BROKER_PROGRAM_ID: process.env.NEXT_PUBLIC_BROKER_PROGRAM_ID,
  NEXT_PUBLIC_USDC_MINT: process.env.NEXT_PUBLIC_USDC_MINT,
  NEXT_PUBLIC_AGENT_ADDRESS: process.env.NEXT_PUBLIC_AGENT_ADDRESS,
};
/** The build values a page cannot work without and this build lacks. */
export const MISSING = Object.entries(BUILD).filter(([, value]) => !value).map(([name]) => name);
const env = (name: keyof typeof BUILD) => {
  const value = BUILD[name];
  if (!value) throw new Error(`${name} is not set for this build.`);
  return address(value);
};

// Static HTML is built with no origin and makes no call; in the browser it is the page's own.
const ORIGIN = typeof window === "undefined" ? "https://broker.invalid" : window.location.origin;

/** Everything here is public and set at build time. */
export const CONFIG = {
  get program() {
    return env("NEXT_PUBLIC_BROKER_PROGRAM_ID");
  },
  /** The program's quote token: on devnet Orca's devUSDC, a test dollar. */
  get usdcMint() {
    return env("NEXT_PUBLIC_USDC_MINT");
  },
  /** The agent wallet every new mandate names. */
  get agent() {
    return env("NEXT_PUBLIC_AGENT_ADDRESS");
  },
  /** The house agent's wallet, to label what it signed. Optional: the house's own status names it too. */
  house: process.env.NEXT_PUBLIC_HOUSE_ADDRESS || null,
  worker: ORIGIN,
  l1Rpc: `${ORIGIN}/rpc`,
  cluster: "devnet",
};

export const rpc = createSolanaRpc(CONFIG.l1Rpc);

const base58 = (bytes: Uint8Array) => getBase58Decoder().decode(bytes);
const fromBase64 = (text: string) => Uint8Array.from(atob(text), (c) => c.charCodeAt(0));

/** A read of the chain through `/rpc`. Whatever went wrong on the way is one sentence that is true. */
async function onChain<T>(read: () => Promise<T>): Promise<T> {
  try {
    return await read();
  } catch (e) {
    const status = (e as { context?: { statusCode?: number } })?.context?.statusCode;
    throw new Error(status === 429 ? "Too many chain reads from this network. They resume within a minute." : "Solana devnet did not answer.");
  }
}

/** The program's accounts of one kind whose bytes at `at` are `bytes` (base58). */
function programAccounts(layout: { size: number; disc: string }, at: number, bytes: string) {
  return onChain(() => rpc
    .getProgramAccounts(CONFIG.program, {
      encoding: "base64",
      filters: [
        { dataSize: BigInt(layout.size) },
        { memcmp: { offset: 0n, bytes: base58(new TextEncoder().encode(layout.disc)) as never, encoding: "base58" } },
        { memcmp: { offset: BigInt(at), bytes: bytes as never, encoding: "base58" } },
      ],
    })
    .send());
}

export interface MandateRow {
  address: Address;
  mandate: broker.Mandate;
}

/** The wallet's mandates, newest first. */
export async function fetchMandates(owner: Address): Promise<MandateRow[]> {
  const found = await programAccounts(broker.LAYOUTS.Mandate, broker.LAYOUTS.Mandate.fields.owner, owner);
  const rows: MandateRow[] = [];
  for (const { pubkey, account } of found) {
    const mandate = tryDecode(fromBase64(account.data[0]), broker.decodeMandate);
    if (mandate) rows.push({ address: pubkey, mandate });
  }
  return rows.sort((a, b) => Number(b.mandate.createdAt - a.mandate.createdAt));
}

export interface AuctionRow {
  address: Address;
  listing: broker.Listing;
  /** The mandate the block is sold for; `null` if it could not be read. */
  mandate: broker.Mandate | null;
}

/** Every listing whose auction is not cleared yet, soonest deadline first, read from the program's accounts. */
export async function fetchOpenAuctions(): Promise<AuctionRow[]> {
  const found = await programAccounts(broker.LAYOUTS.Listing, broker.LAYOUTS.Listing.fields.status, base58(Uint8Array.of(broker.ListingStatus.Open)));
  const rows = found.flatMap(({ pubkey, account }) => {
    const listing = tryDecode(fromBase64(account.data[0]), broker.decodeListing);
    return listing ? [{ address: pubkey, listing }] : [];
  });
  const mandates = await onChain(() => fetchAccounts(rpc, rows.map((row) => row.listing.mandate)));
  return rows
    .map((row, at) => ({ ...row, mandate: mandates[at]?.owner === CONFIG.program ? tryDecode(mandates[at], broker.decodeMandate) : null }))
    .sort((a, b) => Number(a.listing.deadline - b.listing.deadline));
}

export interface MandateView {
  mandate: broker.Mandate;
  /** The latest listing; `null` before the agent lists a block. */
  listing: broker.Listing | null;
  /** That listing's book of bids; `null` before the auction opens and once the book is closed. */
  book: broker.Book | null;
}

export async function fetchMandate(key: Address): Promise<MandateView | null> {
  const [account] = await onChain(() => fetchAccounts(rpc, [key]));
  const mandate = account?.owner === CONFIG.program ? tryDecode(account, broker.decodeMandate) : null;
  if (!mandate || await broker.mandatePda(CONFIG.program, mandate.owner, mandate.id) !== key) throw new Error("Mandate not found on Solana devnet.");
  if (mandate.listings === 0) return { mandate, listing: null, book: null };
  const at = await broker.listingPda(CONFIG.program, key, mandate.listings - 1);
  const [listing, book] = await onChain(async () => fetchAccounts(rpc, [at, await broker.bookPda(CONFIG.program, at)]));
  return { mandate, listing: tryDecode(listing, broker.decodeListing), book: tryDecode(book, broker.decodeBook) };
}

export interface Holdings {
  lamports: bigint;
  /** Atoms of the sale token; zero when the wallet has no account for it. */
  token: bigint;
  usdc: bigint;
}

/** What the wallet holds of SOL, the sale token and the quote token, in one read. */
export async function fetchHoldings(owner: Address, mint: Address): Promise<Holdings> {
  const [wallet, token, usdc] = await onChain(async () => fetchAccounts(rpc, [owner, await ataPda(owner, mint), await ataPda(owner, CONFIG.usdcMint)]));
  // An SPL token account keeps its amount at byte 64.
  const amount = (account: typeof token) => account?.owner === TOKEN_PROGRAM_ID && account.data.length >= 72 ? new DataView(account.data.buffer, account.data.byteOffset).getBigUint64(64, true) : 0n;
  return { lamports: wallet?.lamports ?? 0n, token: amount(token), usdc: amount(usdc) };
}

/** The services write their refusals as lower-case sentences. */
const sentence = (text: unknown) => typeof text === "string" && text ? `${text[0].toUpperCase()}${text.slice(1).replace(/\.$/, "")}.` : null;

async function worker<T>(path: string, init?: RequestInit): Promise<T> {
  let response: Response;
  try {
    response = await fetch(`${CONFIG.worker}${path}`, { signal: AbortSignal.timeout(30_000), ...init });
  } catch {
    throw new Error("The Broker service did not answer.");
  }
  const body = (await response.json().catch(() => ({}))) as T & { error?: string };
  if (!response.ok) throw new Error(sentence(body.error) ?? `The service answered ${response.status}.`);
  return body;
}

export const fetchAgentStatus = () => worker<AgentStatus>("/v1/agent/status");
export const fetchHouseStatus = () => worker<HouseStatus>("/v1/house/status");
export const fetchHeartbeat = () => worker<Heartbeat>("/v1/heartbeat");
/** The devnet markets the seller agent measures: the only tokens a mandate can be opened for here. */
export const fetchMarkets = async () => (await worker<{ markets: Market[] }>("/v1/markets")).markets;
/** The agent's decisions across every mandate, newest first. */
export const fetchActivity = async (limit: number) => (await worker<{ decisions: Decision[] }>(`/v1/activity?limit=${limit}`)).decisions;
export const fetchDecisions = async (mandate: string) => (await worker<{ decisions: Decision[] }>(`/v1/mandates/${mandate}/decisions`)).decisions;
export const fetchReport = async (mandate: string) => (await worker<{ report: Report }>(`/v1/mandates/${mandate}/report`)).report;
/** Every transaction of the mandate, its listings and their books, read from Solana by the seller agent. */
export const fetchTrail = (mandate: string) => worker<Trail>(`/v1/mandates/${mandate}/trail`);
/** Mainnet pool depth, fee and five-minute net buying from CoinGecko, for the planner. Nothing on devnet is priced or executed from it. */
export const fetchReference = (symbol: MarketSymbol) => worker<Snapshot>(`/v1/market?symbol=${symbol}`);
/** Asks the faucet for a starter kit: one transaction the faucet key signs and pays. A refusal is the faucet's own sentence. */
export const requestKit = (wallet: string) =>
  worker<{ signature: string }>("/v1/faucet", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ address: wallet }), signal: AbortSignal.timeout(70_000) });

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
  if (!config || config.usdcMint !== CONFIG.usdcMint) throw new Error("Broker configuration or quote token mismatch. Check that the wallet is on devnet.");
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

/**
 * The one transaction that starts a mandate: tokens into the vault, the
 * agent named. Nothing is built, so nothing can be signed, unless a status
 * read made just now says the hosted agent is the one this build names, is
 * ticking, and would work a mandate of this size.
 */
export async function createMandateInstructions(owner: Address, id: bigint, form: NewMandate, expectedDecimals: number): Promise<Instruction[]> {
  const status = await fetchAgentStatus().catch(() => null);
  const refusal = agentRefusal(status, CONFIG, Math.floor(Date.now() / 1000)) ?? belowMinimum(status, broker.cost(form.qtyTotal, form.minPx));
  if (refusal) throw new Error(refusal);
  const [mint, settings] = await onChain(async () => fetchAccounts(rpc, [form.mint, await broker.configPda(CONFIG.program)]));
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

/** Signs and sends on devnet; a program refusal comes back as a sentence. One status poll a second keeps a pending transaction inside the RPC proxy's per-address budget. */
export const send = (wallet: SigningWallet, instructions: Instruction[]) =>
  execute(rpc as never, wallet, instructions, { chain: "solana:devnet", explain: broker.explain, pollMs: 1000, resendEvery: 6, timeoutMs: 45_000 });
