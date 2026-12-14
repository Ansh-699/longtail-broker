// Sets up a deployed Broker program on Solana devnet for Orca Whirlpools and
// moves the SOL and tokens the hosted services and the journey need.
//
//   node scripts/devnet-setup.mjs --program <id> --reporter <address> \
//     [--keypair <signer file>] [--reporter-keypair <file>] [--reveal 180] \
//     [--markets '<[{"mint","symbol","name","pool"}]>'] [--slippage-bps 100] \
//     [--buy-usdc <SOL>] [--buy-token <mint> <devUSDC>]... \
//     [--fund <address>:<sol>:<usdc>:<token mint>:<token>]... [--from-admin] \
//     [--balances <address>,<address>...] [--preflight-wallet <address>] \
//     [--l1 <rpc>] [--fallback <rpc>|none] [--check | --send]
//
// Three modes:
//   (none)   The plan. Reads nothing: no network, no key file. Exit 0.
//   --check  Read-only: reads devnet, simulates (signatures are not verified,
//            so no key is read) and prints balances. Sends nothing.
//   --send   Signs with --keypair and acts.
//
// Steps, in order. 1 to 4 change nothing when they are already done; 5 and 6
// act every time they are asked for (a swap and a transfer are not repeated
// by this script on its own, but running it again with the same flags is
// asking again).
//
//   1. The cluster is devnet (genesis hash) and the program is deployed.
//      init_config takes only the program's upgrade authority: when the
//      config is missing, --keypair must be that key.
//   2. init_config: no validator (single ledger), --reporter, USDC mint
//      devUSDC, swap program Orca Whirlpool, commit and reveal, --reveal
//      seconds (180). An existing config must hold exactly this; the mint
//      can never be changed, and this script sends no set_config.
//   3. init_ref, signed by --reporter-keypair. --keypair pays the fee and
//      lends the reporter the board's rent, which the program takes from it.
//   4. Preflight, by simulation only, for each market: the pool is a
//      Whirlpool of the token against the config's USDC, its tick arrays
//      exist, and the swap a slice sends is accepted by the live program on
//      the live pool. With a Working mandate of this program holding the
//      token, the transaction simulated is its real slice_swap. Without one
//      (slice_swap takes only a mandate that has been through an auction
//      round, so none can exist before the first sale) it is the same
//      Whirlpool swap, same accounts and data, with a wallet that holds the
//      token in the mandate's place. The line says which. Each market is
//      reported as "route accepted" or the error.
//   5. --buy-usdc <SOL>: the signer swaps SOL for devUSDC in Orca's
//      SOL/devUSDC pool. --buy-token <mint> <devUSDC>: it swaps devUSDC for
//      a market's token. Both refuse to pay less than the pool's estimate
//      less --slippage-bps (100).
//   6. --fund <address>:<sol>:<usdc>:<token mint>:<token>: one transaction
//      per recipient, creating its token accounts as needed. Amounts are in
//      whole units (0.25, not lamports); trailing parts may be left out.
//      The journey's funder is a key of its own: funding from the program's
//      upgrade authority is refused unless --from-admin says it is meant.
//
// Every transaction is simulated first and sent only if the simulation
// passes; each signature is printed. The last thing printed is one JSON
// object: the signatures, the preflight results and the balances of the
// signer, the reporter, every recipient and --balances.
//
// The public Solana RPC limits calls (HTTP 429), so the default --l1 is
// MagicBlock's devnet endpoint; every read is spaced and moves to --fallback
// (https://api.devnet.solana.com) when it is refused.
import { address, generateKeyPairSigner, getBase58Decoder } from "@solana/kit";
import { SYSTEM_PROGRAM_ID, TOKEN_PROGRAM_ID, UPGRADEABLE_LOADER_ID, ZERO_ADDRESS, ataPda, createAtaInstruction, newNonce, programDataPda, transferInstruction, withFreshNonce } from "rollup-kit-web";
import { loadSigner, options } from "rollup-kit-web/scripts";
import * as broker from "../clients/broker/src/index.ts";
import { DEVNET_RPC_FALLBACK, DEV_USDC, MARKETS, SOL_POOL, USDC_DECIMALS, atoms, bytes, connect, explorer, failure, flags, key32, tokenAmount, tokenTransfer, units, whole } from "./lib.mjs";

