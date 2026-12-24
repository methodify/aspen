// The patterns an organization requires (docs/LIBRARIES.md), in words.

import type { RequiredPattern } from "./api";

/** "6 of 9 on home use it", and what the rest did. */
export function standing(r: Pick<RequiredPattern, "count" | "away">, node: string): string[] {
  const { uses, not, open } = r.count;
  const all = uses + not + open;
  const l = [all ? `${uses} of ${all} on ${node} ${uses === 1 ? "uses" : "use"} it` : `${node} holds none of the projects it's required of`];
  if (not) l.push(`${not} said why not`);
  if (open) l.push(`${open} ${open === 1 ? "hasn't" : "haven't"} answered`);
  if (r.away) l.push(`${node} doesn't hold ${r.away} more`);
  return l;
}

/** The projects by how they stand: the ones without an answer first. */
export function byStand(r: Pick<RequiredPattern, "projects">): RequiredPattern["projects"] {
  const at = { open: 0, not: 1, uses: 2 };
  return [...r.projects].sort((a, b) => at[a.stand] - at[b.stand] || a.name.localeCompare(b.name));
}

/** How one project stands. */
export function standWord(p: RequiredPattern["projects"][number]): string {
  if (p.stand === "not") return "said why not";
  if (p.stand === "open") return p.version ? `has version ${p.version}, which agents don't get` : "no answer yet";
  const r = p.reviewed;
  const said = r && r.version > (p.version ?? 0) ? { taken: "", later: `, will look at version ${r.version} later`, differs: `, differs from version ${r.version}` }[r.word] : "";
  return `uses version ${p.version}${said}`;
}
