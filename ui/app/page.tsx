"use client";

import { useEffect, useRef, useState } from "react";
import { Badge, toneForStatus } from "@/components/Badge";
import { Json } from "@/components/Json";
import { Markdown } from "@/components/Markdown";
import { Time, shortId } from "@/components/Time";
import {
  EmptyState,
  InlineError,
  PageHeader,
  Panel,
  btnDanger,
  btnPrimary,
  btnSecondary,
  btnSuccess,
  inputCls,
  textareaCls,
} from "@/components/ui";
import { createSession, decideApproval, getSession, getSessions, postMessage } from "@/lib/api";
import { useLive } from "@/lib/live";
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

const SUGGESTIONS = [
  "Please remind me about the pricing draft",
  "What commitments are you tracking right now?",
  "Anything at risk this week?",
];

export default function ThreadsPage() {
  const sessions = useResource(getSessions, LIST_KINDS);
  const [selected, setSelected] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [pending, setPending] = useState<{ text: string; base: number } | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [streams, setStreams] = useState<Record<string, { session: string; text: string }>>({});
  const bottomRef = useRef<HTMLDivElement | null>(null);

  // Live token streaming: accumulate `message_delta` events per run and drop the bubble once the
  // run finishes (the persisted assistant message takes over after the refetch).
  useLive(["message_delta", "run_finished"], (ev) => {
    if (ev.kind === "message_delta") {
      const p = (ev.payload ?? {}) as { run_id?: string; session_id?: string; delta?: string };
      if (!p.run_id || !p.delta) return;
      setStreams((prev) => ({
        ...prev,
        [p.run_id!]: {
          session: p.session_id ?? "",
          text: (prev[p.run_id!]?.text ?? "") + p.delta,
        },
      }));
    } else if (ev.kind === "run_finished") {
      const p = (ev.payload ?? {}) as { run_id?: string };
      if (!p.run_id) return;
      setTimeout(() => {
        setStreams((prev) => {
          if (!(p.run_id! in prev)) return prev;
          const next = { ...prev };
          delete next[p.run_id!];
          return next;
        });
      }, 700);
    }
  });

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

  // Clear the optimistic bubble once the run has persisted the new messages.
  useEffect(() => {
    if (pending !== null && messages.length > pending.base) setPending(null);
  }, [messages.length, pending]);
  useEffect(() => {
    setPending(null);
  }, [selected]);
  useEffect(() => {
    if (pending === null) return;
    const t = setTimeout(() => setPending(null), 60000);
    return () => clearTimeout(t);
  }, [pending]);

  async function send() {
    if (!selected) {
      setActionError("Select or create a thread first.");
      return;
    }
    const trimmed = text.trim();
    if (!trimmed) return;
    setSending(true);
    setActionError(null);
    try {
      await postMessage(selected, trimmed);
      setText("");
      setPending({ text: trimmed, base: messages.length });
      detail.refresh();
      sessions.refresh();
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
        subtitle="Talk to Keeper, follow its reasoning, and approve or deny deferred tool calls."
        meta={
          <>
            {activeRun ? (
              <Badge tone="amber">
                <span className="pulse-dot text-accent" /> run in progress
              </Badge>
            ) : null}
            <button onClick={newThread} className={btnSecondary}>
              + New thread
            </button>
          </>
        }
      />

      <div className="grid gap-5 lg:grid-cols-[270px_1fr]">
        <Panel title="Sessions" bodyClassName="p-2">
          <ul className="space-y-1">
            {(sessions.data ?? []).map((s) => {
              const active = selected === s.id;
              return (
                <li key={s.id}>
                  <button
                    onClick={() => setSelected(s.id)}
                    className={`group relative w-full rounded-lg px-3 py-2 text-left transition ${
                      active
                        ? "bg-accent/10 ring-1 ring-accent/30"
                        : "hover:bg-ink-800/70"
                    }`}
                  >
                    {active ? (
                      <span className="absolute inset-y-2 left-0 w-0.5 rounded-full bg-accent" />
                    ) : null}
                    <div className={`truncate text-sm font-medium ${active ? "text-accent" : "text-mist"}`}>
                      {s.title}
                    </div>
                    <div className="mt-0.5 flex items-center gap-1.5 text-[11px] text-mist-faint">
                      <span className="font-mono">{shortId(s.id)}</span>
                      <span>·</span>
                      <Time ms={s.last_active_at} />
                    </div>
                  </button>
                </li>
              );
            })}
          </ul>
          {sessions.error ? <div className="p-2"><InlineError>{sessions.error}</InlineError></div> : null}
        </Panel>

        <Panel
          title={detail.data?.session.title ?? "Conversation"}
          subtitle={detail.data ? `session ${detail.data.session.id}` : undefined}
          action={
            activeRun ? (
              <Badge tone="amber">
                <span className="pulse-dot text-accent" /> running · {activeRun.trigger}
              </Badge>
            ) : (
              <Badge tone="green">idle</Badge>
            )
          }
          bodyClassName="flex flex-col"
        >
          <div className="max-h-[52vh] min-h-[320px] flex-1 space-y-4 overflow-y-auto p-4">
            {messages.length === 0 ? (
              <EmptyState
                title="No messages yet."
                hint="Ask Keeper to note a commitment, or pick one of the starters below."
              />
            ) : (
              messages.map((m, i) => {
                if (m.role === "tool") {
                  return (
                    <div key={i} className="flex items-start gap-2 pl-9 text-[11px] text-mist-faint">
                      <span className="mt-px rounded border border-line/70 bg-ink-850/70 px-1.5 py-0.5 font-mono text-[10px] text-sky">
                        {m.tool_name ?? "tool"}
                      </span>
                      <span className="break-all font-mono leading-relaxed line-clamp-3">
                        {m.content}
                      </span>
                    </div>
                  );
                }
                if (m.role === "user") {
                  if (/^\[(timer|note_changed|webhook|seed|[a-z_]+\/[a-z_]+)\]/i.test(m.content)) {
                    return (
                      <div key={i} className="flex justify-center">
                        <span className="inline-flex max-w-full items-center gap-1.5 truncate rounded-full border border-line/70 bg-ink-850/60 px-2.5 py-1 font-mono text-[10px] text-mist-faint">
                          <span className="text-accent">⚡</span>
                          wake event · {m.content}
                        </span>
                      </div>
                    );
                  }
                  return (
                    <div key={i} className="flex justify-end">
                      <div className="max-w-[82%] rounded-2xl rounded-br-md border border-accent/25 bg-accent/10 px-3.5 py-2.5 text-sm text-mist whitespace-pre-wrap">
                        {m.content}
                      </div>
                    </div>
                  );
                }
                if (!m.content.trim() && (!m.tool_calls || m.tool_calls.length === 0)) {
                  return null;
                }
                return (
                  <div key={i} className="flex items-start gap-2.5">
                    <span className="mt-0.5 flex h-6 w-6 shrink-0 items-center justify-center rounded-md bg-gradient-to-br from-accent to-rose text-[11px] font-black text-ink-950">
                      K
                    </span>
                    <div className="min-w-0 flex-1 rounded-2xl rounded-tl-md border border-line/70 bg-ink-850/60 px-3.5 py-2.5">
                      {m.content ? (
                        <Markdown text={m.content} />
                      ) : m.tool_calls && m.tool_calls.length > 0 ? null : (
                        <span className="text-xs text-mist-faint">…</span>
                      )}
                      {m.tool_calls && m.tool_calls.length > 0 ? (
                        <div className="mt-2 flex flex-wrap gap-1.5">
                          {m.tool_calls.map((tc) => (
                            <span
                              key={tc.id}
                              className="inline-flex items-center gap-1 rounded-md border border-sky/25 bg-sky/10 px-2 py-0.5 font-mono text-[11px] text-sky"
                            >
                              ⇢ {tc.name}
                              <Json value={tc.args} collapsible summary="args" />
                            </span>
                          ))}
                        </div>
                      ) : null}
                    </div>
                  </div>
                );
              })
            )}
            {Object.entries(streams)
              .filter(([, s]) => !selected || s.session === selected)
              .map(([runId, s]) => (
                <div key={`stream-${runId}`} className="flex items-start gap-2.5">
                  <span className="mt-0.5 flex h-6 w-6 shrink-0 items-center justify-center rounded-md bg-gradient-to-br from-accent to-rose text-[11px] font-black text-ink-950">
                    K
                  </span>
                  <div className="min-w-0 flex-1 rounded-2xl rounded-tl-md border border-accent/30 bg-ink-850/60 px-3.5 py-2.5">
                    <div className="whitespace-pre-wrap text-sm text-mist">
                      {s.text}
                      <span className="ml-0.5 inline-block h-4 w-1.5 animate-pulse rounded-sm bg-accent align-text-bottom" />
                    </div>
                    <div className="mt-1 text-[10px] uppercase tracking-wider text-accent/80">streaming…</div>
                  </div>
                </div>
              ))}
            {pending ? (
              <div className="flex justify-end">
                <div className="max-w-[82%] rounded-2xl rounded-br-md border border-accent/25 bg-accent/10 px-3.5 py-2.5 text-sm text-mist whitespace-pre-wrap opacity-80">
                  {pending.text}
                  <span className="mt-1 flex items-center gap-1.5 text-[10px] text-accent">
                    <span className="pulse-dot text-accent" />
                    {activeRun && activeRun.trigger !== "event"
                      ? `queued behind a background run (${activeRun.trigger}) — preempting at its next step`
                      : "delivered — waking Keeper…"}
                  </span>
                </div>
              </div>
            ) : null}
            <div ref={bottomRef} />
          </div>

          {approval ? (
            <div className="mx-4 mb-3 rounded-xl border border-accent/40 bg-accent/[0.07] p-4 shadow-[0_0_40px_-18px_rgba(255,180,84,0.8)]">
              <div className="flex flex-wrap items-center gap-2">
                <Badge tone="amber">approval required</Badge>
                <span className="font-mono text-sm text-accent">{approval.tool}</span>
                <span className="text-xs text-mist-faint">requested <Time ms={approval.created_at} /></span>
              </div>
              <p className="mt-2 text-xs text-mist-dim">
                Keeper is waiting before running this tool. Approving resumes the run; denying returns a
                “denied by user” result to the model.
              </p>
              <div className="mt-2">
                <Json value={approval.args} />
              </div>
              <div className="mt-3 flex gap-2">
                <button onClick={() => decide(approval.id, "approved")} className={btnSuccess}>
                  ✓ Approve &amp; resume
                </button>
                <button onClick={() => decide(approval.id, "denied")} className={btnDanger}>
                  ✕ Deny
                </button>
              </div>
            </div>
          ) : null}

          {actionError || detail.error ? (
            <div className="px-4 pb-2">
              <InlineError>{actionError ?? detail.error}</InlineError>
            </div>
          ) : null}

          <div className="border-t border-line/70 p-4">
            {pending ? (
              <div className="mb-2 inline-flex items-center gap-2 rounded-full border border-accent/30 bg-accent/10 px-3 py-1 text-xs text-accent">
                <span className="pulse-dot text-accent" />
                {activeRun && activeRun.trigger !== "event"
                  ? `Keeper is busy with a background run (${activeRun.trigger}); your message will preempt it at the next step…`
                  : "Message queued — waking Keeper now…"}
              </div>
            ) : null}
            {messages.length === 0 ? (
              <div className="mb-3 flex flex-wrap gap-2">
                {SUGGESTIONS.map((s) => (
                  <button
                    key={s}
                    onClick={() => setText(s)}
                    className="rounded-full border border-line bg-ink-850/60 px-3 py-1 text-xs text-mist-dim transition hover:border-accent/40 hover:text-mist"
                  >
                    {s}
                  </button>
                ))}
              </div>
            ) : null}
            <div className="flex items-end gap-2">
              <textarea
                value={text}
                onChange={(e) => setText(e.target.value)}
                onKeyDown={(e) => {
                  if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                    e.preventDefault();
                    void send();
                  }
                }}
                placeholder="Message Keeper…  (⌘/Ctrl+Enter to send)"
                rows={2}
                className={`${textareaCls} font-sans text-sm`}
              />
              <button
                onClick={send}
                disabled={sending || !text.trim() || !selected}
                className={`${btnPrimary} h-[52px] px-5`}
              >
                {sending ? "Sending…" : "Send"}
              </button>
            </div>
          </div>
        </Panel>
      </div>
    </div>
  );
}
