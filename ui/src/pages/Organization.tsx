// Your organization, in a console that its controller serves (w-19a5): the
// workspace it runs for you, and your machines and browsers in it. What you
// may do comes with each answer (`may`, `why_not`), and the controller
// decides again. It works with no machine connected.
import { useCallback, useEffect, useRef, useState } from "react";
import { Link, Navigate, useNavigate, useSearchParams } from "react-router-dom";
import "../settings/settings.css";
import "./organization.css";
import { AddMachine } from "../addMachine";
import { Confirm } from "../orgParts";
import { relTime } from "../components";
import { orgViews } from "../orgLinks";
import { busyWords, kindWord, LOOK, orgApi, orgGroups, orgProjects, projectWords, paceOf, said, signInWords, span, stateWord, useOrgAnswer, type OrgMachine } from "../orgApi";
import { useBoards } from "../boardStatus";
import { NewLibrary } from "../libraryDialogs";
import { openNewProject } from "../newProject";
import { controller, signOut } from "../orgConsole";
import { orgTabs, workspaceSays, type TabId } from "../orgPage";
import { PageHeader, Tabs } from "../pageHead";
import { serverNow } from "../api";
import { loadConfig, loadIdentity } from "../tunnel";
import { orgAdmin, type OrgAnswer } from "../orgAdmin";
import { NewSignInProvider } from "../orgNew";
import { Machines, People, Projects, Workspaces } from "./orgAdmin";
import { Audit, Keys } from "./orgRecord";
import { Terms, Versions } from "./orgRules";
import { Workgroups } from "./orgWorkgroups";

const NEVER = 24 * 3600_000;
const never = () => NEVER;
const often = () => LOOK;

/** "3m ago" for a time, which comes to the minute, or the day it's given as. */
function ago(at: string): string {
  if (!at.includes("T")) return at;
  const t = Date.parse(at) / 1000;
  if (Number.isNaN(t)) return at;
  return serverNow() - t < 120 ? "just now" : `${relTime(t)} ago`;
}
const stamp = (at: string) => (at.includes("T") && !Number.isNaN(Date.parse(at)) ? new Date(at).toLocaleString() : at);

/** Ask again when a project is made or changed here. */
function useOnProjects(refresh: () => unknown, on = true) {
  useEffect(() => {
    if (!on) return;
    const again = () => void refresh();
    window.addEventListener("aspen:boards", again);
    return () => window.removeEventListener("aspen:boards", again);
  }, [refresh, on]);
}

