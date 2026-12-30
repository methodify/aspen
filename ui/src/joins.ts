// Joining projects of your own mesh to an organization (docs/JOIN.md): what
// the node says, and the words for it. The page is pages/Join.tsx.
import type { Board } from "./api";

/** The join in a project's record, on the original. */
export interface JoinEntry {
  id: "out";
  state: "joining" | "joined" | "undone";
  mesh: string;
  org: string;
  /** The project in the organization. */
  to: string;
  node: string;
  /** Unix seconds. */
  at: number;
}

export interface JoinItem {
  source: string;
  name: string;
  library: boolean;
  step: string;
  to: string;
  to_name: string;
  state: "waiting" | "joining" | "joined" | "failed" | "skipped" | "undone";
  why: string;
}

export interface JoinRun {
  id: string;
  org: string;
  org_name: string;
  state: "approval" | "backup" | "missing" | "running" | "stopped" | "done" | "ended";
  approve_uri: string;
  why: string;
  missing: [string, string][];
  at: number;
  items: JoinItem[];
}

export interface JoinsAnswer {
  orgs: { mesh: string; name: string }[];
  /** Your own mesh; null when this machine has none. */
  from: { mesh: string; fingerprint: string } | null;
  node: string;
  projects: { id: string; name: string; library: boolean; joined: JoinEntry | null }[];
  most: number;
  run: JoinRun | null;
  joined: { id: string; name: string; library: boolean; join: JoinEntry }[];
}

export interface JoinMachine {
  name: string;
  why: "not_in" | "old" | "off";
  blocks: boolean;
}

export interface JoinCheck {
  id: string;
  name: string;
  library: boolean;
  blocked: string[];
  agents: { agent: string; node?: string; repo?: string }[];
  items: number;
  files: number;
  bytes: number;
  decisions: number;
  memory: number;
  versions: number;
  uses: string[];
  secrets: { place: string; line: number; what: string }[];
  /** Files that aren't on this machine yet. */
  away: number;
}

export interface JoinChecks {
  org: { mesh: string; name: string };
  from: { mesh: string; fingerprint: string };
  machines: JoinMachine[];
  backup: boolean;
  projects: JoinCheck[];
}

export interface JoinChoice {
  key: string;
  what: string;
  name: string;
  text: string;
}

export interface JoinSince {
  items: number;
  files: number;
  decisions: number;
  memory: number;
}

const n = (k: number, one: string, many = `${one}s`) => `${k} ${k === 1 ? one : many}`;
export const andList = (l: string[]) => (l.length < 2 ? (l[0] ?? "") : `${l.slice(0, -1).join(", ")}${l.length > 2 ? "," : ""} and ${l[l.length - 1]}`);

/** The project's join, on the original: none when it was undone. */
export function joinOf(b: Board): JoinEntry | null {
  const e = (b.joins ?? []).find((x) => x.id === "out") as JoinEntry | undefined;
  return e && e.state !== "undone" ? e : null;
}

/** It joined, and goes on in the organization: this one is the original. */
export const wentOn = (b: Board): boolean => joinOf(b)?.state === "joined";

/** The original that the project `id` of an organization was joined from. */
export const cameFrom = (boards: Board[], id: string): Board | null => boards.find((b) => !b.deleted && joinOf(b)?.to === id && wentOn(b)) ?? null;

/** What comes along, in a line. */
export function bringsWords(c: JoinCheck): string {
  const l = [
    c.versions ? n(c.versions, "published version") : "",
    c.items ? n(c.items, "work item") : "",
    c.files ? n(c.files, "file") : "",
    c.decisions ? n(c.decisions, "decision") : "",
    c.memory ? n(c.memory, "memory", "memories") : "",
  ].filter(Boolean);
  return l.length ? andList(l) : "Its Brief and settings";
}

/** What a machine of yours needs before the join. */
export function machineWords(m: JoinMachine, org: string): string {
  if (m.why === "not_in") return `${m.name} isn't signed in to ${org}. Sign it in there first, so that it can keep your projects.`;
  if (m.why === "old") return `${m.name} has an earlier Aspen, which can't join projects. Update it first.`;
  return `${m.name} is off, or can't be reached. What it changed and hasn't sent comes along when it's back.`;
}

export const itemState: Record<JoinItem["state"], string> = {
  waiting: "Waiting",
  joining: "Joining",
  joined: "Joined",
  failed: "Stopped",
  skipped: "Skipped",
  undone: "Undone",
};

/** Under a project's name while the run goes. */
export function itemWords(i: JoinItem, org: string): string {
  if (i.state === "failed") return i.why;
  if (i.state === "joined") return i.to_name && i.to_name !== i.name ? `It's named \u201c${i.to_name}\u201d in ${org}, where the name was taken.` : "";
  if (i.state !== "joining") return "";
  if (i.why) return `Waiting for ${i.why}.`;
  const now: Record<string, string> = {
    hold: "Checking it again.",
    make: `Making the project in ${org}.`,
    known: "Waiting for its members' list.",
    copy: "Copying it.",
    list: "Listing its versions in the catalog.",
    home: `Waiting until ${org} holds the copy.`,
    record: "Moving its agents.",
  };
  return now[i.step] ?? "";
}

/** What an undo leaves in the copy. */
export function sinceWords(s: JoinSince | null): string {
  if (!s) return "";
  const l = [s.items ? n(s.items, "work item") : "", s.files ? n(s.files, "file") : "", s.decisions ? n(s.decisions, "decision") : "", s.memory ? n(s.memory, "memory", "memories") : ""].filter(Boolean);
  return l.length ? `Since it joined, ${andList(l)} changed or came in the copy. They stay there, and don't come back with it.` : "Nothing changed in the copy since it joined.";
}

/** Changes from the original that a machine can't bring yet. */
export interface JoinWaits {
  since: number;
  why: string;
  node: string;
}

export function waitsWords(w: JoinWaits): string {
  return `${w.node} has late changes from the original of this project. They wait until it's sure to have everything that changed here (${w.why}).`;
}

/** What a choice is about. */
export function choiceWords(c: JoinChoice): string {
  const it = c.name ? ` \u201c${c.name}\u201d` : "";
  const w: Record<string, string> = {
    brief: "The Brief",
    goal: "The goal",
    notes: "Your notes",
    settings: "The settings",
    decision: "A decision",
    memory: `The memory${it}`,
    item_title: `The title of the work item${it}`,
    item_text: `The text of the work item${it}`,
    item_state: `The state of the work item${it}`,
    file: `The file${it}`,
    file_gone: `The file${it}, which was deleted in the original`,
  };
  return w[c.what] ?? `Something in the project${it}`;
}

/** An address that the console may open: the controller's own page. */
export function approveHref(uri: string): string | null {
  try {
    const u = new URL(uri);
    const local = ["localhost", "127.0.0.1", "[::1]"].includes(u.hostname) || u.hostname.endsWith(".localhost");
    return u.protocol === "https:" || (u.protocol === "http:" && local) ? u.href : null;
  } catch {
    return null;
  }
}
