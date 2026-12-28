import type { ReactNode } from "react";

const TONES: Record<string, string> = {
  gray: "border-line bg-ink-800/70 text-mist-dim",
  green: "border-mint/30 bg-mint/10 text-mint",
  amber: "border-accent/35 bg-accent/10 text-accent",
  red: "border-rose/35 bg-rose/10 text-rose",
  blue: "border-sky/30 bg-sky/10 text-sky",
  violet: "border-violet/30 bg-violet/10 text-violet",
};

export type Tone = keyof typeof TONES;

export function Badge({ tone = "gray", children }: { tone?: Tone; children: ReactNode }) {
  return (
    <span
      className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[10px] font-medium tracking-wide ${TONES[tone] ?? TONES.gray}`}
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
    case "live":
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
    default:
      return "gray";
  }
}
