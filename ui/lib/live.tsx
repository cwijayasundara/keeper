"use client";

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { API_BASE, getToken } from "./api";

export type LiveEvent = { seq: number; kind: string; payload: unknown };
export type LiveStatus = "connecting" | "live" | "reconnecting";

export const EVENT_KINDS = [
  "resync",
  "session_created",
  "message",
  "message_delta",
  "event_enqueued",
  "run_started",
  "step",
  "run_finished",
  "approval_created",
  "approval_decided",
  "outbox_pushed",
  "outbox_delivered",
  "timer_changed",
  "memory_changed",
  "note_changed",
  "control_changed",
  "source_changed",
  "source_polled",
  "news_items_added",
  "news_item_read",
  "news_settings_changed",
  "digest_published",
  "outbox_delivery_failed",
  "outbox_delivery_changed",
  "outbox_feedback",
  "goal_changed",
  "sandbox_reset",
] as const;

type Listener = (ev: LiveEvent) => void;

interface LiveContextValue {
  status: LiveStatus;
  subscribe: (fn: Listener) => () => void;
}

const LiveContext = createContext<LiveContextValue | null>(null);

function safeParse(data: string): unknown {
  try {
    return JSON.parse(data);
  } catch {
    return null;
  }
}

export function LiveProvider({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<LiveStatus>("connecting");
  const listeners = useRef<Set<Listener>>(new Set());

  useEffect(() => {
    // EventSource cannot set headers; the server also accepts ?token= for the SSE route.
    const token = getToken();
    const streamUrl = `${API_BASE}/api/stream${token ? `?token=${encodeURIComponent(token)}` : ""}`;
    const es = new EventSource(streamUrl);
    const dispatch = (kind: string) => (raw: Event) => {
      const msg = raw as MessageEvent<string>;
      const seq = Number(msg.lastEventId || 0);
      const ev: LiveEvent = { seq, kind, payload: safeParse(msg.data) };
      listeners.current.forEach((fn) => fn(ev));
    };
    es.onopen = () => setStatus("live");
    es.onerror = () => setStatus("reconnecting");
    const handlers: Array<[string, (raw: Event) => void]> = EVENT_KINDS.map((k) => [
      k,
      dispatch(k),
    ]);
    handlers.forEach(([k, h]) => es.addEventListener(k, h));
    return () => {
      handlers.forEach(([k, h]) => es.removeEventListener(k, h));
      es.close();
    };
  }, []);

  const subscribe = useCallback((fn: Listener) => {
    listeners.current.add(fn);
    return () => {
      listeners.current.delete(fn);
    };
  }, []);

  return <LiveContext.Provider value={{ status, subscribe }}>{children}</LiveContext.Provider>;
}

function useLiveContext(): LiveContextValue {
  const ctx = useContext(LiveContext);
  if (!ctx) throw new Error("useLive must be used inside LiveProvider");
  return ctx;
}

export function useLiveStatus(): LiveStatus {
  return useLiveContext().status;
}

/** Call `handler` whenever an SSE event whose kind matches arrives. */
export function useLive(kinds: string[] | "*", handler: (ev: LiveEvent) => void) {
  const ctx = useLiveContext();
  const handlerRef = useRef(handler);
  handlerRef.current = handler;
  const key = Array.isArray(kinds) ? kinds.join(",") : kinds;
  useEffect(() => {
    const wanted = key === "*" ? null : key.split(",");
    return ctx.subscribe((ev) => {
      if (wanted === null || wanted.includes(ev.kind)) {
        handlerRef.current(ev);
      }
    });
  }, [ctx, key]);
}
