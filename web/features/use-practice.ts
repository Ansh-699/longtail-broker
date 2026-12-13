"use client";

import { useEffect, useMemo, useState } from "react";
import { LIVE, REPLAY_LIFETIME, loadPractice, rehearse, validQuote, type Practice } from "./rehearsal.ts";

import { useNow, usePolled } from "./use-broker.ts";

export function useMarket() {
  const now = useNow();
  const market = usePolled(async () => {
    if (!LIVE) return null;
    const response = await fetch("/v1/market", { cache: "no-store", signal: AbortSignal.timeout(10_000) });
    const quote: unknown = response.ok && await response.json();
    if (!validQuote(quote, Math.floor(Date.now() / 1000))) throw Error("No current JUP quote");
    return quote;
  }, 60_000, "JUP");
  const quote = !market.error && validQuote(market.data, now) ? market.data : null;
  return { quote, loading: market.loading, retry: market.refresh };
}

const STORAGE_KEY = LIVE ? "broker.rehearsal.v2" : "broker.rehearsal.v1";
export function savePractice(plan: Practice) {
  try {
    sessionStorage.setItem(STORAGE_KEY, JSON.stringify(plan));
    return true;
  } catch { return false; }
}

export function usePractice() {
  const [plan, setPlan] = useState<Practice | null | undefined>(undefined);
  useEffect(() => {
    try {
      const stored = loadPractice(sessionStorage.getItem(STORAGE_KEY));
      if (!stored) sessionStorage.removeItem(STORAGE_KEY);
      setPlan(stored);
    }
    catch { setPlan(null); }
  }, []);
  useEffect(() => {
    if (!plan?.quote) return;
    const expires = (plan.quote.asOf + REPLAY_LIFETIME) * 1000;
    const discard = () => {
      if (Date.now() < expires) return;
      setPlan(null);
      try {
        // Another page may already have written a more recent run.
        if (!loadPractice(sessionStorage.getItem(STORAGE_KEY))) sessionStorage.removeItem(STORAGE_KEY);
      } catch { /* Storage is disabled. */ }
    };
    const timer = setTimeout(discard, Math.max(0, expires - Date.now()));
    document.addEventListener("visibilitychange", discard);
    return () => { clearTimeout(timer); document.removeEventListener("visibilitychange", discard); };
  }, [plan]);
  return { plan, setPlan, state: useMemo(() => plan ? rehearse(plan) : null, [plan]) };
}
