// A project's code in Brief (docs/CODE.md): the parts it has, and the
// machines whose person lets the project read one. A part is a line for
// people and agents; nothing is read until someone allows a folder.
import { useCallback, useEffect, useState } from "react";
import { api, type Board, type CodeLook, type CodePart, type CodePlace, type CodeRead, type ProjectCode } from "../api";
import { Modal } from "../channels";
import { lookSays, pathsOf, placeSays, readSays } from "../codeParts";
import { relTime } from "../components";
import { errText } from "../libraryDialogs";
import { PathPicker } from "../pathPicker";

type Draft = { id?: string; name: string; what: string; kept: string; origin?: string };

export function CodeCard({ board, readOnly, reloadKey }: { board: Board; readOnly: boolean; reloadKey: number }) {
  const [data, setData] = useState<ProjectCode | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [edit, setEdit] = useState<Draft | null>(null);
  const [offer, setOffer] = useState<{ part: CodePart; at?: CodePlace } | null>(null);
  const [open, setOpen] = useState(false);
  const load = useCallback(() => {
    api
      .projectCode(board.id)
      .then((d) => {
        setData(d);
        setErr(null);
      })
      .catch((e) => setErr(errText(e)));
  }, [board.id]);
  useEffect(load, [load, reloadKey, board.updated_at]);

  // A node before this feature has no such route.
  if (!data || (!data.parts.length && (readOnly || !data.admin))) return null;
  const admin = data.admin && !readOnly;
  return (
    <section className="brief-card">
      <div className="brief-card-head">
        <span className="brief-card-title">Code</span>
        {data.parts.length > 0 && <span className="mono-meta">{data.parts.length}</span>}
        <span className="spacer" />
        {admin && (
          <button type="button" className="btn ghost sm" onClick={() => setEdit({ name: "", what: "", kept: "" })}>
            add a part
          </button>
        )}
      </div>
      {err && <div className="error-bar">{err}</div>}
      {!data.parts.length && (
        <div className="brief-card-body brief-empty">
          No parts yet. List what this project's code consists of, such as a web site in Git and a module in TFS. Agents then know what there is, and can read a part that someone lets the project read, without a copy of their own.
        </div>
      )}
      {data.parts.map((p) => (
        <PartRow key={p.id} project={board.id} p={p} data={data} readOnly={readOnly} onChanged={load} onEdit={() => setEdit({ id: p.id, name: p.name, what: p.what, kept: p.kept })} onOffer={(at) => setOffer({ part: p, at })} />
      ))}
      {admin && data.found.length > 0 && (
        <div className="brief-card-body">
          <button type="button" className="btn ghost sm" aria-expanded={open} onClick={() => setOpen(!open)}>
            {open ? "hide" : "show"} {data.found.length} folder{data.found.length === 1 ? "" : "s"} of the team that {data.found.length === 1 ? "isn't" : "aren't"} listed
          </button>
          {open &&
            data.found.map((f) => (
              <div key={f.origin} className="code-found">
                <div className="code-found-what">
                  <span className="brief-member-name">{f.name}</span>
                  <span className="mono-meta">{[f.kept, f.agents.map((a) => `@${a}`).join(", ")].filter(Boolean).join(" · ")}</span>
                </div>
                <button type="button" className="btn ghost sm" onClick={() => setEdit({ name: f.name, what: "", kept: f.kept, origin: f.origin })}>add</button>
              </div>
            ))}
        </div>
      )}
      {edit && <PartDialog board={board} draft={edit} onClose={() => setEdit(null)} onDone={load} />}
      {offer && <OfferDialog board={board} part={offer.part} at={offer.at} data={data} onClose={() => setOffer(null)} onDone={load} />}
    </section>
  );
}

