// What the Library page shows (docs/LIBRARIES.md), worked out from a
// library's records: its patterns in one list, and what waits for you.
import { useCallback, useEffect, useMemo } from "react";
import { api, type Agent, type Board, type Collection, type LibraryInfo, type LibraryNote, type LibraryUse, type LibraryView, type ProjectUse, type StandardDraft, type StandardVersion } from "./api";
import { panesOf } from "./boardOps";
import { projectStatus, isLibrary } from "./boardStatus";
import { addressOf, findAgent } from "./agentAddr";
import { usePoll } from "./hooks";

export type PatternState = "draft" | "accepted" | "wanted" | "found" | "published" | "withdrawn" | "skipped";

/** One row of the list: a draft, a published standard, or both. */
export interface Pattern {
  /** The draft's id, or the standard's name. */
  key: string;
  name: string;
  title: string;
  description: string;
  state: PatternState;
  draft?: StandardDraft;
  /** The newest version that isn't withdrawn. */
  latest?: StandardVersion;
  versions: StandardVersion[];
  look: boolean;
  /** Its place in the librarian's order, from 1. */
  place?: number;
}

/** The newest version that a project can start from: not withdrawn and, when an
 * organization keeps a catalog of the library, listed in it. Newest first. */
export function usableOf(versions: StandardVersion[]): StandardVersion | undefined {
  return versions.find((v) => !v.withdrawn && (!v.catalog || v.catalog === "listed"));
}

/** What waits for you comes first. */
const ORDER: PatternState[] = ["draft", "accepted", "wanted", "found", "published", "withdrawn", "skipped"];

/** A name as a title, for a pattern that has none yet. */
export function titleOf(title: string | undefined, name: string): string {
  if (title?.trim()) return title.trim();
  const words = name.replace(/-/g, " ");
  return words.charAt(0).toUpperCase() + words.slice(1);
}

export function patternsOf(v: Pick<LibraryView, "standards" | "drafts" | "order">): Pattern[] {
  const byName = new Map(v.standards.map((s) => [s.name, s] as const));
  const drafted = new Set<string>();
  const out: Pattern[] = v.drafts.map((d) => {
    const s = byName.get(d.name);
    drafted.add(d.name);
    return {
      key: d.id,
      name: d.name,
      title: titleOf(d.title || s?.latest?.title, d.name),
      description: d.description || s?.latest?.description || "",
      state: d.state,
      draft: d,
      latest: s?.latest ?? undefined,
      versions: s?.versions ?? [],
      look: !!d.look,
    };
  });
  for (const s of v.standards) {
    if (drafted.has(s.name)) continue;
    const from = s.latest ?? s.versions[0];
    out.push({
      key: s.name,
      name: s.name,
      title: titleOf(from?.title, s.name),
      description: from?.description ?? "",
      state: s.latest ? "published" : "withdrawn",
      latest: s.latest ?? undefined,
      versions: s.versions,
      look: !!s.look,
    });
  }
  const places = new Map((v.order ?? []).filter((n) => out.some((p) => p.name === n && p.state !== "skipped")).map((n, i) => [n, i + 1] as const));
  for (const p of out) if (p.state !== "skipped") p.place = places.get(p.name);
  return out.sort((a, b) => ORDER.indexOf(a.state) - ORDER.indexOf(b.state) || a.title.localeCompare(b.title));
}

export type PatternSort = "name" | "place";

/** The list by the librarian's order, or as `patternsOf` gives it: by state,
 *  then by name. One without a place comes after those that have one. */
export function sortPatterns(l: Pattern[], by: PatternSort): Pattern[] {
  return by === "place" ? [...l].sort((a, b) => (a.place ?? Infinity) - (b.place ?? Infinity) || 0) : l;
}

export type PatternFilter = "all" | "review" | "found" | "skipped";

export function inFilter(p: Pattern, f: PatternFilter): boolean {
  if (f === "review") return p.state === "draft";
  if (f === "found") return p.state === "found";
  if (f === "skipped") return p.state === "skipped";
  return p.state !== "skipped";
}

/** The word on a pattern's row. */
export function stateWord(p: Pattern): string {
  const n = p.latest?.version;
  switch (p.state) {
    case "found":
      return "found";
    case "wanted":
      return "to be written";
    case "draft":
      return n ? "change to review" : "draft to review";
    case "accepted":
      return "accepted";
    case "skipped":
      return "not wanted";
    case "withdrawn":
      return "withdrawn";
    case "published":
      return `version ${n}`;
  }
}

