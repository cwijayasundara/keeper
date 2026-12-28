"use client";

import { useState } from "react";
import { Badge, toneForStatus } from "@/components/Badge";
import { Time } from "@/components/Time";
import {
  InlineError,
  PageHeader,
  Panel,
  btnPrimary,
  btnSecondary,
  btnSmall,
  inputCls,
  selectCls,
} from "@/components/ui";
import {
  createSource,
  deleteSource,
  getSources,
  pollSource,
  updateSource,
} from "@/lib/api";
import { useResource } from "@/lib/useResource";
import type { PollOutcome, Source, SourceInput } from "@/lib/types";

const KINDS = ["auto", "rss", "atom", "html"];

interface FormState {
  name: string;
  url: string;
  kind: string;
  category: string;
  fetch_interval_minutes: string;
  max_items: string;
  item_selector: string;
  include_pattern: string;
  enabled: boolean;
}

const EMPTY: FormState = {
  name: "",
  url: "",
  kind: "auto",
  category: "",
  fetch_interval_minutes: "60",
  max_items: "25",
  item_selector: "",
  include_pattern: "",
  enabled: true,
};

function toInput(f: FormState): SourceInput {
  const interval = Number(f.fetch_interval_minutes);
  const maxItems = Number(f.max_items);
  return {
    name: f.name.trim(),
    url: f.url.trim(),
    kind: f.kind,
    category: f.category.trim(),
    fetch_interval_minutes: Number.isFinite(interval) ? interval : 60,
    max_items: Number.isFinite(maxItems) ? maxItems : 25,
    item_selector: f.item_selector.trim(),
    include_pattern: f.include_pattern.trim(),
    enabled: f.enabled,
  };
}

