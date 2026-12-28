import type { ReactNode } from "react";

export const inputCls =
  "w-full rounded-xl border border-line-strong bg-surface px-3.5 py-2.5 text-sm text-ink placeholder:text-faint shadow-[0_1px_0_rgba(0,0,0,0.02)] outline-none transition focus:border-ink/60 focus:ring-4 focus:ring-black/[0.04]";
export const monoInputCls = `${inputCls} font-mono text-xs`;
export const textareaCls = `${inputCls} resize-y leading-relaxed`;
export const selectCls = `${inputCls} appearance-none bg-[length:16px] bg-[right_0.75rem_center] bg-no-repeat pr-9`;

export const btnPrimary =
  "inline-flex items-center justify-center gap-1.5 rounded-full bg-ink px-4 py-2 text-sm font-semibold text-white transition hover:bg-ink-2 active:scale-[0.98] disabled:cursor-not-allowed disabled:opacity-40 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ink";
export const btnSecondary =
  "inline-flex items-center justify-center gap-1.5 rounded-full border border-line-strong bg-surface px-4 py-2 text-sm font-medium text-ink transition hover:bg-surface-2 hover:border-faint active:scale-[0.98] disabled:cursor-not-allowed disabled:opacity-40 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ink";
export const btnDanger =
  "inline-flex items-center justify-center gap-1.5 rounded-full bg-red px-4 py-2 text-sm font-semibold text-white transition hover:opacity-90 disabled:opacity-40";
export const btnSuccess =
  "inline-flex items-center justify-center gap-1.5 rounded-full bg-green px-4 py-2 text-sm font-semibold text-white transition hover:opacity-90 disabled:opacity-40";
export const btnSmall =
  "inline-flex items-center gap-1.5 rounded-full border border-line-strong bg-surface px-3 py-1.5 text-xs font-medium text-ink-2 transition hover:border-faint hover:bg-surface-2 disabled:cursor-not-allowed disabled:opacity-40";
export const btnGhost =
  "inline-flex items-center gap-1.5 rounded-full px-3 py-1.5 text-xs font-medium text-muted transition hover:bg-canvas hover:text-ink disabled:opacity-40";
export const iconBtn =
  "inline-flex h-8 w-8 items-center justify-center rounded-full text-muted transition hover:bg-canvas hover:text-ink disabled:opacity-40";

export function Panel({
  eyebrow,
  title,
  subtitle,
  action,
  children,
  className = "",
  bodyClassName = "p-5",
}: {
  eyebrow?: ReactNode;
  title?: ReactNode;
  subtitle?: ReactNode;
  action?: ReactNode;
  children: ReactNode;
  className?: string;
  bodyClassName?: string;
}) {
  return (
    <section
      className={`overflow-hidden rounded-2xl border border-line bg-surface shadow-card ${className}`}
    >
      {title || action || eyebrow ? (
        <header className="flex items-start justify-between gap-3 px-5 pb-3 pt-4">
          <div className="min-w-0">
            {eyebrow ? (
              <p className="text-[10px] font-semibold uppercase tracking-[0.16em] text-accent">
                {eyebrow}
              </p>
            ) : null}
            {title ? (
              <h2 className="text-[15px] font-semibold tracking-[-0.01em] text-ink">{title}</h2>
            ) : null}
            {subtitle ? <p className="mt-0.5 text-xs leading-relaxed text-muted">{subtitle}</p> : null}
          </div>
          {action ? <div className="flex shrink-0 items-center gap-1.5">{action}</div> : null}
        </header>
      ) : null}
      <div className={bodyClassName}>{children}</div>
    </section>
  );
}

export function EmptyState({
  icon,
  title,
  hint,
  action,
}: {
  icon?: ReactNode;
  title: string;
  hint?: string;
  action?: ReactNode;
}) {
  return (
    <div className="flex flex-col items-center justify-center rounded-2xl border border-dashed border-line-strong bg-surface-2 px-6 py-12 text-center">
      {icon ? (
        <div className="mb-3 flex h-11 w-11 items-center justify-center rounded-full bg-canvas text-muted">
          {icon}
        </div>
      ) : null}
      <p className="text-sm font-medium text-ink">{title}</p>
      {hint ? <p className="mt-1 max-w-md text-xs leading-relaxed text-muted">{hint}</p> : null}
      {action ? <div className="mt-4">{action}</div> : null}
    </div>
  );
}

