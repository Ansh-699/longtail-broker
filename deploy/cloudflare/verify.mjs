import { chromium } from "playwright";
import assert from "node:assert/strict";
import { JUP, PRCL, PRCL_POOLS, QUOTE_LIFETIME } from "./coingecko.ts";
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
  const live = await fetch(origin + "/v1/market");
  assert.equal(live.status, 200);
  const quote = await live.json();
  assert.equal(quote.mint, JUP.mint);
  assert.equal(quote.decimals, JUP.decimals);
  assert(quote.pools.length && Number.isFinite(quote.netBuyUsd) && Number(quote.rUsdc) > 0);
  assert(Date.now() / 1000 - quote.asOf < QUOTE_LIFETIME);
  await page.locator(".market-stats").waitFor();
  assert.match(await page.locator(".market-stats").innerText(), /JUP\/USDC.*\$/);
  const watch = page.getByRole("region",{name:"Scheduled market decisions"});
  await watch.waitFor();
  const journal = await (await fetch(origin+"/v1/watch")).json();
  assert.ok(Array.isArray(journal.decisions));
  for (const row of journal.decisions) {
    assert.ok(row.asOf > Date.now()/1000-1801 && row.asOf <= Date.now()/1000+30);
    assert.ok(["PRCL","JUP"].includes(row.symbol));
    assert.equal(BigInt(row.qty), BigInt(row.flow) >= 500000000n ? 50000000n : BigInt(row.flow)/10n);
    if(row.reason === "eligible") {
      assert.ok(row.impact<=50 && BigInt(row.qty)>0n);
      assert.ok(BigInt(row.out)*1000000000n >= BigInt(row.floor)*BigInt(row.qty));
    }
  }
  if (journal.decisions.some(row=>row.symbol==="JUP")) {
    await watch.locator("summary").first().click();
    await watch.getByText(/Buy flow available/).first().waitFor();
    console.log("PASS scheduled decisions, flow cap, impact and minimum proceeds");
  } else if (process.env.REQUIRE_WATCH) throw Error("No scheduled observation yet");
  assert.equal((await fetch(origin+"/v1/watch",{method:"POST"})).status,405);
  const canvas = page.locator(".stack canvas");
  await canvas.scrollIntoViewIfNeeded();
  const frame = () => canvas.evaluate(async el => {
    // Allow queued draws and resize callbacks to complete before comparing.
    for (let i = 0; i < 3; i++) await new Promise(resolve => requestAnimationFrame(resolve));
    return el.toDataURL();
  });
  const different = async (before, why) => assert.ok(before !== await frame(), why);
  const stable = async why => assert.ok(await frame() === await frame(), why);
  await page.emulateMedia({reducedMotion:"no-preference"});
  await different(await frame(), "The stack should move");
  await click("Pause animation");
  await stable("Pause should hold the current frame");
  await canvas.evaluate(el => {
    const initial = el.width;
    window.painted = false;
    const observer = new ResizeObserver(() => {
      if (initial === el.width) return;
      observer.disconnect();
      window.painted = el.getContext("2d").getImageData(el.width/2,el.height/2,1,1).data[3] > 0;
    });
    observer.observe(el);
  });
  await page.setViewportSize({width:390,height:850});
  await page.waitForFunction(() => window.painted, null, {timeout:10000});
  await page.setViewportSize({width:1280,height:720});
  const frozen = await frame();
  await page.getByRole("slider").press("End");
  await page.getByText("5,000 JUP", {exact:true}).first().waitFor();
  await different(frozen, "A paused stack should still update when the order changes");
  await click("Play animation");
  await different(await frame(), "Play should resume the stack");
  await page.emulateMedia({reducedMotion:"reduce"});
  await stable("The reduced motion preference should hold the stack still");
  assert.ok(!await page.getByRole("button",{name:"Pause animation"}).isVisible());
  await page.emulateMedia({reducedMotion:"no-preference"});
  await page.reload({waitUntil:"networkidle"});
  console.log("PASS animation, pause and resume, order updates, reduced motion");
  await link("Simulate a sale");
  await page.waitForLoadState("networkidle");
  await page.locator(".market-stats").waitFor();
  assert.equal(await page.locator("#mint").inputValue(), JUP.mint);
  const audit = page.getByRole("region",{name:"Agent preflight"});
  await audit.waitFor();
  await page.locator("#maxSlice").fill("0");
  await audit.getByText("Auction only").waitFor();
  await page.locator("#maxSlice").fill("1");
  await page.locator("#minGapSeconds").fill("3600");
  await audit.getByText(/cannot finish before expiry/).waitFor();
  await page.locator("#maxSlice").fill("");
  await page.locator("#minGapSeconds").fill("");
  await click("Start simulation");
  await page.locator("#market").waitFor();
  assert.equal(await page.locator("#market").inputValue(), "observed");
  const snapshotTime = await page.locator(".market-stats time").getAttribute("datetime");
  await click("Clear auction");
  await page.locator("#market").selectOption("drop");
  await click("Check next slice");
  await page.getByRole("status").filter({hasText:"below your floor"}).waitFor();
  await page.locator("#market").selectOption("normal");
  await click("Run until sold or paused");
  await click("Close and pay out");
  await link("Report");
  const report = page.getByRole("button",{name:/Download \d+ logged fills \(CSV\)/});
  await report.waitFor();
  await page.reload({waitUntil:"networkidle"});
  await report.waitFor();
  assert.equal(await page.locator(".market-stats time").getAttribute("datetime"), snapshotTime);
  const count = Number((await report.innerText()).match(/\d+/)[0]);
  assert(count > 1);
  await click("Previous fill");
  await page.getByText(`Fill ${count-1} of ${count}`).waitFor();
  await click("Next fill");
  await page.getByText(`Fill ${count} of ${count}`).waitFor();
  const [download] = await Promise.all([page.waitForEvent("download"), report.click()]);
  const raw = await (await download.createReadStream()).toArray();
  assert.equal(Buffer.concat(raw).toString().trim().split("\n").length, count + 1);
  await page.getByLabel("Filter decisions").selectOption("wait");
  assert.equal(await page.locator("tbody tr").count(), 1);
  console.log("PASS sale, floor wait, slice, payout, persistence, report CSV");
  await page.setViewportSize({width:390,height:850});
  for (const path of ["/", "/new", "/m/practice", "/m/practice/report"]) {
    const res = await page.goto(origin+path);
    assert.equal(res.status(), 200);
    await page.waitForLoadState("networkidle");
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    const txt = await page.locator("body").innerText();
    assert.match(txt, /JUP\/USDC/);
    assert.doesNotMatch(txt, /FIXT|View sample mandate/);
    if (path.endsWith("/report")) {
      const chart = page.locator(".chart");
      assert(await chart.evaluate(el => el.scrollWidth <= el.clientWidth), "Chart should fit the mobile viewport");
    }
    const rsc = await fetch(origin+path, {headers: {rsc:"1"}});
    assert.equal(rsc.status, 200);
    assert.match(rsc.headers.get("content-type"), /^text\/x-component/);
  }
  for (const path of ["/worker.mjs", "/.env", "/pages/home.html", "/v1/unknown"]) {
    assert.equal((await fetch(origin+path)).status, 404);
  }
  for (const path of ["/rpc", "/v1/market"]) {
    assert.equal((await fetch(origin + path, {method: "POST", body: "{}"})).status, 405);
  }
  const second = await fetch(origin + "/v1/market?symbol=PRCL");
  assert.equal(second.status, 200);
  const parcl = await second.json();
  assert.equal(parcl.mint, PRCL.mint);
  assert.equal(parcl.decimals, PRCL.decimals);
  assert.deepEqual(parcl.pools.map(p => p.address), PRCL_POOLS);
  assert(Number.isFinite(parcl.netBuyUsd) && Number(parcl.rUsdc) > 0);
  for (const symbol of ["FIXT", "__proto__", "JUP&symbol=PRCL"]) {
    assert.equal((await fetch(origin + "/v1/market?symbol=" + symbol)).status, 400);
  }
  await page.goto(origin, {waitUntil:"networkidle"});
  const choose = symbol => page.getByLabel("Sale token").selectOption(symbol);
  const confirm = symbol => page.locator(".market-stats").filter({hasText: symbol + "/USDC"}).waitFor();
  await choose("PRCL");
  await confirm("PRCL");
  assert.match(await page.locator(".quantity strong").innerText(), /PRCL/);
  assert.match(await page.locator(".ledger-entry").innerText(), /JUP sold/);
  await link("Simulate a sale");
  await page.locator("#mint").waitFor();
  await confirm("PRCL");
  assert.equal(await page.locator("#mint").inputValue(), PRCL.mint);
  await page.locator("#minPrice").fill("9999");
  await choose("JUP");
  await confirm("JUP");
  assert.notEqual(await page.locator("#minPrice").inputValue(), "9999");
  assert.equal(await page.locator("#mint").inputValue(), JUP.mint);
  await choose("PRCL");
  await confirm("PRCL");
  await page.reload({waitUntil:"networkidle"});
  await confirm("PRCL");
  assert.equal(await page.locator("#mint").inputValue(), PRCL.mint);
  await click("Start simulation");
  await page.locator("#market").waitFor();
  await confirm("PRCL");
  await click("Clear auction");
  await page.locator("#market").selectOption("normal");
  await click("Run until sold or paused");
  await click("Close and pay out");
  await link("Report");
  await page.getByRole("heading", {name: "PRCL report"}).waitFor();
  await confirm("PRCL");
  await page.reload({waitUntil:"networkidle"});
  await confirm("PRCL");
  assert.equal(await page.locator("h1").innerText(), "PRCL report");
  assert.doesNotMatch(await page.locator("body").innerText(), /JUP|FIXT/);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  console.log("PASS PRCL pool identity, switching, reset floor, saved token, payout and mobile report");
  // A valid observation for one mint cannot stand in for another.
  await page.route("**/v1/market?symbol=PRCL", route => route.fulfill({ json: quote }));
  await page.goto(origin + "/new?symbol=PRCL", {waitUntil:"networkidle"});
  await page.getByRole("button", {name: "Retry"}).waitFor();
  assert(await page.getByRole("button", {name: "Start simulation"}).isDisabled());
  assert.equal(await page.locator(".depth").count(), 0);
  await page.unroute("**/v1/market?symbol=PRCL");
  // A stale reply must not leave a tradable-looking quote or fallback sample.
  await page.route("**/v1/market", route => route.fulfill({ json: { ...quote, asOf: quote.asOf - 600 } }));
  await page.goto(origin + "/new", {waitUntil:"networkidle"});
  await page.getByRole("button", {name: "Retry"}).waitFor();
  assert(await page.getByRole("button", {name: "Start simulation"}).isDisabled());
  assert.equal(await page.locator(".depth").count(), 0);
  await page.unroute("**/v1/market");
  await click("Retry");
  await page.locator(".market-stats").waitFor();
  assert.deepEqual(errors, []);
  console.log("PASS mobile, page + RSC, same-origin JUP data, rejected writes, stale quote and recovery");
} finally {
  if (errors.length) console.error(errors.slice(0, 10));
  await browser.close();
}
