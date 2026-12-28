"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { useLive } from "./live";

export interface Resource<T> {
  data: T | null;
  error: string | null;
  loading: boolean;
  refresh: () => void;
}

/**
 * Fetch `fetcher` on mount / when `deps` change, then refetch (debounced 50 ms) whenever a
 * matching SSE invalidation event arrives. No polling timers.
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
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const load = useCallback(() => {
    const id = ++reqId.current;
    setLoading(true);
    fetcherRef
      .current()
      .then((d) => {
        if (id === reqId.current) {
          setData(d);
          setError(null);
        }
      })
      .catch((e: unknown) => {
        if (id === reqId.current) {
          setError(e instanceof Error ? e.message : String(e));
        }
      })
      .finally(() => {
        if (id === reqId.current) setLoading(false);
      });
  }, []);

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);

  useLive(kinds, () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => {
      timer.current = null;
      load();
    }, 50);
  });

  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current);
      reqId.current++;
    },
    [],
  );

  return { data, error, loading, refresh: load };
}
