/** CoinGecko's attribution. Every market figure Broker shows comes from CoinGecko's onchain (GeckoTerminal) endpoints, so both lines go wherever one does. `features/attribution.test.ts` fails when a page that shows them lacks it. */
export const COINGECKO_API_URL = "https://www.coingecko.com/en/api";
export const GECKOTERMINAL_URL = "https://www.geckoterminal.com";

export function Attribution() {
  return (
    <p className="muted attribution">
      <a href={COINGECKO_API_URL}>Data by CoinGecko API</a> · <a href={GECKOTERMINAL_URL}>On-chain data provided by GeckoTerminal</a>
    </p>
  );
}