export default function SourcesPage() {
  const sources = useResource(getSources, ["source_changed", "source_polled", "resync"]);
  const [form, setForm] = useState<FormState>(EMPTY);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [advanced, setAdvanced] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [polling, setPolling] = useState<string | null>(null);
  const [outcomes, setOutcomes] = useState<Record<string, PollOutcome>>({});

  const list: Source[] = sources.data?.sources ?? [];

  function set<K extends keyof FormState>(key: K, value: FormState[K]) {
    setForm((f) => ({ ...f, [key]: value }));
  }

  function resetForm() {
    setForm(EMPTY);
    setEditingId(null);
    setErr(null);
  }

  function startEdit(s: Source) {
    setEditingId(s.id);
    setAdvanced(Boolean(s.item_selector || s.include_pattern));
    setErr(null);
    setNotice(null);
    setForm({
      name: s.name,
      url: s.url,
      kind: s.kind,
      category: s.category ?? "",
      fetch_interval_minutes: String(s.fetch_interval_minutes),
      max_items: String(s.max_items),
      item_selector: s.item_selector ?? "",
      include_pattern: s.include_pattern ?? "",
      enabled: s.enabled === 1,
    });
    if (typeof window !== "undefined") window.scrollTo({ top: 0, behavior: "smooth" });
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setErr(null);
    setNotice(null);
    try {
      const input = toInput(form);
      if (editingId) {
        const updated = await updateSource(editingId, input);
        setNotice(`Saved “${updated.name}”.`);
      } else {
        const created = await createSource(input);
        setNotice(`Added “${created.name}”. It will be polled on the next tick.`);
      }
      resetForm();
      sources.refresh();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function toggle(s: Source) {
    setErr(null);
    try {
      await updateSource(s.id, { enabled: s.enabled !== 1 });
      sources.refresh();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  }

  async function poll(s: Source) {
    setPolling(s.id);
    setErr(null);
    try {
      const out = await pollSource(s.id);
      setOutcomes((prev) => ({ ...prev, [s.id]: out }));
      sources.refresh();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setPolling(null);
    }
  }

  async function remove(s: Source) {
    if (!window.confirm(`Delete source “${s.name}” and all of its stored items?`)) return;
    setErr(null);
    try {
      await deleteSource(s.id);
      if (editingId === s.id) resetForm();
      setNotice(`Deleted “${s.name}”.`);
      sources.refresh();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  }

  return (
    <div>
      <PageHeader
        title="Sources"
        subtitle="Sites Keeper watches. Feeds (RSS/Atom) are auto-discovered; plain HTML pages fall back to headline-link extraction."
        meta={<Badge tone="blue">{list.length} configured</Badge>}
      />

      {err ? <div className="mb-3"><InlineError>{err}</InlineError></div> : null}
      {sources.error ? <div className="mb-3"><InlineError>{sources.error}</InlineError></div> : null}
      {notice ? (
        <div className="mb-3 rounded-lg border border-mint/30 bg-mint/10 px-3 py-2 text-xs text-mint">
          {notice}
        </div>
      ) : null}

      <Panel
        title={editingId ? "Edit source" : "Add a source"}
        subtitle="Everything here is stored server-side and editable any time."
        action={
          editingId ? (
            <button type="button" onClick={resetForm} className={btnSmall}>
              Cancel edit
            </button>
          ) : undefined
        }
      >
        <form onSubmit={submit} className="space-y-4">
          <div className="grid gap-3 md:grid-cols-2">
            <label className="block">
              <span className="mb-1 block text-xs text-mist-dim">Name</span>
              <input
                className={inputCls}
                required
                maxLength={100}
                placeholder="Anthropic Engineering"
                value={form.name}
                onChange={(e) => set("name", e.target.value)}
              />
            </label>
            <label className="block">
              <span className="mb-1 block text-xs text-mist-dim">URL</span>
              <input
                className={inputCls}
                required
                type="url"
                placeholder="https://www.anthropic.com/engineering"
                value={form.url}
                onChange={(e) => set("url", e.target.value)}
              />
            </label>
            <label className="block">
              <span className="mb-1 block text-xs text-mist-dim">Category</span>
              <input
                className={inputCls}
                placeholder="AI"
                value={form.category}
                onChange={(e) => set("category", e.target.value)}
              />
            </label>
            <label className="block">
              <span className="mb-1 block text-xs text-mist-dim">Type</span>
              <select
                className={selectCls}
                value={form.kind}
                onChange={(e) => set("kind", e.target.value)}
              >
                {KINDS.map((k) => (
                  <option key={k} value={k}>
                    {k === "auto" ? "auto (feed first, then HTML)" : k}
                  </option>
                ))}
              </select>
            </label>
            <label className="block">
              <span className="mb-1 block text-xs text-mist-dim">Poll interval (minutes)</span>
              <input
                className={inputCls}
                type="number"
                min={5}
                max={1440}
                value={form.fetch_interval_minutes}
                onChange={(e) => set("fetch_interval_minutes", e.target.value)}
              />
            </label>
            <label className="block">
              <span className="mb-1 block text-xs text-mist-dim">Max items per poll</span>
              <input
                className={inputCls}
                type="number"
                min={1}
                max={100}
                value={form.max_items}
                onChange={(e) => set("max_items", e.target.value)}
              />
            </label>
          </div>

          <div className="flex flex-wrap items-center gap-4">
            <label className="flex items-center gap-2 text-sm text-mist-dim">
              <input
                type="checkbox"
                checked={form.enabled}
                onChange={(e) => set("enabled", e.target.checked)}
              />
              Enabled
            </label>
            <button
              type="button"
              onClick={() => setAdvanced((v) => !v)}
              className="text-xs text-accent hover:underline"
            >
              {advanced ? "Hide" : "Show"} advanced (HTML selector / URL filter)
            </button>
          </div>

          {advanced ? (
            <div className="grid gap-3 md:grid-cols-2">
              <label className="block">
                <span className="mb-1 block text-xs text-mist-dim">CSS selector (HTML pages)</span>
                <input
                  className={inputCls}
                  placeholder="article, main .post"
                  maxLength={200}
                  value={form.item_selector}
                  onChange={(e) => set("item_selector", e.target.value)}
                />
              </label>
              <label className="block">
                <span className="mb-1 block text-xs text-mist-dim">URL must contain (optional)</span>
                <input
                  className={inputCls}
                  placeholder="/news/"
                  maxLength={200}
                  value={form.include_pattern}
                  onChange={(e) => set("include_pattern", e.target.value)}
                />
              </label>
            </div>
          ) : null}

          <div className="flex items-center gap-2">
            <button disabled={busy} type="submit" className={btnPrimary}>
              {busy ? "Saving…" : editingId ? "Save changes" : "Add source"}
            </button>
            {editingId ? (
              <span className="font-mono text-xs text-mist-faint">editing {editingId}</span>
            ) : null}
          </div>
        </form>
      </Panel>

      <div className="mt-6 space-y-3">
        {list.length === 0 && !sources.loading ? (
          <Panel>
            <p className="text-sm text-mist-dim">
              No sources yet. Add an RSS/Atom feed or an HTML news page above — Keeper polls it on
              schedule and extracts new items.
            </p>
          </Panel>
        ) : null}
        {list.map((s) => {
          const out = outcomes[s.id];
          return (
            <Panel key={s.id} bodyClassName="p-4">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <h2 className="text-base font-semibold text-mist">{s.name}</h2>
                    {s.category ? <Badge tone="blue">{s.category}</Badge> : null}
                    <Badge>{s.kind}</Badge>
                    <Badge tone={toneForStatus(s.last_status)}>{s.last_status}</Badge>
                    {s.enabled !== 1 ? <Badge tone="gray">paused</Badge> : null}
                    {s.seeded === 1 ? <Badge>seeded</Badge> : null}
                  </div>
                  <a
                    href={s.url}
                    target="_blank"
                    rel="noopener noreferrer"
                    className="mt-1 block break-all text-xs text-mist-dim hover:text-accent hover:underline"
                  >
                    {s.url}
                  </a>
                  {s.feed_url ? (
                    <p className="mt-0.5 break-all text-[11px] text-mist-faint">
                      feed: {s.feed_url}
                    </p>
                  ) : null}
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <button
                    disabled={polling === s.id}
                    onClick={() => poll(s)}
                    className={btnSmall}
                  >
                    {polling === s.id ? "Polling…" : "Poll now"}
                  </button>
                  <button onClick={() => startEdit(s)} className={btnSmall}>
                    Edit
                  </button>
                  <button onClick={() => toggle(s)} className={btnSmall}>
                    {s.enabled === 1 ? "Pause" : "Enable"}
                  </button>
                  <button
                    onClick={() => remove(s)}
                    className={`${btnSmall} text-rose hover:text-rose`}
                  >
                    Delete
                  </button>
                </div>
              </div>

              <div className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-mist-dim">
                <span>
                  <span className="text-mist">{s.item_count}</span> items
                </span>
                <span>
                  <span className="text-mist">{s.unread}</span> unread
                </span>
                <span>
                  <span className="text-mist">{s.new_24h}</span> new in 24h
                </span>
                <span>
                  every {s.fetch_interval_minutes}m · max {s.max_items}
                </span>
                <span className="flex items-center gap-1">
                  last polled <Time ms={s.last_polled_at} />
                </span>
                {s.item_selector ? (
                  <span className="font-mono">selector: {s.item_selector}</span>
                ) : null}
                {s.include_pattern ? (
                  <span className="font-mono">must contain: {s.include_pattern}</span>
                ) : null}
              </div>

              {s.last_error ? (
                <p className="mt-2 rounded-md border border-rose/30 bg-rose/10 px-2.5 py-1.5 text-xs text-rose">
                  {s.last_error}
                </p>
              ) : null}
              {out ? (
                <p
                  className={`mt-2 rounded-md border px-2.5 py-1.5 text-xs ${
                    out.status === "ok"
                      ? "border-mint/30 bg-mint/10 text-mint"
                      : "border-rose/30 bg-rose/10 text-rose"
                  }`}
                >
                  {out.status === "ok"
                    ? `Polled now: ${out.new_items} new item${out.new_items === 1 ? "" : "s"}.`
                    : `Poll failed: ${out.error ?? "unknown error"}`}
                </p>
              ) : null}
            </Panel>
          );
        })}
      </div>
    </div>
  );
}
