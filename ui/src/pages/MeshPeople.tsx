// Mesh → People: who is on this mesh, from the root-signed directory
// (PROPOSALS-2026-12-I Part 2 §5.1), and on the node that holds the root
// key, every console it certified. Read-only: people and consoles change
// through the root's shell (`aspen people …`, `aspen consoles …`).

import { api, type MeshPeople as Data, type MeshRoles } from "../api";
import { relTime } from "../components";
import { usePoll } from "../hooks";

/** Each person's role on each project. The mesh's owner is owner of every
 * project; anyone else holds what the project's role list gives them, and
 * a project with no list allows only the owner. */
function RolesTable({ data, people }: { data: MeshRoles | null; people: Data["people"] }) {
  if (!data) return null;
  const projects = data.projects ?? data.lists.map((l) => ({ id: l.project, name: l.project_name }));
  if (projects.length === 0) return null;
  const listOf = (id: string) => data.lists.find((l) => l.project === id);
  const others = people.filter((p) => !p.owner);
  return (
    <section className="mach mach-calm">
      <div className="mach-head">
        <span className="mach-name">Roles</span>
        <span className="spacer" />
        <span className="mono-meta">changed with aspen roles set, where the root key is</span>
      </div>
      <table className="people-table">
        <thead>
          <tr>
            <th>Project</th>
            {people.filter((p) => p.owner).map((p) => (
              <th key={p.id}>{p.name}</th>
            ))}
            {others.map((p) => (
              <th key={p.id}>{p.name}</th>
            ))}
            <th>List</th>
          </tr>
        </thead>
        <tbody>
          {projects.map((pr) => {
            const l = listOf(pr.id);
            return (
              <tr key={pr.id}>
                <td>{pr.name || pr.id}</td>
                {people.filter((p) => p.owner).map((p) => (
                  <td key={p.id}>owner</td>
                ))}
                {others.map((p) => (
                  <td key={p.id} className={l?.members.some((m) => m.person === p.id) ? undefined : "mono-meta"}>
                    {l?.members.find((m) => m.person === p.id)?.role ?? "none"}
                  </td>
                ))}
                <td className={l?.expired || l?.expiring ? "warn" : "mono-meta"}>
                  {!l
                    ? "no list: only the owner"
                    : l.expired
                      ? `ran out ${l.until}; members may only read until the root node runs`
                      : l.expiring
                        ? `runs out ${l.until}; it renews when the root node runs`
                        : `valid until ${l.until}`}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </section>
  );
}

function day(epoch: number): string {
  return new Date(epoch * 1000).toISOString().slice(0, 10);
}

export default function MeshPeople() {
  const poll = usePoll(api.meshPeople, 30000);
  const rolesPoll = usePoll(api.meshRoles, 30000);
  const d: Data | null = poll.data ?? null;
  if (!d) return <div className="mesh-people mono-meta">{poll.error ? `Couldn't load people: ${poll.error}` : "loading…"}</div>;
  if (!d.upgraded) {
    return (
      <div className="mesh-people">
        <section className="mach mach-none">
          <p className="mach-note">
            This mesh has one person, its owner. To add people, run <code>aspen mesh upgrade</code> on the machine that holds the
            root key, then <code>aspen people add "Name"</code>.
          </p>
        </section>
      </div>
    );
  }
  return (
    <div className="mesh-people">
      {d.without_part2.length > 0 ? (
        <p className="mach-note">
          People can't be added until every node runs this version. Update first: {d.without_part2.join(", ")}.
        </p>
      ) : (
        (d.without_sync2 ?? []).length > 0 && (
          <p className="mach-note">
            People can't be added or given roles until every node runs this version. Update first:{" "}
            {(d.without_sync2 ?? []).join(", ")}.
          </p>
        )
      )}
      <section className="mach mach-calm">
        <div className="mach-head">
          <span className="mach-name">People</span>
          <span className="spacer" />
          <span className="mono-meta">changed with aspen people add | remove, where the root key is</span>
        </div>
        <table className="people-table">
          <thead>
            <tr>
              <th>Name</th>
              <th>Address</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {d.people.map((p) => (
              <tr key={p.id}>
                <td>{p.name}</td>
                <td className="mono">{p.owner ? "@operator" : `@person:${p.handle}`}</td>
                <td>{p.owner && <span className="chip">owner</span>}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </section>
      <RolesTable data={rolesPoll.data ?? null} people={d.people} />
      {d.root_here && (
        <section className="mach mach-calm">
          <div className="mach-head">
            <span className="mach-name">Consoles</span>
            <span className="spacer" />
            <span className="mono-meta">revoke one with aspen consoles remove &lt;name&gt;</span>
          </div>
          {d.consoles.length === 0 ? (
            <p className="mach-note">No console holds a version 2 certificate yet. A console gets one the next time it connects.</p>
          ) : (
            <table className="people-table">
              <thead>
                <tr>
                  <th>Console</th>
                  <th>Person</th>
                  <th>Certificate</th>
                  <th>Connected</th>
                </tr>
              </thead>
              <tbody>
                {d.consoles.map((c) => (
                  <tr key={c.name} className={c.revoked ? "revoked" : undefined}>
                    <td className="mono">{c.name}</td>
                    <td>{c.person_name ?? "?"}</td>
                    <td>{c.revoked ? "revoked" : !c.serial ? "version 1 until it connects" : `valid until ${day(c.not_after)}`}</td>
                    <td>{c.linked ? "now" : c.last_up ? `${relTime(c.last_up)} ago` : "not seen by this node"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </section>
      )}
    </div>
  );
}