function WorkspaceCard({ onState }: { onState: (state: string) => void }) {
  const { data, error, act, refresh } = useOrgAnswer(orgApi.workspace, paceOf);
  const state = data?.workspace?.state ?? "";
  useEffect(() => onState(state), [onState, state]);
  const [ask, setAsk] = useState<"stop" | "delete" | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  // A first project of your own lets you start one. Not while a start or a
  // stop is out: its answer is the newer one.
  useOnProjects(refresh, !busy);
  if (data && !data.hosted) return null;
  const w = data?.workspace ?? null;
  const run = (what: "start" | "stop" | "delete") => act(() => orgApi.workspaceAct(what));
  const now = async (what: "start" | "stop") => {
    setBusy(true);
    setErr(null);
    await run(what).catch((e: unknown) => setErr(said(e)));
    setBusy(false);
  };
  const others = async (on: boolean) => {
    setBusy(true);
    setErr(null);
    await act(() => orgApi.othersMayStart(on)).catch((e: unknown) => setErr(said(e)));
    setBusy(false);
  };
  const cfg = loadConfig();
  const through = !!w && !!cfg?.enabled && cfg.node === w.name;
  const inUse = w ? busyWords(w.busy_why) : null;
  return (
    <section className="set-card org-card" aria-label="Your workspace">
      <h3>Your workspace</h3>
      {(err ?? error) && <div className="error-bar" role="alert">{err ?? error}</div>}
      {!data ? (
        !error && <p className="org-quiet">Asking the organization…</p>
      ) : (
        <div className="set-row org-row">
          <div className="org-what">
            <div className="org-name" aria-live="polite">
              <b>{w ? w.name : "No workspace"}</b>
              {w && <span className={`chip ${w.state === "running" ? "busy" : w.state === "starting" || w.state === "stopping" ? "waiting" : "off"}`}>{stateWord(w.state)}</span>}
              {w && <span className="org-quiet" title={stamp(w.since)}>{ago(w.since)}</span>}
            </div>
            {workspaceSays(data).map((l) => <p key={l}>{l}</p>)}
            {data.why_not.delete && <p>{data.why_not.delete}</p>}
            {w && w.state !== "deleted" && w.others_may_start !== undefined && (
              <label className="org-others">
                <input type="checkbox" checked={w.others_may_start} disabled={busy} onChange={(e) => void others(e.target.checked)} />
                <span>
                  Other people's machines can start my workspace
                  <span className="org-quiet">When it's stopped, a question or a message from someone on a project with you starts it, a few times a day at most.</span>
                </span>
              </label>
            )}
          </div>
          <div className="org-acts">
            {data.may.includes("start") && <button className="btn primary sm" disabled={busy} onClick={() => void now("start")}>Start</button>}
            {data.may.includes("stop") && <button className="btn sm" disabled={busy} onClick={() => (inUse || through ? setAsk("stop") : void now("stop"))}>Stop</button>}
            {data.may.includes("delete") && <button className="btn danger quiet sm" disabled={busy} onClick={() => setAsk("delete")}>Delete</button>}
          </div>
        </div>
      )}
      {ask === "stop" && w && (
        <Confirm title={`Stop ${w.name}?`} verb="Stop" run={() => run("stop")} onClose={() => setAsk(null)}>
          {inUse && <p>It's in use: {inUse}. Stopping it ends that work.</p>}
          {through && <p>This console is connected through {w.name}, and loses that connection.</p>}
          <p>Its files stay, and you can start it again.</p>
        </Confirm>
      )}
      {ask === "delete" && w && (
        <Confirm title={`Delete ${w.name}?`} verb="Delete" run={() => run("delete")} onClose={() => setAsk(null)}>
          <p>{w.name} is removed from the organization, and a workspace you start later is a new machine.</p>
          {data?.limits && <p>Its files are kept for {span(data.limits.retention_secs)}. If you start a workspace in that time, it has them. After that, the controller deletes them, and you can't get them back.</p>}
        </Confirm>
      )}
    </section>
  );
}

const RUNTIME: Record<string, string> = { claude: "Claude Code", codex: "Codex", agy: "Antigravity" };

function runsLine(m: OrgMachine): string {
  if (!m.runs) return "";
  const has = m.runs.runtimes.filter((r) => r.installed).map((r) => `${RUNTIME[r.name] ?? r.name}${r.version ? ` ${r.version}` : ""}`);
  return [m.runs.aspen ? `Aspen ${m.runs.aspen}` : "", ...has].filter(Boolean).join(" · ");
}

/** `workspace` is its state: a change can add it to the list or take it off. */
function MachinesCard({ workspace }: { workspace: string }) {
  const { data, error, act, refresh } = useOrgAnswer(orgApi.machines, often);
  const [adding, setAdding] = useState(false);
  const [gone, setGone] = useState<OrgMachine | null>(null);
  const me = loadIdentity()?.node;
  const seen = useRef(workspace);
  useEffect(() => {
    if (seen.current === workspace) return;
    seen.current = workspace;
    void refresh();
  }, [workspace, refresh]);
  return (
    <section className="set-card org-card" aria-label="Your machines and browsers">
      <div className="org-head">
        <h3>Your machines and browsers</h3>
        {data?.may.includes("add") && <button className="btn sm" onClick={() => setAdding(true)}>Add a machine</button>}
      </div>
      {error && <div className="error-bar" role="alert">{error}</div>}
      {!data && !error && <p className="org-quiet">Asking the organization…</p>}
      {data?.machines.length === 0 && <p className="org-quiet">You have none in this organization yet.</p>}
      {data?.machines.map((m) => {
        const signIn = signInWords(m.sign_in, (d) => d);
        const runs = runsLine(m);
        return (
          <div className="set-row org-row" key={`${m.name} ${m.fingerprint}`}>
            <div className="org-what">
              <div className="org-name">
                <b>{m.name}</b>
                <span className="chip">{m.kind === "console" && m.name === me ? "This browser" : kindWord(m.kind)}</span>
              </div>
              {signIn && <p className={m.sign_in.state === "needs_sign_in" ? "org-must" : undefined}>{signIn}</p>}
              {runs && <p title={m.runs ? `Reported ${stamp(m.runs.reported)}` : undefined}>{runs}</p>}
              <p className="org-quiet">
                Added {m.added}
                {m.renewed && <span title={stamp(m.renewed)}> · renewed {ago(m.renewed)}</span>}
              </p>
              <p className="org-quiet org-print" title="The fingerprint of its key">{m.fingerprint}</p>
              {m.why_not.remove && <p className="org-quiet">{m.why_not.remove}</p>}
            </div>
            <div className="org-acts">
              {m.may.includes("remove") && <button className="btn danger quiet sm" aria-label={`Remove ${m.name}`} onClick={() => setGone(m)}>Remove</button>}
            </div>
          </div>
        );
      })}
      {adding && <AddMachine onClose={() => { setAdding(false); void refresh(); }} />}
      {gone && (
        <Confirm title={`Remove ${gone.name}?`} verb="Remove" run={() => act(() => orgApi.removeMachine(gone.name))} onClose={() => setGone(null)}>
          {gone.kind === "console" ? (
            gone.name === me ? (
              <p>You're using this browser now. Removing it signs you out here, and it can no longer reach machines in the organization. If you sign in here again, it's added again.</p>
            ) : (
              <p>That browser is signed out, and can no longer reach machines in the organization. Signing in there again adds it again.</p>
            )
          ) : (
            <>
              <p>{gone.name} can no longer reach other machines in the organization, and they can't reach it. The relay drops it at once. Machines that link to it directly refuse it when the notice reaches them, or when its certificate runs out.</p>
              <p>Work on it continues, and nothing on its disk is erased. To add it again later, run <code>aspen login</code> on it.</p>
            </>
          )}
        </Confirm>
      )}
    </section>
  );
}

/** Your projects and libraries as the controller has them: also with no
 *  machine connected, and the ones a machine doesn't have yet. */
function ProjectsCard() {
  const nav = useNavigate();
  const { data, error, refresh } = useOrgAnswer(orgProjects.list, often);
  const held = useBoards();
  const [making, setMaking] = useState(false);
  useOnProjects(refresh);
  const rows = [...(data?.projects ?? [])].sort((a, b) => Number(a.archived) - Number(b.archived) || a.name.localeCompare(b.name));
  return (
    <section className="set-card org-card org-people" aria-label="Your projects">
      <div className="org-head">
        <h3>Your projects</h3>
        {data?.may.includes("create") && (
          <div className="org-acts">
            {data.kinds.includes("library") && <button className="btn sm" onClick={() => setMaking(true)}>New library</button>}
            <button className="btn sm" onClick={() => openNewProject()}>New project</button>
          </div>
        )}
      </div>
      {error && <div className="error-bar" role="alert">{error}</div>}
      {!data && !error && <p className="org-quiet">Asking the organization…</p>}
      {data && !rows.length && <p className="org-quiet">You're on no project yet. Make one, or ask a project's owner to add you.</p>}
      {rows.map((p) => {
        const to = `/${p.library ? "library" : "project"}/${encodeURIComponent(p.id)}`;
        return (
          <div className="org-person" key={p.id}>
            <div className="org-what">
              <div className="org-name">
                {held.some((b) => b.id === p.id) ? <Link to={to}><b>{p.name}</b></Link> : <b>{p.name}</b>}
                {p.library && <span className="chip">Library</span>}
                {p.archived && <span className="chip off">Archived</span>}
              </div>
              <p className="org-quiet">{projectWords(p)}</p>
            </div>
          </div>
        );
      })}
      {data && rows.some((p) => !held.some((b) => b.id === p.id)) && (
        <p className="org-quiet">{held.length ? "One without a link isn't on the machine you're connected through." : "To open one, connect to one of your machines."}</p>
      )}
      {making && <NewLibrary onClose={() => setMaking(false)} onMade={(id) => nav(`/library/${encodeURIComponent(id)}?harvest=1`)} />}
    </section>
  );
}

export default function Organization() {
  if (!orgViews()) return <Navigate to="/" replace />;
  return <Views />;
}

function Views() {
  const [workspace, setWorkspace] = useState("");
  const { data: me, error } = useOrgAnswer(orgApi.me, never);
  // An earlier controller has no workgroups here: then there's no tab.
  const groups = useOrgAnswer(orgGroups.list, often);
  // The same for an administrator's views, which nobody else is offered.
  const admin = !!me?.admin;
  const org = useOrgAnswer<OrgAnswer | null>(useCallback(() => (admin ? orgAdmin.overview() : Promise.resolve(null)), [admin]), often);
  // The count on **Projects** follows one that was made here.
  useOnProjects(org.refresh);
  const [leaving, setLeaving] = useState(false);
  const [params, setParams] = useSearchParams();
  const items = orgTabs(!!groups.data, org.data);
  const asked = params.get("view");
  const tab = items.find((t) => t.id === asked)?.id ?? "you";
  // An address can come before the answers that say whether it's there.
  const waiting = asked !== null && tab !== asked && !error && ((!groups.data && !groups.error) || !me || (admin && !org.data && !org.error));
  const go = (view: TabId, more: Record<string, string> = {}) => setParams(view === "you" ? {} : { view, ...more }, { replace: true });
  const name = me?.org.name ?? controller?.name ?? "Organization";
  const version = controller?.controller?.version;
  const page = (
    <div className="page org-page">
      <PageHeader
        title={name}
        tabs={
          items.length > 1 && <Tabs label="organization view" value={tab} onChange={(t) => go(t)} items={items} />
        }
        meta={me && <span title={me.person.email}>Signed in as {me.person.name}{me.admin ? ", an administrator" : ""}</span>}
        actions={
          <>
            <a className="btn sm" href={controller?.api} title="The pages your organization's controller serves">Organization's pages</a>
            {me && <button className="btn sm" onClick={() => setLeaving(true)}>Sign out</button>}
          </>
        }
      />
      <div className="org-body">
        {error && <div className="error-bar" role="alert">{error}</div>}
        {waiting ? (
          <p className="org-quiet">Asking the organization…</p>
        ) : tab === "workgroups" ? (
          <Workgroups list={groups} me={me?.person.id ?? ""} />
        ) : tab === "people" ? (
          <People />
        ) : tab === "machines" ? (
          <Machines show={params.get("show") ?? "all"} onShow={(show) => go("machines", show === "all" ? {} : { show })} />
        ) : tab === "projects" ? (
          <Projects />
        ) : tab === "workspaces" ? (
          <Workspaces org={org} />
        ) : tab === "rules" ? (
          <>
            <Terms org={name} />
            <Versions org={name} onBehind={() => go("machines", { show: "behind" })} />
          </>
        ) : tab === "record" ? (
          <>
            <Audit />
            <Keys org={org} />
          </>
        ) : (
          <>
            <WorkspaceCard onState={setWorkspace} />
            <ProjectsCard />
            <MachinesCard workspace={workspace} />
          </>
        )}
        {version && <p className="org-quiet org-version">{name}'s controller runs Aspen Grove {version}.</p>}
      </div>
      {leaving && (
        <Confirm title={`Sign out of ${name}?`} verb="Sign out" run={signOut} onClose={() => setLeaving(false)}>
          <p>The console stops working in this browser, in every tab, until you sign in again. Your machines stay signed in, and your agents go on working.</p>
        </Confirm>
      )}
    </div>
  );
  return admin ? <NewSignInProvider>{page}</NewSignInProvider> : page;
}
