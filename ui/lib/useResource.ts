"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { useLive } from "./live";

export interface Resource<T> {
  data: T | null;
  error: string | null;
  loading: boolean;
  refresh: () => void;
}

const RETRY_MS = [500, 1000, 2000, 4000, 8000];

/**
 * Fetch `fetcher` on mount / when `deps` change, then refetch (debounced 50 ms) whenever a
 * matching SSE invalidation event arrives — or a `resync` (sent on every SSE connect/reconnect)
 * arrives. A failed fetch is retried with backoff, so starting the UI before the API, or
 * restarting the API, recovers without a manual page reload. No polling timers.
 */
export function useResource<T>(
  fetcher: () => Promise<T>,
  kinds: string[] | "*",
  deps: unknown[] = [],
): Resource<T> {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const reqId = useRef(0);
  const fetcherRef = useRef(fetcher);
  fetcherRef.current = fetcher;
  const debounce = useRef<ReturnType<typeof setTimeout> | null>(null);
  const retry = useRef<ReturnType<typeof setTimeout> | null>(null);
  const retryCount = useRef(0);
  const mounted = useRef(true);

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
    setLoading(true);
    fetcherRef
      .current()
      .then((d) => {
        if (id === reqId.current) {
          retryCount.current = 0;
          setData(d);
          setError(null);
        }
      })
      .catch((e: unknown) => {
        if (id === reqId.current) {
          setError(e instanceof Error ? e.message : String(e));
          scheduleRetry();
        }
      })
      .finally(() => {
        if (id === reqId.current) setLoading(false);
      });
  }, [scheduleRetry]);

  const loadRef = useRef(load);
  loadRef.current = load;

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);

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
    return () => {
      mounted.current = false;
      if (debounce.current) clearTimeout(debounce.current);
      if (retry.current) clearTimeout(retry.current);
      reqId.current++;
    };
  }, []);

  return { data, error, loading, refresh: load };
}
