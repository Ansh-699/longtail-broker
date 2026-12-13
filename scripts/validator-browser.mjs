// Local-validator integration only. The browser posts actual signed bytes
// directly to Solana. The Worker uses its production route/auth code with
// the existing isolated fixture service substituted for CoinGecko.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { once } from "node:events";
import { setTimeout as wait } from "node:timers/promises";
import { chromium } from "playwright";
import { getCompiledTransactionMessageDecoder, getSignatureFromTransaction, getTransactionDecoder, verifySignature } from "@solana/kit";
import { keyPairSigner } from "rollup-kit-web";
import { handle } from "../worker/src/index.ts";
import { PRO_BASE } from "../worker/src/coingecko.ts";
import { mandatePda, Opcode } from "../clients/broker/src/index.ts";

const site = "http://127.0.0.1:18792";
const edge = "http://127.0.0.1:18793";

export async function validatorBrowser({ run, rpc, signer, mint, program, service, market, api }) {
  assert.equal(rpc, "http://127.0.0.1:19999");
  assert.equal(new URL(market).hostname, "127.0.0.1");
  assert.equal(new URL(api).hostname, "127.0.0.1");
  const env = { COINGECKO_API_KEY: service, SERVICE_TOKEN: service, AGENT_ORIGIN: api, APP_ORIGIN: site };
  const deps = {
    now: Date.now, cache: new Map(),
    fetch(input, init) {
      if (input.startsWith(PRO_BASE)) input = market + "/v1/fixtures/" + input.slice(PRO_BASE.length);
      assert([market, api].includes(new URL(input).origin));
      return fetch(input, { ...init, redirect: "error" });
    },
  };
  const server = createServer(async (req, res) => {
    try {
      const answer = await handle(new Request(edge + req.url, { method: req.method, headers: req.headers }), env, deps);
      res.writeHead(answer.status, Object.fromEntries(answer.headers));
      res.end(await answer.text());
    } catch { res.writeHead(500).end(); }
  });
  server.listen(18793, "127.0.0.1");
  await once(server, "listening");
  const app = spawn(process.execPath, ["node_modules/next/dist/bin/next", "start", "-H", "127.0.0.1", "-p", "18792"], {
    cwd: run + "/web", env: { PATH: process.env.PATH, HOME: process.env.HOME, NEXT_TELEMETRY_DISABLED: "1" },
    stdio: ["ignore", "inherit", "inherit"],
  });
  let browser;
  const stop = async () => {
    await browser?.close();
    app.kill("SIGTERM");
    server.close();
    server.closeAllConnections();
  };
  try {
    for (const url of [site, api + "/healthz"]) {
      for (let n = 0; n < 100; n++) {
        if (await fetch(url).then(r => r.ok, () => false)) break;
        if (n === 99) throw Error("Service did not start at " + url);
        await wait(200);
      }
    }
    browser = await chromium.launch({ channel: "chrome" });
    const page = await browser.newPage({ serviceWorkers: "block", viewport: {width: 1280, height: 840} });
    page.setDefaultTimeout(30_000);
    const errors = [];
    const signed = [];
    const wallet = keyPairSigner(signer);
    let mandate;
    page.on("pageerror", e => { errors.push(e.message); console.log("browser error", e.message); });
    page.on("response", r => { if (r.status() >= 400) errors.push(r.status() + " " + r.url()); });
    await page.route("**/*", route => {
      const url = new URL(route.request().url());
      if ([site, edge, rpc].includes(url.origin)) return route.continue();
      errors.push(url.origin);
      return route.abort();
    });
    await page.exposeFunction("signWire", async bytes => {
      const wire = await wallet.signTransaction(Uint8Array.from(bytes));
      const tx = getTransactionDecoder().decode(wire);
      assert(await verifySignature(signer.keyPair.publicKey, tx.signatures[signer.address], tx.messageBytes));
      const { staticAccounts, instructions } = getCompiledTransactionMessageDecoder().decode(tx.messageBytes);
      const ix = instructions.at(-1);
      assert.equal(staticAccounts[ix.programAddressIndex], program);
      const data = Buffer.from(ix.data);
      const op = data[0];
      assert.equal(op, [Opcode.CREATE_MANDATE, Opcode.CANCEL_MANDATE, Opcode.CLOSE_MANDATE][signed.length]);
      if (op === Opcode.CREATE_MANDATE) {
        mandate = await mandatePda(program, signer.address, data.readBigUInt64LE(1));
        assert.equal(staticAccounts[ix.accountIndices[2]], mandate);
        assert.equal(data.readBigUInt64LE(41), 1_000_000_000_000n);
        assert.equal(data.readBigUInt64LE(49), 800_000n);
        assert.equal(data.readBigUInt64LE(57), 50_000_000_000n);
        assert.equal(data.readUInt32LE(65), 20);
      } else assert.equal(staticAccounts[ix.accountIndices[1]], mandate);
      signed.push(getSignatureFromTransaction(tx));
      return Array.from(wire);
    });
    await page.addInitScript(address => {
      const accounts = [{ address, features: ["solana:signTransaction"] }];
      window.addEventListener("wallet-standard:app-ready", ({ detail }) => detail.register({
        name: "Local validator signer", accounts,
        features: {
          "standard:connect": { connect: async () => ({ accounts }) },
          "solana:signTransaction": { signTransaction: async ({ transaction }) => [{
            signedTransaction: Uint8Array.from(await window.signWire(Array.from(transaction))),
          }] },
        },
      }));
    }, signer.address);
    const click = name => page.getByRole("button", { name, exact: true }).first().click();
    await page.goto(site + "/new?mint=" + mint);
    await page.getByText(/Local test token/).waitFor();
    await click("Connect wallet");
    for (const [field, value] of Object.entries({ quantity:"1,000", minPrice:"0.80", deadlineHours:"0.2", maxSlice:"50", minGapSeconds:"20" })) {
      await page.locator("#" + field).fill(value);
    }
    await page.getByText(/Dumping 1,000/).waitFor();
    await click("Sign and fund the mandate");
    await page.waitForURL(/\/m\/[A-Za-z0-9]+$/).catch(async error => {
      console.error(await page.locator(".error").allTextContents(), errors);
      throw error;
    });
    assert.equal(page.url(), site + "/m/" + mandate);
    assert.equal(signed.length, 1);
    console.log("PASS  Chrome signed and funded the on-chain mandate", mandate, signed[0]);
    return { page, click, signed, mandate, errors, stop };
  } catch (error) {
    await stop();
    throw error;
  }
}