export const openQuestions = (notes: LibraryNote[]) => notes.filter((n) => n.what === "question" && !n.answer).sort((a, b) => a.at - b.at);
export const openFaults = (notes: LibraryNote[]) => notes.filter((n) => n.what === "fault" && !n.sent).sort((a, b) => a.at - b.at);
/** What was decided about a pattern, newest first. */
export const decisionsOn = (notes: LibraryNote[], name: string) =>
  notes.filter((n) => (n.what === "decision" || (n.what === "question" && n.answer)) && (n.touches ?? []).includes(name)).sort((a, b) => b.at - a.at);

/** What the librarian still has to check the pattern's text against. */
export const toCheck = (notes: LibraryNote[], name: string) => decisionsOn(notes, name).filter((n) => !(n.looked ?? []).includes(name));

/** What publishing does: each draft with the version it becomes, and the
 *  projects that get a work item, because they use a pattern that changes. */
export function publishPlan(patterns: Pattern[], uses: LibraryUse[]) {
  const items = patterns
    .filter((p) => p.state === "accepted" && p.draft)
    .map((p) => ({ pattern: p, from: p.versions.reduce((n, v) => Math.max(n, v.version), 0) }));
  const changing = new Set(items.filter((i) => i.from > 0).map((i) => i.pattern.name));
  const told = new Map<string, string>();
  for (const u of uses) if (changing.has(u.name)) told.set(u.project, u.project_name || u.project);
  return { items, told: [...told.values()].sort((a, b) => a.localeCompare(b)) };
}

/** The projects that use the library, with what each uses. */
export function usersOf(uses: LibraryUse[]): { project: string; name: string; uses: LibraryUse[] }[] {
  const m = new Map<string, { project: string; name: string; uses: LibraryUse[] }>();
  for (const u of uses) {
    const e = m.get(u.project) ?? { project: u.project, name: u.project_name || u.project, uses: [] };
    e.uses.push(u);
    m.set(u.project, e);
  }
  return [...m.values()].sort((a, b) => a.name.localeCompare(b.name));
}

const refsOf = (b: Board) => [...panesOf(b.layout).flatMap((p) => (p.kind === "session" && p.agent ? [p.agent] : [])), ...(b.bench ?? []).map((e) => e.agent)];

/** The agents of a project that a side copy can answer for (CONSULT.md),
 *  which only Claude agents can. The one that holds the most comes first;
 *  what a stopped one holds isn't known here. */
export function askable(board: Board | undefined, agents: Agent[]): Agent[] {
  const found = new Map<string, Agent>();
  for (const r of board ? refsOf(board) : []) {
    const a = findAgent(agents, r);
    if (a && !a.moved_to && (a.harness ?? "claude") === "claude") found.set(a.name, a);
  }
  const held = (a: Agent) => a.summary?.context_tokens ?? 0;
  return [...found.values()].sort((a, b) => held(b) - held(a) || a.name.localeCompare(b.name));
}

/** Who is ticked before you choose: the ones you picked last time, or the
 *  only one there is. With more, it's yours to say who did the work. */
export function firstPick(kept: string[] | undefined, who: Agent[]): string[] {
  if (kept?.length) return kept;
  return who.length === 1 ? [addressOf(who[0])] : [];
}

/** The projects a library can learn from: those of its mesh that aren't
 *  libraries, with the machines their agents are on. */
export function harvestable(boards: Board[], agents: Agent[], mesh: string | null | undefined, here: string | undefined): { id: string; name: string; nodes: string[] }[] {
  return boards
    .filter((b) => !b.deleted && !b.query && !isLibrary(b) && (!mesh || !b.mesh || b.mesh === mesh))
    .sort((a, b) => Number(projectStatus(a) !== "active") - Number(projectStatus(b) !== "active") || a.name.localeCompare(b.name))
    .map((b) => {
      const nodes = refsOf(b).map((r) => {
        const a = findAgent(agents, r);
        return a ? (a.remote ? a.node : (here ?? a.node)) : r.split("@")[2];
      });
      return { id: b.id, name: b.name, nodes: [...new Set(nodes.filter((n): n is string => !!n))].sort() };
    });
}

