// What the person at this console may do on a project, and whose each agent
// on it is (w-6204). The node says it, from the signed role list, on a
// project with more than one person; without it, everything is allowed, and
// the node still checks each call.
import { sameAgent } from "./agentAddr";
import type { Board, BoardNode } from "./api";
import { ApiError } from "./api";
import { panesOf, removePane, stageBench } from "./boardOps";

type With = Pick<Board, "yours">;

/** Whether the role has a capability, by its name in a role list. */
export const can = (b: With, cap: string): boolean => !b.yours || b.yours.may.includes(cap);

/** Someone else's agent that the role doesn't let this person open. */
export const isClosed = (b: With, agent: string): boolean => !!b.yours?.closed.some((a) => sameAgent(a, agent));

/** Whose an agent is: null for this person's own. */
export function whoseIs(b: With, agent: string): string | null {
  for (const [a, who] of Object.entries(b.yours?.whose ?? {})) if (sameAgent(a, agent)) return who ?? "someone else";
  return null;
}

/** The desk without the agents this person can't open. An emptied desk
 *  keeps the pane's id, so something can be put there. */
export function openDesk(b: Board): BoardNode {
  let tree: BoardNode = b.layout;
  for (const p of panesOf(b.layout)) {
    if (p.agent && isClosed(b, p.agent)) tree = removePane(tree, p.id) ?? { kind: "empty", id: p.id };
  }
  return tree;
}

export const openBench = (b: Board) => stageBench(b).filter((e) => !isClosed(b, e.agent));

/** `next` with every agent of `cur` that the desk doesn't show still on the
 *  team: leaving one out of the layout and the bench would take it off. */
export function keepClosed(cur: Board, next: Board): Board {
  const on = [...panesOf(next.layout).map((p) => p.agent), ...(next.bench ?? []).map((e) => e.agent)];
  const lost = [...panesOf(cur.layout).map((p) => p.agent), ...(cur.bench ?? []).map((e) => e.agent)].filter(
    (a): a is string => !!a && isClosed(cur, a) && !on.some((x) => !!x && sameAgent(x, a)),
  );
  return lost.length ? { ...next, bench: [...(next.bench ?? []), ...lost.map((agent) => ({ agent, at: Date.now() / 1000 }))] } : next;
}

const an = (w: string) => (/^[aeiou]/.test(w) ? "an" : "a");

/** "You're a contributor on this project", and what that allows; null for
 *  someone who can change everything. */
export function roleSays(b: With): string | null {
  const y = b.yours;
  if (!y?.role || y.may.includes("project.admin")) return null;
  const can: string[] = ["read it"];
  if (y.may.includes("work.write")) can.push("work on it with your agents");
  else if (y.may.includes("agent.run.read")) can.push("put your own agents on it");
  const asks = [y.may.includes("consult.ask") && "ask it questions", y.may.includes("work.request") && !y.may.includes("work.write") && "request work"].filter(Boolean);
  const list = can.length > 1 ? `${can.slice(0, -1).join(", ")} and ${can.at(-1)}` : can[0];
  return `You're ${an(y.role)} ${y.role} on this project. You can ${list}.${asks.length ? ` Your agents can ${asks.join(" and ")}.` : ""}`;
}

/** That this copy of the project may be behind, or null. `when` puts a time
 *  in words. */
export function behindSays(b: With, when: (ms: number) => string): string | null {
  const a = b.yours?.apart;
  if (!a) return null;
  const off = [...(a.home ? ["The project home"] : []), ...a.who.map((n) => `${n}'s machines`)];
  if (off.length === 0) off.push("The other machines that have this project");
  const names = off.length > 1 ? `${off.slice(0, -1).join(", ")} and ${off.at(-1)}` : off[0];
  const verb = off.length === 1 && a.home ? "is" : "are";
  const age = a.since ? `This copy is from ${when(a.since * 1000)}, and may be behind.` : "This copy may be behind.";
  return `${names} ${verb} off or can't be reached. ${age}`;
}

/** The node refused a change, rather than not hearing of it. */
export const refused = (e: unknown): boolean => e instanceof ApiError && e.status >= 400 && e.status < 500;

/** A refusal as a person reads it. */
export const refusal = (e: unknown): string => {
  const t = (e instanceof Error ? e.message : String(e)).replace(/^forbidden: /, "");
  return t.charAt(0).toUpperCase() + t.slice(1);
};
