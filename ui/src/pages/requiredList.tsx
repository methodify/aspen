// How an organization's projects stand with the patterns it requires
// (docs/LIBRARIES.md), for whoever publishes in the library, and for the
// organization's administrators.
import { useCallback } from "react";
import { Link } from "react-router-dom";
import { api, type RequiredPattern } from "../api";
import { usePoll } from "../hooks";
import { NeedsHome } from "../needsHome";
import { titleOf, useOnLibraries } from "../libraries";
import { byStand, standing, standWord } from "../required";

/** Every required pattern, or the one that `only` names. */
export function RequiredList({ only }: { only?: { library: string; name: string } }) {
  const { data, refresh } = usePoll(
    useCallback(() => api.required(), []),
    15_000,
  );
  useOnLibraries(refresh);
  const l = (data?.required ?? []).filter((r) => !only || (r.library === only.library && r.name === only.name));
  if (!data || !l.length) return null;
  return (
    <section className="lib-required">
      <h3>{only ? `Required by ${l[0].org_name}` : "Required by your organization"}</h3>
      {l.map((r) => (
        <Row key={`${r.library} ${r.name}`} r={r} node={data.node} title={!only} />
      ))}
      <NeedsHome what="An administrator sees the numbers and names for every project" />
      <p className="np-hint">Nothing stops a project that doesn't use one. This shows what each project uses and answered, not whether its code follows the pattern.</p>
    </section>
  );
}

function Row({ r, node, title }: { r: RequiredPattern; node: string; title: boolean }) {
  const hidden = r.count.uses + r.count.not + r.count.open - r.projects.length;
  return (
    <div className="lib-required-row">
      {title && (
        <div>
          <b>{titleOf(r.title ?? undefined, r.name)}</b> <span className="mono-meta">{r.library_name ?? "a library that isn't here"}</span>
        </div>
      )}
      <div>
        Required of {r.all ? "every project" : "some projects"}. {standing(r, node).join(" · ")}
      </div>
      {r.projects.length > 0 && (
        <details>
          <summary>Which projects</summary>
          <ul>
            {byStand(r).map((p) => (
              <li key={p.id}>
                <Link to={`/project/${encodeURIComponent(p.id)}?view=brief`}>{p.name}</Link> <span className="mono-meta">{standWord(p)}</span>
              </li>
            ))}
          </ul>
          {hidden > 0 && <p className="np-hint">{hidden} more that you can't read. An administrator sees their names in the console that the organization's controller serves.</p>}
        </details>
      )}
    </div>
  );
}
