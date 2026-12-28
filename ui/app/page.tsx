"use client";

import Link from "next/link";
import { useState } from "react";
import { Badge } from "@/components/Badge";
import { Time } from "@/components/Time";
import { InlineError, PageHeader, Panel, btnPrimary, btnSecondary } from "@/components/ui";
import {
  getDigestHtml,
  getLatestDigest,
  getNewsItems,
  getSources,
  runDigestNow,
} from "@/lib/api";
import { useResource } from "@/lib/useResource";
import type { DigestMeta, NewsItemView } from "@/lib/types";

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

export default function TodayPage() {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const digest = useResource(
    async () => {
      const latest = await getLatestDigest();
      if (!latest.digest) return { meta: null as DigestMeta | null, html: "" };
      const html = await getDigestHtml(latest.digest.digest_date);
      return { meta: latest.digest, html };
    },
    ["digest_published", "resync"],
  );
  const sources = useResource(getSources, ["source_changed", "source_polled", "resync"]);
  const items = useResource(
    () => getNewsItems({ limit: 8 }),
    ["news_items_added", "news_item_read", "digest_published", "resync"],
  );

  const meta = digest.data?.meta ?? null;
  const html = digest.data?.html ?? "";
  const sourceList = sources.data?.sources ?? [];
  const healthy = sourceList.filter((s) => s.last_status === "ok").length;
  const errored = sourceList.filter((s) => s.last_status === "error").length;
  const latestItems: NewsItemView[] = items.data?.items ?? [];

  async function runNow() {
    setBusy(true);
    setErr(null);
    try {
      await runDigestNow();
      digest.refresh();
      items.refresh();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div>
      <PageHeader
        title={meta ? `Daily Brief — ${meta.digest_date}` : "Today"}
        subtitle="New items from your monitored sites, ranked and summarized once a day."
        meta={
          <>
            <Badge tone={sourceList.length === 0 ? "gray" : errored > 0 ? "amber" : "green"}>
              {sourceList.length} source{sourceList.length === 1 ? "" : "s"}
              {sourceList.length > 0 ? ` · ${healthy} ok` : ""}
            </Badge>
            <Badge tone="blue">{items.data?.unread_total ?? 0} unread</Badge>
            {meta ? (
              <Badge tone={meta.generated_by === "model" ? "green" : "amber"}>
                {meta.generated_by === "model" ? "AI edition" : "fallback edition"}
              </Badge>
            ) : null}
          </>
        }
      />

      {err ? <div className="mb-3"><InlineError>{err}</InlineError></div> : null}
      {digest.error ? <div className="mb-3"><InlineError>{digest.error}</InlineError></div> : null}

      <Panel
        title={meta ? `Keeper Daily · ${meta.digest_date}` : "Daily brief"}
        subtitle={
          meta
            ? `${meta.item_count} new item${meta.item_count === 1 ? "" : "s"} · generated ${new Date(meta.updated_at).toISOString().slice(0, 16).replace("T", " ")} UTC`
            : undefined
        }
        action={
          <>
            {meta ? (
              <>
                <button onClick={() => openHtml(meta, html)} className={btnSecondary}>
                  Open HTML
                </button>
                <button onClick={() => downloadHtml(meta.digest_date, html)} className={btnSecondary}>
                  Download .html
                </button>
              </>
            ) : null}
            <button disabled={busy} onClick={runNow} className={btnPrimary}>
              {busy ? "Writing brief…" : "Run digest now"}
            </button>
          </>
        }
        bodyClassName="p-0"
      >
        {meta ? (
          <div>
            {meta.generated_by !== "model" && meta.fallback_reason ? (
              <p className="border-b border-line/60 px-4 py-2 text-xs text-mist-faint">
                Deterministic fallback edition — {meta.fallback_reason}
              </p>
            ) : null}
            <iframe
              title={`Daily brief ${meta.digest_date}`}
              srcDoc={html}
              sandbox="allow-popups allow-popups-to-escape-sandbox"
              className="h-[680px] w-full bg-[#0b0f17]"
            />
          </div>
        ) : digest.loading ? (
          <div className="p-8 text-center text-sm text-mist-dim">Loading the latest brief…</div>
        ) : (
          <div className="p-6">
            <div className="rounded-lg border border-dashed border-line/80 bg-ink-950/40 px-6 py-10 text-center">
              <p className="text-sm text-mist">No daily brief yet.</p>
              <p className="mx-auto mt-1 max-w-md text-xs text-mist-faint">
                {sourceList.length === 0
                  ? "Add the sites you want to watch, then Keeper polls them and writes a daily HTML brief at the configured time (default 08:00 GMT)."
                  : "Keeper writes the brief once a day at the configured time, or you can generate today's edition now."}
              </p>
              <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
                <Link href="/sources" className={btnSecondary}>
                  Manage sources
                </Link>
                <button disabled={busy} onClick={runNow} className={btnPrimary}>
                  {busy ? "Writing brief…" : "Run digest now"}
                </button>
              </div>
            </div>
          </div>
        )}
      </Panel>

      <div className="mt-6 grid gap-6 lg:grid-cols-3">
        <div className="lg:col-span-2">
          <Panel
            title="Latest items"
            action={
              <Link href="/items" className="text-xs text-accent hover:underline">
                All items →
              </Link>
            }
            bodyClassName="p-0"
          >
            {latestItems.length === 0 ? (
              <div className="px-4 py-8 text-center text-sm text-mist-dim">
                No items yet. Add sources and poll them to start collecting.
              </div>
            ) : (
              <ul className="divide-y divide-line/60">
                {latestItems.map((it) => (
                  <li key={it.id} className="flex flex-wrap items-baseline gap-x-3 gap-y-1 px-4 py-3">
                    <span
                      className={`h-1.5 w-1.5 shrink-0 rounded-full ${it.read_at ? "bg-ink-700" : "bg-accent"}`}
                    />
                    {isHttp(it.url) ? (
                      <a
                        href={it.url}
                        target="_blank"
                        rel="noopener noreferrer"
                        className="min-w-0 flex-1 text-sm text-mist hover:text-accent hover:underline"
                      >
                        {it.title}
                      </a>
                    ) : (
                      <span className="min-w-0 flex-1 text-sm text-mist">{it.title}</span>
                    )}
                    <Badge>{it.source_name}</Badge>
                    <Time ms={it.first_seen_at} />
                  </li>
                ))}
              </ul>
            )}
          </Panel>
        </div>
        <div>
          <Panel
            title="Sources health"
            action={
              <Link href="/sources" className="text-xs text-accent hover:underline">
                Edit →
              </Link>
            }
          >
            {sourceList.length === 0 ? (
              <p className="text-sm text-mist-dim">
                No sources configured yet.{" "}
                <Link href="/sources" className="text-accent hover:underline">
                  Add your first site
                </Link>
                .
              </p>
            ) : (
              <ul className="space-y-2">
                {sourceList.map((s) => (
                  <li key={s.id} className="flex items-center justify-between gap-2 text-sm">
                    <span className="min-w-0 truncate text-mist">{s.name}</span>
                    <span className="flex shrink-0 items-center gap-2">
                      <Badge tone={s.last_status === "ok" ? "green" : s.last_status === "error" ? "red" : "gray"}>
                        {s.last_status}
                      </Badge>
                      <span className="font-mono text-xs text-mist-faint">{s.new_24h} new</span>
                    </span>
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
