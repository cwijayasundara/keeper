"use client";

import { useState } from "react";
import { Badge, toneForStatus } from "@/components/Badge";
import { Time } from "@/components/Time";
import {
  EmptyState,
  InlineError,
  PageHeader,
  Panel,
  btnPrimary,
  btnSmall,
  inputCls,
  monoInputCls,
  selectCls,
  textareaCls,
} from "@/components/ui";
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
        subtitle="Follow-ups Keeper scheduled for itself and recurring schedules (heartbeat, dreams, briefs)."
        meta={<Badge tone="amber">{list.filter((t) => t.status === "active").length} active</Badge>}
      />

      <Panel title="New timer" className="mb-5" bodyClassName="p-4">
        <div className="grid gap-3 md:grid-cols-4">
          <textarea
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            rows={2}
            placeholder="Prompt Keeper wakes with, e.g. “Check the pricing draft and report back only if it is at risk.”"
            className={`${textareaCls} font-sans text-sm md:col-span-4`}
          />
          <label className="block">
            <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Cadence</span>
            <select
              value={mode}
              onChange={(e) => {
                const next = e.target.value as "cron" | "in_minutes";
                setMode(next);
                setValue(next === "cron" ? "*/30 * * * *" : "60");
              }}
              className={selectCls}
            >
              <option value="cron">cron · recurring</option>
              <option value="in_minutes">in minutes · follow-up</option>
            </select>
          </label>
          <label className="block">
            <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">
              {mode === "cron" ? "Cron (UTC)" : "Minutes from now"}
            </span>
            <input value={value} onChange={(e) => setValue(e.target.value)} className={monoInputCls} />
          </label>
          <label className="block">
            <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Action</span>
            <select value={action} onChange={(e) => setAction(e.target.value)} className={selectCls}>
              <option value="agent">agent run</option>
              <option value="dream">dream (memory curation)</option>
            </select>
          </label>
          <label className="block">
            <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Session</span>
            <input value={sessionId} onChange={(e) => setSessionId(e.target.value)} className={monoInputCls} />
          </label>
        </div>
        <div className="mt-3 flex items-center gap-3">
          <button onClick={create} disabled={busy || !prompt.trim()} className={btnPrimary}>
            Schedule timer
          </button>
          {error ? <InlineError>{error}</InlineError> : null}
        </div>
      </Panel>

      <Panel bodyClassName="p-0">
        <div className="overflow-x-auto">
          <table className="w-full text-left text-sm">
            <thead className="border-b border-line/70 text-[11px] uppercase tracking-[0.14em] text-mist-faint">
              <tr>
                <th className="px-4 py-2.5 font-medium">Timer</th>
                <th className="px-3 py-2.5 font-medium">Prompt</th>
                <th className="px-3 py-2.5 font-medium">Next fire</th>
                <th className="px-3 py-2.5 font-medium">Status</th>
                <th className="px-3 py-2.5"></th>
              </tr>
            </thead>
            <tbody>
              {list.map((t) => (
                <tr key={t.id} className="border-b border-line/40 align-top last:border-0 hover:bg-ink-850/50">
                  <td className="px-4 py-3">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <Badge tone={t.kind === "schedule" ? "blue" : "gray"}>{t.kind}</Badge>
                      <Badge tone={t.action === "dream" ? "violet" : "amber"}>{t.action}</Badge>
                      {t.seeded ? <Badge tone="gray">seeded</Badge> : null}
                    </div>
                    <div className="mt-1.5 font-mono text-[11px] text-mist-faint">
                      {t.cron ?? "one-shot"} · {t.session_id ?? "new thread"}
                    </div>
                  </td>
                  <td className="max-w-md px-3 py-3 text-xs leading-relaxed text-mist-dim">{t.prompt}</td>
                  <td className="px-3 py-3"><Time ms={t.fire_at} /></td>
                  <td className="px-3 py-3"><Badge tone={toneForStatus(t.status)}>{t.status}</Badge></td>
                  <td className="px-3 py-3 text-right">
                    {t.status === "active" ? (
                      <button onClick={() => cancel(t.id)} className={btnSmall}>
                        Cancel
                      </button>
                    ) : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        {list.length === 0 ? (
          <div className="p-4">
            <EmptyState title="No timers." hint="Schedule one above, or seed the data dir to get heartbeat + dream schedules." />
          </div>
        ) : null}
      </Panel>
    </div>
  );
}
