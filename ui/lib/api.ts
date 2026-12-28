import type {
  Approval,
  ControlState,
  EvalsSummary,
  EventRow,
  GoalDetail,
  GoalRow,
  GoalsResponse,
  MemoryFile,
  MemoryMeta,
  MemoryVersion,
  Metrics,
  Note,
  NoteMeta,
  OutboxItem,
  Reminder,
  Run,
  RunDetail,
  Session,
  SessionDetail,
  Timer,
} from "./types";

export const API_BASE = process.env.NEXT_PUBLIC_API_BASE ?? "http://localhost:8787";

const TOKEN_KEY = "keeper_token";

export function getToken(): string | null {
  if (typeof window === "undefined") return null;
  try {
    return window.localStorage.getItem(TOKEN_KEY);
  } catch {
    return null;
  }
}

export function setToken(token: string) {
  window.localStorage.setItem(TOKEN_KEY, token.trim());
}

export function clearToken() {
  window.localStorage.removeItem(TOKEN_KEY);
}

export function authHeaders(): Record<string, string> {
  const token = getToken();
  return token ? { authorization: `Bearer ${token}` } : {};
}

export async function api<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, {
    ...init,
    headers: { "content-type": "application/json", ...authHeaders(), ...(init?.headers ?? {}) },
    cache: "no-store",
  });
  const text = await res.text();
  let parsed: unknown = null;
  try {
    parsed = text ? JSON.parse(text) : null;
  } catch {
    parsed = null;
  }
  if (!res.ok) {
    const msg =
      parsed && typeof parsed === "object" && "error" in parsed
        ? String((parsed as { error: unknown }).error)
        : `HTTP ${res.status}: ${text.slice(0, 200)}`;
    throw new Error(msg);
  }
  return parsed as T;
}

const post = <T,>(path: string, body: unknown) =>
  api<T>(path, { method: "POST", body: JSON.stringify(body) });
const put = <T,>(path: string, body: unknown) =>
  api<T>(path, { method: "PUT", body: JSON.stringify(body) });

export const getSessions = () => api<Session[]>("/api/sessions");
export const createSession = (title?: string) => post<Session>("/api/sessions", { title });
export const getSession = (id: string) =>
  api<SessionDetail>(`/api/sessions/${encodeURIComponent(id)}`);
export const postMessage = (id: string, text: string) =>
  post<{ event_id: number | null }>(`/api/sessions/${encodeURIComponent(id)}/messages`, { text });

export const getApprovals = (status?: string) =>
  api<Approval[]>(`/api/approvals${status ? `?status=${encodeURIComponent(status)}` : ""}`);
export const decideApproval = (id: string, decision: "approved" | "denied") =>
  post<{ ok: boolean; approval: Approval }>(`/api/approvals/${encodeURIComponent(id)}`, {
    decision,
  });

export const getOutbox = (limit = 50) => api<OutboxItem[]>(`/api/outbox?limit=${limit}`);

export const getRuns = (limit = 50) => api<Run[]>(`/api/runs?limit=${limit}`);
export const getRun = (id: string) => api<RunDetail>(`/api/runs/${encodeURIComponent(id)}`);

export const getTimers = () => api<Timer[]>("/api/timers");
export interface TimerInput {
  prompt: string;
  cron?: string;
  in_minutes?: number;
  action?: string;
  session_id?: string;
}
export const createTimer = (input: TimerInput) => post<Timer>("/api/timers", input);
export const cancelTimer = (id: string) =>
  api<{ cancelled: boolean }>(`/api/timers/${encodeURIComponent(id)}`, { method: "DELETE" });

export const getMemory = () => api<MemoryMeta[]>("/api/memory");
export const getMemoryFile = (path: string) =>
  api<MemoryFile>(`/api/memory/file?path=${encodeURIComponent(path)}`);
export const putMemoryFile = (path: string, content: string) =>
  put<MemoryFile>("/api/memory/file", { path, content });
export const getMemoryVersions = (path: string) =>
  api<MemoryVersion[]>(`/api/memory/versions?path=${encodeURIComponent(path)}`);
export const getMemoryVersion = (path: string, version: number) =>
  api<MemoryVersion>(
    `/api/memory/versions/${version}?path=${encodeURIComponent(path)}`,
  );

export const getNotes = () => api<NoteMeta[]>("/api/notes");
export const getNote = (name: string) => api<Note>(`/api/notes/${encodeURIComponent(name)}`);
export const putNote = (name: string, content: string) =>
  put<{ changed: boolean }>(`/api/notes/${encodeURIComponent(name)}`, { content });

export const getEvents = (limit = 100) => api<EventRow[]>(`/api/events?limit=${limit}`);
export interface EventInput {
  source?: string;
  kind: string;
  session_id?: string | null;
  priority?: number;
  payload: unknown;
  dedupe_key?: string;
}
export const postEvent = (input: EventInput) =>
  post<{ event_id: number | null; deduped: boolean }>("/api/events", input);

export const getReminders = (limit = 50) => api<Reminder[]>(`/api/reminders?limit=${limit}`);
export const getControl = () => api<ControlState>("/api/control");
export const setKill = (enabled: boolean) =>
  post<{ kill_switch: boolean }>("/api/control/kill", { enabled });
export const setClock = (input: { scale?: number; advance_ms?: number }) =>
  post<{ now_ms: number; scale: number }>("/api/control/clock", input);
export const getMetrics = () => api<Metrics>("/api/metrics");

export const getGoals = () => api<GoalsResponse>("/api/goals");
export interface GoalInput {
  title: string;
  description?: string;
  metric_key: string;
  target: number;
  comparison?: "gte" | "lte";
  horizon?: string;
}
export const createGoal = (input: GoalInput) => post<GoalRow>("/api/goals", input);
export const getGoal = (id: string) => api<GoalDetail>(`/api/goals/${encodeURIComponent(id)}`);
export const setGoalStatus = (id: string, status: string) =>
  post<GoalRow>(`/api/goals/${encodeURIComponent(id)}/status`, { status });
export const snapshotGoal = (id: string, note?: string) =>
  post<{ value: number; on_track: boolean; snapshot: unknown }>(
    `/api/goals/${encodeURIComponent(id)}/snapshot`,
    { note },
  );

export const sendOutboxFeedback = (id: number, signal: "acted" | "dismissed") =>
  post<OutboxItem>(`/api/outbox/${id}/feedback`, { signal });
export const getEvals = () => api<EvalsSummary>("/api/evals/summary");
