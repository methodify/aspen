import { useCallback, useEffect, useRef, useState } from "react";

/** Run `fn` immediately and then every `ms` milliseconds. */
export function useInterval(fn: () => void, ms: number): void {
  const ref = useRef(fn);
  useEffect(() => {
    ref.current = fn;
  }, [fn]);
  useEffect(() => {
    ref.current();
    const t = window.setInterval(() => ref.current(), ms);
    return () => window.clearInterval(t);
  }, [ms]);
}

export interface Poll<T> {
  data: T | null;
  error: string | null;
  refresh: () => Promise<void>;
}

/** Poll an async fetcher on an interval; keeps the last good data on errors. */
export function usePoll<T>(fetcher: () => Promise<T>, ms: number): Poll<T> {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const fetcherRef = useRef(fetcher);
  useEffect(() => {
    fetcherRef.current = fetcher;
  }, [fetcher]);
  const inFlight = useRef(false);

  const refresh = useCallback(async () => {
    if (inFlight.current) return;
    inFlight.current = true;
    try {
      const result = await fetcherRef.current();
      setData(result);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      inFlight.current = false;
    }
  }, []);

  useInterval(() => {
    void refresh();
  }, ms);

  return { data, error, refresh };
}


/** Whether a media query matches, following changes. */
export function useMedia(query: string): boolean {
  const [hit, setHit] = useState(() => typeof window !== "undefined" && window.matchMedia(query).matches);
  useEffect(() => {
    const m = window.matchMedia(query);
    const on = () => setHit(m.matches);
    on();
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  }, [query]);
  return hit;
}

/** Whether touch is the main way to point here, as on a phone. Focus brings
 *  up the on-screen keyboard there, so opening a view must not take it: the
 *  person taps the box when they want to type. Goes by the pointer, not the
 *  width, so a narrow window on a computer still gets the cursor. */
export function touchFirst(): boolean {
  return typeof window !== "undefined" && !!window.matchMedia?.("(pointer: coarse)").matches;
}
