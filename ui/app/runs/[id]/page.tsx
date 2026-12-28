"use client";

import Link from "next/link";
import { useParams } from "next/navigation";
import { Badge, toneForStatus, type Tone } from "@/components/Badge";
import { Json } from "@/components/Json";
import { Time, shortId } from "@/components/Time";
import { InlineError, PageHeader, Panel } from "@/components/ui";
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
      ? "bg-mint"
      : tone === "amber"
        ? "bg-accent"
        : tone === "red"
          ? "bg-rose"
          : "bg-mist-faint";
  return (
    <li className="relative flex gap-4 pb-4 last:pb-0">
      {!last ? <span className="absolute left-[7px] top-4 h-full w-px bg-line/70" /> : null}
      <span className={`relative mt-1.5 h-[15px] w-[15px] shrink-0 rounded-full border-2 border-ink-950 ${dot}`} />
      <div className="min-w-0 flex-1 rounded-xl border border-line/70 bg-ink-900/70 p-3">
        <div className="flex flex-wrap items-center gap-2 text-sm">
          <span className="font-mono text-[11px] text-mist-faint">#{step.seq}</span>
          <Badge tone={kindTone(step.kind)}>{step.kind}</Badge>
          <span className="font-mono text-xs text-mist">{step.name}</span>
          {step.outcome ? <Badge tone={tone}>{step.outcome}</Badge> : null}
          <span className="ml-auto flex items-center gap-3 text-[11px] text-mist-faint">
            <span className="font-mono">{step.duration_ms} ms</span>
            <Time ms={step.created_at} />
          </span>
        </div>
        {step.input || step.output ? (
          <div className="mt-2 flex flex-wrap gap-2">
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
  const { data, error } = useResource(() => getRun(id), ["step", "run_finished"], [id]);

  if (error) return <InlineError>{error}</InlineError>;
  if (!data) return <p className="text-sm text-mist-faint">Loading run…</p>;

  const { run, steps } = data;
  return (
    <div>
      <PageHeader
        title="Run trace"
        subtitle={run.id}
        meta={
          <Link href="/runs" className="text-sm text-sky hover:text-accent">
            ← all runs
          </Link>
        }
      />
      <Panel className="mb-5" bodyClassName="p-4">
        <div className="flex flex-wrap items-center gap-2 text-sm">
          <Badge tone={run.trigger === "dream" ? "violet" : run.trigger === "resume" ? "blue" : "gray"}>
            {run.trigger}
          </Badge>
          <Badge tone={toneForStatus(run.status)}>{run.status}</Badge>
          {run.outcome ? <Badge tone={toneForStatus(run.outcome)}>{run.outcome}</Badge> : null}
          <span className="ml-2 inline-flex items-center gap-1.5 text-xs text-mist-faint">
            session <span className="font-mono text-mist-dim">{shortId(run.session_id)}</span>
          </span>
          <span className="text-xs text-mist-faint">started <Time ms={run.started_at} /></span>
          <span className="text-xs text-mist-faint">model calls <span className="font-mono text-mist-dim">{run.model_calls}</span></span>
          <span className="text-xs text-mist-faint">steps <span className="font-mono text-mist-dim">{run.steps_count}</span></span>
          {run.error ? <span className="text-xs text-rose">error: {run.error}</span> : null}
        </div>
      </Panel>

      <h2 className="mb-3 text-[11px] font-semibold uppercase tracking-[0.18em] text-mist-faint">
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
