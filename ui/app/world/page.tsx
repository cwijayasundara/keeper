"use client";

import { useEffect, useState } from "react";
import { Badge, toneForStatus } from "@/components/Badge";
import { Json } from "@/components/Json";
import { PageHeader } from "@/components/PageHeader";
import { Time } from "@/components/Time";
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
        subtitle="The outside world: workspace notes, simulated external actions, raw inbox events."
      />
      {error ? <p className="mb-3 text-sm text-red-600">{error}</p> : null}

      <div className="mb-6 grid gap-4 md:grid-cols-[230px_1fr]">
        <section className="rounded-lg border border-zinc-200 bg-white p-3">
          <div className="mb-2 text-xs font-semibold uppercase tracking-wide text-zinc-500">Notes</div>
          <ul className="space-y-1">
            {noteList.map((n) => (
              <li key={n.name}>
                <button
                  onClick={() => { setSelectedNote(n.name); setNoteResult(null); }}
                  className={`w-full rounded px-2 py-1.5 text-left font-mono text-xs ${selectedNote === n.name ? "bg-zinc-900 text-white" : "hover:bg-zinc-100"}`}
                >
                  {n.name}
                </button>
              </li>
            ))}
          </ul>
          <div className="mt-4 border-t border-zinc-200 pt-3">
            <div className="mb-1 text-xs font-semibold uppercase tracking-wide text-zinc-500">New note</div>
            <input value={newName} onChange={(e) => setNewName(e.target.value)} placeholder="note.md" className="mb-1 w-full rounded border border-zinc-300 px-2 py-1 font-mono text-xs" />
            <textarea value={newContent} onChange={(e) => setNewContent(e.target.value)} rows={3} placeholder="content" className="mb-1 w-full rounded border border-zinc-300 px-2 py-1 text-xs" />
            <button onClick={createNote} className="rounded border border-zinc-300 px-2 py-1 text-xs hover:bg-zinc-50">Create</button>
          </div>
        </section>

        <section className="rounded-lg border border-zinc-200 bg-white p-3">
          <div className="mb-2 flex items-center gap-2 text-sm">
            <span className="font-mono text-xs">{selectedNote ?? "—"}</span>
            <button onClick={saveNote} disabled={!selectedNote} className="ml-auto rounded bg-zinc-900 px-3 py-1 text-xs text-white disabled:opacity-40">
              Save note
            </button>
            {noteResult ? <span className="text-xs text-zinc-500">{noteResult}</span> : null}
          </div>
          <textarea value={noteDraft} onChange={(e) => setNoteDraft(e.target.value)} rows={8} className="w-full rounded border border-zinc-300 p-2 text-sm" />
        </section>
      </div>

      <section className="mb-6">
        <h2 className="mb-2 text-sm font-semibold">Sent reminders (simulated external action)</h2>
        <div className="overflow-x-auto rounded-lg border border-zinc-200 bg-white">
          <table className="w-full text-left text-sm">
            <thead className="border-b border-zinc-200 text-xs uppercase tracking-wide text-zinc-500">
              <tr>
                <th className="px-3 py-2">When</th>
                <th className="px-3 py-2">Commitment</th>
                <th className="px-3 py-2">Note</th>
              </tr>
            </thead>
            <tbody>
              {(reminders.data ?? []).map((r) => (
                <tr key={r.id} className="border-b border-zinc-100 last:border-0">
                  <td className="px-3 py-2"><Time ms={r.sent_at} /></td>
                  <td className="px-3 py-2">{r.commitment}</td>
                  <td className="px-3 py-2 text-zinc-600">{r.note}</td>
                </tr>
              ))}
              {(reminders.data ?? []).length === 0 ? (
                <tr><td colSpan={3} className="px-3 py-3 text-sm text-zinc-500">Nothing sent yet.</td></tr>
              ) : null}
            </tbody>
          </table>
        </div>
      </section>

      <section className="mb-6 rounded-lg border border-zinc-200 bg-white p-3">
        <h2 className="mb-2 text-sm font-semibold">Inject event</h2>
        <div className="grid gap-2 md:grid-cols-4">
          <input value={kind} onChange={(e) => setKind(e.target.value)} placeholder="kind (e.g. webhook, timer, note_changed)" className="rounded border border-zinc-300 px-2 py-1.5 font-mono text-xs" />
          <input value={sessionId} onChange={(e) => setSessionId(e.target.value)} placeholder="session (blank = new thread)" className="rounded border border-zinc-300 px-2 py-1.5 font-mono text-xs" />
          <input value={priority} onChange={(e) => setPriority(e.target.value)} placeholder="priority" className="rounded border border-zinc-300 px-2 py-1.5 font-mono text-xs" />
          <input value={dedupe} onChange={(e) => setDedupe(e.target.value)} placeholder="dedupe key (optional)" className="rounded border border-zinc-300 px-2 py-1.5 font-mono text-xs" />
          <textarea value={payload} onChange={(e) => setPayload(e.target.value)} rows={3} className="rounded border border-zinc-300 px-2 py-1.5 font-mono text-xs md:col-span-4" />
        </div>
        <div className="mt-2 flex items-center gap-3">
          <button onClick={inject} className="rounded bg-zinc-900 px-3 py-1.5 text-sm text-white">Inject</button>
          {eventResult ? <span className="text-xs text-zinc-600">{eventResult}</span> : null}
        </div>
      </section>

      <section>
        <h2 className="mb-2 text-sm font-semibold">Inbox events</h2>
        <div className="overflow-x-auto rounded-lg border border-zinc-200 bg-white">
          <table className="w-full text-left text-xs">
            <thead className="border-b border-zinc-200 uppercase tracking-wide text-zinc-500">
              <tr>
                <th className="px-2 py-2">#</th>
                <th className="px-2 py-2">Source</th>
                <th className="px-2 py-2">Kind</th>
                <th className="px-2 py-2">Session</th>
                <th className="px-2 py-2">Prio</th>
                <th className="px-2 py-2">Status</th>
                <th className="px-2 py-2">Att</th>
                <th className="px-2 py-2">Created</th>
                <th className="px-2 py-2">Payload</th>
              </tr>
            </thead>
            <tbody>
              {(events.data ?? []).map((e) => (
                <tr key={e.id} className="border-b border-zinc-100 align-top last:border-0">
                  <td className="px-2 py-2 font-mono">{e.id}</td>
                  <td className="px-2 py-2">{e.source}</td>
                  <td className="px-2 py-2 font-mono">{e.kind}</td>
                  <td className="px-2 py-2 font-mono">{e.session_id ?? "null"}</td>
                  <td className="px-2 py-2 font-mono">{e.priority}</td>
                  <td className="px-2 py-2"><Badge tone={toneForStatus(e.status)}>{e.status}</Badge></td>
                  <td className="px-2 py-2 font-mono">{e.attempts}</td>
                  <td className="px-2 py-2"><Time ms={e.created_at} /></td>
                  <td className="max-w-[260px] px-2 py-2"><Json value={e.payload} collapsible summary="payload" /></td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>
    </div>
  );
}
