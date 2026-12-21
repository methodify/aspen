// One name for an agent (PROPOSALS-2026-11-E): its full address,
// `name@repo@node`, the same from every node. The node an agent runs on
// accepts that form as well as its local `name@repo`; boards record the
// full form, so a project still finds its members after the console
// attaches to another node.
import type { Agent } from "./api";

let selfNode = "";
let ownerName = "";

/** The owner's name (App sets it from `/api/node`). */
export function setOwnerName(name: string | null | undefined) {
  ownerName = name ?? "";
}

/** How the console shows `operator`: the owner's name, else `@operator`.
 *  The address stays `@operator`; this is only the label. */
export function operatorLabel(): string {
  return ownerName && ownerName !== "operator" ? ownerName : "@operator";
}

/** The node this console talks to (App sets it from `/api/node`). */
export function setSelfNode(node: string | null | undefined) {
  selfNode = node ?? "";
}

/** The full address for a name as this console knows it: a local
 *  `name@repo` gains this node; a full address stays as it is. */
export function qualify(name: string): string {
  if (!name || name === "operator") return name;
  return name.split("@").length === 2 && selfNode ? `${name}@${selfNode}` : name;
}

/** An agent's full address. */
export function addressOf(a: Agent): string {
  return a.address ?? qualify(a.name);
}

/** The agent a reference names, however it was written: its local name,
 *  its full address, or a local name a console attached to another node
 *  wrote (then the one agent with that name@repo, if only one). */
export function findAgent(agents: Agent[], ref: string): Agent | undefined {
  const exact = agents.find((a) => a.name === ref || a.address === ref);
  if (exact) return exact;
  const p = ref.split("@");
  if (p.length === 3) {
    // This node's own agent, from a node that did not send `address`.
    return agents.find((a) => !a.remote && a.name === `${p[0]}@${p[1]}` && (!a.address || a.address === ref) && (!selfNode || p[2] === selfNode));
  }
  if (p.length === 2) {
    const hits = agents.filter((a) => a.remote && a.name.startsWith(`${ref}@`));
    return hits.length === 1 ? hits[0] : undefined;
  }
  return undefined;
}

/** Whether two references name the same agent. */
export function sameAgent(a: string, b: string): boolean {
  return a === b || qualify(a) === qualify(b);
}
