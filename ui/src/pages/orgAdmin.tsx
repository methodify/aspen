// The organization's people, machines, projects, and workspaces, for an
// administrator (w-fc7e). An administrator sees who is on a project, and
// nothing of what's in it: the controller holds no project's content.
import { useCallback, useState } from "react";
import { cap, fleetKind, fleetRuns, fleetSays, inUnit, many, orgAdmin, runningCount, showWord, units, type FleetMachine, type OrgAnswer, type ResourcesAnswer, type Setting } from "../orgAdmin";
import { busyWords, LOOK, signInWords, span, stateWord, useOrgAnswer } from "../orgApi";
import { ChangeError, FileLink, Find, has, Moved, OpenChange, useAct, When } from "../orgNew";
import { Confirm, LineForm } from "../orgParts";
import { loadIdentity } from "../tunnel";
import { StatusDot, StatusWords } from "./orgStatus";

const often = () => LOOK;
const Wait = ({ error }: { error: string | null }) => (error ? <div className="error-bar" role="alert">{error}</div> : <p className="org-quiet">Asking the organization…</p>);

// ── people ──────────────────────────────────────────────────────────────

export function People() {
  const { data, error } = useOrgAnswer(orgAdmin.people, often);
  const [find, setFind] = useState("");
  const [open, setOpen] = useState<string | null>(null);
  if (!data) return <section className="set-card org-card org-people"><Wait error={error} /></section>;
  const shown = data.people.filter((p) => has(find, p.name, p.email));
  return (
    <section className="set-card org-card org-people" aria-label="People">
      <h3>People</h3>
      <p className="org-quiet">Everyone who has signed in. The directory decides who can use Aspen, so you don't add or remove people here.</p>
      {error && <div className="error-bar" role="alert">{error}</div>}
      <Find value={find} onChange={setFind} of={data.people.length} what="find a person" />
      {shown.length === 0 && <p className="org-quiet">Nobody matches.</p>}
      {shown.map((p) => (
        <div key={p.id} className="org-group">
          <button type="button" className="org-group-head" aria-expanded={open === p.id} onClick={() => setOpen(open === p.id ? null : p.id)}>
            <b>{p.name}</b>
            {p.admin && <span className="chip">administrator</span>}
            {!p.active && <span className="chip off">can't use Aspen now</span>}
            <span className="org-quiet">
              {p.email} · {many(p.machines, "machine", "machines")} · {many(p.projects, "project", "projects")}
              {p.workspace && ` · workspace ${stateWord(p.workspace).toLowerCase()}`}
            </span>
          </button>
          {open === p.id && <Person id={p.id} />}
        </div>
      ))}
    </section>
  );
}

function Person({ id }: { id: string }) {
  const { data, error } = useOrgAnswer(useCallback(() => orgAdmin.person(id), [id]), often);
  if (!data) return <Wait error={error} />;
  const { person: p, machines, projects } = data;
  return (
    <div className="org-group-body">
      <p className="org-quiet">First signed in {p.since}. Checked in the directory <When at={p.checked} />.</p>
      <p className="org-sub">Projects</p>
      <p className="org-quiet">{projects.length ? projects.map((x) => `${x.name} (${x.role}${x.via ? ` through ${x.via}` : ""}${x.archived ? ", archived" : ""})`).join(", ") : "On none."}</p>
      <p className="org-sub">Machines</p>
      {machines.length === 0 && <p className="org-quiet">None.</p>}
      {machines.map((m) => (
        <div className="org-person" key={`${m.name} ${m.fingerprint}`}><MachineWords m={m} /></div>
      ))}
    </div>
  );
}

// ── machines ────────────────────────────────────────────────────────────

function MachineWords({ m, whose }: { m: FleetMachine; whose?: boolean }) {
  // Its person reads "you" in these words; an administrator isn't them.
  const signIn = m.sign_in.state === "needs_sign_in" ? "Needs its person to sign in" : m.sign_in.state === "session" ? "Works while its person is signed in there" : m.sign_in.state === "workspace" ? "" : signInWords(m.sign_in, (d) => d);
  return (
    <div className="org-what">
      <div className="org-name">
        <StatusDot m={m} />
        <b>{m.name}</b>
        <span className="chip">{fleetKind(m.kind)}</span>
        {whose && <span className="org-quiet" title={m.person?.email}>{m.person ? m.person.name : "belongs to the organization"}</span>}
        <StatusWords m={m} />
      </div>
      {fleetRuns(m) && <p>{fleetRuns(m)}{m.runs && <span className="org-quiet"> · reported <When at={m.runs.reported} /></span>}</p>}
      {fleetSays(m).map((l) => <p key={l} className="org-must">{l}</p>)}
      <p className="org-quiet">Added {m.added}{m.renewed && <> · renewed <When at={m.renewed} /></>}{signIn && ` · ${signIn}`}</p>
      <p className="org-quiet org-print" title="The fingerprint of its key">{m.fingerprint}</p>
    </div>
  );
}

export function Machines({ show, onShow }: { show: string; onShow: (s: string) => void }) {
  const { data, error, act, refresh } = useOrgAnswer(useCallback(() => orgAdmin.machines(show), [show]), often);
  const [find, setFind] = useState("");
  const [gone, setGone] = useState<FleetMachine | null>(null);
  const me = loadIdentity()?.node;
  const shown = (data?.machines ?? []).filter((m) => has(find, m.name, m.person?.name, m.person?.email));
  return (
    <section className="set-card org-card org-people" aria-label="Machines">
      <div className="org-head">
        <h3>Machines and browsers</h3>
        {data?.may.includes("export") && <FileLink path={data.export}>Export the list</FileLink>}
      </div>
      <p className="org-quiet">What each one says it runs comes from its own newest report. A person who changes their machine can make it report anything.</p>
      {data && (
        <div className="org-line">
          <select aria-label="which machines" value={data.show === show ? show : data.show} onChange={(e) => onShow(e.target.value)}>
            {data.shows.map((s) => <option key={s} value={s}>{showWord(s)}</option>)}
          </select>
          <span className="org-quiet">{data.machines.length} of {data.of}{runningCount(data.machines) && ` · ${runningCount(data.machines)}`}</span>
          <Find value={find} onChange={setFind} of={data.machines.length} what="find a machine or a person" />
        </div>
      )}
      {(!data || error) && <Wait error={error} />}
      {data && shown.length === 0 && <p className="org-quiet">No machine matches.</p>}
      {shown.map((m) => (
        <div className="org-person" key={`${m.name} ${m.fingerprint}`}>
          <MachineWords m={m} whose />
          <div className="org-acts">
            {m.may.includes("remove") && <button className="btn danger quiet sm" aria-label={`Remove ${m.name}`} onClick={() => setGone(m)}>Remove</button>}
          </div>
        </div>
      ))}
      {gone && (
        // Its answer is the whole list, so the one on screen is read again.
        <Confirm title={`Remove ${gone.name}?`} verb="Remove" onClose={() => setGone(null)} run={async () => { await act(() => orgAdmin.removeMachine(gone.name).then(() => orgAdmin.machines(show))); void refresh(); }}>
          <p>{gone.name} belongs to {gone.person ? gone.person.name : "the organization"}. It can no longer reach other machines in the organization, and they can't reach it. The relay drops it at once.</p>
          {gone.kind === "console" ? <p>{gone.name === me ? "You're using this browser now, and removing it signs you out here." : "Signing in there again adds it again."}</p> : <p>Work on it continues, and nothing on its disk is erased. To come back, its person runs <code>aspen login</code> on it.</p>}
        </Confirm>
      )}
    </section>
  );
}

// ── projects ────────────────────────────────────────────────────────────

export function Projects() {
  const { data, error, refresh } = useOrgAnswer(orgAdmin.projects, often);
  const [find, setFind] = useState("");
  const [open, setOpen] = useState<string | null>(null);
  const shown = (data?.projects ?? []).filter((p) => has(find, p.name, ...p.owners));
  return (
    <section className="set-card org-card org-people" aria-label="Projects">
      <h3>Projects</h3>
      <p className="org-quiet">You see who is on each project, and nothing of what's in it. Its owners change its people.</p>
      {(!data || error) && <Wait error={error} />}
      {data && <Find value={find} onChange={setFind} of={data.projects.length} what="find a project or an owner" />}
      {data && shown.length === 0 && <p className="org-quiet">{data.projects.length ? "No project matches." : "Your organization has none yet."}</p>}
      {shown.map((p) => (
        <div key={p.id} className="org-group">
          <button type="button" className="org-group-head" aria-expanded={open === p.id} onClick={() => setOpen(open === p.id ? null : p.id)}>
            <b>{p.name}</b>
            {p.collection && <span className="chip">collection</span>}
            {p.archived && <span className="chip off">archived</span>}
            {p.owners.length === 0 && <span className="chip waiting">no owner</span>}
            <span className="org-quiet">{many(p.members, "person", "people")}{p.owners.length > 0 && ` · owned by ${p.owners.join(", ")}`} · created {p.created}</span>
          </button>
          {open === p.id && <Project id={p.id} onList={() => void refresh()} />}
        </div>
      ))}
    </section>
  );
}

function Project({ id, onList }: { id: string; onList: () => void }) {
  const { data, error, act } = useOrgAnswer(useCallback(() => orgAdmin.project(id), [id]), often);
  const { busy, error: err, run } = useAct();
  const [email, setEmail] = useState<string | null>(null);
  const [ask, setAsk] = useState(false);
  const [mark, setMark] = useState(false);
  if (!data) return <Wait error={error} />;
  const p = data.project;
  const change = async (f: Parameters<typeof act>[0]) => {
    const ok = await run(() => act(f));
    if (ok) onList();
    return ok;
  };
  return (
    <div className="org-group-body">
      {error && <div className="error-bar" role="alert">{error}</div>}
      <ChangeError error={err} />
      {data.members.map((m) => (
        <div className="org-person" key={m.person}>
          <div className="org-what">
            <b>{m.name}</b>
            <p className="org-quiet">{m.email}{m.active ? "" : " · can't use Aspen now"}</p>
          </div>
          <span className="org-quiet">{m.role}{m.via && ` through ${m.via.name}`}</span>
        </div>
      ))}
      {p.archived && <p className="org-quiet">Archived{p.archived_on ? ` since ${p.archived_on}` : ""}. Everyone on it can read it, and nobody can change it.</p>}
      {data.may.includes("give_owner") && (
        <>
          <p className="org-must">No owner of {p.name} can use Aspen, so nobody can change its people.</p>
          {email === null ? (
            <div className="org-foot"><OpenChange act="give_owner" needs={data.new_sign_in} onClick={() => setEmail("")}>Add an owner</OpenChange></div>
          ) : (
            <LineForm verb="Add as owner" busy={busy} ready={!!email.trim()} onSubmit={() => void change(() => orgAdmin.giveOwner(id, email.trim())).then((ok) => ok && setEmail(null))}>
              <input type="email" autoFocus aria-label="Email of the new owner" placeholder="email of someone who has signed in" value={email} onChange={(e) => setEmail(e.target.value)} />
            </LineForm>
          )}
        </>
      )}
      {p.library && (p.collection || data.may.includes("collection") || data.why_not?.collection) && (
        <>
          <p className="org-quiet">
            {p.collection
              ? "A collection of the organization: everyone reads the patterns it published, and you can require them of projects."
              : "Only the people on this library read its patterns. When you make it a collection, everyone in the organization reads the patterns it published, and you can require them of projects."}
          </p>
          {data.why_not?.collection && <p className="org-quiet">{data.why_not.collection}</p>}
          {data.may.includes("collection") && (
            <div className="org-foot"><OpenChange act="collection" needs={data.new_sign_in} onClick={() => setMark(true)}>{p.collection ? "Stop being a collection" : "Make it a collection"}</OpenChange></div>
          )}
        </>
      )}
      {mark && (
        <Confirm title={p.collection ? `Stop ${p.name} being a collection?` : `Make ${p.name} a collection?`} verb={p.collection ? "Stop" : "Make it a collection"} onClose={() => setMark(false)} run={async () => { await act(() => orgAdmin.setCollection(id, !p.collection)); onList(); }}>
          {p.collection ? (
            <p>Only the people on the library read its patterns from then on. Projects that use one keep their copy.</p>
          ) : (
            <p>Every machine in the organization learns the library's name and the names of its published patterns, and everyone reads those patterns. Its drafts, notes, sources, and work stay with the people on it.</p>
          )}
        </Confirm>
      )}
      <div className="org-foot">
        {data.may.includes("archive") && <button className="btn ghost sm" onClick={() => setAsk(true)}>Archive the project</button>}
        {data.may.includes("restore") && <button className="btn sm" disabled={busy} onClick={() => void change(() => orgAdmin.setArchived(id, false))}>Restore the project</button>}
      </div>
      {ask && (
        <Confirm title={`Archive ${p.name}?`} verb="Archive" onClose={() => setAsk(false)} run={async () => { await act(() => orgAdmin.setArchived(id, true)); onList(); }}>
          <p>Everyone on it can still read it, and nobody can change it. Nothing is deleted, and nobody is removed. You or an owner can restore it.</p>
        </Confirm>
      )}
    </div>
  );
}

// ── workspaces ──────────────────────────────────────────────────────────

export function Workspaces({ org }: { org: ReturnType<typeof useOrgAnswer<OrgAnswer | null>> }) {
  const { data, error, act, refresh } = useOrgAnswer(orgAdmin.workspaces, often);
  const { busy, error: err, run } = useAct();
  const [find, setFind] = useState("");
  const [ask, setAsk] = useState<{ person: string; name: string; what: "stop" | "delete"; busy: string | null } | null>(null);
  const [idle, setIdle] = useState(false);
  const [done, setDone] = useState<string | null>(null);
  const [image, setImage] = useState<{ version: number; text: string } | null>(null);
  if (!data) return <section className="set-card org-card org-people"><Wait error={error} /></section>;
  if (!data.hosted) return <section className="set-card org-card org-people"><h3>Workspaces</h3><p className="org-quiet">Your organization's controller hosts no workspaces.</p></section>;
  const shown = data.workspaces.filter((w) => has(find, w.workspace.name, w.person.name, w.person.email));
  const version = data.version ?? 0;
  const moved = image !== null && image.version !== version;
  const start = () => setImage({ version, text: data.image?.set ? data.image.now : "" });
  const save = (to: string | null) =>
    void run(() => act(() => orgAdmin.setImage(image?.version ?? version, to))).then((ok) => {
      if (ok) setImage(null);
      else void refresh();
      void org.refresh();
    });
  return (
    <>
      {/* The image and the times are one document, with one version. */}
      <LimitsCard org={org} onSet={() => void refresh()} />
      <section className="set-card org-card org-people" aria-label="The workspaces' image">
        <h3>The image a workspace starts from</h3>
        {data.image ? <p className="org-print">{data.image.now}</p> : <p className="org-quiet">The controller names none.</p>}
        {data.image && <p className="org-quiet">{data.image.set ? <>Set by an administrator. The controller's own is <span className="org-print">{data.image.own}</span>.</> : "This is the one the controller was set up with."} A workspace that's up keeps its image until it stops.</p>}
        {data.image && !image && data.may.includes("set_image") && <div className="org-foot"><OpenChange act="set_image" needs={data.new_sign_in} onClick={start}>Change the image</OpenChange></div>}
        <ChangeError error={err} />
        {image && moved && <Moved what="a setting of the workspaces" onKeep={() => setImage({ ...image, version })} onReset={start} />}
        {image && (
          <form className="org-form" onSubmit={(e) => { e.preventDefault(); save(image.text.trim()); }}>
            <label>
              <span>Image</span>
              <input className="mono" autoFocus value={image.text} onChange={(e) => setImage({ ...image, text: e.target.value })} placeholder={data.image?.own} />
              <span className="org-quiet">Every workspace that starts from now on uses it. If the controller can't pull it, none starts.</span>
            </label>
            <div className="org-foot">
              <button className="btn primary sm" disabled={busy || moved || !image.text.trim()}>Use this image</button>
              {data.image?.set && <button type="button" className="btn sm" disabled={busy || moved} onClick={() => save(null)}>Use the controller's own</button>}
              <button type="button" className="btn ghost sm" onClick={() => setImage(null)}>Cancel</button>
            </div>
          </form>
        )}
      </section>
      <section className="set-card org-card org-people" aria-label="Workspaces">
        <h3>People's workspaces</h3>
        {error && <div className="error-bar" role="alert">{error}</div>}
        {done && <p className="org-quiet" role="status">{done}</p>}
        {data.may.includes("stop_idle") && <div className="org-foot"><button className="btn sm" onClick={() => setIdle(true)}>Stop the idle ones on an earlier image</button></div>}
        <Find value={find} onChange={setFind} of={data.workspaces.length} what="find a person or a workspace" />
        {shown.length === 0 && <p className="org-quiet">{data.workspaces.length ? "None matches." : "Nobody has one yet. A person starts their own."}</p>}
        {shown.map((w) => {
          const s = w.workspace;
          const use = busyWords(s.busy_why);
          return (
            <div className="org-person" key={w.person.id}>
              <div className="org-what">
                <div className="org-name">
                  <b>{s.name}</b>
                  <span className={`chip ${s.state === "running" ? "busy" : s.state === "starting" || s.state === "stopping" ? "waiting" : "off"}`}>{stateWord(s.state)}</span>
                  <span className="org-quiet" title={w.person.email}>{w.person.name}{w.person.active ? "" : ", who can't use Aspen now"} · <When at={s.since} /></span>
                </div>
                {(s.why || use) && <p>{[s.why, use && `In use: ${use}.`].filter(Boolean).join(" ")}</p>}
                {w.another_image && <p className="org-must">Runs an earlier image: {s.image ?? "unknown"}</p>}
                {s.state === "deleted" && <p className="org-quiet">{s.files_gone ? "Its files are deleted too." : data.limits ? `Its files are kept for ${span(data.limits.retention_secs)} after that.` : ""}</p>}
              </div>
              <div className="org-acts">
                {w.may.includes("stop") && <button className="btn sm" aria-label={`Stop ${s.name}`} onClick={() => setAsk({ person: w.person.id, name: s.name, what: "stop", busy: use })}>Stop</button>}
                {w.may.includes("delete") && <button className="btn danger quiet sm" aria-label={`Delete ${s.name}`} onClick={() => setAsk({ person: w.person.id, name: s.name, what: "delete", busy: null })}>Delete</button>}
              </div>
            </div>
          );
        })}
        <Resources />
      </section>
      {ask && (
        <Confirm title={`${cap(ask.what)} ${ask.name}?`} verb={cap(ask.what)} onClose={() => setAsk(null)} run={() => act(() => orgAdmin.workspaceAct(ask.person, ask.what))}>
          {ask.what === "stop" ? (
            <p>{ask.busy ? `It's in use: ${ask.busy}. Stopping it ends that work. ` : ""}Its files stay, and its person can start it again.</p>
          ) : (
            <p>It's removed from the organization. {data.limits ? `Its files are kept for ${span(data.limits.retention_secs)}, and its person has them again if they start a workspace in that time. After that, the controller deletes them, and nobody can get them back.` : ""}</p>
          )}
        </Confirm>
      )}
      {idle && (
        <Confirm title="Stop the idle workspaces on an earlier image?" verb="Stop them" onClose={() => setIdle(false)} run={() => act(() => orgAdmin.stopIdle().then((a) => { setDone(a.stopped ? `Stopped ${many(a.stopped, "workspace", "workspaces")}.` : "None was idle, so none was stopped."); return a; }))}>
          <p>Each one starts from the image that counts now when its person starts it again. One that's in use goes on.</p>
        </Confirm>
      )}
    </>
  );
}

/** What the controller made for workspaces and has no record of. */
function Resources() {
  const { busy, error, run } = useAct();
  const [found, setFound] = useState<ResourcesAnswer | null>(null);
  return (
    <div className="org-check-part">
      <div className="org-foot"><button className="btn ghost sm" disabled={busy} onClick={() => void run(async () => setFound(await orgAdmin.resources()))}>{busy ? "Checking…" : "Check for leftovers"}</button></div>
      <ChangeError error={error} />
      {found && !found.compares && <p className="org-quiet">Where this controller runs workspaces, it has nothing to compare.</p>}
      {found?.compares && found.findings.length === 0 && <p className="org-quiet">Nothing is left over: everything made for workspaces is in the controller's record.</p>}
      {found?.findings.map((f) => (
        <div className="org-person" key={`${f.kind} ${f.name}`}>
          <div className="org-what"><b className="org-print">{f.name}</b> <span className="org-quiet">{f.kind}</span><p>{f.why}</p>{f.remove && <p className="org-quiet">{f.remove}</p>}</div>
        </div>
      ))}
    </div>
  );
}

interface Typed { n: string; unit: number }
const typed = (s: Setting): Typed => (s.set === null ? { n: "", unit: inUnit(s.own).unit } : inUnit(s.set));
const secsOf = (t: Typed): number | null => (t.n.trim() ? Math.round(Number(t.n) * t.unit) : null);

/** When a workspace stops by itself. */
function LimitsCard({ org, onSet }: { org: ReturnType<typeof useOrgAnswer<OrgAnswer | null>>; onSet: () => void }) {
  const { data, act, refresh } = org;
  const { busy, error, run } = useAct();
  const [form, setForm] = useState<{ version: number; idle: Typed; away: Typed } | null>(null);
  const s = data?.settings;
  if (!data || !s) return null;
  const start = () => setForm({ version: s.version, idle: typed(s.idle_secs), away: typed(s.unattended_secs) });
  const moved = form !== null && form.version !== s.version;
  const own = (x: Setting) => (x.set === null ? " (the controller's own)" : "");
  const save = () =>
    void run(() => act(() => orgAdmin.settings({ version: form!.version, idle_secs: secsOf(form!.idle), unattended_secs: secsOf(form!.away) }))).then((ok) => {
      if (ok) setForm(null);
      else void refresh();
      onSet();
    });
  const line = (key: "idle" | "away", label: string, x: Setting) => (
    <label>
      <span>{label}</span>
      <span className="org-pair">
        <input inputMode="decimal" value={form![key].n} placeholder={inUnit(x.own).n} onChange={(e) => setForm({ ...form!, [key]: { ...form![key], n: e.target.value } })} />
        <select aria-label={`${label}, unit`} value={form![key].unit} onChange={(e) => setForm({ ...form!, [key]: { ...form![key], unit: Number(e.target.value) } })}>
          {units.map(([w, u]) => <option key={u} value={u}>{w}</option>)}
        </select>
      </span>
      <span className="org-quiet">Empty means the controller's own: {span(x.own)}.</span>
    </label>
  );
  const bad = !!form && [form.idle, form.away].some((t) => t.n.trim() && !(Number(t.n) > 0));
  return (
    <section className="set-card org-card org-people" aria-label="When a workspace stops">
      <h3>When a workspace stops by itself</h3>
      <p>After {span(s.idle_secs.in_force)} with nothing to do{own(s.idle_secs)}, and after {span(s.unattended_secs.in_force)} with no console open{own(s.unattended_secs)}.</p>
      <ChangeError error={error} />
      {!form && data.may.includes("set_settings") && <div className="org-foot"><OpenChange act="set_settings" needs={data.new_sign_in} onClick={start}>Change the times</OpenChange></div>}
      {form && moved && <Moved what="a setting of the workspaces" onKeep={() => setForm({ ...form, version: s.version })} onReset={start} />}
      {form && (
        <form className="org-form" onSubmit={(e) => { e.preventDefault(); save(); }}>
          {line("idle", "With nothing to do", s.idle_secs)}
          {line("away", "With no console open", s.unattended_secs)}
          <div className="org-foot">
            <button className="btn primary sm" disabled={busy || moved || bad}>Save the times</button>
            <button type="button" className="btn ghost sm" onClick={() => setForm(null)}>Cancel</button>
          </div>
        </form>
      )}
    </section>
  );
}

