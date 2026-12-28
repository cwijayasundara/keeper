"use client";

import Link from "next/link";
import { useState } from "react";
import { Badge } from "@/components/Badge";
import { Time } from "@/components/Time";
import {
  IconBluesky,
  IconCheck,
  IconExternal,
  IconPlus,
  IconXLogo,
} from "@/components/Icons";
import {
  InlineError,
  PageHeader,
  Panel,
  Segmented,
  Skeleton,
  btnPrimary,
  btnSecondary,
  btnSmall,
} from "@/components/ui";
import {
  friendlyError,
  getNewsItems,
  getSources,
  markAllRead,
  setItemRead,
} from "@/lib/api";
import { mutateCache, useResource } from "@/lib/useResource";
import type { ItemsResponse, NewsItemView, Source } from "@/lib/types";

const SOCIAL_KINDS = "x,bluesky";

function isHttp(url: string): boolean {
  return /^https?:\/\//i.test(url);
}

function handleOf(s?: Source): string {
  if (!s) return "";
  if (s.kind === "x") {
    const m = s.url.match(/(?:x|twitter)\.com\/([A-Za-z0-9_]+)/i);
    return m ? `@${m[1].toLowerCase()}` : "";
  }
  const m = s.url.match(/profile\/([^/]+)/i);
  return m ? `@${m[1].toLowerCase()}` : "";
}

