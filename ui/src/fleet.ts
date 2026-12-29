// Mesh → Agents, worked out from the agents' rows (w-52f1): what each is
// set to, what it says it runs, and how the list filters and sorts.
import type { Agent, AgentSetup } from "./api";

/** The first Aspen version whose node says what an agent is set to. */
export const FIRST = "0.89.0";

export interface FleetRow {
  agent: Agent;
  name: string;
  repo: string;
  node: string;
  projects: string[];
  state: "busy" | "idle" | "stopped" | "away";
  runtime: string;
  setup: AgentSetup | null;
  /** The model it last answered with. */
  ran: string | null;
}

/** A model without what doesn't tell two apart: the long context mark, and
 *  the date of its release. */
export const plainModel = (m: string) => m.replace(/\[.*\]$/, "").replace(/-\d{8}$/, "");

/** "Opus 5.6" for `claude-opus-5-6`; any other name as it is. */
export function modelName(m: string): string {
  const long = /\[1m\]$/i.test(m) ? " 1M" : "";
  const p = /^claude-([a-z]+)-(\d+)(?:-(\d{1,2}))?$/.exec(plainModel(m));
  return p ? `${p[1]![0]!.toUpperCase()}${p[1]!.slice(1)} ${p[2]}${p[3] ? `.${p[3]}` : ""}${long}` : m;
}

/** What it should answer with, when that can be told. */
function meant(s: AgentSetup): string | null {
  return s.resolves ?? (s.model && /\d/.test(s.model) ? s.model : null);
}

/** It last answered with another model than it's set to. */
export function differs(r: FleetRow): boolean {
  const m = r.setup && meant(r.setup);
  return !!m && !!r.ran && plainModel(m) !== plainModel(r.ran);
}

const UNKNOWN = "not known";

/** The setting in words: the pick, or the default. */
export const setWords = (s: AgentSetup | null) => (!s ? UNKNOWN : s.model ? modelName(s.model) : "default");
export const ranWords = (r: FleetRow) => (r.ran ? modelName(plainModel(r.ran)) : UNKNOWN);

export const STATES: Record<FleetRow["state"], string> = { busy: "working", idle: "idle", stopped: "stopped", away: "can't be reached" };

export type Facet = "state" | "runtime" | "set" | "ran" | "effort" | "mode" | "version" | "node" | "project";
export const FACETS: { id: Facet; label: string; any: string; of: (r: FleetRow) => string[] }[] = [
  { id: "state", label: "State", any: "any state", of: (r) => [...(r.state === "busy" || r.state === "idle" ? ["running"] : []), STATES[r.state]] },
  { id: "runtime", label: "Runtime", any: "any runtime", of: (r) => [r.runtime] },
  { id: "set", label: "Model set", any: "any model set", of: (r) => [setWords(r.setup)] },
  { id: "ran", label: "Model it reports", any: "any model reported", of: (r) => [ranWords(r)] },
  { id: "effort", label: "Effort", any: "any effort", of: (r) => [r.agent.effort ?? "default"] },
  { id: "mode", label: "Mode", any: "any mode", of: (r) => [modeWords(r)] },
  { id: "version", label: "Runtime version", any: "any version", of: (r) => [r.setup?.version ? `${r.runtime} ${r.setup.version}` : UNKNOWN] },
  { id: "node", label: "Node", any: "any node", of: (r) => [r.node] },
  { id: "project", label: "Project", any: "any project", of: (r) => (r.projects.length ? r.projects : ["no project"]) },
];

export function modeWords(r: FleetRow): string {
  if (r.state === "stopped" || r.state === "away") return "not running";
  return r.setup?.mode_label ?? r.setup?.mode ?? UNKNOWN;
}

export interface Filter {
  text: string;
  differs: boolean;
  picks: Partial<Record<Facet, string>>;
}

export function matches(r: FleetRow, f: Filter, but?: Facet): boolean {
  if (f.differs && !differs(r)) return false;
  for (const x of FACETS) {
    const want = f.picks[x.id];
    if (want && x.id !== but && !x.of(r).includes(want)) return false;
  }
  const words = f.text.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return true;
  const s = r.setup;
  const hay = [r.name, r.agent.title, r.repo, r.node, r.runtime, r.agent.effort, s?.model, r.ran, s?.resolves, setWords(s), ranWords(r), s?.version, modeWords(r), ...r.projects].join(" ").toLowerCase();
  return words.every((w) => hay.includes(w));
}

/** A filter's choices, each with how many agents it would show. The one
 *  picked stays, even at none. */
export function choices(rows: FleetRow[], f: Filter, facet: Facet): { value: string; n: number }[] {
  const x = FACETS.find((y) => y.id === facet)!;
  const n = new Map<string, number>();
  for (const r of rows) if (matches(r, f, facet)) for (const v of x.of(r)) n.set(v, (n.get(v) ?? 0) + 1);
  const picked = f.picks[facet];
  if (picked && !n.has(picked)) n.set(picked, 0);
  return [...n].map(([value, n]) => ({ value, n })).sort((a, b) => a.value.localeCompare(b.value, undefined, { numeric: true }));
}

export type SortBy = "name" | "runtime" | "set" | "ran" | "effort" | "mode" | "active";
const EFFORT = ["low", "medium", "high", "xhigh", "max"];
export function sortRows(rows: FleetRow[], by: SortBy, down: boolean): FleetRow[] {
  const text = (a: string, b: string) => a.localeCompare(b, undefined, { numeric: true, sensitivity: "base" });
  const key: Record<SortBy, (a: FleetRow, b: FleetRow) => number> = {
    name: () => 0,
    runtime: (a, b) => text(`${a.runtime} ${a.setup?.version ?? ""}`, `${b.runtime} ${b.setup?.version ?? ""}`),
    set: (a, b) => text(setWords(a.setup), setWords(b.setup)),
    ran: (a, b) => text(ranWords(a), ranWords(b)),
    effort: (a, b) => EFFORT.indexOf(a.agent.effort ?? "") - EFFORT.indexOf(b.agent.effort ?? ""),
    mode: (a, b) => text(modeWords(a), modeWords(b)),
    active: (a, b) => (b.agent.last_active ?? 0) - (a.agent.last_active ?? 0),
  };
  const byName = (a: FleetRow, b: FleetRow) => text(a.name, b.name) || text(a.repo, b.repo) || text(a.node, b.node);
  return [...rows].sort((a, b) => (key[by](a, b) || byName(a, b)) * (down ? -1 : 1));
}

/** How many answer with each model, most first. */
export function tally(rows: FleetRow[]): { model: string; n: number }[] {
  const n = new Map<string, number>();
  for (const r of rows) n.set(ranWords(r), (n.get(ranWords(r)) ?? 0) + 1);
  return [...n].map(([model, n]) => ({ model, n })).sort((a, b) => Number(a.model === UNKNOWN) - Number(b.model === UNKNOWN) || b.n - a.n || a.model.localeCompare(b.model));
}

/** One running agent for each machine and runtime: whom to ask which models
 *  and modes there are. */
export function toAsk(rows: FleetRow[]): FleetRow[] {
  const by = new Map<string, FleetRow>();
  for (const r of rows) {
    const k = `${r.node} ${r.setup?.version ?? ""}`;
    if ((r.state === "idle" || r.state === "busy") && !by.has(k)) by.set(k, r);
  }
  return [...by.values()];
}
