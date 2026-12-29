// The way from the console to an organization's own pages, which its
// controller serves: a person's machines and workspace, and for an
// administrator the organization's (w-2f66).
import { useMemo } from "react";
import { api, type MeshMembership } from "./api";
import { usePoll } from "./hooks";
import { servedBy, type OrgPlace } from "./orgMakes";

export interface OrgLink {
  mesh: string;
  name: string;
  url: string;
  /** Its controller serves this console: the page opens in this tab, and
   *  the browser's back button returns. Any other opens in a new one. */
  here: boolean;
}

/** The organizations to offer: the one that serves this console first,
 *  then those the node is in. */
export function orgLinks(served: OrgPlace[], meshes: Pick<MeshMembership, "mesh" | "controller">[]): OrgLink[] {
  const all = [
    ...served.map((o) => ({ ...o, here: true })),
    ...meshes.flatMap((m) => (m.controller ? [{ mesh: m.mesh, name: m.controller.name || m.mesh, url: m.controller.url, here: false }] : [])),
  ];
  return all
    .filter((o, i) => /^https?:\/\//i.test(o.url) && all.findIndex((x) => x.mesh === o.mesh) === i)
    .map((o) => ({ ...o, url: `${o.url.replace(/\/+$/, "")}/` }));
}

export function useOrgLinks(): OrgLink[] {
  const mesh = usePoll(api.mesh, 60000).data;
  return useMemo(() => orgLinks(servedBy(), mesh?.meshes ?? []), [mesh]);
}

export const ORG_HINT = "your machines, your workspace, and the organization's pages";

export function openOrg(o: OrgLink) {
  if (o.here) window.location.assign(o.url);
  else window.open(o.url, "_blank", "noopener,noreferrer");
}
