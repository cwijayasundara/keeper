"use client";

import { PageHeader } from "@/components/PageHeader";
import { Time } from "@/components/Time";
import { getOutbox } from "@/lib/api";
import { useResource } from "@/lib/useResource";

export default function FeedPage() {
  const outbox = useResource(() => getOutbox(100), ["outbox_pushed", "outbox_delivered"]);
  const items = outbox.data ?? [];

  return (
    <div>
      <PageHeader
        title="Feed"
        subtitle="What Keeper chose to say. Quiet runs leave nothing here."
      />
      {outbox.error ? <p className="text-sm text-red-600">{outbox.error}</p> : null}
      {items.length === 0 ? (
        <p className="text-sm text-zinc-500">Keeper hasn&apos;t sent anything yet.</p>
      ) : (
        <ul className="space-y-3">
          {items.map((item) => (
            <li key={item.id} className="rounded-lg border border-zinc-200 bg-white p-3">
              <div className="mb-1 flex items-center gap-2 text-xs text-zinc-500">
                <span className="rounded bg-zinc-100 px-1.5 py-0.5 font-mono">
                  {item.session_id === "main" ? "main" : item.session_id.slice(0, 8)}
                </span>
                <span>created <Time ms={item.created_at} /></span>
                <span>· delivered <Time ms={item.delivered_at} /></span>
              </div>
              <p className="text-sm whitespace-pre-wrap">{item.body}</p>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
