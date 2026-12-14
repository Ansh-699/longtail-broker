// One real sale on Solana devnet, against the hosted services: four fresh
// wallets (a seller, two bidders, a market buyer) sign what a visitor would
// sign, and the script waits for the hosted seller agent and the hosted
// house buyer to do the rest, then checks every step on chain.
//
//   node scripts/real-journey.mjs --site <https://site> --program <id> \
//     --agent <address> --house <address> --funder <key file> \
//     [--market <mint>] [--qty 5] [--expiry-min 16] \
//     [--l1 <rpc>] [--fallback <rpc>|none] [--out <file>] [--send]
//
// Without --send it prints the plan (every step, address and endpoint) and
// exits 0. It reads nothing then: no network, no key file.
//
// With --send it refuses to start unless --site, --program, --agent, --house
// and --funder are all on the command line: nothing is guessed or taken
// from the environment. --funder is the path of a solana-keygen file; the
// script reads it, never prints the path or the key, and writes neither
// anywhere. Step 0 is read only: when a prerequisite is missing the run
// stops there, before a wallet is made or a lamport is spent.
//
// The script signs only as the funder and as the four wallets it makes. It
// never signs as the agent, the reporter or the house: it waits for the
// hosted services and reads what they did from the chain. The funder is a
// key of its own (never the program's admin). The four keys live in memory
// only; whatever happens, the last step cancels and closes what is still
// open and returns their tokens and SOL to the funder.
//
// The market buyer's purchase is a real trade by a journey wallet. It is
// there so the pool has net buying to slice into: the run shows the slice
// path executing on a real pool, not the agent answering to a market.
// devUSDC is Orca's devnet test dollar, not Circle USDC; devSAMO is Orca's
// test token.
//
// Evidence: one JSON file (--out, default journey-<UTC time>.json in the
// current directory), rewritten after every step: the addresses, every
// signature with its explorer link, each check's result, what the parse
// route answered, and the SOL the funder spent. A table on stdout. Exit
// code 1 when a check fails. About 13 minutes.
import { writeFileSync } from "node:fs";
import { address, generateKeyPairSigner, getBase58Encoder } from "@solana/kit";
import { Data, TOKEN_PROGRAM_ID, ZERO_ADDRESS, ataPda, createAtaInstruction, instruction, programDataPda, rs, transferInstruction, w } from "rollup-kit-web";
import { loadSigner } from "rollup-kit-web/scripts";
import * as broker from "../clients/broker/src/index.ts";
import { DEVNET_RPC, DEVNET_RPC_FALLBACK, DEV_USDC, MARKETS, USDC_DECIMALS, atoms, connect, explorer, flags, json, key32, tokenAmount, tokenTransfer, units, wait, whole } from "./lib.mjs";

/** What each fresh wallet is given: it pays its own fees and, the seller, the mandate's rent. */
const SOL_PER_WALLET = 12_000_000n;
/** Seconds the mandate asks between two slices. */
const GAP_SECONDS = 30;
const CLOCK = address("SysvarC1ock11111111111111111111111111111111");
const NEEDED = ["site", "program", "agent", "house", "funder"];

// --- the command line ----------------------------------------------------------
/** The options of `argv`. Throws for an argument it does not know or a value it cannot read. */
export function parse(argv) {
  const given = flags(argv, { site: 1, program: 1, agent: 1, house: 1, funder: 1, market: 1, qty: 1, "expiry-min": 1, l1: 1, fallback: 1, out: 1, send: 0 });
  const one = (name) => given[name].at(-1)?.[0] ?? null;
  const key = (name) => (one(name) ? address(one(name)) : null);
  const listed = MARKETS.find((market) => market.mint === (one("market") ?? MARKETS[0].mint));
  if (!listed) throw new Error(`--market is one of ${MARKETS.map((market) => `${market.mint} (${market.symbol})`).join(", ")}`);
  const o = {
    send: given.send.length > 0,
    site: one("site") ? new URL(one("site")).origin : null,
    program: key("program"),
    agent: key("agent"),
    house: key("house"),
    /** A path. Never printed. */
    funder: one("funder"),
    market: { ...listed, mint: address(listed.mint), pool: address(listed.pool) },
    qty: atoms(one("qty") ?? "5", listed.decimals, "--qty"),
    expiryMin: whole(one("expiry-min") ?? "16", "--expiry-min"),
    l1: new URL(one("l1") ?? DEVNET_RPC).href,
    fallback: one("fallback") === "none" ? null : new URL(one("fallback") ?? DEVNET_RPC_FALLBACK).href,
    out: one("out"),
  };
  if (o.qty === 0n) throw new Error("--qty is more than nothing");
  if (o.expiryMin < 12 || o.expiryMin > 120) throw new Error("--expiry-min is 12 to 120: the shortest auction (5 minutes), its reveal window and the slices must fit");
  if (o.agent && o.agent === o.house) throw new Error("--agent and --house are the same key: the seller agent and the house buyer are two");
  return o;
}

/** The flags `--send` needs and `o` lacks. */
export const missing = (o) => NEEDED.filter((name) => !o[name]).map((name) => `--${name}`);

// --- the terms of the sale -----------------------------------------------------
/**
 * Every number of the journey, from the pool as it is: the mandate (floor
 * 95% of the pool's mid price, slices of at most a tenth), bidder A (three
 * fifths of the block at mid plus 2%), bidder B (the whole block at the
 * floor) and what the market buyer pays for about the other two fifths.
 * A wins: a pool's dump price is under its mid price, so mid plus 2% is
 * above both the reserve the program will set (the higher of the floor and
 * the dump price of the block) and the house agent's rule (that dump price
 * plus 0.5%).
 */
export function terms(state, market, usdcMint, qty) {
  const pool = broker.orcaMeasure(state, market.mint, usdcMint);
  const up = (value, bps) => value + (value * bps + 9_999n) / 10_000n;
  const minPx = (pool.midPx * 9_500n) / 10_000n;
  const dumpPx = broker.dumpPx(qty, pool.rToken, pool.rUsdc, pool.feeBps);
  // Under ten atoms a tenth is nothing to slice, and a pool prices next to nothing at zero.
  if (qty < 10n || !dumpPx || minPx === 0n) throw new Error("--qty is too small: the pool gives it no price, or a tenth of it is nothing");
  const bid = (bidQty, px) => ({ qty: bidQty, px, locked: broker.cost(bidQty, px) });
  const aQty = (qty * 3n) / 5n;
  return {
    midPx: pool.midPx,
    feeBps: pool.feeBps,
    qty,
    minPx,
    /** What the hosted agent compares with its minimum mandate size. */
    value: (qty * minPx) / broker.PX_SCALE,
    maxSliceQty: qty / 10n,
    reservePx: minPx > dumpPx ? minPx : dumpPx,
    housePx: up(dumpPx, 50n),
    a: bid(aQty, up(pool.midPx, 200n)),
    b: bid(qty, minPx),
    buyQty: qty - aQty,
    /** devUSDC atoms the market buyer pays in: the mid price of `buyQty`, plus the pool's fee and 1%. */
    buyIn: up(broker.cost(qty - aQty, pool.midPx), BigInt(pool.feeBps) + 100n),
  };
}

