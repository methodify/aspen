import { useCallback, useEffect, useRef, useState } from "react";
import { every, NODE_MOVED, type Topic } from "./feed";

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

/** Poll an async fetcher on an interval; keeps the last good data on errors.
 *  With `topics`, the node says when there's something new (feed.ts), and
 *  the interval is for a node that can't. */
export function usePoll<T>(fetcher: () => Promise<T>, ms: number, topics?: readonly Topic[], o?: { hidden?: boolean }): Poll<T> {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const fetcherRef = useRef(fetcher);
  useEffect(() => {
    fetcherRef.current = fetcher;
  }, [fetcher]);
  const out = useRef<Promise<void> | null>(null);
  const again = useRef(false);

  // Asked for while one is out: once more after it, because that one may
  // have been answered before the change.
  const refresh = useCallback((): Promise<void> => {
    if (out.current) {
      again.current = true;
      return out.current;
    }
    const ask = async () => {
      do {
        again.current = false;
        try {
          const result = await fetcherRef.current();
          setData(result);
          setError(null);
        } catch (e) {
          setError(e instanceof Error ? e.message : String(e));
        }
      } while (again.current);
    };
    const asked = ask().finally(() => {
      out.current = null;
    });
    out.current = asked;
    return asked;
  }, []);

  const names = topics?.join();
  const hidden = !!o?.hidden;
  useEffect(() => {
    if (names !== undefined) return every(refresh, ms, names.split(",") as Topic[], { hidden });
    const tick = () => void (out.current ?? refresh());
    tick();
    const t = window.setInterval(tick, ms);
    const moved = () => void refresh();
    window.addEventListener(NODE_MOVED, moved);
    return () => {
      window.clearInterval(t);
      window.removeEventListener(NODE_MOVED, moved);
    };
  }, [refresh, ms, names, hidden]);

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
