"use client";

import { useEffect, useState } from "react";
import { Badge } from "@/components/Badge";
import { Time } from "@/components/Time";
import {
  EmptyState,
  InlineError,
  PageHeader,
  Panel,
  btnPrimary,
  btnSecondary,
  btnSmall,
  inputCls,
  monoInputCls,
  textareaCls,
} from "@/components/ui";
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
        subtitle="Versioned markdown Keeper reads at wake-up and edits as it learns. Every write and dream creates a version."
        meta={<Badge tone="violet">{list.length} files</Badge>}
      />
      {error ? <div className="mb-4"><InlineError>{error}</InlineError></div> : null}
      <div className="grid gap-5 lg:grid-cols-[290px_1fr]">
        <div className="space-y-5">
          <Panel title="Files" bodyClassName="p-2">
            <ul className="space-y-1">
              {list.map((m) => {
                const active = selected === m.path;
                return (
                  <li key={m.path}>
                    <button
                      onClick={() => setSelected(m.path)}
                      className={`relative w-full rounded-lg px-3 py-2 text-left transition ${
                        active ? "bg-accent/10 ring-1 ring-accent/30" : "hover:bg-ink-800/70"
                      }`}
                    >
                      {active ? <span className="absolute inset-y-2 left-0 w-0.5 rounded-full bg-accent" /> : null}
                      <div className={`truncate font-mono text-xs ${active ? "text-accent" : "text-mist"}`}>
                        {m.path}
                      </div>
                      <div className="mt-0.5 flex flex-wrap items-center gap-1.5 text-[11px] text-mist-faint">
                        <span className="rounded bg-ink-800 px-1.5 py-0.5 font-mono">v{m.version}</span>
                        <span>{m.bytes} B</span>
                        <Time ms={m.updated_at} />
                      </div>
                    </button>
                  </li>
                );
              })}
            </ul>
            {list.length === 0 ? <p className="p-3 text-xs text-mist-faint">No memory files yet.</p> : null}
          </Panel>
          <Panel title="New file" bodyClassName="space-y-2 p-4">
            <input
              value={newPath}
              onChange={(e) => setNewPath(e.target.value)}
              placeholder="tasks/new-commitment.md"
              className={monoInputCls}
            />
            <textarea
              value={newContent}
              onChange={(e) => setNewContent(e.target.value)}
              rows={3}
              placeholder="markdown content"
              className={textareaCls}
            />
            <button onClick={createFile} disabled={!newPath.trim()} className={btnSecondary}>
              Create file
            </button>
          </Panel>
        </div>

        <div className="space-y-5">
          <Panel
            title={selected ?? "Select a file"}
            subtitle={file.data ? `updated ${new Date(file.data.updated_at).toISOString().slice(0, 19).replace("T", " ")}` : undefined}
            action={
              <>
                {file.data ? <Badge tone="blue">v{file.data.version}</Badge> : null}
                {file.data?.updated_by_run ? (
                  <Badge tone="violet">run {file.data.updated_by_run.slice(0, 8)}</Badge>
                ) : null}
                {editing ? (
                  <>
                    <button onClick={save} className={btnPrimary}>
                      Save
                    </button>
                    <button onClick={() => setEditing(false)} className={btnSecondary}>
                      Cancel
                    </button>
                  </>
                ) : (
                  <button
                    onClick={() => {
                      setDraft(file.data?.content ?? "");
                      setEditing(true);
                    }}
                    disabled={!file.data}
                    className={btnSecondary}
                  >
                    Edit
                  </button>
                )}
              </>
            }
            bodyClassName="p-4"
          >
            {editing ? (
              <textarea
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                rows={16}
                className={textareaCls}
              />
            ) : (
              <pre className="max-h-[420px] overflow-auto rounded-lg border border-line/70 bg-ink-950/80 p-4 font-mono text-xs leading-relaxed whitespace-pre-wrap text-mist-dim">
                {file.data?.content ?? (file.loading ? "Loading…" : "Select a file to inspect its content.")}
              </pre>
            )}
            {file.error ? <div className="mt-3"><InlineError>{file.error}</InlineError></div> : null}
          </Panel>

          <Panel title="Version history" bodyClassName="p-4">
            {(versions.data ?? []).length === 0 ? (
              <EmptyState title="No versions." />
            ) : (
              <ul className="space-y-2">
                {(versions.data ?? [])
                  .slice()
                  .reverse()
                  .map((v) => (
                    <li key={v.version} className="flex flex-wrap items-center gap-2 text-xs">
                      <button onClick={() => viewVersion(v.version)} className={btnSmall}>
                        v{v.version}
                      </button>
                      <Time ms={v.created_at} />
                      <span className="text-mist-faint">
                        {v.run_id ? `run ${v.run_id.slice(0, 8)}` : "user edit"}
                      </span>
                      <span className="text-mist-faint">· {v.content.length} chars</span>
                    </li>
                  ))}
              </ul>
            )}
            {viewed ? (
              <div className="mt-4">
                <div className="mb-1.5 flex items-center gap-2 text-xs text-mist-faint">
                  <Badge tone="blue">v{viewed.version}</Badge>
                  <span>snapshot</span>
                  <button onClick={() => setViewed(null)} className="ml-auto text-sky hover:text-accent">
                    close
                  </button>
                </div>
                <pre className="max-h-64 overflow-auto rounded-lg border border-line/70 bg-ink-950/80 p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap text-mist-dim">
                  {viewed.content || "(deleted)"}
                </pre>
              </div>
            ) : null}
          </Panel>
        </div>
      </div>
    </div>
  );
}