// --- reading a transaction from the chain ----------------------------------------
/** The program's instruction names by opcode, as the agent's trail spells them. */
export const ACTIONS = Object.fromEntries(Object.entries(broker.Opcode).map(([name, code]) => [code, name.toLowerCase()]));

/**
 * What a transaction did, from `getTransaction` (encoding `json`) alone: who
 * paid, whether it succeeded, the `program` instructions at its top level,
 * the programs called inside it and what each token account gained.
 */
export function readTx(tx, program) {
  const message = tx.transaction.message;
  const keys = [...message.accountKeys, ...(tx.meta?.loadedAddresses?.writable ?? []), ...(tx.meta?.loadedAddresses?.readonly ?? [])];
  const instructions = message.instructions.filter((ix) => keys[ix.programIdIndex] === program).map((ix) => ({ data: new Uint8Array(getBase58Encoder().encode(ix.data)), accounts: ix.accounts.map((index) => keys[index]) }));
  const held = (list) => new Map((list ?? []).map((entry) => [keys[entry.accountIndex], BigInt(entry.uiTokenAmount.amount)]));
  const [before, after] = [held(tx.meta?.preTokenBalances), held(tx.meta?.postTokenBalances)];
  return {
    slot: tx.slot,
    payer: keys[0],
    signers: keys.slice(0, message.header.numRequiredSignatures),
    ok: tx.meta?.err === null,
    actions: instructions.map((ix) => ACTIONS[ix.data[0]] ?? `unknown_${ix.data[0]}`),
    instructions,
    innerPrograms: (tx.meta?.innerInstructions ?? []).flatMap((group) => group.instructions.map((ix) => keys[ix.programIdIndex])),
    /** Atoms the token account gained in this transaction (negative: lost). */
    delta: (account) => (after.get(account) ?? 0n) - (before.get(account) ?? 0n),
  };
}

/** The checks of one `slice_swap` transaction (`readTx`), as `[name, pass, detail]`, with what it sold and fetched. */
export function sliceChecks(read, m) {
  const ix = read.instructions[read.actions.indexOf("slice_swap")];
  const qty = new DataView(ix.data.buffer, ix.data.byteOffset).getBigUint64(1, true);
  const [sold, out] = [-read.delta(m.vaultT), read.delta(m.vaultUsdc)];
  return {
    qty,
    out,
    checks: [
      ["signed by the hosted agent", read.ok && read.payer === m.agent, read.payer],
      ["the swap ran inside the Whirlpool program", read.innerPrograms.includes(broker.WHIRLPOOL_PROGRAM_ID)],
      ["the token vault went down by the slice exactly", sold === qty, `${sold} of ${qty} atoms`],
      ["the proceeds are at or above the floor", out > 0n && broker.meetsMin(qty, out, m.minPx), `${out} devUSDC atoms`],
      ["the slice is at most the mandate's cap", qty <= m.maxSliceQty, `${qty} of at most ${m.maxSliceQty} atoms`],
    ],
  };
}

/**
 * The checks of a mandate's trail (`GET /v1/mandates/:id/trail`), as
 * `[name, pass, detail]`: the whole sale is there, each step signed by the
 * key that should have signed it. `who` holds the addresses.
 */
export function trailChecks(trail, who) {
  const ok = trail.filter((entry) => entry.ok);
  const count = (action) => ok.flatMap((entry) => entry.actions).filter((name) => name === action).length;
  const signers = (action) => ok.filter((entry) => entry.actions.includes(action)).map((entry) => entry.signer).sort();
  const by = (action, ...keys) => json(signers(action)) === json([...keys].sort());
  const seen = (action) => `${count(action)} ${action}, signed by ${signers(action).join(", ") || "nobody"}`;
  return [
    ["create_mandate, signed by the seller", by("create_mandate", who.seller), seen("create_mandate")],
    ["one list_block and one open_auction, signed by the hosted agent", by("list_block", who.agent) && by("open_auction", who.agent), `${seen("list_block")}; ${seen("open_auction")}`],
    ["three sealed bids: bidder A, bidder B and the hosted house agent", by("place_bid", who.a, who.b, who.house), seen("place_bid")],
    ["three reveals, each by its own bidder", by("reveal_bid", who.a, who.b, who.house), seen("reveal_bid")],
    ["clear, settle, withdraw_listing and close_book", ["clear", "settle", "withdraw_listing", "close_book"].every((action) => count(action) >= 1), ["clear", "settle", "withdraw_listing", "close_book"].map((action) => `${count(action)} ${action}`).join(", ")],
    ["two refunds: bidder B's and the house agent's", count("claim_refund") === 2, seen("claim_refund")],
    ["at least one slice, every one signed by the hosted agent", count("slice_swap") >= 1 && signers("slice_swap").every((signer) => signer === who.agent), seen("slice_swap")],
    ["close_mandate, signed by the seller", by("close_mandate", who.seller), seen("close_mandate")],
  ];
}

