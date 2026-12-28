"use client";

import { useState } from "react";
import { Badge } from "@/components/Badge";
import { Time } from "@/components/Time";
import {
  EmptyState,
  InlineError,
  PageHeader,
  Panel,
  btnPrimary,
  btnSecondary,
  btnSmall,
  inputCls,
  monoInputCls,
  selectCls,
  textareaCls,
} from "@/components/ui";
import { createGoal, getGoal, getGoals, setGoalStatus, snapshotGoal } from "@/lib/api";
import { useResource } from "@/lib/useResource";
import type { GoalDetail, GoalRow } from "@/lib/types";

const KINDS = ["goal_changed", "run_finished"];

function barWidth(g: GoalRow): number {
  if (g.comparison === "lte") {
    if (g.target <= 0) return g.current <= g.target ? 100 : 0;
    return Math.max(0, Math.min(100, (g.target / Math.max(g.current, 1e-9)) * 100));
  }
  return Math.max(0, Math.min(100, (g.current / Math.max(g.target, 1e-9)) * 100));
}

function GoalCard({ g, onChanged }: { g: GoalRow; onChanged: () => void }) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const detail = useResource(
    () => (open ? getGoal(g.id) : Promise.resolve(null)),
    KINDS,
    [open, g.id],
  );
  const w = barWidth(g);
  async function act(fn: () => Promise<unknown>) {
    setBusy(true);
    setErr(null);
    try {
      await fn();
      onChanged();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }
  const statusTone = g.status === "active" ? "green" : g.status === "achieved" ? "blue" : "gray";
  return (
    <Panel bodyClassName="p-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="text-base font-semibold text-mist">{g.title}</h2>
            <Badge tone={g.on_track ? "green" : "amber"}>{g.on_track ? "on track" : "off track"}</Badge>
            <Badge tone={statusTone}>{g.status}</Badge>
            {g.horizon ? <Badge>{g.horizon}</Badge> : null}
          </div>
          {g.description ? <p className="mt-1 text-xs text-mist-dim">{g.description}</p> : null}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <button disabled={busy} onClick={() => act(() => snapshotGoal(g.id, "snapshot from console"))} className={`${btnSmall}`}>
            Record snapshot
          </button>
          {g.status === "active" ? (
            <>
              <button disabled={busy} onClick={() => act(() => setGoalStatus(g.id, "paused"))} className={btnSmall}>Pause</button>
              <button disabled={busy} onClick={() => act(() => setGoalStatus(g.id, "abandoned"))} className={btnSmall}>Abandon</button>
            </>
          ) : (
            <button disabled={busy} onClick={() => act(() => setGoalStatus(g.id, "active"))} className={btnSmall}>Activate</button>
          )}
        </div>
      </div>

      <div className="mt-4">
        <div className="flex items-baseline justify-between text-xs">
          <span className="text-mist-faint">
            metric <code className="font-mono text-sky">{g.metric_key}</code>
          </span>
          <span className="font-mono text-mist">
            {g.current.toFixed(3)} <span className="text-mist-faint">/ target {g.comparison === "gte" ? "≥" : "≤"} {g.target.toFixed(3)}</span>
          </span>
        </div>
        <div className="mt-1.5 h-2 overflow-hidden rounded-full bg-ink-800">
          <div
            className={`h-full rounded-full transition-all ${g.on_track ? "bg-gradient-to-r from-mint/70 to-mint" : "bg-gradient-to-r from-accent/70 to-rose"}`}
            style={{ width: `${w}%` }}
          />
        </div>
        <div className="mt-2 flex flex-wrap items-center gap-3 text-[11px] text-mist-faint">
          <span>
            {g.latest_snapshot
              ? <>last snapshot <span className="font-mono text-mist-dim">{g.latest_snapshot.value.toFixed(3)}</span> at <Time ms={g.latest_snapshot.taken_at} /></>
              : "no snapshot recorded yet"}
          </span>
          <button onClick={() => setOpen((v) => !v)} className="text-sky hover:text-accent">
            {open ? "hide history" : `history${detail.data ? ` (${detail.data.snapshots.length})` : ""}`}
          </button>
        </div>
        {err ? <div className="mt-2"><InlineError>{err}</InlineError></div> : null}
        {open && detail.data ? (
          <div className="mt-3 rounded-lg border border-line/70 bg-ink-950/60 p-3">
            {detail.data.snapshots.length === 0 ? (
              <p className="text-xs text-mist-faint">No snapshots yet — record one above or let the agent do it in a weekly review.</p>
            ) : (
              <ul className="space-y-1.5 text-xs">
                {detail.data.snapshots.map((s) => (
                  <li key={s.id} className="flex flex-wrap items-center gap-2">
                    <span className="font-mono text-mist">{s.value.toFixed(3)}</span>
                    <Time ms={s.taken_at} />
                    {s.run_id ? <Badge tone="violet">run {s.run_id.slice(0, 8)}</Badge> : <Badge>console</Badge>}
                    {s.note ? <span className="text-mist-dim">{s.note}</span> : null}
                  </li>
                ))}
              </ul>
            )}
          </div>
        ) : null}
      </div>
    </Panel>
  );
}

