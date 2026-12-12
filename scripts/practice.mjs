// Run against a rehearsal build or the extracted offline package with Chrome.
import assert from "node:assert/strict";
import { chromium } from "playwright";
import { readFile } from "node:fs/promises";

const baseURL = process.env.SITE || "http://127.0.0.1:17887";
const browser = await chromium.launch({ channel: process.env.CHROME_CHANNEL || "chrome" });
try {
  for (const width of [1440, 375]) {
    const page = await browser.newPage({ baseURL, viewport: { width, height: 900 } });
    page.setDefaultTimeout(8000);
    const errors = [];
    page.on("pageerror", e => errors.push(e.message));
    page.on("response", r => { if (r.status() >= 400) errors.push(r.status() + " " + r.url()); });
    await page.route("**/*", route => {
      const req = route.request();
      if (["127.0.0.1", "localhost"].includes(new URL(req.url()).hostname) &&
          (req.method() !== "POST" || /^get/.test(req.postDataJSON().method))) return route.continue();
      errors.push(req.url());
      return route.abort();
    });
    const check = async name => {
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), name + " overflows");
      if (process.env.BROKER_SCREENSHOTS === "1" && (width === 1440 || name === "simulation")) {
        await page.screenshot({ path: "docs/screenshots/" + name + (width === 375 ? "-mobile" : "") + ".png",
          fullPage: true, animations: "disabled" });
      }
    };
    const checkComparison = async () => {
      await page.getByText("450 FIXT sold", { exact: true }).waitFor();
      await page.getByText("1,000 FIXT at once", { exact: true }).waitFor();
      await page.getByRole("note").filter({ hasText: "550 FIXT remain unsold" }).waitFor();
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), "comparison overflows");
    };
    const click = name => page.getByRole("button", { name, exact: true }).click();
    const link = name => page.getByRole("link", { name }).click();
    const status = name => page.locator(".chip").filter({ hasText: name }).waitFor();
    await page.goto("/");
    await page.getByText("Local demo", { exact: true }).waitFor();
    await page.getByRole("slider").press("ArrowRight");
    await page.getByText("1,050 FIXT", { exact: true }).waitFor();
    await page.getByRole("slider").blur();
    await check("home");
    await link("Simulate a sale");
    await page.locator("#quantity").waitFor();
    await page.waitForFunction(() => document.querySelector("#quantity")?.value === "1050");
    await page.locator("summary").click();
    await click("Restore example");
    await click("Apply draft");
    await page.getByText(/Draft applied/).waitFor();
    assert.equal(await page.locator("#maxSlice").inputValue(), "50");
    await page.locator("#maxSlice").fill("1001");
    assert(await page.getByRole("button", { name: "Start simulation" }).isDisabled());
    await page.locator("#maxSlice").fill("50");
    await check("draft");
    await click("Start simulation");
    await status("Auction");
    await click("Clear auction");
    await status("Slicing");
    await page.locator("#market").selectOption("drop");
    await click("Check next slice");
    await page.getByRole("status").filter({ hasText: "below your floor" }).waitFor();
    await page.locator("#market").selectOption("normal");
    await click("Check next slice");
    await page.getByText(/Auction 40% · Slices 5%/).waitFor();
    await page.reload();
    await page.getByText(/Auction 40% · Slices 5%/).waitFor();
    await check("simulation");
    await link("Report");
    await checkComparison();
    const download = page.waitForEvent("download");
    await click("Download 2 logged fills (CSV)");
    const csv = await readFile(await (await download).path(), "utf8");
    assert.match(csv, /,auction,400,/);
    assert.match(csv, /,slice,50,/);
    assert.equal(csv.trim().split("\n").length, 3);
    await page.getByLabel("Filter decisions").selectOption("wait");
    assert.equal(await page.locator("tbody tr").count(), 1);
    await link("Back to the mandate");
    await click("Run until sold or paused");
    await status("Sold");
    await link("Report");
    await page.getByText("1,000 FIXT sold", { exact: true }).waitFor();
    assert.equal(await page.locator(".comparison-note").count(), 0);
    await link("Back to the mandate");
    await click("Close and pay out");
    await status("Closed");
    await link("Mandates");
    await link("Resume simulation");
    await status("Closed");
    await link("New simulation");
    await click("Start simulation");
    await status("Auction");
    await click("Cancel sale");
    await click("Close and pay out");
    await status("Closed");
    await page.getByText(/1,000 FIXT and \$0 in USDC returned/).waitFor();
    await link("Mandates");
    await page.getByRole("slider").waitFor();
    if (await page.getByText("View sample mandate").count()) {
      await link("View sample mandate");
      await page.getByText(/Auction 40% · Slices 5%/).waitFor();
      await link("Report");
      await checkComparison();
      await page.getByText("+21.69%").waitFor();
      await page.locator("tbody tr").nth(5).waitFor();
      assert.equal(await page.locator("tbody tr").count(), 6);
      await check("sample");
      if (width === 1440 && process.env.BROKER_REPORT_SCREENSHOT === "1") {
        await page.locator("svg polyline").waitFor({ state: "attached" });
        await page.evaluate(() => document.fonts.ready);
        await page.screenshot({ path: "docs/screenshots/report.png", fullPage: true, animations: "disabled" });
      }
    }
    assert.deepEqual(errors, []);
    await page.close();
    console.log("PASS rehearsal, reload, sale limits, CSV, report filters and payout at " + width + "px");
  }
} finally {
  await browser.close();
}
