// The pure part of `@`, `#`, `%` and `^` completion (mentions.tsx): the
// token at the caret, everyone and everything it can name, and their order.

import type { Agent, Board, WorkItem } from "./api";
import { projectsOf } from "./boardOps";
import { inOrder } from "./fuzzy";

// ------------------------------------------------------------ the token

/** `@` an agent or a person, `#` a channel, `%` a work item, `^` a file. */
export type Sigil = "@" | "#" | "%" | "^";

export interface MentionToken {
  /** Where the sigil is in the text. */
  start: number;
  sigil: Sigil;
  /** What follows the sigil, up to the cursor. */
  query: string;
}

/** The `@name`, `#channel`, `%work` or `^file` being typed at `caret`, if
 *  any. A sigil in the middle of a word (an email address, `a#b`) doesn't
 *  count, and neither do `50 %` and a key such as `^C`. */
export function mentionAt(text: string, caret: number): MentionToken | null {
  const before = text.slice(0, caret);
  const loose = /(^|[\s([{"'`,;])([%^])(\S*)$/.exec(before);
  if (loose) {
    const sigil = loose[2] as Sigil;
    const query = loose[3] ?? "";
    const start = before.length - query.length - 1;
    if (sigil === "%" && /\d\s$/.test(before.slice(0, start))) return null;
    if (sigil === "^" && /^[A-Z]$/.test(query)) return null;
    return { start, sigil, query };
  }
  const m = /(^|[\s([{"'`,;])([@#])([A-Za-z0-9_.:@-]*)$/.exec(before);
  if (!m) return null;
  const sigil = m[2] as Sigil;
  const query = m[3] ?? "";
  if (sigil === "#" && query.includes("@")) return null;
  return { start: before.length - query.length - 1, sigil, query };
}

// ------------------------------------------------------------ candidates

export interface MentionCandidate {
  /** The address, a work item's id, or a file's path. */
  address: string;
  sigil: Sigil;
  kind: "agent" | "person" | "channel" | "work" | "file";
  /** What gets inserted, when that isn't the sigil and the address. */
  insert?: string;
  /** The project, else repo and node; a work item's title; a file's folder. */
  where: string;
  /** A work item's status. */
  state?: string;
  live: boolean;
  /** On the current project. */
  member: boolean;
}

function bareOf(a: Agent): string {
  return a.bare ?? a.name.split("@")[0] ?? a.name;
}

function repoOf(a: Agent): string {
  const parts = (a.address ?? a.name).split("@");
  return parts[1] ?? "";
}

/** Everyone addressable from here: agents (the current project's first),
 *  `@operator`, the mesh's other people, and channels. Agents get the shortest address the bus
 *  resolves: `name@repo`, plus `@node` when that repo is on several nodes. */
export function mentionCandidates(
  agents: Agent[],
  boards: Board[],
  projectId: string | null,
  people: { id: string; name: string; handle: string; owner: boolean }[] = [],
): MentionCandidate[] {
  const shown = agents.filter((a) => !a.moved_to);
  const count = new Map<string, number>();
  for (const a of shown) {
    const k = `${bareOf(a)}@${repoOf(a)}`;
    count.set(k, (count.get(k) ?? 0) + 1);
  }
  const project = projectId ? boards.find((b) => b.id === projectId) ?? null : null;
  const out: MentionCandidate[] = [];
  const seen = new Set<string>();
  for (const a of shown) {
    const repo = repoOf(a);
    const short = `${bareOf(a)}@${repo}`;
    const full = a.address ?? (a.name.split("@").length >= 3 ? a.name : `${a.name}@${a.node}`);
    const address = (count.get(short) ?? 0) > 1 ? full : short;
    if (seen.has(address)) continue;
    seen.add(address);
    const home = projectsOf(boards, a.name)[0] ?? null;
    out.push({
      address,
      sigil: "@",
      kind: "agent",
      where: home ? home.name : `${repo}${a.remote ? ` · ${a.node}` : ""}`,
      live: a.live,
      member: !!project && !!home && home.id === project.id,
    });
  }
  out.push({ address: "operator", sigil: "@", kind: "person", where: "you", live: true, member: true });
  // The mesh's other people (Part 2 §5.6), as `@person:<handle>`.
  for (const p of people.filter((p) => !p.owner)) {
    out.push({ address: `person:${p.handle}`, sigil: "@", kind: "person", where: p.name, live: true, member: true });
  }
  const channels = new Set<string>();
  for (const a of shown) if (a.channel) channels.add(a.channel);
  for (const c of [...channels].sort()) {
    out.push({ address: c, sigil: "#", kind: "channel", where: "channel", live: false, member: false });
  }
  return out;
}

/** The candidates for a token: members of the project first, then the
 *  closest matches, running before stopped. */
export function filterMentions(all: MentionCandidate[], tok: MentionToken, limit = 40): MentionCandidate[] {
  const q = tok.query.toLowerCase();
  const score = (c: MentionCandidate): number => {
    const a = c.address.toLowerCase();
    if (!q) return 1;
    if (a.startsWith(q)) return 0;
    if (a.split(/[@\-_.]/).some((p) => p.startsWith(q))) return 1;
    if (a.includes(q)) return 2;
    return -1;
  };
  return all
    .filter((c) => c.sigil === tok.sigil)
    .map((c) => ({ c, s: score(c) }))
    .filter((x) => x.s >= 0)
    .sort(
      (x, y) =>
        Number(y.c.member) - Number(x.c.member) ||
        x.s - y.s ||
        Number(y.c.live) - Number(x.c.live) ||
        x.c.address.localeCompare(y.c.address),
    )
    .slice(0, limit)
    .map((x) => x.c);
}


// ------------------------------------------------------------ work items

const WORK_ORDER = ["in_progress", "open", "blocked", "deferred", "done"];

/** The work items that match what follows `%`: by id or by words in the
 *  title first, then with its characters in order in the title. Items under
 *  way come before open ones, and finished ones last. The id alone is
 *  inserted: it's what the agents' work tools take. */
export function workMentions(items: WorkItem[], query: string, limit = 40): MentionCandidate[] {
  const q = query.toLowerCase();
  const rank = (w: WorkItem): number | null => {
    if (!q) return 0;
    const title = w.title.toLowerCase();
    if (w.id.startsWith(q) || w.id.replace(/^w-/, "").startsWith(q)) return 0;
    if (title.split(/[^\p{L}\p{N}]+/u).some((p) => p.startsWith(q))) return 1;
    if (title.includes(q)) return 2;
    const s = inOrder(q, w.title);
    // Below any plain match, the best first.
    return s === null ? null : 3 + 1 / (1 + s);
  };
  return items
    .flatMap((w) => {
      const s = rank(w);
      return s === null ? [] : [{ w, s }];
    })
    .sort(
      (x, y) =>
        Number(x.w.status === "done") - Number(y.w.status === "done") ||
        x.s - y.s ||
        WORK_ORDER.indexOf(x.w.status) - WORK_ORDER.indexOf(y.w.status) ||
        y.w.edited - x.w.edited,
    )
    .slice(0, limit)
    .map(({ w }) => ({
      address: w.id,
      sigil: "%",
      kind: "work",
      insert: w.id,
      where: w.title,
      state: w.status.replace("_", " "),
      live: w.status === "in_progress",
      member: true,
    }));
}

// ------------------------------------------------------------ files

/** `rel`, a path in the agent's folder, as an entry of the `^` list. The
 *  path is inserted as it is, in backticks when it has a space. */
export function fileMention(rel: string): MentionCandidate {
  const cut = rel.lastIndexOf("/");
  return {
    address: rel,
    sigil: "^",
    kind: "file",
    insert: /\s/.test(rel) ? `\`${rel}\`` : rel,
    where: cut > 0 ? rel.slice(0, cut) : "",
    live: false,
    member: true,
  };
}

/** Of the files found for what was typed a moment ago, those that match
 *  what is typed now. */
export function stillMatching(rels: string[], query: string): string[] {
  return query ? rels.filter((r) => inOrder(query.replace(/\\/g, "/"), r) !== null) : rels;
}

/** `path` relative to `root`, `/`-separated; null when it isn't in it. */
export function relativeTo(root: string, path: string): string | null {
  const n = (p: string) => p.replace(/^\\\\\?\\/, "").replace(/\\/g, "/").replace(/\/+$/, "");
  const base = `${n(root)}/`;
  return n(path).startsWith(base) ? n(path).slice(base.length) : null;
}
