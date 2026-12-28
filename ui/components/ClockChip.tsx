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
  const dot =
    status === "live"
      ? "bg-emerald-500"
      : status === "connecting"
        ? "bg-zinc-400"
        : "bg-amber-500";
  return (
    <div className="flex items-center gap-2 rounded-full border border-zinc-200 bg-white px-3 py-1 text-xs">
      <span className={`h-2 w-2 rounded-full ${dot}`} title={status} />
      <span className="text-zinc-500">{status}</span>
      <span className="h-3 w-px bg-zinc-200" />
      <span className="font-mono">{data ? formatSimTime(data.clock.now_ms) : "—"}</span>
      <span className="text-zinc-400">
        ×{data ? data.clock.scale.toFixed(data.clock.scale % 1 === 0 ? 0 : 2) : "—"}
      </span>
    </div>
  );
}
