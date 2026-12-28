"use client";

import { useEffect, useState } from "react";
import { Badge } from "@/components/Badge";
import { Time } from "@/components/Time";
import {
  InlineError,
  PageHeader,
  Panel,
  btnPrimary,
  btnSecondary,
  inputCls,
  selectCls,
  textareaCls,
} from "@/components/ui";
import {
  API_BASE,
  getAudit,
  getControl,
  getNewsSettings,
  getReady,
  saveNewsSettings,
  setKill,
} from "@/lib/api";
import { useResource } from "@/lib/useResource";
import type { AuditEntry, NewsSettings, ReadyInfo } from "@/lib/types";

const TZ_OPTIONS: { label: string; value: number }[] = [
  { label: "GMT / UTC — UK (default)", value: 0 },
  { label: "Europe CET (UTC+01:00)", value: 60 },
  { label: "US Eastern (UTC-05:00)", value: -300 },
  { label: "US Pacific (UTC-08:00)", value: -480 },
  { label: "India / Sri Lanka (UTC+05:30)", value: 330 },
  { label: "Singapore (UTC+08:00)", value: 480 },
  { label: "Tokyo (UTC+09:00)", value: 540 },
  { label: "Sydney (UTC+10:00)", value: 600 },
];

export default function SettingsPage() {
  const settings = useResource(getNewsSettings, ["news_settings_changed", "resync"]);
  const control = useResource(getControl, ["control_changed", "resync"]);
  const [form, setForm] = useState<NewsSettings>({
    digest_time: "08:00",
    tz_offset_minutes: 0,
    top_n: 8,
    interests: "",
  });
  const [initialized, setInitialized] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [saved, setSaved] = useState<string | null>(null);
  const [ready, setReady] = useState<ReadyInfo | null>(null);
  const [audit, setAudit] = useState<AuditEntry[]>([]);
  const [auditErr, setAuditErr] = useState<string | null>(null);

  useEffect(() => {
    if (settings.data && !initialized) {
      setForm(settings.data);
      setInitialized(true);
    }
  }, [settings.data, initialized]);

  useEffect(() => {
    getReady().then(setReady).catch(() => setReady(null));
  }, []);

  useEffect(() => {
    getAudit(20)
      .then((rows) => {
        setAudit(rows);
        setAuditErr(null);
      })
      .catch((e: unknown) => setAuditErr(e instanceof Error ? e.message : String(e)));
  }, [control.data]);

  const knownTz = TZ_OPTIONS.some((o) => o.value === form.tz_offset_minutes);
  const [customTz, setCustomTz] = useState(false);

  async function save(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setErr(null);
    setSaved(null);
    try {
      const next = await saveNewsSettings(form);
      setForm(next);
      setSaved("News settings saved.");
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function toggleKill() {
    if (!control.data) return;
    setErr(null);
    try {
      await setKill(!control.data.kill_switch);
      control.refresh();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  }

  const killOn = control.data?.kill_switch ?? false;

  return (
    <div>
      <PageHeader
        title="Settings"
        subtitle="Daily brief schedule, reader interests, and system status."
        meta={
          ready ? (
            <Badge tone={ready.ok ? "green" : "red"}>schema v{ready.schema_version}</Badge>
          ) : null
        }
      />

      {err ? <div className="mb-3"><InlineError>{err}</InlineError></div> : null}
      {saved ? (
        <div className="mb-3 rounded-lg border border-mint/30 bg-mint/10 px-3 py-2 text-xs text-mint">
          {saved}
        </div>
      ) : null}

      <div className="grid gap-6 lg:grid-cols-3">
        <div className="lg:col-span-2">
          <Panel title="Daily brief" subtitle="When and how Keeper writes your daily HTML edition.">
            <form onSubmit={save} className="space-y-4">
              <div className="grid gap-3 md:grid-cols-2">
                <label className="block">
                  <span className="mb-1 block text-xs text-mist-dim">Digest time (local)</span>
                  <input
                    className={inputCls}
                    type="time"
                    required
                    value={form.digest_time}
                    onChange={(e) => setForm((f) => ({ ...f, digest_time: e.target.value }))}
                  />
                </label>
                <label className="block">
                  <span className="mb-1 block text-xs text-mist-dim">Timezone</span>
                  <select
                    className={selectCls}
                    value={customTz || !knownTz ? "custom" : String(form.tz_offset_minutes)}
                    onChange={(e) => {
                      const v = e.target.value;
                      if (v === "custom") {
                        setCustomTz(true);
                      } else {
                        setCustomTz(false);
                        setForm((f) => ({ ...f, tz_offset_minutes: Number(v) }));
                      }
                    }}
                  >
                    {TZ_OPTIONS.map((o) => (
                      <option key={o.label} value={o.value}>
                        {o.label}
                      </option>
                    ))}
                    <option value="custom">Custom offset…</option>
                  </select>
                </label>
                {customTz || !knownTz ? (
                  <label className="block">
                    <span className="mb-1 block text-xs text-mist-dim">
                      Custom offset (minutes from UTC, -720..840)
                    </span>
                    <input
                      className={inputCls}
                      type="number"
                      min={-720}
                      max={840}
                      value={form.tz_offset_minutes}
                      onChange={(e) =>
                        setForm((f) => ({ ...f, tz_offset_minutes: Number(e.target.value) }))
                      }
                    />
                  </label>
                ) : null}
                <label className="block">
                  <span className="mb-1 block text-xs text-mist-dim">
                    Top stories ranked by the model (1–30)
                  </span>
                  <input
                    className={inputCls}
                    type="number"
                    min={1}
                    max={30}
                    value={form.top_n}
                    onChange={(e) => setForm((f) => ({ ...f, top_n: Number(e.target.value) }))}
                  />
                </label>
              </div>
              <label className="block">
                <span className="mb-1 block text-xs text-mist-dim">
                  Reader interests (guides ranking & summaries; optional)
                </span>
                <textarea
                  className={`${textareaCls} min-h-[96px]`}
                  rows={4}
                  maxLength={2000}
                  placeholder="e.g. AI research, model releases, engineering deep dives, open-source tooling"
                  value={form.interests}
                  onChange={(e) => setForm((f) => ({ ...f, interests: e.target.value }))}
                />
              </label>
              <div className="flex items-center gap-2">
                <button disabled={busy} type="submit" className={btnPrimary}>
                  {busy ? "Saving…" : "Save settings"}
                </button>
                <span className="text-xs text-mist-faint">
                  Default: 08:00 GMT (UK). The brief covers the last 24 hours and is written as a
                  standalone HTML page.
                </span>
              </div>
            </form>
          </Panel>

          <div className="mt-6">
            <Panel
              title="Audit log"
              subtitle="Recent operator/admin actions (last 20)."
              bodyClassName="p-0"
            >
              {auditErr ? (
                <p className="px-4 py-4 text-xs text-mist-faint">
                  Audit log requires the admin role ({auditErr}).
                </p>
              ) : audit.length === 0 ? (
                <p className="px-4 py-4 text-xs text-mist-faint">No audit entries yet.</p>
              ) : (
                <ul className="divide-y divide-line/60">
                  {audit.map((a) => (
                    <li key={a.id} className="flex flex-wrap items-baseline gap-x-3 gap-y-1 px-4 py-2 text-xs">
                      <Time ms={a.at} />
                      <Badge>{a.actor}</Badge>
                      <span className="font-mono text-mist">{a.action}</span>
                      <span className="text-mist-faint">{a.target}</span>
                    </li>
                  ))}
                </ul>
              )}
            </Panel>
          </div>
        </div>

        <div className="space-y-6">
          <Panel title="System">
            <dl className="space-y-2 text-sm">
              <div className="flex justify-between gap-2">
                <dt className="text-mist-dim">Provider</dt>
                <dd className="font-mono text-xs text-mist">{control.data?.provider ?? "—"}</dd>
              </div>
              <div className="flex justify-between gap-2">
                <dt className="text-mist-dim">Schema</dt>
                <dd className="font-mono text-xs text-mist">
                  {ready ? `v${ready.schema_version}` : "—"}
                </dd>
              </div>
              <div className="flex justify-between gap-2">
                <dt className="text-mist-dim">Model calls (last hour)</dt>
                <dd className="font-mono text-xs text-mist">
                  {control.data?.budgets.model_calls_last_hour ?? "—"}
                </dd>
              </div>
              <div className="flex justify-between gap-2">
                <dt className="text-mist-dim">Kill switch</dt>
                <dd>
                  <Badge tone={killOn ? "red" : "green"}>{killOn ? "engaged" : "off"}</Badge>
                </dd>
              </div>
            </dl>
            <div className="mt-4 flex flex-wrap items-center gap-2">
              <button onClick={toggleKill} className={killOn ? btnPrimary : btnSecondary}>
                {killOn ? "Release kill switch" : "Engage kill switch"}
              </button>
              <a
                href={`${API_BASE}/metrics`}
                target="_blank"
                rel="noopener noreferrer"
                className="text-xs text-accent hover:underline"
              >
                Metrics →
              </a>
              <a
                href={`${API_BASE}/healthz`}
                target="_blank"
                rel="noopener noreferrer"
                className="text-xs text-accent hover:underline"
              >
                Health →
              </a>
            </div>
            <p className="mt-3 text-xs text-mist-faint">
              The kill switch pauses polling and digest generation; the API stays up.
            </p>
          </Panel>

          <Panel title="How the brief works">
            <ul className="list-disc space-y-2 pl-4 text-xs leading-relaxed text-mist-dim">
              <li>Sources are polled deterministically — no model in the polling loop.</li>
              <li>New items are deduped by canonical URL (tracking params stripped).</li>
              <li>
                Once a day the model ranks up to {form.top_n} stories and writes blurbs into a
                strict JSON plan; Keeper renders the fixed HTML template (escaped) and saves a
                standalone file under <code className="font-mono">data/digests/</code>.
              </li>
              <li>If the model fails or returns invalid JSON, a deterministic edition is rendered instead.</li>
            </ul>
          </Panel>
        </div>
      </div>
    </div>
  );
}
