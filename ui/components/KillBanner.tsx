"use client";

import { useState } from "react";
import { friendlyError, getControl, setKill } from "@/lib/api";
import { useResource } from "@/lib/useResource";
import { IconAlert } from "./Icons";
import { btnPrimary } from "./ui";

/**
 * Global banner shown whenever the kill switch is engaged, so "nothing happens"
 * after sending a message is never a mystery.
 */
export function KillBanner() {
  const control = useResource(getControl, ["control_changed", "run_finished", "event_enqueued"], [], "control");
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
      setError(friendlyError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="rise mb-5 flex flex-wrap items-center gap-3 rounded-2xl border border-red/20 bg-red-soft px-4 py-3">
      <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full bg-red/10 text-red">
        <IconAlert size={18} />
      </span>
      <div className="min-w-0 flex-1">
        <div className="text-sm font-semibold text-red">Kill switch engaged — the watcher is paused</div>
        <p className="mt-0.5 text-xs leading-relaxed text-ink-2/80">
          Polling and digest generation are paused until you release the kill switch. The API stays
          up and settings remain editable.
        </p>
      </div>
      {error ? <span className="text-xs text-red">{error}</span> : null}
      <button onClick={release} disabled={busy} className={btnPrimary}>
        {busy ? "Releasing…" : "Release kill switch"}
      </button>
    </div>
  );
}
