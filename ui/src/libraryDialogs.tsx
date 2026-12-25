// The Library page's dialogs: a new library, a harvest, and publishing
// (docs/LIBRARIES.md).
import { useEffect, useMemo, useState } from "react";
import { api, type Harness, type LibraryView, type MeshRepoNode } from "./api";
import { passOn } from "./catalogAsk";
import { useAppData } from "./App";
import { useBoards } from "./boardStatus";
import { Modal } from "./channels";
import { relTime } from "./components";
import { askable, harvestable, publishPlan, type Pattern } from "./libraries";
import { OrgHint, OrgMakes, placesToMake, servedBy, type OrgPlace } from "./orgMakes";
import { fmtTokens } from "./pages/sessionExtras";
import { RuntimeOptions } from "./runtimeOptions";
import { EFFORTS } from "./startDialog";

export const errText = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function NewLibrary({ onClose, onMade }: { onClose: () => void; onMade: (id: string) => void }) {
  const [name, setName] = useState("");
  const [about, setAbout] = useState("");
  const [meshes, setMeshes] = useState<string[]>([]);
  const [orgs, setOrgs] = useState<OrgPlace[]>(servedBy);
  const [mesh, setMesh] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    if (servedBy().length) return;
    api
      .mesh()
      .then((m) => {
        const { here, orgs } = placesToMake(m.meshes ?? []);
        setMeshes(here);
        setOrgs(orgs);
        setMesh((cur) => cur || here[0] || "");
      })
      .catch(() => setMeshes([]));
  }, []);
  if (!meshes.length && orgs.length) {
    return (
      <Modal title="New library" onClose={onClose}>
        <div className="np-dialog np-form">
          <OrgMakes orgs={orgs} what="library" />
        </div>
      </Modal>
    );
  }
  const make = async () => {
    setBusy(true);
    setErr(null);
    try {
      const r = await api.libraryMake({ name: name.trim(), about: about.trim() || undefined, mesh: meshes.length + orgs.length > 1 ? mesh : undefined });
      window.dispatchEvent(new Event("aspen:boards"));
      onMade(r.id);
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  };
  return (
    <Modal title="New library" onClose={onClose} guard={!!(name.trim() || about.trim())}>
      <div className="np-dialog np-form">
        <label className="np-field">
          <span className="label">Name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="for example, Data pipelines" autoFocus />
        </label>
        <label className="np-field">
          <span className="label">What belongs in it?</span>
          <textarea rows={3} value={about} onChange={(e) => setAbout(e.target.value)} placeholder="The librarian uses this to decide what to suggest." />
        </label>
        {meshes.length > 1 && (
          <label className="np-field">
            <span className="label">The mesh it belongs to</span>
            <select value={mesh} onChange={(e) => setMesh(e.target.value)}>
              {meshes.map((m) => (
                <option key={m} value={m}>
                  {m}
                </option>
              ))}
            </select>
            <span className="np-hint">It learns from this mesh's projects, and only they can use it. You can't change it later.</span>
          </label>
        )}
        <OrgHint orgs={orgs} what="library" />
        <p className="np-hint">It gets its own librarian. You can harvest one project into several libraries.</p>
        {err && <div className="error-text">{err}</div>}
        <div className="np-actions">
          <button type="button" className="btn ghost" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn primary" disabled={busy || !name.trim()} onClick={() => void make()}>
            Create library
          </button>
        </div>
      </div>
    </Modal>
  );
}

/** Have the source projects' agents read the librarian's drafts. What it
 *  costs is said first; whom it asks, and what, is the librarian's to decide. */
