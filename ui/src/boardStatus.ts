import { wentOn } from "./joins";
import { findAgent } from "./agentAddr";
/* A board's members and their state (BOARDS.md §10): who is on it — the
 * session panes of a laid-out board, or the fleet query of a dynamic one —
 * and, for the rail, the Boards page, the board's header and Now, how
 * many are busy, live and idle, down, waiting on the operator, or running
 * background work. */
import { useEffect, useState } from "react";
import { api, type Agent, type Board, type BoardNode } from "./api";
import type { Presence } from "./components";
import { presenceOf } from "./components";
import { every } from "./feed";

export interface DynamicQuery {
  node?: string;
  channel?: string;
  state?: "busy" | "live" | "attention" | "activity" | "any";
  name?: string;
  style?: "grid" | "main";
}

export function matchQuery(a: Agent, q: DynamicQuery, attention: Set<string>): boolean {
  if (q.node && a.node !== q.node) return false;
  if (q.channel && a.channel !== q.channel) return false;
  if (q.name && !a.name.toLowerCase().includes(q.name.toLowerCase())) return false;
  switch (q.state ?? "live") {
    case "busy":
      return a.live && a.turn_state === "busy";
    case "live":
      return a.live;
    case "attention":
      return attention.has(a.name);
    case "activity":
      return (a.activities?.running ?? 0) > 0;
    default:
      return true;
  }
}

/** The agent names a laid-out board's session panes hold. */
export function paneAgents(n: BoardNode): string[] {
  if (n.kind === "split") return n.children.flatMap(paneAgents);
  return n.kind === "session" && n.agent ? [n.agent] : [];
}

/** Find a pane's agent in the fleet, however the board wrote it
 *  (agentAddr.ts). */
function lookup(byName: Map<string, Agent>, name: string): Agent | undefined {
  return byName.get(name) ?? findAgent([...byName.values()], name);
}

export interface BoardStatus {
  members: Agent[];
  /** Panes naming a session this console does not know (gone, or on an
   *  unreachable node). */
  unknown: number;
  busy: number;
  idle: number;
  off: number;
  waiting: number;
  activity: number;
  /** One reading for the whole board: busy if any member is, else idle if
   *  any is live, else off. */
  presence: Presence;
  /** Every member's presence, busy first — the constituent meter's bars. */
  bars: Presence[];
}

export function boardStatus(b: Board, agents: Agent[], waiting: Set<string>): BoardStatus {
  const byName = new Map(agents.map((a) => [a.name, a] as const));
  let members: Agent[];
  let unknown = 0;
  if (b.query) {
    members = agents.filter((a) => matchQuery(a, b.query as DynamicQuery, waiting));
  } else if (wentOn(b)) {
    members = []; // They're on its copy in the organization.
  } else {
    const seen = new Set<string>();
    members = [];
    // The bench is the team too (PROPOSALS-2026-10-T §3).
    for (const n of [...paneAgents(b.layout), ...(b.bench ?? []).map((e) => e.agent)]) {
      const a = lookup(byName, n);
      if (!a) {
        unknown++;
        continue;
      }
      if (seen.has(a.name)) continue;
      seen.add(a.name);
      members.push(a);
    }
  }
  const pres = members.map((a) => presenceOf(a.live, a.turn_state));
  const busy = pres.filter((p) => p === "busy").length;
  const idle = pres.filter((p) => p === "idle").length;
  const off = pres.length - busy - idle + unknown;
  const order: Record<Presence, number> = { busy: 0, idle: 1, off: 2 };
  const bars = [...pres, ...Array<Presence>(unknown).fill("off")].sort((x, y) => order[x] - order[y]);
  return {
    members,
    unknown,
    busy,
    idle,
    off,
    waiting: members.filter((a) => waiting.has(a.name)).length,
    activity: members.filter((a) => (a.activities?.running ?? 0) > 0).length,
    presence: busy ? "busy" : idle ? "idle" : "off",
    bars,
  };
}

/** "3 busy · 2 idle · 1 down · 1 waiting on you" */
export function describeStatus(s: BoardStatus): string {
  const parts: string[] = [];
  if (s.busy) parts.push(`${s.busy} busy`);
  if (s.idle) parts.push(`${s.idle} idle`);
  if (s.off) parts.push(`${s.off} down`);
  if (s.waiting) parts.push(`${s.waiting} waiting on you`);
  if (s.activity) parts.push(`${s.activity} with background work`);
  return parts.length ? parts.join(" · ") : "no sessions";
}

/** The boards, kept fresh: loaded once, again every 15 s, and whenever a
 *  board is saved here (`aspen:boards`). */
export function useBoards(): Board[] {
  const [boards, setBoards] = useState<Board[]>([]);
  useEffect(() => {
    let stop = false;
    const load = () => api.boards().then((b) => !stop && setBoards(b)).catch(() => {});
    const end = every(load, 15000, ["boards"]);
    window.addEventListener("aspen:boards", load);
    return () => {
      stop = true;
      end();
      window.removeEventListener("aspen:boards", load);
    };
  }, []);
  return boards;
}

/** A project's life (PROPOSALS-2026-11-A §A-1); absent is active. */
export function projectStatus(b: Board): "active" | "paused" | "archived" {
  return b.status === "paused" || b.status === "archived" ? b.status : "active";
}

/** A library of standards: a project too, with a page of its own. */
export function isLibrary(b: Board): boolean {
  return b.settings?.kind === "library";
}

/** The rail's projects (A-7): active ones the operator keeps there, in
 *  their synced order (then by name); and the hidden ones with someone
 *  waiting on the operator, which are never hidden entirely. */
export function railProjects(boards: Board[], agents: Agent[], waiting: Set<string>): { shown: Board[]; hiddenWaiting: Board[] } {
  boards = boards.filter((b) => !isLibrary(b));
  const active = boards.filter((b) => projectStatus(b) === "active");
  const order = (b: Board) => b.rail?.order ?? Number.MAX_SAFE_INTEGER;
  const shown = active
    .filter((b) => b.rail?.shown !== false)
    .sort((x, y) => order(x) - order(y) || x.name.localeCompare(y.name));
  const hiddenWaiting = boards.filter(
    (b) => (b.rail?.shown === false || projectStatus(b) !== "active") && boardStatus(b, agents, waiting).waiting > 0,
  );
  return { shown, hiddenWaiting };
}
