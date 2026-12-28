"use client";

import { useEffect, useState } from "react";
import { Badge } from "@/components/Badge";
import { Time } from "@/components/Time";
import {
  InlineError,
  PageHeader,
  Panel,
  btnSecondary,
  btnSmall,
  inputCls,
  selectCls,
} from "@/components/ui";
import {
  getNewsItems,
  getSources,
  markAllRead,
  setItemRead,
} from "@/lib/api";
import { useResource } from "@/lib/useResource";
import type { NewsItemView, Source } from "@/lib/types";

function isHttp(url: string): boolean {
  return /^https?:\/\//i.test(url);
}

export default function ItemsPage() {
  const sources = useResource(getSources, ["source_changed", "resync"]);
  const [sourceId, setSourceId] = useState("");
  const [query, setQuery] = useState("");
  const [debounced, setDebounced] = useState("");
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [busyId, setBusyId] = useState<number | null>(null);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    const t = setTimeout(() => setDebounced(query), 300);
    return () => clearTimeout(t);
  }, [query]);

  const items = useResource(
    () =>
      getNewsItems({
        source_id: sourceId || undefined,
        q: debounced || undefined,
        unread: unreadOnly,
        limit: 100,
      }),
    ["news_items_added", "news_item_read", "source_changed", "digest_published", "resync"],
    [sourceId, debounced, unreadOnly],
  );

  const sourceList: Source[] = sources.data?.sources ?? [];
  const rows: NewsItemView[] = items.data?.items ?? [];

  async function toggleRead(it: NewsItemView) {
    setBusyId(it.id);
    setErr(null);
    try {
      await setItemRead(it.id, it.read_at === null);
      items.refresh();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusyId(null);
    }
  }

  async function readAll() {
    setErr(null);
    try {
      await markAllRead(sourceId || undefined);
      items.refresh();
      sources.refresh();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  }

  return (
    <div>
      <PageHeader
        title="Items"
        subtitle="Everything Keeper has extracted from your sources, newest first."
        meta={
          <>
            <Badge tone="blue">{items.data?.unread_total ?? 0} unread</Badge>
            <button onClick={readAll} className={btnSecondary} disabled={(items.data?.unread_total ?? 0) === 0}>
              Mark all read{sourceId ? " (source)" : ""}
            </button>
          </>
        }
      />

      {err ? <div className="mb-3"><InlineError>{err}</InlineError></div> : null}
      {items.error ? <div className="mb-3"><InlineError>{items.error}</InlineError></div> : null}

      <Panel>
        <div className="grid gap-3 md:grid-cols-4">
          <label className="block md:col-span-1">
            <span className="mb-1 block text-xs text-mist-dim">Source</span>
            <select
              className={selectCls}
              value={sourceId}
              onChange={(e) => setSourceId(e.target.value)}
            >
              <option value="">All sources</option>
              {sourceList.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.name}
                </option>
              ))}
            </select>
          </label>
          <label className="block md:col-span-2">
            <span className="mb-1 block text-xs text-mist-dim">Search titles & summaries</span>
            <input
              className={inputCls}
              placeholder="e.g. model, rust, release…"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </label>
          <label className="flex items-end gap-2 pb-2 text-sm text-mist-dim">
            <input
              type="checkbox"
              checked={unreadOnly}
              onChange={(e) => setUnreadOnly(e.target.checked)}
            />
            Unread only
          </label>
        </div>
      </Panel>

      <div className="mt-4 space-y-2">
        {rows.length === 0 && !items.loading ? (
          <Panel>
            <p className="text-sm text-mist-dim">
              No items match. Try clearing filters, or poll a source from the Sources page.
            </p>
          </Panel>
        ) : null}
        {rows.map((it) => (
          <Panel key={it.id} bodyClassName="p-4">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-2">
                  {it.read_at === null ? (
                    <span className="h-1.5 w-1.5 rounded-full bg-accent" title="unread" />
                  ) : null}
                  {isHttp(it.url) ? (
                    <a
                      href={it.url}
                      target="_blank"
                      rel="noopener noreferrer"
                      className={`text-sm font-medium hover:underline ${
                        it.read_at ? "text-mist-dim hover:text-mist" : "text-mist hover:text-accent"
                      }`}
                    >
                      {it.title}
                    </a>
                  ) : (
                    <span className="text-sm font-medium text-mist">{it.title}</span>
                  )}
                  <Badge>{it.source_name}</Badge>
                  {it.read_at ? <Badge tone="gray">read</Badge> : <Badge tone="amber">new</Badge>}
                </div>
                {it.summary ? (
                  <p className="mt-1 text-xs leading-relaxed text-mist-dim">{it.summary}</p>
                ) : null}
                <div className="mt-1.5 flex flex-wrap items-center gap-3 text-[11px] text-mist-faint">
                  <span>
                    first seen <Time ms={it.first_seen_at} />
                  </span>
                  {it.published_at ? (
                    <span>
                      published <Time ms={it.published_at} />
                    </span>
                  ) : null}
                  {it.author ? <span>by {it.author}</span> : null}
                </div>
              </div>
              <button
                disabled={busyId === it.id}
                onClick={() => toggleRead(it)}
                className={btnSmall}
              >
                {busyId === it.id ? "…" : it.read_at ? "Mark unread" : "Mark read"}
              </button>
            </div>
          </Panel>
        ))}
      </div>
    </div>
  );
}
