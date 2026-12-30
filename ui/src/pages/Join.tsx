// Join projects and libraries of your own mesh to an organization
// (docs/JOIN.md): select them, read what comes along, approve it in the
// organization, and follow the run. The node does the work, so closing this
// page stops nothing.
import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { Link, useSearchParams } from "react-router-dom";
import { api, type Board, type JoinAsk } from "../api";
import { useBoards } from "../boardStatus";
import { Empty, ErrorBar } from "../components";
import { usePoll } from "../hooks";
import { andList, approveHref, bringsWords, choiceWords, itemState, itemWords, joinOf, machineWords, sinceWords, waitsWords, wentOn, cameFrom, type JoinCheck, type JoinChecks, type JoinChoice, type JoinRun, type JoinsAnswer, type JoinSince, type JoinWaits } from "../joins";
import { Confirm } from "../orgParts";
import { Find, has } from "../orgNew";
import { PageHeader } from "../pageHead";
import { tunnel } from "../tunnel";
import { dateValue } from "../workLinks";
import "../settings/settings.css";
import "./organization.css";
import "./join.css";

const errText = (e: unknown) => (e instanceof Error ? e.message : String(e));
const pathOf = (p: { id: string; library: boolean }) => `/${p.library ? "library" : "project"}/${encodeURIComponent(p.id)}`;
/** How many of these have the name, so that a repeated one says which it is. */
const times = (l: { name: string }[], name: string) => l.filter((x) => x.name === name).length;
const over = (r: JoinRun | null | undefined) => !r || r.state === "done" || r.state === "ended";

