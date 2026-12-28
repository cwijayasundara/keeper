"use client";

import Link from "next/link";
import { useParams } from "next/navigation";
import { Badge, toneForStatus, type Tone } from "@/components/Badge";
import { Json } from "@/components/Json";
import { Time, shortId } from "@/components/Time";
import { IconArrowLeft } from "@/components/Icons";
import { InlineError, PageHeader, Panel, Skeleton } from "@/components/ui";
import { getRun } from "@/lib/api";
import { useResource } from "@/lib/useResource";
import type { Step } from "@/lib/types";

function kindTone(kind: string): Tone {
  return kind === "model" ? "blue" : "gray";
}

function StepCard({ step, last }: { step: Step; last: boolean }) {
  const tone = toneForStatus(step.outcome);
  const dot =
    tone === "green"
      ? "bg-green"
      : tone === "amber"
        ? "bg-amber"
        : tone === "red"
          ? "bg-red"
          : "bg-line-strong";
  return (
    <li className="relative flex gap-4 pb-4 last:pb-0">
      {!last ? <span className="absolute left-[7px] top-4 h-full w-px bg-line-strong" /> : null}
      <span className={`relative mt-2 h-[15px] w-[15px] shrink-0 rounded-full border-[3px] border-canvas ${dot}`} />
      <div className="min-w-0 flex-1 rounded-2xl border border-line bg-surface p-4 shadow-card">
        <div className="flex flex-wrap items-center gap-2 text-sm">
          <span className="font-mono text-[11px] text-faint">#{step.seq}</span>
          <Badge tone={kindTone(step.kind)}>{step.kind}</Badge>
          <span className="font-mono text-xs font-medium text-ink">{step.name}</span>
          {step.outcome ? <Badge tone={tone}>{step.outcome}</Badge> : null}
          <span className="ml-auto flex items-center gap-3 text-[11px] text-faint">
            <span className="font-mono">{step.duration_ms} ms</span>
            <Time ms={step.created_at} />
          </span>
        </div>
        {step.input || step.output ? (
          <div className="mt-3 flex flex-wrap gap-2">
            {step.input ? <Json value={step.input} collapsible summary="input" /> : null}
            {step.output ? <Json value={step.output} collapsible summary="output" /> : null}
          </div>
        ) : null}
      </div>
    </li>
  );
}

export default function RunDetailPage() {
  const params = useParams();
  const id = String(params.id ?? "");
  const { data, error } = useResource(() => getRun(id), ["step", "run_finished"], [id], `run:${id}`);

  if (error) return <InlineError>{error}</InlineError>;
  if (!data) {
    return (
      <div className="space-y-4">
        <Skeleton className="h-9 w-52" />
        <Skeleton className="h-20 w-full rounded-2xl" />
        <Skeleton className="h-28 w-full rounded-2xl" />
      </div>
    );
  }

  const { run, steps } = data;
  return (
    <div className="rise">
      <PageHeader
        eyebrow="Trace"
        title="Run detail"
        subtitle={run.id}
        meta={
          <Link
            href="/runs"
            className="inline-flex items-center gap-1.5 rounded-full border border-line-strong bg-surface px-3.5 py-1.5 text-xs font-medium text-ink transition hover:bg-surface-2"
          >
            <IconArrowLeft size={13} /> All runs
          </Link>
        }
      />
      <Panel className="mb-6" bodyClassName="p-4">
        <div className="flex flex-wrap items-center gap-2 text-sm">
          <Badge tone={run.trigger === "dream" ? "violet" : run.trigger === "resume" ? "blue" : "gray"}>
            {run.trigger}
          </Badge>
          <Badge tone={toneForStatus(run.status)} dot>{run.status}</Badge>
          {run.outcome ? <Badge tone={toneForStatus(run.outcome)}>{run.outcome}</Badge> : null}
          <span className="ml-2 inline-flex items-center gap-1.5 text-xs text-muted">
            session <span className="font-mono text-ink">{shortId(run.session_id)}</span>
          </span>
          <span className="text-xs text-muted">started <Time ms={run.started_at} /></span>
          <span className="text-xs text-muted">model calls <span className="font-mono text-ink">{run.model_calls}</span></span>
          <span className="text-xs text-muted">steps <span className="font-mono text-ink">{run.steps_count}</span></span>
          {run.error ? <span className="text-xs text-red">error: {run.error}</span> : null}
        </div>
      </Panel>

      <h2 className="mb-4 text-[11px] font-semibold uppercase tracking-[0.14em] text-muted">
        Timeline · {steps.length} steps
      </h2>
      <ol className="ml-1">
        {steps.map((s, i) => (
          <StepCard key={s.id} step={s} last={i === steps.length - 1} />
        ))}
      </ol>
    </div>
  );
}
