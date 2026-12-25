// The Mesh page's List and Setup tabs (Mesh.tsx holds the head and the
// Map). List: remembered repositories by node, their discovered sessions,
// start, resume, and a repo's skills and commands in a drawer. Setup: the
// mesh membership, nodes and updates, runtime defaults, replicas, and
// declared links.

import { RuntimeOptions } from "../runtimeOptions";
import { useCallback, useEffect, useMemo, useState, type FormEvent, type ReactNode } from "react";
import { scoped } from "../profiles";
import { useNavigate, useSearchParams } from "react-router-dom";
import { PathPicker } from "../pathPicker";
import { StartDialog, startFields, type StartChoice } from "../startDialog";
import { api, ApiError, type Agent, type MeshRepoNode, type OthersGet, type Harness, type HarnessDefaultsView, type Repo, type SessionInfo, type SkillEntry } from "../api";
import { usePoll, type Poll } from "../hooks";
import { Empty, ErrorBar, Meter, presenceOf, relTime } from "../components";
import { MenuGroup, MenuRow, SessionMenu } from "../sessionBar";
import { useAppData } from "../App";
import { useTrustedStart } from "../trust";
import { SessionList } from "../sessionRows";
import { MeshPanel } from "../meshPanel";
import { ExportPanel, ImportPanel } from "../bundles";
import { Modal } from "../channels";
import { HeadFilter } from "../pageHead";
import { Icon } from "../icons";
import { ServicingPanel, useMeshVersions, versionLabel } from "../servicing";
import { operatorLabel } from "../agentAddr";

function errText(e: unknown): string {
  return e instanceof ApiError ? e.message : e instanceof Error ? e.message : String(e);
}



const REPO_STORAGE_KEY = "aspen.skills.repo";

function loadLastRepo(): string {
  try {
    return window.localStorage.getItem(scoped(REPO_STORAGE_KEY)) ?? "";
  } catch {
    return "";
  }
}

function saveLastRepo(repo: string): void {
  try {
    window.localStorage.setItem(scoped(REPO_STORAGE_KEY), repo);
  } catch {
    // private mode / storage disabled — a convenience only, ignore.
  }
}

function skillTemplate(name: string): string {
  return `---
name: ${name}
description: TODO — one line on what this skill is for and when to use it
---

# ${name}

TODO: write the instructions this skill loads.
`;
}

function commandTemplate(name: string): string {
  return `---
description: TODO — one line on what /${name} does
---

TODO: write the prompt that /${name} runs.
`;
}

// ── Small shared inline "name this agent" composer ─────────────────────────

function NameComposer({
  label,
  initial,
  submitLabel,
  onSubmit,
  onCancel,
}: {
  label: string;
  initial: string;
  submitLabel: string;
  onSubmit: (name: string) => void;
  onCancel: () => void;
}) {
  const [name, setName] = useState(initial);
  function submit(e: FormEvent) {
    e.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) return;
    onSubmit(trimmed);
  }
  return (
    <form
      onSubmit={submit}
      style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}
    >
      <input
        autoFocus
        className="mono"
        value={name}
        placeholder={label}
        onChange={(e) => setName(e.target.value)}
        style={{ minWidth: 180 }}
      />
      <button type="submit" className="btn primary sm" disabled={!name.trim()}>
        {submitLabel}
      </button>
      <button type="button" className="btn ghost sm" onClick={onCancel}>
        cancel
      </button>
    </form>
  );
}

// ── Repositories section ───────────────────────────────────────────────────

/** Two spellings of one folder (a trailing separator, a node's own case). */
const samePath = (a: string, b: string) => a.replace(/[\\/]+$/, "") === b.replace(/[\\/]+$/, "");

/** Add a repository here or on any linked peer: the path is one on the
 *  chosen node, and that node registers it (op `node_repo_add`). The body
 *  of the Add repository dialog. */
