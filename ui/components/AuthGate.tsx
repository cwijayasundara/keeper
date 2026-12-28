"use client";

import { useEffect, useState, type ReactNode } from "react";
import { API_BASE, authHeaders, clearToken, getToken, setToken } from "@/lib/api";
import { btnPrimary, btnSecondary, inputCls } from "./ui";

type Phase = "checking" | "open" | "needs-token" | "invalid";

/** Shows a token sign-in card only when the API reports auth_required (token auth enabled). */
export function AuthGate({ children }: { children: ReactNode }) {
  const [phase, setPhase] = useState<Phase>("checking");
  const [draft, setDraft] = useState("");

  useEffect(() => {
    let cancelled = false;
    async function check() {
      const ctrl = new AbortController();
      const timer = setTimeout(() => ctrl.abort(), 5000);
      try {
        const health = await fetch(`${API_BASE}/api/health`, {
          signal: ctrl.signal,
          cache: "no-store",
        }).then((r) => r.json());
        if (cancelled) return;
        if (!health.auth_required) {
          clearToken();
          setPhase("open");
          return;
        }
        if (!getToken()) {
          setPhase("needs-token");
          return;
        }
        const probe = await fetch(`${API_BASE}/api/control`, {
          headers: authHeaders(),
          signal: ctrl.signal,
          cache: "no-store",
        });
        if (cancelled) return;
        if (probe.ok) {
          setPhase("open");
        } else if (probe.status === 401 || probe.status === 403) {
          setPhase("invalid");
        } else {
          setPhase("open");
        }
      } catch {
        // API not reachable yet: let the page render; resources will show the retrying notice.
        if (!cancelled) setPhase("open");
      } finally {
        clearTimeout(timer);
      }
    }
    void check();
    return () => {
      cancelled = true;
    };
  }, []);

  if (phase === "open") return <>{children}</>;
  if (phase === "checking") {
    return (
      <div className="flex min-h-screen items-center justify-center bg-canvas text-sm text-muted">
        <span className="mr-2 pulse-dot text-accent" /> Connecting to Keeper…
      </div>
    );
  }
  const invalid = phase === "invalid";
  return (
    <div className="flex min-h-screen items-center justify-center bg-canvas px-4">
      <form
        className="w-full max-w-md rounded-3xl border border-line bg-surface p-7 shadow-pop"
        onSubmit={(e) => {
          e.preventDefault();
          if (!draft.trim()) return;
          setToken(draft);
          window.location.reload();
        }}
      >
        <div className="mb-4 flex items-center gap-3">
          <span className="flex h-10 w-10 items-center justify-center rounded-xl bg-accent text-[15px] font-black text-white">
            K
          </span>
          <div>
            <h1 className="text-[19px] font-bold tracking-tight text-ink">Sign in to Keeper</h1>
            <p className="text-[11px] uppercase tracking-[0.14em] text-muted">Daily Brief</p>
          </div>
        </div>
        <p className="mb-4 text-xs leading-relaxed text-muted">
          This instance requires an API token. Paste a token configured in{" "}
          <code className="rounded-md bg-canvas px-1.5 py-0.5 font-mono text-[11px] text-ink">
            KEEPER_AUTH_TOKENS
          </code>{" "}
          (format <code className="font-mono text-[11px]">token:actor:role</code>).
        </p>
        <input
          type="password"
          autoFocus
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          placeholder="API token"
          className={`${inputCls} font-mono`}
        />
        {invalid ? (
          <p className="mt-2 text-xs text-red">That token was rejected by the server — try another.</p>
        ) : null}
        <div className="mt-4 flex items-center gap-2">
          <button type="submit" disabled={!draft.trim()} className={btnPrimary}>
            Continue
          </button>
          {invalid ? (
            <button
              type="button"
              className={btnSecondary}
              onClick={() => {
                clearToken();
                setDraft("");
              }}
            >
              Clear stored token
            </button>
          ) : null}
        </div>
        <p className="mt-4 text-[11px] leading-relaxed text-faint">
          The token is kept in this browser&apos;s localStorage and sent as{" "}
          <code className="font-mono">Authorization: Bearer</code> (and{" "}
          <code className="font-mono">?token=</code> for SSE).
        </p>
      </form>
    </div>
  );
}

/** Small sidebar control to forget the stored token. Renders only when one is present. */
export function SignOut() {
  const [hasToken, setHasToken] = useState(false);
  useEffect(() => {
    setHasToken(Boolean(getToken()));
  }, []);
  if (!hasToken) return null;
  return (
    <button
      className="text-[11px] font-medium text-muted underline-offset-2 hover:text-ink hover:underline"
      onClick={() => {
        clearToken();
        window.location.reload();
      }}
      title="Forget the stored API token"
    >
      Sign out
    </button>
  );
}
