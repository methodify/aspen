// An agent's background work in words, the same everywhere
// (docs/ACTIVITY.md §3).

import type { Activity, ActivityCounts } from "./api";

/** What each kind in the ledger is called. */
export const KIND: Record<string, string> = { task: "command", agent: "subagent", workflow: "workflow", monitor: "monitor" };

/** "1 command running", "2 subagents, 1 workflow running"; empty when
 *  nothing is. */
export function backgroundLabel(c: ActivityCounts | null | undefined): string {
  if (!c) return "";
  const of = (n: number, kind: string) => (n > 0 ? `${n} ${KIND[kind]}${n === 1 ? "" : "s"}` : "");
  const parts = [of(c.tasks, "task"), of(c.agents, "agent"), of(c.workflows, "workflow"), of(c.monitors, "monitor")].filter(Boolean);
  return parts.length > 0 ? `${parts.join(", ")} running` : "";
}

/** How far back the activity panel looks. */
export type ActivityRange = "8h" | "24h" | "7d" | "all";

export const ACTIVITY_RANGES: { id: ActivityRange; hours: number; words: string }[] = [
  { id: "8h", hours: 8, words: "the last 8 hours" },
  { id: "24h", hours: 24, words: "the last 24 hours" },
  { id: "7d", hours: 168, words: "the last 7 days" },
  { id: "all", hours: Infinity, words: "all time" },
];

/** Whether an item belongs in the range: it still runs, or it ended (or,
 *  when its end isn't known, last started) within it. An item with no
 *  readable time is always in. */
export function inActivityRange(a: Pick<Activity, "status" | "started_at" | "ended_at" | "detail">, range: ActivityRange, now: number): boolean {
  if (a.status === "running") return true;
  const hours = ACTIVITY_RANGES.find((r) => r.id === range)?.hours ?? Infinity;
  const resumed = a.detail["resumed_at"];
  const at = Date.parse(a.ended_at ?? (typeof resumed === "string" ? resumed : null) ?? a.started_at ?? "");
  return Number.isNaN(at) || now - at <= hours * 3_600_000;
}

const RANGE_KEY = "aspen.activity.range";

/** The range last chosen in this browser; 8 hours until one is. */
export function storedActivityRange(): ActivityRange {
  try {
    const v = localStorage.getItem(RANGE_KEY);
    return ACTIVITY_RANGES.find((r) => r.id === v)?.id ?? "8h";
  } catch {
    return "8h";
  }
}

export function storeActivityRange(r: ActivityRange): void {
  try {
    localStorage.setItem(RANGE_KEY, r);
  } catch {
    // Without storage, the choice lasts as long as the page.
  }
}