// --- options ---------------------------------------------------------------
/** Every occurrence of `--name`, each with its values. */
const given = flags(process.argv.slice(2), { program: 1, reporter: 1, keypair: 1, "reporter-keypair": 1, reveal: 1, markets: 1, "slippage-bps": 1, "buy-usdc": 1, "buy-token": 2, fund: 1, balances: 1, "preflight-wallet": 1, l1: 1, fallback: 1, send: 0, check: 0, "from-admin": 0 });
const o = options({ program: process.env.BROKER_PROGRAM_ID, reporter: "", reveal: "180", markets: process.env.BROKER_MARKETS_JSON, "slippage-bps": "100", fallback: process.env.L1_RPC_FALLBACK_URL ?? DEVNET_RPC_FALLBACK });
const check = o.has("check");
if (o.send && check) throw new Error("--check sends nothing; pass --send or --check, not both");
const online = o.send || check;
if (!o.program) throw new Error("--program <the deployed Broker program id> (or BROKER_PROGRAM_ID)");
const program = address(o.program);
const revealSecs = whole(o.reveal, "--reveal");
const slippageBps = BigInt(whole(o["slippage-bps"], "--slippage-bps"));
if (revealSecs < 1 || revealSecs > broker.MAX_REVEAL_SECONDS) throw new Error(`--reveal is 1 to ${broker.MAX_REVEAL_SECONDS} seconds`);
if (slippageBps > 1_000n) throw new Error("--slippage-bps is at most 1,000 (10%)");

const markets = (o.markets ? JSON.parse(o.markets) : MARKETS).map((market) => ({ ...market, mint: address(market.mint), pool: address(market.pool) }));
if (!markets.length || new Set(markets.map((market) => market.mint)).size !== markets.length) throw new Error("--markets names no market, or a token twice");
const marketOf = (mint) => markets.find((market) => market.mint === mint);

const buyUsdc = given["buy-usdc"].map(([sol]) => atoms(sol, 9, "--buy-usdc"));
const buyToken = given["buy-token"].map(([mint, usdc]) => {
  const market = marketOf(address(mint));
  if (!market) throw new Error(`--buy-token ${mint}: not one of the markets (${markets.map((m) => m.symbol).join(", ")})`);
  return { market, usdc: atoms(usdc, USDC_DECIMALS, "--buy-token") };
});
// Token amounts are kept as text until the mint's decimals are known.
const funds = given.fund.map(([text]) => {
  const parts = text.split(":");
  if (![2, 3, 5].includes(parts.length)) throw new Error(`--fund is <address>:<sol>[:<usdc>[:<token mint>:<token>]]: ${text}`);
  const [to, sol, usdc = "0", mint, token] = parts;
  return { to: address(to), sol: atoms(sol, 9, "--fund sol"), usdc: atoms(usdc, USDC_DECIMALS, "--fund usdc"), mint: mint ? address(mint) : null, token };
});
const watched = (o.get("balances") ?? "").split(",").filter(Boolean).map((key) => address(key));
const preflightWallet = o.get("preflight-wallet") ? address(o.get("preflight-wallet")) : null;

