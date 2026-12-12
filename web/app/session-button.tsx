"use client";

import { PRACTICE } from "../features/rehearsal.ts";
import { useSession } from "./providers.tsx";

export function SessionButton() {
  const { ready, authenticated, owner, login, loginLabel, logout } = useSession();
  if (PRACTICE) return <span className="offline">Local demo</span>;
  if (!ready) return <span className="muted">…</span>;
  if (!authenticated) return loginLabel ? <button onClick={login}>{loginLabel}</button> : <span className="muted">Read only</span>;
  return (
    <span className="row">
      <span className="mono" title={owner ?? ""}>{owner ? `${owner.slice(0, 4)}…${owner.slice(-4)}` : "creating wallet…"}</span>
      <button onClick={logout}>Log out</button>
    </span>
  );
}
