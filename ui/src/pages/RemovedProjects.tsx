// Removed projects (PROPOSALS-2026-12-J §4.5): the projects this node was
// taken off. A hidden copy is kept here, read-only, until its owner deletes
// it; a deleted one is only listed.
import { useCallback, useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { api, type RemovedProject } from "../api";
import { PageHeader } from "../pageHead";
import { useNodeName } from "../nodeName";

export default function RemovedProjects() {
  const node = useNodeName(null) || "its node";
  const [list, setList] = useState<RemovedProject[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const load = useCallback(() => {
    api
      .removedProjects()
      .then((r) => setList(r.projects))
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)));
  }, []);
  useEffect(load, [load]);
  const remove = async (p: RemovedProject) => {
    try {
      await api.deleteRemovedProject(p.id);
      load();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  };
  const hidden = (list ?? []).filter((p) => p.mode === "hide").length;
  return (
    <div className="page">
      <PageHeader
        title="Removed projects"
        meta={
          list
            ? `${list.length} on ${node}${hidden ? ` · ${hidden} kept` : ""}`
            : undefined
        }
        actions={<Link to="/projects">Projects</Link>}
      />
      <p className="mono-meta">
        When you're taken off a project, it stops syncing to {node} and its
        agents here leave it. The project's role list says whether {node} keeps
        its copy here, read-only, or deletes it. Deleting is a courtesy, not a
        protection: what was on this machine, checkouts included, may still be
        on it.
      </p>
      {err && <div className="error">{err}</div>}
      {list && list.length === 0 && (
        <p>{node} hasn't been removed from a project.</p>
      )}
      <ul className="removed-projects">
        {(list ?? []).map((p) => (
          <li key={p.id}>
            <div className="row">
              <strong>{p.name || p.id}</strong>
              <span className="mono-meta">
                {" "}
                {p.mesh} · removed {new Date(p.at * 1000).toLocaleString()} ·{" "}
                {p.mode === "hide" ? "copy kept" : "copy deleted"}
              </span>
              <span className="spacer" />
              {p.mode === "hide" && (
                <>
                  <button
                    type="button"
                    className="link"
                    onClick={() => setOpen(open === p.id ? null : p.id)}
                  >
                    {open === p.id ? "hide copy" : "show copy"}
                  </button>{" "}
                  <button
                    type="button"
                    className="btn sm"
                    onClick={() => void remove(p)}
                  >
                    Delete copy
                  </button>
                </>
              )}
            </div>
            {open === p.id && p.mode === "hide" && (
              <div className="removed-copy">
                {p.record?.charter && (
                  <pre className="src-body">{String(p.record.charter)}</pre>
                )}
                <div className="label">Work ({p.work?.length ?? 0})</div>
                <ul>
                  {(p.work ?? []).map((w) => (
                    <li key={w.id} className="mono-meta">
                      {w.id} [{w.status}] {w.title}
                    </li>
                  ))}
                </ul>
                <div className="label">Files ({p.files?.length ?? 0})</div>
                <ul>
                  {(p.files ?? []).map((f) => (
                    <li key={f} className="mono">
                      {f}
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}
