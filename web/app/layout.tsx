import type { Metadata } from "next";
import Link from "next/link";
import "./globals.css";
import { Attribution } from "./attribution.tsx";
import { Providers } from "./providers.tsx";
import { SessionButton } from "./session-button.tsx";

export const metadata: Metadata = {
  title: "Broker",
  description: "Sell a thinly traded token without dumping it: a sealed-bid block sale, then slices, inside limits you set.",
};

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en">
      <body>
        <Providers>
          <header className="site">
            <strong>Broker</strong>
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
