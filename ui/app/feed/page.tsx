"use client";

import { useState } from "react";
import { Badge } from "@/components/Badge";
import { Markdown } from "@/components/Markdown";
import { Time, shortId } from "@/components/Time";
import { EmptyState, InlineError, PageHeader, btnSmall } from "@/components/ui";
import { getOutbox, sendOutboxFeedback } from "@/lib/api";
import { useResource } from "@/lib/useResource";

const KINDS = ["outbox_pushed", "outbox_delivered", "outbox_feedback"];

export default function FeedPage() {
  const outbox = useResource(() => getOutbox(100), KINDS);
  const [busyId, setBusyId] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const items = outbox.data ?? [];
  const rated = items.filter((i) => i.feedback);
  const acted = items.filter((i) => i.feedback === "acted").length;

  async function rate(id: number, signal: "acted" | "dismissed") {
    setBusyId(id);
    setError(null);
    try {
      await sendOutboxFeedback(id, signal);
      outbox.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusyId(null);
    }
  }

  return (
    <div>
      <PageHeader
        title="Feed"
        subtitle="What Keeper chose to say, delivered to you. Quiet runs leave nothing here. Mark messages as acted on or dismissed — the feedback feeds the agent's goal metric and its nightly dreaming."
        meta={
          <>
            <Badge tone="amber">{items.length} delivered</Badge>
            {rated.length > 0 ? (
              <Badge tone="mint">{acted}/{rated.length} acted on</Badge>
            ) : null}
          </>
        }
      />
      {outbox.error ? <InlineError>{outbox.error}</InlineError> : null}
      {error ? <div className="mb-3"><InlineError>{error}</InlineError></div> : null}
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
                {item.feedback === "acted" ? <Badge tone="mint">acted on</Badge> : null}
                {item.feedback === "dismissed" ? <Badge>dismissed</Badge> : null}
                <span className="ml-auto flex items-center gap-1.5">
                  <button
                    className={`${btnSmall} ${item.feedback === "acted" ? "border-mint/60 text-mint" : ""}`}
                    disabled={busyId === item.id}
                    onClick={() => rate(item.id, "acted")}
                    title="This check-in was useful — the agent learns from it"
                  >
                    ✓ Acted on
                  </button>
                  <button
                    className={`${btnSmall} ${item.feedback === "dismissed" ? "border-accent/60 text-accent" : ""}`}
                    disabled={busyId === item.id}
                    onClick={() => rate(item.id, "dismissed")}
                    title="This check-in was noise — the agent learns to stay quieter"
                  >
                    ✕ Dismiss
                  </button>
                </span>
              </div>
              <Markdown text={item.body} />
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}
