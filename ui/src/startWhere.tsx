// Where a new agent starts: a node, then a repo there, or another folder
// (made, and made a repository, when it isn't there yet). Shared by the
// new-agent dialog (sessionStart.tsx) and a project's "choose what to
// show" picker (w-c6af), so a project can start its first agent in a repo
// that doesn't exist yet.
import { useEffect, useMemo, useState } from "react";
import { api, type MeshRepoNode } from "./api";
import { PathPicker } from "./pathPicker";
import { useWorkspace, workspaceLine } from "./workspace";

export interface StartPlace {
  node: string;
  self: boolean;
  path: string;
  handle?: string | null;
}

const OTHER = "\u0000other";
/** The person's workspace, while the mesh doesn't list its node. */
const WORKSPACE = "\u0000workspace";

/** A folder name from a project's name: lower case, words joined by `-`. */
export function folderSlug(name: string): string {
  return name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 60);
}

/** Where a new folder named `name` would go on a node: beside most of the
 *  node's repos (their most common parent folder). Empty when the node has
 *  no repos to go by. */
export function suggestFolder(repos: { path: string }[], name: string): string {
  const slug = folderSlug(name);
  if (!slug || repos.length === 0) return "";
  const count = new Map<string, number>();
  for (const r of repos) {
    const i = Math.max(r.path.lastIndexOf("/"), r.path.lastIndexOf("\\"));
    if (i <= 0) continue;
    const parent = r.path.slice(0, i);
    count.set(parent, (count.get(parent) ?? 0) + 1);
  }
  const best = [...count.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))[0]?.[0];
  if (!best) return "";
  const sep = best.includes("\\") && !best.includes("/") ? "\\" : "/";
  const taken = new Set(repos.map((r) => r.path));
  let p = `${best}${sep}${slug}`;
  for (let n = 2; taken.has(p); n++) p = `${best}${sep}${slug}-${n}`;
  return p;
}

