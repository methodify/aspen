// Which projects can join an organization, for the places that offer it.
import { useEffect, useState } from "react";
import { api } from "./api";

const NONE: ReadonlySet<string> = new Set();

/** Ids of your own mesh's projects and libraries that haven't joined one:
 *  empty when this machine is in no organization, or isn't yours. */
export function useJoinable(): ReadonlySet<string> {
  const [ids, setIds] = useState(NONE);
  useEffect(() => {
    let on = true;
    const load = () =>
      api.joins().then(
        (a) => on && setIds(a.from && a.orgs.length ? new Set(a.projects.filter((p) => !p.joined).map((p) => p.id)) : NONE),
        () => {}, // An earlier node, or someone else's: nothing to offer.
      );
    void load();
    return () => {
      on = false;
    };
  }, []);
  return ids;
}