// --- signers -----------------------------------------------------------------
// Key files are read with --send only.
if (o.send && !o.get("keypair") && !process.env.KEYPAIR) throw new Error("--send needs --keypair <file> (or KEYPAIR): the signer is never guessed");
const signer = o.send ? await loadSigner(o.keypair) : null;
const reporterSigner = o.send && o.get("reporter-keypair") ? await loadSigner(o.get("reporter-keypair")) : null;
if (reporterSigner && o.reporter && reporterSigner.address !== o.reporter) throw new Error(`--reporter-keypair is ${reporterSigner.address}, not --reporter ${o.reporter}`);
// Named for init_config; a run on a program that is already initialised may leave it out.
let reporterAddress = o.reporter ? address(o.reporter) : (reporterSigner?.address ?? null);
const noReporter = "--reporter <address>: the key that posts reference prices (init_config records it)";
if (!reporterAddress && !online) throw new Error(noReporter);

const fallback = o.fallback && o.fallback !== "none" ? o.fallback : null;
console.log(`Broker devnet setup\n  program ${program}\n  RPC ${new URL(o.l1).origin}${fallback ? `, then ${new URL(fallback).origin}` : ""}\n  ${o.send ? `SENDING as ${signer.address}` : check ? "check: reads and simulates, sends nothing" : "plan only: reads nothing. --check reads devnet and simulates; --send signs and sends"}`);

// --- RPC ---------------------------------------------------------------------
// Spaced calls that move to the fallback when refused, and a send that simulates first (lib.mjs).
const rpc = connect([o.l1, fallback]);
const { call, accounts, account, simulate } = rpc;

const report = { cluster: "devnet", program, signatures: [], preflight: [], balances: {} };

/**
 * One step. The plan prints it. With --send it is simulated, and only a
 * transaction that passes is signed, sent once (the same bytes again while
 * the cluster has not seen them) and waited for.
 */
async function step(label, instructions, payer = signer, extra = []) {
  if (!o.send) {
    console.log(`[${check ? "check: not sent" : "plan"}] ${label}`);
    for (const ix of instructions) console.log(`  program ${ix.programAddress}, ${(ix.accounts ?? []).length} accounts, data ${Buffer.from(ix.data ?? []).toString("hex").slice(0, 80)}`);
    return null;
  }
  const signature = await rpc.send(label, instructions, payer, extra);
  console.log(`${label}: ${signature}`);
  report.signatures.push({ step: label, signature, explorer: explorer(signature) });
  return signature;
}

// --- 1. the cluster, the program and its upgrade authority -------------------------
let authority = null;
if (online) {
  await rpc.devnetOnly();
  const [deployed, programData] = await accounts([program, await programDataPda(program)]);
  if (!deployed?.executable || deployed.owner !== UPGRADEABLE_LOADER_ID || !programData) throw new Error(`${program} is not a deployed upgradeable program on devnet: deploy it first`);
  // ProgramData: 4 bytes of state, the slot (8), then the authority as an option (tag at 12, key at 13).
  authority = programData.data[12] === 1 ? key32(programData.data, 13) : null;
  console.log(`cluster: Solana devnet. Program deployed, ${programData.data.length - 45} bytes, upgrade authority ${authority ?? "none (upgrades are disabled)"}`);
  // R9: the journey's funder is a dedicated key, never the admin.
  if (signer && funds.length && signer.address === authority && !o.has("from-admin")) {
    throw new Error(`--fund from ${signer.address} refused: it is the program's upgrade authority, and the journey's funder is a key of its own. Fund from that key, or pass --from-admin if the admin is meant to pay.`);
  }
} else {
  console.log("[plan] verify the cluster is Solana devnet and read the program's upgrade authority");
  if (funds.length) console.log("[plan] --fund is refused when the signer is the program's upgrade authority, unless --from-admin is given");
}

