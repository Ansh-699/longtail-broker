"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";

export function Navigation() {
  const path = usePathname();
  return <nav aria-label="Primary">
    <Link href="/" aria-current={path === "/" ? "page" : undefined}>Mandates</Link>
    <Link href="/new" aria-current={path === "/new" ? "page" : undefined}>New mandate</Link>
  </nav>;
}
