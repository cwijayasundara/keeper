import type { ReactNode } from "react";

const TONES: Record<string, string> = {
  gray: "border-line bg-surface-2 text-muted",
  green: "border-green/20 bg-green-soft text-green",
  amber: "border-amber/20 bg-amber-soft text-amber",
  red: "border-red/20 bg-red-soft text-red",
  blue: "border-blue/20 bg-blue-soft text-blue",
  violet: "border-violet/20 bg-violet-soft text-violet",
};

export type Tone = keyof typeof TONES;

export function Badge({
  tone = "gray",
  dot = false,
  children,
}: {
  tone?: Tone;
  dot?: boolean;
  children: ReactNode;
}) {
  return (
    <span
      className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] font-medium leading-5 ${TONES[tone] ?? TONES.gray}`}
    >
      {dot ? <span className="h-1.5 w-1.5 rounded-full bg-current" /> : null}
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
    case "live":
      return "green";
    case "quiet":
    case "cancelled":
    case "interrupted":
      return "gray";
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
    default:
      return "gray";
  }
}
