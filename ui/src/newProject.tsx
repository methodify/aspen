// New project (w-f1f2): a name, what it's for, and its first agent. Opened
// from the + menu, the palette, the Projects page, and a phone's More sheet,
// all through `openNewProject`.
//
// The other ways to make one (a saved team, a dynamic project, an import)
// are on the Projects page: `/projects?new=more`.
import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { agentPath } from "./agentRoutes";
import { api } from "./api";
import { useAppData } from "./App";
import { Modal } from "./channels";
import { starterFor, type PickedStandard } from "./libraries";
import { PatternPick } from "./libraryPick";
import { controller } from "./orgConsole";
import { Segmented } from "./pageHead";
import { MenuRow, SessionMenu } from "./sessionBar";
import { openNewSession } from "./sessionStart";
import { StartDialog, saveProject, startFields } from "./startDialog";
import { StartWhere, type StartPlace } from "./startWhere";
import { useTrustedStart } from "./trust";

const EVENT = "aspen:new-project";

/** What the dialog opens with. */
export interface NewProjectStart {
  name?: string;
  what?: string;
  mesh?: string;
  /** The library that's open under Start from, and what's picked. */
  library?: string;
  standards?: PickedStandard[];
  /** The first agent's starter prompt, in place of the usual one. */
  prompt?: string;
}

export function openNewProject(start?: NewProjectStart) {
  window.dispatchEvent(new CustomEvent(EVENT, { detail: start }));
}

/** Mounted once (App): listens for `openNewProject` and shows the dialog. */
export function NewProjectHost() {
  const [open, setOpen] = useState<NewProjectStart | null>(null);
  useEffect(() => {
    const on = (e: Event) => setOpen((e as CustomEvent<NewProjectStart | undefined>).detail ?? {});
    window.addEventListener(EVENT, on);
    return () => window.removeEventListener(EVENT, on);
  }, []);
  return open ? <NewProjectDialog init={open} onClose={() => setOpen(null)} /> : null;
}

/** What + offers. */
export function NewMenu({ open, anchor, onClose }: { open: boolean; anchor: { top: number; left: number; right: number } | null; onClose: () => void }) {
  if (!open) return null;
  const go = (f: () => void) => () => {
    onClose();
    f();
  };
  return (
    <SessionMenu open onClose={onClose} anchor={anchor}>
      <MenuRow label="New project" hint="a place for work, with its first agent" onClick={go(() => openNewProject())} />
      <MenuRow label="New agent" hint="in a project you have" onClick={go(() => openNewSession())} />
    </SessionMenu>
  );
}

