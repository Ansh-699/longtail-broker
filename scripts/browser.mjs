// Run against the local build and fixture server from README. A disposable
// Wallet Standard signer signs real transaction bytes. Playwright intercepts
// the RPC writes, checks their signatures and replays account states locally.
import assert from "node:assert/strict";
import { chromium } from "playwright";
import { generateKeyPairSigner, getAddressEncoder, getCompiledTransactionMessageDecoder, getSignatureFromTransaction, getTransactionDecoder, verifySignature } from "@solana/kit";
import { keyPairSigner, TOKEN_PROGRAM_ID } from "rollup-kit-web";
import { mandatePda, MandateStatus, Opcode } from "../clients/broker/src/index.ts";
import fixture from "../clients/broker/fixtures/broker.json" with { type: "json" };

const site = process.env.SITE || "http://127.0.0.1:3100";
const signer = await generateKeyPairSigner();
const wallet = keyPairSigner(signer);
const { mint } = fixture.inputs;
const mintData = Buffer.alloc(82);
mintData.set([9, 1], 44);
const account = (data, owner) => ({ owner, lamports: 1, data: [data.toString("base64"), "base64"], executable: false });
const settings = Buffer.from(fixture.samples.config.hex, "hex");
const offsets = fixture.layouts.Config.fields;
settings.fill(0, offsets.validator, offsets.validator + 32);
settings[offsets.bid_mode] = 1;
settings.writeUInt32LE(60, offsets.reveal_secs);
const state = Buffer.from(fixture.samples.mandate.hex, "hex");
const fields = fixture.layouts.Mandate.fields;
state.set(getAddressEncoder().encode(signer.address), fields.owner);
state.writeUInt32LE(0, fields.listings);
const sent = [];
let mandate;

const browser = await chromium.launch({ channel: process.env.CHROME_CHANNEL || "chrome" });
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const capture = async (name) => {
    if (process.env.BROKER_SCREENSHOTS === "1") {
      await page.screenshot({ path: `docs/screenshots/${name}.png`, animations: "disabled", fullPage: true });
    }
  };
  page.setDefaultTimeout(12_000);
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.exposeFunction("signWire", async (bytes) => Array.from(await wallet.signTransaction(Uint8Array.from(bytes))));
  await page.addInitScript((address) => {
    const accounts = [{ address, features: ["solana:signTransaction"] }];
    window.addEventListener("wallet-standard:app-ready", ({ detail }) => detail.register({
      name: "Disposable signer",
      accounts,
      features: {
        "standard:connect": { connect: async () => ({ accounts }) },
        "solana:signTransaction": { signTransaction: async ({ transaction }) => [{
          signedTransaction: Uint8Array.from(await window.signWire(Array.from(transaction))),
        }] },
      },
    }));
  }, signer.address);
  await page.route("**/*", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    if (!["127.0.0.1", "localhost"].includes(url.hostname)) return route.abort();
    if (url.pathname !== "/rpc" || req.method() !== "POST") return route.continue();
    const { method, params, id } = req.postDataJSON();
    const reply = (value, wrapped = true) => route.fulfill({
      headers: { "access-control-allow-origin": "*" },
      json: { jsonrpc: "2.0", id, result: wrapped ? { context: { slot: 1 }, value } : value },
    });
    if (method === "getLatestBlockhash") return reply({ blockhash: mint, lastValidBlockHeight: 100 });
    if (method === "getSignatureStatuses") return reply([{ err: null, confirmationStatus: "confirmed" }]);
    if (method === "getMultipleAccounts" && params[0][0] === mint) return reply([account(mintData, TOKEN_PROGRAM_ID), account(settings, fixture.programId)]);
    if (method === "getMultipleAccounts" && params[0][0] === mandate) return reply([account(state, fixture.programId)]);
    if (method !== "sendTransaction") return route.continue();
    const tx = getTransactionDecoder().decode(Buffer.from(params[0], "base64"));
    assert(await verifySignature(signer.keyPair.publicKey, tx.signatures[signer.address], tx.messageBytes));
    const { staticAccounts, instructions } = getCompiledTransactionMessageDecoder().decode(tx.messageBytes);
    const ix = instructions.at(-1);
    assert.equal(staticAccounts[ix.programAddressIndex], fixture.programId);
    const data = Buffer.from(ix.data);
    const opcode = data[0];
    if (opcode === Opcode.CREATE_MANDATE) {
      const id = data.readBigUInt64LE(1);
      mandate = await mandatePda(fixture.programId, signer.address, id);
      assert.equal(staticAccounts[ix.accountIndices[2]], mandate);
      assert.equal(data.readBigUInt64LE(41), 1_000_000_000_000n);
      assert.equal(data.readBigUInt64LE(49), 900_000n);
      state.writeBigUInt64LE(id, fields.id);
      state[fields.status] = MandateStatus.Open;
    } else {
      assert.equal(staticAccounts[ix.accountIndices[1]], mandate);
      state[fields.status] = opcode === Opcode.CANCEL_MANDATE ? MandateStatus.Cancelled : MandateStatus.Closed;
    }
    sent.push(opcode);
    return reply(getSignatureFromTransaction(tx), false);
  });

  await page.goto(`${site}/new?mint=${mint}`);
  await page.getByText(/Fixture Token/).waitFor();
  await page.getByRole("button", { name: "Connect wallet" }).first().click();
  await page.locator("#quantity").fill("1,000");
  await page.getByText(/Dumping 1,000/).waitFor();
  await page.locator("#minPrice").fill("0.90");
  await page.locator("#deadlineHours").fill("48");
  await page.locator("#deadlineHours").blur();
  await capture("new-mandate");
  await page.getByRole("button", { name: "Sign and fund the mandate" }).click();
  await page.getByRole("button", { name: "Cancel the mandate" }).click();
  await page.getByText("Cancelled", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Close and pay out" }).click();
  await page.getByText("Closed", { exact: true }).waitFor();
  assert.deepEqual(sent, [Opcode.CREATE_MANDATE, Opcode.CANCEL_MANDATE, Opcode.CLOSE_MANDATE]);
  await page.goto(`${site}/m/${fixture.pdas.mandate}`);
  await page.getByText("Auction result", { exact: true }).waitFor();
  await page.getByText(/Auction 40% · Slices 5%/).waitFor();
  await page.getByText("Sold a slice", { exact: true }).waitFor();
  await capture("mandate");
  await page.getByRole("link", { name: "Report" }).click();
  await page.getByText("+21.69%").waitFor();
  await page.getByText("450 FIXT sold", { exact: true }).waitFor();
  await page.getByText("1,000 FIXT at once", { exact: true }).waitFor();
  await page.getByRole("note").filter({ hasText: "550 FIXT remain unsold" }).waitFor();
  await page.locator("svg circle").nth(1).waitFor({ state: "attached" });
  await page.locator("tbody tr").nth(5).waitFor();
  assert.equal(await page.locator("svg circle").count(), 2);
  assert.equal(await page.locator("tbody tr").count(), 6);
  await page.locator("svg polyline").waitFor({ state: "attached" });
  await capture("report");
  await page.setViewportSize({ width: 375, height: 812 });
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert.deepEqual(errors, []);
  console.log("Passed: signed create, cancel and close via fixture RPC, auction split, report chart, six decisions and mobile layout.");
} finally {
  await browser.close();
}
