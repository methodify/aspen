// The Work page's list, worked out from the node's answer (docs/WORK.md):
// whose turn each open item is, in words, and how items group and sort.
import type { FinishedWork, OpenWork, WorkTurn } from "./api";

export const TURNS: { id: WorkTurn; label: string; hint: string }[] = [
  { id: "you", label: "For you", hint: "Nothing moves here until you act." },
  { id: "nobody", label: "Nobody on it", hint: "These stay where they are until something changes." },
  { id: "going", label: "Under way", hint: "Agents are at work on these." },
  { id: "next", label: "Up next", hint: "Agents take these by themselves." },
  { id: "waiting", label: "Waiting", hint: "Something else comes first." },
];

export type GroupBy = "turn" | "project" | "person";
export interface Group {
  key: string;
  label: string;
  hint?: string;
  turn?: WorkTurn;
  items: OpenWork[];
}

const rank = (t: WorkTurn) => TURNS.findIndex((x) => x.id === t);

/** What frees more, and what is more urgent, first; then the oldest. */
export function bySize(a: OpenWork, b: OpenWork): number {
  return Number(!!b.asks_operator) - Number(!!a.asks_operator) || a.priority - b.priority || b.frees - a.frees || a.at - b.at;
}

/** The group of work for the owner of a mesh, when that isn't you. */
export const OWNER = "owner";

/** Who has it. `operator` is you, by whatever id the project has for you. */
function person(w: OpenWork): string {
  if (w.yours) return "operator";
  if (w.assignee === "operator" && w.yours === false) return OWNER;
  return w.assignee ? w.assignee.split("@").slice(0, 2).join("@") : "";
}

export function groupsOf(items: OpenWork[], by: GroupBy, name: { project: (id: string) => string; person: (key: string) => string }): Group[] {
  const inTurn = (l: OpenWork[]) => [...l].sort((a, b) => rank(a.turn) - rank(b.turn) || bySize(a, b));
  if (by === "turn") return TURNS.map((t) => ({ key: t.id, label: t.label, hint: t.hint, turn: t.id, items: items.filter((w) => w.turn === t.id).sort(bySize) })).filter((g) => g.items.length);
  const m = new Map<string, OpenWork[]>();
  for (const w of items) {
    const k = by === "project" ? w.project : person(w);
    m.set(k, [...(m.get(k) ?? []), w]);
  }
  const label = (k: string) => (by === "project" ? name.project(k) : k === "" ? "Nobody yet" : name.person(k));
  return [...m.entries()]
    .map(([key, l]) => ({ key, label: label(key), items: inTurn(l) }))
    .sort((a, b) => Number(a.key === "") - Number(b.key === "") || Number(b.key === "operator") - Number(a.key === "operator") || a.label.localeCompare(b.label));
}

export function matches(w: Pick<OpenWork, "id" | "title" | "assignee" | "labels">, q: string): boolean {
  const s = q.trim().toLowerCase();
  return !s || [w.id, w.title, w.assignee ?? "", ...(w.labels ?? [])].some((x) => x.toLowerCase().includes(s));
}

const day = (t: number) => new Date(t * 1000).toISOString().slice(0, 10);

/** Why the item is where it is. `who`: its assignee in words; `titleOf`: an
 *  item's title, when the list has it. */
export function whyText(w: OpenWork, who: string, titleOf: (id: string) => string | undefined): string {
  switch (w.why) {
    case "assigned":
      if (w.turn === "next") return `${who} takes it when it's free`;
      return w.status === "blocked" ? "Handed to you, and blocked until you answer" : "Assigned to you";
    case "request":
      return "Another project asks for it";
    case "answer":
      return "Waits until the project accepts it";
    case "date":
      return `Put off until ${w.defer_until ? day(w.defer_until) : "later"}`;
    case "deferred":
      return "Put off, without a date";
    case "due":
      return `Put off until ${w.defer_until ? day(w.defer_until) : "a day"}, which has passed`;
    case "items": {
      const [first] = w.waits;
      const more = w.waits.length - 1;
      const t = titleOf(first);
      return `Waits on ${first}${t ? ` ${t}` : ""}${more > 0 ? `, and ${more} more` : ""}`;
    }
    case "parts":
      return "Waits on its parts";
    case "outline":
      return `An outline: it needs detail or parts before ${who === "nobody" ? "anyone" : who} gets it`;
    case "unblocked":
      return "Still blocked, but what it waited on is done";
    case "said":
      return who === "nobody" ? "Blocked" : `With ${who}, blocked`;
    case "unassigned":
      return "Assigned to nobody, and no agent here takes work by itself";
    case "anyone":
      return "The next free agent on the project takes it";
    case "person":
      return `With ${who}`;
    case "works":
      return `${who} is working on it`;
    case "between":
      return `${who} has it`;
    case "idle":
      return `${who} has it in progress, but isn't working`;
    case "stopped":
      return `${who} is stopped`;
    case "unknown":
      return `No linked node has ${who}`;
    case "not_started":
      return `${who} doesn't take work by itself, so ask it to start`;
    default:
      return "";
  }
}

/** Finished items by the day they were closed, on this computer's clock. */
export function daysOf(items: FinishedWork[], now: number): { key: string; label: string; items: FinishedWork[] }[] {
  const key = (t: number) => new Date(t * 1000).toDateString();
  const today = key(now);
  const y = new Date(now * 1000);
  y.setDate(y.getDate() - 1);
  const out: { key: string; label: string; items: FinishedWork[] }[] = [];
  for (const w of items) {
    const k = key(w.closed_at);
    const last = out[out.length - 1];
    if (last?.key === k) last.items.push(w);
    else
      out.push({
        key: k,
        label: k === today ? "Today" : k === y.toDateString() ? "Yesterday" : new Date(w.closed_at * 1000).toLocaleDateString([], { weekday: "long", month: "long", day: "numeric" }),
        items: [w],
      });
  }
  return out;
}

export const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
