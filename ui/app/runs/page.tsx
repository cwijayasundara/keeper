"use client";

import Link from "next/link";
import { Badge, toneForStatus } from "@/components/Badge";
import { Time, shortId } from "@/components/Time";
import { EmptyState, InlineError, PageHeader, Panel } from "@/components/ui";
import { getRuns } from "@/lib/api";
import { useResource } from "@/lib/useResource";

export default function RunsPage() {
  const runs = useResource(() => getRuns(50), ["run_started", "run_finished", "step"]);
  const list = runs.data ?? [];

  return (
    <div>
      <PageHeader
        title="Runs"
        subtitle="Every wake-up of the agent — events, timers, heartbeats, dreams and resumes."
        meta={<Badge tone="blue">{list.length} runs</Badge>}
      />
      {runs.error ? <InlineError>{runs.error}</InlineError> : null}
      <Panel bodyClassName="p-0">
        <div className="overflow-x-auto">
          <table className="w-full text-left text-sm">
            <thead className="border-b border-line/70 text-[11px] uppercase tracking-[0.14em] text-mist-faint">
              <tr>
                <th className="px-4 py-2.5 font-medium">Started</th>
                <th className="px-3 py-2.5 font-medium">Trigger</th>
                <th className="px-3 py-2.5 font-medium">Status</th>
                <th className="px-3 py-2.5 font-medium">Outcome</th>
                <th className="px-3 py-2.5 text-right font-medium">Model</th>
                <th className="px-3 py-2.5 text-right font-medium">Steps</th>
                <th className="px-3 py-2.5 text-right font-medium">Duration</th>
                <th className="px-3 py-2.5"></th>
              </tr>
            </thead>
            <tbody>
              {list.map((r) => (
                <tr key={r.id} className="border-b border-line/40 transition last:border-0 hover:bg-ink-850/60">
                  <td className="px-4 py-2.5"><Time ms={r.started_at} /></td>
                  <td className="px-3 py-2.5"><Badge tone={r.trigger === "dream" ? "violet" : r.trigger === "resume" ? "blue" : "gray"}>{r.trigger}</Badge></td>
                  <td className="px-3 py-2.5"><Badge tone={toneForStatus(r.status)}>{r.status}</Badge></td>
                  <td className="px-3 py-2.5">{r.outcome ? <Badge tone={toneForStatus(r.outcome)}>{r.outcome}</Badge> : <span className="text-mist-faint">—</span>}</td>
                  <td className="px-3 py-2.5 text-right font-mono text-xs text-mist-dim">{r.model_calls}</td>
                  <td className="px-3 py-2.5 text-right font-mono text-xs text-mist-dim">{r.steps_count}</td>
                  <td className="px-3 py-2.5 text-right font-mono text-xs text-mist-dim">
                    {r.ended_at ? `${r.ended_at - r.started_at} ms` : "—"}
                  </td>
                  <td className="px-3 py-2.5 text-right">
                    <Link href={`/runs/${r.id}`} className="text-xs font-medium text-sky hover:text-accent">
                      trace →
                    </Link>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        {list.length === 0 ? (
          <div className="p-4">
            <EmptyState title="No runs yet." hint="Send a message in Threads or inject an event from World." />
          </div>
        ) : null}
      </Panel>
      <p className="mt-3 text-xs text-mist-faint">
        Sessions: {Array.from(new Set(list.map((r) => r.session_id))).map((s) => shortId(s)).join(" · ") || "—"}
      </p>
    </div>
  );
}