function NewProjectDialog({ init, onClose }: { init: NewProjectStart; onClose: () => void }) {
  const nav = useNavigate();
  const { refreshAgents } = useAppData();
  const trust = useTrustedStart();
  const [name, setName] = useState(init.name ?? "");
  const [what, setWhat] = useState(init.what ?? "");
  const [picked, setPicked] = useState<PickedStandard[]>(init.standards ?? []);
  const [first, setFirst] = useState<"now" | "later">("now");
  const [meshes, setMeshes] = useState<string[]>([]);
  const [mesh, setMesh] = useState(init.mesh ?? "");
  const [place, setPlace] = useState<StartPlace | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  // A project made by a try whose agent didn't start: the next try goes on
  // with it.
  const made = useRef<string | null>(null);
  useEffect(() => {
    api
      .mesh()
      .then((m) => {
        const names = (m.meshes ?? []).map((x) => x.mesh);
        setMeshes(names);
        setMesh((cur) => cur || names[0] || "");
      })
      .catch(() => setMeshes([]));
  }, []);
  const project = { name, charter: what, mesh: meshes.length > 1 ? mesh : undefined, standards: picked };
  const alone = async () => {
    setErr(null);
    try {
      const id = await saveProject(project, made);
      onClose();
      nav(`/project/${id}`);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  };
  const more = (
    <button
      type="button"
      className="link np-more"
      onClick={() => {
        onClose();
        nav("/projects?new=more");
      }}
    >
      From a saved team, dynamic, or import…
    </button>
  );
  if (controller) {
    // An organization's projects are made at its controller, which gives
    // the roles on them: a node refuses one made here.
    return (
      <Modal title="New project" onClose={onClose}>
        <div className="np-dialog np-form">
          <p className="np-hint">Your organization's projects are made on its own page. A new one shows here a moment later.</p>
          <div className="np-actions">
            <a className="btn primary" href={`${controller.api}/projects`} target="_blank" rel="noreferrer">
              Open the projects page
            </a>
          </div>
        </div>
      </Modal>
    );
  }
  return (
    <Modal title="New project" onClose={onClose} guard={!!(name.trim() || what.trim())}>
      <div className="np-dialog np-form new-project">
        <label className="np-field">
          <span className="label">Name</span>
          <input id="np-name" value={name} onChange={(e) => setName(e.target.value)} placeholder="for example, billing rewrite" autoFocus />
        </label>
        <label className="np-field">
          <span className="label">What are you building?</span>
          <textarea id="np-what" rows={3} value={what} onChange={(e) => setWhat(e.target.value)} placeholder="Every agent on the project reads this first. You can change it later, on the Brief." />
        </label>
        {meshes.length > 1 && (
          <label className="np-field">
            <span className="label">The mesh it belongs to</span>
            <select
              value={mesh}
              onChange={(e) => {
                setMesh(e.target.value);
                // A project uses only what its own mesh holds.
                setPicked([]);
              }}
            >
              {meshes.map((m) => (
                <option key={m} value={m}>
                  {m}
                </option>
              ))}
            </select>
            <span className="np-hint">Its work, files, and roles go only to this mesh's nodes. You can't change it later.</span>
          </label>
        )}
        <PatternPick key={mesh} mesh={mesh} first={init.library} value={picked} test={!!init.prompt} onChange={setPicked} />
        <div className="np-field">
          <span className="label">First agent</span>
          <Segmented
            label="First agent"
            value={first}
            onChange={setFirst}
            items={[
              { id: "now" as const, label: "Start one now" },
              { id: "later" as const, label: "Later" },
            ]}
          />
        </div>
        {first === "now" && (
          <>
            <StartWhere newFolderName={name} onChange={setPlace} />
            {place ? (
              <StartDialog
                key={`${place.node}\u0000${place.path}`}
                node={place.node}
                self={place.self}
                repo={{ path: place.path, handle: place.handle ?? undefined }}
                makes={{ ...project, made, other: more, prompt: init.prompt }}
                initialName="main"
                onCancel={onClose}
                onStart={(c) => {
                  setBusy(`starting @${c.name}…`);
                  setErr(null);
                  trust
                    .start({ repo: place.path, node: place.self ? undefined : place.node, ...startFields({ ...c, prompt: init.prompt ? c.prompt : starterFor(c.prompt, picked) }) })
                    .then(async (a) => {
                      setBusy(null);
                      if (!a) return;
                      await refreshAgents();
                      onClose();
                      nav(agentPath(a.name, c.project));
                    })
                    .catch((e) => {
                      setBusy(null);
                      setErr(e instanceof Error ? e.message : String(e));
                    });
                }}
              />
            ) : (
              <p className="np-hint">Choose the repository or folder it works in.</p>
            )}
          </>
        )}
        {busy && <div className="mono-meta">{busy}</div>}
        {err && <div className="error-text">{err}</div>}
        {(first === "later" || !place) && (
          <div className="np-actions">
            {more}
            <button type="button" className="btn ghost" onClick={onClose}>
              Cancel
            </button>
            <button type="button" className="btn primary" disabled={first === "now" || !name.trim()} onClick={() => void alone()}>
              Create project
            </button>
          </div>
        )}
      </div>
      {trust.dialog}
    </Modal>
  );
}
