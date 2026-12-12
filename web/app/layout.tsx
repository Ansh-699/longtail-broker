import type { Metadata } from "next";
import Link from "next/link";
import localFont from "next/font/local";
import "./globals.css";
import { Attribution } from "./attribution.tsx";
import { Providers } from "./providers.tsx";
import { SessionButton } from "./session-button.tsx";

const heading = localFont({ src: "./type/Montserrat-SemiBold.otf", weight: "600", variable: "--display" });

export const metadata: Metadata = {
  title: "Broker",
  description: "Sell a thinly traded token without dumping it: a sealed-bid block sale, then slices, inside limits you set.",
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
            <nav>
              <Link href="/">Mandates</Link>
              <Link href="/new">New mandate</Link>
            </nav>
            <SessionButton />
          </header>
          <main>{children}</main>
          <footer className="site">
            <Attribution />
          </footer>
        </Providers>
      </body>
    </html>
  );
}
