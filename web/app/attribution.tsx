/** CoinGecko's attribution. The planner page and its panel on the overview show CoinGecko data (its onchain, GeckoTerminal endpoints), so both lines sit beside the data there and in the footer. Devnet figures are the seller agent's own pool measurements. `features/attribution.test.ts` fails when either lacks it. */
export const COINGECKO_API_URL = "https://www.coingecko.com/en/api";
export const GECKOTERMINAL_URL = "https://www.geckoterminal.com";

export function Attribution() {
  return (
    <p className="muted attribution">
      <a href={COINGECKO_API_URL}>Data by CoinGecko API</a> · <a href={GECKOTERMINAL_URL}>On-chain data provided by GeckoTerminal</a>
    </p>
  );
}
