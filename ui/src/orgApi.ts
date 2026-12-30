// An organization's controller as the console's views ask it, under
// `/api/v1` (w-19a5; the controller's docs/API.md). `testdata/org-v1` holds
// its examples, and the tests read them.
//
// Nothing here is kept in the browser, and trust never comes from here:
// certificates, issuers, and relays come only in the bundle that
// orgConsole.ts verifies.
import { useCallback, useEffect, useRef, useState } from "react";
import { read, Refusal, send } from "./grove";
import { asPerson } from "./orgConsole";

/** What the person may do with what an answer holds. The controller
 *  decides again when they ask. */
export interface Acts {
  may: string[];
  /** Why not now, for an act they'd expect. */
  why_not: Record<string, string>;
}

export interface OrgWorkspace {
  name: string;
  /** `starting`, `running`, `stopping`, `stopped`, or `deleted`. */
  state: string;
  since: string;
  why: string | null;
  /** What it's in use for: `turn`, `sign_in`, `background`, `consult`. */
  busy_why: string | null;
  /** A deleted one's files are gone too. */
  files_gone: boolean;
  /** Whether a question or a message from another person's machine starts
   *  it when it's stopped. An older controller has no such setting. */
  others_may_start?: boolean;
}

export interface WorkspaceAnswer extends Acts {
  hosted: boolean;
  limits: { idle_secs: number; unattended_secs: number; retention_secs: number } | null;
  workspace: OrgWorkspace | null;
}

/** What the controller knows of how a machine stands now. An earlier
 *  controller sends none of the last three. */
export interface Standing {
  /** `node`, `console`, `workspace`, or `service`. */
  kind: string;
  /** Its relay has a connection from it. Null when it doesn't know. */
  connected?: boolean | null;
  last_seen?: string | null;
  /** A workspace's, as `OrgWorkspace.state`. */
  state?: string | null;
}

export interface OrgMachine extends Acts, Standing {
  name: string;
  /** `node`, `console`, or `workspace`. */
  kind: string;
  added: string;
  renewed: string | null;
  fingerprint: string;
  /** `renews`, `needs_sign_in`, `session`, or `workspace`. */
  sign_in: { state: string; until: string | null };
  runs: { aspen: string | null; reported: string; runtimes: { name: string; installed: boolean; version: string | null }[] } | null;
}

export interface MachinesAnswer {
  machines: OrgMachine[];
  may: string[];
}

export interface MeAnswer {
  person: { id: string; name: string; email?: string };
  admin: boolean;
  org: { id: string; name: string };
}

const get = <T>(what: string) => asPerson((api) => read<T>(`${api}/api/v1/${what}`));
const act = <T>(what: string, body?: unknown) => asPerson((api, csrf) => send<T>(`${api}/api/v1/${what}`, csrf, body));

export const orgApi = {
  me: () => get<MeAnswer>("me"),
  workspace: () => get<WorkspaceAnswer>("workspace"),
  workspaceAct: (what: "start" | "stop" | "delete") => act<WorkspaceAnswer>(`workspace/${what}`),
  othersMayStart: (on: boolean) => act<WorkspaceAnswer>("workspace/others-may-start", { on }),
  machines: () => get<MachinesAnswer>("machines"),
  removeMachine: (name: string) => act<MachinesAnswer>(`machines/${encodeURIComponent(name)}/remove`),
};

export interface OrgGroupRef {
  id: string;
  name: string;
}

/** Someone on a project. Their role is the strongest of their own
 *  (`direct`) and their workgroups' (`via`). */
export interface OrgMember extends Acts {
  person: string;
  name: string;
  email: string;
  active: boolean;
  role: string;
  direct: string | null;
  via: (OrgGroupRef & { role: string })[];
  last_owner: boolean;
}

export interface OrgProjectGroup extends OrgGroupRef {
  /** `grove`, or `directory` for one that follows a directory group. */
  kind: string;
  role: string;
  members: number;
  may: string[];
}

export interface ProjectAnswer extends Acts {
  project: { id: string; name: string; library: boolean; archived: boolean; archived_on: string | null };
  /** The person's own role. */
  role: string;
  members: OrgMember[];
  workgroups: OrgProjectGroup[];
  /** The roles someone can be given, strongest first. */
  roles: string[];
  /** The newest role list the controller signed. */
  signed: { serial: number; at: string } | null;
}

/** A project or library the person is on. */
export interface OrgProjectRow {
  id: string;
  name: string;
  role: string;
  /** The workgroup their role comes through (`group:Field team`), when it
   *  isn't their own. */
  via: string | null;
  members: number;
  archived: boolean;
  library: boolean;
}

