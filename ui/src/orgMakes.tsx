// An organization makes its projects and its libraries at its controller,
// which gives the roles on them: a node refuses one made anywhere else.
import { useEffect, useState } from "react";
import { api, type MeshMembership } from "./api";
import { usePoll } from "./hooks";
import { orgProjects } from "./orgApi";
import { controller } from "./orgConsole";

/** An organization, and the page where its projects are made. */
export interface OrgPlace {
  mesh: string;
  name: string;
  url: string;
  /** Its controller answers the console's own views (orgApi.ts). */
  views?: boolean;
}

/** Where someone can make a project: the meshes where a node makes it, and
 *  the organizations that make their own. */
export function placesToMake(meshes: Pick<MeshMembership, "mesh" | "controller">[]): { here: string[]; orgs: OrgPlace[] } {
  return {
    here: meshes.filter((m) => !m.controller).map((m) => m.mesh),
    orgs: meshes.flatMap((m) => (m.controller ? [{ mesh: m.mesh, name: m.controller.name || m.mesh, url: m.controller.url }] : [])),
  };
}

/** The organization whose controller serves this console, if one does. */
export function servedBy(): OrgPlace[] {
  return controller ? [{ mesh: controller.org, name: controller.name || controller.org, url: controller.api, views: (controller.console_api ?? 0) >= 1 }] : [];
}

/** The page, with Library chosen in its form for a library. */
export const orgPage = (o: OrgPlace, what: "project" | "library") => `${o.url.replace(/\/+$/, "")}/projects${what === "library" ? "?new=library" : ""}`;

/** Whether this console can make one in the organization that serves it:
 *  null until its controller has said. An earlier controller has only its
 *  own page for that. */
export function useMakesHere(): boolean | null {
  const [asks] = useState(() => servedBy().some((o) => o.views));
  const [here, setHere] = useState<boolean | null>(asks ? null : false);
  useEffect(() => {
    if (!asks) return;
    let live = true;
    orgProjects.list().then(
      (a) => live && setHere(a.may.includes("create")),
      () => live && setHere(false),
    );
    return () => {
      live = false;
    };
  }, [asks]);
  return here;
}

/** Whether a machine answers this console now. */
export function useConnected(): boolean {
  const { data, error } = usePoll(api.mesh, 4_000);
  return !!data && !error;
}

/** In place of the form, when only an organization can make it. */
export function OrgMakes({ orgs, what }: { orgs: OrgPlace[]; what: "project" | "library" }) {
  return (
    <>
      <p className="np-hint">
        {orgs.length === 1 ? `${orgs[0]!.name} makes its ${what === "library" ? "libraries" : "projects"} on its own page.` : `Each organization makes its ${what === "library" ? "libraries" : "projects"} on its own page.`} A new one shows here a moment later.
      </p>
      <div className="np-actions">
        {orgs.map((o) => (
          <a key={o.mesh} className="btn primary" href={orgPage(o, what)} target="_blank" rel="noreferrer">
            {orgs.length === 1 ? "Open the projects page" : `Open ${o.name}'s projects page`}
          </a>
        ))}
      </div>
    </>
  );
}

/** Under the form, when an organization is another place for it. */
export function OrgHint({ orgs, what }: { orgs: OrgPlace[]; what: "project" | "library" }) {
  if (!orgs.length) return null;
  return (
    <span className="np-hint">
      To make a {what} in{" "}
      {orgs.map((o, i) => (
        <span key={o.mesh}>
          {i > 0 && " or "}
          <a href={orgPage(o, what)} target="_blank" rel="noreferrer">
            {o.name}
          </a>
        </span>
      ))}
      , open its projects page.
    </span>
  );
}
