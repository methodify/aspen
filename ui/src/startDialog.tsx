// Start an agent where you are (PROPOSALS-2026-11-B §B-3): a name, a
// template eligible for this node and repo, a starter prompt, and a project
// to join; under "more", runtime, effort, charter, model, args and
// permissions. Used everywhere an agent starts: the Mesh view's repo rows,
// a project's add-a-member picker, and the new-session dialog.
import type { PickedStandard } from "./libraries";
import { RuntimeOptions } from "./runtimeOptions";
import { useEffect, useMemo, useState, useRef, type ReactNode } from "react";
import { api, templateFits, type Board, type Harness, type Template } from "./api";
import { useAppData } from "./App";
import { openNewProject } from "./newProject";
import { controller } from "./orgConsole";
import { arrives, makeAtOrg } from "./orgMake";
import { isHomeFolder, repoHandle, suggestHome } from "./boardOps";

const NAME_RE = /^[A-Za-z0-9_-]+$/;
/** The project choice that makes one. */
const NEW = "\u0000new";
export const EFFORTS = ["low", "medium", "high", "xhigh", "max"] as const;

export interface StartChoice {
  name: string;
  template?: string;
  prompt?: string;
  project?: string;
  effort?: string;
  harness?: Harness;
  charter?: string;
  model?: string;
  extra_args?: string;
  skip_permissions?: boolean;
  /** Start in a new worktree of the repo, on this branch (F5). */
  worktree?: { branch?: string };
}

/** A choice as the start request carries it (trust.start). */
export function startFields(c: StartChoice) {
  return {
    name: c.name,
    ...(c.template ? { template: c.template } : {}),
    ...(c.prompt ? { prompt: c.prompt } : {}),
    ...(c.project ? { project: c.project } : {}),
    ...(c.effort ? { effort: c.effort } : {}),
    ...(c.harness ? { harness: c.harness } : {}),
    ...(c.charter ? { charter: c.charter } : {}),
    ...(c.model ? { model: c.model } : {}),
    ...(c.extra_args ? { extra_args: c.extra_args } : {}),
    ...(c.skip_permissions ? { skip_permissions: true } : {}),
    ...(c.worktree ? { worktree: c.worktree } : {}),
  };
}

/** A project to make: its name, what it's for (its charter), and its mesh
 *  when the node is in more than one. */
export interface ProjectToMake {
  name: string;
  charter?: string;
  mesh?: string;
  /** The patterns it starts from (docs/LIBRARIES.md). */
  standards?: PickedStandard[];
  /** The organization that serves this console makes it (orgMake.ts). */
  org?: boolean;
  /** It's made, whatever comes after: its name can't change here now. */
  onMade?: () => void;
}

/** Make the project, an empty desk the first agent lands on. `made` keeps
 *  its id: when the agent then doesn't start, the next try changes that
 *  project and doesn't make a second one. */
export async function saveProject(p: ProjectToMake, made: { current: string | null }): Promise<string> {
  const name = p.name.trim();
  if (!name) throw new Error("the project needs a name");
  const charter = p.charter?.trim() ?? "";
  // Before its first agent starts, so that its start instructions name them.
  const use = async (id: string) => {
    for (const s of p.standards ?? []) await api.standardUse(id, s);
    return id;
  };
  if (p.org) {
    if (!made.current) {
      made.current = await makeAtOrg(name, "project");
      p.onMade?.();
    }
    await arrives(made.current, name);
    if (charter) await api.patchBoard(made.current, { charter });
    return use(made.current);
  }
  if (made.current) {
    await api.patchBoard(made.current, { name, charter });
    return use(made.current);
  }
  const id = crypto.randomUUID().slice(0, 8);
  await api.putBoard({ id, name, layout: { kind: "empty", id: "e1" }, updated_at: Date.now() / 1000, ...(p.mesh ? { mesh: p.mesh } : {}) });
  made.current = id;
  if (charter) await api.patchBoard(id, { charter });
  return use(id);
}