export function StartWhere({
  initNode,
  initRepo,
  newFolderName,
  pickTemplateRepo,
  onChange,
  onBrowsing,
}: {
  initNode?: string;
  initRepo?: string;
  /** A name for a new folder (a project's): offered beside the node's
   *  repos when "another folder" is chosen. */
  newFolderName?: string;
  /** A repo to choose once the node's repos are known (a template's). */
  pickTemplateRepo?: (n: MeshRepoNode) => string | undefined;
  onChange: (place: StartPlace | null) => void;
  /** The folder browser opened or closed (a dialog's Escape waits). */
  onBrowsing?: (open: boolean) => void;
}) {
  const [nodes, setNodes] = useState<MeshRepoNode[] | null>(null);
  const [node, setNode] = useState(initNode ?? "");
  const [repo, setRepo] = useState(initRepo ?? "");
  const [folder, setFolder] = useState("");
  const [gitInit, setGitInit] = useState(true);
  const [browse, setBrowseState] = useState(false);
  const setBrowse = (b: boolean) => {
    setBrowseState(b);
    onBrowsing?.(b);
  };
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const load = () =>
    api
      .meshRepos()
      .then((r) => {
        setNodes(r.nodes.filter((n) => n.self || n.reachable));
        setErr(null);
      })
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)));
  useEffect(() => {
    void load();
  }, []);
  // The person's workspace (an organization's console): offered while the
  // mesh doesn't list it, so while it is stopped or not made yet too.
  const ws = useWorkspace();
  const wsNode = ws?.workspace?.name;
  const wsListed = !!wsNode && !!nodes?.some((n) => n.node === wsNode);
  const offerWs = !!ws && !wsListed;
  const onWs = node === WORKSPACE;
  useEffect(() => {
    if (nodes?.length) {
      const self = nodes.find((n) => n.self)?.node ?? nodes[0]?.node ?? "";
      setNode((cur) => cur || self);
    } else if (offerWs && (nodes || err)) {
      // No machine is connected, so nothing answers: the workspace is it.
      setNode((cur) => cur || WORKSPACE);
    }
  }, [nodes, offerWs, err]);
  // Chosen and running: its node joins in a moment. Then it is a node like
  // any other.
  const wsUp = onWs && ws?.workspace?.state === "running";
  useEffect(() => {
    if (onWs && wsListed) setNode(wsNode!);
  }, [onWs, wsListed, wsNode]);
  useEffect(() => {
    if (!wsUp || wsListed) return;
    let live = true;
    let t = 0;
    const again = () => {
      void load().finally(() => {
        if (live) t = window.setTimeout(again, 2000);
      });
    };
    again();
    return () => {
      live = false;
      window.clearTimeout(t);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [wsUp, wsListed]);
  const here = nodes?.find((n) => n.node === node);
  useEffect(() => {
    if (!here || repo || !pickTemplateRepo) return;
    const fit = pickTemplateRepo(here);
    if (fit) setRepo(fit);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [here?.node, pickTemplateRepo]);
  const chosen = useMemo(() => here?.repos.find((r) => r.path === repo), [here, repo]);
  useEffect(() => {
    onChange(here && chosen ? { node: here.node, self: here.self, path: chosen.path, handle: chosen.handle } : null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [here?.node, chosen?.path]);
  // A node with no repos (a new workspace) starts with a folder in its home.
  const [home, setHome] = useState<{ node: string; path: string; sep: string } | null>(null);
  const bare = !!here && here.repos.length === 0;
  useEffect(() => {
    if (!here || !bare) return;
    setRepo((cur) => cur || OTHER);
    const at = here.node;
    api
      .fsList(here.self ? undefined : at)
      .then((l) => {
        const h = l.starts.find((s) => s.label === "home");
        if (h) setHome({ node: at, path: h.path, sep: l.sep ?? (h.path.includes("\\") ? "\\" : "/") });
      })
      .catch(() => {});
  }, [here?.node, bare]);
  const homeFolder = bare && home?.node === here?.node && home ? `${home.path}${home.sep}${folderSlug(newFolderName ?? "") || "work"}` : "";
  const suggestion = homeFolder || (here && newFolderName ? suggestFolder(here.repos, newFolderName) : "");
  useEffect(() => {
    if (repo === OTHER && homeFolder) setFolder((cur) => cur || homeFolder);
  }, [repo, homeFolder]);
  const addFolder = async () => {
    const p = folder.trim();
    if (!p || !here) return;
    setBusy("adding the folder…");
    setErr(null);
    try {
      const r = await api.addRepo(p, undefined, here.self ? undefined : here.node, { create: true, gitInit });
      await load();
      setRepo(r.path ?? p);
      setFolder("");
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  };
  return (
    <>
      <div className="start-row new-session-where">
        <label className="start-inline">
          <span className="label">node</span>
          <select
            value={node}
            onChange={(e) => {
              setNode(e.target.value);
              setRepo("");
              setFolder("");
              if (e.target.value === WORKSPACE && ws?.workspace?.state !== "running") ws?.start();
            }}
            aria-label="node"
          >
            {(nodes ?? []).map((n) => (
              <option key={n.node} value={n.node}>
                {n.node}
                {n.node === wsNode ? " · your workspace" : ""}
              </option>
            ))}
            {offerWs && (
              <option value={WORKSPACE}>
                your workspace · {ws.workspace?.state ?? "not made yet"}
              </option>
            )}
          </select>
        </label>
        {!onWs && (
        <label className="start-inline new-session-repo">
          <span className="label">in</span>
          <select
            value={repo}
            onChange={(e) => {
              setRepo(e.target.value);
              if (e.target.value === OTHER && !folder) setFolder(suggestion);
            }}
            aria-label="repository"
          >
            <option value="">choose a repo…</option>
            {(here?.repos ?? []).map((r) => (
              <option key={r.path} value={r.path}>
                #{r.handle ?? r.path.split(/[\\/]/).pop()} · {r.path}
              </option>
            ))}
            <option value={OTHER}>a new or other folder…</option>
          </select>
        </label>
        )}
      </div>
      {onWs && ws && (
        <div className="start-row" role="status">
          <span className="mono-meta">{wsUp ? `${wsNode} is running. Waiting for it to connect…` : workspaceLine(ws)}</span>
          {!wsUp && !ws.starting && ws.workspace?.state !== "starting" && (
            <button type="button" className="btn primary sm" onClick={ws.start}>Start workspace</button>
          )}
        </div>
      )}
      {onWs && ws?.error && <div className="error-text mono-meta">{ws.error}</div>}
      {repo === OTHER && here && (
        <form
          className="start-row"
          onSubmit={(e) => {
            e.preventDefault();
            void addFolder();
          }}
        >
          <input className="mono" value={folder} onChange={(e) => setFolder(e.target.value)} placeholder={`a folder on ${here.node} (made if it isn't there)`} autoFocus spellCheck={false} />
          <button type="button" className="btn ghost sm" onClick={() => setBrowse(true)}>browse…</button>
          <label className="start-inline" title="Runs git init in the folder unless it's already in a repository. A folder made here always gets its own.">
            <input type="checkbox" checked={gitInit} onChange={(e) => setGitInit(e.target.checked)} />
            <span>make it a git repository</span>
          </label>
          <button type="submit" className="btn sm" disabled={!folder.trim() || !!busy}>use it</button>
        </form>
      )}
      {busy && <div className="mono-meta">{busy}</div>}
      {err && !onWs && <div className="error-text mono-meta">{err}</div>}
      {!nodes && !err && !onWs && <div className="dim">loading…</div>}
      {browse && here && (
        <PathPicker
          node={here.self ? undefined : here.node}
          mode="dir"
          start={folder}
          title="A folder for the new agent"
          onPick={(p) => {
            setFolder(p);
            setBrowse(false);
          }}
          onClose={() => setBrowse(false)}
        />
      )}
    </>
  );
}
