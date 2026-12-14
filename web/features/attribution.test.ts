import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

import { ATTRIBUTION } from "../../worker/src/coingecko.ts";

// The hackathon's rule, checked on the source: wherever CoinGecko data is
// shown, "Data by CoinGecko API" links to CoinGecko's API page and, since it
// comes from the onchain endpoints, "On-chain data provided by GeckoTerminal"
// links to GeckoTerminal. The planner page and its panel on the overview show
// CoinGecko data: every devnet figure is the seller agent's own measurement
// of a pool.
const APP = new URL("../app/", import.meta.url).pathname;
const read = (path: string) => readFileSync(join(APP, path), "utf8");
/** Every `.tsx` under `app/`, relative to it. */
function sources(dir = ""): string[] {
  return readdirSync(join(APP, dir), { withFileTypes: true }).flatMap((entry) =>
    entry.isDirectory() ? sources(join(dir, entry.name)) : entry.name.endsWith(".tsx") ? [join(dir, entry.name)] : [],
  );
}
/** What brings CoinGecko data onto a page. */
const COINGECKO_DATA = /\b(useReference|fetchReference)\(/;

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

  it("is beside the data in every component that shows CoinGecko data, and that data is marked as not used", () => {
    const shown = sources().filter((file) => COINGECKO_DATA.test(read(file))).sort();
    expect(shown).toEqual(["market.tsx", "plan/page.tsx"]);
    for (const file of shown) expect(read(file), file).toContain("<Attribution />");
    expect(read("market.tsx")).toContain("Mainnet data from CoinGecko. Not used for execution.");
    // The planner shows it twice: beside the reading, and under the plan worked out from it.
    expect(read("plan/page.tsx").match(/<Attribution \/>/g)).toHaveLength(2);
    // The panel is on the overview and nowhere it could be taken for a devnet price.
    expect(sources().filter((file) => read(file).includes("<Reference />"))).toEqual(["page.tsx"]);
  });

  it("leaves the planner unable to sign: its fixed first line, no wallet control, nothing that builds or sends a transaction", () => {
    const page = read("plan/page.tsx");
    expect(page).toContain('<p className="risk" role="note">{PLAN_ONLY}</p>');
    expect(page).not.toMatch(/WalletMenu|useSession|useAction|providers\.tsx|chain\.ts|Instructions|<button[^>]*primary/);
    // The header's wallet control is left out on that page, and only there.
    expect(read("layout.tsx")).toContain("<HeaderWallet />");
    expect(read("layout.tsx")).not.toContain("<WalletMenu");
    expect(read("navigation.tsx")).toContain('return planning(usePathname()) ? null : <WalletMenu />;');
  });

  it("travels with every display answer of the Worker", () => {
    expect(ATTRIBUTION).toContain("Data by CoinGecko API (https://www.coingecko.com/en/api)");
    expect(ATTRIBUTION).toContain("On-chain data provided by GeckoTerminal (https://www.geckoterminal.com)");
  });
});
