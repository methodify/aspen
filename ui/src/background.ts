// An agent's background work in words, the same everywhere
// (docs/ACTIVITY.md §3).

import type { ActivityCounts } from "./api";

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