function AddRepoForm({ onAdded, onCancel }: { onAdded: (node: string, path: string) => void; onCancel: () => void }) {
  const [nodes, setNodes] = useState<{ node: string; me: boolean }[]>([]);
  const [onNode, setOnNode] = useState<string>("");
  useEffect(() => {
    api
      .mesh()
      .then((m) => {
        const list = [{ node: m.node, me: true }, ...(m.peers ?? []).filter((p) => p.link_up).map((p) => ({ node: p.node, me: false }))];
        setNodes(list);
        setOnNode((cur) => cur || m.node);
      })
      .catch(() => setNodes([]));
  }, []);
  const [path, setPath] = useState("");
  const [skip, setSkip] = useState(false);
  // A folder that is not there yet is made (B-1); a git repo only if asked.
  const [create, setCreate] = useState(true);
  const [gitInit, setGitInit] = useState(false);
  const [busy, setBusy] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (busy) return;
    setError(null);
    if (!path.trim()) {
      setError("Enter the repository's path.");
      return;
    }
    setBusy(true);
    try {
      const me = nodes.find((n) => n.me)?.node;
      const r = await api.addRepo(path.trim(), skip ? true : undefined, onNode && onNode !== me ? onNode : undefined, { create, gitInit });
      setPath("");
      setSkip(false);
      setGitInit(false);
      onAdded(onNode || me || "", r.path ?? path.trim());
    } catch (err) {
      setError(errText(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="mesh-form" onSubmit={submit}>
      <p className="mesh-form-help">The node you choose registers the repository. After you add it, the start dialog opens so you can start an agent there.</p>
      <div className="mesh-form-row">
        {nodes.length > 1 && (
          <select value={onNode} onChange={(e) => setOnNode(e.target.value)} title="The node the path is on. That node registers the repository." aria-label="node">
            {nodes.map((n) => (
              <option key={n.node} value={n.node}>{n.me ? `${n.node} · this node` : n.node}</option>
            ))}
          </select>
        )}
        <input
          autoFocus
          value={path}
          onChange={(e) => setPath(e.target.value)}
          placeholder={onNode && !nodes.find((n) => n.me && n.node === onNode) ? `a path on ${onNode}` : "/home/you/src/project"}
          className="mono mesh-grow"
          aria-label="path"
          spellCheck={false}
        />
        <button type="button" className="btn sm" onClick={() => setBrowsing(true)}>browse…</button>
      </div>
      <div className="mesh-form-row">
        <label className="mesh-check">
          <input type="checkbox" checked={skip} onChange={(e) => setSkip(e.target.checked)} />
          skip permissions by default
        </label>
        <label className="mesh-check" title="If the folder is not there yet, the node makes it, with its parents.">
          <input type="checkbox" checked={create} onChange={(e) => setCreate(e.target.checked)} />
          create it if missing
        </label>
        <label className="mesh-check" title="Runs git init there. If the folder is already in a work tree, nothing changes.">
          <input type="checkbox" checked={gitInit} onChange={(e) => setGitInit(e.target.checked)} />
          make it a git repo
        </label>
      </div>
      <ErrorBar error={error} />
      <div className="mesh-form-actions">
        <button type="button" className="btn ghost sm" onClick={onCancel}>cancel</button>
        <button type="submit" className="btn primary sm" disabled={busy}>
          {busy ? "adding…" : "add"}
        </button>
      </div>
      {browsing && (
        <PathPicker
          node={onNode && onNode !== nodes.find((n) => n.me)?.node ? onNode : undefined}
          mode="dir"
          start={path}
          title="The repository's folder"
          onPick={(p) => {
            setPath(p);
            setBrowsing(false);
          }}
          onClose={() => setBrowsing(false)}
        />
      )}
    </form>
  );
}

/** The Import dialog's body: a bundle from another machine or mesh
 *  (docs/BUNDLES.md), as a new repo or into an existing one. */
function ImportBody({ onDone, onClose }: { onDone: () => void; onClose: () => void }) {
  const [nodes, setNodes] = useState<{ node: string; me: boolean }[]>([]);
  useEffect(() => {
    api
      .mesh()
      .then((m) => setNodes([{ node: m.node, me: true }, ...(m.peers ?? []).filter((p) => p.link_up).map((p) => ({ node: p.node, me: false }))]))
      .catch(() => setNodes([{ node: "this node", me: true }]));
  }, []);
  return (
    <div className="mesh-import">
      {nodes.length ? <ImportPanel nodes={nodes} onDone={onDone} onClose={onClose} /> : <span className="mono-meta">loading…</span>}
    </div>
  );
}

function HarnessDefaults() {
  // Mesh-wide runtime defaults with per-node overrides (PROPOSALS-MCP.md
  // §5): one panel on the Mesh list view, the effective value per node.
  const [view, setView] = useState<HarnessDefaultsView | null>(null);
  const [scope, setScope] = useState("mesh");
  const [harness, setHarness] = useState<Harness>("claude");
  const [args, setArgs] = useState("");
  /** Claude's compact point, in thousands of tokens; empty = Claude decides. */
  const [compactK, setCompactK] = useState("");
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => {
    api.harnessDefaults().then(setView).catch((e) => setError(errText(e)));
  }, []);
  useEffect(() => {
    load();
  }, [load]);
  // The field shows the row for the chosen scope, if any.
  useEffect(() => {
    if (!view) return;
    const sc = scope === "mesh" ? "mesh" : `node:${scope}`;
    const row = view.rows.find((r) => r.scope === sc && r.harness === harness);
    setArgs(row?.args ?? "");
    setCompactK(row?.compact_window ? String(Math.round(row.compact_window / 1000)) : "");
    setSaved(false);
  }, [view, scope, harness]);
  const hasRow = view?.rows.some((r) => r.scope === (scope === "mesh" ? "mesh" : `node:${scope}`) && r.harness === harness) ?? false;

  async function save() {
    if (busy) return;
    setError(null);
    setSaved(false);
    const k = compactK.trim();
    let compact: number | null = null;
    if (harness === "claude" && k !== "") {
      const n = Number(k);
      if (!Number.isFinite(n) || n < 100) {
        setError("The compact point must be a number of thousands of tokens, at least 100 (Claude ignores a smaller one).");
        return;
      }
      compact = Math.round(n) * 1000;
    }
    setBusy(true);
    try {
      await api.putHarnessDefault(scope, harness, args.trim(), compact);
      setSaved(true);
      load();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  }
  async function clear() {
    if (busy) return;
    setError(null);
    setBusy(true);
    try {
      await api.deleteHarnessDefault(scope, harness);
      load();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form
      className="mesh-card"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <h2 className="mesh-card-title">Runtime defaults</h2>
      <p className="mesh-form-help">
        Extra command-line arguments that every agent of a runtime starts with, for all nodes or for one node. They sync to every node, like templates. An agent's own arguments come after these.
      </p>
      {harness === "claude" && (
        <p className="mesh-form-help">
          To set where Claude agents compact their context, enter a number of thousands of tokens, for example 400. Leave it empty to let each machine's Claude settings decide. It applies to agents as they start; to apply it to a running agent, start it again.
        </p>
      )}
      <div className="mesh-form-row hd-form">
        <select value={scope} onChange={(e) => setScope(e.target.value)} aria-label="scope" title="All nodes, or one node's override">
          <option value="mesh">all nodes</option>
          {(view?.nodes ?? []).map((n) => (
            <option key={n} value={n}>{n}{n === view?.me ? " (this node)" : ""}</option>
          ))}
        </select>
        <select value={harness} onChange={(e) => setHarness(e.target.value as Harness)} aria-label="runtime">
          <RuntimeOptions here={false} />
        </select>
        <input
          value={args}
          disabled={!view}
          onChange={(e) => {
            setArgs(e.target.value);
            setSaved(false);
          }}
          placeholder={harness === "claude" ? "for example, --chrome" : "for example, -c model=\"gpt-5.6-sol\""}
          className="mono mesh-grow"
          spellCheck={false}
          aria-label="default arguments"
        />
        {harness === "claude" && (
          <label className="mesh-compact" title="Where Claude agents compact their context, in thousands of tokens (CLAUDE_CODE_AUTO_COMPACT_WINDOW). Empty: each machine's Claude settings decide.">
            <span>compact at</span>
            <input
              value={compactK}
              disabled={!view}
              inputMode="numeric"
              onChange={(e) => {
                setCompactK(e.target.value.replace(/[^0-9]/g, ""));
                setSaved(false);
              }}
              placeholder="auto"
              className="mono"
              size={5}
              aria-label="compact at, thousands of tokens"
            />
            <span>k</span>
          </label>
        )}
        <span className="mesh-form-actions hd-acts">
        <button type="submit" className="btn sm" disabled={busy || !view}>
          {busy ? "saving…" : saved ? "saved" : "save"}
        </button>
        {hasRow && (
          <button type="button" className="btn ghost sm" disabled={busy} onClick={() => void clear()} title={scope === "mesh" ? "Remove the default for all nodes" : "Remove this node's override. The node then uses the default for all nodes."}>
            clear
          </button>
        )}
        </span>
      </div>
      {view && (
        <table className="mesh-table hd-table">
          <thead>
            <tr>
              <th>node</th>
              <th>runtime</th>
              <th>starts with</th>
              <th>compacts at</th>
              <th>from</th>
            </tr>
          </thead>
          <tbody>
            {view.effective.map((e) => (
              <tr key={`${e.node}/${e.harness}`}>
                <td className="mono">{e.node}</td>
                <td className="mono">{e.harness}</td>
                <td className={e.args ? "mono" : "mono hd-none"} data-k="starts with">{e.args || <span className="dim">—</span>}</td>
                <td className={e.harness === "claude" ? "mono" : "mono hd-none"} data-k="compacts at">
                  {e.harness !== "claude" ? <span className="dim">—</span> : e.compact_window ? `${Math.round(e.compact_window / 1000)}k` : <span className="dim">Claude settings</span>}
                </td>
                <td className={e.source ? "dim" : "dim hd-none"} data-k="from">{e.source === "mesh" ? "all nodes" : e.source ? `the override for ${e.node}` : ""}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      <ErrorBar error={error} />
    </form>
  );
}

/** Which meshes see this repo (MESHES.md §exposure): one chip per mesh
 *  this node is in, toggled by click. Shown only while in more than one. */
function ExposureChips({ repo, onChanged }: { repo: Repo; onChanged: () => void }) {
  const [meshes, setMeshes] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    api.mesh().then((m) => setMeshes((m.meshes ?? []).map((x) => x.mesh))).catch(() => setMeshes([]));
  }, []);
  if (meshes.length < 2) return null;
  const on = repo.meshes ?? [];
  return (
    <span className="mono-meta" title="which meshes may see (and act on) this repo's sessions; click to toggle" style={{ display: "inline-flex", gap: 4, alignItems: "center" }}>
      exposed to
      {meshes.map((m) => (
        <button
          key={m}
          type="button"
          className={`chip mono kind-toggle${on.includes(m) ? "" : " off"}`}
          disabled={busy}
          onClick={async () => {
            setBusy(true);
            const next = on.includes(m) ? on.filter((x) => x !== m) : [...on, m];
            try {
              await api.exposeRepo(repo.path, next);
              onChanged();
            } finally {
              setBusy(false);
            }
          }}
        >
          {m}
        </button>
      ))}
    </span>
  );
}

/** How many of a repo's agents its row names before "+N". */
const ROW_AGENTS = 3;

/** One repository as one line: the chevron opens its settings and
 *  sessions, then its name and path, its agents, its runtime, + agent,
 *  and ⋯ (skills, export, forget). */
function RepoStrip({
  repo,
  node,
  selected,
  onSelect,
  onChanged,
  onForgotten,
  onNewSession,
  onError,
  nodeName,
  self,
  autoStart,
  onAutoStarted,
  agents,
  children,
}: {
  repo: Repo;
  /** The node's mesh name (for templates scoped to it). */
  nodeName: string;
  self: boolean;
  /** Open the start dialog at once (just added, B-4). */
  autoStart?: boolean;
  onAutoStarted?: () => void;
  /** The owning peer for a remote repo; undefined = this node. Every
   *  control acts on the owning node over the mesh. */
  node?: string;
  /** The row is open: its settings line and its sessions show. */
  selected: boolean;
  onSelect: () => void;
  onChanged: () => void;
  onForgotten: () => void;
  onNewSession: (repo: string, choice: StartChoice) => void;
  onError: (msg: string) => void;
  /** The agents in this repo, busy first, then idle, then stopped. */
  agents: Agent[];
  /** The sessions list, shown while the row is open. */
  children?: ReactNode;
}) {
  const navigate = useNavigate();
  const [skipBusy, setSkipBusy] = useState(false);
  const [confirmForget, setConfirmForget] = useState(false);
  const [forgetting, setForgetting] = useState(false);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [removeErr, setRemoveErr] = useState<string | null>(null);
  const [namingNew, setNamingNew] = useState(false);
  useEffect(() => {
    if (autoStart) {
      setNamingNew(true);
      onAutoStarted?.();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [autoStart]);
  const [renaming, setRenaming] = useState(false);
  const [skillsOpen, setSkillsOpen] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const [handleDraft, setHandleDraft] = useState(repo.handle ?? "");
  const [renameBusy, setRenameBusy] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [menuAt, setMenuAt] = useState<{ top: number; left: number; right: number } | null>(null);
  const closeMenu = useCallback(() => setMenuOpen(false), []);
  function openMenu(el: HTMLElement) {
    const r = el.getBoundingClientRect();
    setMenuAt({ top: r.bottom + 4, left: r.left, right: Math.max(8, window.innerWidth - r.right) });
    setMenuOpen((o) => !o);
  }

  async function rename() {
    const next = handleDraft.trim();
    if (renameBusy || !next || next === repo.handle) {
      setRenaming(false);
      return;
    }
    setRenameBusy(true);
    try {
      await api.renameRepo(repo.path, next, node);
      setRenaming(false);
      onChanged();
    } catch (e) {
      onError(errText(e));
    } finally {
      setRenameBusy(false);
    }
  }

  const [harnessBusy, setHarnessBusy] = useState(false);
  async function changeHarness(next: string) {
    if (harnessBusy) return;
    setHarnessBusy(true);
    try {
      await api.setRepoHarness(repo.path, (next || null) as Harness | null, node);
      onChanged();
    } catch (e) {
      onError(errText(e));
    } finally {
      setHarnessBusy(false);
    }
  }

  async function toggleSkip(next: boolean) {
    if (skipBusy) return;
    setSkipBusy(true);
    try {
      await api.setRepoSkip(repo.path, next, node);
      onChanged();
    } catch (e) {
      onError(errText(e));
    } finally {
      setSkipBusy(false);
    }
  }

  async function forget() {
    if (forgetting) return;
    setForgetting(true);
    try {
      await api.forgetRepo(repo.path, node);
      setConfirmForget(false);
      onForgotten();
    } catch (e) {
      onError(errText(e));
    } finally {
      setForgetting(false);
    }
  }

  const name = repo.handle ?? repo.path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? repo.path;
  const live = repo.live_agents ?? repo.live ?? 0;
  const shown = agents.slice(0, ROW_AGENTS);
  const more = agents.length - shown.length;

  return (
    <div className={`mesh-repo${selected ? " open" : ""}`}>
      <div className="mesh-repo-row">
        <button type="button" className="ib mesh-repo-chev" onClick={onSelect} aria-expanded={selected} title={selected ? "Close this repository's settings and sessions" : "Show this repository's settings and sessions"} aria-label={`${selected ? "close" : "open"} ${name}`}>
          <Icon name={selected ? "down" : "right"} size={14} />
        </button>
        <button type="button" className="mesh-repo-name" onClick={onSelect} title={repo.path}>
          {name}
        </button>
        <span className="mesh-repo-path mono" title={repo.path}>{repo.path}</span>
        <span className="mesh-repo-agents">
          {shown.map((a) => (
            <button key={a.name} type="button" className="mesh-agent mono" onClick={() => navigate(`/session/${encodeURIComponent(a.name)}`)} title={`Open @${a.bare ?? a.name.split("@")[0]}${a.title ? ` (${a.title})` : ""}`}>
              <Meter presence={presenceOf(a.live, a.turn_state)} />@{a.bare ?? a.name.split("@")[0]}
            </button>
          ))}
          {more > 0 && (
            <button type="button" className="mesh-agent-more mono" onClick={() => !selected && onSelect()} title={agents.slice(ROW_AGENTS).map((a) => `@${a.bare ?? a.name.split("@")[0]}`).join(", ")}>
              +{more}
            </button>
          )}
        </span>
        <span className="chip mono mesh-runtime" title="The runtime new agents here use, unless you choose another. To change it, open the row.">
          {repo.default_harness ?? "claude"}
        </span>
        <button type="button" className="btn ghost sm mesh-add-agent" onClick={() => setNamingNew(true)} disabled={namingNew} title="Start an agent in this repository">
          <Icon name="plus" size={14} /> agent
        </button>
        <button type="button" className="ib" aria-haspopup="menu" aria-expanded={menuOpen} onClick={(e) => openMenu(e.currentTarget)} title={`More for ${name}`} aria-label={`more for ${name}`}>
          <Icon name="more" size={16} />
        </button>
      </div>

      <SessionMenu open={menuOpen} onClose={closeMenu} anchor={menuAt}>
        <div className="menu-head">
          <span>{name}</span>
          <span className="mono-meta">{node ? `${repo.path} · on ${node}` : repo.path}</span>
        </div>
        <MenuGroup label="Repository">
          {!node && (
            <MenuRow
              label={skillsOpen ? "Hide skills and commands" : "Skills and commands"}
              hint="This repo's skills and commands (.claude/*.md). Saving reloads its running agents."
              onClick={() => {
                setSkillsOpen((v) => !v);
                setMenuOpen(false);
              }}
            />
          )}
          <MenuRow
            label="Export…"
            hint="Write this repo with its sessions, memory, and names to one file (docs/BUNDLES.md)"
            onClick={() => {
              setExportOpen(true);
              setMenuOpen(false);
            }}
          />
          {repo.worktree && (
            <MenuRow
              label="Remove worktree…"
              hint="Deletes this worktree's folder and forgets it. Its branch is kept."
              onClick={() => {
                setRemoveErr(null);
                setConfirmRemove(true);
                setMenuOpen(false);
              }}
            />
          )}
          <MenuRow
            label="Forget…"
            hint={`Removes it from ${node ? `${node}'s` : "this node's"} registry only. Sessions on disk are kept.`}
            onClick={() => {
              setConfirmForget(true);
              setMenuOpen(false);
            }}
          />
        </MenuGroup>
      </SessionMenu>

      {selected && (
        <div className="mesh-repo-detail">
          <div className="mesh-repo-settings">
            {renaming ? (
              <form
                className="mesh-form-row"
                onSubmit={(e) => {
                  e.preventDefault();
                  void rename();
                }}
              >
                <span className="mono-meta">#</span>
                <input
                  className="mono mesh-handle-input"
                  value={handleDraft}
                  onChange={(e) => setHandleDraft(e.target.value)}
                  autoFocus
                  spellCheck={false}
                  aria-label="repo handle"
                  onKeyDown={(e) => e.key === "Escape" && setRenaming(false)}
                />
                <button type="submit" className="btn sm" disabled={renameBusy}>
                  {renameBusy ? "…" : "rename"}
                </button>
              </form>
            ) : (
              <button
                type="button"
                className="chip mono"
                onClick={() => {
                  setHandleDraft(repo.handle ?? "");
                  setRenaming(true);
                }}
                title="The repo handle: agents here are addressed as name@handle, and #handle is the repo's channel. To rename it, stop its agents first, then click."
              >
                #{repo.handle ?? "?"}
              </button>
            )}
            <span className="mono-meta">
              {repo.sessions} session{repo.sessions === 1 ? "" : "s"} · <span className={live > 0 ? "mesh-live" : undefined}>{live} live</span>
            </span>
            <label className="mesh-check">
              <input type="checkbox" checked={repo.skip_permissions} disabled={skipBusy} onChange={(e) => void toggleSkip(e.target.checked)} />
              skip permissions
            </label>
            <span className="mesh-hint">agents here run without permission prompts</span>
            <label className="mesh-check" title="The runtime new agents in this repo use, unless you choose another when you start one">
              runtime
              <select value={repo.default_harness ?? ""} disabled={harnessBusy} onChange={(e) => void changeHarness(e.target.value)} aria-label="default runtime">
                <option value="">claude (node default)</option>
                <RuntimeOptions here={!node} />
              </select>
            </label>
            {!node && repo.meshes && <ExposureChips repo={repo} onChanged={onChanged} />}
          </div>
          {children}
        </div>
      )}

      {namingNew && (
        <div className="mesh-repo-extra">
          <StartDialog
            node={nodeName}
            self={self}
            repo={{ path: repo.path, handle: repo.handle }}
            onStart={(choice) => {
              setNamingNew(false);
              onNewSession(repo.path, choice);
            }}
            onCancel={() => setNamingNew(false)}
          />
        </div>
      )}

      {skillsOpen && (
        <div className="mesh-repo-extra">
          <SkillsSection repos={[repo]} />
        </div>
      )}

      {exportOpen && (
        <div className="mesh-repo-extra">
          <ExportPanel path={repo.path} node={node} onClose={() => setExportOpen(false)} />
        </div>
      )}

      {confirmRemove && (
        <div className="mesh-repo-extra mesh-form-row">
          <span className="mesh-hint">
            {removeErr ?? `Removing deletes the folder ${repo.path} and forgets it. Its branch stays in the repository. A worktree with uncommitted changes or running agents is kept.`}
          </span>
          <span className="spacer" />
          <button type="button" className="btn ghost sm" onClick={() => setConfirmRemove(false)}>
            cancel
          </button>
          <button
            type="button"
            className="btn danger sm"
            disabled={removing}
            onClick={async () => {
              setRemoving(true);
              setRemoveErr(null);
              try {
                await api.worktreeRemove(repo.path, node);
                setConfirmRemove(false);
                onChanged();
              } catch (e) {
                setRemoveErr(e instanceof Error ? e.message : String(e));
              } finally {
                setRemoving(false);
              }
            }}
          >
            {removing ? "removing…" : "remove"}
          </button>
        </div>
      )}

      {confirmForget && (
        <div className="mesh-repo-extra mesh-form-row">
          <span className="mesh-hint">
            Forgetting removes {name} from {node ? `${node}'s` : "this node's"} registry only. Sessions on disk are kept.
          </span>
          <span className="spacer" />
          <button type="button" className="btn ghost sm" onClick={() => setConfirmForget(false)}>
            cancel
          </button>
          <button type="button" className="btn danger sm" disabled={forgetting} onClick={() => void forget()}>
            {forgetting ? "forgetting…" : "forget"}
          </button>
        </div>
      )}
    </div>
  );
}

export type MeshDialog = "add" | "import" | null;

function RepositoriesSection({
  reposPoll,
  meshPoll,
  dialog,
  onDialog,
}: {
  reposPoll: Poll<Repo[]>;
  meshPoll: Poll<{ nodes: MeshRepoNode[] }>;
  dialog: MeshDialog;
  onDialog: (d: MeshDialog) => void;
}) {
  const navigate = useNavigate();
  const trust = useTrustedStart();
  const nodes = meshPoll.data?.nodes ?? [];
  const versions = useMeshVersions();

  // Selection is node-qualified: two nodes can hold the same path.
  const [selKey, setSelKey] = useState<string | null>(null);
  const [sessions, setSessions] = useState<SessionInfo[] | null>(null);
  const [sessionsError, setSessionsError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  // Which node groups are open — remembered per browser, so the list
  // comes back the way it was left (default: this node open, peers shut).
  const OPEN_KEY = "aspen.mesh.openNodes";
  const [openNodes, setOpenNodes] = useState<Record<string, boolean>>(() => {
    try {
      const raw = localStorage.getItem(scoped(OPEN_KEY));
      return raw ? (JSON.parse(raw) as Record<string, boolean>) : {};
    } catch {
      return {};
    }
  });
  useEffect(() => {
    try {
      localStorage.setItem(scoped(OPEN_KEY), JSON.stringify(openNodes));
    } catch {
      /* storage unavailable */
    }
  }, [openNodes]);
  const [discovering, setDiscovering] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const q = filter.trim().toLowerCase();
  const matches = (path: string) => q === "" || path.toLowerCase().includes(q);

  const key = (node: string, path: string) => `${node}\u0000${path}`;
  const selected = selKey ? { node: selKey.split("\u0000")[0], path: selKey.split("\u0000")[1] } : null;
  // A link into one repo (`?node=&repo=`, from a session's repo menu):
  // its node opens and the repo is selected, once.
  const [params] = useSearchParams();
  useEffect(() => {
    const n = params.get("node");
    const r = params.get("repo");
    if (!n || !r) return;
    setOpenNodes((o) => ({ ...o, [n]: true }));
    setSelKey(key(n, r));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Load the selected repo's sessions (from its owning node) on change,
  // and again after a row verb changed what the node knows about them.
  const [sessionsGen, setSessionsGen] = useState(0);
  const reloadSessions = () => setSessionsGen((g) => g + 1);
  useEffect(() => {
    if (!selected) {
      setSessions(null);
      setSessionsError(null);
      return;
    }
    let disposed = false;
    if (sessionsGen === 0) setSessions(null);
    setSessionsError(null);
    const selfNode = nodes.find((n) => n.self)?.node;
    const remote = selected.node !== selfNode ? selected.node : undefined;
    api
      .sessions(selected.path, remote)
      .then((list) => {
        if (disposed) return;
        // A transcript with no turn is nothing yet — unless a name is on
        // it (a branch waiting for its first turn), which the row says.
        setSessions(
          list.filter((s) => s.user_messages > 0 || s.agent).sort((a, b) => b.modified - a.modified),
        );
      })
      .catch((e: unknown) => {
        if (disposed) return;
        setSessions([]);
        setSessionsError(errText(e));
      });
    return () => {
      disposed = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selKey, sessionsGen]);

  const selfNode = nodes.find((n) => n.self)?.node;
  const isSelf = (node: string) => node === selfNode;

  // After starting, resuming or reviving from here: open the session, or
  // stay on this page (assembling several from one repo). Remembered per
  // browser.
  const STAY_KEY = "aspen.mesh.stayHere";
  const [stayHere, setStayHere] = useState<boolean>(() => {
    try {
      return localStorage.getItem(scoped(STAY_KEY)) === "1";
    } catch {
      return false;
    }
  });
  useEffect(() => {
    try {
      localStorage.setItem(scoped(STAY_KEY), stayHere ? "1" : "0");
    } catch {
      /* storage unavailable */
    }
  }, [stayHere]);
  const [started, setStarted] = useState<string[]>([]);
  const [justAdded, setJustAdded] = useState<{ node: string; path: string } | null>(null);
  function afterStart(agentName: string) {
    if (!stayHere) {
      navigate(`/session/${encodeURIComponent(agentName)}`);
      return;
    }
    setStarted((l) => [agentName, ...l.filter((x) => x !== agentName)].slice(0, 8));
    reloadSessions();
    void meshPoll.refresh();
  }

  async function newSession(node: string, repo: string, c: StartChoice) {
    setActionError(null);
    try {
      const agent = await trust.start({
        repo,
        node: isSelf(node) ? undefined : node,
        ...startFields(c),
      });
      if (agent === null) return; // operator declined the trust review
      afterStart(agent.name);
    } catch (e) {
      setActionError(errText(e));
    }
  }

  async function resumeSession(node: string, repo: string, s: SessionInfo, name: string) {
    setActionError(null);
    try {
      const agent = await trust.start({
        name,
        repo,
        resume: s.session_id,
        ...(s.harness ? { harness: s.harness } : {}),
        node: isSelf(node) ? undefined : node,
        // mcc register carry-over: name → title, args ride, skip maps to us.
        title: s.mcc_name ?? undefined,
        extra_args: s.mcc_args ?? undefined,
        skip_permissions: s.mcc_skip ? true : undefined,
      });
      if (agent === null) return;
      afterStart(agent.name);
    } catch (e) {
      setActionError(errText(e));
    }
  }

  async function reviveAgent(addr: string) {
    setActionError(null);
    try {
      await api.revive(addr);
      afterStart(addr);
    } catch (e) {
      setActionError(errText(e));
    }
  }

  /** Move a name (bare, this repo) onto a transcript: it relaunches on a
   *  branch of it; where it was is kept as an earlier point. */
  async function moveNameHere(node: string, bare: string, s: SessionInfo) {
    setActionError(null);
    const key = sessions?.find((x) => x.agent && x.agent.split("@")[0] === bare)?.agent ?? bare;
    const addr = isSelf(node) ? key : `${key}@${node}`;
    try {
      const agent = await api.moveTo(addr, s.session_id);
      afterStart(agent.name);
    } catch (e) {
      setActionError(errText(e));
    }
  }

  async function keepTranscript(addr: string, othersGet: OthersGet) {
    setActionError(null);
    try {
      await api.keepTranscript(addr, othersGet);
      reloadSessions();
    } catch (e) {
      setActionError(errText(e));
    }
  }

  async function ignoreBranch(node: string, s: SessionInfo) {
    if (!s.adoption_id) return;
    setActionError(null);
    try {
      await api.resolveAdoption(s.adoption_id, "ignore", undefined, isSelf(node) ? undefined : node);
      reloadSessions();
    } catch (e) {
      setActionError(errText(e));
    }
  }

  async function forgetEarlier(node: string, s: SessionInfo) {
    if (!s.agent || !s.bookmark_id) return;
    setActionError(null);
    try {
      await api.deleteBookmark(isSelf(node) ? s.agent : `${s.agent}@${node}`, s.bookmark_id);
      reloadSessions();
    } catch (e) {
      setActionError(errText(e));
    }
  }

  async function discover(node: string) {
    setActionError(null);
    setDiscovering(node);
    try {
      await api.discoverRepos(isSelf(node) ? undefined : node);
      await meshPoll.refresh();
    } catch (e) {
      setActionError(errText(e));
    } finally {
      setDiscovering(null);
    }
  }

  function refresh() {
    void meshPoll.refresh();
    void reposPoll.refresh();
  }

  const meshed = nodes.length > 1;

  // Each repo row names its agents: busy first, then idle, then stopped.
  // A local agent carries its repo's path; a remote one, the repo's
  // handle in its address (`name@handle@node`).
  const { agents } = useAppData();
  const rank = (a: Agent) => (!a.live ? 2 : a.turn_state === "busy" ? 0 : 1);
  function agentsIn(node: string, r: Repo): Agent[] {
    return agents
      .filter((a) => a.node === node && (a.repo ? samePath(a.repo, r.path) : r.handle != null && (a.address ?? a.name).split("@")[1] === r.handle))
      .sort((x, y) => rank(x) - rank(y) || (y.last_active ?? 0) - (x.last_active ?? 0));
  }

  return (
    <div className="mesh-list">
      {trust.dialog}
      <ErrorBar error={meshPoll.error ? `repos: ${meshPoll.error}` : null} />
      <ErrorBar error={actionError} />

      {dialog === "add" && (
        <Modal title="Add repository" onClose={() => onDialog(null)}>
          <AddRepoForm
            onCancel={() => onDialog(null)}
            onAdded={(node, path) => {
              onDialog(null);
              refresh();
              // Then start an agent there (B-4): its node opens and its start
              // dialog with it, once the list has it.
              setOpenNodes((o) => ({ ...o, [node]: true }));
              setJustAdded({ node, path });
            }}
          />
        </Modal>
      )}
      {dialog === "import" && (
        <Modal title="Import a repository" onClose={() => onDialog(null)}>
          <ImportBody onDone={refresh} onClose={() => onDialog(null)} />
        </Modal>
      )}

      <div className="mesh-toolbar">
        <HeadFilter value={filter} onChange={setFilter} placeholder="Filter repositories across all nodes" />
        <label className="mesh-switch" title="When on, you stay on this page after you start or resume an agent, so you can start several. When off, the agent opens.">
          <input type="checkbox" role="switch" checked={stayHere} onChange={(e) => setStayHere(e.target.checked)} />
          stay here after starting an agent
        </label>
        {started.length > 0 && (
          <span className="mono-meta mesh-started">
            started:
            {started.map((a) => (
              <button key={a} type="button" className="link mono" onClick={() => navigate(`/session/${encodeURIComponent(a)}`)} title="Open it">@{a.split("@")[0]}</button>
            ))}
            <button type="button" className="ib" onClick={() => setStarted([])} aria-label="Clear the started list" title="Clear the started list">
              <Icon name="x" size={14} />
            </button>
          </span>
        )}
      </div>

      {!meshPoll.data && !meshPoll.error && <span className="mono-meta">loading repositories…</span>}

      {nodes.map((n) => {
        // A single (local) node stays flat — no section chrome. With peers,
        // each node gets a collapsible header; remote sections start closed
        // so a large remote registry doesn't bury the local one.
        const visible = n.repos.filter((r) => matches(r.path));
        // A live filter opens every section so hits are never hidden.
        const open = q !== "" ? true : meshed ? (openNodes[n.node] ?? n.self) : true;
        if (q !== "" && visible.length === 0) return null;
        const body = (
          <div className="mesh-node-card">
            {visible.length === 0 ? (
              <Empty mark="◦">
                {n.reachable
                  ? "No repositories on this node yet. To find some, use discover, or use Add repository."
                  : "This node is unreachable. Its repositories show again when the connection returns."}
              </Empty>
            ) : (
              visible.map((r) => {
                const k = key(n.node, r.path);
                return (
                  <RepoStrip
                      key={k}
                      repo={r}
                      node={n.self ? undefined : n.node}
                      selected={selKey === k}
                      onSelect={() => setSelKey(selKey === k ? null : k)}
                      onChanged={refresh}
                      onForgotten={() => {
                        refresh();
                        if (selKey === k) setSelKey(null);
                      }}
                      onNewSession={(repo, c) => void newSession(n.node, repo, c)}
                      onError={setActionError}
                      nodeName={n.node}
                      self={n.self}
                      autoStart={justAdded?.node === n.node && samePath(justAdded.path, r.path)}
                      onAutoStarted={() => setJustAdded(null)}
                      agents={agentsIn(n.node, r)}
                    >
                      <div className="mesh-repo-sessions">
                        {sessionsError && <ErrorBar error={`sessions: ${sessionsError}`} />}
                        {sessions === null && !sessionsError && (
                          <span className="mono-meta">loading…</span>
                        )}
                        {sessions !== null && sessions.length === 0 && !sessionsError && (
                          <Empty mark="—">No prior sessions in this repository.</Empty>
                        )}
                        {sessions && sessions.length > 0 && (
                          <SessionList
                            sessions={sessions}
                            v={{
                              node: n.node,
                              isSelf,
                              names: [...new Set(sessions.filter((x) => x.agent).map((x) => x.agent!.split("@")[0]))],
                              onResumeNew: (sess, name) => void resumeSession(n.node, r.path, sess, name),
                              onOpen: (addr) => navigate(`/session/${encodeURIComponent(addr)}`),
                              onPreview: (sess) => navigate(`/preview?repo=${encodeURIComponent(r.path)}&session=${encodeURIComponent(sess.session_id)}${sess.harness ? `&harness=${encodeURIComponent(sess.harness)}` : ""}${isSelf(n.node) ? "" : `&node=${encodeURIComponent(n.node)}`}`),
                              onRevive: (addr) => void reviveAgent(addr),
                              onMove: (agentKey, sess) => void moveNameHere(n.node, agentKey, sess),
                              onKeep: (addr, g) => void keepTranscript(addr, g),
                              onIgnore: (sess) => void ignoreBranch(n.node, sess),
                              onForget: (sess) => void forgetEarlier(n.node, sess),
                            }}
                          />
                        )}
                      </div>
                  </RepoStrip>
                );
              })
            )}
          </div>
        );

        if (!meshed) return <div key={n.node}>{body}</div>;
        return (
          <section key={n.node} className="mesh-node">
            <div className="mesh-node-head">
              <button type="button" className="mesh-node-toggle" onClick={() => setOpenNodes((o) => ({ ...o, [n.node]: !open }))} aria-expanded={open}>
                <Icon name={open ? "down" : "right"} size={14} className="mesh-chev" />
                <span className="mesh-node-name mono">{n.node}</span>
                <span className="chip mono">{n.self ? "this node" : "peer"}</span>
                {versionLabel(versions[n.node]) && (
                  <span
                    className="mono-meta"
                    style={{ color: versions[n.node]?.available || versions[n.node]?.skew ? "var(--sig-normal)" : undefined }}
                    title="aspen version this node runs"
                  >
                    {versionLabel(versions[n.node])}
                  </span>
                )}
                {!n.reachable && (
                  <span className="chip mono" style={{ color: "var(--sig-gate)" }}>
                    unreachable
                  </span>
                )}
                <span className="mono-meta">
                  {q !== "" && visible.length !== n.repos.length
                    ? `${visible.length} of ${n.repos.length}`
                    : `${n.repos.length} repo${n.repos.length === 1 ? "" : "s"}`}
                </span>
              </button>
              <span className="spacer" />
              {n.reachable && (
                <button
                  type="button"
                  className="btn ghost sm"
                  disabled={discovering === n.node}
                  onClick={() => void discover(n.node)}
                  title={
                    n.self
                      ? "find repos from this machine's Claude Code sessions"
                      : `find repos from ${n.node}'s Claude Code sessions; they register on ${n.node}`
                  }
                >
                  {discovering === n.node ? "discovering…" : "discover"}
                </button>
              )}
            </div>
            {open && body}
          </section>
        );
      })}
    </div>
  );
}
// ── Skills section ─────────────────────────────────────────────────────────

interface EntryListProps {
  heading: string;
  entries: SkillEntry[];
  selectedRel: string | null;
  onSelect: (entry: SkillEntry) => void;
}

function EntryList({ heading, entries, selectedRel, onSelect }: EntryListProps) {
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 4, marginBottom: 12 }}>
      <div className="label" style={{ marginBottom: 4 }}>
        {heading}
      </div>
      {entries.length === 0 && <span className="mono-meta">none</span>}
      {entries.map((e) => {
        const active = e.rel === selectedRel;
        return (
          <button
            key={e.rel}
            type="button"
            className="strip flat"
            onClick={() => onSelect(e)}
            title={e.rel}
            style={{
              display: "flex",
              alignItems: "center",
              gap: 8,
              padding: "8px 10px",
              cursor: "pointer",
              textAlign: "left",
              border: "none",
              background: active ? "var(--bg-strip-2)" : undefined,
              boxShadow: active ? "inset 2px 0 0 var(--sig-normal)" : undefined,
            }}
          >
            <span className="mono" style={{ fontWeight: 500, color: "var(--text-hi)" }}>
              {e.name}
            </span>
            <span style={{ flex: 1 }} />
            {e.description && (
              <span
                className="mono-meta"
                style={{
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                  maxWidth: 180,
                }}
              >
                {e.description}
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
}

function SkillsSection({ repos }: { repos: Repo[] }) {
  const repoOptions = useMemo(() => repos.map((r) => r.path).sort(), [repos]);

  const [repo, setRepo] = useState<string>(loadLastRepo);

  const [entries, setEntries] = useState<SkillEntry[] | null>(null);
  const [listError, setListError] = useState<string | null>(null);

  const [selected, setSelected] = useState<SkillEntry | null>(null);
  const [content, setContent] = useState<string>("");
  const [savedContent, setSavedContent] = useState<string>("");
  const [loadError, setLoadError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saveNote, setSaveNote] = useState<string | null>(null);

  const [deleting, setDeleting] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [creating, setCreating] = useState(false);
  const [creatingKind, setCreatingKind] = useState<"skill" | "command" | null>(null);

  // Inline discard-guard: the deferred action runs only if the operator OKs it.
  const [pendingDiscard, setPendingDiscard] = useState<(() => void) | null>(null);

  const dirty = selected !== null && content !== savedContent;

  const refreshList = useCallback(async (repoPath: string): Promise<SkillEntry[]> => {
    const list = await api.repoSkills(repoPath);
    setEntries(list);
    setListError(null);
    return list;
  }, []);

  // (Re)load the listing whenever the chosen repo changes.
  useEffect(() => {
    if (!repo) {
      setEntries(null);
      setListError(null);
      return;
    }
    let disposed = false;
    setEntries(null);
    api
      .repoSkills(repo)
      .then((list) => {
        if (disposed) return;
        setEntries(list);
        setListError(null);
      })
      .catch((e: unknown) => {
        if (disposed) return;
        setEntries([]);
        setListError(errText(e));
      });
    return () => {
      disposed = true;
    };
  }, [repo]);

  /** Run `action` now, or stage it behind a discard-confirm when dirty. */
  function guard(action: () => void) {
    if (dirty) {
      setPendingDiscard(() => action);
      return;
    }
    action();
  }

  function chooseRepo(path: string) {
    const trimmed = path.trim();
    if (!trimmed || trimmed === repo) return;
    guard(() => {
      setRepo(trimmed);
      saveLastRepo(trimmed);
      setSelected(null);
      setContent("");
      setSavedContent("");
      setLoadError(null);
      setSaveError(null);
      setSaveNote(null);
      setConfirmDelete(false);
      setCreatingKind(null);
    });
  }

  async function loadEntry(entry: SkillEntry) {
    setSelected(entry);
    setContent("");
    setSavedContent("");
    setLoadError(null);
    setSaveError(null);
    setSaveNote(null);
    setConfirmDelete(false);
    setCreatingKind(null);
    setLoading(true);
    try {
      const { content: text } = await api.readSkill(repo, entry.rel);
      setContent(text);
      setSavedContent(text);
    } catch (e) {
      setLoadError(errText(e));
    } finally {
      setLoading(false);
    }
  }

  function select(entry: SkillEntry) {
    if (entry.rel === selected?.rel) return;
    guard(() => void loadEntry(entry));
  }

  async function save() {
    if (!selected || !dirty || saving) return;
    setSaving(true);
    setSaveError(null);
    setSaveNote(null);
    try {
      const res = await api.writeSkill(repo, selected.rel, content, true);
      setSavedContent(content);
      setSaveNote(
        `saved · reloaded ${res.reloaded_sessions} running agent${res.reloaded_sessions === 1 ? "" : "s"}`,
      );
      // Descriptions may have changed; refresh the listing quietly.
      void refreshList(repo).catch(() => {});
    } catch (e) {
      setSaveError(`save: ${errText(e)}`);
    } finally {
      setSaving(false);
    }
  }

  async function remove() {
    if (!selected || deleting) return;
    setDeleting(true);
    setSaveError(null);
    setSaveNote(null);
    try {
      await api.deleteSkill(repo, selected.rel);
      setSelected(null);
      setContent("");
      setSavedContent("");
      setConfirmDelete(false);
      await refreshList(repo).catch((e: unknown) => setListError(errText(e)));
    } catch (e) {
      setSaveError(`delete: ${errText(e)}`);
    } finally {
      setDeleting(false);
    }
  }

  async function create(kind: "skill" | "command", rawName: string) {
    if (creating) return;
    const name = rawName.trim().replace(/\s+/g, "-");
    if (!name) return;
    const rel =
      kind === "skill" ? `.claude/skills/${name}/SKILL.md` : `.claude/commands/${name}.md`;
    const body = kind === "skill" ? skillTemplate(name) : commandTemplate(name);
    setCreating(true);
    setCreatingKind(null);
    setSaveError(null);
    setSaveNote(null);
    try {
      const res = await api.writeSkill(repo, rel, body, true);
      const list = await refreshList(repo);
      const entry =
        list.find((e) => e.rel === rel) ?? { name, rel, kind, description: null };
      setSelected(entry);
      setContent(body);
      setSavedContent(body);
      setLoadError(null);
      setConfirmDelete(false);
      setSaveNote(
        `created · reloaded ${res.reloaded_sessions} running agent${res.reloaded_sessions === 1 ? "" : "s"}`,
      );
    } catch (e) {
      setSaveError(`create: ${errText(e)}`);
    } finally {
      setCreating(false);
    }
  }

  function startCreate(kind: "skill" | "command") {
    guard(() => setCreatingKind(kind));
  }

  const skills = (entries ?? []).filter((e) => e.kind === "skill");
  const commands = (entries ?? []).filter((e) => e.kind === "command");

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      <div
        className="strip flat"
        style={{ display: "flex", alignItems: "center", gap: 10, padding: 12, flexWrap: "wrap" }}
      >
        <span className="label">repo</span>
        <select
          className="mono"
          value={repoOptions.includes(repo) ? repo : ""}
          onChange={(e) => chooseRepo(e.target.value)}
          style={{ minWidth: 260 }}
        >
          <option value="">— pick a remembered repo —</option>
          {repoOptions.map((r) => (
            <option key={r} value={r}>
              {r}
            </option>
          ))}
        </select>
        {repo && !repoOptions.includes(repo) && (
          <span className="mono-meta">using {repo}</span>
        )}
      </div>

      {pendingDiscard && (
        <div className="error-bar" style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <span style={{ flex: 1 }}>Discard unsaved changes?</span>
          <button
            type="button"
            className="btn danger sm"
            onClick={() => {
              const run = pendingDiscard;
              setPendingDiscard(null);
              run();
            }}
          >
            discard
          </button>
          <button
            type="button"
            className="btn ghost sm"
            onClick={() => setPendingDiscard(null)}
          >
            keep editing
          </button>
        </div>
      )}

      <ErrorBar error={listError ? `skills: ${listError}` : null} />

      {!repo ? (
        <Empty mark="◦">Pick a repo above to browse its skills and commands.</Empty>
      ) : (
        <div
          style={{
            display: "grid",
            gap: 20,
            gridTemplateColumns: "minmax(260px, 1fr) minmax(360px, 1.6fr)",
            alignItems: "start",
          }}
        >
          {/* listing */}
          <section>
            <div style={{ display: "flex", gap: 8, marginBottom: 12, flexWrap: "wrap" }}>
              <button
                type="button"
                className="btn sm"
                disabled={creating}
                onClick={() => startCreate("skill")}
              >
                + skill
              </button>
              <button
                type="button"
                className="btn sm"
                disabled={creating}
                onClick={() => startCreate("command")}
              >
                + command
              </button>
            </div>

            {creatingKind && (
              <div style={{ marginBottom: 12 }}>
                <NameComposer
                  label={`new ${creatingKind} name (lowercase, dashes ok)`}
                  initial=""
                  submitLabel="create"
                  onSubmit={(name) => void create(creatingKind, name)}
                  onCancel={() => setCreatingKind(null)}
                />
              </div>
            )}

            {entries === null && !listError && <span className="mono-meta">loading…</span>}
            {entries !== null && entries.length === 0 && !listError && (
              <Empty mark="—">
                No skills or commands yet. To make one, use <span className="mono">+ skill</span> or <span className="mono">+ command</span>.
              </Empty>
            )}
            {entries !== null && entries.length > 0 && (
              <>
                <EntryList
                  heading="skills"
                  entries={skills}
                  selectedRel={selected?.rel ?? null}
                  onSelect={select}
                />
                <EntryList
                  heading="commands"
                  entries={commands}
                  selectedRel={selected?.rel ?? null}
                  onSelect={select}
                />
              </>
            )}
          </section>

          {/* editor */}
          <section>
            {!selected ? (
              <Empty mark="◦">Select an entry to edit it.</Empty>
            ) : (
              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                  <span className="mono" style={{ color: "var(--text-mid)" }} title={selected.rel}>
                    {selected.rel}
                  </span>
                  {dirty && <span className="chip">unsaved</span>}
                </div>
                {loadError && <ErrorBar error={`read: ${loadError}`} />}
                <textarea
                  className="mono"
                  value={content}
                  onChange={(e) => setContent(e.target.value)}
                  disabled={loading || loadError !== null}
                  placeholder={loading ? "loading…" : ""}
                  spellCheck={false}
                  rows={22}
                  style={{ width: "100%", minHeight: 360 }}
                />
                <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                  <button
                    type="button"
                    className="btn primary sm"
                    onClick={() => void save()}
                    disabled={!dirty || saving || loading || loadError !== null}
                  >
                    {saving ? "saving…" : "save + reload"}
                  </button>
                  {!confirmDelete ? (
                    <button
                      type="button"
                      className="btn ghost sm"
                      disabled={deleting}
                      onClick={() => setConfirmDelete(true)}
                    >
                      delete…
                    </button>
                  ) : (
                    <>
                      <button
                        type="button"
                        className="btn danger sm"
                        disabled={deleting}
                        onClick={() => void remove()}
                      >
                        {deleting ? "deleting…" : "really delete"}
                      </button>
                      <button
                        type="button"
                        className="btn ghost sm"
                        onClick={() => setConfirmDelete(false)}
                      >
                        cancel
                      </button>
                    </>
                  )}
                  <span style={{ flex: 1 }} />
                  {saveError && (
                    <span className="micro" style={{ color: "var(--sig-gate)" }}>
                      {saveError}
                    </span>
                  )}
                  {saveNote && (
                    <span className="micro" style={{ color: "var(--live)" }}>
                      {saveNote}
                    </span>
                  )}
                </div>
              </div>
            )}
          </section>
        </div>
      )}
    </div>
  );
}

// ── Mesh list and setup ────────────────────────────────────────────────────

function humanEndpoint(ep: string): string {
  if (ep === "operator") return operatorLabel();
  if (ep.startsWith("agent:")) return `@${ep.slice(6)}`;
  if (ep.startsWith("repo:")) return `#${ep.slice(5)}`;
  if (ep.startsWith("node:")) return `node ${ep.slice(5)}`;
  return ep;
}

/** Declared links, as a list (the map draws them). */
/** Replicas of peers' sessions held on this node (REPLICATION.md). */
function ReplicasSection() {
  const poll = usePoll(api.replicas, 10000);
  const nav = useNavigate();
  const rows = poll.data ?? [];
  if (rows.length === 0) return null;
  const byNode = new Map<string, typeof rows>();
  for (const r of rows) byNode.set(r.node, [...(byNode.get(r.node) ?? []), r]);
  return (
    <div className="mesh-card">
      <h2 className="mesh-card-title">
        Replicas held here <span className="tab-count mono">{rows.length}</span>
      </h2>
      <p className="mesh-form-help">
        Transcripts that peers copy to this node as they change. You can read them while their node is down, and you can start a copy of the agent here from one.
      </p>
      {[...byNode.entries()].map(([node, rs]) => (
        <div key={node} style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <span className="mono-meta">from {node}</span>
          {rs.map((r) => (
            <div key={`${r.node}:${r.agent}`} style={{ display: "flex", alignItems: "center", gap: 10, padding: "3px 0 3px 12px" }}>
              <button type="button" className="mono" onClick={() => nav(`/session/${encodeURIComponent(`${r.agent}@${r.node}`)}`)} style={{ color: "var(--text-hi)", background: "none", border: 0, padding: 0, cursor: "pointer", textDecoration: "underline dotted" }}>
                @{r.agent}
              </button>
              {r.title && <span style={{ color: "var(--text-mid)" }}>{r.title}</span>}
              <span className="mono-meta">{Math.round(r.bytes / 1024)} KB · {r.files} files · {relTime(r.as_of)} ago</span>
              {!r.has_transcript && <span className="mono-meta">(no main transcript yet)</span>}
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}

function LinksSection() {
  const poll = usePoll(api.links, 5000);
  const links = poll.data ?? [];
  const [err, setErr] = useState<string | null>(null);
  if (links.length === 0) return null;
  return (
    <div className="mesh-card">
      <h2 className="mesh-card-title">
        Links <span className="tab-count mono">{links.length}</span>
      </h2>
      <p className="mesh-form-help">
        Links you declared. The agents on the from side are told each link's purpose. To add a link, draw it on the map.
      </p>
      <ErrorBar error={err} />
      {links.map((l) => (
        <div key={l.id} style={{ display: "flex", alignItems: "center", gap: 10, padding: "4px 0" }}>
          <span className="mono" style={{ color: "var(--text-hi)" }}>{humanEndpoint(l.src)}</span>
          <span className="mono-meta">{l.two_way ? "↔" : "→"}</span>
          <span className="mono" style={{ color: "var(--text-hi)" }}>{humanEndpoint(l.dst)}</span>
          {l.purpose && <span style={{ color: "var(--text-mid)" }}>— {l.purpose}</span>}
          {l.urgency && <span className="chip mono">{l.urgency}</span>}
          <span style={{ flex: 1 }} />
          <button
            type="button"
            className="btn ghost sm"
            onClick={() => void api.deleteLink(l.id).then(poll.refresh).catch((e) => setErr(errText(e)))}
          >
            remove
          </button>
        </div>
      ))}
    </div>
  );
}

/** The Mesh page's List tab: repositories by node, editable in place;
 *  a repo's skills open as a drawer on its row. */
export default function MeshList({
  reposPoll,
  meshPoll,
  dialog,
  onDialog,
}: {
  reposPoll: Poll<Repo[]>;
  meshPoll: Poll<{ nodes: MeshRepoNode[] }>;
  dialog: MeshDialog;
  onDialog: (d: MeshDialog) => void;
}) {
  return (
    <div className="stage-body">
      <RepositoriesSection reposPoll={reposPoll} meshPoll={meshPoll} dialog={dialog} onDialog={onDialog} />
    </div>
  );
}

/** The Mesh page's Setup tab: membership, nodes and updates, runtime
 *  defaults, replicas, and declared links. */
export function MeshSetup() {
  return (
    <div className="stage-body mesh-setup">
      <MeshPanel />
      <ServicingPanel />
      <div className="mesh-setup-grid">
        <HarnessDefaults />
        <ReplicasSection />
        <LinksSection />
      </div>
    </div>
  );
}
