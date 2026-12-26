// Agent pages inside their project (PROPOSALS-2026-12-H §H2). An agent's
// page is /project/<id>/agent/<name>, with its sub-pages under it; the old
// /session/<name> and /view/<name> routes redirect there when the agent
// is on a project, so every existing link (notices, push, bookmarks)
// still works and lands in the project.

import { useEffect, useState, type ReactNode } from "react";
import { Link, Navigate, useLocation, useNavigate, useParams } from "react-router-dom";
import { api, type Board } from "./api";
import { projectsOf } from "./boardOps";
import { setSelfNode } from "./agentAddr";

const enc = encodeURIComponent;

/** The project route of an agent, or its own route when `projectId` is absent. */
export function agentPath(name: string, projectId?: string | null): string {
  return projectId ? `/project/${enc(projectId)}/agent/${enc(name)}` : `/session/${enc(name)}`;
}

/** The project the current URL is in, if any: `/project/<id>…` or `/board/<id>…`. */
export function useProjectId(): string | null {
  const { id } = useParams();
  const loc = useLocation();
  return id && /^\/(?:project|board)\//.test(loc.pathname) ? id : null;
}

/** Where `name`'s pages live from here: under the project the URL is in
 *  (an agent page, or a pane on a project's desk), else its own route. */
export function useAgentBase(name: string): string {
  return agentPath(name, useProjectId());
}

/** The file viewer for `path` from an agent's pages. */
export function viewPath(base: string, name: string, path: string): string {
  return base.startsWith("/project/") ? `${base}/view?path=${enc(path)}` : `/view/${enc(name)}?path=${enc(path)}`;
}

/** The agent's Files page with the folder `dir` open. */
export function folderPath(base: string, dir: string): string {
  return `${base}/files?dir=${enc(dir)}`;
}

// ------------------------------------------------------------ homes

let cache: { at: number; boards: Promise<Board[]> } | null = null;

/** The boards, shared for a few seconds across redirects and trails. */
function boardsSoon(): Promise<Board[]> {
  const now = Date.now();
  if (!cache || now - cache.at > 5000) {
    // Membership compares full addresses, which needs this node's name;
    // on a first load the app may not have it yet.
    const node = api.node().then((n) => setSelfNode(n.node)).catch(() => {});
    cache = { at: now, boards: node.then(() => api.boards()).catch(() => [] as Board[]) };
  }
  return cache.boards;
}

/** The project `name` belongs to: undefined while loading, null for none. */
export function useHome(name: string): Board | null | undefined {
  const [home, setHome] = useState<Board | null | undefined>(undefined);
  useEffect(() => {
    let live = true;
    setHome(undefined);
    void boardsSoon().then((bs) => live && setHome(projectsOf(bs, name)[0] ?? null));
    return () => {
      live = false;
    };
  }, [name]);
  return home;
}

/** The project's name for a trail. */
function useBoardName(id: string | null): string | null {
  const [nm, setNm] = useState<string | null>(null);
  useEffect(() => {
    if (!id) return;
    let live = true;
    void boardsSoon().then((bs) => live && setNm(bs.find((b) => b.id === id)?.name ?? null));
    return () => {
      live = false;
    };
  }, [id]);
  return id ? nm : null;
}

/** When `missing`, ask whether the agent moved away from this address, and
 *  if so go to the same page at its new one. Old links keep working. */
export function useMovedRedirect(name: string, missing: boolean) {
  const nav = useNavigate();
  const loc = useLocation();
  useEffect(() => {
    if (!missing || !name) return;
    let live = true;
    api
      .agentMoved(name)
      .then(({ to }) => {
        if (!live || !to) return;
        const path = loc.pathname.replace(/^\/project\/[^/]+\/agent\//, "/session/");
        const [, kind, , ...rest] = path.split("/");
        nav(`/${[kind, enc(to), ...rest].join("/")}${loc.search}${loc.hash}`, { replace: true });
      })
      .catch(() => {}); // an older node, or one that's away: the page says what it can
    return () => {
      live = false;
    };
    // The address is the question; the rest of the URL only travels along.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [name, missing]);
}

/** On /session/<name>…, /view/<name>: go to the agent's project route
 *  when it has a project, keeping the rest of the path and the query. */
export function HomeRedirect({ children }: { children: ReactNode }) {
  const { name = "" } = useParams();
  const loc = useLocation();
  const home = useHome(name);
  useMovedRedirect(name, home === null);
  if (home === undefined) return null;
  if (!home) return <>{children}</>;
  const base = agentPath(name, home.id);
  const view = loc.pathname.startsWith("/view/");
  const rest = view ? "/view" : loc.pathname.replace(/^\/session\/[^/]+/, "");
  return <Navigate to={`${base}${rest}${loc.search}${loc.hash}`} replace />;
}

/** The way back from an agent's pages: `project › @agent › page`. Each
 *  part but the last is a link; outside a project it starts at the agent. */
export function AgentTrail({ name, page, pageTo }: { name: string; page?: ReactNode; pageTo?: string }) {
  const projectId = useProjectId();
  const projectName = useBoardName(projectId);
  const base = agentPath(name, projectId);
  const bare = name.split("@")[0];
  return (
    <nav className="agent-trail mono-meta" aria-label="where you are">
      {projectId && (
        <>
          <Link to={`/project/${enc(projectId)}?agent=${enc(name)}`} title="back to the project, this agent in focus">
            {projectName ?? "project"}
          </Link>
          <span className="agent-trail-sep">›</span>
        </>
      )}
      {page ? <Link to={base}>@{bare}</Link> : <span>@{bare}</span>}
      {page && (
        <>
          <span className="agent-trail-sep">›</span>
          {pageTo ? <Link to={pageTo}>{page}</Link> : <span>{page}</span>}
        </>
      )}
    </nav>
  );
}

/** The project part of the trail, for the agent page's own bar:
 *  `aspen ›`, a link back to the project with this agent in focus. */
export function ProjectCrumb({ name }: { name: string }) {
  const projectId = useProjectId();
  const projectName = useBoardName(projectId);
  if (!projectId) return null;
  return (
    <>
      <Link className="mono-meta project-crumb" to={`/project/${enc(projectId)}?agent=${enc(name)}`} title="back to the project, this agent in focus">
        {projectName ?? "project"}
      </Link>
      <span className="agent-trail-sep">›</span>
    </>
  );
}
