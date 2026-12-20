// A Claude session's goal (`/goal`), read by the node from the transcript:
// a "goal active" chip on the session's status line, and a pip on fleet
// rows. The hover text gives the goal's text and the last check's reason.
import type { Goal } from "./api";
import { relTime } from "./components";

function ago(iso?: string | null): string | null {
  if (!iso) return null;
  const t = Date.parse(iso);
  return Number.isNaN(t) ? null : relTime(t / 1000);
}

/** The hover text: the goal, when it was set, and what the last check said. */
export function goalHint(g: Goal): string {
  const lines = [`Goal: “${g.condition}”`];
  const set = ago(g.set_at);
  const checks = g.checks === 1 ? "1 check" : `${g.checks} checks`;
  lines.push([set ? `Set ${set} ago` : null, checks].filter(Boolean).join(" · "));
  if (g.last_reason) {
    const when = ago(g.last_check_at);
    lines.push(`Last check${when ? ` (${when} ago)` : ""}: ${g.last_reason}`);
  }
  lines.push("To clear it, send /goal clear.");
  return lines.join("\n");
}

/** "goal active", only while the goal is active. */
export function GoalChip({ goal }: { goal?: Goal | null }) {
  if (!goal?.active) return null;
  return (
    <span className="chip goal-chip" title={goalHint(goal)}>
      goal active
    </span>
  );
}

/** A small mark for fleet rows. */
export function GoalPip({ goal }: { goal?: Goal | null }) {
  if (!goal?.active) return null;
  return <span className="goal-pip" title={goalHint(goal)} aria-label="goal active" />;
}
