// Who is on an organization's project, and a library's catalog, as the
// organization's controller has them (w-71c9). The people here are people
// with roles; a project's team is agents, and comes from the nodes. Shown
// only when the controller that serves this console answers for the project.
import { useCallback, useState, type ReactNode } from "react";
import { useNavigate } from "react-router-dom";
import "./organization.css";
import type { Board } from "../api";
import { LOOK, orgGroups, orgProjects, roleHint, useOrgAnswer, viaWords, type CatalogAnswer, type OrgMember, type ProjectAnswer } from "../orgApi";
import { controller } from "../orgConsole";
import { orgViews } from "../orgLinks";
import { ChangeError, NewSignInProvider, OpenChange, useAct, useStale } from "../orgNew";
import { Confirm, LineForm, useChange } from "../orgParts";
import { tunnel } from "../tunnel";

const often = () => LOOK;

/** Whether the controller that serves this console could answer for a
 *  project of `mesh`. */
export const orgHas = (mesh: string | null | undefined) => orgViews() && (!mesh || mesh === controller?.org);

export function PeopleCard({ board }: { board: Pick<Board, "id" | "mesh"> }) {
  return orgHas(board.mesh) ? <People key={board.id} id={board.id} /> : null;
}

/** The people, and for a library its catalog. */
export function LibraryPeople({ id }: { id: string }) {
  return (
    <div className="org-body">
      <People id={id} otherwise={<p className="org-quiet">Your organization has no people to show for this library. You may not have a role on it.</p>} />
      <NewSignInProvider><Catalog id={id} /></NewSignInProvider>
    </div>
  );
}

function RolePick({ value, roles, none, label, busy, onPick }: { value: string; roles: string[]; none?: string; label: string; busy: boolean; onPick: (role: string) => void }) {
  return (
    <select aria-label={label} value={value} disabled={busy} title={roleHint(value)} onChange={(e) => e.target.value && onPick(e.target.value)}>
      {none !== undefined && !value && <option value="">{none}</option>}
      {roles.map((r) => (
        <option key={r} value={r} title={roleHint(r)}>{r}</option>
      ))}
    </select>
  );
}

