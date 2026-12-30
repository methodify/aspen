// The way to an organization, from the rail, More, and the palette: the
// console's own view of it when its controller serves this console and
// answers for the view (w-19a5), else the controller's home page (w-2f66).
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
  /** The console has a view of it, at `ORG_PATH`. */
  views: boolean;
}

export const ORG_PATH = "/org";

/** Whether the console has a view of the organization that serves it. */
export const orgViews = () => servedBy().some((o) => o.views);

/** The organizations to offer: the one that serves this console first,
 *  then those the node is in. */
export function orgLinks(served: OrgPlace[], meshes: Pick<MeshMembership, "mesh" | "controller">[]): OrgLink[] {
  const all = [
    ...served.map((o) => ({ ...o, here: true, views: !!o.views })),
    ...meshes.flatMap((m) => (m.controller ? [{ mesh: m.mesh, name: m.controller.name || m.mesh, url: m.controller.url, here: false, views: false }] : [])),
  ];
  return all
    .filter((o, i) => /^https?:\/\//i.test(o.url) && all.findIndex((x) => x.mesh === o.mesh) === i)
    .map((o) => ({ ...o, url: `${o.url.replace(/\/+$/, "")}/` }));
}

export function useOrgLinks(): OrgLink[] {
  const mesh = usePoll(api.mesh, 60000).data;
  return useMemo(() => orgLinks(servedBy(), mesh?.meshes ?? []), [mesh]);
}

/** What the entry leads to. */
export const orgHint = (o: Pick<OrgLink, "views">) =>
  o.views ? "your machines, your workspace, and the organization" : "the organization's home page, at its controller";

export function openOrg(o: OrgLink, go: (path: string) => void) {
  if (o.views) go(ORG_PATH);
  else if (o.here) window.location.assign(o.url);
  else window.open(o.url, "_blank", "noopener,noreferrer");
}