// --- 2. init_config ------------------------------------------------------------------
const [configKey, payerKey] = await Promise.all([broker.configPda(program), broker.payerPda(program)]);
let config = online ? await account(configKey).then((found) => found && broker.decodeConfig(found.data)) : null;
reporterAddress ??= config?.reporter ?? null;
if (!reporterAddress) throw new Error(noReporter);
const wanted = { validator: ZERO_ADDRESS, reporter: reporterAddress, usdcMint: DEV_USDC, swapProgram: broker.WHIRLPOOL_PROGRAM_ID, bidMode: broker.BidMode.CommitReveal, revealSecs };
const initConfig = async (admin) => [await broker.initConfig(program, { admin, ...wanted })];
const configLabel = `init_config: single ledger, reporter ${reporterAddress}, devUSDC, Orca Whirlpool, commit and reveal, ${revealSecs} s to reveal`;
if (online) {
  if (config) {
    const differs = Object.entries(wanted).filter(([field, value]) => config[field] !== value).map(([field, value]) => `${field} is ${config[field]}, not ${value}`);
    if (differs.length) throw new Error(`${program} is already initialised with another config: ${differs.join("; ")}. The USDC mint cannot be changed; the rest is set_config's, which this script does not send.`);
    console.log(`init_config: already done (config ${configKey} holds exactly this, admin ${config.admin}${config.pause ? ", PAUSED" : ""})`);
  } else if (o.send) {
    if (signer.address !== authority) throw new Error(`init_config must be signed by the program's upgrade authority (${authority ?? "none: upgrades are disabled"}), not ${signer.address}`);
    await step(configLabel, await initConfig(signer.address));
    config = broker.decodeConfig((await account(configKey)).data);
  } else {
    await step(`${configLabel} (the config does not exist yet)`, await initConfig(authority ?? ZERO_ADDRESS));
  }
} else {
  await step(configLabel, await initConfig((await generateKeyPairSigner()).address));
}

// --- 3. init_ref ---------------------------------------------------------------------
if (online && config) {
  const kept = broker.decodePayer((await account(payerKey)).data).refNonce;
  const board = /^0+$/.test(kept) ? null : await broker.refPda(program, kept);
  if (board && (await account(board))?.owner === program) {
    console.log(`init_ref: already done (reference board ${board})`);
  } else if (o.send) {
    if (!reporterSigner) throw new Error(`init_ref needs --reporter-keypair: the config's reporter ${config.reporter} signs it`);
    // On a single ledger the board's rent comes out of the reporter, which
    // must stay rent exempt itself: the signer lends what is missing.
    const [boardRent, walletRent, held] = [BigInt(await call("getMinimumBalanceForRentExemption", [broker.LAYOUTS.RefBoard.size])), BigInt(await call("getMinimumBalanceForRentExemption", [0])), (await account(reporterSigner.address))?.lamports ?? 0n];
    const short = boardRent + walletRent - held;
    const lend = short > 0n && signer.address !== reporterSigner.address ? [transferInstruction(signer.address, reporterSigner.address, short)] : [];
    await withFreshNonce(async (nonce) => step(`init_ref (the reference board${lend.length ? `; ${units(short, 9)} SOL of rent lent to the reporter` : ""})`, [...lend, await broker.initRef(program, { reporter: reporterSigner.address, nonce, kept: board ? kept : null })], signer, signer.address === reporterSigner.address ? [] : [reporterSigner]));
  } else {
    await step("init_ref (the reference board does not exist yet)", [await broker.initRef(program, { reporter: reporterAddress, nonce: newNonce() })]);
  }
} else {
  await step("init_ref: the reference board at a fresh nonce, signed by --reporter-keypair, its rent lent by --keypair", [await broker.initRef(program, { reporter: reporterAddress, nonce: newNonce() })]);
}

// --- 4. preflight: is the route of a slice accepted? ---------------------------------
const readPool = rpc.pool;
const mintDecimals = async (mint) => marketOf(mint)?.decimals ?? (mint === DEV_USDC ? USDC_DECIMALS : (await account(mint))?.data[44]);
const ranWhirlpool = (logs) => (logs ?? []).includes(`Program ${broker.WHIRLPOOL_PROGRAM_ID} success`);

