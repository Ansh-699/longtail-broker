"use client";

import { useSession } from "./providers.tsx";

export function SessionButton() {
  const { ready, authenticated, owner, login, logout } = useSession();
  if (!ready) return <span className="muted">…</span>;
  if (!authenticated) return <button onClick={login}>Log in</button>;
  return (
    <span className="row">
      <span className="mono" title={owner ?? ""}>{owner ? `${owner.slice(0, 4)}…${owner.slice(-4)}` : "creating wallet…"}</span>
      <button onClick={logout}>Log out</button>
    </span>
  );
}
