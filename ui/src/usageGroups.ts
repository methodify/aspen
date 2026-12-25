// The Usage page's rows by session, node, repo, model, or project
// (docs/USAGE.md §2).

import type { Board, UsageRow } from "./api";
import { projectsOf } from "./boardOps";

export type Group = "session" | "node" | "repo" | "model" | "project";

/** The row for sessions that are on no project. */
export const NO_PROJECT = "";

export interface Agg {
  key: string;
  /** What the row is called, when that isn't its key. */
  label: string;
  rows: UsageRow[];
  input: number;
  output: number;
  cacheRead: number;
  cacheCreate: number;
  calls: number;
  turns: number;
  cost: number;
  costKnown: boolean;
  windowCost: number;
  /** Some turn in the range has a cost. */
  windowKnown: boolean;
  subagents: number;
  /** Questions that other agents asked side copies of these. */
  sideAsked: number;
  models: Set<string>;
  /** Sessions here that also count on another project. */
  shared: number;
}

interface Tokens {
  input: number;
  output: number;
  cache_read: number;
  cache_create: number;
  calls: number;
  cost_usd: number | null;
}

/** A model row the runtime made up for a message of its own, with no output. */
const hiddenModel = (name: string, m: Tokens) => name.startsWith("<") && m.output === 0;

export function aggregate(rows: UsageRow[], group: Group, boards: Board[] = []): Agg[] {
  const out = new Map<string, Agg>();
  const at = (key: string, label: string, r: UsageRow, t: Tokens): Agg => {
    let a = out.get(key);
    if (!a) {
      a = { key, label, rows: [], input: 0, output: 0, cacheRead: 0, cacheCreate: 0, calls: 0, turns: 0, cost: 0, costKnown: false, windowCost: 0, windowKnown: false, subagents: 0, sideAsked: 0, models: new Set(), shared: 0 };
      out.set(key, a);
    }
    a.rows.push(r);
    a.input += t.input;
    a.output += t.output;
    a.cacheRead += t.cache_read;
    a.cacheCreate += t.cache_create;
    a.calls += t.calls;
    return a;
  };
  const cost = (a: Agg, c: number | null) => {
    if (c === null) return;
    a.cost += c;
    a.costKnown = true;
  };
  for (const r of rows) {
    const models = Object.entries(r.usage.models).filter(([m, u]) => !hiddenModel(m, u));
    if (group === "model") {
      for (const [m, u] of models) cost(at(m, m, r, u), u.cost_usd);
      continue;
    }
    // An agent on two projects counts in full on each; the page's total
    // counts it once.
    const on = group === "project" ? projectsOf(boards, r.agent) : [];
    const keys: [string, string][] =
      group === "session" ? [[r.agent, r.agent]]
      : group === "node" ? [[r.node ?? "local", r.node ?? "local"]]
      : group === "repo" ? [[r.channel, r.channel]]
      : on.length > 0 ? on.map((b) => [b.id, b.name])
      : [[NO_PROJECT, "Not on a project"]];
    for (const [key, label] of keys) {
      const a = at(key, label, r, r.usage.total);
      a.turns += r.usage.turns;
      a.subagents += r.usage.subagents;
      a.sideAsked += r.usage.side?.asked ?? 0;
      a.windowCost += r.window.cost_usd;
      if ((r.window.priced ?? r.window.turns) > 0) a.windowKnown = true;
      cost(a, r.usage.cost_usd);
      for (const [m] of models) a.models.add(m);
      if (keys.length > 1) a.shared += 1;
    }
  }
  return [...out.values()].sort((a, b) => b.cost - a.cost || b.output - a.output);
}

/** The nodes whose range costs may be too high: before v0.76, a node
 *  counted a session's whole cost again after each restart. */
export function oldNodes(rows: UsageRow[]): string[] {
  return [...new Set(rows.filter((r) => r.window.priced === undefined && r.node).map((r) => r.node!))].sort();
}

/** "a", "a and b", "a, b, and c". */
export function listed(names: string[]): string {
  if (names.length < 3) return names.join(" and ");
  return `${names.slice(0, -1).join(", ")}, and ${names[names.length - 1]}`;
}

/** Where a range starts, in epoch seconds: today from midnight where the
 *  reader is, the same moment for every node. */
export function rangeFrom(r: "today" | "week" | "all", now = Date.now()): number {
  if (r === "today") return new Date(now).setHours(0, 0, 0, 0) / 1000;
  // By five minutes, so that nodes can answer again from what they kept.
  if (r === "week") return Math.floor(now / 300_000) * 300 - 7 * 86400;
  return 0;
}