/** A Working mandate of this program for `mint` that could be sliced now, if there is one. */
async function workingMandate(mint) {
  const { size, disc, fields } = broker.LAYOUTS.Mandate;
  // The config is as long as a mandate: the discriminator tells them apart.
  const filters = [{ dataSize: size }, { memcmp: { offset: 0, bytes: getBase58Decoder().decode(new TextEncoder().encode(disc)) } }, { memcmp: { offset: fields.mint, bytes: mint } }];
  const found = await call("getProgramAccounts", [program, { encoding: "base64", commitment: "confirmed", filters }]);
  const now = BigInt(Math.floor(Date.now() / 1000));
  return found
    .map((entry) => ({ address: address(entry.pubkey), ...broker.decodeMandate(bytes(entry.account)) }))
    .find((m) => m.status === broker.MandateStatus.Working && m.expiry > now && m.qtyTotal > m.qtySold && now - m.lastSliceAt >= BigInt(m.minGap));
}

/** A wallet holding at least `qty` of `mint`: the one given, the signer, or the largest holder that is not the pool. */
async function holderOf(mint, qty, state) {
  for (const wallet of [preflightWallet, signer?.address].filter(Boolean)) {
    if (tokenAmount(await account(await ataPda(wallet, mint))) >= qty) return { wallet, source: await ataPda(wallet, mint) };
  }
  if (preflightWallet) throw new Error(`--preflight-wallet ${preflightWallet} holds less than ${qty} atoms`);
  const { value: largest } = await call("getTokenLargestAccounts", [mint, { commitment: "confirmed" }]);
  const candidates = largest.filter((entry) => BigInt(entry.amount) >= qty && entry.address !== state.vaultA && entry.address !== state.vaultB).map((entry) => address(entry.address));
  const found = await accounts(candidates);
  for (const [index, source] of candidates.entries()) {
    if (found[index]?.owner !== TOKEN_PROGRAM_ID) continue;
    const wallet = key32(found[index].data, 32);
    // A plain wallet, not a program's account: the swap is what that wallet could send itself.
    if ((await account(wallet))?.owner === SYSTEM_PROGRAM_ID) return { wallet, source };
  }
  throw new Error("no wallet holding the token was found to simulate with: pass --preflight-wallet <address>");
}

async function preflight(market) {
  const usdcMint = config?.usdcMint ?? DEV_USDC;
  const { state, tickArrays } = await readPool(market.pool, market.mint);
  const measured = broker.orcaMeasure(state, market.mint, usdcMint);
  const decimals = await mintDecimals(market.mint);
  const facts = { pool: market.pool, mid_px: measured.midPx.toString(), fee_bps: measured.feeBps, price: Number(measured.midPx) / Number(broker.PX_SCALE) * 10 ** (decimals - USDC_DECIMALS) };
  if (config && config.swapProgram !== broker.WHIRLPOOL_PROGRAM_ID) throw new Error(`the config allows swaps through ${config.swapProgram}, not the Whirlpool program`);

  const mandate = config ? await workingMandate(market.mint) : null;
  if (mandate) {
    // The real thing: this mandate's next slice, as its agent would send it.
    const one = 10n ** BigInt(decimals);
    const qty = [mandate.maxSliceQty, mandate.qtyTotal - mandate.qtySold, one].reduce((least, n) => (n < least ? n : least));
    const estimate = broker.orcaQuote(state, market.mint, qty);
    const route = await broker.orcaRoute({ pool: market.pool, state, mint: market.mint, mandate: mandate.address, vaultT: mandate.vaultT, vaultUsdc: mandate.vaultUsdc, tickArrays, qty, threshold: broker.afterSlippage(estimate) });
    const simulated = await simulate([await broker.sliceSwap(program, { agent: mandate.agent, mandate: mandate.address, mint: market.mint, usdcMint, qty, ...route })], mandate.agent);
    const through = { ...facts, simulated: "slice_swap", mandate: mandate.address, qty: qty.toString(), estimate: estimate.toString(), units: simulated.unitsConsumed };
    if (!simulated.err) return { ...through, result: "route accepted" };
    // The swap ran and Broker then refused the slice (its price, most likely): the route itself was accepted.
    if (ranWhirlpool(simulated.logs)) return { ...through, result: "route accepted", then: failure("the slice was refused after the swap", simulated).message.split("\n")[0] };
    throw failure("slice_swap", simulated);
  }

  // No mandate can be sliced yet: the same swap, a wallet in the mandate's place.
  const qty = 10n ** BigInt(decimals);
  const { wallet, source } = await holderOf(market.mint, qty, state);
  const estimate = broker.orcaQuote(state, market.mint, qty);
  const payer = signer?.address ?? authority ?? wallet;
  const proceeds = await ataPda(wallet, usdcMint);
  const aToB = broker.sellsA(state, market.mint);
  const swap = await broker.orcaSwap({ wallet, pool: market.pool, state, mintIn: market.mint, amountIn: qty, minOut: broker.afterSlippage(estimate), tickArrays, ...(aToB ? { ownerA: source } : { ownerB: source }) });
  const before = tokenAmount(await account(proceeds));
  const simulated = await simulate([await createAtaInstruction(payer, wallet, usdcMint), swap], payer, [proceeds]);
  if (simulated.err) throw failure("the Whirlpool swap", simulated);
  const out = tokenAmount({ data: bytes(simulated.accounts[0]) }) - before;
  return { ...facts, result: "route accepted", simulated: "the Whirlpool swap a slice sends, with a wallet in the mandate's place (no mandate of this program can be sliced yet)", wallet, qty: qty.toString(), estimate: estimate.toString(), out: out.toString(), units: simulated.unitsConsumed };
}