function PlatformAvatar({ kind }: { kind?: string }) {
  if (kind === "bluesky") {
    return (
      <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full bg-[#1185fe] text-white">
        <IconBluesky size={18} />
      </span>
    );
  }
  return (
    <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full bg-ink text-white">
      <IconXLogo size={16} />
    </span>
  );
}

function PostCard({
  item,
  source,
  busy,
  onToggle,
}: {
  item: NewsItemView;
  source?: Source;
  busy: boolean;
  onToggle: (it: NewsItemView) => void;
}) {
  const unread = item.read_at === null;
  const text = item.summary || item.title;
  const handle = handleOf(source);
  const isBsky = item.source_kind === "bluesky";
  return (
    <article
      className={`rounded-2xl border bg-surface p-4 shadow-card transition-colors sm:p-5 ${
        unread ? "border-line" : "border-line/70 opacity-80"
      }`}
    >
      <div className="flex items-start gap-3.5">
        <PlatformAvatar kind={item.source_kind} />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5">
            <span className="text-[14px] font-bold text-ink">{item.source_name}</span>
            {handle && handle !== item.source_name.toLowerCase() ? (
              <span className="text-xs text-muted">{handle}</span>
            ) : null}
            <span className="text-line-strong">·</span>
            <Time ms={item.published_at ?? item.first_seen_at} />
            {unread ? (
              <span className="ml-0.5 h-1.5 w-1.5 rounded-full bg-accent" title="Unread" />
            ) : null}
          </div>
          <p className="mt-1.5 whitespace-pre-line text-[15.5px] leading-relaxed text-ink-2">
            {text}
          </p>
          <div className="mt-3 flex flex-wrap items-center gap-2">
            {isHttp(item.url) ? (
              <a
                href={item.url}
                target="_blank"
                rel="noopener noreferrer"
                className="inline-flex items-center gap-1 text-xs font-medium text-blue hover:underline"
              >
                {isBsky ? "View on Bluesky" : "View on X"} <IconExternal size={12} />
              </a>
            ) : null}
            <button
              disabled={busy}
              onClick={() => onToggle(item)}
              className={`${btnSmall} ml-auto`}
              title={unread ? "Mark as read" : "Mark as unread"}
            >
              <IconCheck size={13} />
              {busy ? "…" : unread ? "Mark read" : "Mark unread"}
            </button>
          </div>
        </div>
      </div>
    </article>
  );
}

export default function FollowingPage() {
  const sources = useResource(getSources, ["source_changed", "source_polled", "resync"], [], "sources");
  const [sourceId, setSourceId] = useState("");
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [busyId, setBusyId] = useState<number | null>(null);
  const [err, setErr] = useState<string | null>(null);

  const itemsKey = `following:items:${sourceId}:${unreadOnly ? "1" : "0"}`;
  const items = useResource(
    () =>
      getNewsItems({
        kind: SOCIAL_KINDS,
        source_id: sourceId || undefined,
        unread: unreadOnly,
        limit: 100,
      }),
    ["news_items_added", "news_item_read", "source_changed", "resync"],
    [sourceId, unreadOnly],
    itemsKey,
  );

  const allSources: Source[] = sources.data?.sources ?? [];
  const socialSources = allSources.filter((s) => s.kind === "x" || s.kind === "bluesky");
  const activeSocial = socialSources.filter((s) => s.enabled === 1);
  const pausedCount = socialSources.length - activeSocial.length;
  const sourceById = new Map(socialSources.map((s) => [s.id, s]));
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
      return { items: nextItems, unread_total: Math.max(0, prev.unread_total + delta) };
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
    mutateCache<ItemsResponse>(itemsKey, (prev) => {
      if (!prev) return prev;
      return {
        items: unreadOnly ? [] : prev.items.map((it) => ({ ...it, read_at: it.read_at ?? Date.now() })),
        unread_total: 0,
      };
    });
    try {
      await markAllRead(sourceId ? { source_id: sourceId } : { kind: SOCIAL_KINDS });
      sources.refresh();
    } catch (e) {
      setErr(friendlyError(e));
      items.refresh();
    }
  }

  const errored = activeSocial.filter((s) => s.last_status === "error");
  const bskyCount = activeSocial.filter((s) => s.kind === "bluesky").length;
  const xCount = activeSocial.filter((s) => s.kind === "x").length;

  return (
    <div className="rise">
      <PageHeader
        eyebrow="Following"
        title="From people you follow"
        subtitle="Posts from the accounts you follow on Bluesky (official and X-mirror accounts) and X — kept separate from your website sources."
        meta={
          <>
            <Badge tone={unreadTotal > 0 ? "red" : "gray"} dot={unreadTotal > 0}>
              {unreadTotal} unread
            </Badge>
            <Link href="/sources" className={btnSecondary}>
              <IconPlus size={15} /> Add account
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
      {errored.length > 0 ? (
        <div className="mb-4">
          <InlineError>
            {errored.length === 1
              ? `${errored[0].name}: ${errored[0].last_error ?? "poll failed"}`
              : `${errored.length} accounts failed to poll — see Sources for details.`}
          </InlineError>
        </div>
      ) : null}

      {activeSocial.length === 0 && !sources.loading ? (
        <Panel bodyClassName="p-0">
          <div className="px-6 py-12 text-center">
            <div className="mx-auto mb-4 flex h-12 w-12 items-center justify-center rounded-full bg-ink text-white">
              <IconBluesky size={20} />
            </div>
            <h2 className="font-serif text-2xl font-semibold tracking-tight text-ink">
              Follow people from the free web.
            </h2>
            <p className="mx-auto mt-2 max-w-md text-sm leading-relaxed text-muted">
              Add Bluesky accounts in Sources (type <span className="font-mono text-xs">bluesky</span> —
              free, no token needed) or enable paused X accounts after adding an{" "}
              <span className="font-mono text-xs">X_BEARER_TOKEN</span>. You can also list people in{" "}
              <span className="font-mono text-xs">follow.toml</span>.
            </p>
            <div className="mt-6 flex flex-wrap items-center justify-center gap-2">
              <Link href="/sources" className={btnPrimary}>
                <IconPlus size={15} /> Add an account
              </Link>
            </div>
          </div>
        </Panel>
      ) : (
        <>
          <div className="mb-4 flex flex-wrap items-center gap-2 rounded-2xl border border-line bg-surface p-3 shadow-card">
            <div className="flex min-w-0 flex-1 items-center gap-1.5 overflow-x-auto">
              <button
                onClick={() => setSourceId("")}
                className={`shrink-0 rounded-full px-3.5 py-1.5 text-xs font-medium transition ${
                  sourceId === "" ? "bg-ink text-white" : "bg-canvas text-ink-2 hover:bg-line/70"
                }`}
              >
                All accounts
              </button>
              {activeSocial.map((s) => (
                <button
                  key={s.id}
                  onClick={() => setSourceId(s.id)}
                  className={`inline-flex shrink-0 items-center gap-1.5 rounded-full px-3 py-1.5 text-xs font-medium transition ${
                    sourceId === s.id ? "bg-ink text-white" : "bg-canvas text-ink-2 hover:bg-line/70"
                  }`}
                >
                  {s.kind === "bluesky" ? <IconBluesky size={12} /> : <IconXLogo size={11} />}
                  {s.name}
                  {s.unread > 0 ? (
                    <span
                      className={`rounded-full px-1.5 text-[10px] ${
                        sourceId === s.id ? "bg-white/20 text-white" : "bg-surface text-muted"
                      }`}
                    >
                      {s.unread}
                    </span>
                  ) : null}
                </button>
              ))}
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <Segmented
                value={unreadOnly ? "unread" : "all"}
                onChange={(v) => setUnreadOnly(v === "unread")}
                options={[
                  { value: "all", label: "All" },
                  { value: "unread", label: "Unread" },
                ]}
              />
              <button
                onClick={readAll}
                disabled={unreadTotal === 0}
                className={btnSmall}
                title={sourceId ? "Mark all posts from this account read" : "Mark all followed posts read"}
              >
                <IconCheck size={13} /> Mark all read
              </button>
            </div>
          </div>

          <div className="space-y-3">
            {items.loading && !items.data ? (
              [0, 1, 2].map((i) => <Skeleton key={i} className="h-[148px] w-full rounded-2xl" />)
            ) : rows.length === 0 ? (
              <Panel bodyClassName="p-0">
                <div className="px-6 py-12 text-center">
                  <p className="text-sm font-medium text-ink">
                    {unreadOnly ? "You're all caught up." : "No posts yet."}
                  </p>
                  <p className="mx-auto mt-1 max-w-md text-xs leading-relaxed text-muted">
                    {activeSocial.some((s) => s.last_status === "ok")
                      ? `The ${activeSocial.length} account${activeSocial.length === 1 ? "" : "s"} polled successfully but returned no new posts yet.`
                      : "Once polling succeeds, recent posts will appear here. Check the error notice above or Sources for details."}
                  </p>
                </div>
              </Panel>
            ) : (
              rows.map((it) => (
                <PostCard
                  key={it.id}
                  item={it}
                  source={sourceById.get(it.source_id)}
                  busy={busyId === it.id}
                  onToggle={toggleRead}
                />
              ))
            )}
          </div>
        </>
      )}
      {activeSocial.length > 0 ? (
        <p className="mt-4 text-xs text-muted">
          Following {activeSocial.length} active account{activeSocial.length === 1 ? "" : "s"} —{" "}
          {bskyCount} Bluesky, {xCount} X
          {pausedCount > 0 ? ` · ${pausedCount} paused` : ""}. Add more in{" "}
          <Link href="/sources" className="text-blue hover:underline">
            Sources
          </Link>{" "}
          or in <code className="font-mono text-[11px] text-ink">follow.toml</code>.
        </p>
      ) : null}
    </div>
  );
}
