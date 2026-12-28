"use client";

import Link from "next/link";
import { useState } from "react";
import { Badge } from "@/components/Badge";
import { Time } from "@/components/Time";
import {
  IconArrowRight,
  IconBluesky,
  IconDownload,
  IconExternal,
  IconFollowing,
  IconInbox,
  IconSpark,
  IconXLogo,
} from "@/components/Icons";
import {
  EmptyState,
  InlineError,
  Monogram,
  PageHeader,
  Panel,
  Skeleton,
  btnPrimary,
  btnSecondary,
  iconBtn,
} from "@/components/ui";
import {
  friendlyError,
  getDigestHtml,
  getLatestDigest,
  getNewsItems,
  getSources,
  runDigestNow,
} from "@/lib/api";
import { useResource } from "@/lib/useResource";
import type { DigestMeta, NewsItemView } from "@/lib/types";

function formatDate(date: string | undefined): string {
  if (!date) return "Daily Brief";
  const d = new Date(`${date}T12:00:00Z`);
  if (Number.isNaN(d.getTime())) return date;
  return d.toLocaleDateString("en-GB", {
    weekday: "long",
    day: "numeric",
    month: "long",
    year: "numeric",
    timeZone: "UTC",
  });
}

function openHtml(meta: DigestMeta, html: string) {
  const blob = new Blob([html], { type: "text/html;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  window.open(url, "_blank", "noopener,noreferrer");
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

function downloadHtml(date: string, html: string) {
  const blob = new Blob([html], { type: "text/html;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = `keeper-brief-${date}.html`;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

function isHttp(url: string): boolean {
  return /^https?:\/\//i.test(url);
}

function StoryRow({ item, index, last }: { item: NewsItemView; index: number; last: boolean }) {
  return (
    <article
      className={`group flex gap-4 px-5 py-4 transition-colors hover:bg-surface-2/70 ${last ? "" : "border-b border-line"}`}
    >
      <Monogram name={item.source_name || "?"} />
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-[10.5px] font-semibold uppercase tracking-[0.12em]">
          <span className="text-accent">{item.source_name || "Unknown"}</span>
          <span className="text-line-strong">·</span>
          <Time ms={item.first_seen_at} className="uppercase tracking-normal" />
          {item.read_at === null ? (
            <span className="ml-1 h-1.5 w-1.5 rounded-full bg-accent" title="Unread" />
          ) : null}
        </div>
        {isHttp(item.url) ? (
          <a
            href={item.url}
            target="_blank"
            rel="noopener noreferrer"
            className="mt-1 block text-[18px] font-semibold leading-snug tracking-[-0.01em] text-ink decoration-ink/30 underline-offset-4 group-hover:text-blue group-hover:underline"
          >
            {item.title}
          </a>
        ) : (
          <span className="mt-1 block text-[18px] font-semibold leading-snug text-ink">
            {item.title}
          </span>
        )}
        {item.summary ? (
          <p className="mt-1 line-clamp-2 text-[13.5px] leading-relaxed text-muted">
            {item.summary}
          </p>
        ) : null}
      </div>
      <span className="hidden shrink-0 self-center font-mono text-[11px] text-faint sm:block">
        {String(index + 1).padStart(2, "0")}
      </span>
    </article>
  );
}

export default function TodayPage() {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const brief = useResource(
    async () => {
      const latest = await getLatestDigest();
      if (!latest.digest) return { meta: null as DigestMeta | null, html: "" };
      const html = await getDigestHtml(latest.digest.digest_date);
      return { meta: latest.digest, html };
    },
    ["digest_published", "resync"],
    [],
    "today:brief",
  );
  const sources = useResource(getSources, ["source_changed", "source_polled", "resync"], [], "sources");
  const items = useResource(
    () => getNewsItems({ limit: 8, exclude_kind: "x,bluesky" }),
    ["news_items_added", "news_item_read", "digest_published", "resync"],
    [],
    "items:latest:web",
  );
  const xPosts = useResource(
    () => getNewsItems({ kind: "x,bluesky", limit: 3 }),
    ["news_items_added", "news_item_read", "resync"],
    [],
    "items:latest:following",
  );

  const meta = brief.data?.meta ?? null;
  const html = brief.data?.html ?? "";
  const sourceList = sources.data?.sources ?? [];
  const enabledSources = sourceList.filter((s) => s.enabled === 1);
  const healthy = enabledSources.filter((s) => s.last_status === "ok").length;
  const errored = enabledSources.filter((s) => s.last_status === "error").length;
  const new24 = sourceList.reduce((n, s) => n + s.new_24h, 0);
  const latestItems: NewsItemView[] = items.data?.items ?? [];
  const xLatest: NewsItemView[] = xPosts.data?.items ?? [];
  const unread = sourceList.reduce((n, s) => n + s.unread, 0);
  const dateLabel = meta ? formatDate(meta.digest_date) : formatDate(undefined);
  const loadingBrief = brief.loading && !brief.data;

  async function runNow() {
    setBusy(true);
    setErr(null);
    try {
      await runDigestNow();
      brief.refresh();
      items.refresh();
      xPosts.refresh();
    } catch (e) {
      setErr(friendlyError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="rise">
      <PageHeader
        eyebrow={dateLabel}
        title="Today"
        subtitle="What changed across the sites you follow — ranked, summarized and delivered as a daily brief."
        meta={
          <>
            <Badge tone={enabledSources.length === 0 ? "gray" : errored > 0 ? "amber" : "green"} dot>
              {enabledSources.length === 0
                ? "No active sources"
                : `${healthy}/${enabledSources.length} sources ok`}
            </Badge>
            <Badge tone="gray">{unread} unread</Badge>
            <button
              disabled={!meta}
              onClick={() => meta && openHtml(meta, html)}
              className={btnSecondary}
            >
              <IconExternal size={15} /> Open HTML
            </button>
            <button
              disabled={!meta}
              onClick={() => meta && downloadHtml(meta.digest_date, html)}
              className={btnSecondary}
            >
              <IconDownload size={15} /> Download
            </button>
            <button disabled={busy} onClick={runNow} className={btnPrimary}>
              <IconSpark size={15} className={busy ? "animate-spin" : ""} />
              {busy ? "Writing brief…" : "Run digest now"}
            </button>
          </>
        }
      />

      {err ? (
        <div className="mb-4">
          <InlineError>{err}</InlineError>
        </div>
      ) : null}
      {brief.error ? (
        <div className="mb-4">
          <InlineError>{brief.error}</InlineError>
        </div>
      ) : null}

      {loadingBrief ? (
        <Panel bodyClassName="p-0">
          <div className="flex items-center justify-between gap-4 px-6 pb-4 pt-5">
            <div className="flex items-center gap-3">
              <Skeleton className="h-9 w-9 rounded-xl" />
              <div className="space-y-2">
                <Skeleton className="h-3 w-28" />
                <Skeleton className="h-2.5 w-36" />
              </div>
            </div>
            <Skeleton className="h-6 w-24 rounded-full" />
          </div>
          <div className="space-y-4 border-t border-line px-6 py-8">
            <Skeleton className="h-8 w-2/3" />
            <Skeleton className="h-4 w-1/2" />
            <div className="space-y-3 pt-4">
              <Skeleton className="h-20 w-full rounded-xl" />
              <Skeleton className="h-20 w-full rounded-xl" />
              <Skeleton className="h-20 w-full rounded-xl" />
            </div>
          </div>
        </Panel>
      ) : meta ? (
        <section className="overflow-hidden rounded-2xl border border-line bg-surface shadow-card">
          <div className="flex flex-wrap items-center justify-between gap-3 border-b border-line px-5 py-2.5 sm:px-6">
            <div className="flex items-center gap-2.5">
              {meta.generated_by === "model" ? (
                <Badge tone="green" dot>
                  AI edition
                </Badge>
              ) : (
                <Badge tone="amber" dot>
                  Fallback edition
                </Badge>
              )}
              <span className="text-[11.5px] text-muted">
                {meta.item_count} new item{meta.item_count === 1 ? "" : "s"}
                <span className="hidden sm:inline"> · saved to data/digests/</span>
              </span>
            </div>
            <div className="flex items-center gap-1">
              <button onClick={() => openHtml(meta, html)} className={iconBtn} title="Open standalone HTML">
                <IconExternal size={16} />
              </button>
              <button
                onClick={() => downloadHtml(meta.digest_date, html)}
                className={iconBtn}
                title="Download .html"
              >
                <IconDownload size={16} />
              </button>
            </div>
          </div>
          {meta.generated_by !== "model" && meta.fallback_reason ? (
            <p className="border-b border-line bg-amber-soft/60 px-5 py-2 text-[11.5px] text-amber sm:px-6">
              Deterministic fallback edition — {meta.fallback_reason}
            </p>
          ) : null}
          <iframe
            title={`Daily brief ${meta.digest_date}`}
            srcDoc={html}
            sandbox="allow-same-origin allow-popups allow-popups-to-escape-sandbox"
            className="h-[640px] w-full bg-white sm:h-[820px]"
          />
        </section>
      ) : (
        <section className="overflow-hidden rounded-2xl border border-line bg-surface shadow-card">
          <div className="px-6 py-12 text-center sm:px-10">
            <div className="mx-auto mb-4 flex h-12 w-12 items-center justify-center rounded-2xl bg-accent-soft text-accent">
              <IconInbox size={24} />
            </div>
            <h2 className="font-serif text-2xl font-semibold tracking-tight text-ink">
              Your first brief is waiting.
            </h2>
            <p className="mx-auto mt-2 max-w-md text-sm leading-relaxed text-muted">
              {sourceList.length === 0
                ? "Add a few sites to follow. Keeper polls them around the clock and compiles a single ranked HTML edition each morning at 08:00 GMT."
                : "Keeper compiles the brief once a day at 08:00 GMT, or you can generate today's edition right now."}
            </p>
            <div className="mt-6 flex flex-wrap items-center justify-center gap-2">
              <Link href="/sources" className={btnSecondary}>
                Manage sources
              </Link>
              <button disabled={busy} onClick={runNow} className={btnPrimary}>
                <IconSpark size={15} /> {busy ? "Writing brief…" : "Run digest now"}
              </button>
            </div>
          </div>
        </section>
      )}

      <div className="mt-8">
        <Panel
          eyebrow="Following"
          title="From people you follow"
          action={
            <Link
              href="/following"
              className="inline-flex items-center gap-1 text-xs font-medium text-blue hover:underline"
            >
              Open Following <IconArrowRight size={13} />
            </Link>
          }
          bodyClassName="p-4"
        >
          {xPosts.loading && !xPosts.data ? (
            <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
              {[0, 1, 2].map((i) => (
                <Skeleton key={i} className="h-32 w-full rounded-xl" />
              ))}
            </div>
          ) : xLatest.length === 0 ? (
            <div className="flex flex-wrap items-center gap-3 rounded-xl bg-canvas px-4 py-4">
              <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-[#1185fe] text-white">
                <IconBluesky size={16} />
              </span>
              <p className="min-w-0 flex-1 text-xs leading-relaxed text-muted">
                No posts from followed accounts yet. Add Bluesky accounts (free) or X accounts in
                Sources — or list people in{" "}
                <code className="font-mono text-[11px] text-ink">follow.toml</code>.
              </p>
              <Link href="/sources" className={btnSecondary}>
                Manage accounts
              </Link>
            </div>
          ) : (
            <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
              {xLatest.map((post) => (
                <article
                  key={post.id}
                  className="flex flex-col rounded-xl border border-line bg-surface-2/60 p-4 transition hover:border-line-strong hover:shadow-lift"
                >
                  <div className="flex items-center gap-2.5">
                    <span
                      className={`flex h-7 w-7 shrink-0 items-center justify-center rounded-full text-white ${
                        post.source_kind === "bluesky" ? "bg-[#1185fe]" : "bg-ink"
                      }`}
                    >
                      {post.source_kind === "bluesky" ? (
                        <IconBluesky size={14} />
                      ) : (
                        <IconXLogo size={12} />
                      )}
                    </span>
                    <span className="min-w-0 flex-1 truncate text-[13px] font-semibold text-ink">
                      {post.source_name}
                    </span>
                    <Time ms={post.published_at ?? post.first_seen_at} />
                  </div>
                  <p className="mt-2.5 line-clamp-4 flex-1 text-[13.5px] leading-relaxed text-ink-2">
                    {post.summary || post.title}
                  </p>
                  <div className="mt-3 flex items-center justify-between gap-2">
                    <span
                      className={`h-1.5 w-1.5 rounded-full ${post.read_at === null ? "bg-accent" : "bg-line-strong"}`}
                      title={post.read_at === null ? "Unread" : "Read"}
                    />
                    {isHttp(post.url) ? (
                      <a
                        href={post.url}
                        target="_blank"
                        rel="noopener noreferrer"
                        className="inline-flex items-center gap-1 text-[11px] font-medium text-blue hover:underline"
                      >
                        {post.source_kind === "bluesky" ? "View on Bluesky" : "View on X"}{" "}
                        <IconExternal size={11} />
                      </a>
                    ) : null}
                  </div>
                </article>
              ))}
            </div>
          )}
        </Panel>
      </div>

      <div className="mt-8 grid gap-6 lg:grid-cols-[minmax(0,1fr)_320px]">
        <Panel
          eyebrow="Feed"
          title="Latest stories"
          action={
            <Link
              href="/items"
              className="inline-flex items-center gap-1 text-xs font-medium text-blue hover:underline"
            >
              All items <IconArrowRight size={13} />
            </Link>
          }
          bodyClassName="p-0"
        >
          {items.loading && !items.data ? (
            <div className="divide-y divide-line">
              {[0, 1, 2].map((i) => (
                <div key={i} className="flex gap-4 px-5 py-4">
                  <Skeleton className="h-9 w-9 rounded-full" />
                  <div className="flex-1 space-y-2">
                    <Skeleton className="h-2.5 w-32" />
                    <Skeleton className="h-4 w-5/6" />
                    <Skeleton className="h-3 w-2/3" />
                  </div>
                </div>
              ))}
            </div>
          ) : latestItems.length === 0 ? (
            <div className="p-5">
              <EmptyState
                icon={<IconInbox size={20} />}
                title="No stories yet"
                hint="Add sources and Keeper will begin collecting new items on the next poll."
                action={
                  <Link href="/sources" className={btnSecondary}>
                    Add sources
                  </Link>
                }
              />
            </div>
          ) : (
            latestItems.map((it, i) => (
              <StoryRow key={it.id} item={it} index={i} last={i === latestItems.length - 1} />
            ))
          )}
        </Panel>

        <div className="space-y-6">
          <Panel eyebrow="Coverage" title="At a glance">
            <div className="grid grid-cols-3 divide-x divide-line rounded-xl bg-surface-2 py-3 text-center">
              <div>
                <div className="text-[22px] font-bold tracking-tight text-ink">
                  {healthy}/{enabledSources.length}
                </div>
                <div className="text-[10px] font-medium uppercase tracking-[0.1em] text-muted">
                  Sources ok
                </div>
              </div>
              <div>
                <div className="text-[22px] font-bold tracking-tight text-ink">{unread}</div>
                <div className="text-[10px] font-medium uppercase tracking-[0.1em] text-muted">
                  Unread
                </div>
              </div>
              <div>
                <div className="text-[22px] font-bold tracking-tight text-accent">{new24}</div>
                <div className="text-[10px] font-medium uppercase tracking-[0.1em] text-muted">
                  New · 24h
                </div>
              </div>
            </div>
            <p className="mt-3 text-xs leading-relaxed text-muted">
              {meta
                ? `Latest edition generated ${new Date(meta.updated_at).toISOString().slice(0, 16).replace("T", " ")} UTC.`
                : "No edition yet today."}{" "}
              Next scheduled brief at 08:00 GMT.
            </p>
          </Panel>

          <Panel
            eyebrow="Watchlist"
            title="Sources"
            action={
              <Link href="/sources" className="text-xs font-medium text-blue hover:underline">
                Edit
              </Link>
            }
            bodyClassName="px-4 py-2"
          >
            {sourceList.length === 0 ? (
              <p className="px-1 py-3 text-xs text-muted">
                No sources yet.{" "}
                <Link href="/sources" className="text-blue hover:underline">
                  Add your first site
                </Link>
                .
              </p>
            ) : (
              <ul className="divide-y divide-line">
                {sourceList.map((s) => (
                  <li key={s.id} className="flex items-center gap-3 py-2.5">
                    <Monogram name={s.name} size="sm" />
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-[13px] font-medium text-ink">{s.name}</div>
                      <div className="flex items-center gap-1.5 text-[11px] text-muted">
                        <span
                          className={`h-1.5 w-1.5 rounded-full ${
                            s.enabled !== 1
                              ? "bg-line-strong"
                              : s.last_status === "ok"
                                ? "bg-green"
                                : s.last_status === "error"
                                  ? "bg-red"
                                  : "bg-line-strong"
                          }`}
                        />
                        {s.enabled !== 1
                          ? "paused"
                          : s.last_status === "ok"
                            ? `${s.new_24h} new`
                            : s.last_status === "error"
                              ? "error"
                              : "not polled"}
                      </div>
                    </div>
                    <span className="font-mono text-[11px] text-faint">{s.unread} unread</span>
                  </li>
                ))}
              </ul>
            )}
          </Panel>
        </div>
      </div>
    </div>
  );
}
