// Mesh → Health: reads what each node measured (docs/MEASUREMENTS.md) and
// compares two spans of it, this week with last week, or the version a node
// runs with the one before. Everything here is plain arithmetic on the
// figures, so it's tested without a page (health.test.ts).
import type { Figure, MeasuredWeek, MeasureEntry, MeshMeasurements } from "./api";

export type Compare = "week" | "update";
type Figures = Record<string, Record<string, Figure>>;

/** What was measured over some time, on one node or more. */
export interface Span {
  figures: Figures;
  /** Seconds between the first and the last figure, added up over nodes. */
  secs: number;
}

/** One node's two spans. */
export interface Pair {
  node: string;
  now: Span;
  then: Span;
  /** The versions compared, or null when the spans are weeks. */
  versions: [string, string] | null;
}

const none = (): Span => ({ figures: {}, secs: 0 });

export function addFigure(a: Figure | undefined, b: Figure): Figure {
  if (!a) return { n: b.n, sum: b.sum ?? 0, ranges: [...(b.ranges ?? [])] };
  const x = a.ranges ?? [];
  const y = b.ranges ?? [];
  return {
    n: a.n + b.n,
    sum: (a.sum ?? 0) + (b.sum ?? 0),
    ranges: Array.from({ length: Math.max(x.length, y.length) }, (_, i) => (x[i] ?? 0) + (y[i] ?? 0)),
  };
}

function addSpan(into: Span, figures: Figures, secs: number) {
  into.secs += secs;
  for (const [name, by] of Object.entries(figures)) {
    const to = (into.figures[name] ??= {});
    for (const [k, f] of Object.entries(by)) to[k] = addFigure(to[k], f);
  }
}

export function sumSpans(spans: Span[]): Span {
  const out = none();
  for (const s of spans) addSpan(out, s.figures, s.secs);
  return out;
}

/** The versions a node recorded, the one it ran last first. */
export function versionsOf(weeks: MeasuredWeek[]): string[] {
  const until = new Map<string, number>();
  for (const w of weeks)
    for (const [v, p] of Object.entries(w.by_version)) until.set(v, Math.max(until.get(v) ?? 0, p.until));
  return [...until].sort((a, b) => b[1] - a[1]).map(([v]) => v);
}

function spanOf(weeks: MeasuredWeek[], version?: string): Span {
  const out = none();
  for (const w of weeks)
    for (const [v, p] of Object.entries(w.by_version))
      if (version === undefined || v === version) addSpan(out, p.figures, Math.max(0, p.until - p.since));
  return out;
}

/** Each node's two spans. A node that ran one version has no pair to
 *  compare by update, so it's left out there. */
export function pairs(d: MeshMeasurements, by: Compare): Pair[] {
  return d.nodes.flatMap((n): Pair[] => {
    if (n.weeks.length === 0) return [];
    if (by === "week") {
      const week = (name: string) => spanOf(n.weeks.filter((w) => w.week === name));
      return [{ node: n.node, now: week(d.this_week), then: week(d.last_week), versions: null }];
    }
    const [now, then] = versionsOf(n.weeks);
    if (!then) return [];
    return [{ node: n.node, now: spanOf(n.weeks, now), then: spanOf(n.weeks, then), versions: [now, then] }];
  });
}

/** The range that 95% of the values stay in; -1 with no values. */
export function p95(f: Figure | undefined): number {
  const r = f?.ranges ?? [];
  const all = r.reduce((a, b) => a + b, 0);
  if (all === 0) return -1;
  let seen = 0;
  return r.findIndex((n) => (seen += n) >= all * 0.95);
}

export const mean = (f: Figure | undefined): number => (f && f.n > 0 ? (f.sum ?? 0) / f.n : 0);

/** All of a measurement's figures whose label has `value` at `place`. */
export function total(s: Span, name: string, place?: number, value?: string): Figure {
  let out: Figure = { n: 0, sum: 0, ranges: [] };
  for (const [k, f] of Object.entries(s.figures[name] ?? {}))
    if (place === undefined || k.split("|")[place] === value) out = addFigure(out, f);
  return out;
}

/** A measurement's figures, added up by the labels at `places`. */
export function groupBy(s: Span, name: string, places: number[]): Map<string, Figure> {
  const out = new Map<string, Figure>();
  for (const [k, f] of Object.entries(s.figures[name] ?? {})) {
    const parts = k.split("|");
    const g = places.map((i) => parts[i]).join("|");
    out.set(g, addFigure(out.get(g), f));
  }
  return out;
}

const DAY = 86_400;
/** Below this many values, the 95% figure says little. */
export const ENOUGH = 20;

export interface Change {
  node: string;
  /** What it is about: a route, an operation, a tool, or empty. */
  what: string;
  kind: "slower" | "faster" | "more" | "fewer";
  name: string;
  now: Figure;
  then: Figure;
  nowSecs: number;
  thenSecs: number;
  /** How big the change is; sorts the list. */
  size: number;
}

