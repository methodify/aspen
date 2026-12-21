// Mesh → People: who is on this mesh, from the root-signed directory
// (PROPOSALS-2026-12-I Part 2 §5.1), and on the node that holds the root
// key, every console it certified. Read-only: people and consoles change
// through the root's shell (`aspen people …`, `aspen consoles …`).

import { api, type MeshPeople as Data } from "../api";
import { relTime } from "../components";
import { usePoll } from "../hooks";

function day(epoch: number): string {
  return new Date(epoch * 1000).toISOString().slice(0, 10);
}

export default function MeshPeople() {
  const poll = usePoll(api.meshPeople, 30000);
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
      {d.without_part2.length > 0 && (
        <p className="mach-note">
          People can't be added until every node runs this version. Update first: {d.without_part2.join(", ")}.
        </p>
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
