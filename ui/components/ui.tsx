import type { ReactNode } from "react";

export const inputCls =
  "w-full rounded-lg border border-line/80 bg-ink-950/70 px-3 py-2 text-sm text-mist placeholder:text-mist-faint outline-none transition focus:border-accent/70 focus:ring-2 focus:ring-accent/15";
export const monoInputCls = `${inputCls} font-mono text-xs`;
export const textareaCls = `${inputCls} resize-y font-mono text-xs leading-relaxed`;
export const selectCls = `${inputCls} appearance-none pr-8`;

export const btnPrimary =
  "inline-flex items-center justify-center gap-1.5 rounded-lg bg-accent px-3.5 py-2 text-sm font-semibold text-ink-950 transition hover:bg-accent-soft disabled:cursor-not-allowed disabled:opacity-40";
export const btnSecondary =
  "inline-flex items-center justify-center gap-1.5 rounded-lg border border-line bg-ink-850/60 px-3 py-2 text-sm text-mist transition hover:border-mist-faint/60 hover:bg-ink-800 disabled:cursor-not-allowed disabled:opacity-40";
export const btnDanger =
  "inline-flex items-center justify-center gap-1.5 rounded-lg bg-rose/90 px-3 py-2 text-sm font-semibold text-ink-950 transition hover:bg-rose disabled:opacity-40";
export const btnSuccess =
  "inline-flex items-center justify-center gap-1.5 rounded-lg bg-mint px-3 py-2 text-sm font-semibold text-ink-950 transition hover:brightness-110 disabled:opacity-40";
export const btnSmall =
  "inline-flex items-center gap-1 rounded-md border border-line bg-ink-850/60 px-2 py-1 text-xs text-mist-dim transition hover:border-mist-faint/60 hover:text-mist";

export function Panel({
  title,
  subtitle,
  action,
  children,
  className = "",
  bodyClassName = "p-4",
}: {
  title?: ReactNode;
  subtitle?: ReactNode;
  action?: ReactNode;
  children: ReactNode;
  className?: string;
  bodyClassName?: string;
}) {
  return (
    <section className={`overflow-hidden rounded-xl border border-line/80 bg-ink-900/70 shadow-[0_1px_0_rgba(255,255,255,0.03)_inset,0_18px_40px_-30px_rgba(0,0,0,0.9)] backdrop-blur-sm ${className}`}>
      {title || action ? (
        <header className="flex items-center justify-between gap-3 border-b border-line/70 px-4 py-3">
          <div className="min-w-0">
            {title ? (
              <h2 className="text-[11px] font-semibold uppercase tracking-[0.18em] text-mist-faint">
                {title}
              </h2>
            ) : null}
            {subtitle ? <p className="mt-0.5 truncate text-xs text-mist-dim">{subtitle}</p> : null}
          </div>
          {action ? <div className="flex shrink-0 items-center gap-2">{action}</div> : null}
        </header>
      ) : null}
      <div className={bodyClassName}>{children}</div>
    </section>
  );
}

export function EmptyState({ title, hint }: { title: string; hint?: string }) {
  return (
    <div className="flex flex-col items-center justify-center rounded-lg border border-dashed border-line/80 bg-ink-950/40 px-6 py-10 text-center">
      <div className="mb-2 h-1.5 w-1.5 rounded-full bg-accent/70" />
      <p className="text-sm text-mist-dim">{title}</p>
      {hint ? <p className="mt-1 max-w-md text-xs text-mist-faint">{hint}</p> : null}
    </div>
  );
}

export function PageHeader({ title, subtitle, meta }: { title: string; subtitle?: string; meta?: ReactNode }) {
  return (
    <div className="mb-5 flex flex-wrap items-end justify-between gap-3">
      <div>
        <h1 className="text-2xl font-semibold tracking-tight text-mist">{title}</h1>
        {subtitle ? <p className="mt-1 text-sm text-mist-dim">{subtitle}</p> : null}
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
          ? "inline-flex items-center gap-2 rounded-lg border border-accent/35 bg-accent/10 px-3 py-2 text-xs text-accent"
          : "rounded-lg border border-rose/40 bg-rose/10 px-3 py-2 text-xs text-rose"
      }
    >
      {retrying ? <span className="pulse-dot text-accent" /> : null}
      <span>{children}</span>
    </div>
  );
}
