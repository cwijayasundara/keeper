"use client";

import { useEffect, useState } from "react";
import { Badge } from "@/components/Badge";
import { Json } from "@/components/Json";
import { Time } from "@/components/Time";
import {
  InlineError,
  PageHeader,
  Panel,
  btnDanger,
  btnPrimary,
  btnSecondary,
  btnSuccess,
  monoInputCls,
} from "@/components/ui";
import { getControl, getEvals, getMetrics, setClock, setKill } from "@/lib/api";
import { useResource } from "@/lib/useResource";

const CONTROL_KINDS = ["control_changed", "run_finished", "outbox_delivered", "outbox_feedback", "event_enqueued"];
const METRIC_KINDS = [
  "run_finished",
  "outbox_delivered",
  "approval_created",
  "approval_decided",
  "event_enqueued",
  "timer_changed",
  "control_changed",
  "outbox_feedback",
];

const STAT_ORDER: Array<[keyof NonNullable<ReturnType<typeof useMetricsData>>, string, string]> = [
  ["runs_total", "runs total", "text-mist"],
  ["runs_messaged", "messaged", "text-accent"],
  ["runs_quiet", "quiet", "text-mint"],
  ["runs_deferred", "deferred", "text-accent"],
  ["runs_failed", "failed", "text-rose"],
  ["runs_aborted", "aborted", "text-rose"],
  ["messages_delivered", "delivered", "text-sky"],
  ["approvals_pending", "approvals pending", "text-accent"],
  ["approvals_decided", "approvals decided", "text-mint"],
  ["events_pending", "events pending", "text-sky"],
  ["events_failed", "events failed", "text-rose"],
  ["timers_active", "timers active", "text-violet"],
];

type MetricsShape = {
  runs_total: number; runs_messaged: number; runs_quiet: number; runs_deferred: number;
  runs_failed: number; runs_aborted: number; messages_delivered: number; approvals_pending: number;
  approvals_decided: number; events_pending: number; events_failed: number; timers_active: number;
};
function useMetricsData(): MetricsShape | null {
  return null;
}

