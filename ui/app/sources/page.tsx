"use client";

import { useRef, useState } from "react";
import { Badge } from "@/components/Badge";
import { Time } from "@/components/Time";
import {
  IconChevronDown,
  IconEdit,
  IconExternal,
  IconPause,
  IconPlay,
  IconPlus,
  IconRefresh,
  IconTrash,
} from "@/components/Icons";
import {
  InlineError,
  Monogram,
  Notice,
  PageHeader,
  Panel,
  btnPrimary,
  btnSmall,
  inputCls,
  selectCls,
} from "@/components/ui";
import {
  createSource,
  deleteSource,
  friendlyError,
  getSources,
  pollSource,
  updateSource,
} from "@/lib/api";
import { useResource } from "@/lib/useResource";
import type { PollOutcome, Source, SourceInput } from "@/lib/types";

const KINDS = ["auto", "rss", "atom", "html", "x", "bluesky", "hn"];
const HANDLE_KINDS = new Set(["x", "bluesky", "hn"]);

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

function StatusPill({ s }: { s: Source }) {
  if (s.enabled !== 1) return <Badge tone="gray" dot>paused</Badge>;
  if (s.last_status === "ok") return <Badge tone="green" dot>ok</Badge>;
  if (s.last_status === "error") return <Badge tone="red" dot>error</Badge>;
  return <Badge tone="gray" dot>not polled</Badge>;
}