export async function finish({ page, click, signed, mandate, errors }, { program, owner, agent, T, U, step, rpc, read, balance }) {
  const { accountBytes } = await import("rollup-kit-web/scripts");
  const broker = await import("../clients/broker/src/index.ts");
  const state = () => read(mandate, broker.decodeMandate);
  const before = await state();
  assert(before.slices >= 2 && before.live === 0 && before.status === broker.MandateStatus.Working);
  assert.equal(await balance(owner.address, T), 0n);
  assert.equal(await balance(owner.address, U), 0n);
  await assert.rejects(step("agent attempts cancellation", [
    broker.cancelMandate(program, { owner: agent.address, mandate })
  ], agent.signer), {code: 0x7001});
  await click("Cancel the mandate");
  await page.getByText("Cancelled", {exact:true}).waitFor();
  const cancelled = await state();
  assert.equal(cancelled.status, broker.MandateStatus.Cancelled);
  assert.equal(cancelled.qtySold, before.qtySold);
  console.log("PASS  Only the owner could cancel, after automatic slices", signed[1]);
  await click("Close and pay out");
  await page.getByText("Paid out", {exact:true}).waitFor();
  assert.equal((await state()).status, broker.MandateStatus.Closed);
  assert.equal(signed.length, 3);
  assert.equal(await balance(owner.address, T), before.qtyTotal - before.qtySold);
  assert.equal(await balance(owner.address, U), before.proceeds);
  const { book, blockT, proceeds, escrow } = await broker.listingAccounts(program, mandate, 0);
  for (const key of [book, blockT, proceeds, escrow, before.vaultT, before.vaultUsdc])
    assert.equal(await accountBytes(rpc, key), null);
  console.log("PASS  Owner received", before.qtyTotal - before.qtySold, "token atoms and", before.proceeds, "test USDC atoms. All vaults closed", signed[2]);

  await page.getByRole("link", {name:"Report", exact:true}).click();
  await page.getByRole("heading", {name:"TEST report"}).waitFor();
  const count = before.slices + 1;
  await click("Previous fill");
  await page.getByText(new RegExp(`Fill ${count - 1} of ${count}`)).waitFor();
  await click("Next fill");
  const [download] = await Promise.all([page.waitForEvent("download"), click(`Download ${count} logged fills (CSV)`)]);
  assert.equal(download.suggestedFilename(), `broker-${mandate}-fills.csv`);
  const {readFile} = await import("node:fs/promises");
  const csv = (await readFile(await download.path(), "utf8")).trim().split(/\r?\n/);
  assert.equal(csv.shift(), "time_utc,kind,tokens,usdc,transaction");
  assert.equal(csv.length, count);
  const { report } = await (await fetch(`${edge}/v1/mandates/${mandate}/report`)).json();
  assert.equal(BigInt(report.proceeds), before.proceeds);
  assert.equal(BigInt(report.qty_sold), before.qtySold);
  const signatures = csv.map(row => row.split(",").at(-1));
  assert.deepEqual(signatures, report.fills.map(fill => fill.tx_sig));
  const receipts = await rpc.getSignatureStatuses([...signed, ...signatures], {searchTransactionHistory:true}).send();
  assert(receipts.value.every(s => s && !s.err && ["confirmed", "finalized"].includes(s.confirmationStatus)));
  await page.getByRole("link", {name:"Mandates", exact:true}).click();
  await page.locator(`a[href="/m/${mandate}"]`).filter({hasText:"Closed"}).waitFor();
  await click("Log out");
  await page.reload();
  await page.waitForFunction(() => document.querySelector("header button")?.textContent === "Connect wallet");
  for (let attempt = 0; attempt < 3; attempt++) {
    await click("Connect wallet");
    if (await page.getByRole("heading", {name:"Your mandates"}).waitFor({timeout:2000}).then(() => true, () => false)) break;
  }
  await page.locator(`a[href="/m/${mandate}"]`).filter({hasText:"Closed"}).click();
  await page.getByText("Paid out", {exact:true}).waitFor();
  console.log("PASS  Report, CSV and signed transactions reconcile after reconnect", signatures);
  assert.deepEqual(errors, []);
}
