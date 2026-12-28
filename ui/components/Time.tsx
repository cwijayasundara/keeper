export function formatSimTime(ms: number | null | undefined): string {
  if (ms === null || ms === undefined) return "—";
  const iso = new Date(ms).toISOString();
  return `${iso.slice(0, 10)} ${iso.slice(11, 19)}`;
}

export function Time({ ms }: { ms: number | null | undefined }) {
  return <span className="font-mono text-xs">{formatSimTime(ms)}</span>;
}
