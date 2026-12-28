"use client";

import Link from "next/link";
import { useEffect, useState } from "react";
import { Badge } from "@/components/Badge";
import { Time } from "@/components/Time";
import { IconCheck, IconFollowing, IconInbox, IconSearch } from "@/components/Icons";
import {
  Monogram,
  PageHeader,
  Panel,
  Segmented,
  Skeleton,
  btnSmall,
  inputCls,
  selectCls,
} from "@/components/ui";
import { InlineError } from "@/components/ui";
import {
  friendlyError,
  getNewsItems,
  getSources,
  markAllRead,
  setItemRead,
} from "@/lib/api";
import { mutateCache, useResource } from "@/lib/useResource";
import type { ItemsResponse, NewsItemView, Source } from "@/lib/types";

function isHttp(url: string): boolean {
  return /^https?:\/\//i.test(url);
}

function ItemRow({
  it,
  busy,
  last,
  onToggle,
}: {
  it: NewsItemView;
  busy: boolean;
  last: boolean;
  onToggle: (it: NewsItemView) => void;
}) {
  const unread = it.read_at === null;
  return (
    <article
      className={`flex gap-3.5 px-5 py-4 transition-colors hover:bg-surface-2/70 sm:gap-4 ${
        last ? "" : "border-b border-line"
      }`}
    >
      <Monogram name={it.source_name || "?"} />
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-[10.5px] font-semibold uppercase tracking-[0.12em]">
          <span className={unread ? "text-accent" : "text-muted"}>{it.source_name || "Unknown"}</span>
          <span className="text-line-strong">·</span>
          <Time ms={it.first_seen_at} className="uppercase tracking-normal" />
          {it.published_at ? (
            <>
              <span className="text-line-strong">·</span>
              <span className="text-faint normal-case tracking-normal">published <Time ms={it.published_at} /></span>
            </>
          ) : null}
          {it.author ? (
            <span className="text-faint normal-case tracking-normal">by {it.author}</span>
          ) : null}
        </div>
        {isHttp(it.url) ? (
          <a
            href={it.url}
            target="_blank"
            rel="noopener noreferrer"
            className={`mt-1 block text-[17px] font-semibold leading-snug tracking-[-0.01em] decoration-ink/25 underline-offset-4 hover:text-blue hover:underline ${
              unread ? "text-ink" : "text-muted"
            }`}
          >
            {it.title}
          </a>
        ) : (
          <span className={`mt-1 block text-[17px] font-semibold leading-snug ${unread ? "text-ink" : "text-muted"}`}>
            {it.title}
          </span>
        )}
        {it.summary ? (
          <p className="mt-1 line-clamp-2 text-[13.5px] leading-relaxed text-muted">{it.summary}</p>
        ) : null}
      </div>
      <div className="flex shrink-0 items-start gap-2 self-start">
        <button
          disabled={busy}
          onClick={() => onToggle(it)}
          className={`${btnSmall} ${unread ? "" : "border-transparent bg-transparent text-muted"}`}
          title={unread ? "Mark as read" : "Mark as unread"}
        >
          <IconCheck size={13} />
          <span className="hidden sm:inline">{unread ? "Mark read" : "Read"}</span>
        </button>
      </div>
    </article>
  );
}