/** SKILL.md without its header, which the page shows as the title. */
export function bodyOf(text: string): string {
  const m = /^---\r?\n[\s\S]*?\r?\n---\r?\n?/.exec(text);
  return (m ? text.slice(m[0].length) : text).replace(/^\s*# .*\r?\n/, "").trim();
}

/** `repo@node@commit:path` in words; null when it's written another way. */
export function originOf(from: string): { repo: string; node: string; commit: string; path: string; uncommitted: boolean } | null {
  const m = /^([^@]+)@([^@]+)@([0-9a-f]+)(\+?):(.+)$/.exec(from);
  return m ? { repo: m[1], node: m[2], commit: m[3].slice(0, 7), path: m[5], uncommitted: m[4] === "+" } : null;
}

/** The libraries you can read, again when one changes here. */
/** The libraries in use. The original of one that joined an organization is
 *  left out, unless you ask for it: the copy goes on in its place. */
export function useLibraries(originals = false): { libraries: LibraryInfo[]; loaded: boolean; error: string | null; refresh: () => void } {
  const { data, error, refresh } = usePoll(
    useCallback(() => api.libraries(), []),
    30_000,
  );
  useOnLibraries(refresh);
  const libraries = useMemo(() => (data?.libraries ?? []).filter((l) => originals || !l.joined), [data, originals]);
  return { libraries, loaded: !!data, error, refresh: () => void refresh() };
}

/** The organization's collections whose library you can't open: you read
 *  what they published. A node from before there were any has none. */
export function useCollections(libraries: LibraryInfo[]): Collection[] {
  const { data, refresh } = usePoll(
    useCallback(() => api.collections(), []),
    60_000,
  );
  useOnLibraries(refresh);
  return othersCollections(data?.collections ?? [], libraries);
}

export const othersCollections = (l: Collection[], libraries: LibraryInfo[]) => l.filter((c) => !libraries.some((x) => x.id === c.id));

/** Why a collection's patterns aren't shown, in a sentence. */
export const awayWords = (c: Collection) => `${c.patterns.length ? "Some of its" : "Its"} patterns can't be read now: ${c.away?.replace(/[.\s]+$/, "")}.`;

export function useOnLibraries(refresh: () => unknown) {
  useEffect(() => {
    const on = () => void refresh();
    window.addEventListener("aspen:libraries", on);
    return () => window.removeEventListener("aspen:libraries", on);
  }, [refresh]);
}

/** A pattern that a new project starts from. */
export interface PickedStandard {
  library: string;
  name: string;
  version: number;
}

/** What the project said about the newer version of a pattern it uses, in
 *  words; null when it hasn't decided, or has to again. */
export function reviewWord(u: ProjectUse): string | null {
  if (!u.newer || u.to_review || u.reviewed?.version !== u.newer.version) return null;
  if (u.reviewed.word === "differs") return "and this project goes another way";
  return u.reviewed.until ? `put off until ${new Date(u.reviewed.until * 1000).toISOString().slice(0, 10)}` : "put off";
}

/** The patterns that go with the picked ones, directly or through another,
 *  and aren't picked. */
export function missingFriends(picked: PickedStandard[], held: Record<string, StandardVersion[]>): { library: string; v: StandardVersion }[] {
  const seen = new Set(picked.map((p) => `${p.library} ${p.name}`));
  const todo = picked.map((p) => ({ library: p.library, name: p.name }));
  const out: { library: string; v: StandardVersion }[] = [];
  for (let at = todo.shift(); at; at = todo.shift()) {
    const { library, name } = at;
    for (const g of held[library]?.find((v) => v.name === name)?.goes_with ?? []) {
      const v = held[library].find((x) => x.name === g);
      if (!v || seen.has(`${library} ${g}`)) continue;
      seen.add(`${library} ${g}`);
      out.push({ library, v });
      todo.push({ library, name: g });
    }
  }
  return out;
}

/** What the first agent of a project is asked, when the project starts from
 *  patterns. The person's own words come first. */
export function starterFor(own: string | undefined, picked: PickedStandard[]): string | undefined {
  if (!picked.length) return own;
  const ask =
    "This project starts from standards. Read each one with standards_get before you build anything. Then ask me, all at once, what they leave to the project, and say where what I'm building needs something that they don't cover. When I've answered, propose how to begin.";
  return own?.trim() ? `${own.trim()}\n\n${ask}` : ask;
}

/** The starter prompt of a test build. */
export function testBuildPrompt(title: string, name: string, version: number, library: string, librarian: string | null | undefined): string {
  return [
    `This is a test build of the standard ${name}, version ${version} (${title}), from the library “${library}”. Nobody has built a project from it yet. The point is to find what's wrong with the standard, not to make a product.`,
    "1. Read it with standards_get.\n2. Build the smallest project that shows whether it works, in this folder. Start from the standard's files, and follow its text as it's written. Where it leaves a choice to the project, take the plainest one.\n3. Compile and run what can run on this machine. Don't deploy anything, and don't sign in to anything.\n4. Keep a list as you go: what was missing, what was wrong, what you had to guess, and what you couldn't check here.",
    librarian
      ? `When you're done, send the list to @${librarian} with bus_send. Start it with “Test build of ${name}, version ${version}. Fix what it found in a new draft:”. Then give me a short summary.`
      : "When you're done, give me the list.",
  ].join("\n\n");
}
