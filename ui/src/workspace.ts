// The person's workspace, for the places that start an agent (w-3bf4): a
// node the organization's controller hosts for them. It stops when no one
// uses it, and it may not exist yet, so the mesh doesn't always list it.
// Starting it is the controller's to do; then its node joins the relay.
import { useCallback, useEffect, useRef, useState } from "react";
import { hosting, Refusal, startWorkspace, type Hosting, type Workspace } from "./grove";
import { asPerson, controller } from "./orgConsole";

const EVERY = 2000;
/** How long to try again while the last stop finishes. */
const STOPPING_FOR = 60_000;

export interface WorkspaceChoice {
  /** Null when the person has none yet: a start makes it. */
  workspace: Workspace | null;
  /** Asked to start, and not running yet. */
  starting: boolean;
  /** Why it didn't start. */
  error: string | null;
  start: () => void;
}

/** Why a workspace is as it is. The controller's record speaks of "its
 *  person", and that's who reads it here. */
export function whyLine(why: string): string {
  return why.replace(/^Its person /, "You ").replace(/^One of its person's /, "One of your ");
}

/** What to say about a workspace that isn't running. */
export function workspaceLine(c: Pick<WorkspaceChoice, "workspace" | "starting">): string {
  const w = c.workspace;
  if (w?.state === "stopping") return `${w.name} is stopping. It starts again when that's done.`;
  if (c.starting || w?.state === "starting") return `Starting ${w ? w.name : "your workspace"}. This can take half a minute.`;
  if (!w) return "You don't have a workspace yet. The organization runs it for you, and starting it makes it.";
  return `${w.name} is stopped.${w.why ? ` ${whyLine(w.why)}` : ""}`;
}

/** The person's workspace, or null when no controller serves this console
 *  or the organization hosts none. */
export function useWorkspace(): WorkspaceChoice | null {
  const [h, setH] = useState<Hosting | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    if (controller) {
      asPerson((api) => hosting(api))
        .then((x) => alive.current && setH(x))
        .catch(() => {});
    }
    return () => {
      alive.current = false;
    };
  }, []);
  // Something else may start or stop it: follow it until it settles.
  const state = h?.workspace?.state;
  const moving = starting || state === "starting" || state === "stopping";
  useEffect(() => {
    if (!moving) return;
    const t = window.setInterval(() => {
      asPerson((api) => hosting(api))
        .then((x) => {
          if (!alive.current) return;
          setH(x);
          const w = x.workspace;
          if (w?.state === "running") setStarting(false);
        })
        .catch(() => {});
    }, EVERY);
    return () => window.clearInterval(t);
  }, [moving]);
  // Asked for, and stopped again: the start failed, and `why` says how.
  const asked = useRef(false);
  useEffect(() => {
    if (!starting || !asked.current || state !== "stopped") return;
    asked.current = false;
    setStarting(false);
    setError(whyLine(h?.workspace?.why ?? "") || "It didn't start.");
  }, [starting, state, h]);
  const start = useCallback(() => {
    setError(null);
    setStarting(true);
    asked.current = false;
    const until = Date.now() + STOPPING_FOR;
    const go = () => {
      if (!alive.current) return;
      asPerson((api, csrf) => startWorkspace(api, csrf))
        .then((x) => {
          if (!alive.current) return;
          asked.current = true;
          setH(x);
          if (x.workspace?.state === "running") setStarting(false);
        })
        .catch((e: unknown) => {
          if (!alive.current) return;
          if (e instanceof Refusal && e.code === "stopping" && Date.now() < until) {
            window.setTimeout(go, EVERY);
            return;
          }
          setStarting(false);
          setError(e instanceof Error ? e.message : String(e));
        });
    };
    go();
  }, []);
  if (!h?.hosted) return null;
  return { workspace: h.workspace, starting, error, start };
}
