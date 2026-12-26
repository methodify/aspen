// The settings of one project and of one repository: the same panels the
// Settings page shows open from their own ⋯ menus.
import { useSearchParams } from "react-router-dom";
import { api, type Board, type Harness, type ProjectSettings as Fields, type Repo } from "../api";
import { useAppData } from "../App";
import { isLibrary, projectStatus, useBoards } from "../boardStatus";
import { usePoll } from "../hooks";
import { ExposureChips } from "../pages/Library";
import { NUDGE_MIN, NUDGE_STEPS } from "../pages/projectWork";
import { useRuntimes } from "../runtimeOptions";
import { Act, Card, Pick, Row, Switch, Text, useSearching, Which } from "./kit";

const minutes = (steps: number[], now: number): [string, string][] => [...new Set([...steps, now])].sort((a, b) => a - b).map((m) => [String(m), `${m} minutes`]);

export function ProjectSettings({ board, save }: { board: Board; save: (patch: Fields) => unknown }) {
  const s = board.settings ?? {};
  const locked = projectStatus(board) === "archived" ? `${board.name} is archived. To change its settings, resume it first.` : undefined;
  const off = locked ?? (s.work ? undefined : "This applies once Work items is on.");
  const quiet = s.watch_quiet_min ?? 15;
  const tool = s.watch_tool_min ?? 30;
  const nudge = s.nudge_min ?? NUDGE_MIN;
  const wakes = s.goal_wakes ?? 24;
  return (
    <>
      <Card title="How the team works">
        <Row id="work" help="A list of what there is to do: a Work tab for you, and tools for the agents. Turning it off keeps the items." off={locked}>
          <Switch on={!!s.work} disabled={!!locked} save={(v) => save({ work: v })} />
        </Row>
        <Row id="memory" help="Notes that every agent on the team has from its start. Turning it off keeps them." off={locked}>
          <Switch on={!!s.memory} disabled={!!locked} save={(v) => save({ memory: v })} />
        </Row>
        <Row id="take" help="An idle member gets its next item and starts on it, one at a time. An agent's own ⋯ menu can differ." off={off}>
          <Pick<string>
            value={!s.take_work ? "off" : s.take === "assigned_only" ? "assigned_only" : "assigned_then_ready"}
            disabled={!!off}
            options={[["off", "Off"], ["assigned_only", "Only items assigned to them"], ["assigned_then_ready", "Assigned to them, then any"]]}
            save={(v) => save(v === "off" ? { take_work: false } : { take_work: true, take: v as Fields["take"] })}
          />
        </Row>
        <Row id="nudge" help="When a member stops with an item in progress, and nothing runs that would wake it, Aspen asks it once to go on or to say what it's waiting for." off={off}>
          <Pick<string>
            value={s.nudge ? String(nudge) : "off"}
            disabled={!!off}
            options={[["off", "Off"], ...minutes(NUDGE_STEPS, nudge).map(([v, l]): [string, string] => [v, `After ${l}`])]}
            save={(v) => save(v === "off" ? { nudge: false } : { nudge: true, nudge_min: Number(v) })}
          />
        </Row>
        <Row id="continue" help="An agent the limit stopped in the middle of work is told to go on. One that was idle stays idle." off={locked}>
          <Switch on={!!s.continue_at_reset} disabled={!!locked} save={(v) => save({ continue_at_reset: v })} />
        </Row>
      </Card>
      <Card title="Goal">
        <Row id="goal_close" help="Set the goal itself on the project's Brief." off={off}>
          <Pick<string>
            value={s.goal_close ?? "operators"}
            disabled={!!off}
            options={[["operators", "Only the project's operators"], ["lead", "Its lead too"]]}
            save={(v) => save({ goal_close: v as Fields["goal_close"] })}
          />
        </Row>
        <Row id="goal_wakes" help="Aspen wakes the lead when the project needs steering. Each time is a turn that reads the lead's whole context." off={off}>
          <Pick<string> value={String(wakes)} disabled={!!off} options={[...new Set([6, 12, 24, 48, 96, wakes])].sort((a, b) => a - b).map((n): [string, string] => [String(n), `${n} times a day`])} save={(v) => save({ goal_wakes: Number(v) })} />
        </Row>
      </Card>
      <Card title="Notices">
        <Row id="quiet" help="It's in a turn, with no word from its runtime and no tool running." off={off}>
          <Pick<string> value={String(quiet)} disabled={!!off} options={minutes([5, 10, 15, 30, 60], quiet)} save={(v) => save({ watch_quiet_min: Number(v) })} />
        </Row>
        <Row id="tool" off={off}>
          <Pick<string> value={String(tool)} disabled={!!off} options={minutes([10, 15, 30, 60, 120], tool)} save={(v) => save({ watch_tool_min: Number(v) })} />
        </Row>
      </Card>
    </>
  );
}

