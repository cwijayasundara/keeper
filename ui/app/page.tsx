"use client";

import { useEffect, useRef, useState } from "react";
import { Badge, toneForStatus } from "@/components/Badge";
import { Json } from "@/components/Json";
import { PageHeader } from "@/components/PageHeader";
import { Time } from "@/components/Time";
import {
  createSession,
  decideApproval,
  getSession,
  getSessions,
  postMessage,
} from "@/lib/api";
import { useResource } from "@/lib/useResource";

const LIST_KINDS = [
  "session_created",
  "message",
  "run_started",
  "run_finished",
  "approval_decided",
  "event_enqueued",
];
const DETAIL_KINDS = [
  "message",
  "step",
  "run_started",
  "run_finished",
  "approval_created",
  "approval_decided",
  "event_enqueued",
];

export default function ThreadsPage() {
  const sessions = useResource(getSessions, LIST_KINDS);
  const [selected, setSelected] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const bottomRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!selected && sessions.data && sessions.data.length > 0) {
      const main = sessions.data.find((s) => s.id === "main");
      setSelected((main ?? sessions.data[0]).id);
    }
  }, [sessions.data, selected]);

  const detail = useResource(
    () => (selected ? getSession(selected) : Promise.resolve(null)),
    DETAIL_KINDS,
    [selected],
  );

  const messages = detail.data?.messages ?? [];
  useEffect(() => {
    bottomRef.current?.scrollIntoView({ block: "end" });
  }, [messages.length]);

  async function send() {
    if (!selected || !text.trim()) return;
    setSending(true);
    setActionError(null);
    try {
      await postMessage(selected, text.trim());
      setText("");
      detail.refresh();
    } catch (e) {
      setActionError(e instanceof Error ? e.message : String(e));
    } finally {
      setSending(false);
    }
  }

  async function newThread() {
    setActionError(null);
    try {
      const s = await createSession(`Thread ${new Date().toISOString().slice(11, 19)}`);
      setSelected(s.id);
      sessions.refresh();
    } catch (e) {
      setActionError(e instanceof Error ? e.message : String(e));
    }
  }

  async function decide(id: string, decision: "approved" | "denied") {
    setActionError(null);
    try {
      await decideApproval(id, decision);
      detail.refresh();
      sessions.refresh();
    } catch (e) {
      setActionError(e instanceof Error ? e.message : String(e));
    }
  }

  const approval = detail.data?.pending_approval ?? null;
  const activeRun = detail.data?.active_run ?? null;

  return (
    <div>
      <PageHeader
        title="Threads"
        subtitle="Talk to Keeper, watch its replies, and approve or deny deferred tool calls."
      />
      <div className="grid gap-4 md:grid-cols-[240px_1fr]">
        <aside className="rounded-lg border border-zinc-200 bg-white p-3">
          <div className="mb-2 flex items-center justify-between">
            <span className="text-xs font-semibold uppercase tracking-wide text-zinc-500">
              Sessions
            </span>
            <button
              onClick={newThread}
              className="rounded border border-zinc-300 px-2 py-0.5 text-xs hover:bg-zinc-50"
            >
              New thread
            </button>
          </div>
          <ul className="space-y-1">
            {(sessions.data ?? []).map((s) => (
              <li key={s.id}>
                <button
                  onClick={() => setSelected(s.id)}
                  className={`w-full rounded px-2 py-1.5 text-left text-sm ${
                    selected === s.id ? "bg-zinc-900 text-white" : "hover:bg-zinc-100"
                  }`}
                >
                  <div className="truncate font-medium">{s.title}</div>
                  <div
                    className={`truncate text-[11px] ${selected === s.id ? "text-zinc-300" : "text-zinc-500"}`}
                  >
                    {s.id === "main" ? "main" : s.id.slice(0, 8)} · <Time ms={s.last_active_at} />
                  </div>
                </button>
              </li>
            ))}
          </ul>
          {sessions.error ? <p className="mt-2 text-xs text-red-600">{sessions.error}</p> : null}
        </aside>

        <section className="flex min-h-[70vh] flex-col rounded-lg border border-zinc-200 bg-white">
          <div className="flex items-center justify-between border-b border-zinc-200 px-3 py-2 text-sm">
            <span className="font-medium">{detail.data?.session.title ?? "Select a session"}</span>
            {activeRun ? <Badge tone={toneForStatus(activeRun.status)}>Running…</Badge> : null}
          </div>

          <div className="flex-1 space-y-3 overflow-y-auto p-3" style={{ maxHeight: "58vh" }}>
            {messages.length === 0 ? (
              <p className="text-sm text-zinc-500">No messages yet. Say hello or ask Keeper to remind you of something.</p>
            ) : (
              messages.map((m, i) => {
                if (m.role === "tool") {
                  return (
                    <div key={i} className="text-xs text-zinc-500">
                      <span className="rounded bg-zinc-100 px-1.5 py-0.5 font-mono">
                        tool {m.tool_name ?? ""}
                      </span>{" "}
                      <span className="break-words">{m.content}</span>
                    </div>
                  );
                }
                const user = m.role === "user";
                return (
                  <div key={i} className={`flex ${user ? "justify-end" : "justify-start"}`}>
                    <div
                      className={`max-w-[85%] rounded-lg px-3 py-2 text-sm whitespace-pre-wrap ${
                        user ? "bg-zinc-900 text-white" : "bg-zinc-100 text-zinc-900"
                      }`}
                    >
                      {m.content || (m.tool_calls && m.tool_calls.length > 0 ? "(tool call)" : "(empty)")}
                      {m.tool_calls && m.tool_calls.length > 0 ? (
                        <div className="mt-1 space-y-1">
                          {m.tool_calls.map((tc) => (
                            <div key={tc.id} className="text-xs opacity-80">
                              <span className="font-mono">{tc.name}</span>{" "}
                              <Json value={tc.args} collapsible summary="args" />
                            </div>
                          ))}
                        </div>
                      ) : null}
                    </div>
                  </div>
                );
              })
            )}
            <div ref={bottomRef} />
          </div>

          {approval ? (
            <div className="border-t border-amber-200 bg-amber-50 p-3">
              <div className="text-sm font-medium text-amber-900">
                Approval needed: <span className="font-mono">{approval.tool}</span>
              </div>
              <div className="mt-1">
                <Json value={approval.args} />
              </div>
              <div className="mt-2 flex gap-2">
                <button
                  onClick={() => decide(approval.id, "approved")}
                  className="rounded bg-emerald-600 px-3 py-1 text-sm text-white hover:bg-emerald-700"
                >
                  Approve
                </button>
                <button
                  onClick={() => decide(approval.id, "denied")}
                  className="rounded bg-red-600 px-3 py-1 text-sm text-white hover:bg-red-700"
                >
                  Deny
                </button>
              </div>
            </div>
          ) : null}

          {actionError || detail.error ? (
            <p className="px-3 pt-2 text-xs text-red-600">{actionError ?? detail.error}</p>
          ) : null}

          <div className="flex items-end gap-2 border-t border-zinc-200 p-3">
            <textarea
              value={text}
              onChange={(e) => setText(e.target.value)}
              placeholder="Message Keeper…"
              rows={2}
              className="flex-1 resize-none rounded border border-zinc-300 px-2 py-1.5 text-sm outline-none focus:border-zinc-500"
            />
            <button
              onClick={send}
              disabled={sending || !text.trim() || !selected}
              className="rounded bg-zinc-900 px-4 py-2 text-sm text-white hover:bg-zinc-800 disabled:opacity-40"
            >
              {sending ? "Sending…" : "Send"}
            </button>
          </div>
        </section>
      </div>
    </div>
  );
}
