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
      <details className="text-xs">
        <summary className="cursor-pointer select-none text-zinc-500 hover:text-zinc-800">
          {summary ?? "json"}
        </summary>
        <pre className="mt-1 overflow-x-auto rounded bg-zinc-950 p-2 text-xs text-zinc-100">
          {text}
        </pre>
      </details>
    );
  }
  return (
    <pre className="overflow-x-auto rounded bg-zinc-950 p-2 text-xs text-zinc-100">{text}</pre>
  );
}
