"use client";

import { useEffect, useState } from "react";
import { Badge } from "@/components/Badge";
import { Time } from "@/components/Time";
import { IconExternal } from "@/components/Icons";
import {
  InlineError,
  Notice,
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
  friendlyError,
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
  const settings = useResource(getNewsSettings, ["news_settings_changed", "resync"], [], "settings");
  const control = useResource(getControl, ["control_changed", "resync"], [], "control");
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
  const [customTz, setCustomTz] = useState(false);

  useEffect(() => {
    if (settings.data && !initialized) {
      setForm(settings.data);
      setInitialized(true);
    }
  }, [settings.data, initialized]);

  useEffect(() => {
    getReady()
      .then(setReady)
      .catch(() => setReady(null));
  }, []);

  useEffect(() => {
    getAudit(20)
      .then((rows) => {
        setAudit(rows);
        setAuditErr(null);
      })
      .catch((e: unknown) => setAuditErr(friendlyError(e)));
  }, [control.data]);

  const knownTz = TZ_OPTIONS.some((o) => o.value === form.tz_offset_minutes);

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
      setErr(friendlyError(e));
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
      setErr(friendlyError(e));
    }
  }

  const killOn = control.data?.kill_switch ?? false;

  return (
    <div className="rise">
      <PageHeader
        eyebrow="Preferences"
        title="Settings"
        subtitle="Daily brief schedule, reader interests and system status."
        meta={ready ? <Badge tone={ready.ok ? "green" : "red"} dot>schema v{ready.schema_version}</Badge> : null}
      />

      {err ? (
        <div className="mb-4">
          <InlineError>{err}</InlineError>
        </div>
      ) : null}
      {saved ? (
        <div className="mb-4">
          <Notice>{saved}</Notice>
        </div>
      ) : null}

      <div className="grid gap-6 lg:grid-cols-[minmax(0,1fr)_320px]">
        <div className="space-y-6">
          <Panel
            eyebrow="Daily Brief"
            title="Schedule & editorial focus"
            subtitle="When Keeper compiles your HTML edition and what it should prioritize."
          >
            <form onSubmit={save} className="space-y-4">
              <div className="grid gap-4 sm:grid-cols-2">
                <label className="block">
                  <span className="mb-1.5 block text-xs font-medium text-ink-2">
                    Digest time (local)
                  </span>
                  <input
                    className={inputCls}
                    type="time"
                    required
                    value={form.digest_time}
                    onChange={(e) => setForm((f) => ({ ...f, digest_time: e.target.value }))}
                  />
                </label>
                <label className="block">
                  <span className="mb-1.5 block text-xs font-medium text-ink-2">Timezone</span>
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
                    <span className="mb-1.5 block text-xs font-medium text-ink-2">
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
                  <span className="mb-1.5 block text-xs font-medium text-ink-2">
                    Top stories ranked (1–30)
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
                <span className="mb-1.5 block text-xs font-medium text-ink-2">
                  Reader interests <span className="font-normal text-faint">(guides ranking)</span>
                </span>
                <textarea
                  className={`${textareaCls} min-h-[108px]`}
                  rows={4}
                  maxLength={2000}
                  placeholder="e.g. AI research, model releases, engineering deep dives, open-source tooling"
                  value={form.interests}
                  onChange={(e) => setForm((f) => ({ ...f, interests: e.target.value }))}
                />
              </label>
              <div className="flex flex-wrap items-center gap-3 border-t border-line pt-4">
                <button disabled={busy} type="submit" className={btnPrimary}>
                  {busy ? "Saving…" : "Save settings"}
                </button>
                <span className="text-xs leading-relaxed text-muted">
                  Default 08:00 GMT (UK). The brief covers the last 24 hours and is saved as a
                  standalone HTML page.
                </span>
              </div>
            </form>
          </Panel>

          <Panel
            eyebrow="Activity"
            title="Audit log"
            subtitle="Recent operator and admin actions (last 20)."
            bodyClassName="p-0"
          >
            {auditErr ? (
              <p className="px-5 py-5 text-xs leading-relaxed text-muted">
                Audit log requires the admin role ({auditErr}).
              </p>
            ) : audit.length === 0 ? (
              <p className="px-5 py-5 text-xs text-muted">No audit entries yet.</p>
            ) : (
              <ul className="divide-y divide-line">
                {audit.map((a) => (
                  <li
                    key={a.id}
                    className="flex flex-wrap items-baseline gap-x-3 gap-y-1 px-5 py-2.5 text-xs"
                  >
                    <Time ms={a.at} />
                    <Badge>{a.actor}</Badge>
                    <span className="font-mono text-ink">{a.action}</span>
                    <span className="truncate text-muted">{a.target}</span>
                  </li>
                ))}
              </ul>
            )}
          </Panel>
        </div>

        <div className="space-y-6">
          <Panel eyebrow="System" title="Status">
            <dl className="divide-y divide-line text-sm">
              <div className="flex items-center justify-between gap-2 py-2.5">
                <dt className="text-xs text-muted">Provider</dt>
                <dd className="font-mono text-xs text-ink">{control.data?.provider ?? "—"}</dd>
              </div>
              <div className="flex items-center justify-between gap-2 py-2.5">
                <dt className="text-xs text-muted">Schema</dt>
                <dd className="font-mono text-xs text-ink">
                  {ready ? `v${ready.schema_version}` : "—"}
                </dd>
              </div>
              <div className="flex items-center justify-between gap-2 py-2.5">
                <dt className="text-xs text-muted">Model calls (last hour)</dt>
                <dd className="font-mono text-xs text-ink">
                  {control.data?.budgets.model_calls_last_hour ?? "—"}
                </dd>
              </div>
              <div className="flex items-center justify-between gap-2 py-2.5">
                <dt className="text-xs text-muted">Kill switch</dt>
                <dd>
                  <Badge tone={killOn ? "red" : "green"} dot>
                    {killOn ? "engaged" : "off"}
                  </Badge>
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
                className="inline-flex items-center gap-1 text-xs font-medium text-blue hover:underline"
              >
                Metrics <IconExternal size={12} />
              </a>
              <a
                href={`${API_BASE}/healthz`}
                target="_blank"
                rel="noopener noreferrer"
                className="inline-flex items-center gap-1 text-xs font-medium text-blue hover:underline"
              >
                Health <IconExternal size={12} />
              </a>
            </div>
            <p className="mt-3 text-xs leading-relaxed text-muted">
              The kill switch pauses polling and digest generation; the API stays available.
            </p>
          </Panel>

          <Panel eyebrow="How it works" title="From sources to brief">
            <ol className="space-y-3 text-xs leading-relaxed text-muted">
              {[
                "Sources are polled deterministically — no model runs in the polling loop.",
                "New items are deduplicated by canonical URL with tracking parameters stripped.",
                `Once a day the model ranks up to ${form.top_n} stories into a strict JSON plan; Keeper renders the fixed HTML template and saves it under data/digests/.`,
                "If the model fails or returns invalid JSON, a deterministic fallback edition is rendered instead.",
              ].map((t, i) => (
                <li key={i} className="flex gap-2.5">
                  <span className="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center rounded-full bg-accent-soft font-mono text-[9px] font-bold text-accent">
                    {i + 1}
                  </span>
                  <span>{t}</span>
                </li>
              ))}
            </ol>
          </Panel>
        </div>
      </div>
    </div>
  );
}