export function PageHeader({
  eyebrow,
  title,
  subtitle,
  meta,
}: {
  eyebrow?: string;
  title: string;
  subtitle?: string;
  meta?: ReactNode;
}) {
  return (
    <div className="mb-6 flex flex-wrap items-end justify-between gap-4">
      <div className="min-w-0">
        {eyebrow ? (
          <p className="mb-1.5 text-[11px] font-semibold uppercase tracking-[0.16em] text-accent">
            {eyebrow}
          </p>
        ) : null}
        <h1 className="text-[32px] font-bold leading-[1.1] tracking-[-0.025em] text-ink">{title}</h1>
        {subtitle ? (
          <p className="mt-1.5 max-w-2xl text-[15px] leading-relaxed text-muted">{subtitle}</p>
        ) : null}
      </div>
      {meta ? <div className="flex flex-wrap items-center gap-2">{meta}</div> : null}
    </div>
  );
}

export function InlineError({ children }: { children: ReactNode }) {
  if (!children) return null;
  const text = typeof children === "string" ? children : "";
  const retrying = /retrying/i.test(text);
  return (
    <div
      className={
        retrying
          ? "flex items-start gap-2.5 rounded-xl border border-line-strong bg-surface px-3.5 py-2.5 text-xs leading-relaxed text-ink-2 shadow-card"
          : "flex items-start gap-2.5 rounded-xl border border-red/20 bg-red-soft px-3.5 py-2.5 text-xs leading-relaxed text-red"
      }
    >
      {retrying ? <span className="pulse-dot mt-1 shrink-0 text-amber" /> : null}
      <span>{children}</span>
    </div>
  );
}

export function Notice({ children }: { children: ReactNode }) {
  if (!children) return null;
  return (
    <div className="flex items-start gap-2.5 rounded-xl border border-green/20 bg-green-soft px-3.5 py-2.5 text-xs leading-relaxed text-green">
      <span>{children}</span>
    </div>
  );
}

export function Skeleton({ className = "" }: { className?: string }) {
  return <div className={`skeleton ${className}`} />;
}

export function Segmented<T extends string>({
  options,
  value,
  onChange,
}: {
  options: { value: T; label: string }[];
  value: T;
  onChange: (v: T) => void;
}) {
  return (
    <div className="inline-flex rounded-full bg-canvas p-0.5">
      {options.map((o) => (
        <button
          key={o.value}
          type="button"
          onClick={() => onChange(o.value)}
          className={`rounded-full px-3 py-1.5 text-xs font-medium transition ${
            value === o.value
              ? "bg-surface text-ink shadow-[0_1px_2px_rgba(0,0,0,0.12)]"
              : "text-muted hover:text-ink"
          }`}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

const MONOGRAM_COLORS = [
  "bg-[#e0362c]",
  "bg-[#1d4ed8]",
  "bg-[#0f766e]",
  "bg-[#b45309]",
  "bg-[#6d28d9]",
  "bg-[#be185d]",
  "bg-[#3a3a3c]",
];

export function Monogram({ name, size = "md" }: { name: string; size?: "sm" | "md" | "lg" }) {
  let hash = 0;
  for (let i = 0; i < name.length; i++) hash = (hash * 31 + name.charCodeAt(i)) >>> 0;
  const color = MONOGRAM_COLORS[hash % MONOGRAM_COLORS.length];
  const ch = (name.trim().match(/[a-z0-9]/i)?.[0] ?? "?").toUpperCase();
  const cls =
    size === "sm" ? "h-7 w-7 text-[11px]" : size === "lg" ? "h-11 w-11 text-[16px]" : "h-9 w-9 text-[13px]";
  return (
    <span
      className={`flex shrink-0 items-center justify-center rounded-full font-semibold text-white ${color} ${cls}`}
      aria-hidden="true"
    >
      {ch}
    </span>
  );
}