export default function ControlPage() {
  const control = useResource(getControl, CONTROL_KINDS);
  const metrics = useResource(getMetrics, METRIC_KINDS);
  const evals = useResource(getEvals, METRIC_KINDS);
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
  const ev = evals.data;
  const pct = (x: number | undefined) => (x === undefined ? "—" : `${Math.round(x * 1000) / 10}%`);

  return (
    <div>
      <PageHeader
        title="Control"
        subtitle="Simulated clock, kill switch, governance policy, and live counters."
        meta={
          <>
            <Badge tone={ctl?.provider === "fireworks" ? "amber" : "blue"}>
              provider {ctl?.provider ?? "—"}
            </Badge>
            <Badge tone={ctl?.kill_switch ? "red" : "green"}>
              {ctl?.kill_switch ? "kill switch engaged" : "kill switch off"}
            </Badge>
          </>
        }
      />
      {error ? <div className="mb-4"><InlineError>{error}</InlineError></div> : null}

      <div className="mb-5 grid gap-5 lg:grid-cols-2">
        <Panel title="Simulated clock" subtitle="all timers and timestamps use this clock" bodyClassName="p-4">
          <div className="mb-4 flex items-baseline gap-3">
            <span className="font-mono text-2xl tracking-tight text-mist">
              <Time ms={ctl?.clock.now_ms} />
            </span>
            <Badge tone="blue">×{ctl?.clock.scale ?? "—"}</Badge>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <div className="w-28">
              <input value={scale} onChange={(e) => setScale(e.target.value)} className={monoInputCls} />
            </div>
            <button
              onClick={() => clock({ scale: Number(scale) })}
              disabled={busy || Number.isNaN(Number(scale)) || scale.trim() === ""}
              className={btnPrimary}
            >
              Apply scale
            </button>
            <button onClick={() => clock({ advance_ms: 60_000 })} disabled={busy} className={btnSecondary}>
              +1 min
            </button>
            <button onClick={() => clock({ advance_ms: 3_600_000 })} disabled={busy} className={btnSecondary}>
              +1 h
            </button>
            <button onClick={() => clock({ advance_ms: 86_400_000 })} disabled={busy} className={btnSecondary}>
              +1 day
            </button>
          </div>
          <p className="mt-3 text-xs text-mist-faint">
            Scale 1 = real time; 60 = one simulated minute per real second; 0 = frozen (step manually).
          </p>
        </Panel>

        <Panel title="Kill switch" subtitle="halts claiming, aborts in-flight runs, queues resume events" bodyClassName="p-4">
          <div className="flex items-center gap-4">
            <div
              className={`flex h-14 w-14 items-center justify-center rounded-full border-2 text-2xl ${
                ctl?.kill_switch
                  ? "border-rose bg-rose/15 text-rose shadow-[0_0_30px_-6px_rgba(255,107,122,0.7)]"
                  : "border-mint/50 bg-mint/10 text-mint"
              }`}
            >
              {ctl?.kill_switch ? "■" : "▶"}
            </div>
            <div>
              <div className="text-sm font-medium text-mist">
                {ctl?.kill_switch ? "Agent halted" : "Agent accepting work"}
              </div>
              <p className="mt-0.5 text-xs text-mist-faint">
                {ctl?.kill_switch
                  ? "Release to let the queued resume event continue from persisted history."
                  : "Engage to freeze the worker immediately. State stays in SQLite."}
              </p>
            </div>
            <button
              onClick={() => toggleKill(!ctl?.kill_switch)}
              disabled={busy || !ctl}
              className={`ml-auto ${ctl?.kill_switch ? btnSuccess : btnDanger}`}
            >
              {ctl?.kill_switch ? "Release" : "Engage"}
            </button>
          </div>
        </Panel>

        <Panel title="Provider & budgets" bodyClassName="p-4">
          <dl className="grid grid-cols-2 gap-y-3 text-sm">
            <dt className="text-mist-faint">Provider</dt>
            <dd className="text-right font-mono text-xs text-mist">{ctl?.provider ?? "—"}</dd>
            <dt className="text-mist-faint">Model calls / hour</dt>
            <dd className="text-right font-mono text-xs text-mist">
              {ctl?.budgets.model_calls_last_hour ?? "—"} / {policy?.budgets?.max_model_calls_per_hour ?? "—"}
            </dd>
            <dt className="text-mist-faint">Max steps per run</dt>
            <dd className="text-right font-mono text-xs text-mist">{policy?.budgets?.max_steps_per_run ?? "—"}</dd>
          </dl>
          <div className="mt-4 h-1.5 overflow-hidden rounded-full bg-ink-800">
            <div
              className="h-full rounded-full bg-gradient-to-r from-accent to-rose"
              style={{
                width: `${Math.min(
                  100,
                  ((ctl?.budgets.model_calls_last_hour ?? 0) /
                    Math.max(1, policy?.budgets?.max_model_calls_per_hour ?? 1)) *
                    100,
                )}%`,
              }}
            />
          </div>
        </Panel>

        <Panel title="Policy" subtitle="policy.toml — enforced in code, not prompt" bodyClassName="p-4">
          <Json value={ctl?.policy ?? null} collapsible summary="view policy" />
        </Panel>
      </div>

      <h2 className="mb-3 text-[11px] font-semibold uppercase tracking-[0.18em] text-mist-faint">Quality &amp; outcomes (online evals)</h2>
      <div className="mb-6 grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-6">
        <div className="rounded-xl border border-line/80 bg-ink-900/70 p-4 backdrop-blur-sm">
          <div className="text-[11px] uppercase tracking-wider text-mist-faint">runs · messaged / quiet</div>
          <div className="mt-1 font-mono text-lg text-mist">{ev ? `${ev.runs.messaged} / ${ev.runs.quiet}` : "—"}</div>
          <div className="text-[11px] text-mist-faint">{ev ? `${ev.runs.total} total · avg ${ev.runs.avg_model_calls.toFixed(2)} calls/run` : ""}</div>
        </div>
        <div className="rounded-xl border border-line/80 bg-ink-900/70 p-4 backdrop-blur-sm">
          <div className="text-[11px] uppercase tracking-wider text-mist-faint">tool error rate</div>
          <div className={`mt-1 font-mono text-lg ${ev && ev.tools.error_rate > 0 ? "text-rose" : "text-mint"}`}>{pct(ev?.tools.error_rate)}</div>
          <div className="text-[11px] text-mist-faint">{ev ? `${ev.tools.errors} errors · ${ev.tools.denied} denied of ${ev.tools.calls} calls` : ""}</div>
        </div>
        <div className="rounded-xl border border-line/80 bg-ink-900/70 p-4 backdrop-blur-sm">
          <div className="text-[11px] uppercase tracking-wider text-mist-faint">engagement (acted on)</div>
          <div className={`mt-1 font-mono text-lg ${ev && ev.feedback.acted_on_ratio >= 0.5 ? "text-mint" : "text-accent"}`}>{pct(ev?.feedback.acted_on_ratio)}</div>
          <div className="text-[11px] text-mist-faint">{ev ? `${ev.feedback.acted} acted · ${ev.feedback.dismissed} dismissed · ${ev.feedback.unrated} unrated` : ""}</div>
        </div>
        <div className="rounded-xl border border-line/80 bg-ink-900/70 p-4 backdrop-blur-sm">
          <div className="text-[11px] uppercase tracking-wider text-mist-faint">approval rate</div>
          <div className="mt-1 font-mono text-lg text-mist">{pct(ev?.approvals.approval_rate)}</div>
          <div className="text-[11px] text-mist-faint">{ev ? `${ev.approvals.approved} approved · ${ev.approvals.denied} denied · ${ev.approvals.pending} pending` : ""}</div>
        </div>
        <div className="rounded-xl border border-line/80 bg-ink-900/70 p-4 backdrop-blur-sm">
          <div className="text-[11px] uppercase tracking-wider text-mist-faint">goals on track</div>
          <div className="mt-1 font-mono text-lg text-violet">{ev ? `${ev.goals.on_track} / ${ev.goals.active}` : "—"}</div>
          <div className="text-[11px] text-mist-faint">{ev ? `${ev.goals.off_track} off track` : ""}</div>
        </div>
        <div className="rounded-xl border border-line/80 bg-ink-900/70 p-4 backdrop-blur-sm">
          <div className="text-[11px] uppercase tracking-wider text-mist-faint">cost (USD)</div>
          <div className="mt-1 font-mono text-lg text-mist">{ev ? `$${ev.cost.usd_total.toFixed(4)}` : "—"}</div>
          <div className="text-[11px] text-mist-faint">{ev ? `${ev.cost.usd_per_run.toFixed(5)}/run · ${(ev.cost.input_tokens + ev.cost.output_tokens).toLocaleString()} tokens` : ""}</div>
        </div>
      </div>
      <h2 className="mb-3 text-[11px] font-semibold uppercase tracking-[0.18em] text-mist-faint">Metrics</h2>
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-4">
        {m
          ? STAT_ORDER.map(([key, label, tone]) => (
              <div key={key} className="rounded-xl border border-line/80 bg-ink-900/70 p-4 backdrop-blur-sm">
                <div className="text-[11px] uppercase tracking-wider text-mist-faint">{label}</div>
                <div className={`mt-1 font-mono text-2xl ${tone}`}>{m[key]}</div>
              </div>
            ))
          : null}
      </div>
      <p className="mt-4 text-xs text-mist-faint">
        Use <span className="text-mist-dim">+1 h</span> to trigger the seeded heartbeat and{" "}
        <span className="text-mist-dim">+1 day</span> for the nightly dream, then check Runs.
      </p>
    </div>
  );
}
