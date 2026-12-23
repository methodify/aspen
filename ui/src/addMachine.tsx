// Add a machine to the organization from its console (w-3bf4): the person
// runs `aspen login` on the machine, enters the code it shows here, checks
// that both show the same key, and approves. The controller's own page
// (`/add`) does the same.
import { useState } from "react";
import { Modal } from "./channels";
import { decideMachine, machineCode, waitingMachine, type Decided, type WaitingMachine } from "./grove";
import { asPerson, controller } from "./orgConsole";

/** What the machine becomes. */
export function becomes(m: Pick<WaitingMachine, "kind" | "service">): string {
  if (m.kind !== "service") return "One of your machines. Agents on it act for you.";
  return m.service === "project-home"
    ? "A project home: a machine of the organization's, with no person. It keeps projects and runs no agents."
    : `A machine of the organization's, with no person (${m.service ?? "service"}).`;
}

export function outcome(d: Decided): string {
  if (d.decided === "denied") return `${d.name} was denied. It wasn't added.`;
  if (d.decided === "signed_in") return `${d.name} is signed in again.`;
  return `${d.name} was added. It appears under Machines when it connects, usually within a minute.`;
}

const said = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function AddMachine({ onClose }: { onClose: () => void }) {
  const [typed, setTyped] = useState("");
  const [m, setM] = useState<WaitingMachine | null>(null);
  const [done, setDone] = useState<Decided | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const code = machineCode(typed);
  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setErr(null);
    try {
      await f();
    } catch (e) {
      setErr(said(e));
    } finally {
      setBusy(false);
    }
  };
  const find = () => run(async () => setM(await asPerson((api) => waitingMachine(api, code))));
  const decide = (how: "approve" | "deny") =>
    run(async () => setDone(await asPerson((api, csrf) => decideMachine(api, csrf, m!.code, how))));
  const again = () => {
    setTyped("");
    setM(null);
    setDone(null);
    setErr(null);
  };
  return (
    <Modal title="Add a machine" onClose={onClose} guard={!!m && !done}>
      <div className="signin-dialog">
        {done ? (
          <>
            <p>{outcome(done)}</p>
            <div className="signin-actions">
              <button className="btn ghost" onClick={again}>Add another</button>
              <button className="btn primary" onClick={onClose}>Done</button>
            </div>
          </>
        ) : !m ? (
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (code && !busy) void find();
            }}
          >
            <ol className="signin-steps">
              <li>
                On the machine, run <code>aspen login {controller?.api}</code>.
              </li>
              <li>
                Enter the code it shows.
                <div className="signin-code">
                  <input value={typed} onChange={(e) => setTyped(e.target.value)} placeholder="ABCD-EFGH" aria-label="code" autoFocus autoComplete="off" autoCapitalize="characters" spellCheck={false} />
                  <button type="submit" className="btn primary" disabled={!code || busy}>{busy ? "Looking…" : "Continue"}</button>
                </div>
              </li>
            </ol>
          </form>
        ) : (
          <>
            <dl className="add-machine">
              <dt>Name</dt>
              <dd className="mono">{m.name}</dd>
              <dt>Joins as</dt>
              <dd>{becomes(m)}</dd>
              <dt>Its key</dt>
              <dd className="mono add-machine-key">{m.fingerprint}</dd>
            </dl>
            {m.may_approve ? (
              <p>Approve only if the machine's terminal shows the same key.</p>
            ) : (
              <p>Only an administrator can approve this machine.</p>
            )}
            <div className="signin-actions">
              <button className="btn ghost" disabled={busy} onClick={again}>Another code</button>
              {m.may_approve && (
                <>
                  <button className="btn" disabled={busy} onClick={() => void decide("deny")}>Deny</button>
                  <button className="btn primary" disabled={busy} onClick={() => void decide("approve")}>Approve</button>
                </>
              )}
            </div>
          </>
        )}
        {err && <div className="error-text">{err}</div>}
      </div>
    </Modal>
  );
}
