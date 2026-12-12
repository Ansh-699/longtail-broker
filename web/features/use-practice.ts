"use client";

import { useEffect, useMemo, useState } from "react";
import { loadPractice, rehearse, type Practice } from "./rehearsal.ts";

const STORAGE_KEY = "broker.rehearsal.v1";
export function savePractice(plan: Practice) {
  try {
    sessionStorage.setItem(STORAGE_KEY, JSON.stringify(plan));
    return true;
  } catch { return false; }
}

export function usePractice() {
  const [plan, setPlan] = useState<Practice | null | undefined>(undefined);
  useEffect(() => {
    try { setPlan(loadPractice(sessionStorage.getItem(STORAGE_KEY))); }
    catch { setPlan(null); }
  }, []);
  return { plan, setPlan, state: useMemo(() => plan ? rehearse(plan) : null, [plan]) };
}