export function Projects() {
  const searching = useSearching();
  const boards = useBoards()
    .filter((b) => !isLibrary(b) && !b.query)
    .sort((a, b) => a.name.localeCompare(b.name));
  const [params, setParams] = useSearchParams();
  const b = boards.find((x) => x.id === params.get("project")) ?? boards.find((x) => projectStatus(x) === "active") ?? boards[0];
  if (!b) return searching ? null : <p className="set-note">You have no projects yet.</p>;
  return (
    <>
      {!searching && <Which label="Project" value={b.id} options={boards.map((x) => [x.id, projectStatus(x) === "active" ? x.name : `${x.name} (${projectStatus(x)})`])} onPick={(project) => setParams({ project }, { replace: true })} />}
      {searching && <p className="set-note">For {b.name}:</p>}
      <ProjectSettings key={b.id} board={b} save={(patch) => api.patchBoard(b.id, { settings: { ...(b.settings ?? {}), ...patch } }).then(() => {})} />
    </>
  );
}

/** `node`: the peer it's on; undefined for the node the console talks to. */
export function RepoSettings({ repo, node, on, onChanged }: { repo: Repo; node?: string; on: string; onChanged: () => unknown }) {
  const { agents } = useAppData();
  const runtimes = useRuntimes(!node);
  const live = agents.filter((a) => a.live && a.repo === repo.path && (a.node ?? on) === on).length || (repo.live_agents ?? repo.live ?? 0);
  const then = (p: Promise<unknown>) => p.then(() => void onChanged());
  return (
    <Card>
      <Row id="handle" help={`Agents here are name@${repo.handle ?? "…"}, and #${repo.handle ?? "…"} is their channel.`} off={live > 0 ? "To change it, stop the agents here first." : undefined}>
        <Text
          mono
          value={repo.handle ?? ""}
          disabled={live > 0}
          save={(v) => {
            if (!v) throw new Error("a repository needs a name");
            return then(api.renameRepo(repo.path, v, node));
          }}
        />
      </Row>
      <Row id="runtime" help="Unless you pick another when you start one.">
        <Pick<string> value={repo.default_harness ?? ""} options={[["", "claude (the default)"], ...runtimes.map((r): [string, string, boolean] => [r.id, r.label, !!r.why])]} save={(v) => then(api.setRepoHarness(repo.path, (v || null) as Harness | null, node))} />
      </Row>
      <Row id="skip" help="They change files and run commands without a question to you. It applies to agents as they start.">
        <Switch on={repo.skip_permissions} save={(v) => then(api.setRepoSkip(repo.path, v, node))} />
      </Row>
      <Row
        id="trust"
        help={
          repo.trusted === undefined
            ? `${on} doesn't say. Update Aspen there.`
            : repo.trusted
              ? "You reviewed what this repository runs by itself, such as hooks."
              : "The next time you start an agent here, you review what the repository runs by itself."
        }
        off={repo.trusted && node ? `To stop trusting it, use the console ${on} serves.` : undefined}
      >
        {repo.trusted && !node ? <Act label="Stop trusting" run={() => then(api.untrustRepo(repo.path))} /> : <span>{repo.trusted === undefined ? "" : repo.trusted ? "Trusted" : "Not yet"}</span>}
      </Row>
      {!node && repo.meshes && (
        <Row id="exposed" help={`${on} is in more than one mesh. The machines of the ones you pick see this repository and its agents.`}>
          <ExposureChips repo={repo} onChanged={() => void onChanged()} />
        </Row>
      )}
    </Card>
  );
}

const keyOf = (node: string, path: string) => `${node}|${path}`;

export function Repositories() {
  const searching = useSearching();
  const mesh = usePoll(api.meshRepos, 15000);
  const own = usePoll(api.repos, 15000);
  const [params, setParams] = useSearchParams();
  if (!mesh.data || !own.data) return null;
  // The node the console talks to says more about its own.
  const all = mesh.data.nodes.flatMap((n) => (n.self ? own.data! : n.repos).map((r) => ({ node: n.node, self: n.self, r })));
  const cur = all.find((x) => x.node === params.get("node") && x.r.path === params.get("repo")) ?? all[0];
  const away = mesh.data.nodes.filter((n) => !n.reachable && !n.self).map((n) => n.node);
  if (!cur) return searching ? null : <p className="set-note">You have no repositories yet. To add one, use Mesh, List.</p>;
  const title = (x: (typeof all)[number]) => `${x.r.handle ?? x.r.path} on ${x.node}`;
  return (
    <>
      {searching ? (
        <p className="set-note">For {title(cur)}:</p>
      ) : (
        <>
          <Which
            label="Repository"
            value={keyOf(cur.node, cur.r.path)}
            options={all.map((x) => [keyOf(x.node, x.r.path), title(x)])}
            onPick={(k) => {
              const x = all.find((y) => keyOf(y.node, y.r.path) === k);
              if (x) setParams({ node: x.node, repo: x.r.path }, { replace: true });
            }}
          />
          <p className="set-note mono">{cur.r.path}</p>
        </>
      )}
      <RepoSettings key={keyOf(cur.node, cur.r.path)} repo={cur.r} node={cur.self ? undefined : cur.node} on={cur.node} onChanged={() => Promise.all([mesh.refresh(), own.refresh()])} />
      {!searching && away.length > 0 && <p className="set-note">{away.join(", ")} can't be reached, so {away.length === 1 ? "its" : "their"} repositories aren't listed.</p>}
    </>
  );
}