for (const market of markets) {
  if (!online) {
    console.log(`[plan] preflight ${market.symbol}: simulate the swap of a slice in pool ${market.pool} and report "route accepted" or the error`);
    continue;
  }
  let outcome;
  try {
    outcome = await preflight(market);
  } catch (error) {
    outcome = { pool: market.pool, result: "error", error: error.message };
  }
  report.preflight.push({ market: market.symbol, mint: market.mint, ...outcome });
  console.log(`preflight ${market.symbol}: ${outcome.result === "error" ? `ERROR ${outcome.error}` : `${outcome.result} (${outcome.simulated}${outcome.then ? `; ${outcome.then}` : ""})`}`);
}
// With --send a refused route stops the run before any SOL is spent on tokens.
const refused = report.preflight.filter((entry) => entry.result === "error");
if (o.send && refused.length && (buyUsdc.length || buyToken.length || funds.length)) throw new Error(`the preflight failed for ${refused.map((entry) => entry.market).join(", ")}: nothing was bought or funded`);

// --- 5. buys -------------------------------------------------------------------------
/** Who acts: the signer; in a check, the address the instructions are shown for. */
const actor = () => signer?.address ?? authority ?? ZERO_ADDRESS;
/** The signer's own swap of exactly `amountIn` of `mintIn`, refused under the estimate less the slippage. */
async function buy(label, pool, mintIn, mintOut, amountIn, [decimalsIn, decimalsOut]) {
  if (!online) return console.log(`[plan] ${label}: one Whirlpool swap in pool ${pool}, refused if it pays under the pool's estimate less ${slippageBps} bps`);
  const wallet = actor();
  const { state, tickArrays } = await readPool(pool, mintIn);
  if (![state.mintA, state.mintB].includes(mintOut)) throw new Error(`pool ${pool} does not hold ${mintOut}`);
  const estimate = broker.orcaQuote(state, mintIn, amountIn);
  const minOut = broker.afterSlippage(estimate, slippageBps);
  if (!estimate || minOut === 0n) throw new Error(`${label}: the pool's estimate is nothing`);
  const swap = await broker.orcaSwap({ wallet, pool, state, mintIn, amountIn, minOut, tickArrays });
  const instructions = mintIn === broker.WSOL_MINT ? [...(await broker.wrapSol(wallet, amountIn)), await createAtaInstruction(wallet, wallet, mintOut), swap, await broker.unwrapSol(wallet)] : [await createAtaInstruction(wallet, wallet, mintOut), swap];
  await step(`${label}: ${units(amountIn, decimalsIn)} in, about ${units(estimate, decimalsOut)} out (at least ${units(minOut, decimalsOut)})`, instructions);
}
for (const lamports of buyUsdc) await buy(`buy devUSDC with ${units(lamports, 9)} SOL`, SOL_POOL, broker.WSOL_MINT, DEV_USDC, lamports, [9, USDC_DECIMALS]);
for (const { market, usdc } of buyToken) await buy(`buy ${market.symbol} with ${units(usdc, USDC_DECIMALS)} devUSDC`, market.pool, DEV_USDC, market.mint, usdc, [USDC_DECIMALS, online ? await mintDecimals(market.mint) : (market.decimals ?? 0)]);

