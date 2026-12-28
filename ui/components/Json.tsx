export function Json({
  value,
  collapsible = false,
  summary,
}: {
  value: unknown;
  collapsible?: boolean;
  summary?: string;
}) {
  const text =
    typeof value === "string"
      ? (() => {
          try {
            return JSON.stringify(JSON.parse(value), null, 2);
          } catch {
            return value;
          }
        })()
      : JSON.stringify(value, null, 2);
  if (collapsible) {
    return (
      <details className="group text-xs">
        <summary className="inline-flex cursor-pointer select-none items-center gap-1 rounded-md border border-line/70 bg-ink-850/60 px-2 py-1 font-mono text-[11px] text-mist-faint transition hover:border-mist-faint/50 hover:text-mist-dim">
          <span className="transition group-open:rotate-90">▸</span>
          {summary ?? "json"}
        </summary>
        <pre className="mt-1.5 max-h-72 overflow-auto rounded-lg border border-line/70 bg-ink-950/80 p-3 font-mono text-[11px] leading-relaxed text-mist-dim">
          {text}
        </pre>
      </details>
    );
  }
  return (
    <pre className="max-h-72 overflow-auto rounded-lg border border-line/70 bg-ink-950/80 p-3 font-mono text-[11px] leading-relaxed text-mist-dim">
      {text}
    </pre>
  );
}
