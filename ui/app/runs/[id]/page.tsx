"use client";

import Link from "next/link";
import { useParams } from "next/navigation";
import { Badge, toneForStatus } from "@/components/Badge";
import { Json } from "@/components/Json";
import { PageHeader } from "@/components/PageHeader";
import { Time } from "@/components/Time";
import { getRun } from "@/lib/api";
import { useResource } from "@/lib/useResource";

export default function RunDetailPage() {
  const params = useParams();
  const id = String(params.id ?? "");
  const { data, error } = useResource(() => getRun(id), ["step", "run_finished"], [id]);

  if (error) return <p className="text-sm text-red-600">{error}</p>;
  if (!data) return <p className="text-sm text-zinc-500">Loading run…</p>;

  const { run, steps } = data;
  return (
    <div>
      <PageHeader title="Run trace" subtitle={run.id} />
      <div className="mb-4 flex flex-wrap items-center gap-2 rounded-lg border border-zinc-200 bg-white p-3 text-sm">
        <Badge>{run.trigger}</Badge>
        <Badge tone={toneForStatus(run.status)}>{run.status}</Badge>
        {run.outcome ? <Badge tone={toneForStatus(run.outcome)}>{run.outcome}</Badge> : null}
        <span className="text-zinc-500">session <span className="font-mono">{run.session_id}</span></span>
        <span className="text-zinc-500">started <Time ms={run.started_at} /></span>
        <span className="text-zinc-500">model calls <span className="font-mono">{run.model_calls}</span></span>
        {run.error ? <span className="text-red-600">error: {run.error}</span> : null}
        <Link href="/runs" className="ml-auto text-sky-700 hover:underline">← all runs</Link>
      </div>

      <ol className="space-y-2">
        {steps.map((s) => (
          <li key={s.id} className="rounded-lg border border-zinc-200 bg-white p-3">
            <div className="flex flex-wrap items-center gap-2 text-sm">
              <span className="font-mono text-xs text-zinc-400">#{s.seq}</span>
              <Badge tone={s.kind === "model" ? "blue" : "gray"}>{s.kind}</Badge>
              <span className="font-mono text-xs">{s.name}</span>
              {s.outcome ? <Badge tone={toneForStatus(s.outcome)}>{s.outcome}</Badge> : null}
              <span className="text-xs text-zinc-500">{s.duration_ms} ms</span>
              <span className="ml-auto text-xs text-zinc-400"><Time ms={s.created_at} /></span>
            </div>
            <div className="mt-2 grid gap-2 md:grid-cols-2">
              {s.input ? <Json value={s.input} collapsible summary="input" /> : null}
              {s.output ? <Json value={s.output} collapsible summary="output" /> : null}
            </div>
          </li>
        ))}
      </ol>
    </div>
  );
}
