"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { WalletMenu } from "./wallet-menu.tsx";

/** The planner signs nothing, so its page carries no wallet control. */
const planning = (path: string) => path.replace(/\/+$/, "") === "/plan";

export function Navigation() {
  const path = usePathname();
  return <nav aria-label="Primary">
    <Link href="/" aria-current={path === "/" ? "page" : undefined}>Overview</Link>
    <Link href="/new" aria-current={path === "/new" ? "page" : undefined}>New mandate</Link>
    <Link href="/plan" aria-current={planning(path) ? "page" : undefined}>Planner</Link>
    <Link href="/docs" aria-current={path.replace(/\/+$/, "") === "/docs" ? "page" : undefined}>Docs</Link>
  </nav>;
}

/** The header's wallet control, on every page but the planner. */
export function HeaderWallet() {
  return planning(usePathname()) ? null : <WalletMenu />;
}
