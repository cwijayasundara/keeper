"use client";

import { useState } from "react";
import { Badge, toneForStatus } from "@/components/Badge";
import { PageHeader } from "@/components/PageHeader";
import { Time } from "@/components/Time";
import { cancelTimer, createTimer, getTimers } from "@/lib/api";
import { useResource } from "@/lib/useResource";

export default function TimersPage() {
  const timers = useResource(getTimers, ["timer_changed"]);
  const [prompt, setPrompt] = useState("");
  const [mode, setMode] = useState<"cron" | "in_minutes">("cron");
  const [value, setValue] = useState("*/30 * * * *");
  const [action, setAction] = useState("agent");
  const [sessionId, setSessionId] = useState("main");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function create() {
    setBusy(true);
    setError(null);
    try {
      const input =
        mode === "cron"
          ? { prompt, cron: value, action, session_id: sessionId }
          : { prompt, in_minutes: Number(value), action, session_id: sessionId };
      await createTimer(input);
      setPrompt("");
      timers.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function cancel(id: string) {
    setError(null);
    try {
      await cancelTimer(id);
      timers.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  const list = timers.data ?? [];
  return (
    <div>
      <PageHeader
        title="Timers"
        subtitle="Follow-ups the agent set for itself and recurring schedules. All times are simulated-clock UTC."
      />
      <div className="mb-4 rounded-lg border border-zinc-200 bg-white p-3">
        <div className="mb-2 text-sm font-medium">New timer</div>
        <div className="grid gap-2 md:grid-cols-2">
          <textarea
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            rows={2}
            placeholder="Prompt the agent wakes with…"
            className="rounded border border-zinc-300 px-2 py-1.5 text-sm md:col-span-2"
          />
          <select value={mode} onChange={(e) => { setMode(e.target.value as "cron" | "in_minutes"); setValue(e.target.value === "cron" ? "*/30 * * * *" : "60"); }} className="rounded border border-zinc-300 px-2 py-1.5 text-sm">
            <option value="cron">cron (recurring)</option>
            <option value="in_minutes">in minutes (follow-up)</option>
          </select>
          <input value={value} onChange={(e) => setValue(e.target.value)} className="rounded border border-zinc-300 px-2 py-1.5 font-mono text-sm" />
          <select value={action} onChange={(e) => setAction(e.target.value)} className="rounded border border-zinc-300 px-2 py-1.5 text-sm">
            <option value="agent">agent</option>
            <option value="dream">dream</option>
          </select>
          <input value={sessionId} onChange={(e) => setSessionId(e.target.value)} placeholder="session id" className="rounded border border-zinc-300 px-2 py-1.5 font-mono text-sm" />
        </div>
        <div className="mt-2 flex items-center gap-3">
          <button onClick={create} disabled={busy || !prompt.trim()} className="rounded bg-zinc-900 px-3 py-1.5 text-sm text-white disabled:opacity-40">
            Create
          </button>
          {error ? <span className="text-xs text-red-600">{error}</span> : null}
        </div>
      </div>

      <div className="overflow-x-auto rounded-lg border border-zinc-200 bg-white">
        <table className="w-full text-left text-sm">
          <thead className="border-b border-zinc-200 text-xs uppercase tracking-wide text-zinc-500">
            <tr>
              <th className="px-3 py-2">Kind</th>
              <th className="px-3 py-2">Action</th>
              <th className="px-3 py-2">Prompt</th>
              <th className="px-3 py-2">Next fire</th>
              <th className="px-3 py-2">Cron</th>
              <th className="px-3 py-2">Status</th>
              <th className="px-3 py-2">Session</th>
              <th className="px-3 py-2"></th>
            </tr>
          </thead>
          <tbody>
            {list.map((t) => (
              <tr key={t.id} className="border-b border-zinc-100 last:border-0">
                <td className="px-3 py-2"><Badge tone={t.kind === "schedule" ? "blue" : "gray"}>{t.kind}{t.seeded ? " · seeded" : ""}</Badge></td>
                <td className="px-3 py-2 text-xs">{t.action}</td>
                <td className="max-w-xs px-3 py-2 text-xs">{t.prompt}</td>
                <td className="px-3 py-2"><Time ms={t.fire_at} /></td>
                <td className="px-3 py-2 font-mono text-xs">{t.cron ?? "—"}</td>
                <td className="px-3 py-2"><Badge tone={toneForStatus(t.status)}>{t.status}</Badge></td>
                <td className="px-3 py-2 font-mono text-xs">{t.session_id ?? "—"}</td>
                <td className="px-3 py-2">
                  {t.status === "active" ? (
                    <button onClick={() => cancel(t.id)} className="rounded border border-zinc-300 px-2 py-0.5 text-xs hover:bg-zinc-50">
                      Cancel
                    </button>
                  ) : null}
                </td>
              </tr>
            ))}
            {list.length === 0 ? (
              <tr><td colSpan={8} className="px-3 py-4 text-sm text-zinc-500">No timers.</td></tr>
            ) : null}
          </tbody>
        </table>
      </div>
    </div>
  );
}
