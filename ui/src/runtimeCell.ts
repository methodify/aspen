// What a cell of the Machines page's runtime table says (Proposal
// 2026-12-M): one runtime on one machine, from the roster. Pure, so the
// cases are tested apart from the page.

import type { MeshHostNode, RuntimeOverview, RuntimeRun, RuntimeStatus } from "./api";

export const RUNTIMES = ["claude", "codex", "agy"] as const;

/** The first Aspen version that reports runtimes. */
export const FIRST = "0.75.0";

/** Whether the runtime's publisher says what its newest version is. When it
 *  doesn't, the runtime's updater is the only one to ask. A node up to
 *  0.77.0 doesn't say, and never knows agy's. */
export function published(o: Pick<RuntimeOverview, "published">, harness: string): boolean {
  return o.published ? o.published.includes(harness) : harness !== "agy";
}

export function newer(a: string, b: string): boolean {
  const p = (v: string) => v.split(/[.+-]/).slice(0, 3).map((x) => parseInt(x, 10) || 0);
  const [x, y] = [p(a), p(b)];
  for (let i = 0; i < 3; i++) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) > (y[i] ?? 0);
  return false;
}

export interface Cell {
  /** The installed version, when there is one to show. */
  version: string | null;
  /** In place of a version, or beside it. */
  note: string | null;
  /** `current`: nothing newer is known. `behind`: something is. */
  level: "current" | "behind" | "plain" | "broken" | "none";
  canUpdate: boolean;
  updating: RuntimeRun | null;
  /** Agents running another version than the installed one. */
  stale: string | null;
  staleTitle: string | null;
  canStartAgain: boolean;
}

const cell = (over: Partial<Cell>): Cell => ({
  version: null, note: null, level: "none", canUpdate: false, updating: null, stale: null, staleTitle: null, canStartAgain: false, ...over,
});

const agents = (n: number) => `${n} agent${n === 1 ? "" : "s"}`;

/** The line about running agents that don't run the installed version. */
export function staleLine(st: RuntimeStatus): { text: string; title: string; known: number } | null {
  const other = st.running.filter((r) => r.version !== st.version);
  const known = other.filter((r) => r.version !== null);
  const unknown = other.find((r) => r.version === null)?.agents ?? 0;
  const n = known.reduce((a, r) => a + r.agents, 0);
  if (n + unknown === 0) return null;
  const text = [
    n > 0 && (known.length === 1 ? `${agents(n)} still on ${known[0]!.version}` : `${agents(n)} on other versions`),
    unknown > 0 && `${agents(unknown)} on an unknown version`,
  ].filter(Boolean).join(", ");
  const title = other.map((r) => `${r.version ?? "not known"}: ${agents(r.agents)}`).join("\n");
  return { text, title: `A running agent keeps its version until it starts again.\n${title}`, known: n };
}

export function cellOf(n: MeshHostNode, harness: string, newest: string | null, known: boolean): Cell {
  if (n.serves && !n.serves.includes("agents")) return cell({ note: "runs no agents" });
  if (!n.runtimes) {
    if (n.version && newer(FIRST, n.version)) return cell({ note: `needs Aspen ${FIRST}` });
    return cell({ note: n.link_up === false ? "no link" : "no reading yet" });
  }
  const st = n.runtimes.find((r) => r.harness === harness);
  if (!st) return cell({ note: "no reading yet" });
  if (!st.installed) return cell({ note: "not installed" });
  const linked = n.link_up !== false;
  if (st.needs_restart) return cell({ note: `installed since Aspen started; to use it, start Aspen on ${n.node} again` });
  const updating = linked && st.run?.state === "running" ? st.run : null;
  const s = staleLine(st);
  const base = { version: st.version, updating, stale: s?.text ?? null, staleTitle: s?.title ?? null };
  if (st.from_image) return cell({ ...base, level: "plain", note: st.version ? "from its image" : "from its image; it doesn't answer" });
  const canStartAgain = linked && !updating && !!st.version && !!s && s.known > 0 && !(st.again && !st.again.finished_at);
  if (!st.version) return cell({ ...base, level: "broken", note: "installed, but it doesn't answer", canUpdate: linked && !updating });
  const behind = !!newest && newer(newest, st.version);
  const level = behind ? "behind" : known && newest ? "current" : "plain";
  return cell({ ...base, level, canUpdate: linked && !updating && level !== "current", canStartAgain });
}

const DAY = 86400;

/** How the last update ended, while that's still news: a good ending for a
 *  day, a bad one until the version changes. */
export function endingOf(st: RuntimeStatus | undefined, now: number): { text: string; bad: boolean; output: string[] } | null {
  const r = st?.run;
  if (!r || r.state === "running" || !r.finished_at) return null;
  const bad = r.state === "failed" || r.state === "timed_out" || r.state === "interrupted";
  if (bad ? st.version !== r.to : now - r.finished_at > DAY) return null;
  const text =
    r.state === "updated" ? `${r.from ?? "unknown"} → ${r.to ?? "unknown"}`
    : r.state === "already_newest" ? "already the newest its updater offers"
    : r.state === "failed" ? "the update failed"
    : r.state === "timed_out" ? "the update was stopped after 10 minutes"
    : "the update was cut off when Aspen stopped";
  return { text, bad, output: bad ? r.output : [] };
}

/** What "start idle agents again" did or is doing. */
export function againLine(st: RuntimeStatus | undefined, now: number): { text: string; left: { agent: string; why: string }[] } | null {
  const a = st?.again;
  if (!a) return null;
  if (!a.finished_at) return { text: `starting idle agents again… ${a.done.length} done`, left: [] };
  if (now - a.finished_at > DAY) return null;
  const did = a.done.length ? `started ${agents(a.done.length)} again` : "no agent was idle";
  return { text: a.left.length ? `${did}; left ${a.left.length} as ${a.left.length === 1 ? "it was" : "they were"}` : a.done.length ? did : "no agent needed it", left: a.left };
}

/** The machines "update all" would take. The node decides; this is for the
 *  button. */
export function behindOn(nodes: MeshHostNode[], harness: string, newest: string | null, known: boolean): string[] {
  return nodes.filter((n) => cellOf(n, harness, newest, known).canUpdate).map((n) => n.node);
}

/** Something is under way that the page should follow closely. */
export function moving(d: { nodes: MeshHostNode[]; runtimes?: RuntimeOverview }): boolean {
  if (d.runtimes?.update_all && !d.runtimes.update_all.finished_at) return true;
  return d.nodes.some((n) => n.link_up !== false && (n.runtimes ?? []).some((r) => r.run?.state === "running" || (r.again && !r.again.finished_at)));
}