function People({ id, otherwise = null }: { id: string; otherwise?: ReactNode }) {
  const nav = useNavigate();
  const { data, error, none, act } = useOrgAnswer(useCallback(() => orgProjects.get(id), [id]), often);
  const { busy, err, run, say } = useChange();
  const [email, setEmail] = useState("");
  const [role, setRole] = useState("contributor");
  const [groupRole, setGroupRole] = useState("observer");
  const [ask, setAsk] = useState<{ what: "leave" | "remove"; m: OrgMember } | { what: "archive" | "group"; group?: string; name: string } | null>(null);
  const [changed, setChanged] = useState(false);
  const me = data?.members.find((m) => m.person === controllerPerson());
  if (none) return <>{otherwise}</>;
  if (!data && !error) return null;
  const change = async (f: () => Promise<ProjectAnswer>) => {
    const ok = await run(() => act(f));
    if (ok) setChanged(true);
    return ok;
  };
  const sure = async (f: () => Promise<ProjectAnswer>) => {
    await act(f);
    setChanged(true);
  };
  const may = (what: string) => !!data?.may.includes(what);
  const name = data?.project.name ?? "";
  return (
    <section className="brief-card org-people" aria-label="People">
      <div className="brief-card-head">
        <span className="brief-card-title">People</span>
        {data && <span className="mono-meta">you're {/^[aeiou]/.test(data.role) ? "an" : "a"} {data.role}</span>}
      </div>
      <div className="brief-card-body">
        {(err ?? error) && <div className="error-bar" role="alert">{err ?? error}</div>}
        {data?.project.archived && <p className="org-quiet">Archived{data.project.archived_on ? ` on ${data.project.archived_on}` : ""}: everyone here can read it, and no one can change it.</p>}
        {data?.members.map((m) => (
          <div className="org-person" key={m.person}>
            <div className="org-what">
              <b>{m.name}</b>{m === me && <span className="org-quiet"> you</span>}
              <p className="org-quiet">{m.email}{m.active ? "" : " · can't use Aspen now"}</p>
              {m.via.length > 0 && <p className="org-quiet">{m.direct ? "also " : ""}{viaWords(m.via)}</p>}
            </div>
            <div className="org-acts">
              {m.may.includes("set_role") ? (
                <RolePick label={`${m.name}'s role`} value={m.direct ?? ""} none="no role of their own" roles={data.roles} busy={busy} onPick={(r) => void change(() => orgProjects.setMember(id, m.email, r))} />
              ) : (
                <span className="chip" title={roleHint(m.role)}>{m.role}</span>
              )}
              {(m.may.includes("remove") || (m.why_not.remove && m.may.length > 0)) && (
                <button className="btn danger quiet sm" disabled={busy} aria-label={m === me ? "Leave the project" : `Remove ${m.name}`} onClick={() => (m.may.includes("remove") ? setAsk({ what: m === me ? "leave" : "remove", m }) : say(m.why_not.remove!))}>
                  {m === me ? "Leave" : "Remove"}
                </button>
              )}
            </div>
          </div>
        ))}
        {may("add_member") && data && (
          <LineForm verb="Add" busy={busy} ready={!!email.trim()} onSubmit={() => void change(() => orgProjects.setMember(id, email.trim(), role)).then((ok) => ok && setEmail(""))}>
            <input type="email" aria-label="Email of the person to add" placeholder="someone's email" value={email} onChange={(e) => setEmail(e.target.value)} />
            <RolePick label="Their role" value={role} roles={data.roles} busy={busy} onPick={setRole} />
          </LineForm>
        )}
        {data && (data.workgroups.length > 0 || may("add_workgroup")) && <h4 className="org-sub">Workgroups</h4>}
        {data?.workgroups.map((g) => (
          <div className="org-person" key={g.id}>
            <div className="org-what">
              <b>{g.name}</b>
              <p className="org-quiet">{g.members} {g.members === 1 ? "person" : "people"}{g.kind === "directory" ? " · from the directory" : ""}</p>
            </div>
            <div className="org-acts">
              {g.may.includes("set_role") ? (
                <RolePick label={`${g.name}'s role`} value={g.role} roles={data.roles} busy={busy} onPick={(r) => void change(() => orgProjects.setGroup(id, g.id, r))} />
              ) : (
                <span className="chip" title={roleHint(g.role)}>{g.role}</span>
              )}
              {g.may.includes("remove") && <button className="btn danger quiet sm" disabled={busy} aria-label={`Remove ${g.name}`} onClick={() => setAsk({ what: "group", group: g.id, name: g.name })}>Remove</button>}
            </div>
          </div>
        ))}
        {may("add_workgroup") && data && <AddGroup taken={data.workgroups.map((g) => g.id)} roles={data.roles} role={groupRole} onRole={setGroupRole} busy={busy} onAdd={(g) => change(() => orgProjects.setGroup(id, g, groupRole))} />}
        {data?.why_not.add_member && !data.project.archived && <p className="org-quiet">{data.why_not.add_member}</p>}
        {changed && data?.signed && <p className="org-quiet" role="status">Your change is signed. Each machine follows it when it hears of it, and one that's off when it's back.</p>}
        {(may("archive") || may("restore")) && (
          <div className="org-foot">
            {may("restore") ? (
              <button className="btn sm" disabled={busy} onClick={() => void change(() => orgProjects.restore(id))}>Restore the project</button>
            ) : (
              <button className="btn ghost sm" disabled={busy} onClick={() => setAsk({ what: "archive", name })}>Archive for everyone</button>
            )}
          </div>
        )}
      </div>
      {ask?.what === "leave" && "m" in ask && (
        <Confirm title={`Leave ${name}?`} verb="Leave" onClose={() => setAsk(null)} run={async () => { await orgProjects.removeMember(id, ask.m.person); nav("/projects"); }}>
          <p>{ask.m.via.length > 0 ? `You lose your own role on it, and stay on it ${viaWords(ask.m.via)}.` : "You lose the project."} An owner can add you again.</p>
        </Confirm>
      )}
      {ask?.what === "remove" && "m" in ask && (
        <Confirm title={`Remove ${ask.m.name}?`} verb="Remove" onClose={() => setAsk(null)} run={() => sure(() => orgProjects.removeMember(id, ask.m.person))}>
          <p>{ask.m.name} loses their role on {name}. {ask.m.via.length > 0 ? `They stay on it ${viaWords(ask.m.via)}.` : "What already reached their machines may still be there."}</p>
        </Confirm>
      )}
      {ask?.what === "group" && "group" in ask && (
        <Confirm title={`Remove ${ask.name}?`} verb="Remove" onClose={() => setAsk(null)} run={() => sure(() => orgProjects.removeGroup(id, ask.group!))}>
          <p>The people in {ask.name} lose the role it gives them on {name}. Those with a role of their own keep that one.</p>
        </Confirm>
      )}
      {ask?.what === "archive" && (
        <Confirm title={`Archive ${name} for everyone?`} verb="Archive" onClose={() => setAsk(null)} run={() => sure(() => orgProjects.archive(id))}>
          <p>Everyone on the project can still read it, and no one can change it. They keep their roles, and an owner can restore it.</p>
        </Confirm>
      )}
    </section>
  );
}

/** The person this console acts for, by the id in its certificate. */
const controllerPerson = () => (controller ? tunnel.actsFor(controller.org)?.id : undefined);

function AddGroup({ taken, roles, role, onRole, busy, onAdd }: { taken: string[]; roles: string[]; role: string; onRole: (r: string) => void; busy: boolean; onAdd: (id: string) => Promise<boolean> }) {
  const { data } = useOrgAnswer(orgGroups.list, often);
  const [pick, setPick] = useState("");
  const free = (data?.workgroups ?? []).filter((g) => !taken.includes(g.id));
  if (!free.length) return data && !taken.length ? <p className="org-quiet">Your organization has no workgroups yet. You can make one on its page, under Workgroups.</p> : null;
  return (
    <LineForm verb="Add" busy={busy} ready={!!pick} onSubmit={() => void onAdd(pick).then((ok) => ok && setPick(""))}>
      <select aria-label="Workgroup to add" value={pick} onChange={(e) => setPick(e.target.value)}>
        <option value="">a workgroup</option>
        {free.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
      </select>
      <RolePick label="Its role" value={role} roles={roles} busy={busy} onPick={onRole} />
    </LineForm>
  );
}

/** Each pattern's newest version that isn't withdrawn, by name. */
export function listed(c: CatalogAnswer): { name: string; version: number | null; by: string; on: string }[] {
  const names = [...new Set(c.standards.map((s) => s.name))].sort();
  return names.map((name) => {
    const all = c.standards.filter((s) => s.name === name).sort((a, b) => b.version - a.version);
    const s = all.find((x) => !x.withdrawn_on);
    return { name, version: s?.version ?? null, by: (s ?? all[0]!).added_by, on: (s ?? all[0]!).added_on };
  });
}

function Catalog({ id }: { id: string }) {
  const { data, error, none, act } = useOrgAnswer(useCallback(() => orgProjects.catalog(id), [id]), often);
  const { busy, error: err, run } = useAct();
  const stale = useStale("require", data?.new_sign_in);
  if (none || (!data && !error)) return null;
  const rows = data ? listed(data) : [];
  const may = !!data?.may.includes("require");
  return (
    <section className="brief-card org-people" aria-label="Catalog">
      <div className="brief-card-head">
        <span className="brief-card-title">Catalog</span>
        <span className="mono-meta">what your organization lists and requires</span>
      </div>
      <div className="brief-card-body">
        {error && <div className="error-bar" role="alert">{error}</div>}
        <ChangeError error={err} />
        {data?.why_not?.require && <p className="org-quiet">{data.why_not.require}</p>}
        {may && stale && <OpenChange act="require" needs={data!.new_sign_in!} onClick={() => {}}>Require a pattern</OpenChange>}
        {data && !rows.length && <p className="org-quiet">It lists no pattern yet. Publishing a pattern here lists it.</p>}
        {rows.map((p) => {
          // One requirement a pattern: asking again changes whom it's of.
          const req = data!.required.find((r) => r.name === p.name);
          const of = req ? (req.workgroup?.id ?? "all") : "";
          const pick = (to: string) => void run(() => act(() => (to ? orgProjects.require(id, p.name, to === "all" ? undefined : to) : orgProjects.stopRequiring(id, p.name))));
          return (
            <div className="org-person" key={p.name}>
              <div className="org-what">
                <b>{p.name}</b> <span className="org-quiet">{p.version ? `version ${p.version}` : "withdrawn"}</span>
                <p className="org-quiet">Added by {p.by} on {p.on}</p>
                {req && <p>Required of {req.workgroup ? `projects that ${req.workgroup.name} is on` : "every project"}, by {req.set_by} since {req.since}</p>}
              </div>
              <div className="org-acts">
                {may && !stale && (p.version || req) && (
                  <select aria-label={`Who has to use ${p.name}`} value={of} disabled={busy} onChange={(e) => pick(e.target.value)}>
                    <option value="">not required</option>
                    <option value="all">required of every project</option>
                    {req?.workgroup && !data!.workgroups.some((g) => g.id === of) && <option value={of}>required of {req.workgroup.name}'s projects</option>}
                    {data!.workgroups.map((g) => <option key={g.id} value={g.id}>required of {g.name}'s projects</option>)}
                  </select>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}
