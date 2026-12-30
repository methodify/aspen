// What the console says about the agents that answer for a project
// (docs/ASKING.md).
import type { ProjectAnswer } from "./api";
import { fmtTokens } from "./pages/sessionExtras";

/** What a person needs to know about an entry before asking: null when it
 *  can answer. */
export function answerTrouble(a: ProjectAnswer): string | null {
  if (!a.up && a.starts) return `${a.node} is a workspace that's stopped. A question may start it.`;
  if (!a.up) return `${a.node} is off or can't be reached, so it can't answer now.`;
  if (a.holds === null) return `${a.node} didn't say whether it answers.`;
  if (!a.holds) return a.mine ? "It doesn't answer: you haven't allowed it." : `It doesn't answer: ${a.person_name} hasn't allowed it.`;
  return null;
}

/** An allowance as typed: "200000", "200,000", "200k", or "1.5M". Null
 *  when it isn't one. */
export function tokensOf(typed: string): number | null {
  const m = /^(\d+(?:\.\d+)?)\s*([km]?)$/i.exec(typed.trim().replace(/,/g, ""));
  if (!m) return null;
  const n = Math.round(Number(m[1]) * ({ k: 1e3, m: 1e6 }[m[2].toLowerCase()] ?? 1));
  return n > 0 && Number.isSafeInteger(n) ? n : null;
}

/** Why the allowance entered does nothing yet, or null. */
export function tooLittle(allowance: number | null, first: number | null): string | null {
  if (!allowance || !first || allowance >= first) return null;
  return `A first question reads about ${fmtTokens(first)} tokens now, so every question would be refused.`;
}

/** What the copy called for one answer, in a line. */
export function usesSay(tools: { refused?: string }[]): string {
  const no = tools.filter((t) => t.refused).length;
  return `${tools.length} tool ${tools.length === 1 ? "call" : "calls"}${no ? `, ${no} refused` : ""}`;
}
