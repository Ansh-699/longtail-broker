import type { Metadata } from "next";
import Link from "next/link";
import localFont from "next/font/local";
import "./globals.css";
import { Attribution } from "./attribution.tsx";
import { Navigation } from "./navigation.tsx";
import { Configured, Providers } from "./providers.tsx";
import { WalletMenu } from "./wallet-menu.tsx";

const heading = localFont({ src: "./type/Montserrat-SemiBold.otf", weight: "600", variable: "--display" });

export const metadata: Metadata = {
  title: "Broker · Block sales on Solana",
  description: "Sell a thinly traded token without dumping it: a sealed-bid block sale, then slices, inside limits you set. On Solana devnet, with test tokens.",
};

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en">
      <body className={heading.variable}>
        <Providers>
          <header className="site">
            <Link className="brand" href="/">
              <svg width="32" height="32" viewBox="0 0 32 32" aria-hidden="true">
                <path fill="currentColor" d="M3 2h25l-5 8H3zM3 13h27l-5 8H3zM3 24h20l-5 6H3z" />
              </svg>
              Broker
            </Link>
            <Navigation />
            <WalletMenu />
          </header>
          <main><Configured>{children}</Configured></main>
          <p className="network">Solana devnet. Test tokens only: devUSDC is Orca’s devnet test dollar, not Circle USDC. Sales run on Orca Whirlpools (devnet).</p>
          <footer className="site">
            <Attribution />
          </footer>
        </Providers>
      </body>
    </html>
  );
}