export interface ProjectsAnswer {
  projects: OrgProjectRow[];
  may: string[];
  kinds: string[];
}

export interface CatalogAnswer extends Acts {
  /** The acts that need a new sign-in. */
  new_sign_in?: string[];
  serial: number;
  standards: { name: string; version: number; added_by: string; added_on: string; withdrawn_on: string | null }[];
  required: { name: string; set_by: string; since: string; workgroup: OrgGroupRef | null; may: string[] }[];
  /** Those a pattern can be required of, for a person who may. */
  workgroups: OrgGroupRef[];
}

export interface WorkgroupsAnswer {
  workgroups: (OrgGroupRef & { kind: string; members: number; owners: string[]; projects: number; mine: boolean })[];
  follows_directory: boolean;
  may: string[];
}

export interface WorkgroupAnswer extends Acts {
  workgroup: OrgGroupRef & { kind: string; directory_name: string | null; synced: string | null; sync_error: string | null };
  members: (Acts & { person: string; name: string; email: string; active: boolean; owner: boolean })[];
  projects: (OrgGroupRef & { role: string })[];
}

const at = encodeURIComponent;
const onProject = <T = ProjectAnswer>(id: string, what: string, body?: unknown) => act<T>(`projects/${at(id)}/${what}`, body);
const onGroup = <T = WorkgroupAnswer>(id: string, what: string, body?: unknown) => act<T>(`workgroups/${at(id)}/${what}`, body);

export const orgProjects = {
  list: () => get<ProjectsAnswer>("projects"),
  create: (name: string, kind: "project" | "library") => act<ProjectAnswer>("projects", { name, kind }),
  get: (id: string) => get<ProjectAnswer>(`projects/${at(id)}`),
  setMember: (id: string, email: string, role: string) => onProject(id, "members", { email, role }),
  removeMember: (id: string, person: string) => onProject(id, `members/${at(person)}/remove`),
  setGroup: (id: string, workgroup: string, role: string) => onProject(id, "workgroups", { workgroup, role }),
  removeGroup: (id: string, workgroup: string) => onProject(id, `workgroups/${at(workgroup)}/remove`),
  archive: (id: string) => onProject(id, "archive"),
  restore: (id: string) => onProject(id, "restore"),
  catalog: (id: string) => get<CatalogAnswer>(`projects/${at(id)}/catalog`),
  require: (id: string, name: string, workgroup?: string) => onProject<CatalogAnswer>(id, "catalog/require", { name, ...(workgroup ? { workgroup } : {}) }),
  stopRequiring: (id: string, name: string) => onProject<CatalogAnswer>(id, "catalog/stop-requiring", { name }),
};

export const orgGroups = {
  list: () => get<WorkgroupsAnswer>("workgroups"),
  create: (name: string) => act<WorkgroupAnswer>("workgroups", { name }),
  get: (id: string) => get<WorkgroupAnswer>(`workgroups/${at(id)}`),
  rename: (id: string, name: string) => onGroup(id, "rename", { name }),
  setMember: (id: string, email: string, owner: boolean) => onGroup(id, "members", { email, owner }),
  removeMember: (id: string, person: string) => onGroup(id, `members/${at(person)}/remove`),
  remove: (id: string) => onGroup<WorkgroupsAnswer>(id, "delete"),
};

/** How long until the next look: a workspace on its way is followed until
 *  it settles. */
export const FOLLOW = 2_000;
export const LOOK = 45_000;
export const paceOf = (a: WorkspaceAnswer | null) => (a?.workspace && ["starting", "stopping"].includes(a.workspace.state) ? FOLLOW : LOOK);

/** An answer that stays current while its view is on screen. `act` runs a
 *  change and shows what it answers; a look that began before the change
 *  is dropped, because it's older. */
export function useOrgAnswer<T>(load: () => Promise<T>, pace: (a: T | null) => number) {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  // The controller has no such thing for this person, or no such view yet.
  const [none, setNone] = useState(false);
  const turn = useRef(0);
  const take = useCallback((ask: () => Promise<T>) => {
    const mine = ++turn.current;
    return ask().then((a) => {
      if (mine !== turn.current) return;
      setData(a);
      setError(null);
      setNone(false);
    });
  }, []);
  const refresh = useCallback(() => {
    const asked = take(load);
    const mine = turn.current;
    return asked.catch((e: unknown) => {
      if (mine !== turn.current) return;
      setError(said(e));
      setNone(e instanceof Refusal && e.status === 404);
    });
  }, [take, load]);
  const every = pace(data);
  useEffect(() => {
    void refresh();
    const back = () => document.visibilityState === "visible" && void refresh();
    document.addEventListener("visibilitychange", back);
    return () => {
      turn.current++;
      document.removeEventListener("visibilitychange", back);
    };
  }, [refresh]);
  useEffect(() => {
    const t = window.setInterval(() => document.visibilityState === "visible" && void refresh(), every);
    return () => window.clearInterval(t);
  }, [refresh, every]);
  return { data, error, none, refresh, act: take };
}