/** What is timed, and by which label it's compared. */
const TIMED: [string, number[]][] = [
  ["api.time", [0]],
  ["call.time", [0]],
  ["tool.time", [0]],
  ["page.time", [0, 1]],
  ["console.time", [0, 1]],
  ["bus.delivered", [0]],
  ["link.apart", []],
];
/** What is counted, and by which label it's compared. */
const COUNTED: [string, number[]][] = [
  ["link.down", []],
  ["api.error", [0, 1]],
  ["api.left", [0]],
  ["call.failed", [0, 1]],
  ["tool.refused", [0, 1]],
  ["console.error", [0, 1]],
];

/** The node counts an answer with an error too, as `api.error`, so what the
 *  console adds is the action that got no answer. */
export const saidTwice = (name: string, what: string): boolean => name === "console.error" && !what.endsWith("|none");

/** The console's pages, by their names on the list. */
export const PAGES: Record<string, string> = {
  now: "Now", flow: "Flow", session: "An agent", subagent: "A subagent", workflow: "A workflow", files: "An agent's files", changes: "An agent's changes",
  view: "A file", project: "A project", projects: "Projects", mesh: "Mesh → List", mesh_map: "Mesh → Map", mesh_machines: "Mesh → Machines",
  mesh_health: "Mesh → Health", mesh_people: "Mesh → People", mesh_setup: "Mesh → Setup", org: "Organization", history: "History", search: "Search", plugins: "Plugins",
  usage: "Usage", settings: "Settings", preview: "Preview", attach: "Connect",
};
/** The features, by their names on the list. */
export const FEATURES: Record<string, string> = {
  agent_message: "Messages between agents", agent_move: "Moving an agent", agent_start: "Starting an agent", bookmark: "Resuming a bookmark",
  branch: "Going back in a conversation", channel: "Channels", decision: "Decisions", goal: "Goals", linked_folder: "Linked folders",
  mention_file: "^ for a file", mention_name: "@ and # for a name", mention_work: "% for a work item", pin: "Pins", plugin: "Plugins",
  project_file: "Writing a project file", project_memory: "Project memory", project_post: "Posts to a project", push: "Push notifications",
  repo_copy: "Copying a repo", search: "Search", skill: "Skills", standard: "Standards", template: "Templates", upload: "Uploads", work_item: "Work items",
  work_request: "Work for another project",
};
/** What a row of a timed measurement is, for people. */
export function timedName(name: string, what: string): string {
  const [a, b] = what.split("|");
  if (name === "page.time") return `${PAGES[a] ?? a}${b === "first" ? ", as the console opens" : ""}`;
  if (name === "console.time") return `${a}${b === "relay" ? " through a relay" : ""}`;
  return a;
}

/** What changed on each node, worst first. A time counts as changed when
 *  the 95% figure moved to another range and the average moved by a third
 *  too, so a value near the edge of a range doesn't. A count is compared
 *  for each day, and needs at least a day on both sides. */
export function changes(ps: Pair[]): Change[] {
  const out: Change[] = [];
  for (const p of ps) {
    const base = { node: p.node, nowSecs: p.now.secs, thenSecs: p.then.secs };
    for (const [name, places] of TIMED) {
      const before = groupBy(p.then, name, places);
      for (const [what, now] of groupBy(p.now, name, places)) {
        const then = before.get(what);
        if (!then || now.n < ENOUGH || then.n < ENOUGH) continue;
        const moved = p95(now) - p95(then);
        const ratio = (mean(now) + 1) / (mean(then) + 1);
        if (moved > 0 && ratio >= 4 / 3) out.push({ ...base, name, what, kind: "slower", now, then, size: ratio });
        else if (moved < 0 && ratio <= 3 / 4) out.push({ ...base, name, what, kind: "faster", now, then, size: 1 / ratio });
      }
    }
    if (p.now.secs < DAY || p.then.secs < DAY) continue;
    for (const [name, places] of COUNTED) {
      const a = groupBy(p.now, name, places);
      const b = groupBy(p.then, name, places);
      for (const what of new Set([...a.keys(), ...b.keys()])) {
        if (saidTwice(name, what)) continue;
        const now = a.get(what) ?? { n: 0 };
        const then = b.get(what) ?? { n: 0 };
        // Half a time each, so that "never before" has a size too.
        const ratio = (now.n + 0.5) / p.now.secs / ((then.n + 0.5) / p.then.secs);
        // At least 5 more or fewer than the usual rate gives, so that a few
        // more of something rare isn't a change.
        const extra = now.n - (then.n * p.now.secs) / p.then.secs;
        if (extra >= 5 && ratio >= 2) out.push({ ...base, name, what, kind: "more", now, then, size: ratio });
        else if (extra <= -5 && ratio <= 1 / 2) out.push({ ...base, name, what, kind: "fewer", now, then, size: 1 / ratio });
      }
    }
  }
  const worse = (c: Change) => (c.kind === "slower" || c.kind === "more" ? 1 : 0);
  return out.sort((a, b) => worse(b) - worse(a) || b.size - a.size);
}

