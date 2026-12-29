// An organization's controller as the console's views ask it, under
// `/api/v1` (w-19a5; the controller's docs/API.md). `testdata/org-v1` holds
// its examples, and the tests read them.
//
// Nothing here is kept in the browser, and trust never comes from here:
// certificates, issuers, and relays come only in the bundle that
// orgConsole.ts verifies.
import { useCallback, useEffect, useRef, useState } from "react";
import { read, send } from "./grove";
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
}

export interface WorkspaceAnswer extends Acts {
  hosted: boolean;
  limits: { idle_secs: number; unattended_secs: number; retention_secs: number } | null;
  workspace: OrgWorkspace | null;
}

export interface OrgMachine extends Acts {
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
const act = <T>(what: string) => asPerson((api, csrf) => send<T>(`${api}/api/v1/${what}`, csrf));

export const orgApi = {
  me: () => get<MeAnswer>("me"),
  workspace: () => get<WorkspaceAnswer>("workspace"),
  workspaceAct: (what: "start" | "stop" | "delete") => act<WorkspaceAnswer>(`workspace/${what}`),
  machines: () => get<MachinesAnswer>("machines"),
  removeMachine: (name: string) => act<MachinesAnswer>(`machines/${encodeURIComponent(name)}/remove`),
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
  const turn = useRef(0);
  const take = useCallback((ask: () => Promise<T>) => {
    const mine = ++turn.current;
    return ask().then((a) => {
      if (mine !== turn.current) return;
      setData(a);
      setError(null);
    });
  }, []);
  const refresh = useCallback(() => {
    const asked = take(load);
    const mine = turn.current;
    return asked.catch((e: unknown) => {
      if (mine === turn.current) setError(said(e));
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
  return { data, error, refresh, act: take };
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

/** What keeps a machine in the organization. */
export function signInWords(s: OrgMachine["sign_in"], day: (d: string) => string): string {
  if (s.state === "renews") return s.until ? `Signed in until ${day(s.until)}` : "Signed in";
  if (s.state === "needs_sign_in") return "Needs you to sign in. Run aspen login on it.";
  if (s.state === "session") return "Works while you're signed in there";
  if (s.state === "workspace") return "Works while you can use Aspen here";
  return "";
}