export default function GoalsPage() {
  const goals = useResource(getGoals, KINDS);
  const data = goals.data;
  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const [metricKey, setMetricKey] = useState("");
  const [target, setTarget] = useState("1");
  const [comparison, setComparison] = useState<"gte" | "lte">("gte");
  const [horizon, setHorizon] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const selectedMetric = metricKey || data?.available_metrics[0]?.key || "";
  const metricDef = data?.available_metrics.find((m) => m.key === selectedMetric);

  async function create() {
    setBusy(true);
    setError(null);
    try {
      await createGoal({
        title: title.trim(),
        description: description.trim() || undefined,
        metric_key: selectedMetric,
        target: Number(target),
        comparison,
        horizon: horizon.trim() || undefined,
      });
      setTitle("");
      setDescription("");
      setHorizon("");
      goals.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div>
      <PageHeader
        title="Goals"
        subtitle="Goal-oriented operation: measurable targets scored by deterministic database metrics the model cannot forge. The weekly review run records progress, updates plans and escalates at-risk goals."
        meta={<Badge tone="amber">{(data?.goals ?? []).filter((g) => g.status === "active").length} active</Badge>}
      />
      {goals.error ? <div className="mb-4"><InlineError>{goals.error}</InlineError></div> : null}

      <Panel title="New goal" className="mb-5" bodyClassName="p-4">
        <div className="grid gap-3 md:grid-cols-3">
          <label className="block md:col-span-1">
            <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Title</span>
            <input value={title} onChange={(e) => setTitle(e.target.value)} placeholder="e.g. Track every open commitment" className={inputCls} />
          </label>
          <label className="block md:col-span-1">
            <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Deterministic metric</span>
            <select
              value={selectedMetric}
              onChange={(e) => {
                setMetricKey(e.target.value);
                const d = data?.available_metrics.find((m) => m.key === e.target.value);
                if (d) setComparison(d.default_comparison);
              }}
              className={selectCls}
            >
              {(data?.available_metrics ?? []).map((m) => (
                <option key={m.key} value={m.key}>{m.key}</option>
              ))}
            </select>
          </label>
          <div className="grid grid-cols-2 gap-2">
            <label className="block">
              <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Target</span>
              <input value={target} onChange={(e) => setTarget(e.target.value)} className={monoInputCls} />
            </label>
            <label className="block">
              <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Compare</span>
              <select value={comparison} onChange={(e) => setComparison(e.target.value as "gte" | "lte")} className={selectCls}>
                <option value="gte">≥ at least</option>
                <option value="lte">≤ at most</option>
              </select>
            </label>
          </div>
          <label className="block md:col-span-2">
            <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Description (optional)</span>
            <input value={description} onChange={(e) => setDescription(e.target.value)} className={inputCls} />
          </label>
          <label className="block">
            <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Horizon (optional)</span>
            <input value={horizon} onChange={(e) => setHorizon(e.target.value)} placeholder="ongoing / this week" className={inputCls} />
          </label>
        </div>
        {metricDef ? (
          <p className="mt-2 text-[11px] text-mist-faint">
            <span className="font-mono text-sky">{metricDef.key}</span> — {metricDef.description} ({metricDef.unit}). Values are computed in SQL by the server; record_goal_progress snapshots the computed value only.
          </p>
        ) : null}
        <div className="mt-3 flex items-center gap-3">
          <button onClick={create} disabled={busy || !title.trim() || !selectedMetric || Number.isNaN(Number(target))} className={btnPrimary}>
            Create goal
          </button>
          {error ? <InlineError>{error}</InlineError> : null}
        </div>
      </Panel>

      <div className="space-y-4">
        {(data?.goals ?? []).length === 0 ? (
          <EmptyState
            title="No goals yet."
            hint="Create one above, or start with a seeded data directory to get two example goals and a weekly review schedule."
          />
        ) : (
          (data?.goals ?? []).map((g) => <GoalCard key={g.id} g={g} onChanged={() => goals.refresh()} />)
        )}
      </div>
    </div>
  );
}