// --- the plan --------------------------------------------------------------------
/** The steps, each with what it does, where it reads and what it checks. Reads nothing. */
export async function plan(o) {
  const { market } = o;
  const [site, program, agent, house] = [o.site ?? "<--site>", o.program ?? "<--program>", o.agent ?? "<--agent>", o.house ?? "<--house>"];
  const [config, payer] = o.program ? await Promise.all([broker.configPda(o.program), broker.payerPda(o.program)]) : ["<the config PDA of --program>", "<the payer PDA of --program>"];
  const rpc = [o.l1, o.fallback].filter(Boolean).join(", then ");
  const qty = `${units(o.qty, market.decimals)} ${market.symbol}`;
  const [aQty, buyQty] = [units((o.qty * 3n) / 5n, market.decimals), units(o.qty - (o.qty * 3n) / 5n, market.decimals)];
  const mandate = "the mandate (PDA of the program: \"mandate\", S, id 0)";
  return [
    {
      title: "Prerequisites, read only",
      lines: [
        `RPC ${rpc}: getGenesisHash must be Solana devnet's`,
        `program ${program}; its config ${config} must name devUSDC ${DEV_USDC} and the Whirlpool program ${broker.WHIRLPOOL_PROGRAM_ID}, commit and reveal, single ledger, not paused`,
        `GET ${site}/v1/agent/status: role seller, this program, devnet, agent ${agent}, venue orca, reporter equal to the config's, last tick under 60 s old, not at its SOL reserve or a listing cap, ${market.symbol} measured in pool ${market.pool} without error`,
        `pool ${market.pool} (${market.symbol} ${market.mint} against devUSDC): read once; every amount below is computed from its mid price`,
        `the mandate's value at its floor must reach the agent's caps.min_mandate_usdc_atoms`,
        `GET ${site}/v1/house/status: role house, this program, house ${house}, bidding for ${agent}, last tick under 60 s old, enough devUSDC and inventory room for a bid`,
        `the funder is the key in --funder (read with --send only; its address is printed then, its path never): it must not be the agent, the reporter, the house, the config's admin or the program's upgrade authority, and must hold ${units(4n * SOL_PER_WALLET, 9)} SOL plus rent for five token accounts, ${qty} and the devUSDC of the two bids and the purchase`,
        "any failure here ends the run: no wallet is made, nothing is sent",
      ],
    },
    {
      title: "Four fresh wallets, funded by the funder",
      lines: [
        "keys made in memory, never written: seller S, bidder A, bidder B, market buyer M; their addresses are printed and go into the evidence before anything is sent to them",
        `four transactions signed by the funder, each ${units(SOL_PER_WALLET, 9)} SOL: S also gets ${qty} and an empty devUSDC account; A and B the devUSDC their bids lock; M the devUSDC its purchase costs`,
        "check: each wallet holds exactly that",
      ],
    },
    {
      title: "The parse route is asked once",
      lines: [
        `POST ${site}/v1/parse {text, mint, decimals}: the answer is recorded (a form with source "model" and a model id; or a refusal, which is what a build without a model gives)`,
        "check: a drafted form names the model that wrote it. The mandate uses the script's own terms either way, and the evidence says so",
      ],
    },
    {
      title: "S signs create_mandate",
      lines: [
        `S sends create_mandate to ${program}: ${qty}, floor 95% of the pool's mid price, slices of at most a tenth of it, ${GAP_SECONDS} s between slices, expiry in ${o.expiryMin} minutes${o.expiryMin < 19 ? " (so only the 5-minute auction fits)" : ""}, agent ${agent}`,
        `check: ${mandate} holds these terms and its token vault holds ${qty}`,
      ],
    },
    {
      title: "The hosted agent lists the block and opens the auction",
      lines: [
        "nothing is sent: the script polls the listing (PDA \"listing\", mandate, 0) and its book until the book has a reserve, for up to 3 minutes",
        `check: the listing is Open for ${qty} at the mandate's floor, commit and reveal, and ends before the mandate expires`,
        `check: the book's reserve is the higher of the floor and the dump price of the block on the reference board (the board's nonce is kept by the payer ${payer})`,
        "check: the reference it opened on was posted by a transaction the config's reporter signed (getSignaturesForAddress of the board, getTransaction)",
      ],
    },
    {
      title: "A and B place sealed bids; the hosted house agent places its own",
      lines: [
        `A sends place_bid: a commitment to ${aQty} ${market.symbol} at mid plus 2%, locking exactly its cost in devUSDC; B: a commitment to ${qty} at the floor`,
        `the script waits for a commitment by ${house} until the bidding deadline`,
        "check: the book holds three sealed entries (A, B, the house agent), none with a price yet; the escrow holds exactly the three locks",
      ],
    },
    {
      title: "After the deadline, A and B reveal; the house agent reveals its own",
      lines: [
        "the script waits for the chain's clock to pass the listing's deadline, then A and B each send reveal_bid",
        "it waits for the house agent's entry to show a price, until the reveal window ends",
        "check: A's and B's entries show their prices and quantities; the house agent's entry is revealed",
      ],
    },
    {
      title: "The hosted agent clears, settles, refunds, withdraws and closes the book",
      lines: [
        "nothing is sent: the script polls until the book is closed and no block is out, for up to 5 minutes after the reveal window",
        `check: the listing is settled with A the winner at A's price for ${aQty} ${market.symbol}; A holds ${aQty} ${market.symbol} and paid exactly its cost; B's devUSDC is whole again`,
        `check: the book and the listing's three token accounts are closed; the mandate is Working with ${aQty} ${market.symbol} sold and A's payment as proceeds`,
      ],
    },
    {
      title: "M buys from the pool (a real trade by a journey wallet)",
      lines: [
        `M sends one Whirlpool swap in pool ${market.pool}: devUSDC in for about ${buyQty} ${market.symbol}, refused under the pool's estimate less 1%`,
        "check: M received at least that bound. This purchase is the net buying the rules slice into; it is the script's own, and the evidence labels it so",
      ],
    },
    {
      title: "The hosted agent sells at least one slice into the pool",
      lines: [
        "nothing is sent: the script polls the mandate until it counts a slice, until 20 s before its expiry",
        `check, for each slice_swap transaction of the mandate (getSignaturesForAddress, getTransaction): the fee payer is ${agent}; the Whirlpool program ran inside it; the token vault went down by the slice exactly; the proceeds are at or above the floor; the slice is at most the cap`,
      ],
    },
    {
      title: "S signs close_mandate",
      lines: [
        "S sends close_mandate",
        "check: the mandate is Closed; S's devUSDC equals the mandate's proceeds and S's tokens the unsold remainder; both vaults are closed",
      ],
    },
    {
      title: "The report, the decisions and the trail, checked against the chain",
      lines: [
        `GET ${site}/v1/mandates/<mandate>/report: its totals equal the mandate account; the auction sold ${aQty} ${market.symbol} and the slices the rest; every fill has a signature`,
        `GET ${site}/v1/mandates/<mandate>/decisions: every row has its text; a slice is at most 10% of the net buying its row says the agent measured (not checked when the row does not carry it)`,
        `GET ${site}/v1/mandates/<mandate>/trail, asked until it is whole (pending 0, not truncated): create by S; list and open by the agent; three bids and three reveals by A, B and the house agent; clear, settle, two refunds, withdraw, close book; at least one slice by the agent; close by S`,
        "every signature in the three answers is fetched with getTransaction: it exists, and its fee payer, outcome and Broker instructions are what the trail says",
      ],
    },
    {
      title: "Everything goes back to the funder (also when a step above failed)",
      lines: [
        "a mandate that is still open is cancelled and, once the hosted agent has brought the block home (up to 4 minutes), closed by S",
        "one transaction per wallet, paid by the funder: its tokens to the funder, its token accounts closed, all its SOL to the funder",
        "check: each wallet holds 0 lamports and no token account; what stays behind is the rent of the mandate account. The funder's SOL before and after is recorded",
      ],
    },
  ].map((step, n) => ({ n, ...step }));
}

