"use client";

import { useEffect, useState } from "react";
import { Badge, toneForStatus } from "@/components/Badge";
import { Json } from "@/components/Json";
import { Time, shortId } from "@/components/Time";
import {
  EmptyState,
  InlineError,
  PageHeader,
  Panel,
  btnPrimary,
  btnSecondary,
  inputCls,
  monoInputCls,
  textareaCls,
} from "@/components/ui";
import { getEvents, getNote, getNotes, getReminders, postEvent, putNote } from "@/lib/api";
import { useResource } from "@/lib/useResource";

export default function WorldPage() {
  const notes = useResource(getNotes, ["note_changed"]);
  const reminders = useResource(getReminders, ["run_finished", "approval_decided"]);
  const events = useResource(getEvents, [
    "event_enqueued",
    "run_started",
    "run_finished",
    "approval_decided",
    "timer_changed",
  ]);

  const [selectedNote, setSelectedNote] = useState<string | null>(null);
  const [noteDraft, setNoteDraft] = useState("");
  const [noteResult, setNoteResult] = useState<string | null>(null);
  const [newName, setNewName] = useState("");
  const [newContent, setNewContent] = useState("");

  const [kind, setKind] = useState("webhook");
  const [sessionId, setSessionId] = useState("main");
  const [priority, setPriority] = useState("50");
  const [payload, setPayload] = useState('{"name":"*"}');
  const [dedupe, setDedupe] = useState("");
  const [eventResult, setEventResult] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const noteList = notes.data ?? [];
  useEffect(() => {
    if (!selectedNote && noteList.length > 0) setSelectedNote(noteList[0].name);
  }, [noteList, selectedNote]);

  const note = useResource(
    () => (selectedNote ? getNote(selectedNote) : Promise.resolve(null)),
    ["note_changed"],
    [selectedNote],
  );

  useEffect(() => {
    if (note.data) setNoteDraft(note.data.content);
  }, [note.data]);

  async function saveNote() {
    if (!selectedNote) return;
    setError(null);
    try {
      const r = await putNote(selectedNote, noteDraft);
      setNoteResult(r.changed ? "changed — event enqueued" : "unchanged — no event");
      notes.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function createNote() {
    if (!newName.trim()) return;
    setError(null);
    try {
      const r = await putNote(newName.trim(), newContent);
      setNoteResult(r.changed ? "changed — event enqueued" : "unchanged — no event");
      setSelectedNote(newName.trim());
      setNewName("");
      setNewContent("");
      notes.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function inject() {
    setError(null);
    setEventResult(null);
    let parsed: unknown;
    try {
      parsed = JSON.parse(payload);
    } catch (e) {
      setError(`payload is not valid JSON: ${e instanceof Error ? e.message : String(e)}`);
      return;
    }
    try {
      const r = await postEvent({
        kind: kind.trim(),
        session_id: sessionId.trim() ? sessionId.trim() : null,
        priority: priority.trim() ? Number(priority) : undefined,
        payload: parsed,
        dedupe_key: dedupe.trim() ? dedupe.trim() : undefined,
      });
      setEventResult(r.deduped ? `deduped (event ${r.event_id ?? "—"})` : `enqueued event ${r.event_id}`);
      events.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  return (
    <div>
      <PageHeader
        title="World"
        subtitle="The agent's environment: workspace notes, simulated external actions, and the raw inbox."
        meta={<Badge tone="blue">{events.data?.length ?? 0} events</Badge>}
      />
      {error ? <div className="mb-4"><InlineError>{error}</InlineError></div> : null}

      <div className="mb-5 grid gap-5 lg:grid-cols-[300px_1fr]">
        <Panel
          title="Workspace notes"
          subtitle="read-only inputs Keeper inspects"
          bodyClassName="p-2"
          action={<Badge tone="gray">{noteList.length}</Badge>}
        >
          <ul className="space-y-1">
            {noteList.map((n) => {
              const active = selectedNote === n.name;
              return (
                <li key={n.name}>
                  <button
                    onClick={() => {
                      setSelectedNote(n.name);
                      setNoteResult(null);
                    }}
                    className={`w-full rounded-lg px-3 py-2 text-left font-mono text-xs transition ${
                      active ? "bg-accent/10 text-accent ring-1 ring-accent/30" : "text-mist hover:bg-ink-800/70"
                    }`}
                  >
                    {n.name}
                    <span className="mt-0.5 block font-sans text-[11px] text-mist-faint">
                      updated <Time ms={n.updated_at} />
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
          <div className="mt-3 space-y-2 border-t border-line/60 p-2 pt-3">
            <div className="text-[11px] uppercase tracking-wider text-mist-faint">New note</div>
            <input
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              placeholder="note.md"
              className={monoInputCls}
            />
            <textarea
              value={newContent}
              onChange={(e) => setNewContent(e.target.value)}
              rows={3}
              placeholder="content"
              className={textareaCls}
            />
            <button onClick={createNote} disabled={!newName.trim()} className={btnSecondary}>
              Create note
            </button>
          </div>
        </Panel>

        <Panel
          title={selectedNote ?? "Select a note"}
          subtitle="saving changes emits a note_changed event for the agent"
          action={
            <>
              {noteResult ? <span className="text-xs text-mint">{noteResult}</span> : null}
              <button onClick={saveNote} disabled={!selectedNote} className={btnPrimary}>
                Save note
              </button>
            </>
          }
          bodyClassName="p-4"
        >
          <textarea
            value={noteDraft}
            onChange={(e) => setNoteDraft(e.target.value)}
            rows={12}
            className={`${textareaCls} font-sans text-sm`}
          />
        </Panel>
      </div>

      <div className="mb-5 grid gap-5 lg:grid-cols-2">
        <Panel title="Sent reminders" subtitle="simulated external action (ask-gated tool)" bodyClassName="p-0">
          <div className="overflow-x-auto">
            <table className="w-full text-left text-sm">
              <thead className="border-b border-line/70 text-[11px] uppercase tracking-[0.14em] text-mist-faint">
                <tr>
                  <th className="px-4 py-2.5 font-medium">When</th>
                  <th className="px-3 py-2.5 font-medium">Commitment</th>
                  <th className="px-3 py-2.5 font-medium">Note</th>
                </tr>
              </thead>
              <tbody>
                {(reminders.data ?? []).map((r) => (
                  <tr key={r.id} className="border-b border-line/40 last:border-0">
                    <td className="px-4 py-2.5"><Time ms={r.sent_at} /></td>
                    <td className="px-3 py-2.5 text-xs text-mist">{r.commitment}</td>
                    <td className="px-3 py-2.5 text-xs text-mist-dim">{r.note}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          {(reminders.data ?? []).length === 0 ? (
            <div className="p-4">
              <EmptyState title="Nothing sent yet." hint="Approve a send_reminder tool call in Threads." />
            </div>
          ) : null}
        </Panel>

        <Panel title="Inject event" subtitle="webhook-style entry point into the inbox" bodyClassName="p-4">
          <div className="grid gap-3 sm:grid-cols-2">
            <label className="block">
              <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Kind</span>
              <input value={kind} onChange={(e) => setKind(e.target.value)} className={monoInputCls} />
            </label>
            <label className="block">
              <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Session</span>
              <input value={sessionId} onChange={(e) => setSessionId(e.target.value)} className={monoInputCls} />
            </label>
            <label className="block">
              <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Priority</span>
              <input value={priority} onChange={(e) => setPriority(e.target.value)} className={monoInputCls} />
            </label>
            <label className="block">
              <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Dedupe key</span>
              <input value={dedupe} onChange={(e) => setDedupe(e.target.value)} placeholder="optional" className={monoInputCls} />
            </label>
            <label className="block sm:col-span-2">
              <span className="mb-1 block text-[11px] uppercase tracking-wider text-mist-faint">Payload (JSON)</span>
              <textarea value={payload} onChange={(e) => setPayload(e.target.value)} rows={3} className={textareaCls} />
            </label>
          </div>
          <div className="mt-3 flex flex-wrap items-center gap-3">
            <button onClick={inject} className={btnPrimary}>
              Inject event
            </button>
            {eventResult ? <span className="text-xs text-mint">{eventResult}</span> : null}
          </div>
        </Panel>
      </div>

      <Panel title="Inbox events" subtitle="durable queue — priority, dedupe, attempts, status" bodyClassName="p-0">
        <div className="max-h-[420px] overflow-auto">
          <table className="w-full text-left text-xs">
            <thead className="sticky top-0 border-b border-line/70 bg-ink-900/95 text-[10px] uppercase tracking-[0.14em] text-mist-faint backdrop-blur">
              <tr>
                <th className="px-3 py-2 font-medium">#</th>
                <th className="px-2 py-2 font-medium">Source</th>
                <th className="px-2 py-2 font-medium">Kind</th>
                <th className="px-2 py-2 font-medium">Session</th>
                <th className="px-2 py-2 text-right font-medium">Prio</th>
                <th className="px-2 py-2 font-medium">Status</th>
                <th className="px-2 py-2 text-right font-medium">Att</th>
                <th className="px-2 py-2 font-medium">Created</th>
                <th className="px-2 py-2 font-medium">Payload</th>
              </tr>
            </thead>
            <tbody>
              {(events.data ?? []).map((e) => (
                <tr key={e.id} className="border-b border-line/40 align-top last:border-0 hover:bg-ink-850/50">
                  <td className="px-3 py-2 font-mono text-mist-faint">{e.id}</td>
                  <td className="px-2 py-2 text-mist-dim">{e.source}</td>
                  <td className="px-2 py-2 font-mono text-mist">{e.kind}</td>
                  <td className="px-2 py-2 font-mono text-mist-dim">{shortId(e.session_id)}</td>
                  <td className="px-2 py-2 text-right font-mono text-mist-dim">{e.priority}</td>
                  <td className="px-2 py-2"><Badge tone={toneForStatus(e.status)}>{e.status}</Badge></td>
                  <td className="px-2 py-2 text-right font-mono text-mist-dim">{e.attempts}</td>
                  <td className="px-2 py-2"><Time ms={e.created_at} /></td>
                  <td className="max-w-[260px] px-2 py-2"><Json value={e.payload} collapsible summary="payload" /></td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        {(events.data ?? []).length === 0 ? (
          <div className="p-4"><EmptyState title="No events yet." /></div>
        ) : null}
      </Panel>
    </div>
  );
}
