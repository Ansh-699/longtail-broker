import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

import { ATTRIBUTION } from "../../worker/src/coingecko.ts";

// The hackathon's rule, checked on the source: wherever CoinGecko data is
// shown, "Data by CoinGecko API" links to CoinGecko's API page and, since
// all of Broker's market data comes from the onchain endpoints, "On-chain
// data provided by GeckoTerminal" links to GeckoTerminal. The built pages
// are checked the same way by the smoke test (README, Verification).
const APP = new URL("../app/", import.meta.url).pathname;
const read = (path: string) => readFileSync(join(APP, path), "utf8");
/** Every `page.tsx` under `app/`, relative to it. */
function pages(dir = ""): string[] {
  return readdirSync(join(APP, dir), { withFileTypes: true }).flatMap((entry) =>
    entry.isDirectory() ? pages(join(dir, entry.name)) : entry.name === "page.tsx" ? [join(dir, entry.name)] : [],
  );
}
/** The hooks that bring CoinGecko data, or figures derived from it, onto a page. */
const COINGECKO_DATA = /\b(useToken|useDepth|useChart|useReport|useDecisions)\(/;

describe("CoinGecko attribution", () => {
  it("says both lines, each linked to its source", () => {
    const component = read("attribution.tsx");
    expect(component).toContain('"https://www.coingecko.com/en/api"');
    expect(component).toContain('"https://www.geckoterminal.com"');
    expect(component).toContain("<a href={COINGECKO_API_URL}>Data by CoinGecko API</a>");
    expect(component).toContain("<a href={GECKOTERMINAL_URL}>On-chain data provided by GeckoTerminal</a>");
  });

  it("is in the footer of every page", () => {
    expect(read("layout.tsx")).toMatch(/<footer[^>]*>\s*<Attribution \/>\s*<\/footer>/);
  });

  it("is beside the data on every page that shows CoinGecko data", () => {
    const shown = pages().filter((page) => COINGECKO_DATA.test(read(page)));
    expect(shown.length).toBeGreaterThanOrEqual(3);
    for (const page of shown) expect(read(page), page).toContain("<Attribution />");
  });

  it("travels with every display answer of the Worker", () => {
    expect(ATTRIBUTION).toContain("Data by CoinGecko API (https://www.coingecko.com/en/api)");
    expect(ATTRIBUTION).toContain("On-chain data provided by GeckoTerminal (https://www.geckoterminal.com)");
  });
});