// --- the run ---------------------------------------------------------------------
async function run(o, steps) {
  const { market, program } = o;
  const [mint, usdc] = [market.mint, DEV_USDC];
  const rpc = connect([o.l1, o.fallback]);
  const { call, account, accounts } = rpc;
  let funder;
  try {
    funder = await loadSigner(o.funder);
  } catch (error) {
    throw new Error(`--funder: the key file could not be read (${error.code ?? "it is not a solana-keygen file"})`);
  }

  const out = o.out ?? `journey-${new Date().toISOString().replace(/[:.]/g, "-")}.json`;
  const evidence = {
    what: "Broker: one real sale on Solana devnet against the hosted services (scripts/real-journey.mjs)",
    cluster: "devnet",
    ok: false,
    started_at: new Date().toISOString(),
    finished_at: null,
    site: o.site,
    rpc: rpc.endpoints.map((url) => new URL(url).origin),
    market: { symbol: market.symbol, mint, pool: market.pool, venue: broker.ORCA_VENUE_NAME },
    quote_token: { mint: usdc, name: "devUSDC, Orca's devnet test dollar (a test token, not Circle USDC)" },
    labels: {
      market_buyer: "A wallet of this script. Its purchase is a real trade on the pool, made so that the pool has net buying to slice into: the run shows the slice path executing on a real pool, not the agent answering to a market.",
      keys: "The script signed as the funder and the four wallets it made. The agent's, the reporter's and the house's transactions were sent by the hosted services and are read from the chain.",
    },
    addresses: { program, agent: o.agent, house: o.house, funder: funder.address },
    terms: null,
    parse: null,
    decision_text: null,
    funder_lamports: null,
    steps: [],
  };
  const save = () => writeFileSync(out, `${json(evidence, 2)}\n`);
  const roles = new Map([[funder.address, "funder"], [o.agent, "hosted agent"], [o.house, "hosted house agent"]]);
  const roleOf = (key) => roles.get(key) ?? "other";

  let current;
  const check = (name, pass, detail = "") => {
    current.checks.push({ name, result: pass ? "pass" : "fail", ...(detail ? { detail } : {}) });
    console.log(`  ${pass ? "PASS" : "FAIL"}  ${name}${detail ? `  (${detail})` : ""}`);
  };
  const skip = (name, why) => {
    current.checks.push({ name, result: "skipped", detail: why });
    console.log(`  SKIP  ${name}  (${why})`);
  };
  const note = (text) => {
    current.notes.push(text);
    console.log(`  ${text}`);
  };
  /** Sends as `payer` (plus `extra`) and records the signature under the step. */
  const sent = async (what, payer, instructions, extra = []) => {
    const signature = await rpc.send(what, instructions, payer, extra);
    current.signatures.push({ what, signer: roleOf(payer.address), signature, explorer: explorer(signature) });
    console.log(`  ${what}: ${signature}`);
    save();
    return signature;
  };
  const step = async (n, body) => {
    current = { n, title: steps[n].title, signatures: [], checks: [], notes: [] };
    evidence.steps.push(current);
    console.log(`\n[${n}] ${current.title}`);
    try {
      await body();
    } catch (error) {
      check("the step ran to its end", false, error.message.split("\n")[0]);
      throw error;
    } finally {
      save();
    }
  };

  const big = (value) => BigInt(String(value));
  const price = (px) => (Number(px) / Number(broker.PX_SCALE) * 10 ** (market.decimals - USDC_DECIMALS)).toFixed(6);
  const amount = (qty) => `${units(qty, market.decimals)} ${market.symbol}`;
  const dollars = (value) => `${units(value, USDC_DECIMALS)} devUSDC`;
  /** The site's answer: its status and its JSON, or what it said instead. */
  const site = async (path, init = {}) => {
    try {
      const response = await fetch(`${o.site}${path}`, { ...init, signal: AbortSignal.timeout(30_000) });
      const text = await response.text();
      try {
        return { status: response.status, body: JSON.parse(text) };
      } catch {
        return { status: response.status, body: null, text: text.slice(0, 200) };
      }
    } catch (error) {
      return { status: 0, body: null, text: error.message };
    }
  };
  /** The chain's own clock, which is what the program reads. */
  const chainNow = async () => {
    const { data } = await account(CLOCK);
    return new DataView(data.buffer, data.byteOffset).getBigInt64(32, true);
  };
  /**
   * `probe`'s first answer that is not null, asked every five seconds for at
   * most `seconds`. A read that fails (the public RPC refusing for a while)
   * is asked again like one that found nothing.
   */
  const until = async (what, seconds, probe) => {
    const end = Date.now() + Number(seconds) * 1000;
    for (let asked = 0; ; asked++) {
      const found = await probe().catch((error) => console.log(`  a read failed and is asked again: ${error.message.split("\n")[0]}`));
      if (found) return found;
      if (Date.now() >= end) throw new Error(`timed out after ${Math.max(0, Math.round(Number(seconds)))} s waiting for ${what}`);
      if (asked % 6 === 0) console.log(`  waiting for ${what} (${Math.max(0, Math.round((end - Date.now()) / 1000))} s left)`);
      await wait(5_000);
    }
  };
  const untilChain = async (time, what) => {
    for (;;) {
      const left = Number(time - (await chainNow()));
      if (left < 0) return;
      console.log(`  waiting ${left + 1} s for ${what}`);
      await wait(Math.min(left + 1, 30) * 1000);
    }
  };
  /** A transaction as the chain has it (`readTx`), or null when no endpoint knows it after five tries. */
  const transaction = async (signature) => {
    for (let attempt = 0; attempt < 5; attempt++) {
      const tx = await call("getTransaction", [signature, { encoding: "json", commitment: "confirmed", maxSupportedTransactionVersion: 0 }]);
      if (tx) return readTx(tx, program);
      await wait(1_000);
    }
    return null;
  };

  const wallets = {};
  let config, t, l, mandate, funderBefore;
  const readMandate = async () => {
    const found = await account(mandate);
    return found ? broker.decodeMandate(found.data) : null;
  };
  const readBook = async () => {
    const found = await account(l.book);
    return found ? broker.decodeBook(found.data) : null;
  };
  const entryOf = (book, who) => book?.entries.find((entry) => entry.bidder === who) ?? null;
  const tokensOf = async (wallet, ofMint) => tokenAmount(await account(await ataPda(wallet, ofMint)));
  const slices = [];

  /** Step 12, and what a failed run falls back to. */
  async function giveBack() {
    const S = wallets.seller;
    // Whatever goes wrong with the mandate, the wallets below are still emptied.
    try {
      let m = mandate && S ? await readMandate() : null;
      if (m && m.status !== broker.MandateStatus.Closed) {
        if (m.status !== broker.MandateStatus.Cancelled && (m.live !== 0 || m.status !== broker.MandateStatus.Working)) await sent("cancel_mandate by S (the sale did not finish)", S, [broker.cancelMandate(program, { owner: S.address, mandate })]);
        // The bids' locks come back with the block: the agent clears, refunds and closes the book.
        m = await until("the hosted agent to bring the block home and close the book", 240, async () => {
          const [now, book] = [await readMandate(), await account(l.book)];
          return now.live === 0 && !book ? now : null;
        });
        await sent("close_mandate by S", S, [await broker.closeMandate(program, { caller: S.address, mandate, owner: S.address, mint, usdcMint: usdc })]);
      }
    } catch (error) {
      check("the mandate was closed and its tokens came back to S", false, `${error.message.split("\n")[0]}: what S put in stays in the mandate's vault, and a bid still locked in the listing's escrow, until the mandate is closed (anyone may, once it has expired)`);
    }
    for (const [role, wallet] of Object.entries(wallets)) {
      try {
        const kept = [await ataPda(wallet.address, mint), await ataPda(wallet.address, usdc)];
        const [own, ...held] = await accounts([wallet.address, ...kept]);
        const instructions = [];
        for (const [index, tokens] of held.entries()) {
          if (!tokens) continue;
          const to = await ataPda(funder.address, index === 0 ? mint : usdc);
          if (tokenAmount(tokens) > 0n) instructions.push(instruction(TOKEN_PROGRAM_ID, new Data(3).u64(tokenAmount(tokens)), [w(kept[index]), w(to), rs(wallet.address)]));
          // CloseAccount: the token account's rent goes to the funder.
          instructions.push(instruction(TOKEN_PROGRAM_ID, new Data(9), [w(kept[index]), w(funder.address), rs(wallet.address)]));
        }
        // The funder pays the fee, so the wallet can send every lamport it has.
        if (own?.lamports) instructions.push(transferInstruction(wallet.address, funder.address, own.lamports));
        if (instructions.length) await sent(`return everything ${role} holds to the funder`, funder, instructions, [wallet]);
        const left = await accounts([wallet.address, ...kept]);
        check(`${role} holds nothing any more`, left.every((found) => found === null));
      } catch (error) {
        check(`${role} holds nothing any more`, false, error.message.split("\n")[0]);
      }
    }
    const after = (await account(funder.address))?.lamports ?? 0n;
    evidence.funder_lamports = { before: funderBefore, after, spent: funderBefore - after };
    note(`the funder spent ${units(funderBefore - after, 9)} SOL (fees, and the rent the mandate account keeps)`);
  }

  let stopped = null;
  try {
    // 0. Prerequisites: read only.
    await step(0, async () => {
      await rpc.devnetOnly();
      const [configKey, programData] = await Promise.all([broker.configPda(program), programDataPda(program)]);
      const [configAccount, data] = await accounts([configKey, programData]);
      if (configAccount?.owner !== program) throw new Error(`${program} has no config on devnet: deploy it and run scripts/devnet-setup.mjs first`);
      config = broker.decodeConfig(configAccount.data);
      // ProgramData: 4 bytes of state, the slot (8), then the authority as an option (tag at 12, key at 13).
      const authority = data?.data[12] === 1 ? key32(data.data, 13) : null;
      Object.assign(evidence.addresses, { config: configKey, reporter: config.reporter });
      roles.set(config.reporter, "reporter");
      check(
        "the program's config names devUSDC and the Whirlpool program, commit and reveal, single ledger, not paused",
        config.usdcMint === usdc && config.swapProgram === broker.WHIRLPOOL_PROGRAM_ID && config.bidMode === broker.BidMode.CommitReveal && config.validator === ZERO_ADDRESS && config.pause === 0,
        `quote ${config.usdcMint}, swap program ${config.swapProgram}, reveal window ${config.revealSecs} s`,
      );

      const fresh = (status) => Number.isFinite(status.last_tick_at) && Date.now() / 1000 - status.last_tick_at < 60;
      const seller = await site("/v1/agent/status");
      const s = seller.body ?? {};
      check("the hosted seller answers as this program's agent on devnet, selling through Orca", seller.status === 200 && s.role === "seller" && s.program === program && s.cluster === "devnet" && s.addresses?.agent?.address === o.agent && s.venue === "orca", `HTTP ${seller.status}${seller.text ? `: ${seller.text}` : ""}, agent ${s.addresses?.agent?.address}, build ${s.build_sha}`);
      check("the seller's last tick is under 60 seconds old", fresh(s), `last tick at ${s.last_tick_at}`);
      check("the reporter in the seller's status is the config's reporter", s.addresses?.reporter?.address === config.reporter, `${s.addresses?.reporter?.address}`);
      check("the seller is not at its SOL reserve or at a listing cap", s.addresses?.agent?.low_sol === false && s.caps?.live_listings?.used < s.caps?.live_listings?.cap && s.caps?.listings_per_day?.used < s.caps?.listings_per_day?.cap, json(s.caps ?? null));
      const measured = (s.markets ?? []).find((entry) => entry.mint === mint);
      check(`the seller measures ${market.symbol} in this pool`, measured?.pool === market.pool && measured.error === null && measured.measured_at !== null, measured?.error ?? `pool ${measured?.pool}`);

      t = terms((await rpc.pool(market.pool, mint)).state, market, config.usdcMint, o.qty);
      evidence.terms = t;
      note(`pool mid price ${price(t.midPx)} devUSDC per ${market.symbol}; mandate ${amount(t.qty)} at a floor of ${price(t.minPx)}; A bids ${amount(t.a.qty)} at ${price(t.a.px)}; B bids ${amount(t.b.qty)} at ${price(t.b.px)}; M pays ${dollars(t.buyIn)} for about ${amount(t.buyQty)}`);
      check("the mandate is at or above the hosted agent's minimum size", s.caps?.min_mandate_usdc_atoms !== undefined && t.value >= big(s.caps.min_mandate_usdc_atoms), `${t.value} devUSDC atoms at its floor; the agent's minimum is ${s.caps?.min_mandate_usdc_atoms} (a larger --qty, or a lower SELLER_MIN_MANDATE_USDC_ATOMS, passes)`);

      const house = await site("/v1/house/status");
      const h = house.body ?? {};
      check("the hosted house agent answers, bids for this seller, and ticked in the last 60 seconds", house.status === 200 && h.role === "house" && h.program === program && h.addresses?.house?.address === o.house && h.house?.agent === o.agent && fresh(h), `HTTP ${house.status}${house.text ? `: ${house.text}` : ""}, house ${h.addresses?.house?.address}, bidding for ${h.house?.agent}`);
      const [least, holds] = [broker.minBidQty(t.qty), h.addresses?.house];
      const inventory = holds?.tokens?.find((entry) => entry.mint === mint)?.atoms ?? 0;
      check("the house agent can pay for a bid and has room for it", !!holds && holds.usdc_atoms !== null && big(holds.usdc_atoms) >= broker.cost(least, t.housePx) && big(h.house?.inventory_cap ?? 0) - big(inventory ?? 0) >= least, `it holds ${holds?.usdc_atoms} devUSDC atoms and ${inventory} ${market.symbol} atoms under a cap of ${h.house?.inventory_cap}`);

      console.log(`  funder ${funder.address}`);
      check("the funder is a key of its own: not the agent, the reporter, the house, the admin or the upgrade authority", ![o.agent, o.house, config.reporter, config.admin, authority].includes(funder.address), `admin ${config.admin}, upgrade authority ${authority ?? "none"}`);
      const rent = big(await call("getMinimumBalanceForRentExemption", [165]));
      const needs = { sol: 4n * SOL_PER_WALLET + 5n * rent + 1_000_000n, tokens: t.qty, usdc: t.a.locked + t.b.locked + t.buyIn };
      const [own, tokens, quote] = await accounts([funder.address, await ataPda(funder.address, mint), await ataPda(funder.address, usdc)]);
      funderBefore = own?.lamports ?? 0n;
      check("the funder holds what the journey needs", funderBefore >= needs.sol && tokenAmount(tokens) >= needs.tokens && tokenAmount(quote) >= needs.usdc, `needs ${units(needs.sol, 9)} SOL, ${amount(needs.tokens)}, ${dollars(needs.usdc)}; holds ${units(funderBefore, 9)} SOL, ${amount(tokenAmount(tokens))}, ${dollars(tokenAmount(quote))}`);
      if (current.checks.some((entry) => entry.result === "fail")) throw new Error("a prerequisite is missing: no wallet was made and nothing was sent");
    });

    // 1. Wallets and funding.
    await step(1, async () => {
      for (const role of ["seller", "bidder_a", "bidder_b", "market_buyer"]) {
        wallets[role] = await generateKeyPairSigner();
        evidence.addresses[role] = wallets[role].address;
        roles.set(wallets[role].address, role);
        console.log(`  ${role} ${wallets[role].address}`);
      }
      save();
      const { seller: S, bidder_a: A, bidder_b: B, market_buyer: M } = wallets;
      const gifts = [
        [S, "seller", [...(await tokenTransfer(funder.address, S.address, mint, t.qty)), await createAtaInstruction(funder.address, S.address, usdc)], `${amount(t.qty)} and an empty devUSDC account`, [t.qty, 0n]],
        [A, "bidder_a", await tokenTransfer(funder.address, A.address, usdc, t.a.locked), dollars(t.a.locked), [0n, t.a.locked]],
        [B, "bidder_b", await tokenTransfer(funder.address, B.address, usdc, t.b.locked), dollars(t.b.locked), [0n, t.b.locked]],
        [M, "market_buyer", await tokenTransfer(funder.address, M.address, usdc, t.buyIn), dollars(t.buyIn), [0n, t.buyIn]],
      ];
      for (const [wallet, role, tokens, what] of gifts) await sent(`fund ${role}: ${units(SOL_PER_WALLET, 9)} SOL, ${what}`, funder, [transferInstruction(funder.address, wallet.address, SOL_PER_WALLET), ...tokens]);
      for (const [wallet, role, , , [tokens, quote]] of gifts) {
        const [own, token, dollar] = await accounts([wallet.address, await ataPda(wallet.address, mint), await ataPda(wallet.address, usdc)]);
        check(`${role} holds exactly what it was sent`, own?.lamports === SOL_PER_WALLET && tokenAmount(token) === tokens && tokenAmount(dollar) === quote, `${units(own?.lamports ?? 0n, 9)} SOL, ${amount(tokenAmount(token))}, ${dollars(tokenAmount(dollar))}`);
      }
    });
    const { seller: S, bidder_a: A, bidder_b: B, market_buyer: M } = wallets;
    const who = { seller: S.address, agent: o.agent, house: o.house, a: A.address, b: B.address };

    // 2. The parse route.
    await step(2, async () => {
      const text = `Sell ${amount(t.qty)} for at least ${price(t.minPx)} devUSDC each within ${o.expiryMin} minutes, in slices of at most ${amount(t.maxSliceQty)}.`;
      const reply = await site("/v1/parse", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ text, mint, decimals: market.decimals }) });
      const drafted = reply.status === 200 && !!reply.body?.form;
      evidence.parse = { asked: text, status: reply.status, source: reply.body?.source ?? null, model: reply.body?.model ?? null, answer: reply.body?.error ?? reply.text ?? null, used_for_the_mandate: false };
      check("a drafted form names the model that wrote it, or no draft is claimed", !drafted || (reply.body.source === "model" && !!reply.body.model), drafted ? `drafted by ${reply.body.model}` : `no draft (HTTP ${reply.status}${reply.body?.error ? `: ${reply.body.error}` : ""})`);
      note("the mandate below uses the script's own terms, whatever the route answered");
    });

    // 3. The mandate.
    await step(3, async () => {
      const expiry = (await chainNow()) + BigInt(o.expiryMin * 60);
      mandate = await broker.mandatePda(program, S.address, 0);
      l = await broker.listingAccounts(program, mandate, 0);
      Object.assign(evidence.addresses, { mandate, listing: l.listing, book: l.book });
      await sent(`create_mandate by S: ${amount(t.qty)}, floor ${price(t.minPx)}, slices of at most ${amount(t.maxSliceQty)}, expiry in ${o.expiryMin} minutes`, S, [
        await broker.createMandate(program, { owner: S.address, id: 0, agent: o.agent, mint, usdcMint: usdc, qtyTotal: t.qty, minPx: t.minPx, maxSliceQty: t.maxSliceQty, minGap: GAP_SECONDS, expiry }),
      ]);
      const m = await readMandate();
      check("the mandate account holds these terms", !!m && m.owner === S.address && m.agent === o.agent && m.mint === mint && m.qtyTotal === t.qty && m.minPx === t.minPx && m.maxSliceQty === t.maxSliceQty && m.minGap === GAP_SECONDS && m.expiry === expiry && m.status === broker.MandateStatus.Open, `mandate ${mandate}`);
      check("its token vault holds the tokens", !!m && tokenAmount(await account(m.vaultT)) === t.qty);
    });

    // 4. The agent lists and opens.
    let listing;
    await step(4, async () => {
      const opened = await until("the hosted agent to list the block and open the auction", 180, async () => {
        const [listed, book] = await accounts([l.listing, l.book]);
        return listed && book && broker.decodeBook(book.data).reservePx > 0n ? { listing: broker.decodeListing(listed.data), book: broker.decodeBook(book.data) } : null;
      });
      listing = opened.listing;
      const m = await readMandate();
      check("the listing is Open for the whole block at the mandate's floor, commit and reveal, and ends before the mandate expires", listing.status === broker.ListingStatus.Open && listing.blockQty === t.qty && listing.minPx === t.minPx && listing.mode === broker.BidMode.CommitReveal && listing.revealUntil - listing.deadline === BigInt(config.revealSecs) && listing.revealUntil < m.expiry, `bids until ${listing.deadline}, reveals until ${listing.revealUntil}`);
      const board = await broker.refPda(program, broker.decodePayer((await account(await broker.payerPda(program))).data).refNonce);
      const slot = broker.decodeRefBoard((await account(board)).data).slots.find((entry) => entry.mint === mint);
      const dump = slot ? broker.dumpPx(listing.blockQty, slot.rToken, slot.rUsdc, slot.feeBps) : null;
      const expected = dump === null ? null : dump > listing.minPx ? dump : listing.minPx;
      if (slot && slot.publishTime > opened.book.openedAt) skip("the book's reserve is the higher of the floor and the board's dump price", "the reference was posted again after the auction opened, so the board no longer shows what it opened on");
      else check("the book's reserve is the higher of the floor and the board's dump price", expected !== null && opened.book.reservePx === expected, `reserve ${opened.book.reservePx}, floor ${listing.minPx}, dump ${dump}`);

      // The newest post of this token at or before the opening, and who signed it.
      let post = null;
      const posts = await call("getSignaturesForAddress", [board, { limit: 25, commitment: "confirmed" }]);
      for (const entry of posts.filter((found) => found.err === null && BigInt(found.blockTime ?? 0) <= opened.book.openedAt).slice(0, 8)) {
        const read = await transaction(entry.signature);
        const at = read?.actions.indexOf("post_ref") ?? -1;
        if (at < 0 || key32(read.instructions[at].data, 2) !== mint) continue;
        post = { signature: entry.signature, reporter: read.instructions[at].accounts[0], signed: read.signers.includes(read.instructions[at].accounts[0]) };
        break;
      }
      if (post) current.signatures.push({ what: "post_ref: the reference the auction opened on", signer: roleOf(post.reporter), signature: post.signature, explorer: explorer(post.signature) });
      check("the reference it opened on was posted and signed by the config's reporter", post?.reporter === config.reporter && post.signed, post ? `signed by ${post.reporter}` : "no post_ref for this token was found before the opening");
    });

    // 5. The bids.
    // Copies: each gets its salt, which stays out of the evidence.
    const bids = [["bidder A", A, { ...t.a }], ["bidder B", B, { ...t.b }]];
    await step(5, async () => {
      const reserve = (await readBook()).reservePx;
      check("bidder A's price is at or above the reserve", t.a.px >= reserve, `${t.a.px} against ${reserve}`);
      if (t.a.px < reserve) throw new Error("the pool's price rose past bidder A's since the terms were set: A cannot win this auction");
      for (const [name, wallet, bid] of bids) {
        bid.salt = crypto.getRandomValues(new Uint8Array(32));
        const commitment = await broker.commitment(l.listing, wallet.address, bid.px, bid.qty, bid.salt);
        await sent(`place_bid (sealed) by ${name}: ${amount(bid.qty)} at ${price(bid.px)}, ${dollars(bid.locked)} locked`, wallet, [await broker.placeSealedBid(program, { bidder: wallet.address, listing: l.listing, usdcMint: usdc, commitment, locked: bid.locked })]);
      }
      const left = Number(listing.deadline - (await chainNow())) - 5;
      const book = await until("the hosted house agent's sealed bid", left, async () => {
        const now = await readBook();
        return entryOf(now, o.house) ? now : null;
      }).catch(() => readBook());
      const bidders = book.entries.map((entry) => entry.bidder).sort();
      check("the book holds three sealed bids: bidder A, bidder B and the hosted house agent", json(bidders) === json([A.address, B.address, o.house].sort()) && book.entries.every((entry) => entry.px === 0n), `${book.entries.length} entries: ${bidders.map(roleOf).join(", ")}`);
      const locked = book.entries.reduce((sum, entry) => sum + entry.locked, 0n);
      check("the escrow holds exactly the bids' locks", tokenAmount(await account(l.escrow)) === locked && entryOf(book, A.address)?.locked === t.a.locked && entryOf(book, B.address)?.locked === t.b.locked, dollars(locked));
    });

    // 6. The reveals.
    await step(6, async () => {
      await untilChain(listing.deadline + 2n, "the bidding deadline");
      for (const [name, wallet, bid] of bids) await sent(`reveal_bid by ${name}`, wallet, [await broker.revealBid(program, { listing: l.listing, bidder: wallet.address, px: bid.px, qty: bid.qty, salt: bid.salt })]);
      const left = Number(listing.revealUntil - (await chainNow())) - 2;
      const book = await until("the hosted house agent to reveal its bid", left, async () => {
        const now = await readBook();
        return (entryOf(now, o.house)?.px ?? 0n) > 0n ? now : null;
      }).catch(() => readBook());
      for (const [name, wallet, bid] of bids) check(`${name}'s entry shows its price and quantity`, entryOf(book, wallet.address)?.px === bid.px && entryOf(book, wallet.address)?.qty === bid.qty);
      const house = entryOf(book, o.house);
      check("the hosted house agent's entry is revealed", (house?.px ?? 0n) > 0n, house ? `${amount(house.qty)} at ${price(house.px)} (the pool's dump price plus 0.5% is ${price(t.housePx)} by this script's reading of the pool)` : "it has no entry");
    });

    // 7. The agent winds the auction down.
    await step(7, async () => {
      const left = Number(listing.revealUntil - (await chainNow())) + 300;
      const m = await until("the hosted agent to clear, settle, refund, withdraw and close the book", left, async () => {
        const [book, now] = [await account(l.book), await readMandate()];
        return !book && now.live === 0 && now.status === broker.MandateStatus.Working ? now : null;
      });
      const [listed, ...gone] = await accounts([l.listing, l.book, l.blockT, l.proceeds, l.escrow]);
      if (!listed) throw new Error(`the listing account ${l.listing} is gone`);
      const settled = broker.decodeListing(listed.data);
      check("the listing is settled: bidder A won at its own price for what it bid", settled.status === broker.ListingStatus.Settled && settled.winner === A.address && settled.clearPx === t.a.px && settled.clearQty === t.a.qty, `winner ${roleOf(settled.winner)}, ${amount(settled.clearQty)} at ${price(settled.clearPx)}`);
      check("bidder A holds the tokens and paid exactly their cost", (await tokensOf(A.address, mint)) === t.a.qty && (await tokensOf(A.address, usdc)) === 0n, `${amount(await tokensOf(A.address, mint))} for ${dollars(t.a.locked)}`);
      check("bidder B's devUSDC is whole again", (await tokensOf(B.address, usdc)) === t.b.locked, dollars(await tokensOf(B.address, usdc)));
      check("the book and the listing's three token accounts are closed", gone.every((found) => found === null));
      check("the mandate is Working, with the auction's sale and its payment counted", m.qtySold === t.a.qty && m.proceeds === t.a.locked && m.live === 0, `${amount(m.qtySold)} sold for ${dollars(m.proceeds)}`);
    });

    // 8. The market buyer.
    await step(8, async () => {
      const { state, tickArrays } = await rpc.pool(market.pool, usdc);
      const minOut = broker.afterSlippage(broker.orcaQuote(state, usdc, t.buyIn) ?? 0n);
      if (minOut === 0n) throw new Error("the pool's estimate for the purchase is nothing");
      await sent(`Whirlpool swap by M, a wallet of this script: ${dollars(t.buyIn)} in, at least ${amount(minOut)} out`, M, [await createAtaInstruction(M.address, M.address, mint), await broker.orcaSwap({ wallet: M.address, pool: market.pool, state, mintIn: usdc, amountIn: t.buyIn, minOut, tickArrays })]);
      const got = await tokensOf(M.address, mint);
      check("the swap paid at least its bound", got >= minOut, amount(got));
      note(evidence.labels.market_buyer);
    });

    // 9. The slices.
    await step(9, async () => {
      const before = await readMandate();
      const m = await until("the hosted agent to sell a slice into the pool", Number(before.expiry - (await chainNow())) - 20, async () => {
        const now = await readMandate();
        return now.slices >= 1 ? now : null;
      });
      // Newest first: the slices are the mandate's latest transactions.
      const history = await call("getSignaturesForAddress", [mandate, { limit: 50, commitment: "confirmed" }]);
      for (const entry of history.filter((found) => found.err === null)) {
        if (slices.length >= m.slices) break;
        const read = await transaction(entry.signature);
        if (!read?.actions.includes("slice_swap")) continue;
        const slice = sliceChecks(read, { ...m, agent: o.agent });
        slices.push({ signature: entry.signature, qty: slice.qty, out: slice.out });
        current.signatures.push({ what: `slice_swap: ${amount(slice.qty)} for ${dollars(slice.out)}`, signer: roleOf(read.payer), signature: entry.signature, explorer: explorer(entry.signature) });
        for (const [name, pass, detail] of slice.checks) check(`slice ${entry.signature.slice(0, 8)}: ${name}`, pass, detail);
      }
      check("every slice the mandate counts was found on chain", slices.length >= 1 && slices.length === m.slices, `${slices.length} of ${m.slices}`);
    });

    // 10. The seller closes.
    await step(10, async () => {
      await sent("close_mandate by S", S, [await broker.closeMandate(program, { caller: S.address, mandate, owner: S.address, mint, usdcMint: usdc })]);
      const m = await readMandate();
      check("the mandate is Closed", m.status === broker.MandateStatus.Closed);
      check("S holds the proceeds and the unsold remainder", (await tokensOf(S.address, usdc)) === m.proceeds && (await tokensOf(S.address, mint)) === m.qtyTotal - m.qtySold, `${dollars(m.proceeds)} for ${amount(m.qtySold)}; ${amount(m.qtyTotal - m.qtySold)} unsold`);
      check("both vaults are closed", (await accounts([m.vaultT, m.vaultUsdc])).every((found) => found === null));
    });

    // 11. What the services say, against the chain.
    await step(11, async () => {
      const [base, m] = [`/v1/mandates/${mandate}`, await readMandate()];
      const report = await site(`${base}/report`);
      const r = report.body?.report;
      check("the report's totals equal the mandate account", !!r && big(r.qty_total) === m.qtyTotal && big(r.qty_sold) === m.qtySold && big(r.proceeds) === m.proceeds, `HTTP ${report.status}; ${amount(m.qtySold)} sold for ${dollars(m.proceeds)}`);
      check("the report gives the auction what bidder A bought and the slices the rest", !!r && big(r.sold_in_auction) === t.a.qty && big(r.sold_in_slices) === m.qtySold - t.a.qty);
      const fills = r?.fills ?? [];
      check("every fill has a signature: one for the auction and one for each slice", fills.length === 1 + m.slices && fills.every((fill) => typeof fill.tx_sig === "string" && fill.tx_sig.length > 0), `${fills.length} fills`);

      const decisions = (await site(`${base}/decisions`)).body?.decisions ?? [];
      check("every decision carries its text", decisions.length > 0 && decisions.every((row) => typeof row.text === "string" && row.text.length > 0), `${decisions.length} rows`);
      evidence.decision_text = [...new Set(decisions.map((row) => row.text_source ?? "rule text (the answer names no model)"))];
      for (const slice of slices) {
        const net = decisions.find((row) => row.tx_sig === slice.signature)?.inputs?.view?.market?.net_buy_qty;
        const name = `slice ${slice.signature.slice(0, 8)}: at most 10% of the net buying the agent measured`;
        if (net === undefined || net === null) skip(name, "the slice's decision row does not carry the measurement");
        else check(name, slice.qty * 10n <= big(net), `${slice.qty} of ${net} atoms`);
      }

      // The agent reads a trail eight transactions a request and says how many are
      // still to come (`pending`): ask until none is, and the close is in it.
      const read = () => site(`${base}/trail`);
      const answer = await until("the whole trail, the close included", 120, async () => {
        const reply = await read();
        return (reply.body?.pending ?? 0) === 0 && reply.body?.trail?.some((entry) => entry.ok && entry.actions.includes("close_mandate")) ? reply : null;
      }).catch(read);
      const trail = answer.body?.trail ?? [];
      check("the trail is whole", answer.status === 200 && answer.body?.truncated === false && (answer.body?.pending ?? 0) === 0, `HTTP ${answer.status}, ${trail.length} transactions, ${answer.body?.pending ?? 0} not read yet`);
      for (const [name, pass, detail] of trailChecks(trail, who)) check(`trail: ${name}`, pass, detail);

      const signatures = [...new Set([...trail.map((entry) => entry.signature), ...fills.map((fill) => fill.tx_sig), ...decisions.map((row) => row.tx_sig)].filter(Boolean))];
      const wrong = [];
      for (const signature of signatures) {
        const [chain, listed] = [await transaction(signature), trail.find((entry) => entry.signature === signature)];
        if (!chain) wrong.push(`${signature} is not on chain`);
        else if (listed && (chain.ok !== listed.ok || chain.payer !== listed.signer || json(chain.actions) !== json(listed.actions))) wrong.push(`${signature}: the chain says ${chain.payer} ${chain.ok ? "did" : "failed"} ${chain.actions.join("+")}, the trail ${listed.signer} ${listed.actions.join("+")}`);
        else if (!listed && !chain.ok) wrong.push(`${signature} failed on chain`);
      }
      check(`every signature in the report, the decisions and the trail is on chain and is what the trail says (${signatures.length})`, signatures.length > 0 && wrong.length === 0, wrong.join("; "));
      current.trail = trail.map((entry) => ({ ...entry, by: roleOf(entry.signer), explorer: explorer(entry.signature) }));
    });
  } catch (error) {
    stopped = error;
    console.error(`\nstopped: ${error.message}`);
  }

  // 12. Everything goes back, whatever happened above.
  if (Object.keys(wallets).length) await step(12, giveBack).catch((error) => console.error(`\nthe return did not finish: ${error.message}`));

  const results = evidence.steps.flatMap((entry) => entry.checks.map((found) => found.result));
  evidence.ok = !stopped && !results.includes("fail");
  evidence.finished_at = new Date().toISOString();
  save();
  console.log("\nstep  signatures  pass  fail  skipped  title");
  for (const entry of evidence.steps) {
    const count = (result) => String(entry.checks.filter((found) => found.result === result).length).padStart(4);
    console.log(`${String(entry.n).padStart(4)}  ${String(entry.signatures.length).padStart(10)}  ${count("pass")}  ${count("fail")}  ${count("skipped").padStart(7)}  ${entry.title}`);
  }
  console.log(`\n${evidence.ok ? "The journey passed." : "The journey FAILED."} Evidence: ${out}`);
  return evidence.ok ? 0 : 1;
}

/** The script: 0 for a plan or a journey that passed, 1 for one that failed. */
export async function main(argv) {
  const o = parse(argv);
  const lacking = missing(o);
  // Before anything is read: the key file, the site and the RPC included.
  if (o.send && lacking.length) throw new Error(`--send needs ${lacking.join(", ")} on the command line: nothing is guessed or read from the environment`);
  const steps = await plan(o);
  console.log(`Broker real journey on Solana devnet\n  ${o.send ? "SENDING: signs as the funder and four fresh wallets" : "plan only: reads nothing and sends nothing; --send runs it"}`);
  if (o.send) return run(o, steps);
  for (const step of steps) console.log(`\n[${step.n}] ${step.title}\n${step.lines.map((line) => `  - ${line}`).join("\n")}`);
  console.log(`\n--send needs --site, --program, --agent, --house and --funder on the command line${lacking.length ? ` (not given here: ${lacking.join(", ")})` : " (all given)"}. It writes its evidence to --out (default journey-<UTC time>.json).`);
  return 0;
}

if (import.meta.main) process.exitCode = await main(process.argv.slice(2));
