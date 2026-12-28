import { IconChevronDown } from "./Icons";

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
        <summary className="inline-flex cursor-pointer select-none items-center gap-1 rounded-full border border-line bg-surface px-2.5 py-1 font-mono text-[11px] text-muted transition hover:border-line-strong hover:text-ink">
          <IconChevronDown size={12} className="transition group-open:rotate-180" />
          {summary ?? "json"}
        </summary>
        <pre className="mt-2 max-h-72 overflow-auto rounded-xl border border-line bg-surface-2 p-3 font-mono text-[11px] leading-relaxed text-ink-2">
          {text}
        </pre>
      </details>
    );
  }
  return (
    <pre className="max-h-72 overflow-auto rounded-xl border border-line bg-surface-2 p-3 font-mono text-[11px] leading-relaxed text-ink-2">
      {text}
    </pre>
  );
}
