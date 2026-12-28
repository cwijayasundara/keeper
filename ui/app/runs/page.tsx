"use client";

import Link from "next/link";
import { Badge, toneForStatus } from "@/components/Badge";
import { Time, shortId } from "@/components/Time";
import { IconArrowRight, IconRuns } from "@/components/Icons";
import { EmptyState, InlineError, PageHeader, Panel, Skeleton } from "@/components/ui";
import { getRuns } from "@/lib/api";
import { useResource } from "@/lib/useResource";

export default function RunsPage() {
  const runs = useResource(() => getRuns(50), ["run_started", "run_finished", "step"], [], "runs");
  const list = runs.data ?? [];

  return (
    <div className="rise">
      <PageHeader
        eyebrow="Activity"
        title="Runs"
        subtitle="Every wake-up of the watcher — polls, digests, events and timers."
        meta={<Badge tone="gray">{list.length} runs</Badge>}
      />
      {runs.error ? (
        <div className="mb-4">
          <InlineError>{runs.error}</InlineError>
        </div>
      ) : null}
      <Panel bodyClassName="p-0">
        {runs.loading && !runs.data ? (
          <div className="space-y-2 p-5">
            {[0, 1, 2, 3, 4].map((i) => (
              <Skeleton key={i} className="h-9 w-full" />
            ))}
          </div>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full text-left text-sm">
              <thead className="border-b border-line text-[10.5px] uppercase tracking-[0.12em] text-muted">
                <tr>
                  <th className="px-5 py-3 font-semibold">Started</th>
                  <th className="px-3 py-3 font-semibold">Trigger</th>
                  <th className="px-3 py-3 font-semibold">Status</th>
                  <th className="px-3 py-3 font-semibold">Outcome</th>
                  <th className="px-3 py-3 text-right font-semibold">Model</th>
                  <th className="px-3 py-3 text-right font-semibold">Steps</th>
                  <th className="px-3 py-3 text-right font-semibold">Duration</th>
                  <th className="px-5 py-3"></th>
                </tr>
              </thead>
              <tbody>
                {list.map((r) => (
                  <tr
                    key={r.id}
                    className="border-b border-line/70 transition-colors last:border-0 hover:bg-surface-2"
                  >
                    <td className="px-5 py-3"><Time ms={r.started_at} /></td>
                    <td className="px-3 py-3">
                      <Badge tone={r.trigger === "dream" ? "violet" : r.trigger === "resume" ? "blue" : "gray"}>
                        {r.trigger}
                      </Badge>
                    </td>
                    <td className="px-3 py-3"><Badge tone={toneForStatus(r.status)} dot>{r.status}</Badge></td>
                    <td className="px-3 py-3">
                      {r.outcome ? (
                        <Badge tone={toneForStatus(r.outcome)}>{r.outcome}</Badge>
                      ) : (
                        <span className="text-faint">—</span>
                      )}
                    </td>
                    <td className="px-3 py-3 text-right font-mono text-xs text-muted">{r.model_calls}</td>
                    <td className="px-3 py-3 text-right font-mono text-xs text-muted">{r.steps_count}</td>
                    <td className="px-3 py-3 text-right font-mono text-xs text-muted">
                      {r.ended_at ? `${r.ended_at - r.started_at} ms` : "—"}
                    </td>
                    <td className="px-5 py-3 text-right">
                      <Link
                        href={`/runs/${r.id}`}
                        className="inline-flex items-center gap-1 text-xs font-medium text-blue hover:underline"
                      >
                        trace <IconArrowRight size={12} />
                      </Link>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        {list.length === 0 && !(runs.loading && !runs.data) ? (
          <div className="p-5">
            <EmptyState
              icon={<IconRuns size={20} />}
              title="No runs yet."
              hint="Run a digest or poll a source and its trace will appear here."
            />
          </div>
        ) : null}
      </Panel>
      <p className="mt-3 text-xs text-muted">
        Sessions:{" "}
        {Array.from(new Set(list.map((r) => r.session_id))).map((s) => shortId(s)).join(" · ") || "—"}
      </p>
    </div>
  );
}
