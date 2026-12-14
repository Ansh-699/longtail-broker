// Checks the deployed site from outside. Read-only: it asks for no faucet kit
// and the one transaction it offers /rpc is unsigned and must be refused.
//
//   node deploy/cloudflare/verify.mjs https://broker.ansht.in
const origin = (process.argv[2] ?? "").replace(/\/+$/, "");
if (!/^https?:\/\//.test(origin)) {
  console.error("usage: node verify.mjs <origin, e.g. https://broker.ansht.in>");
  process.exit(2);
}

let failed = 0;
async function check(name, run) {
  try {
    const note = await run();
    console.log(`PASS ${name}${note ? ` (${note})` : ""}`);
  } catch (error) {
    failed++;
    console.log(`FAIL ${name}: ${error.message}`);
  }
}
const expect = (ok, message) => { if (!ok) throw Error(message); };
const get = (path, init) => fetch(origin + path, { redirect: "manual", signal: AbortSignal.timeout(30_000), ...init });
const json = async (path) => {
  const answer = await get(path);
  const text = await answer.text();
  expect(answer.status === 200, `${path} answered ${answer.status}: ${text.slice(0, 200)}`);
  return JSON.parse(text);
};
const rpc = (body) => get("/rpc", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
const call = (method, params = []) => ({ jsonrpc: "2.0", id: 1, method, params });
const now = () => Date.now() / 1000;

const PAGES = ["/", "/new", "/plan", "/m", "/m/report"];
const SYSTEM = "11111111111111111111111111111111";
/** An unsigned legacy transaction: one System transfer of 1 lamport, zero blockhash. It calls nothing of Broker's. */
const TRANSFER = Buffer.from([
  1, ...new Uint8Array(64),                 // one signature, all zeros
  1, 0, 1,                                  // header
  2, ...new Uint8Array(32).fill(7), ...new Uint8Array(32), // payer, System program
  ...new Uint8Array(32),                    // blockhash
  1, 1, 2, 0, 0, 12, 2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, // transfer(1)
]).toString("base64");

const html = new Map();
await check(`the ${PAGES.length} pages answer 200 as static HTML with the security headers`, async () => {
  for (const path of PAGES) {
    const page = await get(path);
    expect(page.status === 200, `${path} answered ${page.status}`);
    expect(page.headers.get("content-type")?.startsWith("text/html"), `${path} is ${page.headers.get("content-type")}`);
    expect(page.headers.get("content-security-policy")?.includes("connect-src 'self'"), `${path} has no content security policy`);
    html.set(path, await page.text());
  }
});

await check("no page or asset it loads carries the simulator", async () => {
  const assets = new Set();
  for (const text of html.values()) for (const [url] of text.matchAll(/\/_next\/static\/[A-Za-z0-9_\-./%~()[\]@]+\.(?:js|css)/g)) assets.add(url);
  expect(html.size === PAGES.length && assets.size > 0, "no page or no asset to read");
  const texts = [...html];
  for (const url of assets) {
    const asset = await get(url);
    expect(asset.status === 200, `${url} answered ${asset.status}`);
    texts.push([url, await asset.text()]);
  }
  for (const [where, text] of texts) {
    const found = /rehearsal|Simulate a sale|FIXT/.exec(text);
    expect(!found, `"${found?.[0]}" in ${where}`);
  }
  return `${assets.size} scripts and stylesheets named by the pages; prepare.mjs scans every file before deployment`;
});

let program;
await check("the seller agent ticked in the last 60 seconds, on devnet", async () => {
  const status = await json("/v1/agent/status");
  program = status.program;
  expect(status.role === "seller" && status.cluster === "devnet", `role ${status.role}, cluster ${status.cluster}`);
  const age = now() - status.last_tick_at;
  expect(Number.isFinite(age) && age < 60, `last tick ${status.last_tick_at === null ? "never" : Math.round(age) + " s ago"}`);
  return `tick ${Math.round(age)} s ago, venue ${status.venue}, build ${status.build_sha}`;
});

await check("the house agent ticked in the last 60 seconds", async () => {
  const status = await json("/v1/house/status");
  const age = now() - status.last_tick_at;
  expect(status.role === "house" && Number.isFinite(age) && age < 60, `role ${status.role}, last tick ${status.last_tick_at === null ? "never" : Math.round(age) + " s ago"}`);
  expect(status.program === program, "the house and the seller name different programs");
  return `tick ${Math.round(age)} s ago, faucet ${status.faucet ? (status.faucet.available ? "available" : "unavailable: " + status.faucet.unavailable) : "not configured"}`;
});

await check("markets, activity and the heartbeat are served", async () => {
  const { markets } = await json("/v1/markets");
  expect(Array.isArray(markets) && markets.length > 0, "no market is configured");
  expect(Array.isArray((await json("/v1/activity?limit=5")).decisions), "/v1/activity has no decisions list");
  const beat = await json("/v1/heartbeat");
  expect(Array.isArray(beat.rows), "/v1/heartbeat has no rows list");
  if (!beat.rows.length) return `${markets.length} markets; the cron has written no heartbeat row yet`;
  const age = now() - beat.rows[0].at;
  expect(age < 660, `the newest heartbeat row is ${Math.round(age / 60)} minutes old: the cron is not running`);
  expect(beat.rows[0].seller.alive && beat.rows[0].house.alive, "the newest heartbeat row has an agent down");
  return `${markets.length} markets; ${beat.rows.length} heartbeat rows, newest ${Math.round(age)} s old`;
});

await check("/rpc reads devnet, and serves the Broker program's accounts", async () => {
  const slot = await rpc(call("getSlot"));
  expect(slot.status === 200 && Number.isInteger((await slot.json()).result), `getSlot answered ${slot.status}`);
  expect(program, "the seller's status named no program");
  // The Worker's BROKER_PROGRAM_ID must be the hosted agent's program, or every wallet transaction is refused.
  const accounts = await rpc(call("getProgramAccounts", [program, { encoding: "base64", dataSlice: { offset: 0, length: 0 } }]));
  expect(accounts.status === 200, `getProgramAccounts for ${program} answered ${accounts.status}: the Worker's BROKER_PROGRAM_ID is not the agent's program`);
  return `${(await accounts.json()).result.length} accounts of ${program}`;
});

await check("/rpc refuses an airdrop, a batch, another program's accounts and a transaction that does not call Broker", async () => {
  const refusals = [
    ["requestAirdrop", call("requestAirdrop", [SYSTEM, 1_000_000_000]), 403],
    ["a batch", [call("getSlot"), call("getSlot")], 400],
    ["getProgramAccounts for the System program", call("getProgramAccounts", [SYSTEM, { encoding: "base64", dataSlice: { offset: 0, length: 0 } }]), 403],
    ["sendTransaction of a transfer", call("sendTransaction", [TRANSFER, { encoding: "base64" }]), 403],
    ["simulateTransaction of a transfer", call("simulateTransaction", [TRANSFER, { encoding: "base64", sigVerify: false }]), 403],
  ];
  for (const [name, body, status] of refusals) {
    const answer = await rpc(body);
    const text = await answer.text();
    expect(answer.status === status && text.includes('"error"'), `${name} answered ${answer.status}: ${text.slice(0, 160)}`);
  }
});

await check("the removed routes are gone and nothing calls a model", async () => {
  for (const path of ["/v1/watch", "/v1/parse", "/v1/ai/status", "/v1/house/offer", `/v1/token/${SYSTEM}`]) {
    const answer = await get(path);
    expect(answer.status === 404, `${path} answered ${answer.status}`);
  }
  // The faucet exists and takes only POST. No kit is requested here.
  expect((await get("/v1/faucet")).status === 405, "GET /v1/faucet did not answer 405");
});

await check("the mainnet reference (CoinGecko) answers", async () => {
  const quote = await json("/v1/market");
  expect(quote.symbol === "JUP" && Number(quote.rUsdc) > 0 && now() - quote.asOf < 180, "the JUP quote is empty or stale");
  return `JUP observed ${Math.round(now() - quote.asOf)} s ago`;
});

console.log(failed ? `${failed} check(s) failed.` : "All checks passed.");
process.exit(failed ? 1 : 0);