export default function Join() {
  const [quick, setQuick] = useState(false);
  const { data, error, refresh } = usePoll(api.joins, quick ? 1500 : 15000);
  const running = !over(data?.run);
  // An organization's console, on a machine that has nothing to bring along.
  const away = !!tunnel.orgPerson && !data?.from && (!!data || !!error);
  useEffect(() => setQuick(running), [running]);
  // The projects' own pages follow what the run did.
  const steps = data?.run?.items.map((i) => i.state).join() ?? "";
  useEffect(() => void window.dispatchEvent(new Event("aspen:boards")), [steps]);
  return (
    <div className="page org-page">
      <PageHeader title="Join an organization" meta="bring projects and libraries of your own mesh along" actions={<Link to="/projects">Projects</Link>} />
      <div className="org-body join-page">
        {away ? (
          <Empty>
            <p>Joins start on your own machine, because your projects are there. This console works with your organization.</p>
            <p>On that machine, open Aspen in a browser (usually at http://127.0.0.1:7420), and select <b>Projects → Join an organization</b>.</p>
          </Empty>
        ) : (
          <ErrorBar error={error} />
        )}
        {data && !data.from && !away && (
          <Empty>
            <p>{data.node} has no mesh of its own, so there is nothing to bring along.</p>
          </Empty>
        )}
        {data?.from && !data.orgs.length && (
          <Empty>
            <p>{data.node} isn't signed in to an organization. To join your projects to one, sign in to it on every machine of your mesh first.</p>
            <Link className="btn" to="/mesh">Open the mesh</Link>
          </Empty>
        )}
        {data?.run && (running || data.run.items.some((i) => i.state !== "skipped")) && <Running run={data.run} from={data.from} refresh={refresh} />}
        {data?.from && data.orgs.length > 0 && !running && <Select data={data} refresh={refresh} />}
        {data && data.joined.some((j) => j.join.state === "joined") && <Joined data={data} refresh={refresh} locked={running} />}
      </div>
    </div>
  );
}

// ── select, and read what comes along ───────────────────────────────────

function Select({ data, refresh }: { data: JoinsAnswer; refresh: () => void }) {
  const [params] = useSearchParams();
  const asked = params.get("project");
  const list = useMemo(() => data.projects.filter((p) => !p.joined), [data.projects]);
  const [picked, setPicked] = useState<Set<string>>(() => new Set(asked ? [asked] : []));
  const [org, setOrg] = useState(data.orgs[0]?.mesh ?? "");
  const [find, setFind] = useState("");
  const [check, setCheck] = useState<JoinChecks | null>(null);
  const [gone, setGone] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  // One that joined or was deleted meanwhile isn't selected any more.
  const chosen = list.filter((p) => picked.has(p.id)).map((p) => p.id);
  const orgName = data.orgs.find((o) => o.mesh === org)?.name ?? org;
  const change = (f: (s: Set<string>) => void) => {
    const s = new Set(picked);
    f(s);
    setPicked(s);
    setCheck(null);
  };
  const shown = list.filter((p) => has(find, p.name));
  const all = shown.length > 0 && shown.every((p) => picked.has(p.id));
  const look = async (g: string[]) => {
    setBusy(true);
    setErr(null);
    try {
      setGone(g);
      setCheck(await api.checkJoins({ org, projects: chosen, gone: g }));
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  };
  if (!list.length) return <section className="set-card org-card org-people"><h3>Select projects</h3><p className="org-quiet">Every project and library of your own mesh joined already, or there are none.</p></section>;
  const tooMany = chosen.length > data.most;
  return (
    <>
      <section className="set-card org-card org-people" aria-label="Select projects">
        <div className="org-head">
          <h3>Select projects and libraries</h3>
          <button type="button" className="btn sm" onClick={() => change((s) => shown.forEach((p) => (all ? s.delete(p.id) : s.add(p.id))))}>{all ? "Select none" : find ? "Select these" : "Select all"}</button>
        </div>
        <p className="org-quiet">
          Each one is copied to the organization, and its agents go on there. The original stays in your own mesh, archived, and you can undo a join. They join one at a time, libraries first.
        </p>
        {data.orgs.length > 1 && (
          <label className="org-check">
            Organization
            <select value={org} onChange={(e) => { setOrg(e.target.value); setCheck(null); }}>
              {data.orgs.map((o) => <option key={o.mesh} value={o.mesh}>{o.name}</option>)}
            </select>
          </label>
        )}
        <Find value={find} onChange={setFind} of={list.length} what="find a project" />
        <div className="join-list">
          {shown.map((p) => (
            <label key={p.id} className="join-pick">
              <input type="checkbox" checked={picked.has(p.id)} disabled={busy} onChange={(e) => { const on = e.target.checked; change((s) => (on ? s.add(p.id) : s.delete(p.id))); }} />
              <span>{p.name}</span>
              {p.library && <span className="chip">Library</span>}
            </label>
          ))}
          {!shown.length && <p className="org-quiet">Nothing matches.</p>}
        </div>
        {tooMany && <p className="org-must">Select at most {data.most} at once.</p>}
        {err && <div className="error-bar" role="alert">{err}</div>}
        <div className="org-foot">
          <button type="button" className={`btn ${check ? "" : "primary"}`} disabled={busy || !chosen.length || tooMany} onClick={() => void look(gone)}>
            {busy && !check ? "Checking…" : check ? "Check again" : `Check ${chosen.length || ""} ${chosen.length === 1 ? "project" : "projects"}`.replace("  ", " ")}
          </button>
        </div>
      </section>
      {check && <Checked check={check} gone={gone} busy={busy} look={look} ask={{ org, projects: chosen, gone }} orgName={orgName} started={refresh} />}
    </>
  );
}

function Checked({ check, gone, busy, look, ask, orgName, started }: { check: JoinChecks; gone: string[]; busy: boolean; look: (gone: string[]) => Promise<void>; ask: JoinAsk; orgName: string; started: () => void }) {
  const [err, setErr] = useState<string | null>(null);
  const [starting, setStarting] = useState(false);
  const stuck = check.machines.filter((m) => m.blocks);
  const blocked = check.projects.filter((p) => p.blocked.length);
  const secrets = check.projects.reduce((k, p) => k + p.secrets.length, 0);
  const ready = !stuck.length && !blocked.length;
  const start = async () => {
    setStarting(true);
    setErr(null);
    try {
      await api.startJoins(ask);
      started();
    } catch (e) {
      setErr(errText(e));
      setStarting(false);
    }
  };
  return (
    <section className="set-card org-card org-people" aria-label="What comes along">
      <h3>What comes along to {orgName}</h3>
      {(check.machines.length > 0 || gone.length > 0) && (
        <div className="org-check-part">
          <p className="org-sub">Your machines</p>
          {check.machines.map((m) => (
            <div className="org-person" key={m.name}>
              <div className="org-what"><p className={m.blocks ? "org-must" : ""}>{machineWords(m, orgName)}</p></div>
              {m.blocks && <div className="org-acts"><button type="button" className="btn sm" disabled={busy} title={`Go on without ${m.name}. What it changed and never sent is lost, and it doesn't get the copy.`} onClick={() => void look([...gone, m.name])}>{m.name} is gone</button></div>}
            </div>
          ))}
          {gone.map((g) => (
            <div className="org-person" key={g}>
              <div className="org-what"><p>You said that {g} is gone. The join goes on without it.</p></div>
              <div className="org-acts"><button type="button" className="btn sm" disabled={busy} onClick={() => void look(gone.filter((x) => x !== g))}>It isn't gone</button></div>
            </div>
          ))}
        </div>
      )}
      {check.projects.map((p) => <Brings key={p.id} p={p} orgName={orgName} org={ask.org} />)}
      <div className="org-check-part">
        <p className="org-sub">Who sees it</p>
        <ul className="join-says">
          <li>You own each copy. The members that you add later get all of what's listed here, and {orgName} keeps it and backs it up.</li>
          <li>{orgName}'s administrators can't read a project. They can make themselves an owner of it, and the audit record then names them.</li>
          {check.projects.some((p) => p.agents.length) && <li>The repository of each agent that moves becomes visible to {orgName}'s mesh, on its own machine.</li>}
          {check.projects.some((p) => p.library) && <li>A library's name, and the names and version numbers of its published patterns, become known to every machine in {orgName}.</li>}
          <li>Conversations, repositories, and the earlier contents of files stay where they are.</li>
        </ul>
      </div>
      {secrets > 0 && <p className="org-must">Some lines look like a password or a key. If one is real, take it out before you go on, and check again.</p>}
      {!check.backup && <p className="org-must">{"Your mesh has no backup place yet. You can go on without a backup, or set one up in "}<Link to="/settings/backup">Settings</Link>.</p>}
      {blocked.length > 0 && <p className="org-must">To go on, clear {andList(blocked.map((p) => `\u201c${p.name}\u201d`))} from your selection.</p>}
      {err && <div className="error-bar" role="alert">{err}</div>}
      <div className="org-foot">
        <button type="button" className="btn primary" disabled={!ready || busy || starting} onClick={() => void start()}>
          {starting ? `Asking ${orgName}…` : `Join ${check.projects.length === 1 ? `\u201c${check.projects[0]!.name}\u201d` : `${check.projects.length} projects`} to ${orgName}`}
        </button>
      </div>
      <p className="org-quiet">Next, you approve it on {orgName}'s own page. Nothing is copied before that.</p>
    </section>
  );
}

function Brings({ p, orgName, org }: { p: JoinCheck; orgName: string; org: string }) {
  const boards = useBoards();
  const taken = boards.some((b) => !b.deleted && b.mesh === org && b.name === p.name);
  return (
    <div className="org-check-part">
      <div className="org-name"><b>{p.name}</b>{p.library && <span className="chip">Library</span>}</div>
      {p.blocked.map((b) => <p key={b} className="org-must">{b}</p>)}
      {taken && <p className="org-must">{orgName} has a project with this name already, and both would keep it. To tell them apart, rename yours before you go on.</p>}
      <p>{bringsWords(p)}.</p>
      {p.agents.length > 0 && <p>{p.agents.length === 1 ? "Its agent moves" : "Its agents move"}: {andList(p.agents.map((a) => `@${a.agent.split("@")[0]}${a.node ? ` on ${a.node}` : ""}`))}.</p>}
      {p.away > 0 && <p>{p.away === 1 ? "One file isn't" : `${p.away} files aren't`} here yet. The join waits for {p.away === 1 ? "it" : "them"}.</p>}
      {p.uses.length > 0 && <p>It uses patterns from {andList(p.uses)}. It keeps its own copies of them, also when the library doesn't join {orgName}.</p>}
      {p.secrets.length > 0 && (
        <details open={p.secrets.length <= 5}>
          <summary>{p.secrets.length === 1 ? "One place looks" : `${p.secrets.length} places look`} like it holds a secret</summary>
          <ul className="join-says">
            {p.secrets.map((s) => <li key={`${s.place} ${s.line}`}>{s.place}{s.line > 0 && `, line ${s.line}`}: {s.what}</li>)}
          </ul>
        </details>
      )}
    </div>
  );
}

// ── the run ─────────────────────────────────────────────────────────────

function Running({ run, from, refresh }: { run: JoinRun; from: JoinsAnswer["from"]; refresh: () => void }) {
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const act = async (what: "again" | "skip" | "stop" | "accept") => {
    setBusy(true);
    setErr(null);
    await api.actJoins(what).catch((e: unknown) => setErr(errText(e)));
    setBusy(false);
    refresh();
  };
  const done = run.items.filter((i) => i.state === "joined").length;
  const failed = run.items.find((i) => i.state === "failed");
  const rest = run.items.some((i) => i.state === "waiting");
  const href = approveHref(run.approve_uri);
  const Do = ({ what, children, primary }: { what: "again" | "skip" | "stop" | "accept"; children: ReactNode; primary?: boolean }) => (
    <button type="button" className={`btn ${primary ? "primary" : ""}`} disabled={busy} onClick={() => void act(what)}>{children}</button>
  );
  return (
    <section className="set-card org-card org-people" aria-label="The join">
      <h3>{over(run) ? `Your last join to ${run.org_name}` : `Joining ${run.org_name}`}</h3>
      <div aria-live="polite">
        {run.state === "approval" && (
          <>
            <p>Approve it on {run.org_name}'s own page, in a browser where you're signed in there. The page names each project and this machine's mesh. The mesh's fingerprint has to be the same there:</p>
            {from && <p className="org-print join-print">{from.fingerprint}</p>}
          </>
        )}
        {run.state === "backup" && <p>Making a backup of your mesh first.</p>}
        {run.state === "missing" && (
          <>
            <p>The backup doesn't hold everything. The originals stay as they are, so you can go on without it.</p>
            <ul className="join-says">{run.missing.map(([what, why]) => <li key={`${what} ${why}`}>{what}: {why}</li>)}</ul>
          </>
        )}
        {run.state === "running" && <p>{done} of {run.items.length} joined. You can close this page: the join goes on.</p>}
        {run.state === "stopped" && <p>{failed ? `\u201c${failed.name}\u201d couldn't join. ` : ""}What joined before it stays joined.</p>}
        {run.state === "done" && <p>{done === run.items.length ? "Everything joined." : `${done} of ${run.items.length} joined.`}</p>}
        {run.state === "ended" && <p>{run.why || "It was stopped."}{done ? ` ${done} of ${run.items.length} joined.` : ""}</p>}
      </div>
      {run.items.map((i) => (
        <div className="org-person" key={i.source}>
          <div className="org-what">
            <div className="org-name">
              {i.state === "joined" ? <Link to={pathOf({ id: i.to, library: i.library })}><b>{i.name}</b></Link> : <b>{i.name}</b>}
              {i.library && <span className="chip">Library</span>}
              <span className={`chip ${i.state === "joined" ? "busy" : i.state === "joining" ? "waiting" : i.state === "failed" ? "chip-error" : "off"}`}>{itemState[i.state]}</span>
            </div>
            {itemWords(i, run.org_name) && <p className={i.state === "failed" ? "org-must" : ""}>{itemWords(i, run.org_name)}</p>}
          </div>
        </div>
      ))}
      {err && <div className="error-bar" role="alert">{err}</div>}
      {!over(run) && (
        <div className="org-foot">
          {run.state === "approval" && href && <a className="btn primary" href={href} target="_blank" rel="noreferrer">Approve it in {run.org_name}</a>}
          {run.state === "missing" && <Do what="accept" primary>Go on without it</Do>}
          {run.state === "stopped" && <Do what="again" primary>Try again</Do>}
          {run.state === "stopped" && failed && <Do what="skip">{rest ? `Skip \u201c${failed.name}\u201d and go on` : `Skip \u201c${failed.name}\u201d`}</Do>}
          <Do what="stop">Stop</Do>
        </div>
      )}
      {run.state === "approval" && !href && <p className="org-must">The organization gave an address that this console doesn't open: {run.approve_uri || "none"}.</p>}
    </section>
  );
}

// ── what joined ─────────────────────────────────────────────────────────

function Joined({ data, refresh, locked }: { data: JoinsAnswer; refresh: () => void; locked: boolean }) {
  const [undo, setUndo] = useState<{ id: string; name: string; org: string } | null>(null);
  const rows = data.joined.filter((j) => j.join.state === "joined").sort((a, b) => b.join.at - a.join.at);
  return (
    <section className="set-card org-card org-people" aria-label="Joined projects">
      <h3>Joined</h3>
      <p className="org-quiet">The originals are in your own mesh, archived, as they were.</p>
      {rows.map((j) => (
        <div className="org-person" key={j.id}>
          <div className="org-what">
            <div className="org-name"><Link to={pathOf({ id: j.id, library: j.library })} title="The original"><b>{j.name}</b></Link></div>
            <p>Joined {j.join.org} on {dateValue(j.join.at)}, from {j.join.node}.{times(rows, j.name) > 1 && <> The original is <code>{j.id}</code>, and the project there is <code>{j.join.to}</code>.</>}</p>
          </div>
          <div className="org-acts">
            <button type="button" className="btn sm" disabled={locked} onClick={() => setUndo({ id: j.id, name: j.name, org: j.join.org })}>Undo…</button>
          </div>
        </div>
      ))}
      {undo && <UndoJoin {...undo} onClose={() => { setUndo(null); refresh(); }} />}
    </section>
  );
}

export function UndoJoin({ id, name, org, onClose }: { id: string; name: string; org: string; onClose: () => void }) {
  const [since, setSince] = useState<JoinSince | null>(null);
  useEffect(() => void api.joinLeft(id).then((r) => setSince(r.since), () => {}), [id]);
  const run = async () => {
    await api.undoJoin(id);
    window.dispatchEvent(new Event("aspen:boards"));
  };
  return (
    <Confirm title={`Undo the join of \u201c${name}\u201d?`} verb="Undo the join" run={run} onClose={onClose}>
      <p>The original comes back from the archive in your own mesh, with its agents. The copy in {org} is archived.</p>
      <p>{sinceWords(since)}</p>
    </Confirm>
  );
}

// ── on the projects themselves ──────────────────────────────────────────

/** On the original: where it went. On the copy: what's left to choose. */
export function JoinBanner({ board }: { board: Board }) {
  const boards = useBoards();
  const mine = joinOf(board);
  const was = mine ? null : cameFrom(boards, board.id);
  const [undo, setUndo] = useState(false);
  const library = board.settings?.kind === "library";
  if (mine && wentOn(board)) {
    return (
      <div className="project-banner mono-meta">
        Joined {mine.org} on {dateValue(mine.at)}, and goes on there. This is the original, as it was.{" "}
        {boards.some((b) => b.id === mine.to) && <><Link to={pathOf({ id: mine.to, library })}>Open it in {mine.org}</Link>{" · "}</>}
        <button type="button" className="link" onClick={() => setUndo(true)}>Undo the join</button>
        {undo && <UndoJoin id={board.id} name={board.name} org={mine.org} onClose={() => setUndo(false)} />}
      </div>
    );
  }
  if (mine) return <div className="project-banner mono-meta">Joining {mine.org} from {mine.node}. It can't change until that ends. <Link to="/join">Follow the join</Link></div>;
  return was ? <Choices id={board.id} at={joinOf(was)!.at} /> : null;
}

function Choices({ id, at }: { id: string; at: number }) {
  const [list, setList] = useState<JoinChoice[]>([]);
  const [open, setOpen] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [waits, setWaits] = useState<JoinWaits | null>(null);
  const load = useCallback(() => void api.joinLeft(id).then((r) => { setList(r.choices); setWaits(r.waits ?? null); }, () => {}), [id]);
  useEffect(() => {
    load();
    const t = window.setInterval(() => document.hidden || load(), 60_000);
    return () => window.clearInterval(t);
  }, [load]);
  const choose = async (c: JoinChoice, take: boolean) => {
    setErr(null);
    setBusy(true);
    try {
      setList((await api.chooseJoin(id, c.key, take)).choices);
    } catch (e) {
      setErr(errText(e));
      load();
    }
    setBusy(false);
    window.dispatchEvent(new Event("aspen:boards"));
  };
  if (!list.length) return waits ? <div className="project-banner mono-meta">{waitsWords(waits)}</div> : null;
  return (
    <div className="project-banner join-choices">
      {waits && <p>{waitsWords(waits)}</p>}
      <p>
        {list.length === 1 ? "One change" : `${list.length} changes`} came late from the original of this project, which joined on {dateValue(at)}, and the same {list.length === 1 ? "thing" : "things"} changed here since.{" "}
        <button type="button" className="link" aria-expanded={open} onClick={() => setOpen(!open)}>{open ? "Close" : "Choose"}</button>
      </p>
      {err && <div className="error-bar" role="alert">{err}</div>}
      {open && list.map((c) => (
        <div key={c.key} className="org-person">
          <div className="org-what">
            <b>{choiceWords(c)}</b>
            {c.text && <pre className="join-text">{c.text}</pre>}
          </div>
          <div className="org-acts">
            <button type="button" className="btn sm" disabled={busy} onClick={() => void choose(c, false)}>Keep what's here</button>
            <button type="button" className="btn sm" disabled={busy} onClick={() => void choose(c, true)}>Take the original's</button>
          </div>
        </div>
      ))}
    </div>
  );
}
