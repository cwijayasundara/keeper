"use client";

import { Badge } from "@/components/Badge";
import { Markdown } from "@/components/Markdown";
import { Time, shortId } from "@/components/Time";
import { EmptyState, InlineError, PageHeader, Panel } from "@/components/ui";
import { getOutbox } from "@/lib/api";
import { useResource } from "@/lib/useResource";

export default function FeedPage() {
  const outbox = useResource(() => getOutbox(100), ["outbox_pushed", "outbox_delivered"]);
  const items = outbox.data ?? [];

  return (
    <div>
      <PageHeader
        title="Feed"
        subtitle="What Keeper chose to say, delivered to you. Quiet runs leave nothing here."
        meta={<Badge tone="amber">{items.length} delivered</Badge>}
      />
      {outbox.error ? <InlineError>{outbox.error}</InlineError> : null}
      {items.length === 0 ? (
        <EmptyState
          title="Keeper hasn't sent anything yet."
          hint="Send a message in Threads, or inject a note_changed event from World."
        />
      ) : (
        <ol className="space-y-4">
          {items.map((item) => (
            <li
              key={item.id}
              className="relative overflow-hidden rounded-xl border border-line/80 bg-ink-900/70 p-4 pl-5 backdrop-blur-sm"
            >
              <span className="absolute inset-y-0 left-0 w-1 bg-gradient-to-b from-accent via-accent/70 to-transparent" />
              <div className="mb-2 flex flex-wrap items-center gap-2 text-[11px] text-mist-faint">
                <Badge tone="blue">proactive message</Badge>
                <span className="rounded bg-ink-800 px-1.5 py-0.5 font-mono text-mist-dim">
                  {shortId(item.session_id)}
                </span>
                <span>created <Time ms={item.created_at} /></span>
                <span>· delivered <Time ms={item.delivered_at} /></span>
              </div>
              <Markdown text={item.body} />
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}