export function AskDialog({ lib, view, onClose, onAsked }: { lib: string; view: LibraryView; onClose: () => void; onAsked: () => void }) {
  const { agents, refreshAgents } = useAppData();
  const boards = useBoards();
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const rows = view.sources.map((s) => ({ s, who: askable(boards.find((b) => b.id === s.project), agents) }));
  const go = async () => {
    setBusy(true);
    setErr(null);
    try {
      await api.libraryAsk(lib);
      await refreshAgents();
      onAsked();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  };
  return (
    <Modal title="Ask the projects" onClose={onClose}>
      <div className="np-dialog np-form">
        <p className="np-hint">The librarian lets side copies of these agents read its drafts. It decides whom it asks, and what. The agents themselves aren't interrupted.</p>
        <div className="lib-pick">
          {rows.map(({ s, who }) => (
            <div key={s.project} className="lib-pick-row">
              <span className="lib-pick-name">{s.name}</span>
              {who.map((a) => (
                <span key={a.name} className="mono-meta">
                  @{a.name} · {a.summary?.context_tokens ? `holds ${fmtTokens(a.summary.context_tokens)} tokens` : a.live ? "size not known yet" : "stopped, size not known"}
                </span>
              ))}
              {!who.length && <span className="np-hint">No Claude agent to ask.</span>}
            </div>
          ))}
        </div>
        <p className="np-hint">Each question uses your plan. A side copy reads everything its agent holds, once for the question and again after each round of look-ups. This also turns on consult for the librarian, until you turn it off in its setup menu.</p>
        {err && <div className="error-text">{err}</div>}
        <div className="np-actions">
          <button type="button" className="btn ghost" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn primary" disabled={busy || !rows.some((r) => r.who.length)} onClick={() => void go()}>
            {busy ? "Telling the librarian…" : "Ask the projects"}
          </button>
        </div>
      </div>
    </Modal>
  );
}

export function HarvestDialog({ lib, mesh, view, onClose, onStarted }: { lib: string; mesh?: string | null; view: LibraryView; onClose: () => void; onStarted: () => void }) {
  const { agents, node, refreshAgents } = useAppData();
  const boards = useBoards();
  const projects = useMemo(() => harvestable(boards, agents, mesh, node?.node), [boards, agents, mesh, node?.node]);
  const sources = useMemo(() => new Map(view.sources.map((s) => [s.project, s] as const)), [view.sources]);
  const [picked, setPicked] = useState<Record<string, string>>({});
  const [find, setFind] = useState("");
  const [look, setLook] = useState("");
  const [consult, setConsult] = useState(false);
  const [nodes, setNodes] = useState<MeshRepoNode[]>([]);
  const [where, setWhere] = useState("");
  const [harness, setHarness] = useState<Harness>("claude");
  const [model, setModel] = useState("");
  const [effort, setEffort] = useState("");
  const [skip, setSkip] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const first = !view.librarian;
  useEffect(() => {
    if (!first) return;
    api
      .meshRepos()
      .then((r) => {
        const on = r.nodes.filter((n) => n.self || n.reachable);
        setNodes(on);
        setWhere((cur) => cur || on.find((n) => n.self)?.node || "");
      })
      .catch(() => setNodes([]));
  }, [first]);
  const ids = Object.keys(picked);
  const shown = projects.filter((p) => p.id in picked || p.name.toLowerCase().includes(find.trim().toLowerCase()));
  const here = !where || !!nodes.find((n) => n.node === where)?.self;
  const go = async () => {
    setBusy(true);
    setErr(null);
    try {
      await api.libraryHarvest(lib, {
        projects: ids.map((project) => ({ project, note: picked[project].trim() || undefined })),
        look_for: look.trim() || undefined,
        consult,
        start: first ? { node: here ? undefined : where, harness, model: model.trim() || undefined, effort: effort || undefined, skip_permissions: skip || undefined } : undefined,
      });
      await refreshAgents();
      onStarted();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  };
  return (
    <Modal title="Harvest projects" onClose={onClose} guard={!!(look.trim() || Object.values(picked).some((n) => n.trim()))}>
      <div className="np-dialog np-form">
        <p className="np-hint">Pick the projects to learn from. The librarian reads their repositories on every machine of yours, and changes nothing there.</p>
        {projects.length > 8 && <input value={find} onChange={(e) => setFind(e.target.value)} placeholder="find a project" aria-label="find a project" />}
        <div className="lib-pick">
          {shown.map((p) => {
            const s = sources.get(p.id);
            const on = p.id in picked;
            return (
              <div key={p.id} className="lib-pick-row">
                <label>
                  <input
                    type="checkbox"
                    checked={on}
                    onChange={() =>
                      setPicked((cur) => {
                        const next = { ...cur };
                        if (on) delete next[p.id];
                        else next[p.id] = s?.note ?? "";
                        return next;
                      })
                    }
                  />
                  <span className="lib-pick-name">{p.name}</span>
                  <span className="mono-meta">{[p.nodes.join(", ") || "no agents", s?.read_at ? `read ${relTime(s.read_at)} ago` : "never read"].join(" · ")}</span>
                </label>
                {on && (
                  <input value={picked[p.id]} onChange={(e) => setPicked((cur) => ({ ...cur, [p.id]: e.target.value }))} placeholder="What is it the best example of? (optional)" aria-label={`note about ${p.name}`} />
                )}
              </div>
            );
          })}
          {shown.length === 0 && <p className="np-hint">{projects.length ? "No project has that in its name." : "There's no project to learn from yet. Make one, and add an agent in each repository to read."}</p>}
        </div>
        <label className="np-field">
          <span className="label">What to look for (optional)</span>
          <textarea rows={2} value={look} onChange={(e) => setLook(e.target.value)} placeholder="for example, how it signs people in, and its file uploads" />
        </label>
        <label className="lib-check">
          <input type="checkbox" checked={consult} onChange={(e) => setConsult(e.target.checked)} />
          <span>
            Let it ask side copies of the projects' agents
            <span className="np-hint">They know why things are the way they are, and can read its drafts before you do. Each question uses your plan as a turn of that agent does. The agent itself isn't interrupted.</span>
          </span>
        </label>
        {first && (
          <div className="np-field">
            <span className="label">Its librarian starts now, and stays with the library</span>
            <div className="np-row">
              <label className="np-field">
                <span className="mono-meta">machine</span>
                <select value={where} onChange={(e) => setWhere(e.target.value)}>
                  {nodes.map((n) => (
                    <option key={n.node} value={n.node}>
                      {n.node}
                    </option>
                  ))}
                </select>
              </label>
              <label className="np-field">
                <span className="mono-meta">runtime</span>
                <select value={harness} onChange={(e) => setHarness(e.target.value as Harness)}>
                  <RuntimeOptions here={here} />
                </select>
              </label>
              <label className="np-field">
                <span className="mono-meta">model</span>
                <input value={model} onChange={(e) => setModel(e.target.value)} placeholder="its default" />
              </label>
              <label className="np-field">
                <span className="mono-meta">effort</span>
                <select value={effort} onChange={(e) => setEffort(e.target.value)}>
                  <option value="">default</option>
                  {EFFORTS.map((x) => (
                    <option key={x} value={x}>
                      {x}
                    </option>
                  ))}
                </select>
              </label>
            </div>
            <label className="lib-check">
              <input type="checkbox" checked={skip} onChange={(e) => setSkip(e.target.checked)} />
              <span>
                Bypass permissions
                <span className="np-hint">It runs commands without asking you. Otherwise it asks before each one. You can change this later, under mode in its setup menu.</span>
              </span>
            </label>
          </div>
        )}
        {err && <div className="error-text">{err}</div>}
        <div className="np-actions">
          <button type="button" className="btn ghost" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn primary" disabled={busy || ids.length === 0} onClick={() => void go()}>
            {busy ? (first ? "Starting the librarian…" : "Telling the librarian…") : "Harvest"}
          </button>
        </div>
      </div>
    </Modal>
  );
}

export function PublishDialog({ lib, view, patterns, onClose }: { lib: string; view: LibraryView; patterns: Pattern[]; onClose: () => void }) {
  // The list as it was when the dialog opened: publishing takes drafts off it.
  const [plan] = useState(() => publishPlan(patterns, view.uses));
  const [done, setDone] = useState<string[]>([]);
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const left = plan.items.filter((i) => !done.includes(i.pattern.key));
  const go = async () => {
    setBusy(true);
    setErr(null);
    let unlisted: string | null = null;
    for (const i of left) {
      try {
        const v = await api.libraryPublish(lib, i.pattern.key, note.trim());
        setDone((d) => [...d, i.pattern.key]);
        await passOn(v.catalog).catch((e) => (unlisted = errText(e)));
      } catch (e) {
        setErr(`${i.pattern.title}: ${errText(e)}`);
        setBusy(false);
        return;
      }
    }
    if (!unlisted) return onClose();
    setErr(`Published, but the organization's catalog doesn't have it yet. ${unlisted}`);
    setBusy(false);
  };
  if (!plan.items.length) {
    const review = patterns.filter((p) => p.state === "draft").length;
    return (
      <Modal title="Publish" onClose={onClose}>
        <div className="np-dialog np-form">
          <p className="np-hint">There's nothing to publish yet. {review ? "Open a pattern to review, and accept it first." : "The librarian writes patterns, you accept them, and then you publish."}</p>
        </div>
      </Modal>
    );
  }
  return (
    <Modal title={`Publish ${plan.items.length} ${plan.items.length === 1 ? "pattern" : "patterns"}`} onClose={onClose} guard={!!note.trim() && !busy}>
      <div className="np-dialog np-form">
        <ul className="lib-plan">
          {plan.items.map((i) => (
            <li key={i.pattern.key}>
              {i.pattern.title}
              <span className="chip">{done.includes(i.pattern.key) ? "published" : i.from ? `version ${i.from} to ${i.from + 1}` : "new"}</span>
              {i.pattern.look && <span className="chip idle" title="Something you decided touches this pattern, and the librarian hasn't checked the text against it yet. To have it checked first, publish later.">{lookWord}</span>}
            </li>
          ))}
        </ul>
        <label className="np-field">
          <span className="label">What changed, and why</span>
          <textarea rows={3} value={note} onChange={(e) => setNote(e.target.value)} placeholder="Projects read this first." autoFocus />
        </label>
        <p className="np-hint">
          {plan.told.length
            ? `${plan.told.join(", ")} ${plan.told.length === 1 ? "uses" : "use"} a pattern that changes. Each project gets one work item for it, with your note and the names of the changed files.`
            : "No project that you can see uses a pattern that changes, so nobody is told."}{" "}
          New patterns wait for the next project.
        </p>
        <p className="np-hint">Your note and those file names reach every member of every project that uses the pattern, also the ones who can't open this library. A published version can't be changed, only withdrawn.</p>
        {err && <div className="error-text">{err}</div>}
        <div className="np-actions">
          <button type="button" className="btn ghost" onClick={onClose}>
            {left.length ? "Cancel" : "Close"}
          </button>
          <button type="button" className="btn primary" disabled={busy || !left.length} onClick={() => void go()}>
            {busy ? "Publishing…" : "Publish"}
          </button>
        </div>
      </div>
    </Modal>
  );
}

/** Something you decided touches the pattern, and the librarian hasn't said
 *  yet that the text fits it. The librarian's turn, not yours. */
export const lookWord = "librarian to check";
export const lookHint = "Something you decided touches this pattern, and the librarian hasn't checked the text against it yet. There's nothing for you to do.";
