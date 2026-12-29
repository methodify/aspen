// The organization's workgroups (w-71c9): groups of people that a project
// can give a role to. Everyone signed in sees them all; a workgroup's
// owners change it, and one that follows the directory gets its people
// from there.
import { useCallback, useState } from "react";
import { LOOK, orgGroups, useOrgAnswer, type WorkgroupsAnswer } from "../orgApi";
import { Confirm, LineForm, useChange } from "../orgParts";

const often = () => LOOK;
const many = (n: number, one: string, more: string) => `${n} ${n === 1 ? one : more}`;

export function Workgroups({ list, me }: { list: ReturnType<typeof useOrgAnswer<WorkgroupsAnswer>>; me: string }) {
  const { data, error, refresh } = list;
  const { busy, err, run } = useChange();
  const [name, setName] = useState("");
  const [open, setOpen] = useState<string | null>(null);
  const create = () =>
    void run(async () => {
      const g = await orgGroups.create(name.trim());
      setName("");
      setOpen(g.workgroup.id);
      await refresh();
    });
  return (
    <section className="set-card org-card org-people" aria-label="Workgroups">
      <h3>Workgroups</h3>
      <p className="org-quiet">A project can give a workgroup a role, and everyone in it has that role there. Owning a workgroup gives no role on a project.</p>
      {(err ?? error) && <div className="error-bar" role="alert">{err ?? error}</div>}
      {data?.workgroups.length === 0 && <p className="org-quiet">Your organization has none yet.</p>}
      {data?.workgroups.map((g) => (
        <div key={g.id} className="org-group">
          <button type="button" className="org-group-head" aria-expanded={open === g.id} onClick={() => setOpen(open === g.id ? null : g.id)}>
            <b>{g.name}</b>
            {g.mine && <span className="chip">you're in it</span>}
            {g.kind === "directory" && <span className="chip">directory</span>}
            <span className="org-quiet">
              {many(g.members, "person", "people")} · {many(g.projects, "project", "projects")}
              {g.owners.length > 0 && ` · owned by ${g.owners.join(", ")}`}
            </span>
          </button>
          {open === g.id && <Group id={g.id} me={me} onList={() => void refresh()} onGone={() => { setOpen(null); void refresh(); }} />}
        </div>
      ))}
      {data?.may.includes("create") && (
        <LineForm verb="Create" busy={busy} ready={!!name.trim()} onSubmit={create}>
          <input aria-label="Name of a new workgroup" placeholder="a new workgroup's name" maxLength={80} value={name} onChange={(e) => setName(e.target.value)} />
        </LineForm>
      )}
    </section>
  );
}

function Group({ id, me, onList, onGone }: { id: string; me: string; onList: () => void; onGone: () => void }) {
  const { data, error, act } = useOrgAnswer(useCallback(() => orgGroups.get(id), [id]), often);
  const { busy, err, run, say } = useChange();
  const [email, setEmail] = useState("");
  const [name, setName] = useState<string | null>(null);
  const [ask, setAsk] = useState<{ person: string; name: string } | "delete" | null>(null);
  if (!data) return error ? <div className="error-bar" role="alert">{error}</div> : <p className="org-quiet">Asking the organization…</p>;
  const g = data.workgroup;
  const change = async (f: Parameters<typeof act>[0]) => {
    const ok = await run(() => act(f));
    if (ok) onList();
    return ok;
  };
  const may = (w: string) => data.may.includes(w);
  return (
    <div className="org-group-body">
      {err && <div className="error-bar" role="alert">{err}</div>}
      {g.kind === "directory" && <p className="org-quiet">Follows {g.directory_name ?? "a group"} in the directory{g.synced ? `, last read ${g.synced.slice(0, 10)}` : ""}. Its people come from there.</p>}
      {g.sync_error && <p className="org-must">{g.sync_error}</p>}
      {data.members.map((m) => (
        <div className="org-person" key={m.person}>
          <div className="org-what">
            <b>{m.name}</b>{m.person === me && <span className="org-quiet"> you</span>}
            <p className="org-quiet">{m.email}{m.active ? "" : " · can't use Aspen now"}</p>
          </div>
          <div className="org-acts">
            {m.may.includes("set_owner") ? (
              <label className="org-check"><input type="checkbox" checked={m.owner} disabled={busy} onChange={(e) => { const owner = e.target.checked; void change(() => orgGroups.setMember(id, m.email, owner)); }} /> owner</label>
            ) : (
              m.owner && <span className="chip">owner</span>
            )}
            {(m.may.includes("remove") || m.why_not.remove) && (
              <button className="btn danger quiet sm" disabled={busy} aria-label={`Remove ${m.name}`} onClick={() => (m.may.includes("remove") ? setAsk({ person: m.person, name: m.name }) : say(m.why_not.remove!))}>Remove</button>
            )}
          </div>
        </div>
      ))}
      {may("add_member") && (
        <LineForm verb="Add" busy={busy} ready={!!email.trim()} onSubmit={() => void change(() => orgGroups.setMember(id, email.trim(), false)).then((ok) => ok && setEmail(""))}>
          <input type="email" aria-label="Email of the person to add" placeholder="someone's email" value={email} onChange={(e) => setEmail(e.target.value)} />
        </LineForm>
      )}
      <p className="org-quiet">{data.projects.length ? `On ${data.projects.map((p) => `${p.name} (${p.role})`).join(", ")}` : "On no project yet. A project's owner adds it, under People on the project's Brief."}</p>
      {name !== null && (
        <LineForm verb="Rename" busy={busy} ready={!!name.trim() && name.trim() !== g.name} onSubmit={() => void change(() => orgGroups.rename(id, name.trim())).then((ok) => ok && setName(null))}>
          <input aria-label="New name" maxLength={80} value={name} onChange={(e) => setName(e.target.value)} autoFocus />
        </LineForm>
      )}
      {(may("rename") || may("delete")) && (
        <div className="org-foot">
          {may("rename") && name === null && <button className="btn ghost sm" onClick={() => setName(g.name)}>Rename</button>}
          {may("delete") && <button className="btn danger quiet sm" disabled={busy} onClick={() => setAsk("delete")}>Delete the workgroup</button>}
        </div>
      )}
      {ask === "delete" && (
        <Confirm title={`Delete ${g.name}?`} verb="Delete" onClose={() => setAsk(null)} run={async () => { await orgGroups.remove(id); onGone(); }}>
          <p>{data.projects.length ? `Its people lose the role it gives them on ${data.projects.map((p) => p.name).join(", ")}. Those with a role of their own keep that one.` : "It's on no project."} You can't undo this.</p>
        </Confirm>
      )}
      {ask && ask !== "delete" && (
        <Confirm title={`Remove ${ask.name}?`} verb="Remove" onClose={() => setAsk(null)} run={async () => { await act(() => orgGroups.removeMember(id, ask.person)); onList(); }}>
          <p>{ask.name} loses each role that {g.name} gives them, unless they have one of their own or through another workgroup.</p>
        </Confirm>
      )}
    </div>
  );
}
