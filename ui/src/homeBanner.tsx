// The way into one project (PROPOSALS-2026-12-H §H3). An agent with no
// project gets a banner with a guess; one on several gets a one-time
// choice. Nothing here stops a running agent.

import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { agentPath } from "./agentRoutes";
import { api, type Agent, type Board } from "./api";
import { ForgetAgentDialog } from "./forgetAgent";
import { isHomeFolder, leaveOtherProjects, placeOnBoard, projectsOf, repoHandle, suggestHome } from "./boardOps";

const DISMISSED = "aspen.homeBanner.dismissed";

function dismissed(): string[] {
  try {
    return JSON.parse(localStorage.getItem(DISMISSED) ?? "[]") as string[];
  } catch {
    return [];
  }
}

/** The boards, kept fresh: undefined until the first load. */
export function useLiveBoards(): Board[] | undefined {
  const [boards, setBoards] = useState<Board[] | undefined>(undefined);
  useEffect(() => {
    let live = true;
    const load = () => api.boards().then((b) => live && setBoards(b)).catch(() => {});
    void load();
    window.addEventListener("aspen:boards", load);
    const t = window.setInterval(load, 15000);
    return () => {
      live = false;
      window.removeEventListener("aspen:boards", load);
      window.clearInterval(t);
    };
  }, []);
  return boards;
}

/** Whether `name` is on no project (undefined while loading). */
export function useHomeless(name: string): boolean | undefined {
  const boards = useLiveBoards();
  return boards === undefined ? undefined : projectsOf(boards, name).length === 0;
}

export function HomeBanner({
  name,
  agent,
  agents,
  stopped,
  onChoose,
  onResume,
}: {
  name: string;
  agent: Agent | undefined;
  agents: Agent[];
  /** Not running: placing it also resumes it. */
  stopped: boolean;
  /** Open the full project list (the session's "project ▾"). */
  onChoose: () => void;
  onResume: () => void;
}) {
  const boards = useLiveBoards();
  const nav = useNavigate();
  const [hidden, setHidden] = useState(() => dismissed().includes(name));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [forgetting, setForgetting] = useState(false);
  if (!boards) return null;
  const mine = projectsOf(boards, name);
  const bare = name.split("@")[0];
  const refresh = () => window.dispatchEvent(new Event("aspen:boards"));
  const run = async (f: () => Promise<string>, resume = stopped) => {
    setBusy(true);
    setErr(null);
    try {
      const id = await f();
      refresh();
      if (resume) onResume();
      nav(agentPath(name, id), { replace: true });
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  // On several projects: keep it on one.
  if (mine.length > 1) {
    return (
      <div className="exited-banner home-banner">
        <span>
          @{bare} is on {mine.map((b) => `“${b.name}”`).join(" and ")}. An agent belongs to one project. Keep it on:
        </span>
        {mine.map((b) => (
          <button
            key={b.id}
            className="btn sm"
            disabled={busy}
            title={`it leaves ${mine.filter((m) => m.id !== b.id).map((m) => m.name).join(" and ")}`}
            onClick={() =>
              void run(async () => {
                await leaveOtherProjects(name, b.id, boards);
                return b.id;
              }, false)
            }
          >
            {b.name}
          </button>
        ))}
        {err && <span className="error-text mono-meta">{err}</span>}
      </div>
    );
  }
  if (mine.length === 1 || (hidden && !stopped)) return null;

  // On no project: a guess, a new project, or the list.
  const open = boards.filter((b) => !b.deleted && !b.query && b.status !== "archived");
  const sug = suggestHome(open, agents, agent?.repo, agent?.node, name);
  const handle = agent?.repo && !isHomeFolder(agent.repo) ? repoHandle(agent.repo) : null;
  const named = handle ? open.find((b) => b.name.toLowerCase() === handle.toLowerCase()) : undefined;
  const target = sug ?? named ?? null;
  // Others in this repo with no project yet: a new project takes them too.
  const strays = handle
    ? agents.filter((a) => a.repo === agent?.repo && a.node === agent?.node && projectsOf(boards, a.name).length === 0)
    : [];
  const verb = stopped ? "add and resume" : "add";
  return (
    <div className="exited-banner home-banner">
      <span>
        @{bare} isn't on a project. {stopped ? "To resume it, add it to one: a project gives it work, notes, and a desk." : "To give it work, notes, and a desk, add it to one."}
      </span>
      {target && (
        <button
          className="btn primary sm"
          disabled={busy}
          onClick={() =>
            void run(async () => {
              await placeOnBoard(target, name, "fill");
              return target.id;
            })
          }
        >
          {verb}: {target.name}
        </button>
      )}
      {!target && handle && (
        <button
          className="btn primary sm"
          disabled={busy}
          title={strays.length > 1 ? `with ${strays.map((a) => `@${a.name.split("@")[0]}`).join(", ")}` : undefined}
          onClick={() =>
            void run(async () => {
              const id = crypto.randomUUID().slice(0, 8);
              await api.putBoard({ id, name: handle, layout: { kind: "empty", id: "e1" }, updated_at: Date.now() / 1000 });
              let b = (await api.boards()).find((x) => x.id === id)!;
              for (const a of strays.length ? strays : [{ name } as Agent]) {
                await placeOnBoard(b, a.name, "fill");
                b = (await api.boards()).find((x) => x.id === id)!;
              }
              return id;
            })
          }
        >
          new project “{handle}”{strays.length > 1 ? ` with all ${strays.length} agents in this repo` : ""}
        </button>
      )}
      <button className="btn sm" disabled={busy} onClick={onChoose}>
        choose a project
      </button>
      {stopped && agent && !agent.live && (
        <button className="btn ghost sm" disabled={busy} onClick={() => setForgetting(true)} title="finished with it: take it off every list; its conversation and files stay on disk">
          forget it…
        </button>
      )}
      {forgetting && <ForgetAgentDialog name={name} onClose={() => setForgetting(false)} />}
      {!stopped && (
        <button
          className="btn ghost sm"
          onClick={() => {
            localStorage.setItem(DISMISSED, JSON.stringify([...dismissed().filter((n) => n !== name), name]));
            setHidden(true);
          }}
          title="hide this for this agent"
        >
          not now
        </button>
      )}
      {err && <span className="error-text mono-meta">{err}</span>}
    </div>
  );
}
