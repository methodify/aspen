// How work items fit together (docs/WORK.md): the tree of an item and its
// parts, its links to other items, and the notes at the end of its body.
import type { WorkItem, WorkLink, WorkLinks } from "./api";

type Placed = Pick<WorkItem, "id" | "parent">;

export interface WorkNode<T> {
  w: T;
  depth: number;
  kids: WorkNode<T>[];
  /** It isn't what was asked for: it's here to show where its parts belong. */
  context: boolean;
}

/** The items `keep` picks, each under what it's part of. A parent that isn't
 *  picked comes along as context. Siblings keep the order of `all`, and at the
 *  top the headings come before items that are on their own. */
export function treeOf<T extends Placed>(all: T[], keep: (w: T) => boolean): WorkNode<T>[] {
  const byId = new Map(all.map((w) => [w.id, w]));
  const picked = new Set(all.filter(keep).map((w) => w.id));
  const here = new Set<string>();
  for (const id of picked) {
    here.add(id);
    for (const up of above(id, byId)) here.add(up.id);
  }
  const under = new Map<string, T[]>();
  const tops: T[] = [];
  for (const w of all) {
    if (!here.has(w.id)) continue;
    const up = above(w.id, byId).at(-1);
    if (up) under.set(up.id, [...(under.get(up.id) ?? []), w]);
    else tops.push(w);
  }
  const seen = new Set<string>();
  const node = (w: T, depth: number): WorkNode<T> => {
    seen.add(w.id);
    return { w, depth, context: !picked.has(w.id), kids: (under.get(w.id) ?? []).filter((k) => !seen.has(k.id)).map((k) => node(k, depth + 1)) };
  };
  const nodes = tops.map((w) => node(w, 0));
  // Two nodes can each make one item part of the other. Show them anyway.
  for (const w of all) if (here.has(w.id) && !seen.has(w.id)) nodes.push(node(w, 0));
  return [...nodes.filter((n) => n.kids.length > 0), ...nodes.filter((n) => n.kids.length === 0)];
}

/** What an item is part of, the outermost first. */
export function above<T extends Placed>(id: string, byId: Map<string, T>): T[] {
  const out: T[] = [];
  const seen = new Set([id]);
  let up = byId.get(id)?.parent;
  while (up && !seen.has(up)) {
    const w = byId.get(up);
    if (!w) break;
    seen.add(up);
    out.unshift(w);
    up = w.parent;
  }
  return out;
}

/** The rows to show, given which headings are unfolded. */
export function rowsOf<T extends Placed>(nodes: WorkNode<T>[], unfolded: (n: WorkNode<T>) => boolean): WorkNode<T>[] {
  return nodes.flatMap((n) => [n, ...(n.kids.length && unfolded(n) ? rowsOf(n.kids, unfolded) : [])]);
}

/** The same links the node gives with one item, from a list that has them all. */
export function linksOf(w: WorkItem, all: WorkItem[], byId = new Map(all.map((x) => [x.id, x]))): WorkLinks {
  const link = (x: WorkItem): WorkLink => ({ id: x.id, title: x.title, status: x.status, assignee: x.assignee });
  const those = (f: (x: WorkItem) => boolean) => all.filter(f).sort((a, b) => a.priority - b.priority || a.at - b.at).map(link);
  return {
    part_of: above(w.id, byId).map(link),
    parts: those((x) => x.parent === w.id),
    waits_on: those((x) => !!w.blocks?.includes(x.id)),
    holds_up: those((x) => !!x.blocks?.includes(w.id)),
    came_from: those((x) => x.id === w.found_from),
    led_to: those((x) => x.found_from === w.id),
  };
}

export interface WorkNote {
  by: string;
  /** As written on the item: `2026-12-23 10:20 UTC`. */
  when: string;
  at: number | null;
  text: string;
}

/** An item's body without the notes at its end, and the notes, oldest first. */
export function notesOf(body: string): { text: string; notes: WorkNote[] } {
  const head = /(?:^|\n\n)— @(\S+) \((\d{4}-\d\d-\d\d \d\d:\d\d UTC)\): /g;
  const found = [...body.matchAll(head)];
  if (!found.length) return { text: body, notes: [] };
  return {
    text: body.slice(0, found[0].index),
    notes: found.map((m, i) => {
      const at = Date.parse(m[2].replace(" UTC", "Z").replace(" ", "T"));
      return { by: m[1], when: m[2], at: Number.isNaN(at) ? null : at / 1000, text: body.slice(m.index + m[0].length, found[i + 1]?.index).trim() };
    }),
  };
}

/** How long, in the largest unit that says something: `45m`, `3h`, `2d`. */
export function span(secs: number): string {
  const m = Math.max(1, Math.round(secs / 60));
  if (m < 60) return `${m}m`;
  const h = Math.round(m / 60);
  return h < 48 ? `${h}h` : `${Math.round(h / 24)}d`;
}

/** A date field's value for a time, and back: the start of that day here. */
export function dateValue(at?: number | null): string {
  if (!at) return "";
  const d = new Date(at * 1000);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}
export function dateTime(v: string): number {
  const [y, m, d] = v.split("-").map(Number);
  return y && m && d ? new Date(y, m - 1, d).getTime() / 1000 : 0;
}
