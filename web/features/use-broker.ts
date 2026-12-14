"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import type { Address, Instruction } from "@solana/kit";
import type { SigningWallet } from "rollup-kit-web";
import type { MarketSymbol } from "../../worker/src/coingecko.ts";
import { PLAN_REFRESH_SECONDS } from "./plan.ts";
import { fetchActivity, fetchAgentStatus, fetchDecisions, fetchHeartbeat, fetchHoldings, fetchHouseStatus, fetchMandate, fetchMandates, fetchMarkets, fetchOpenAuctions, fetchReference, fetchReport, fetchTrail, send } from "./chain.ts";

/** Calls `read` now and every `intervalMs`; a change of `key` drops the old value. */
export function usePolled<T>(read: () => Promise<T>, intervalMs: number, key: string) {
  const [state, setState] = useState<{ key: string; value: T | null; error: string | null }>({ key, value: null, error: null });
  const [restart, setRestart] = useState(0);
  const readRef = useRef(read);
  useEffect(() => {
    readRef.current = read;
  });
  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const loop = async () => {
      try {
        const value = await readRef.current();
        if (!cancelled) setState({ key, value, error: null });
      } catch (e) {
        const error = e instanceof Error ? e.message : String(e);
        // A failed refresh keeps what is already on screen.
        if (!cancelled) setState((previous) => ({ key, value: previous.key === key ? previous.value : null, error }));
      }
      if (!cancelled) timer = setTimeout(loop, intervalMs);
    };
    void loop();
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [key, intervalMs, restart]);
  const refresh = useCallback(() => setRestart((n) => n + 1), []);
  return { data: state.key === key ? state.value : null, error: state.key === key ? state.error : null, loading: state.key !== key || (state.value === null && state.error === null), refresh };
}

/** Unix seconds, ticking once a second (for countdowns). */
export function useNow(): number {
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000));
  useEffect(() => {
    const timer = setInterval(() => setNow(Math.floor(Date.now() / 1000)), 1000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

export const useMandates = (owner: Address | null) => usePolled(async () => (owner ? fetchMandates(owner) : []), 10_000, owner ?? "");
export const useMandate = (key: Address) => usePolled(() => fetchMandate(key), 5_000, key);
export const useAuctions = () => usePolled(fetchOpenAuctions, 15_000, "auctions");
/** `null` while no wallet or token is chosen. */
export const useHoldings = (owner: Address | null, mint: Address | null) => usePolled(async () => (owner && mint ? fetchHoldings(owner, mint) : null), 10_000, `${owner ?? ""}:${mint ?? ""}`);
// The Worker keeps these answers for 10 to 30 seconds, so asking sooner brings nothing new.
export const useDecisions = (mandate: string) => usePolled(() => fetchDecisions(mandate), 10_000, mandate);
export const useReport = (mandate: string) => usePolled(() => fetchReport(mandate), 15_000, mandate);
/** The agent reads a long trail a few transactions per answer: ask again soon while some are `pending`. */
export function useTrail(mandate: string) {
  const [pending, setPending] = useState(false);
  const trail = usePolled(() => fetchTrail(mandate), pending ? 5_000 : 30_000, mandate);
  const more = (trail.data?.pending ?? 0) > 0;
  useEffect(() => setPending(more), [more]);
  return trail;
}
export const useMarkets = () => usePolled(fetchMarkets, 15_000, "markets");
export const useAgentStatus = () => usePolled(fetchAgentStatus, 15_000, "agent");
export const useHouseStatus = () => usePolled(fetchHouseStatus, 30_000, "house");
export const useHeartbeat = () => usePolled(fetchHeartbeat, 60_000, "heartbeat");
export const useActivity = () => usePolled(() => fetchActivity(50), 20_000, "activity");
/** The mainnet reading behind the planner. The Worker reuses one CoinGecko answer for up to 90 seconds, so asking sooner brings nothing new. */
export const useReference = (symbol: MarketSymbol) => usePolled(() => fetchReference(symbol), PLAN_REFRESH_SECONDS * 1000, symbol);

export interface ActionState {
  busy: boolean;
  error: string | null;
  signature: string | null;
}

/** Runs one transaction at a time and keeps what happened to the last one. */
export function useAction(wallet: SigningWallet, afterwards?: () => void) {
  const [state, setState] = useState<ActionState>({ busy: false, error: null, signature: null });
  const sending = useRef(false);
  const run = useCallback(
    async (build: () => Promise<Instruction[]> | Instruction[]): Promise<string | null> => {
      if (sending.current) return null;
      if (!wallet.address) {
        setState({ busy: false, error: "Connect a wallet first: nothing here can sign.", signature: null });
        return null;
      }
      sending.current = true;
      setState({ busy: true, error: null, signature: null });
      try {
        const { signature } = await send(wallet, await build());
        setState({ busy: false, error: null, signature });
        return signature;
      } catch (e) {
        setState({ busy: false, error: e instanceof Error ? e.message : String(e), signature: (e as { signature?: string }).signature ?? null });
        return null;
      } finally {
        sending.current = false;
        afterwards?.();
      }
    },
    [wallet, afterwards],
  );
  return { ...state, run };
}
