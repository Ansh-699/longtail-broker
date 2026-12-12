import { chromium } from "playwright";
import assert from "node:assert/strict";
import { fixture } from "./sample.mjs";
// Speed Brain can decline speculative requests for pages marked no-store.
const refusedPrefetch = r => r.status() === 503 && r.headers()["cf-speculation-refused"] !== undefined
    && r.request().headers()["sec-purpose"] === "prefetch";
const origin = process.argv[2] || "http://127.0.0.1:8924";
const browser = await chromium.launch({channel: "chrome"});
const errors = [];
try {
  const page = await browser.newPage({serviceWorkers: "block"});
  page.setDefaultTimeout(60000);
  page.on("pageerror", e => errors.push(e.message));
  page.on("response", r => { if (r.status() >= 400 && !refusedPrefetch(r)) errors.push(r.status() + " " + r.url()); });
  page.on("console", msg => { if (msg.type() === "error") errors.push(msg.text()); });
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin === origin || ["blob:", "data:"].includes(url.protocol)) return route.continue();
    errors.push(url.origin);
    return route.abort();
  });
  const click = name => page.getByRole("button", {name, exact:true}).click();
  const link = name => page.getByRole("link", {name, exact:true}).click();
  await page.goto(origin, {waitUntil:"networkidle"});
  await link("Simulate a sale");
  await page.waitForLoadState("networkidle");
  await click("Start simulation");
  await click("Clear auction");
  await page.locator("#market").selectOption("drop");
  await click("Check next slice");
  await page.getByRole("status").filter({hasText:"below your floor"}).waitFor();
  await page.locator("#market").selectOption("normal");
  await click("Run until sold or paused");
  await click("Close and pay out");
  await link("Report");
  const report = page.getByRole("button",{name:"Download 13 logged fills (CSV)"});
  await report.waitFor();
  await page.reload({waitUntil:"networkidle"});
  await report.waitFor();
  const [download] = await Promise.all([page.waitForEvent("download"), report.click()]);
  const raw = await (await download.createReadStream()).toArray();
  assert.equal(Buffer.concat(raw).toString().trim().split("\n").length, 14);
  await page.getByLabel("Filter decisions").selectOption("wait");
  assert.equal(await page.locator("tbody tr").count(), 1);
  console.log("PASS sale, floor wait, slice, payout, persistence, report CSV");
  await page.setViewportSize({width:390,height:850});
  for (const path of ["/", "/new", "/m/practice", "/m/practice/report", "/m/"+fixture.pdas.mandate, "/m/"+fixture.pdas.mandate+"/report"]) {
    const res = await page.goto(origin+path);
    assert.equal(res.status(), 200);
    await page.waitForLoadState("networkidle");
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    const txt = await page.locator("body").innerText();
    console.log(path, txt.slice(0, 260).replaceAll("\n"," "));
    if (path.includes(fixture.pdas.mandate)) assert.match(txt, /525/);
    const rsc = await fetch(origin+path, {headers: {rsc:"1"}});
    assert.equal(rsc.status, 200);
    assert.match(rsc.headers.get("content-type"), /^text\/x-component/);
  }
  for (const path of ["/worker.mjs", "/.env", "/pages/home.html", "/v1/unknown"]) {
    assert.equal((await fetch(origin+path)).status, 404);
  }
  const rpc = body => fetch(origin+"/rpc", {method:"POST",body});
  const denied = await rpc(JSON.stringify({jsonrpc:"2.0", method:"sendTransaction", id:1, params:[]}));
  assert.equal((await denied.json()).error.code, -32601);
  assert.equal((await rpc("!")).status, 400);
  assert.equal((await rpc("a".repeat(8193))).status, 413);
  assert.deepEqual(errors, []);
  console.log("PASS mobile, page + RSC, no external requests, invalid RPC and write refusals");
} finally {
  if (errors.length) console.error(errors.slice(0, 10));
  await browser.close();
}
