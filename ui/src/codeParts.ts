// What the console says about a project's code (docs/CODE.md).
import type { CodeLook, CodePart, CodePlace, CodeRead } from "./api";

/** Where a part can be read, in a few words. */
export function placeSays(p: CodePlace): string {
  const whose = p.mine ? "yours" : p.person_name;
  const state = p.up
    ? p.holds === false
      ? "its person doesn't let the project read it now"
      : p.holds === null
        ? "it didn't say whether the project may read it"
        : ""
    : p.starts
      ? "a stopped workspace, which a read can start"
      : "off or can't be reached";
  return `${p.node} · ${whose}${state ? ` · ${state}` : ""}`;
}

/** Whether an agent could read it now. */
export const readable = (p: CodePart): boolean => p.places.some((x) => (x.up && x.holds !== false) || x.starts);

/** What someone's agent did with the code. */
export function readSays(r: CodeRead): string {
  const at = r.path ? ` ${r.path}` : "";
  switch (r.what) {
    case "about":
      return "looked at what's there";
    case "search":
      return "searched it";
    case "log":
      return r.path ? `read the history of${at}` : "read its history";
    case "read":
      return r.path ? `read${at}` : "listed the top folder";
    default:
      return `asked for${at || " something"}`;
  }
}

/** What a folder would show, before it's shared. */
export function lookSays(l: CodeLook): string {
  const n = (k: number, what: string) => `${k.toLocaleString()} ${what}${k === 1 ? "" : "s"}`;
  const out = [l.secrets ? `${n(l.secrets, "file")} of a kind that usually holds secrets` : "", l.left_out ? `${n(l.left_out, "file")} that you left out` : ""].filter(Boolean);
  return `They can read ${n(l.count, "file")}.${out.length ? ` Not ${out.join(", or ")}.` : ""}${l.git ? " Files that Git ignores aren't shown." : ""}`;
}

/** The paths left out, as typed: one on each line. */
export const pathsOf = (typed: string): string[] => typed.split("\n").map((l) => l.trim()).filter(Boolean);
