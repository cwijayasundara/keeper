export function formatSimTime(ms: number | null | undefined): string {
  if (ms === null || ms === undefined) return "—";
  const iso = new Date(ms).toISOString();
  return `${iso.slice(0, 10)} ${iso.slice(11, 19)}`;
}

export function Time({ ms, className = "" }: { ms: number | null | undefined; className?: string }) {
  return (
    <span className={`font-mono text-[11px] tracking-tight text-faint ${className}`}>
      {formatSimTime(ms)}
    </span>
  );
}

export function shortId(id: string | null | undefined): string {
  if (!id) return "—";
  return id === "main" ? "main" : id.slice(0, 8);
}
