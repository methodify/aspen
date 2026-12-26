// What the goal card says: whose move it is, in words.
import type { GoalView, GoalWakes, ProjectGoal } from "./api";

const bare = (n: string) => n.split("@")[0];

export type SavedGoal = ProjectGoal;

export const ALWAYS_ASK = "Spending money, deploying outside this machine, deleting data the team didn't make, writing to people outside the project, and changing something I decided.";

export const newGoal = (members: string[]): SavedGoal => ({
  text: "",
  lead: members.length === 1 ? members[0] : undefined,
  decide: "undoable",
  always_ask: ALWAYS_ASK,
  stage_waits: false,
  life: "active",
});

export function goalSays(d: GoalView, g: SavedGoal): { title: string; text: string } {
  const lead = g.lead ? `@${bare(g.lead)}` : "the lead";
  if (g.life === "paused") return { title: "Paused", text: "Members finish what they have in progress, and take nothing new." };
  const m = d.move;
  if (!m) return { title: "Not running", text: d.work ? "The project isn't active." : "Work items are off for this project." };
  const n = "items" in m ? (m.items ?? []).length : 0;
  switch (m.state) {
    case "under_way":
      return { title: "Under way", text: "Someone is at work, or takes the next item by themselves." };
    case "waiting_for_you":
      return { title: "Waiting for you", text: `Everything left waits for ${n === 1 ? "one thing" : `${n} things`} that only you can do. Nothing runs until then.` };
    case "stage_end":
      return { title: "A stage is finished", text: "Members take nothing new until you've looked at it. To let them start the next stage, select go on." };
    case "said_met":
      return { title: `${lead} says it's met`, text: "Check what shows it, then close the goal or say what's missing." };
    case "waiting":
      return { title: "Waiting", text: "Everything left waits for a date." };
    case "needs_lead":
      return {
        title: `Needs ${lead}`,
        text:
          m.why === "nothing_left"
            ? "No work is left to take. The next work isn't planned yet, or the goal is met."
            : m.why === "outlines"
              ? "What comes next is an outline, and needs detail before anyone can start."
              : `${n === 1 ? "An item stays" : `${n} items stay`} where ${n === 1 ? "it is" : "they are"} until something changes.`,
      };
  }
}

const CAME: Record<string, string> = { finished: "an item was finished", added: "work was added", decided: "a decision was made", changed: "an item changed", nothing: "nothing changed" };

/** What came of waking the lead. */
export const wakeResult = (r?: string): string => (r ? (CAME[r] ?? r) : "at work on it");

/** What keeps Aspen from waking the lead, when it's more than a pause. */
export function heldSays(w: GoalWakes, limit: number, g: SavedGoal): string | null {
  const lead = g.lead ? `@${bare(g.lead)}` : "the lead";
  if (w.held === "limit") return `Aspen woke ${lead} ${limit} times in 24 hours, the project's limit. You can raise it in Settings.`;
  if (w.held === "no_progress") return `Aspen woke ${lead} about the same thing without getting further. It goes on when something changes or you write to ${lead}.`;
  if (w.held === "lead_off") return `${lead} isn't running. Start the agent, or choose another lead.`;
  return null;
}
