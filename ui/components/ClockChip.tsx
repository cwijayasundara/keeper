"use client";

import { getControl } from "@/lib/api";
import { useLiveStatus } from "@/lib/live";
import { useResource } from "@/lib/useResource";
import { formatSimTime } from "./Time";

export function ClockChip() {
  const status = useLiveStatus();
  const { data } = useResource(getControl, [
    "control_changed",
    "run_finished",
    "outbox_delivered",
  ]);
  const live = status === "live";
  return (
    <div className="flex items-center gap-2.5 rounded-full border border-line/80 bg-ink-900/80 py-1 pl-3 pr-1.5 text-xs backdrop-blur">
      <span
        className={`pulse-dot ${live ? "text-mint" : status === "connecting" ? "text-mist-faint" : "text-accent"}`}
        title={status}
      />
      <span className={`font-medium ${live ? "text-mint" : "text-accent"}`}>{status}</span>
      <span className="h-3.5 w-px bg-line" />
      <span className="font-mono text-mist">{data ? formatSimTime(data.clock.now_ms) : "—"}</span>
      <span className="rounded-full bg-ink-800 px-2 py-0.5 font-mono text-[10px] text-mist-dim">
        ×{data ? data.clock.scale : "—"}
      </span>
    </div>
  );
}