export const said = (e: unknown) => (e instanceof Error ? e.message : String(e));

// ── words ───────────────────────────────────────────────────────────────

/** "30 minutes", "8 hours", "30 days". */
export function span(secs: number): string {
  const [n, unit] = secs % 86400 === 0 && secs >= 86400 ? [secs / 86400, "day"] : secs % 3600 === 0 && secs >= 3600 ? [secs / 3600, "hour"] : [Math.max(1, Math.round(secs / 60)), "minute"];
  return `${n} ${unit}${n === 1 ? "" : "s"}`;
}

const BUSY: Record<string, string> = {
  turn: "an agent is working",
  sign_in: "someone is signing in to a runtime on it",
  background: "a command runs in the background",
  consult: "an agent is answering a question",
};
/** Why it's in use, or null when nothing runs on it. */
export const busyWords = (why: string | null) => (why === null ? null : (BUSY[why] ?? "it's in use"));

const STATE: Record<string, string> = { starting: "Starting", running: "Running", stopping: "Stopping", stopped: "Stopped", deleted: "Deleted" };
export const stateWord = (state: string) => STATE[state] ?? state;

const KIND: Record<string, string> = { node: "Your machine", console: "A browser", workspace: "Your workspace" };
export const kindWord = (kind: string) => KIND[kind] ?? kind;

const ROLE: Record<string, string> = {
  owner: "Everything, and who is on the project",
  builder: "Runs agents, and changes files and work",
  contributor: "Reads, asks the project's agents, and sends requests",
  reviewer: "Reads and comments",
  observer: "Reads",
};
/** What a role is for, in a few words; "" for one this console doesn't know. */
export const roleHint = (role: string) => ROLE[role] ?? "";

/** How someone who isn't there by a role of their own is on a project. */
export const viaWords = (via: OrgMember["via"]) => (via.length ? `through ${via.map((v) => `${v.name} (${v.role})`).join(", ")}` : "");

/** Your place on a project, in the list of yours. */
export const projectWords = (p: OrgProjectRow) =>
  [`You're ${/^[aeiou]/.test(p.role) ? "an" : "a"} ${p.role}${p.via ? `, through ${p.via.replace(/^group:/, "")}` : ""}`, `${p.members} ${p.members === 1 ? "person" : "people"}`].join(" · ");

/** What keeps a machine in the organization. */
export function signInWords(s: OrgMachine["sign_in"], day: (d: string) => string): string {
  if (s.state === "renews") return s.until ? `Signed in until ${day(s.until)}` : "Signed in";
  if (s.state === "needs_sign_in") return "Needs you to sign in. Run aspen login on it.";
  if (s.state === "session") return "Works while you're signed in there";
  if (s.state === "workspace") return "Works while you can use Aspen here";
  return "";
}

/** How a machine stands now, in words: null when the controller doesn't
 *  say. A node that has a connection runs. One without may run too, so that
 *  isn't called stopped; a workspace is the controller's own, and is. */
export function machineStatus(m: Standing): { word: string; why: string; tone: "on" | "moving" | "off" | "wrong"; seen: string | null } | null {
  const seen = m.last_seen ?? null;
  if (m.state === "starting" || m.state === "stopping") return { word: stateWord(m.state), why: "The controller is on it.", tone: "moving", seen: null };
  if (m.state && m.state !== "running") return { word: stateWord(m.state), why: "The controller stopped it. Its files are kept.", tone: "off", seen };
  if (typeof m.connected !== "boolean") return null;
  if (m.connected) return { word: m.kind === "console" ? "Connected" : "Running", why: "It has a connection to the controller now.", tone: "on", seen: null };
  if (m.state === "running") return { word: "Running, but not connected", why: "The controller started it and has no connection from it.", tone: "wrong", seen };
  return { word: "Not connected", why: m.kind === "console" ? "The console isn't open there, or it can't reach the controller." : "It's off, or it can't reach the controller.", tone: "off", seen };
}