function PartRow({ project, p, data, readOnly, onChanged, onEdit, onOffer }: { project: string; p: CodePart; data: ProjectCode; readOnly: boolean; onChanged: () => void; onEdit: () => void; onOffer: (at?: CodePlace) => void }) {
  const [reads, setReads] = useState<string | null>(null);
  const [sure, setSure] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const run = (a: Promise<unknown>) => {
    setBusy(true);
    setErr(null);
    void a
      .then(onChanged)
      .catch((e) => setErr(errText(e)))
      .finally(() => setBusy(false));
  };
  const free = data.nodes.filter((n) => !p.places.some((x) => x.node === n));
  return (
    <div className="brief-decision use-row">
      <div className="brief-decision-main">
        <div className="mono-meta">
          <span className="brief-member-name">{p.name}</span>
          {p.kept ? ` · ${p.kept}` : ""}
        </div>
        {p.what && <div className="brief-decision-text">{p.what}</div>}
        {!p.places.length && <p className="np-hint">Agents know it exists. Nobody lets the project read it yet.</p>}
        {p.places.map((x) => (
          <div key={x.id} className="code-place">
            <span className="mono-meta">{placeSays(x)}</span>
            {x.mine && x.path && <span className="mono-meta code-path">{x.path}{x.leave_out?.length ? ` · ${x.leave_out.length} left out` : ""}</span>}
            {!readOnly && (x.mine || data.admin) && (
              <div className="work-actions">
                {x.mine && x.up && <button type="button" className="btn ghost sm" onClick={() => setReads(x.node)}>see who read it</button>}
                {x.mine && x.up && data.may_offer && <button type="button" className="btn ghost sm" onClick={() => onOffer(x)}>change</button>}
                {x.mine && x.up && <button type="button" className="btn ghost sm" disabled={busy} title="The next read is refused." onClick={() => run(api.codeStop(project, { node: x.node, part: p.id }))}>stop sharing</button>}
                {!x.mine && <button type="button" className="btn ghost sm" disabled={busy} title="Nobody can read it there through this project." onClick={() => run(api.codeRemove(project, x.id))}>take off the list</button>}
              </div>
            )}
          </div>
        ))}
        {data.off && p.places.length > 0 && <p className="np-hint use-blocked">Your organization doesn't let members' machines show code to other people's agents.</p>}
        {!data.may_read && p.places.some((x) => !x.mine) && <p className="np-hint use-blocked">Your role doesn't let your agents read it.</p>}
        {!readOnly && (
          <div className="work-actions">
            {data.may_offer && !data.off && free.length > 0 && <button type="button" className="btn ghost sm" onClick={() => onOffer()}>share a folder of yours</button>}
            {data.admin && <button type="button" className="btn ghost sm" onClick={onEdit}>edit the part</button>}
            {data.admin && !sure && <button type="button" className="btn ghost sm" onClick={() => (p.places.length ? setSure(true) : run(api.codeRemove(project, p.id)))}>remove the part</button>}
            {sure && (
              <>
                <span className="np-hint">Remove {p.name}? Nobody can read it through this project then. The files stay.</span>
                <button type="button" className="btn danger quiet sm" disabled={busy} onClick={() => run(api.codeRemove(project, p.id))}>remove</button>
                <button type="button" className="btn ghost sm" onClick={() => setSure(false)}>cancel</button>
              </>
            )}
          </div>
        )}
        {err && <div className="error-text">{err}</div>}
        {reads && <Reads project={project} node={reads} part={p.name} onClose={() => setReads(null)} />}
      </div>
    </div>
  );
}

function PartDialog({ board, draft, onClose, onDone }: { board: Board; draft: Draft; onClose: () => void; onDone: () => void }) {
  const [d, setD] = useState(draft);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const go = () => {
    setBusy(true);
    setErr(null);
    api
      .codePart(board.id, d)
      .then(() => {
        onDone();
        onClose();
      })
      .catch((e) => {
        setErr(errText(e));
        setBusy(false);
      });
  };
  return (
    <Modal title={d.id ? `Edit ${draft.name}` : `Add a part of ${board.name}'s code`} onClose={onClose}>
      <div className="work-form">
        <label className="work-field">
          <span className="label">Name</span>
          <input autoFocus maxLength={60} value={d.name} onChange={(e) => setD({ ...d, name: e.target.value })} placeholder="erp" />
          <span className="np-hint">Agents read it by this name.</span>
        </label>
        <label className="work-field">
          <span className="label">What it is (optional)</span>
          <textarea rows={2} maxLength={300} value={d.what} onChange={(e) => setD({ ...d, what: e.target.value })} placeholder="The billing module of the ERP system. The web site calls it through its import files." />
        </label>
        <label className="work-field">
          <span className="label">Where it's kept (optional)</span>
          <input maxLength={300} value={d.kept} onChange={(e) => setD({ ...d, kept: e.target.value })} placeholder="TFS, $/ERP/Main/Billing" />
          <span className="np-hint">For people and agents to know. Aspen doesn't connect to it.</span>
        </label>
        {err && <div className="error-text">{err}</div>}
        <div className="work-actions">
          <span className="spacer" />
          <button type="button" className="btn ghost sm" onClick={onClose} disabled={busy}>cancel</button>
          <button type="button" className="btn sm" disabled={busy || !d.name.trim()} onClick={go}>{d.id ? "save" : "add"}</button>
        </div>
      </div>
    </Modal>
  );
}

/** One act by a machine's person. They see what would be read first. */
function OfferDialog({ board, part, at, data, onClose, onDone }: { board: Board; part: CodePart; at?: CodePlace; data: ProjectCode; onClose: () => void; onDone: () => void }) {
  const nodes = at ? [at.node] : data.nodes.filter((n) => !part.places.some((x) => x.node === n));
  const guess = (n: string) => data.folders.find((f) => f.node === n && f.path && part.kept.endsWith(f.key))?.path ?? "";
  const [node, setNode] = useState(() => at?.node ?? nodes.find((n) => guess(n)) ?? nodes[0]);
  const [path, setPath] = useState(() => at?.path ?? guess(node));
  const [out, setOut] = useState(() => (at?.leave_out ?? []).join("\n"));
  const [look, setLook] = useState<{ key: string; v: CodeLook } | null>(null);
  const [find, setFind] = useState("");
  const [browse, setBrowse] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const body = { node, path: path.trim(), leave_out: pathsOf(out) };
  const key = JSON.stringify(body);
  // What they saw is what they allow: a change asks to look again.
  const seen = look?.key === key ? look.v : null;
  const act = (a: Promise<void>) => {
    setBusy(true);
    setErr(null);
    void a.catch((e) => setErr(errText(e))).finally(() => setBusy(false));
  };
  const see = () => act(api.codeLook(board.id, body).then((v) => setLook({ key, v })));
  const go = () =>
    act(
      api.codeAllow(board.id, { ...body, part: part.id }).then(() => {
        onDone();
        onClose();
      }),
    );
  const leave = (f: string) => setOut((o) => [...pathsOf(o), f].join("\n"));
  const shown = seen ? seen.files.filter((f) => f.toLowerCase().includes(find.trim().toLowerCase())) : [];
  return (
    <Modal title={`Let ${board.name} read ${part.name}`} onClose={onClose}>
      <div className="work-form">
        <p className="np-hint">
          The agents of everyone on {board.name} whose role allows it can then search and read this folder, while {node} is on. They can't change anything, and no copy is made for them. Each read is recorded for you.
        </p>
        <p className="np-hint use-warn">
          Aspen doesn't check who may see this code where it's kept{part.kept ? ` (${part.kept})` : ""}, so that's for you to decide. Someone who can read a file can also keep it.
        </p>
        {nodes.length > 1 && (
          <label className="work-field">
            <span className="label">Machine</span>
            <select value={node} onChange={(e) => { setNode(e.target.value); setPath(guess(e.target.value)); }}>
              {nodes.map((n) => <option key={n} value={n}>{n}</option>)}
            </select>
          </label>
        )}
        <label className="work-field">
          <span className="label">Folder on {node}</span>
          <span className="code-pick">
            <input className="mono" value={path} onChange={(e) => setPath(e.target.value)} placeholder="the folder that holds this part, and nothing else" />
            <button type="button" className="btn ghost sm" onClick={() => setBrowse(true)}>browse</button>
          </span>
        </label>
        <label className="work-field">
          <span className="label">Leave out (optional)</span>
          <textarea className="mono" rows={3} value={out} onChange={(e) => setOut(e.target.value)} placeholder={"web.config\nold/\n*.sql"} />
          <span className="np-hint">Files, folders, or patterns, one on each line.</span>
        </label>
        {seen && (
          <>
            <p className="np-hint use-warn">{lookSays(seen)}</p>
            {seen.check.length > 0 && (
              <div className="code-check" role="group" aria-label="Files to look at">
                <p className="np-hint use-blocked">
                  {seen.check.length === 1 ? "This file has" : `These ${seen.check.length} files have`} a line that looks like a password or a key. There can be others that Aspen doesn't recognize.
                </p>
                {seen.check.slice(0, 20).map((f) => (
                  <div key={f} className="code-found">
                    <span className="mono-meta code-path">{f}</span>
                    <button type="button" className="btn ghost sm" onClick={() => leave(f)}>leave out</button>
                  </div>
                ))}
                {seen.check.length > 1 && <button type="button" className="btn ghost sm" onClick={() => setOut((o) => [...pathsOf(o), ...seen.check].join("\n"))}>leave out all {seen.check.length}</button>}
              </div>
            )}
            <details className="code-files">
              <summary>see the files</summary>
              <input value={find} onChange={(e) => setFind(e.target.value)} placeholder="filter" aria-label="filter the files" />
              <pre>{shown.slice(0, 500).join("\n")}</pre>
              {(shown.length > 500 || seen.count > seen.files.length) && <p className="np-hint">There are more. To find one, filter by its name{seen.count > seen.files.length ? `; the first ${seen.files.length.toLocaleString()} files are searched` : ""}.</p>}
            </details>
          </>
        )}
        {err && <div className="error-text">{err}</div>}
        <div className="work-actions">
          <span className="spacer" />
          <button type="button" className="btn ghost sm" onClick={onClose} disabled={busy}>cancel</button>
          {seen ? (
            <button type="button" className="btn sm" disabled={busy || !seen.count} onClick={go}>let the project read it</button>
          ) : (
            <button type="button" className="btn sm" disabled={busy || !path.trim()} onClick={see}>{busy ? "looking…" : "see what they could read"}</button>
          )}
        </div>
        {browse && <PathPicker node={node} mode="dir" start={path} title={`The folder of ${part.name}`} onPick={(p) => { setPath(p); setBrowse(false); }} onClose={() => setBrowse(false)} />}
      </div>
    </Modal>
  );
}

/** What other people's agents read on one machine of yours. */
function Reads({ project, node, part, onClose }: { project: string; node: string; part: string; onClose: () => void }) {
  const [log, setLog] = useState<CodeRead[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    api
      .codeReads(project, node)
      .then((r) => setLog(r.reads.filter((x) => x.part === part)))
      .catch((e) => setErr(errText(e)));
  }, [project, node, part]);
  return (
    <Modal title={`Who read ${part} on ${node}`} onClose={onClose}>
      <div className="work-form asked-log">
        <p className="np-hint">Only you can see this. It says what was read, not the text.</p>
        {err && <div className="error-text">{err}</div>}
        {log?.length === 0 && <p className="np-hint">No other person's agent has read it.</p>}
        {log?.map((r, i) => (
          <div key={`${r.ts} ${i}`} className="asked-one">
            <div className="mono-meta">{r.person_name}, {r.role} · through @{r.by}{r.copy ? `, asking a side copy of ${r.copy_person ? `${r.copy_person}'s` : "your"} @${r.copy}` : ""} · {relTime(r.ts)}</div>
            <div className="asked-text">{readSays(r)}</div>
            {r.refused && <p className="np-hint use-blocked">Refused: {r.refused}</p>}
          </div>
        ))}
      </div>
    </Modal>
  );
}
