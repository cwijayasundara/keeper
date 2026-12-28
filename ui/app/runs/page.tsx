"use client";

import Link from "next/link";
import { Badge, toneForStatus } from "@/components/Badge";
import { PageHeader } from "@/components/PageHeader";
import { Time } from "@/components/Time";
import { getRuns } from "@/lib/api";
import { useResource } from "@/lib/useResource";

export default function RunsPage() {
  const runs = useResource(() => getRuns(50), ["run_started", "run_finished", "step"]);
  const list = runs.data ?? [];

  return (
    <div>
      <PageHeader
        title="Runs"
        subtitle="Every wake-up of the agent. Open a run to see its step-by-step trace."
      />
      {runs.error ? <p className="text-sm text-red-600">{runs.error}</p> : null}
      <div className="overflow-x-auto rounded-lg border border-zinc-200 bg-white">
        <table className="w-full text-left text-sm">
          <thead className="border-b border-zinc-200 text-xs uppercase tracking-wide text-zinc-500">
            <tr>
              <th className="px-3 py-2">Started</th>
              <th className="px-3 py-2">Trigger</th>
              <th className="px-3 py-2">Status</th>
              <th className="px-3 py-2">Outcome</th>
              <th className="px-3 py-2">Model calls</th>
              <th className="px-3 py-2">Steps</th>
              <th className="px-3 py-2">Duration</th>
              <th className="px-3 py-2"></th>
            </tr>
          </thead>
          <tbody>
            {list.map((r) => (
              <tr key={r.id} className="border-b border-zinc-100 last:border-0">
                <td className="px-3 py-2"><Time ms={r.started_at} /></td>
                <td className="px-3 py-2"><Badge>{r.trigger}</Badge></td>
                <td className="px-3 py-2"><Badge tone={toneForStatus(r.status)}>{r.status}</Badge></td>
                <td className="px-3 py-2">{r.outcome ? <Badge tone={toneForStatus(r.outcome)}>{r.outcome}</Badge> : "—"}</td>
                <td className="px-3 py-2 font-mono text-xs">{r.model_calls}</td>
                <td className="px-3 py-2 font-mono text-xs">{r.steps_count}</td>
                <td className="px-3 py-2 font-mono text-xs">
                  {r.ended_at ? `${r.ended_at - r.started_at} ms` : "—"}
                </td>
                <td className="px-3 py-2">
                  <Link href={`/runs/${r.id}`} className="text-sky-700 hover:underline">
                    trace →
                  </Link>
                </td>
              </tr>
            ))}
            {list.length === 0 ? (
              <tr>
                <td colSpan={8} className="px-3 py-4 text-sm text-zinc-500">
                  No runs yet. Send a message or inject an event from World.
                </td>
              </tr>
            ) : null}
          </tbody>
        </table>
      </div>
    </div>
  );
}