const trim = (n: number) => (n >= 10 ? n.toFixed(0) : n.toFixed(1).replace(/\.0$/, ""));

/** A value in an entry's unit, for people. */
export function fmtValue(unit: string, v: number): string {
  if (unit === "milliseconds") return v < 1000 ? `${Math.round(v)} ms` : `${trim(v / 1000)} s`;
  if (unit === "seconds") {
    if (v < 60) return `${trim(v)} s`;
    if (v < 3600) return `${trim(v / 60)} min`;
    return `${trim(v / 3600)} h`;
  }
  if (unit === "bytes") {
    if (v < 1e3) return `${Math.round(v)} B`;
    if (v < 1e6) return `${trim(v / 1e3)} KB`;
    if (v < 1e9) return `${trim(v / 1e6)} MB`;
    return `${trim(v / 1e9)} GB`;
  }
  return trim(v);
}

/** "under 300 ms", or "over 30 s" for what is above the highest range. */
export function fmtP95(e: MeasureEntry | undefined, f: Figure | undefined): string {
  const i = p95(f);
  if (!e || i < 0) return "—";
  return i < e.ranges.length ? `under ${fmtValue(e.unit, e.ranges[i])}` : `over ${fmtValue(e.unit, e.ranges[e.ranges.length - 1])}`;
}

/** "3 days", "5 hours": how long a span covers. */
export function fmtSpan(secs: number): string {
  const of = (n: number, u: string) => `${n} ${u}${n === 1 ? "" : "s"}`;
  if (secs >= DAY) return of(Math.round(secs / DAY), "day");
  if (secs >= 3600) return of(Math.round(secs / 3600), "hour");
  return of(Math.max(1, Math.round(secs / 60)), "minute");
}

/** A change as a sentence without its machine, for example "Links dropped
 *  14 times in 3 days. Before: 2 times in 7 days." */
export function changeText(c: Change, entries: Map<string, MeasureEntry>): { subject: string; code: string; rest: string } {
  const [a, b] = c.what.split("|");
  const why = b?.replace(/_/g, " ");
  if (c.kind === "slower" || c.kind === "faster") {
    const e = entries.get(c.name);
    const time = `95% ${fmtP95(e, c.now)}. Before: ${fmtP95(e, c.then)}.`;
    const said: Record<string, [string, string, string]> = {
      "api.time": ["Answers to ", a, ` got ${c.kind}: ${time}`],
      "call.time": ["Calls to other machines for ", a, ` got ${c.kind}: ${time}`],
      "tool.time": ["The tool ", a, ` got ${c.kind}: ${time}`],
      "page.time": [`The page “${PAGES[a] ?? a}” got ${c.kind}${b === "first" ? " as the first page of the console" : ""}: ${time}`, "", ""],
      "console.time": ["The console's calls to ", a, `${b === "relay" ? " through a relay" : ""} got ${c.kind}: ${time}`],
      "bus.delivered": ["Messages with the urgency ", a, ` reach their agents ${c.kind === "slower" ? "later" : "sooner"}: ${time}`],
      "link.apart": [`Links come back ${c.kind === "slower" ? "later" : "sooner"} after a drop: ${time}`, "", ""],
    };
    const [subject, code, rest] = said[c.name];
    return { subject, code, rest };
  }
  const times = (n: number) => (n === 1 ? "once" : `${n} times`);
  const counts = `${times(c.now.n)} in ${fmtSpan(c.nowSecs)}. Before: ${c.then.n === 0 ? "never" : times(c.then.n)} in ${fmtSpan(c.thenSecs)}.`;
  const said: Record<string, [string, string, string]> = {
    "link.down": [`Links dropped ${counts}`, "", ""],
    "api.error": ["", a, ` ended with error ${b}, ${counts}`],
    "api.left": ["", a, ` had no answer before its caller left, ${counts}`],
    "console.error": ["The console got no answer to ", a, ` ${counts}`],
    "call.failed": ["Calls to other machines for ", a, ` failed (${why}) ${counts}`],
    "tool.refused": ["The tool ", a, ` was refused (${why}) ${counts}`],
  };
  const [subject, code, rest] = said[c.name];
  return { subject, code, rest };
}

/** The share of each minute a node was linked to the others, 0–1. */
export function linked(s: Span): { direct: number; relay: number; none: number } | null {
  const by = groupBy(s, "link.minutes", [0]);
  const get = (k: string) => by.get(k)?.n ?? 0;
  const all = get("direct") + get("relay") + get("none");
  if (all === 0) return null;
  return { direct: get("direct") / all, relay: get("relay") / all, none: get("none") / all };
}
