// What this console timed and counted, for the node it's linked to
// (docs/MEASUREMENTS.md). The node checks every name against its own list,
// and keeps a route's pattern, never the path. Nothing goes anywhere else.

import { useLayoutEffect, useRef } from "react";
import { useLocation, useNavigationType } from "react-router-dom";

/** One figure, as the node reads it. */
export interface Sent {
  name: string;
  labels: string[];
  value?: number;
}

/** At most this many wait; more are dropped. The node takes 500 in one call,
 *  and a page that closes can send only 64 KB. */
const MAX = 300;
const SEND_EVERY = 60_000;
/** A page is there when nothing it asked for is missing for this long. */
const QUIET = 150;
/** A page that takes longer counts as this long. */
const LONGEST = 30_001;
/** Longer than this, and the computer was asleep. */
const ASLEEP = 40_000;

let waiting: Sent[] = [];
/** The node doesn't measure, or doesn't take figures from a console. */
let off = false;
let timer = 0;
let send: ((items: Sent[]) => Promise<{ on: boolean }>) | null = null;

/** The call that sends (api.ts gives it, which this file can't import). */
export function sendWith(f: typeof send) {
  send = f;
}

function record(name: string, labels: string[], value?: number) {
  if (off || waiting.length >= MAX) return;
  waiting.push(value === undefined ? { name, labels } : { name, labels, value: Math.round(value) });
  timer ||= window.setTimeout(() => void flush(), SEND_EVERY);
}

/** Send what is waiting. What can't be sent for want of a link waits on. */
export async function flush(): Promise<void> {
  window.clearTimeout(timer);
  timer = 0;
  if (!send || off || waiting.length === 0) return;
  const items = waiting;
  waiting = [];
  try {
    if (!(await send(items)).on) off = true;
  } catch (e) {
    const status = (e as { status?: number }).status ?? 0;
    // An older node, or one that refuses: stop until the console loads again.
    if (status >= 400 && status < 500) off = true;
    else if (status === 0) {
      waiting = [...items, ...waiting].slice(0, MAX);
      timer ||= window.setTimeout(() => void flush(), SEND_EVERY);
    }
  }
}

/** A feature that the node can't see used. */
export const used = (feature: string) => record("feature.used", [feature, "person"]);

/** The page at a path, by its name on the node's list. */
export function pageOf(pathname: string, search = ""): string {
  const parts = pathname.split("/").filter(Boolean);
  const agent = parts[0] === "project" && parts[2] === "agent" ? parts.slice(4) : parts[0] === "session" ? parts.slice(2) : null;
  if (agent) {
    const sub: Record<string, string> = { agent: "subagent", workflow: "workflow", view: "view", files: "files", changes: "changes" };
    return agent.length === 0 ? "session" : (sub[agent[0]] ?? "other");
  }
  if (parts[0] === "mesh") {
    const view = new URLSearchParams(search).get("view") ?? "";
    return ["map", "machines", "health", "people", "setup"].includes(view) ? `mesh_${view}` : "mesh";
  }
  const names: Record<string, string> = { "": "now", boards: "projects", board: "project" };
  const first = parts[0] ?? "";
  const same = ["flow", "view", "project", "projects", "plugins", "usage", "settings", "org", "attach", "history", "preview", "search"];
  return names[first] ?? (same.includes(first) ? first : "other");
}

interface Visit {
  page: string;
  path: string;
  first: boolean;
  from: number;
  /** Asked since the visit began, and not answered yet. */
  asking: number;
  /** When the last answer was on the screen. */
  shown: number;
  quiet: number;
  /** Timed, left, or hidden: nothing more to do. */
  done: boolean;
}
let visit: Visit | null = null;

function finish(v: Visit, ms: number) {
  if (v.done) return;
  v.done = true;
  if (performance.now() - v.from > ASLEEP) return;
  record("page.time", [v.page, v.first ? "first" : "later"], Math.min(ms, LONGEST));
}

/** Wait for the frame that shows the last answer, then for quiet. */
function settle(v: Visit) {
  if (v.done || v.asking > 0) return;
  requestAnimationFrame(() =>
    window.setTimeout(() => {
      if (v.done || v.asking > 0) return;
      v.shown = performance.now();
      window.clearTimeout(v.quiet);
      v.quiet = window.setTimeout(() => {
        if (v.asking === 0) finish(v, v.shown - v.from);
      }, QUIET);
    }, 0),
  );
}

/** A page opened. `redirect`: the console itself replaced the address. */
export function opened(pathname: string, search: string, redirect: boolean, at: number) {
  const page = pageOf(pathname, search);
  const old = visit;
  if (old && old.page === page && (old.path === pathname || redirect)) {
    old.path = pathname;
    return;
  }
  // A redirect before the page was there: the same wait goes on.
  const on = old && redirect && !old.done ? old : null;
  if (old) {
    old.done = true;
    window.clearTimeout(old.quiet);
  }
  const v: Visit = { page, path: pathname, first: on?.first ?? !old, from: on?.from ?? (old ? at : 0), asking: 0, shown: at, quiet: 0, done: document.hidden };
  visit = v;
  // Counted a moment later, so that a page which only sends you on isn't.
  window.setTimeout(() => {
    if (visit === v) record("page.open", [page]);
  }, 1000);
  window.setTimeout(() => {
    if (visit === v) finish(v, LONGEST);
  }, LONGEST);
  // After the page's own effects, which ask for what it needs.
  window.setTimeout(() => settle(v), 0);
}

/** Times one call. Its answer, or its error, goes through as it was. */
export async function timed<T>(method: string, path: string, linked: boolean, call: () => Promise<{ via: "direct" | "relay"; status: number; value: T }>): Promise<T> {
  const route = `${method} ${path.split("?")[0]}`;
  if (route === "POST /api/measure") return (await call()).value;
  const v = visit;
  if (v && !v.done) {
    v.asking++;
    window.clearTimeout(v.quiet);
  }
  const from = performance.now();
  // Reading isn't an action: a console that lost its node asks again and again.
  const failed = (status: string) => method !== "GET" && record("console.error", [route, status]);
  try {
    const r = await call();
    // Before the link was up, most of the time was the link's.
    if (linked) record("console.time", [route, r.via], performance.now() - from);
    if (r.status >= 400) failed(String(r.status));
    return r.value;
  } catch (e) {
    failed("none");
    throw e;
  } finally {
    if (v) {
      v.asking--;
      settle(v);
    }
  }
}

/** Follows the address. Its effect runs before those of the pages below. */
export function MeasurePages() {
  const loc = useLocation();
  const how = useNavigationType();
  const at = useRef({ key: "", at: 0 });
  if (at.current.key !== loc.key) at.current = { key: loc.key, at: performance.now() };
  useLayoutEffect(() => opened(loc.pathname, loc.search, how === "REPLACE", at.current.at), [loc, how]);
  useLayoutEffect(() => {
    const hidden = () => {
      if (!document.hidden) return;
      if (visit) visit.done = true;
      void flush();
    };
    document.addEventListener("visibilitychange", hidden);
    return () => document.removeEventListener("visibilitychange", hidden);
  }, []);
  return null;
}
