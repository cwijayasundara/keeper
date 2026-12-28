"use client";

import { useState } from "react";
import { getControl, setKill } from "@/lib/api";
import { useResource } from "@/lib/useResource";
import { btnSuccess } from "./ui";

/**
 * Global banner shown whenever the kill switch is engaged, so "nothing happens"
 * after sending a message is never a mystery.
 */
export function KillBanner() {
  const control = useResource(getControl, ["control_changed", "run_finished", "event_enqueued"]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!control.data?.kill_switch) return null;

  async function release() {
    setBusy(true);
    setError(null);
    try {
      await setKill(false);
      control.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="mb-5 flex flex-wrap items-center gap-3 rounded-xl border border-rose/50 bg-rose/10 px-4 py-3">
      <span className="pulse-dot text-rose" />
      <div className="min-w-0 flex-1">
        <div className="text-sm font-semibold text-rose">Kill switch engaged — the agent is paused</div>
        <p className="mt-0.5 text-xs text-mist-dim">
          Messages you send are accepted into the inbox and queued, but Keeper will not process any
          events until the kill switch is released (Control page or the button on the right).
        </p>
      </div>
      {error ? <span className="text-xs text-rose">{error}</span> : null}
      <button onClick={release} disabled={busy} className={btnSuccess}>
        {busy ? "Releasing…" : "Release kill switch"}
      </button>
    </div>
  );
}
