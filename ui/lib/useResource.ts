"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { API_BASE } from "./api";
import { useLive } from "./live";

export interface Resource<T> {
  data: T | null;
  error: string | null;
  /** True only when there is no data to show yet (first load, no cache). */
  loading: boolean;
  /** True while revalidating in the background (cached data is already on screen). */
  refreshing: boolean;
  refresh: () => void;
}

interface CacheEntry {
  data: unknown;
  at: number;
}

// Lightweight SWR cache: instant paint on navigation, background revalidate on mount/SSE.
const cache = new Map<string, CacheEntry>();
const listeners = new Map<string, Set<() => void>>();
export const CACHE_TTL_MS = 30_000;

function notify(key: string) {
  const set = listeners.get(key);
  if (set) set.forEach((fn) => fn());
}

export function getCached<T>(key: string): T | null {
  const e = cache.get(key);
  return e ? (e.data as T) : null;
}

export function setCached<T>(key: string, data: T) {
  cache.set(key, { data, at: Date.now() });
}

/** Optimistic cache update (e.g. mark-read) — every mounted resource with this key re-renders. */
export function mutateCache<T>(key: string, updater: (prev: T | null) => T | null) {
  const prev = (cache.get(key)?.data as T | undefined) ?? null;
  const next = updater(prev);
  if (next === null) cache.delete(key);
  else cache.set(key, { data: next, at: Date.now() });
  notify(key);
}

export function clearCache() {
  cache.clear();
}

// Fast initial retries, then every 2 s until the API answers again.
const RETRY_MS = [300, 600, 1200, 2000];

function describeError(e: unknown): string {
  const raw = e instanceof Error ? e.message : String(e);
  const origin = typeof window !== "undefined" ? window.location.origin : "";
  if (/authentication required|forbidden/i.test(raw)) {
    return `${raw} — sign in with an API token (or check your role)`;
  }
  const unreachable = /failed to fetch|networkerror|load failed|fetch|connection/i.test(raw);
  if (unreachable) {
    return `Cannot reach Keeper API at ${API_BASE} — retrying… Is \`keeper serve\` running? (this page is on ${origin}; the server allows localhost/127.0.0.1 aliases automatically, other origins need --ui-origin ${origin})`;
  }
  return `${raw} — retrying…`;
}

/**
 * Fetch `fetcher` on mount / when `deps` change, then refetch (debounced 50 ms) whenever a
 * matching SSE invalidation event arrives — or a `resync` (sent on every SSE connect/reconnect)
 * arrives. When a cache `key` is supplied, previously fetched data is painted immediately
 * (stale-while-revalidate) so route changes feel instant; `mutateCache` enables optimistic
 * updates. Failed fetches retry with backoff and on the browser `online` event.
 */
export function useResource<T>(
  fetcher: () => Promise<T>,
  kinds: string[] | "*",
  deps: unknown[] = [],
  key?: string,
): Resource<T> {
  const [data, setData] = useState<T | null>(() => {
    if (!key) return null;
    const e = cache.get(key);
    return e ? (e.data as T) : null;
  });
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState<boolean>(() => !(key && cache.has(key)));
  const [refreshing, setRefreshing] = useState(false);
  const reqId = useRef(0);
  const fetcherRef = useRef(fetcher);
  fetcherRef.current = fetcher;
  const keyRef = useRef(key);
  keyRef.current = key;
  const debounce = useRef<ReturnType<typeof setTimeout> | null>(null);
  const retry = useRef<ReturnType<typeof setTimeout> | null>(null);
  const retryCount = useRef(0);
  const mounted = useRef(true);
  const loadRef = useRef<() => void>(() => {});

  const scheduleRetry = useCallback(() => {
    if (!mounted.current || retry.current) return;
    const delay = RETRY_MS[Math.min(retryCount.current, RETRY_MS.length - 1)];
    retryCount.current += 1;
    retry.current = setTimeout(() => {
      retry.current = null;
      loadRef.current();
    }, delay);
  }, []);

  const load = useCallback(() => {
    const id = ++reqId.current;
    if (retry.current) {
      clearTimeout(retry.current);
      retry.current = null;
    }
    const cached = keyRef.current ? cache.get(keyRef.current) : undefined;
    if (cached) {
      setData(cached.data as T);
      setLoading(false);
    } else {
      setLoading(true);
    }
    setRefreshing(true);
    fetcherRef
      .current()
      .then((d) => {
        if (id === reqId.current) {
          retryCount.current = 0;
          setData(d);
          setError(null);
          if (keyRef.current) cache.set(keyRef.current, { data: d, at: Date.now() });
        }
      })
      .catch((e: unknown) => {
        if (id === reqId.current) {
          setError(describeError(e));
          scheduleRetry();
        }
      })
      .finally(() => {
        if (id === reqId.current) {
          setLoading(false);
          setRefreshing(false);
        }
      });
  }, [scheduleRetry]);
  loadRef.current = load;

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);

  // Subscribe to optimistic cache mutations for this key.
  useEffect(() => {
    if (!key) return;
    const fn = () => {
      const e = cache.get(key);
      if (e) {
        setData(e.data as T);
        setLoading(false);
      }
    };
    let set = listeners.get(key);
    if (!set) {
      set = new Set();
      listeners.set(key, set);
    }
    set.add(fn);
    return () => {
      const cur = listeners.get(key);
      cur?.delete(fn);
      if (cur && cur.size === 0) listeners.delete(key);
    };
  }, [key]);

  // Always listen for `resync`: the server sends it on every SSE connect/reconnect, which is
  // exactly when a previously failed fetch should be retried.
  const liveKinds =
    kinds === "*" ? "*" : kinds.includes("resync") ? kinds : [...kinds, "resync"];

  useLive(liveKinds, () => {
    if (debounce.current) clearTimeout(debounce.current);
    debounce.current = setTimeout(() => {
      debounce.current = null;
      loadRef.current();
    }, 50);
  });

  useEffect(() => {
    mounted.current = true;
    const onOnline = () => loadRef.current();
    window.addEventListener("online", onOnline);
    return () => {
      mounted.current = false;
      window.removeEventListener("online", onOnline);
      if (debounce.current) clearTimeout(debounce.current);
      if (retry.current) clearTimeout(retry.current);
      reqId.current++;
    };
  }, []);

  return { data, error, loading, refreshing, refresh: load };
}
