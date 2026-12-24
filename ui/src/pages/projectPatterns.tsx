// The patterns a project uses, in Brief (docs/LIBRARIES.md): which version,
// whether a newer one is out, and why agents don't get one.
import { useCallback, useEffect, useState } from "react";
import { api, type Board, type ProjectUse, type ProjectUses } from "../api";
import { Modal } from "../channels";
import { bodyOf, reviewWord, titleOf, useLibraries, useOnLibraries, type PickedStandard } from "../libraries";
import { errText } from "../libraryDialogs";
import { PatternPick } from "../libraryPick";
import { Body } from "./libraryPattern";
import { StandardAnswer } from "./standardAnswer";

export function PatternsCard({ board, readOnly, reloadKey }: { board: Board; readOnly: boolean; reloadKey: number }) {
  const [data, setData] = useState<ProjectUses | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const { libraries } = useLibraries();
  const load = useCallback(() => {
    api
      .projectUses(board.id)
      .then((d) => {
        setData(d);
        setErr(null);
      })
      .catch((e) => setErr(errText(e)));
  }, [board.id]);
  useEffect(load, [load, reloadKey, board.updated_at]);
  useOnLibraries(load);

  const uses = data?.uses ?? [];
  const mesh = board.mesh ?? undefined;
  const canAdd = !readOnly && !!data?.admin && libraries.some((l) => l.standards > 0 && (!mesh || !l.mesh || l.mesh === mesh));
  // A mesh without a library has nothing to say here.
  if (!uses.length && !canAdd && !err) return null;
  return (
    <section className="brief-card">
      <div className="brief-card-head">
        <span className="brief-card-title">Patterns</span>
        {uses.length > 0 && <span className="mono-meta">{uses.length}</span>}
        <span className="spacer" />
        {canAdd && (
          <button type="button" className="btn ghost sm" onClick={() => setAdding(true)}>
            add a pattern
          </button>
        )}
      </div>
      {err && <div className="error-bar">{err}</div>}
      {data && uses.length === 0 && <div className="brief-card-body brief-empty">None yet. The agents of this project build on the patterns you add from a library.</div>}
      {uses.map((u) => (
        <UseRow key={`${u.library} ${u.name}`} project={board.id} u={u} admin={!readOnly && !!data?.admin} readOnly={readOnly} onChanged={load} />
      ))}
      {adding && <AddPatterns project={board.id} mesh={mesh} uses={uses} onClose={() => setAdding(false)} />}
    </section>
  );
}

function UseRow({ project, u, admin, readOnly, onChanged }: { project: string; u: ProjectUse; admin: boolean; readOnly: boolean; onChanged: () => void }) {
  const [text, setText] = useState<string | null>(null);
  const [answering, setAnswering] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const run = (p: Promise<unknown>) => {
    setBusy(true);
    setErr(null);
    void p.catch((e) => setErr(errText(e))).finally(() => setBusy(false));
  };
  const said = reviewWord(u);
  // Another version, another text.
  useEffect(() => setText(null), [u.version]);
  return (
    <div className="brief-decision use-row">
      <div className="brief-decision-main">
        <div className="brief-decision-text">{titleOf(u.title, u.name)}</div>
        <div className="np-hint">{u.description}</div>
        <div className="mono-meta">
          version {u.version} · {u.library_name}
          {u.newer ? ` · version ${u.newer.version} is out${said ? `, ${said}` : ""}` : ""}
        </div>
        {u.blocked && <p className="np-hint use-blocked">Agents don't get it. {u.blocked}</p>}
        <div className="work-actions">
          <button
            type="button"
            className="btn ghost sm"
            disabled={busy}
            aria-expanded={text !== null}
            onClick={() => (text !== null ? setText(null) : run(api.libraryText(project, { library: u.library, name: u.name }).then((t) => setText(t.text ?? (t.arriving ? "Its files are still arriving on this node." : "")))))}
          >
            {text !== null ? "hide it" : "read it"}
          </button>
          {u.newer && !readOnly && (
            <button type="button" className={`btn sm${u.to_review ? "" : " ghost"}`} aria-expanded={answering} onClick={() => setAnswering(!answering)}>
              decide about version {u.newer.version}
            </button>
          )}
          {admin && (
            <button type="button" className="btn ghost sm" disabled={busy} onClick={() => run(api.standardDrop(project, { library: u.library, name: u.name }))} title="The project's agents hear that it no longer uses the pattern. Files they copied stay.">
              remove
            </button>
          )}
        </div>
        {err && <div className="error-text">{err}</div>}
        {answering && u.newer && (
          <StandardAnswer
            key={u.newer.version}
            project={project}
            about={{ library: u.library, name: u.name, version: u.newer.version }}
            onDone={() => {
              setAnswering(false);
              onChanged();
            }}
          />
        )}
        {text !== null && (
          <div className="use-text">
            <Body text={bodyOf(text)} />
          </div>
        )}
      </div>
    </div>
  );
}

function AddPatterns({ project, mesh, uses, onClose }: { project: string; mesh?: string; uses: ProjectUse[]; onClose: () => void }) {
  const [picked, setPicked] = useState<PickedStandard[]>([]);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const add = async () => {
    setBusy(true);
    setErr(null);
    let left = picked;
    try {
      for (const p of picked) {
        await api.standardUse(project, p);
        // What went in isn't sent again when a later one fails.
        left = left.filter((x) => x !== p);
        setPicked(left);
      }
      onClose();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  };
  return (
    <Modal title="Add patterns" onClose={onClose}>
      <div className="np-dialog np-form">
        <PatternPick mesh={mesh} value={picked} used={uses} onChange={setPicked} />
        {err && <div className="error-text">{err}</div>}
        <div className="np-actions">
          <button type="button" className="btn ghost" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn primary" disabled={busy || !picked.length} onClick={() => void add()}>
            Add {picked.length > 1 ? `${picked.length} patterns` : "it"}
          </button>
        </div>
      </div>
    </Modal>
  );
}
