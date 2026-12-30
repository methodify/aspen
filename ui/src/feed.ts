// The node says what changed, and the console fetches that, in place of
// asking for everything every few seconds (w-8c98). `every` is a timer that
// uses it: while the node announces a view's topics it asks when one
// changes, and once a minute in case an announcement was missed. With an
// older node, or while the feed is down, it asks as often as it always did.
//
// Over time a view asks no more often than its own interval: a topic that
// changes all the time costs what asking on a timer costs. A few changes in a
// row are each asked for at once.

export type Topic = "agents" | "live" | "needs" | "mail" | "notices" | "boards" | "work" | "files" | "node";

/** What opens the feed: api.ts, which knows the way to the node. */
export type OpenFeed = (on: { frame: (f: unknown) => void; end: () => void }) => () => void;

/** The check while the feed is up. */
export const CHECK = 60_000;
/** The node sends a frame every 25 s at the least. */
const SILENT = 60_000;
/** A run that hasn't ended by then no longer holds up the next one. */
const STUCK = 30_000;
/** This many changes in a row are asked for without the wait, this far
 *  apart. */
const BURST = 5;
const APART = 1_000;
const AGAIN = 1_000;
const AGAIN_MOST = 30_000;
/** A node that never answered most likely has no feed. */
const NONE = 5_000;
const NONE_MOST = 300_000;

let open: OpenFeed | null = null;
let covered: ReadonlySet<string> = new Set();
const views = new Set<(changed: ReadonlySet<string> | null) => void>();

let started = false;
let close: (() => void) | null = null;
let answered = false;
let tries = 0;
let heard = 0;
let watch = 0;
let retry = 0;

const names = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);
const tell = (changed: ReadonlySet<string> | null) => {
  for (const v of [...views]) v(changed);
};

export function feedOpens(o: OpenFeed) {
  open = o;
}

function ended() {
  close?.();
  close = null;
  window.clearTimeout(watch);
  if (covered.size) {
    covered = new Set();
    tell(null);
  }
  const wait = answered ? Math.min(AGAIN * 2 ** tries, AGAIN_MOST) : Math.min(NONE * 2 ** tries, NONE_MOST);
  tries++;
  window.clearTimeout(retry);
  retry = window.setTimeout(connect, wait);
}

function connect() {
  window.clearTimeout(retry);
  if (!open || close) return;
  let mine = true;
  const end = () => {
    if (!mine) return;
    mine = false;
    ended();
  };
  const listen = () => {
    heard = Date.now();
    window.clearTimeout(watch);
    watch = window.setTimeout(end, SILENT);
  };
  const stop = open({
    frame: (f) => {
      if (!mine) return;
      const { covered: c, changed } = (f ?? {}) as { covered?: unknown; changed?: unknown };
      if (!Array.isArray(c)) return;
      answered = true;
      tries = 0;
      listen();
      const now = names(c);
      if (now.length !== covered.size || now.some((t) => !covered.has(t))) {
        covered = new Set(now);
        tell(null);
      }
      const what = names(changed);
      if (what.length) tell(new Set(what));
    },
    end,
  });
  close = () => {
    mine = false;
    stop();
  };
  if (mine) listen();
  else {
    // It ended before it was handed over.
    stop();
    close = null;
  }
}

/** The console talks to another node from here on (a mesh switch, which
 *  loads no page): what this one covered says nothing about that one. */
export function feedMoved() {
  if (!started) return;
  answered = false;
  tries = 0;
  ended();
}

/** On the window when the console went to another node and the page stayed:
 *  every view asks that node at once. */
export const NODE_MOVED = "aspen:node-moved";

/** Back on screen, or online again: a feed that slept is opened anew, and
 *  one that waits to try again does so now. */
function back() {
  if (document.hidden) return;
  if (close && Date.now() - heard > SILENT) ended();
  if (!close && answered) {
    tries = 0;
    connect();
  }
}

function start() {
  if (started || !open) return;
  started = true;
  document.addEventListener("visibilitychange", back);
  window.addEventListener("online", back);
  connect();
}

/** Run `run` now, and again whenever it may have something new to show: see
 *  above. `run` returns its promise, so that a change that comes while it is
 *  out is asked for after it. With `hidden`, also while the page is hidden:
 *  for what makes a badge or a notification. Returns what stops it. */
export function every(run: () => unknown, ms: number, topics: readonly Topic[], o: { hidden?: boolean } = {}): () => void {
  const slow = Math.max(ms, CHECK);
  let stopped = false;
  let dirty = false;
  let timer = 0;
  // When the last few runs started, the newest last.
  const runs: number[] = [];
  let out = 0;
  const held = () => topics.every((t) => covered.has(t));
  let was = held();
  const plan = () => {
    window.clearTimeout(timer);
    if (stopped || out) return;
    const last = runs[runs.length - 1] ?? 0;
    const news = dirty && (!document.hidden || !!o.hidden);
    const burst = Math.max(last + Math.min(APART, ms), runs.length < BURST ? 0 : runs[0] + BURST * ms);
    const due = !held() ? last + ms : news ? Math.min(last + ms, burst) : last + slow;
    timer = window.setTimeout(go, Math.max(0, due - Date.now()));
  };
  const go = () => {
    window.clearTimeout(timer);
    dirty = false;
    runs.push(Date.now());
    if (runs.length > BURST) runs.shift();
    const mine = ++turn;
    out = mine;
    const done = () => {
      window.clearTimeout(stuck);
      if (out !== mine) return;
      out = 0;
      plan();
    };
    const stuck = window.setTimeout(done, STUCK);
    void Promise.resolve()
      .then(run)
      .then(done, done);
  };
  let turn = 0;
  const heardOf = (changed: ReadonlySet<string> | null) => {
    if (changed ? topics.some((t) => changed.has(t)) : !was && held()) dirty = true;
    was = held();
    plan();
  };
  const shown = () => plan();
  views.add(heardOf);
  document.addEventListener("visibilitychange", shown);
  window.addEventListener(NODE_MOVED, go);
  go();
  start();
  return () => {
    stopped = true;
    window.clearTimeout(timer);
    views.delete(heardOf);
    document.removeEventListener("visibilitychange", shown);
    window.removeEventListener(NODE_MOVED, go);
  };
}
