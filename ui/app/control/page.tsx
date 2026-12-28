"use client";

import { useEffect, useState } from "react";
import { Badge } from "@/components/Badge";
import { Json } from "@/components/Json";
import { PageHeader } from "@/components/PageHeader";
import { Time } from "@/components/Time";
import { getControl, getMetrics, setClock, setKill } from "@/lib/api";
import { useResource } from "@/lib/useResource";

const CONTROL_KINDS = ["control_changed", "run_finished", "outbox_delivered", "event_enqueued"];
const METRIC_KINDS = [
  "run_finished",
  "outbox_delivered",
  "approval_created",
  "approval_decided",
  "event_enqueued",
  "timer_changed",
  "control_changed",
];

export default function ControlPage() {
  const control = useResource(getControl, CONTROL_KINDS);
  const metrics = useResource(getMetrics, METRIC_KINDS);
  const [scale, setScale] = useState("1");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (control.data) setScale(String(control.data.clock.scale));
  }, [control.data]);

  async function clock(input: { scale?: number; advance_ms?: number }) {
    setBusy(true);
    setError(null);
    try {
      await setClock(input);
      control.refresh();
      metrics.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function toggleKill(enabled: boolean) {
    setBusy(true);
    setError(null);
    try {
      await setKill(enabled);
      control.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  const ctl = control.data;
  const policy = ctl?.policy as
    | { budgets?: { max_model_calls_per_hour?: number; max_steps_per_run?: number } }
    | undefined;
  const m = metrics.data;

  return (
    <div>
      <PageHeader
        title="Control"
        subtitle="Simulated clock, kill switch, budgets, provider, and counters."
      />
      {error ? <p className="mb-3 text-sm text-red-600">{error}</p> : null}
      <div className="mb-4 grid gap-4 md:grid-cols-2">
        <section className="rounded-lg border border-zinc-200 bg-white p-3">
          <h2 className="mb-2 text-sm font-semibold">Clock</h2>
          <div className="mb-2 flex items-center gap-2 text-sm">
            <span className="text-zinc-500">now</span>
            <Time ms={ctl?.clock.now_ms} />
            <span className="text-zinc-500">scale</span>
            <Badge tone="blue">×{ctl?.clock.scale ?? "—"}</Badge>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <input value={scale} onChange={(e) => setScale(e.target.value)} className="w-24 rounded border border-zinc-300 px-2 py-1 font-mono text-sm" />
            <button onClick={() => clock({ scale: Number(scale) })} disabled={busy || Number.isNaN(Number(scale))} className="rounded bg-zinc-900 px-3 py-1 text-sm text-white disabled:opacity-40">
              Apply scale
            </button>
            <button onClick={() => clock({ advance_ms: 60_000 })} disabled={busy} className="rounded border border-zinc-300 px-3 py-1 text-sm hover:bg-zinc-50">+1 min</button>
            <button onClick={() => clock({ advance_ms: 3_600_000 })} disabled={busy} className="rounded border border-zinc-300 px-3 py-1 text-sm hover:bg-zinc-50">+1 h</button>
          </div>
        </section>

        <section className="rounded-lg border border-zinc-200 bg-white p-3">
          <h2 className="mb-2 text-sm font-semibold">Kill switch</h2>
          <div className="flex items-center gap-3">
            <Badge tone={ctl?.kill_switch ? "red" : "green"}>{ctl?.kill_switch ? "ENGAGED" : "off"}</Badge>
            <button
              onClick={() => toggleKill(!ctl?.kill_switch)}
              disabled={busy || !ctl}
              className={`rounded px-3 py-1 text-sm text-white disabled:opacity-40 ${ctl?.kill_switch ? "bg-emerald-600 hover:bg-emerald-700" : "bg-red-600 hover:bg-red-700"}`}
            >
              {ctl?.kill_switch ? "Release kill switch" : "Engage kill switch"}
            </button>
          </div>
          <p className="mt-2 text-xs text-zinc-500">
            Engaged: the worker claims nothing and in-flight runs abort, enqueueing a resume event.
          </p>
        </section>

        <section className="rounded-lg border border-zinc-200 bg-white p-3">
          <h2 className="mb-2 text-sm font-semibold">Provider & budgets</h2>
          <dl className="grid grid-cols-2 gap-y-1 text-sm">
            <dt className="text-zinc-500">Provider</dt>
            <dd className="font-mono text-xs">{ctl?.provider ?? "—"}</dd>
            <dt className="text-zinc-500">Model calls last hour</dt>
            <dd className="font-mono text-xs">{ctl?.budgets.model_calls_last_hour ?? "—"} / {policy?.budgets?.max_model_calls_per_hour ?? "—"}</dd>
            <dt className="text-zinc-500">Max steps per run</dt>
            <dd className="font-mono text-xs">{policy?.budgets?.max_steps_per_run ?? "—"}</dd>
          </dl>
        </section>

        <section className="rounded-lg border border-zinc-200 bg-white p-3">
          <h2 className="mb-2 text-sm font-semibold">Policy (read-only)</h2>
          <Json value={ctl?.policy ?? null} collapsible summary="policy.toml" />
        </section>
      </div>

      <section>
        <h2 className="mb-2 text-sm font-semibold">Metrics</h2>
        <div className="grid grid-cols-2 gap-2 sm:grid-cols-3 md:grid-cols-4">
          {m
            ? (
                [
                  ["runs_total", m.runs_total],
                  ["runs_messaged", m.runs_messaged],
                  ["runs_quiet", m.runs_quiet],
                  ["runs_deferred", m.runs_deferred],
                  ["runs_failed", m.runs_failed],
                  ["runs_aborted", m.runs_aborted],
                  ["messages_delivered", m.messages_delivered],
                  ["approvals_pending", m.approvals_pending],
                  ["approvals_decided", m.approvals_decided],
                  ["events_pending", m.events_pending],
                  ["events_failed", m.events_failed],
                  ["timers_active", m.timers_active],
                ] as Array<[string, number]>
              ).map(([label, value]) => (
                <div key={label} className="rounded-lg border border-zinc-200 bg-white p-3">
                  <div className="text-xs text-zinc-500">{label}</div>
                  <div className="font-mono text-lg">{value}</div>
                </div>
              ))
            : null}
        </div>
      </section>
    </div>
  );
}