// --- 6. funding ----------------------------------------------------------------------
for (const fund of funds) {
  const decimals = fund.mint ? (online ? await mintDecimals(fund.mint) : marketOf(fund.mint)?.decimals) : 0;
  const what = [fund.sol ? `${units(fund.sol, 9)} SOL` : "", fund.usdc ? `${units(fund.usdc, USDC_DECIMALS)} devUSDC` : "", fund.mint ? `${fund.token} ${marketOf(fund.mint)?.symbol ?? fund.mint}` : ""].filter(Boolean).join(", ");
  const label = `fund ${fund.to} with ${what || "nothing"}`;
  if (decimals === undefined) {
    if (online) throw new Error(`--fund: ${fund.mint} is not a token mint on devnet`);
    console.log(`[plan] ${label} (the mint's decimals are read with --check or --send)`);
    continue;
  }
  const from = actor();
  const token = fund.mint ? atoms(fund.token, decimals, "--fund token") : 0n;
  const instructions = [...(fund.sol ? [transferInstruction(from, fund.to, fund.sol)] : []), ...(fund.usdc ? await tokenTransfer(from, fund.to, DEV_USDC, fund.usdc) : []), ...(token ? await tokenTransfer(from, fund.to, fund.mint, token) : [])];
  if (instructions.length) await step(label, instructions);
}

// --- balances ------------------------------------------------------------------------
if (online) {
  const wallets = [...new Set([signer?.address, authority, reporterAddress, config?.admin, ...funds.map((fund) => fund.to), ...watched].filter(Boolean))];
  const mints = [...new Set([DEV_USDC, ...markets.map((market) => market.mint), ...funds.map((fund) => fund.mint).filter(Boolean)])];
  const decimals = Object.fromEntries(await Promise.all(mints.map(async (mint) => [mint, await mintDecimals(mint)])));
  const keys = (await Promise.all(wallets.map(async (wallet) => [wallet, ...(await Promise.all(mints.map((mint) => ataPda(wallet, mint))))]))).flat();
  const found = await accounts(keys);
  const role = (wallet) => [wallet === signer?.address && "signer", wallet === authority && "upgrade authority", wallet === config?.admin && "admin", wallet === reporterAddress && "reporter"].filter(Boolean).join(", ");
  for (const [index, wallet] of wallets.entries()) {
    const at = index * (mints.length + 1);
    report.balances[wallet] = {
      ...(role(wallet) ? { role: role(wallet) } : {}),
      sol: units(found[at]?.lamports ?? 0n, 9),
      ...Object.fromEntries(mints.map((mint, n) => [mint === DEV_USDC ? "devUSDC" : (marketOf(mint)?.symbol ?? mint), units(tokenAmount(found[at + 1 + n]), decimals[mint] ?? 0)])),
    };
  }
  console.log(JSON.stringify(report, null, 2));
} else {
  console.log("[plan] print the signatures, the preflight results and the balances as one JSON object");
}
// A refused route is a failed run, whatever else was done.
if (refused.length) process.exitCode = 1;
