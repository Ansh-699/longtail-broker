// Initialises a deployed Broker program: the config, in rollup mode the
// first top-up of the program's fee payer, and the reference board.
//
//   node scripts/init.mjs --program <id> --usdc <mint> --swap <program> \
//     [--validator <rollup validator>] [--bid-mode direct|commit-reveal] [--reveal 60] \
//     [--topup <lamports>] [--keypair <admin file>] [--reporter-keypair <file>] --send
//
// --keypair is the program's upgrade authority: init_config takes the
// program's ProgramData account and refuses any other signer, so nobody can
// init a fresh deploy first. The script reads the ProgramData account and
// stops before sending if the key is not the one it names.
//
// Without --validator the program runs in local mode: nothing is delegated
// and there is no fee payer to fund. With it, init_config delegates the
// payer, and a payer holding only its rent cannot commit
// (InsufficientFundsForRent), so the first top-up is part of init. On a
// local validator the ephemeral SPL program's rent pool starts empty and is
// funded first. The agent's top-up job keeps the payer funded afterwards.
//
// A dry run unless --send: it builds every instruction for placeholder
// wallets and reads no key file.
import { address, generateKeyPairSigner, getAddressDecoder } from "@solana/kit";
import { ZERO_ADDRESS, programDataPda, topUp, topUpRentPoolPda, transferInstruction, withFreshNonce } from "rollup-kit-web";
import { accountBytes, banner, loadSigner, login, options, rpcFor, send } from "rollup-kit-web/scripts";
import * as broker from "../clients/broker/src/index.ts";

const o = options({ program: process.env.BROKER_PROGRAM_ID, usdc: "", swap: "", "bid-mode": "", reveal: "60", topup: "50000000" });
banner(o, "Broker init");
if (!o.program || !o.usdc || !o.swap) throw new Error("--program, --usdc and --swap are required");
const program = address(o.program);
const rollup = !!o.validator;
const local = ["127.0.0.1", "localhost", "[::1]"].includes(new URL(o.l1).hostname);
const door = (o.get("er") ? o.er : process.env.TEE_RPC_URL || process.env.ER_RPC_URL)?.replace(/\/+$/, "");
if (rollup && o.send && !door) throw new Error("set TEE_RPC_URL or --er to the private validator's query filtering endpoint");
o["bid-mode"] ||= rollup ? "direct" : "commit-reveal";
const bidMode = { direct: broker.BidMode.Direct, "commit-reveal": broker.BidMode.CommitReveal }[o["bid-mode"]];
if (bidMode === undefined) throw new Error("--bid-mode is direct or commit-reveal");
if (rollup && bidMode !== broker.BidMode.Direct) throw new Error("private custody requires direct bids in a sealed book");
const l1 = rpcFor(o.l1);

const admin = o.send ? await loadSigner(o.keypair) : await generateKeyPairSigner();
const reporter = o.send && o.get("reporter-keypair") ? await loadSigner(o.get("reporter-keypair")) : admin;
if (!o.send) console.log(`(dry run: instructions for a placeholder admin, ${o["bid-mode"]} bids)`);
if (o.send && (await accountBytes(l1, await broker.configPda(program)))) throw new Error(`${program} is already initialised`);
if (o.send) {
  // ProgramData: 4 bytes of state, the slot (8), then the authority as an option (tag at 12, key at 13).
  const programData = await accountBytes(l1, await programDataPda(program));
  const authority = programData?.data[12] === 1 ? getAddressDecoder().decode(programData.data.subarray(13, 45)) : null;
  if (authority !== admin.address) throw new Error(`init_config must be signed by the program's upgrade authority (${authority ?? "none: upgrades are disabled"}), not ${admin.address}`);
}

// Authenticate before any irreversible base-layer writes.
const er = rollup && o.send ? rpcFor(`${door}/?token=${encodeURIComponent(await login(door, reporter))}`) : l1;
await send(o, l1, "init_config", [
  await broker.initConfig(program, {
    admin: admin.address,
    validator: rollup ? address(o.validator) : ZERO_ADDRESS,
    reporter: reporter.address,
    usdcMint: address(o.usdc),
    swapProgram: address(o.swap),
    bidMode,
    revealSecs: bidMode === broker.BidMode.CommitReveal ? Number(o.reveal) : 0,
  }),
], admin);

if (rollup) {
  const payer = await broker.payerPda(program);
  if (local) await send(o, l1, "fund the local ephemeral SPL rent pool", [transferInstruction(admin.address, await topUpRentPoolPda(), 50_000_000)], admin);
  await send(o, l1, `first top-up of the fee payer ${payer}`, [await topUp(admin.address, payer, BigInt(o.topup))], admin);
  if (o.send) {
    for (let i = 0; i < 150; i++) {
      const found = await accountBytes(er, payer);
      if (found && BigInt(found.lamports) >= BigInt(o.topup)) {
        console.log(`the payer holds ${found.lamports} lamports in the rollup`);
        break;
      }
      if (i === 149) throw new Error("the top-up did not reach the payer in the rollup within 30 s");
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
  }
}
// The board is made at a fresh nonce the payer keeps; one someone funded first is
// refused (AddressTaken) and the next nonce is tried.
await withFreshNonce(async (nonce) => send(o, er, "init_ref (the reference board, at a fresh nonce)", [await broker.initRef(program, { reporter: reporter.address, nonce })], reporter));
