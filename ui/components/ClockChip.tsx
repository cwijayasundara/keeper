"use client";

import { getControl } from "@/lib/api";
import { useLiveStatus } from "@/lib/live";
import { useResource } from "@/lib/useResource";
import { formatSimTime } from "./Time";

export function ClockChip() {
  const status = useLiveStatus();
  const { data } = useResource(
    getControl,
    ["control_changed", "run_finished", "outbox_delivered"],
    [],
    "control",
  );
  const live = status === "live";
  return (
    <div className="flex flex-col gap-1 text-[11px] text-muted">
      <div className="flex items-center gap-2">
        <span className="inline-flex items-center gap-1.5">
          <span
            className={`pulse-dot ${live ? "text-green" : status === "connecting" ? "text-faint" : "text-amber"}`}
            title={status}
          />
          <span className={`font-medium capitalize ${live ? "text-green" : "text-amber"}`}>{status}</span>
        </span>
        <span className="rounded-full bg-canvas px-1.5 py-0.5 font-mono text-[10px] text-muted">
          ×{data ? data.clock.scale : "—"}
        </span>
      </div>
      <span className="font-mono text-[11px] tracking-tight text-ink-2">
        {data ? formatSimTime(data.clock.now_ms) : "—"}
      </span>
    </div>
  );
}
