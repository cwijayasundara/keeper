import type { ReactNode } from "react";

const TONES: Record<string, string> = {
  gray: "bg-zinc-100 text-zinc-700 border-zinc-200",
  green: "bg-emerald-50 text-emerald-700 border-emerald-200",
  amber: "bg-amber-50 text-amber-800 border-amber-200",
  red: "bg-red-50 text-red-700 border-red-200",
  blue: "bg-sky-50 text-sky-700 border-sky-200",
};

export type Tone = keyof typeof TONES;

export function Badge({ tone = "gray", children }: { tone?: Tone; children: ReactNode }) {
  return (
    <span
      className={`inline-flex items-center rounded border px-1.5 py-0.5 text-[11px] font-medium ${TONES[tone] ?? TONES.gray}`}
    >
      {children}
    </span>
  );
}

export function toneForStatus(status: string | null | undefined): Tone {
  switch (status) {
    case "done":
    case "delivered":
    case "ok":
    case "messaged":
    case "approved":
    case "active":
    case "quiet":
    case "cancelled":
    case "interrupted":
      return "green";
    case "deferred":
    case "pending":
    case "running":
    case "claimed":
    case "denied":
    case "created":
      return "amber";
    case "failed":
    case "aborted":
    case "error":
    case "expired":
      return "red";
    case "denied by user":
      return "red";
    default:
      return "gray";
  }
}