export function StartDialog({
  node,
  self,
  repo,
  project: fixedProject,
  makes,
  initialTemplate,
  initialName,
  onStart,
  onCancel,
}: {
  /** The node, as the mesh names it. */
  node: string;
  /** It is the console's own node. */
  self: boolean;
  repo: { path: string; handle?: string | null };
  /** Started into this project (the board's picker): no project choice. */
  project?: { id: string; name: string };
  /** Started as the first agent of a project that starting it makes (the
   *  New project dialog): no project choice either. */
  makes?: ProjectToMake & {
    made: { current: string | null };
    /** Beside Cancel and Create, at the start of the row. */
    other?: ReactNode;
    /** The starter prompt it opens with. */
    prompt?: string;
  };
  /** Preselect a template (id or name), when it fits here. */
  initialTemplate?: string;
  initialName?: string;
  onStart: (c: StartChoice) => void;
  onCancel: () => void;
}) {
  const { agents } = useAppData();
  const [templates, setTemplates] = useState<Template[]>([]);
  const [projects, setProjects] = useState<Board[]>([]);
  const [name, setName] = useState(initialName ?? "");
  const [tid, setTid] = useState("");
  const [prompt, setPrompt] = useState(makes?.prompt ?? "");
  const [project, setProject] = useState("");
  const [newProject, setNewProject] = useState("");
  const [newCharter, setNewCharter] = useState("");
  // The meshes the node is in: a new project belongs to one of them
  // (PROPOSALS-2026-12-J §4.1), asked only when there's more than one.
  const [meshes, setMeshes] = useState<string[]>([]);
  const [newMesh, setNewMesh] = useState("");
  const [effort, setEffort] = useState("");
  const [harness, setHarness] = useState<Harness | "">("");
  const [charter, setCharter] = useState("");
  const [model, setModel] = useState("");
  const [args, setArgs] = useState("");
  const [skip, setSkip] = useState(false);
  const [inWorktree, setInWorktree] = useState(false);
  const [branch, setBranch] = useState("");
  const [more, setMore] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    api.templates().then(setTemplates).catch(() => setTemplates([]));
    api
      .mesh()
      .then((m) => {
        const names = (m.meshes ?? []).map((x) => x.mesh);
        setMeshes(names);
        setNewMesh((cur) => cur || names[0] || "");
      })
      .catch(() => setMeshes([]));
    api
      .boards()
      .then((bs) => {
        const open = bs.filter((b) => !b.deleted && !b.query && b.status !== "archived");
        setProjects(open);
        // An agent belongs to one project (PROPOSALS-2026-12-H): start
        // with a guess. The project of another agent in this repo, else a
        // new project named after the repo; none for a home folder.
        if (fixedProject || makes) return;
        const sug = suggestHome(open, agents, repo.path, node);
        const named = open.find((b) => b.name.toLowerCase() === repoHandle(repo.path).toLowerCase());
        setProject((cur) => {
          if (cur) return cur;
          if (sug) return sug.id;
          if (named) return named.id;
          // An organization's projects are made at its controller, which
          // gives the roles on them: a node refuses one made here.
          if (controller) return open.length === 1 ? open[0]!.id : "";
          if (isHomeFolder(repo.path)) return "";
          setNewProject((n) => n || repoHandle(repo.path));
          return NEW;
        });
      })
      .catch(() => setProjects([]));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const fits = useMemo(
    () =>
      templates
        .filter((t) => templateFits(t, node, repo))
        // This node's own first, then by name.
        .sort((a, b) => Number(!!b.spec.node) - Number(!!a.spec.node) || a.name.localeCompare(b.name)),
    [templates, node, repo],
  );
  const pick = (id: string) => {
    setTid(id);
    const t = fits.find((x) => x.id === id);
    if (!t) return;
    if (t.spec.name && !name.trim()) setName(t.spec.name);
    setPrompt(t.spec.prompt ?? "");
    setEffort(t.spec.effort ?? "");
    setHarness(t.spec.harness ?? "");
    setCharter(t.spec.charter ?? "");
    setModel(t.spec.model ?? "");
    setArgs(t.spec.extra_args ?? "");
    setSkip(t.spec.permission === "skip");
  };
  const madeHere = useRef<string | null>(null);
  const [preset, setPreset] = useState(false);
  useEffect(() => {
    if (preset || !initialTemplate || fits.length === 0) return;
    const t = fits.find((x) => x.id === initialTemplate || x.name === initialTemplate);
    if (t) pick(t.id);
    setPreset(true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initialTemplate, fits]);
  const submit = async () => {
    const n = name.trim();
    if (!n) return setErr("a name is required");
    if (!NAME_RE.test(n)) return setErr("letters, digits, - and _ only");
    if (n === "operator") return setErr("“operator” is reserved");
    // A new project, made here first (an empty desk the agent lands on),
    // so it all happens at once.
    let projectId = fixedProject?.id ?? (project && project !== NEW ? project : undefined);
    if (makes) {
      try {
        projectId = await saveProject(makes, makes.made);
      } catch (e) {
        return setErr(`the project was not made: ${e instanceof Error ? e.message : String(e)}`);
      }
      return start(n, projectId);
    }
    if (!fixedProject && !project) return setErr("choose a project: an agent belongs to one");
    if (!fixedProject && project === NEW) {
      const pname = newProject.trim();
      if (!pname) return setErr("the new project needs a name");
      try {
        projectId = await saveProject({ name: pname, charter: newCharter, mesh: meshes.length > 1 ? newMesh : undefined }, madeHere);
      } catch (e) {
        return setErr(`the project was not made: ${e instanceof Error ? e.message : String(e)}`);
      }
    }
    start(n, projectId);
  };
  const start = (n: string, projectId?: string) =>
    onStart({
      name: n,
      template: tid || undefined,
      prompt: prompt.trim() ? prompt : undefined,
      project: projectId,
      effort: effort || undefined,
      harness: harness || undefined,
      // A template's own charter, model, args and permission come with it
      // (the node applies them); what is sent here is what was changed.
      charter: charter.trim() && charter !== (chosen?.spec.charter ?? "") ? charter.trim() : undefined,
      model: model.trim() && model !== (chosen?.spec.model ?? "") ? model.trim() : undefined,
      extra_args: args.trim() && args !== (chosen?.spec.extra_args ?? "") ? args.trim() : undefined,
      skip_permissions: skip || undefined,
      worktree: inWorktree ? { branch: branch.trim() || undefined } : undefined,
    });
  const chosen = fits.find((t) => t.id === tid);
  return (
    <form
      className="start-dialog"
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <div className="start-row">
        <input className="mono" value={name} onChange={(e) => setName(e.target.value)} placeholder="agent name" aria-label="agent name" autoFocus={!makes} spellCheck={false} />
        <select value={tid} onChange={(e) => pick(e.target.value)} aria-label="template" title="templates for this node or any node, and for this repo or any repo">
          <option value="">no template</option>
          {fits.map((t) => (
            <option key={t.id} value={t.id}>
              {t.name}
              {t.spec.node ? " · this node's" : ""}
              {t.spec.plugins?.length ? ` · ${t.spec.plugins.length} plugin${t.spec.plugins.length === 1 ? "" : "s"}` : ""}
              {t.spec.prompt ? " · starter" : ""}
            </option>
          ))}
        </select>
        {!makes && (
          <>
            <button type="submit" className="btn primary sm">start</button>
            <button type="button" className="btn ghost sm" onClick={onCancel}>cancel</button>
          </>
        )}
      </div>
      {chosen && (
        <div className="mono-meta">
          {[chosen.spec.harness, chosen.spec.model, chosen.spec.effort && `effort ${chosen.spec.effort}`, chosen.spec.permission === "skip" && "skip permissions", chosen.spec.plugins?.map((p) => p.plugin).join(", ")].filter(Boolean).join(" · ") || "the template's defaults"}
          {chosen.spec.charter ? " · has a charter" : ""}
        </div>
      )}
      <label className="start-field">
        <span className="label">starter prompt</span>
        <textarea
          rows={4}
          value={prompt}
          onChange={(e) => setPrompt(e.target.value)}
          placeholder="optional: the agent's first message, for example “We're joining {{project}}. Read the skills you have, then wait for me.”"
        />
        <span className="mono-meta">sent when the agent starts · {"{{name}} {{node}} {{repo}} {{project}} {{charter}}"} are filled in</span>
      </label>
      <div className="start-row">
        {fixedProject || makes ? (
          <span className="mono-meta">{makes ? `the first agent of “${makes.name.trim() || "the new project"}”` : `joins “${fixedProject!.name}”`}</span>
        ) : (
        <label className="start-inline">
          <span className="label">project</span>
          <select value={project} onChange={(e) => setProject(e.target.value)} aria-label="project" title="An agent belongs to one project: its desk, work, and notes.">
            <option value="" disabled>choose a project…</option>
            {!controller && <option value={NEW}>a new project…</option>}
            {projects.map((b) => (
              <option key={b.id} value={b.id}>
                {b.name}
                {b.status === "paused" ? " · paused" : ""}
              </option>
            ))}
          </select>
        </label>
        )}
        {!fixedProject && !makes && controller && (
          <button
            type="button"
            className="link mono-meta"
            onClick={() => {
              onCancel();
              openNewProject();
            }}
          >
            {projects.length ? "make a project" : "no project yet: make one"}
          </button>
        )}
        {!fixedProject && !makes && project === NEW && (
          <input className="new-project-name" value={newProject} onChange={(e) => setNewProject(e.target.value)} placeholder="the new project's name" aria-label="new project name" autoFocus />
        )}
        <button type="button" className="link mono-meta" onClick={() => setMore(!more)}>
          {more ? "less" : "runtime, effort, charter…"}
        </button>
      </div>
      {!fixedProject && !makes && project === NEW && meshes.length > 1 && (
        <label className="start-field">
          <span className="label">the mesh it belongs to</span>
          <select value={newMesh} onChange={(e) => setNewMesh(e.target.value)} aria-label="the new project's mesh">
            {meshes.map((m) => (
              <option key={m} value={m}>
                {m}
              </option>
            ))}
          </select>
          <span className="mono-meta">its work, files, and roles go only to this mesh's nodes; you can't change it later</span>
        </label>
      )}
      {!fixedProject && !makes && project === NEW && (
        <label className="start-field">
          <span className="label">the project's charter (optional)</span>
          <textarea rows={2} value={newCharter} onChange={(e) => setNewCharter(e.target.value)} placeholder="what the project is for; every agent in it reads this, this agent first" />
        </label>
      )}
      <div className="start-row">
        <label className="start-inline">
          <input type="checkbox" checked={inWorktree} onChange={(e) => setInWorktree(e.target.checked)} />
          <span className="mono-meta">in a new worktree</span>
        </label>
        {inWorktree && (
          <input
            className="mono"
            value={branch}
            onChange={(e) => setBranch(e.target.value)}
            placeholder={`branch aspen/${name.trim() || "<name>"}`}
            aria-label="worktree branch"
            spellCheck={false}
            style={{ width: 200 }}
          />
        )}
        {inWorktree && (
          <span className="mono-meta" title="a folder beside the repository, on its own branch; the agent's edits stay off your checkout">
            beside {repo.handle ? `#${repo.handle}` : "the repository"}
          </span>
        )}
      </div>
      {more && (
        <div className="start-row">
          <label className="start-inline">
            <span className="label">runtime</span>
            <select value={harness} onChange={(e) => setHarness(e.target.value as Harness | "")}>
              <option value="">repo default</option>
              <RuntimeOptions here={self} />
            </select>
          </label>
          <label className="start-inline">
            <span className="label">effort</span>
            <select value={effort} onChange={(e) => setEffort(e.target.value)}>
              <option value="">default</option>
              {EFFORTS.map((x) => (
                <option key={x} value={x}>{x}</option>
              ))}
            </select>
          </label>
          <label className="start-inline">
            <span className="label">model</span>
            <input className="mono" value={model} onChange={(e) => setModel(e.target.value)} placeholder="default" spellCheck={false} style={{ width: 140 }} />
          </label>
          <label className="start-inline">
            <input type="checkbox" checked={skip} onChange={(e) => setSkip(e.target.checked)} />
            <span className="mono-meta">skip permission prompts (dangerous)</span>
          </label>
        </div>
      )}
      {more && (
        <label className="start-field">
          <span className="label">charter</span>
          <textarea rows={3} value={charter} onChange={(e) => setCharter(e.target.value)} placeholder="what this agent is here to do (its own part; it reads the project's charter first)" />
        </label>
      )}
      {more && (
        <label className="start-field">
          <span className="label">runtime args</span>
          <input className="mono" value={args} onChange={(e) => setArgs(e.target.value)} placeholder="for example --chrome (added after the runtime's defaults)" spellCheck={false} />
        </label>
      )}
      <div className="mono-meta">
        in {repo.handle ? `#${repo.handle}` : repo.path} on {node}
      </div>
      {err && <div className="error-text mono-meta">{err}</div>}
      {makes && (
        <div className="np-actions">
          {makes.other}
          <button type="button" className="btn ghost" onClick={onCancel}>Cancel</button>
          <button type="submit" className="btn primary">Create project</button>
        </div>
      )}
    </form>
  );
}