export default function SourcesPage() {
  const sources = useResource(getSources, ["source_changed", "source_polled", "resync"], [], "sources");
  const formRef = useRef<HTMLDivElement | null>(null);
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
    formRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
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
        setNotice(`Saved changes to “${updated.name}”.`);
      } else {
        const created = await createSource(input);
        setNotice(`“${created.name}” added — Keeper will poll it on the next pass.`);
      }
      resetForm();
      sources.refresh();
    } catch (e) {
      setErr(friendlyError(e));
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
      setErr(friendlyError(e));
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
      setErr(friendlyError(e));
    } finally {
      setPolling(null);
    }
  }

  async function remove(s: Source) {
    if (!window.confirm(`Delete source “${s.name}” and all of its stored items?`)) return;
    setErr(null);
    setNotice(null);
    try {
      await deleteSource(s.id);
      if (editingId === s.id) resetForm();
      setNotice(`Deleted “${s.name}”.`);
      sources.refresh();
    } catch (e) {
      setErr(friendlyError(e));
    }
  }

  return (
    <div className="rise">
      <PageHeader
        eyebrow="Watchlist"
        title="Sources"
        subtitle="The sites Keeper monitors. RSS and Atom feeds are discovered automatically; plain HTML pages fall back to headline extraction."
        meta={<Badge tone="gray">{list.length} configured</Badge>}
      />

      {err ? (
        <div className="mb-4">
          <InlineError>{err}</InlineError>
        </div>
      ) : null}
      {sources.error ? (
        <div className="mb-4">
          <InlineError>{sources.error}</InlineError>
        </div>
      ) : null}
      {notice ? (
        <div className="mb-4">
          <Notice>{notice}</Notice>
        </div>
      ) : null}

      <div className="grid gap-6 lg:grid-cols-[minmax(0,1fr)_360px]">
        <div className="order-2 space-y-4 lg:order-1">
          {sources.loading && !sources.data ? (
            <div className="space-y-3">
              {[0, 1, 2].map((i) => (
                <div key={i} className="h-[104px] rounded-2xl border border-line bg-surface skeleton" />
              ))}
            </div>
          ) : list.length === 0 ? (
            <Panel bodyClassName="p-5">
              <p className="text-sm text-muted">
                No sources yet. Add an RSS/Atom feed or an HTML news page using the form — Keeper
                polls it on schedule and extracts new items.
              </p>
            </Panel>
          ) : (
            list.map((s) => {
              const out = outcomes[s.id];
              return (
                <article
                  key={s.id}
                  className="rounded-2xl border border-line bg-surface p-4 shadow-card transition-shadow hover:shadow-lift sm:p-5"
                >
                  <div className="flex flex-wrap items-start gap-4">
                    <Monogram name={s.name} size="lg" />
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <h2 className="text-[15px] font-semibold tracking-[-0.01em] text-ink">
                          {s.name}
                        </h2>
                        <StatusPill s={s} />
                        <Badge>{s.kind}</Badge>
                        {s.category ? <Badge tone="blue">{s.category}</Badge> : null}
                        {s.seeded === 1 ? <Badge tone="gray">seeded</Badge> : null}
                      </div>
                      <a
                        href={s.url}
                        target="_blank"
                        rel="noopener noreferrer"
                        className="mt-1 inline-flex max-w-full items-center gap-1 break-all text-xs text-muted hover:text-blue hover:underline"
                      >
                        <span className="truncate">{s.url}</span>
                        <IconExternal size={12} className="shrink-0" />
                      </a>
                      {s.feed_url ? (
                        <p className="mt-0.5 break-all text-[11px] text-faint">
                          Feed: <span className="font-mono">{s.feed_url}</span>
                        </p>
                      ) : null}
                    </div>
                    <div className="flex shrink-0 items-center gap-1">
                      <button
                        disabled={polling === s.id || s.enabled !== 1}
                        onClick={() => poll(s)}
                        className={btnSmall}
                        title={
                          s.enabled !== 1
                            ? "Enable the source to poll it"
                            : "Poll this source now"
                        }
                      >
                        <IconRefresh size={13} className={polling === s.id ? "animate-spin" : ""} />
                        {polling === s.id ? "Polling…" : "Poll now"}
                      </button>
                      <button onClick={() => startEdit(s)} className={btnSmall} title="Edit source">
                        <IconEdit size={13} /> Edit
                      </button>
                      <button onClick={() => toggle(s)} className={btnSmall} title="Pause or enable">
                        {s.enabled === 1 ? (
                          <>
                            <IconPause size={13} /> Pause
                          </>
                        ) : (
                          <>
                            <IconPlay size={13} /> Enable
                          </>
                        )}
                      </button>
                      <button
                        onClick={() => remove(s)}
                        className="inline-flex h-8 w-8 items-center justify-center rounded-full text-muted transition hover:bg-red-soft hover:text-red"
                        title="Delete source"
                        aria-label={`Delete ${s.name}`}
                      >
                        <IconTrash size={15} />
                      </button>
                    </div>
                  </div>

                  <div className="mt-3.5 flex flex-wrap items-center gap-x-5 gap-y-1.5 border-t border-line pt-3.5 text-xs text-muted">
                    <span>
                      <span className="font-semibold text-ink">{s.item_count}</span> items
                    </span>
                    <span>
                      <span className="font-semibold text-ink">{s.unread}</span> unread
                    </span>
                    <span>
                      <span className="font-semibold text-accent">{s.new_24h}</span> new · 24h
                    </span>
                    <span>
                      every {s.fetch_interval_minutes}m · max {s.max_items}
                    </span>
                    <span className="inline-flex items-center gap-1.5">
                      polled <Time ms={s.last_polled_at} />
                    </span>
                    {s.item_selector ? (
                      <span className="font-mono text-[11px]">selector: {s.item_selector}</span>
                    ) : null}
                    {s.include_pattern ? (
                      <span className="font-mono text-[11px]">contains: {s.include_pattern}</span>
                    ) : null}
                  </div>

                  {s.last_error && s.enabled === 1 ? (
                    <p className="mt-3 rounded-xl border border-red/20 bg-red-soft px-3 py-2 text-xs leading-relaxed text-red">
                      {s.last_error}
                    </p>
                  ) : null}
                  {out ? (
                    <p
                      className={`mt-3 rounded-xl border px-3 py-2 text-xs leading-relaxed ${
                        out.status === "ok"
                          ? "border-green/20 bg-green-soft text-green"
                          : "border-red/20 bg-red-soft text-red"
                      }`}
                    >
                      {out.status === "ok"
                        ? `Polled now: ${out.new_items} new item${out.new_items === 1 ? "" : "s"}.`
                        : `Poll failed: ${out.error ?? "unknown error"}`}
                    </p>
                  ) : null}
                </article>
              );
            })
          )}
        </div>

        <div ref={formRef} className="order-1 lg:order-2 lg:sticky lg:top-6 lg:self-start">
          <Panel
            eyebrow={editingId ? "Editing" : "Add"}
            title={editingId ? "Edit source" : "New source"}
            subtitle={
              editingId
                ? "Update the settings, then save."
                : "Follow a feed or any news page — everything is editable later."
            }
            action={
              editingId ? (
                <button type="button" onClick={resetForm} className={btnSmall}>
                  Cancel
                </button>
              ) : undefined
            }
          >
            <form onSubmit={submit} className="space-y-3.5">
              <label className="block">
                <span className="mb-1.5 block text-xs font-medium text-ink-2">
                  Name
                  {HANDLE_KINDS.has(form.kind) ? (
                    <span className="ml-1 font-normal text-faint">
                      (optional — defaults to{" "}
                      {form.kind === "hn" ? "HN: query" : "@handle"})
                    </span>
                  ) : null}
                </span>
                <input
                  className={inputCls}
                  required={!HANDLE_KINDS.has(form.kind)}
                  maxLength={100}
                  placeholder={
                    form.kind === "x"
                      ? "@OpenAI"
                      : form.kind === "bluesky"
                        ? "OpenAI (Bluesky mirror)"
                        : form.kind === "hn"
                          ? "HN: OpenAI"
                          : "e.g. Anthropic Engineering"
                  }
                  value={form.name}
                  onChange={(e) => set("name", e.target.value)}
                />
              </label>
              <label className="block">
                <span className="mb-1.5 block text-xs font-medium text-ink-2">
                  {form.kind === "x"
                    ? "X handle or profile URL"
                    : form.kind === "bluesky"
                      ? "Bluesky handle or profile URL"
                      : form.kind === "hn"
                        ? "Hacker News search query"
                        : "URL"}
                </span>
                <input
                  className={inputCls}
                  required
                  type={HANDLE_KINDS.has(form.kind) ? "text" : "url"}
                  placeholder={
                    form.kind === "x"
                      ? "@OpenAI or https://x.com/OpenAI"
                      : form.kind === "bluesky"
                        ? "@openai.xmirror.bot or https://bsky.app/profile/..."
                        : form.kind === "hn"
                          ? "OpenAI, AI agents, LangChain…"
                          : "https://www.anthropic.com/engineering"
                  }
                  value={form.url}
                  onChange={(e) => set("url", e.target.value)}
                />
                {form.kind === "x" ? (
                  <span className="mt-1.5 block text-[11px] leading-relaxed text-muted">
                    Paid official X API v2 — requires{" "}
                    <code className="font-mono text-[10.5px] text-ink">X_BEARER_TOKEN</code>{" "}
                    (pay-per-use credits). Shown separately in Following, not in web items.
                  </span>
                ) : null}
                {form.kind === "bluesky" ? (
                  <span className="mt-1.5 block text-[11px] leading-relaxed text-muted">
                    Free — polls the public Bluesky API (no token). Use official accounts or
                    X→Bluesky mirrors such as{" "}
                    <code className="font-mono text-[10.5px] text-ink">openai.xmirror.bot</code>{" "}
                    or <code className="font-mono text-[10.5px] text-ink">anthropicai.xmirror.bot</code>.
                  </span>
                ) : null}
                {form.kind === "hn" ? (
                  <span className="mt-1.5 block text-[11px] leading-relaxed text-muted">
                    Free — monitors Hacker News stories matching this query via the Algolia API.
                    New stories appear in your web items.
                  </span>
                ) : null}
              </label>
              <div className="grid grid-cols-2 gap-3">
                <label className="block">
                  <span className="mb-1.5 block text-xs font-medium text-ink-2">Type</span>
                  <select
                    className={selectCls}
                    value={form.kind}
                    onChange={(e) => set("kind", e.target.value)}
                  >
                    {KINDS.map((k) => (
                      <option key={k} value={k}>
                        {k === "auto"
                          ? "Auto"
                          : k === "x"
                            ? "x — X (Twitter, paid)"
                            : k === "bluesky"
                              ? "bluesky — Bluesky (free)"
                              : k === "hn"
                                ? "hn — Hacker News search (free)"
                                : k}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="block">
                  <span className="mb-1.5 block text-xs font-medium text-ink-2">Category</span>
                  <input
                    className={inputCls}
                    placeholder="AI"
                    value={form.category}
                    onChange={(e) => set("category", e.target.value)}
                  />
                </label>
                <label className="block">
                  <span className="mb-1.5 block text-xs font-medium text-ink-2">Every (min)</span>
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
                  <span className="mb-1.5 block text-xs font-medium text-ink-2">Max items</span>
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

              <label className="flex items-center justify-between rounded-xl border border-line bg-surface-2 px-3.5 py-2.5">
                <span className="text-sm text-ink">Enabled</span>
                <input
                  type="checkbox"
                  className="h-4 w-4 accent-[#1d1d1f]"
                  checked={form.enabled}
                  onChange={(e) => set("enabled", e.target.checked)}
                />
              </label>

              {!HANDLE_KINDS.has(form.kind) ? (
              <button
                type="button"
                onClick={() => setAdvanced((v) => !v)}
                className="flex w-full items-center justify-between rounded-lg px-1 py-1 text-xs font-medium text-muted hover:text-ink"
              >
                <span>Advanced — HTML selector & URL filter</span>
                <IconChevronDown
                  size={14}
                  className={`transition ${advanced ? "rotate-180" : ""}`}
                />
              </button>
              ) : null}
              {advanced && !HANDLE_KINDS.has(form.kind) ? (
                <div className="space-y-3.5 rounded-xl border border-line bg-surface-2 p-3.5">
                  <label className="block">
                    <span className="mb-1.5 block text-xs font-medium text-ink-2">
                      CSS selector (HTML pages)
                    </span>
                    <input
                      className={inputCls}
                      placeholder="article, main .post"
                      maxLength={200}
                      value={form.item_selector}
                      onChange={(e) => set("item_selector", e.target.value)}
                    />
                  </label>
                  <label className="block">
                    <span className="mb-1.5 block text-xs font-medium text-ink-2">
                      URL must contain (optional)
                    </span>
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

              <button disabled={busy} type="submit" className={`${btnPrimary} w-full`}>
                {editingId ? null : <IconPlus size={15} />}
                {busy ? "Saving…" : editingId ? "Save changes" : "Add source"}
              </button>
            </form>
          </Panel>
        </div>
      </div>
    </div>
  );
}