export default function ItemsPage() {
  const sources = useResource(getSources, ["source_changed", "resync"], [], "sources");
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

  const itemsKey = `items:web:${sourceId}:${debounced.trim()}:${unreadOnly ? "1" : "0"}`;
  const items = useResource(
    () =>
      getNewsItems({
        exclude_kind: "x,bluesky",
        source_id: sourceId || undefined,
        q: debounced || undefined,
        unread: unreadOnly,
        limit: 100,
      }),
    ["news_items_added", "news_item_read", "source_changed", "digest_published", "resync"],
    [sourceId, debounced, unreadOnly],
    itemsKey,
  );

  const sourceList: Source[] = (sources.data?.sources ?? []).filter(
    (s) => s.kind !== "x" && s.kind !== "bluesky",
  );
  const rows: NewsItemView[] = items.data?.items ?? [];
  const unreadTotal = items.data?.unread_total ?? 0;

  function applyRead(id: number, read: boolean) {
    mutateCache<ItemsResponse>(itemsKey, (prev) => {
      if (!prev) return prev;
      let delta = 0;
      const nextItems = prev.items
        .map((it) => {
          if (it.id !== id || (it.read_at !== null) === read) return it;
          delta += read ? -1 : 1;
          return { ...it, read_at: read ? Date.now() : null };
        })
        .filter((it) => !(unreadOnly && read));
      return {
        items: nextItems,
        unread_total: Math.max(0, prev.unread_total + delta),
      };
    });
  }

  async function toggleRead(it: NewsItemView) {
    const read = it.read_at === null;
    setBusyId(it.id);
    setErr(null);
    applyRead(it.id, read);
    try {
      await setItemRead(it.id, read);
    } catch (e) {
      setErr(friendlyError(e));
      items.refresh();
    } finally {
      setBusyId(null);
    }
  }

  async function readAll() {
    setErr(null);
    const before = items.data;
    mutateCache<ItemsResponse>(itemsKey, (prev) => {
      if (!prev) return prev;
      const itemsNext = unreadOnly
        ? []
        : prev.items.map((it) => ({ ...it, read_at: it.read_at ?? Date.now() }));
      return { items: itemsNext, unread_total: 0 };
    });
    try {
      await markAllRead({ exclude_kind: "x,bluesky", source_id: sourceId || undefined });
      sources.refresh();
      void before;
    } catch (e) {
      setErr(friendlyError(e));
      items.refresh();
    }
  }

  return (
    <div className="rise">
      <PageHeader
        eyebrow="Web Feed"
        title="Items"
        subtitle="Stories collected from monitored websites and Hacker News. Posts from people you follow live in Following."
        meta={
          <>
            <Badge tone={unreadTotal > 0 ? "red" : "gray"} dot={unreadTotal > 0}>
              {unreadTotal} unread
            </Badge>
            <Link
              href="/following"
              className="inline-flex items-center gap-1.5 rounded-full border border-ink/10 bg-ink px-3.5 py-1.5 text-xs font-medium text-white transition hover:bg-ink-2"
            >
              <IconFollowing size={13} /> Open Following
            </Link>
          </>
        }
      />

      {err ? (
        <div className="mb-4">
          <InlineError>{err}</InlineError>
        </div>
      ) : null}
      {items.error ? (
        <div className="mb-4">
          <InlineError>{items.error}</InlineError>
        </div>
      ) : null}

      <div className="mb-4 flex flex-wrap items-center gap-2.5 rounded-2xl border border-line bg-surface p-3 shadow-card">
        <div className="relative min-w-[180px] flex-1">
          <IconSearch
            size={16}
            className="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 text-faint"
          />
          <input
            className={`${inputCls} rounded-full py-2 pl-10`}
            placeholder="Search titles and summaries…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
        <div className="w-[180px] shrink-0">
          <select
            className={`${selectCls} rounded-full py-2`}
            value={sourceId}
            onChange={(e) => setSourceId(e.target.value)}
            aria-label="Filter by source"
          >
            <option value="">All sources</option>
            {sourceList.map((s) => (
              <option key={s.id} value={s.id}>
                {s.name}
              </option>
            ))}
          </select>
        </div>
        <Segmented
          value={unreadOnly ? "unread" : "all"}
          onChange={(v) => setUnreadOnly(v === "unread")}
          options={[
            { value: "all", label: "All" },
            { value: "unread", label: "Unread" },
          ]}
        />
        <div className="ml-auto shrink-0">
        <button
          onClick={readAll}
          disabled={unreadTotal === 0}
          className={`${btnSmall} ml-auto`}
          title={sourceId ? "Mark all from this source read" : "Mark everything read"}
        >
          <IconCheck size={13} /> Mark all read
        </button>
        </div>
      </div>

      <Panel bodyClassName="p-0">
        {items.loading && !items.data ? (
          <div className="divide-y divide-line">
            {[0, 1, 2, 3].map((i) => (
              <div key={i} className="flex gap-4 px-5 py-4">
                <Skeleton className="h-9 w-9 rounded-full" />
                <div className="flex-1 space-y-2">
                  <Skeleton className="h-2.5 w-36" />
                  <Skeleton className="h-4 w-4/5" />
                  <Skeleton className="h-3 w-2/3" />
                </div>
              </div>
            ))}
          </div>
        ) : rows.length === 0 ? (
          <div className="p-5">
            <div className="flex flex-col items-center justify-center rounded-2xl border border-dashed border-line-strong bg-surface-2 px-6 py-12 text-center">
              <div className="mb-3 flex h-11 w-11 items-center justify-center rounded-full bg-canvas text-muted">
                <IconInbox size={20} />
              </div>
              <p className="text-sm font-medium text-ink">Nothing to show</p>
              <p className="mt-1 max-w-sm text-xs leading-relaxed text-muted">
                {unreadOnly
                  ? "You're all caught up — no unread items match these filters."
                  : "No items match these filters. Try clearing the search, or poll a source from the Sources page."}
              </p>
            </div>
          </div>
        ) : (
          rows.map((it, i) => (
            <ItemRow
              key={it.id}
              it={it}
              busy={busyId === it.id}
              last={i === rows.length - 1}
              onToggle={toggleRead}
            />
          ))
        )}
      </Panel>
    </div>
  );
}
