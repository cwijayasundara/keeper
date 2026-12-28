"use client";

import { useEffect, useState } from "react";
import { Badge } from "@/components/Badge";
import { PageHeader } from "@/components/PageHeader";
import { Time } from "@/components/Time";
import {
  getMemory,
  getMemoryFile,
  getMemoryVersion,
  getMemoryVersions,
  putMemoryFile,
} from "@/lib/api";
import { useResource } from "@/lib/useResource";
import type { MemoryVersion } from "@/lib/types";

export default function MemoryPage() {
  const files = useResource(getMemory, ["memory_changed"]);
  const [selected, setSelected] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const [viewed, setViewed] = useState<MemoryVersion | null>(null);
  const [newPath, setNewPath] = useState("");
  const [newContent, setNewContent] = useState("");
  const [error, setError] = useState<string | null>(null);

  const list = files.data ?? [];
  useEffect(() => {
    if (!selected && list.length > 0) setSelected(list[0].path);
  }, [list, selected]);

  const file = useResource(
    () => (selected ? getMemoryFile(selected) : Promise.resolve(null)),
    ["memory_changed"],
    [selected],
  );
  const versions = useResource(
    () => (selected ? getMemoryVersions(selected) : Promise.resolve([])),
    ["memory_changed"],
    [selected],
  );

  useEffect(() => {
    setEditing(false);
    setViewed(null);
  }, [selected]);

  async function save() {
    if (!selected) return;
    setError(null);
    try {
      await putMemoryFile(selected, draft);
      setEditing(false);
      file.refresh();
      versions.refresh();
      files.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function createFile() {
    if (!newPath.trim()) return;
    setError(null);
    try {
      await putMemoryFile(newPath.trim(), newContent);
      setSelected(newPath.trim());
      setNewPath("");
      setNewContent("");
      files.refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function viewVersion(version: number) {
    if (!selected) return;
    setError(null);
    try {
      setViewed(await getMemoryVersion(selected, version));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  return (
    <div>
      <PageHeader
        title="Memory"
        subtitle="Versioned markdown the agent reads and writes. Dreams and tool calls create new versions."
      />
      <div className="grid gap-4 md:grid-cols-[240px_1fr]">
        <aside className="rounded-lg border border-zinc-200 bg-white p-3">
          <div className="mb-2 text-xs font-semibold uppercase tracking-wide text-zinc-500">Files</div>
          <ul className="space-y-1">
            {list.map((m) => (
              <li key={m.path}>
                <button
                  onClick={() => setSelected(m.path)}
                  className={`w-full rounded px-2 py-1.5 text-left text-sm ${selected === m.path ? "bg-zinc-900 text-white" : "hover:bg-zinc-100"}`}
                >
                  <div className="truncate font-mono text-xs">{m.path}</div>
                  <div className={`text-[11px] ${selected === m.path ? "text-zinc-300" : "text-zinc-500"}`}>
                    v{m.version} · {m.bytes} B · <Time ms={m.updated_at} />
                  </div>
                </button>
              </li>
            ))}
          </ul>
          <div className="mt-4 border-t border-zinc-200 pt-3">
            <div className="mb-1 text-xs font-semibold uppercase tracking-wide text-zinc-500">New file</div>
            <input value={newPath} onChange={(e) => setNewPath(e.target.value)} placeholder="tasks/new.md" className="mb-1 w-full rounded border border-zinc-300 px-2 py-1 font-mono text-xs" />
            <textarea value={newContent} onChange={(e) => setNewContent(e.target.value)} rows={3} placeholder="content" className="mb-1 w-full rounded border border-zinc-300 px-2 py-1 text-xs" />
            <button onClick={createFile} className="rounded border border-zinc-300 px-2 py-1 text-xs hover:bg-zinc-50">Create</button>
          </div>
        </aside>

        <section className="space-y-4">
          {error ? <p className="text-sm text-red-600">{error}</p> : null}
          <div className="rounded-lg border border-zinc-200 bg-white p-3">
            <div className="mb-2 flex items-center gap-2 text-sm">
              <span className="font-mono text-xs">{selected ?? "—"}</span>
              {file.data ? <Badge>v{file.data.version}</Badge> : null}
              {file.data?.updated_by_run ? <Badge tone="blue">by run {file.data.updated_by_run.slice(0, 8)}</Badge> : null}
              <div className="ml-auto flex gap-2">
                {editing ? (
                  <>
                    <button onClick={save} className="rounded bg-zinc-900 px-3 py-1 text-xs text-white">Save</button>
                    <button onClick={() => setEditing(false)} className="rounded border border-zinc-300 px-3 py-1 text-xs">Cancel</button>
                  </>
                ) : (
                  <button
                    onClick={() => {
                      setDraft(file.data?.content ?? "");
                      setEditing(true);
                    }}
                    disabled={!file.data}
                    className="rounded border border-zinc-300 px-3 py-1 text-xs hover:bg-zinc-50 disabled:opacity-40"
                  >
                    Edit
                  </button>
                )}
              </div>
            </div>
            {editing ? (
              <textarea value={draft} onChange={(e) => setDraft(e.target.value)} rows={12} className="w-full rounded border border-zinc-300 p-2 font-mono text-xs" />
            ) : (
              <pre className="overflow-x-auto rounded bg-zinc-50 p-3 font-mono text-xs whitespace-pre-wrap">{file.data?.content ?? (file.loading ? "Loading…" : "Select a file")}</pre>
            )}
          </div>

          <div className="rounded-lg border border-zinc-200 bg-white p-3">
            <div className="mb-2 text-sm font-medium">Versions</div>
            <ul className="space-y-1 text-xs">
              {(versions.data ?? []).slice().reverse().map((v) => (
                <li key={v.version} className="flex items-center gap-2">
                  <button onClick={() => viewVersion(v.version)} className="rounded border border-zinc-300 px-2 py-0.5 font-mono hover:bg-zinc-50">
                    v{v.version}
                  </button>
                  <Time ms={v.created_at} />
                  <span className="text-zinc-500">{v.run_id ? `run ${v.run_id.slice(0, 8)}` : "user edit"}</span>
                </li>
              ))}
              {(versions.data ?? []).length === 0 ? <li className="text-zinc-500">No versions.</li> : null}
            </ul>
            {viewed ? (
              <div className="mt-3">
                <div className="mb-1 text-xs text-zinc-500">
                  content of v{viewed.version} <button onClick={() => setViewed(null)} className="ml-2 text-sky-700 hover:underline">close</button>
                </div>
                <pre className="overflow-x-auto rounded bg-zinc-50 p-3 font-mono text-xs whitespace-pre-wrap">{viewed.content}</pre>
              </div>
            ) : null}
          </div>
        </section>
      </div>
    </div>
  );
}
