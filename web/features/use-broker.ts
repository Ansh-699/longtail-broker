"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import type { Address, Instruction } from "@solana/kit";
import type { SigningWallet } from "rollup-kit-web";
import { fetchChart, fetchDecisions, fetchDepth, fetchMandate, fetchMandates, fetchReport, fetchToken, send } from "./chain.ts";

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
export const useDecisions = (mandate: string) => usePolled(() => fetchDecisions(mandate), 5_000, mandate);
export const useReport = (mandate: string) => usePolled(() => fetchReport(mandate), 15_000, mandate);
/** `null` while no token is chosen. Asked every 30 seconds, which is how long the Worker keeps an answer. */
export const useToken = (mint: string | null) => usePolled(async () => (mint ? fetchToken(mint) : null), 30_000, mint ?? "");
export const useChart = (mint: string | null) => usePolled(async () => (mint ? fetchChart(mint) : null), 60_000, mint ?? "");
export const useDepth = (mint: string | null, decimals: number | null) => usePolled(async () => (mint && decimals !== null ? fetchDepth(mint, decimals) : null), 30_000, `${mint ?? ""}:${decimals ?? ""}`);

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
        setState({ busy: false, error: "Log in first: the wallet is not ready to sign.", signature: null });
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
