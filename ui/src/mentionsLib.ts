// The pure part of `@` and `#` completion (mentions.tsx): the token at the
// caret, everyone addressable, and their order.

import type { Agent, Board } from "./api";
import { projectsOf } from "./boardOps";

// ------------------------------------------------------------ the token

export interface MentionToken {
  /** Where the sigil is in the text. */
  start: number;
  sigil: "@" | "#";
  /** What follows the sigil, up to the cursor. */
  query: string;
}

/** The `@name` or `#channel` being typed at `caret`, if any. A sigil in the
 *  middle of a word (an email address, `a#b`) doesn't count. */
export function mentionAt(text: string, caret: number): MentionToken | null {
  const before = text.slice(0, caret);
  const m = /(^|[\s([{"'`,;])([@#])([A-Za-z0-9_.:@-]*)$/.exec(before);
  if (!m) return null;
  const sigil = m[2] as "@" | "#";
  const query = m[3] ?? "";
  if (sigil === "#" && query.includes("@")) return null;
  return { start: before.length - query.length - 1, sigil, query };
}

// ------------------------------------------------------------ candidates

export interface MentionCandidate {
  /** What gets inserted, without the sigil. */
  address: string;
  sigil: "@" | "#";
  kind: "agent" | "person" | "channel";
  /** The project, else repo and node. */
  where: string;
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

