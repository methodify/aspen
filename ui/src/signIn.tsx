// Model sign-in from the console (PROPOSALS-2026-12-I §I2). Each node
// reports whether each runtime is signed in and when the sign-in ends.
// From here you can start the runtime's own sign-in on any node: the node
// runs the program, sends back the address it prints, and passes the code
// you paste from the provider's page to the program. The credential never
// leaves the node, and neither the address nor the code is kept.

import { Fragment, useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { api, type Notice, type SignInJob, type SignInStatus } from "./api";
import { Modal } from "./channels";
import { useNodeName } from "./nodeName";
import { removeCommands, trustDetail, trustRepoLink } from "./trustNotice";

/** "Claude", "Codex". */
export function runtimeName(harness: string): string {
  return harness === "codex" ? "Codex" : harness === "agy" ? "agy" : "Claude";
}

/** "in 16d 4h" / "in 3h" / "in 12m". */
function inTime(at: number): string {
  const s = Math.max(0, at - Date.now() / 1000);
  if (s >= 86400) return `in ${Math.floor(s / 86400)}d ${Math.floor((s % 86400) / 3600)}h`;
  if (s >= 3600) return `in ${Math.floor(s / 3600)}h`;
  return `in ${Math.max(1, Math.floor(s / 60))}m`;
}

/** Ending within three days: the node raises a notice from then. */
export const WARN_SECS = 3 * 86400;

export function signInLevel(st: SignInStatus): "out" | "held" | "ending" | "ok" {
  if (!st.signed_in) return "out";
  if (st.held_from) return "held";
  if (st.ends_at != null && st.ends_at - Date.now() / 1000 < WARN_SECS) return "ending";
  return "ok";
}

/** "signed in · ends in 16d 4h" / "not signed in". */
export function signInWords(st: SignInStatus): string {
  if (!st.signed_in) return "not signed in";
  if (st.held_from) return `signed in to ${st.account ?? "another account"} · waits for you`;
  if (st.ends_at == null) return "signed in";
  if (st.ends_at <= Date.now() / 1000) return "sign-in ended";
  return `signed in · ends ${inTime(st.ends_at)}`;
}

/** "ana@acme.test · Acme", or what of it the node says. Claude names a
 *  personal account's organization after its address: that says nothing
 *  more, so it's left out. */
export function accountWords(st: SignInStatus): string {
  if (!st.signed_in) return "";
  const org = st.org_name && !st.org_name.includes("@") ? st.org_name : null;
  return [st.account, org].filter(Boolean).join(" · ");
}

function signInTitle(st: SignInStatus): string {
  const how = [accountWords(st), st.method, st.plan].filter(Boolean).join(", ");
  const when = st.ends_at ? `\nEnds ${new Date(st.ends_at * 1000).toLocaleString()}.` : "";
  return `${runtimeName(st.harness)}${how ? ` (${how})` : ""}${when}\nChecked ${new Date(st.checked_at * 1000).toLocaleTimeString()}.`;
}

/** One line per runtime for a node: its sign-in and a sign in action. */
export function SignInRows({ node, list, self, onSignIn }: { node: string; list: SignInStatus[]; self: boolean; onSignIn: (harness: string) => void }) {
  const where = useNodeName(node);
  if (list.length === 0) return null;
  return (
    <>
      {list.map((st) => {
        const lv = signInLevel(st);
        return (
          <div key={st.harness} className={`signin-row signin-${lv}`} title={signInTitle(st)}>
            <span className="signin-dot" aria-hidden />
            <span>{runtimeName(st.harness)}</span>
            <span className="signin-text">
              <span className="mono-meta">{signInWords(st)}</span>
              {accountWords(st) && <span className="mono-meta signin-who">{accountWords(st)}</span>}
            </span>
            <span className="spacer" />
            {lv === "held" && <ConfirmAccount node={node} self={self} st={st} />}
            <button
              className={`btn sm${lv === "ok" ? " ghost" : ""}`}
              onClick={() => onSignIn(st.harness)}
              title={`Run ${runtimeName(st.harness)}'s own sign-in on ${where}`}
            >
              {lv === "ok" ? "sign in again" : "sign in"}
            </button>
          </div>
        );
      })}
    </>
  );
}

/** Confirm the account a console signed a node in to, so its agents carry
 * on (PROPOSALS-2026-12-I Part 2 §5.3). */
export function ConfirmAccount({ node, self, st, onDone }: { node: string; self: boolean; st: SignInStatus; onDone?: () => void }) {
  const where = useNodeName(node);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const confirm = async () => {
    setBusy(true);
    setErr(null);
    try {
      await api.signinConfirm(self ? undefined : node, st.harness);
      onDone?.();
    } catch (e) {
      setErr(e instanceof Error ? e.message : "failed");
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      {err && <span className="error-text">{err}</span>}
      <button
        className="btn primary sm"
        disabled={busy}
        onClick={() => void confirm()}
        title={`Let the agents on ${where} work with ${st.account ?? "the new account"}. To go back to ${st.held_from}, sign in again with it instead.`}
      >
        {busy ? "confirming…" : "confirm account"}
      </button>
    </>
  );
}

/** The sign-in exchange with one node. */
export function SignInDialog({ node, self, harness, onClose }: { node: string; self: boolean; harness: string; onClose: () => void }) {
  const who = runtimeName(harness);
  const where = useNodeName(self ? "" : node);
  const target = self ? undefined : node;
  const [job, setJob] = useState<SignInJob | null>(null);
  const [running, setRunning] = useState<SignInJob | null>(null);
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  // A sign-in already running there (from another console, or this one
  // before a reload): its address isn't sent again, so it can only be
  // cancelled.
  useEffect(() => {
    void api
      .signin(target)
      .then((r) => setRunning(r.job && ["starting", "waiting", "checking"].includes(r.job.state) ? r.job : null))
      .catch(() => {});
  }, [target]);

  // While the node checks the code, follow it.
  useEffect(() => {
    if (job?.state !== "checking") return;
    const t = window.setInterval(() => {
      void api
        .signin(target)
        .then((r) => {
          if (r.job?.id !== job.id) {
            // The node restarted, or someone started another sign-in there.
            setJob({ ...job, state: "failed", address: null, error: "The node no longer has this sign-in. Start again." });
          } else if (r.job.state !== "checking") {
            // Still waiting: the code never went in, so the address stays.
            setJob({ ...r.job, address: r.job.state === "waiting" ? job.address : null });
            if (r.job.state === "done") setErr(null);
          }
        })
        .catch(() => {});
    }, 2000);
    return () => window.clearInterval(t);
  }, [job?.state, job?.id, target]);

  async function run(f: () => Promise<{ job: SignInJob }>) {
    setBusy(true);
    setErr(null);
    try {
      const r = await f();
      setJob(r.job);
      setRunning(null);
    } catch (e) {
      setErr(e instanceof Error ? e.message : "failed");
    } finally {
      setBusy(false);
    }
  }

  const start = () => void run(() => api.signinStart(target, harness));
  const send = () => {
    if (!job || !code.trim()) return;
    const c = code;
    const id = job.id;
    setCode("");
    // The node answers when the program finishes, which can take most of a
    // minute: say so at once.
    setJob({ ...job, state: "checking" });
    void run(() => api.signinCode(target, id, c));
  };
  const cancel = async (id: string) => {
    setBusy(true);
    try {
      await api.signinCancel(target, id);
    } catch {
      /* already over */
    }
    setBusy(false);
    setJob(null);
    setRunning(null);
  };
  const close = () => {
    // Leaving mid-way stops the program on the node.
    if (job && (job.state === "waiting" || job.state === "starting")) void api.signinCancel(target, job.id).catch(() => {});
    onClose();
  };

  return (
    <Modal title={`Sign in to ${who} on ${where}`} onClose={close} guard={job?.state === "waiting"}>
      <div className="signin-dialog">
        {!job && (
          <>
            <p>
              The node runs {who}'s own sign-in. You sign in on the provider's page, then paste the code it shows here. The sign-in stays on {where}: Aspen passes the address and the code over the console's encrypted link, and keeps neither.
            </p>
            <p className="mono-meta">The agents on {where} then use the account you sign in with.</p>
            {running ? (
              <div className="signin-running">
                <span>
                  A sign-in that {running.by} started is already running there. To start a new one, cancel it.
                </span>
                <button className="btn sm" disabled={busy} onClick={() => void cancel(running.id)}>cancel it</button>
              </div>
            ) : (
              <div className="signin-actions">
                <button className="btn primary sm" disabled={busy} onClick={start}>{busy ? "starting…" : "Start sign-in"}</button>
              </div>
            )}
          </>
        )}
        {job?.state === "waiting" && (
          <>
            <ol className="signin-steps">
              <li>
                {job.address ? (
                  <a href={job.address} target="_blank" rel="noreferrer noopener">Open {who}'s sign-in page</a>
                ) : (
                  <span>The node didn't send the address.</span>
                )}{" "}
                and sign in with the account the agents on {where} should use.
              </li>
              {job.takes_code && (
                <li>
                  Paste the code the page shows:
                  <form
                    className="signin-code"
                    onSubmit={(e) => {
                      e.preventDefault();
                      send();
                    }}
                  >
                    <input
                      value={code}
                      onChange={(e) => setCode(e.target.value)}
                      placeholder="code from the sign-in page"
                      autoComplete="off"
                      spellCheck={false}
                      autoFocus
                    />
                    <button className="btn primary sm" disabled={busy || !code.trim()}>Finish sign-in</button>
                  </form>
                </li>
              )}
            </ol>
            <div className="signin-actions">
              <button className="btn ghost sm" disabled={busy} onClick={() => void cancel(job.id)}>cancel</button>
            </div>
          </>
        )}
        {job?.state === "checking" && (
          <>
            <p className="signin-finishing" role="status">
              Finishing the sign-in on {where}. This can take a minute, and you don't need a new code.
            </p>
            <div className="signin-actions">
              <button className="btn ghost sm" onClick={() => void cancel(job.id)}>cancel</button>
            </div>
          </>
        )}
        {job?.state === "done" && (
          <>
            <p>
              {who} is signed in on {where}. Agents the sign-in paused continue, unless the account changed: then they wait until you confirm it.
            </p>
            <div className="signin-actions">
              <button className="btn primary sm" onClick={onClose}>Done</button>
            </div>
          </>
        )}
        {(job?.state === "failed" || job?.state === "cancelled") && (
          <>
            <p className="error-text">{job.state === "cancelled" ? "The sign-in was cancelled." : job.error ?? "The sign-in didn't finish."}</p>
            <div className="signin-actions">
              <button className="btn primary sm" disabled={busy} onClick={() => { setJob(null); start(); }}>Try again</button>
              <button className="btn ghost sm" onClick={onClose}>Close</button>
            </div>
          </>
        )}
        {err && <p className="error-text">{err}</p>}
      </div>
    </Modal>
  );
}

/** Now → Needs you: a node whose sign-in ended or ends soon. */
export function SignInCard({ st, onDone }: { st: SignInStatus & { node: string; self: boolean }; onDone?: () => void }) {
  const [open, setOpen] = useState(false);
  const lv = signInLevel(st);
  const where = useNodeName(st.node);
  return (
    <div className="need-card need-cue" style={{ flexWrap: "wrap" }}>
      <span className="chip mono" style={{ color: lv === "out" || lv === "held" ? "var(--sig-error)" : "var(--sig-normal)" }}>sign-in</span>
      <span>
        {lv === "out"
          ? `${runtimeName(st.harness)} isn't signed in on ${where}. Its agents there can't work until you sign in.`
          : lv === "held"
            ? `A console signed ${where} in to ${st.account ?? "another account"}, not ${st.held_from}. Its ${runtimeName(st.harness)} agents start no turn until you confirm the account.`
            : `${runtimeName(st.harness)}'s sign-in on ${where} ${signInWords(st).replace("signed in · ", "")}.`}
      </span>
      <span style={{ flex: 1 }} />
      {lv === "held" && <ConfirmAccount node={st.node} self={st.self} st={st} onDone={onDone} />}
      <button className="btn sm" onClick={() => setOpen(true)}>sign in</button>
      {open && <SignInDialog node={st.node} self={st.self} harness={st.harness} onClose={() => setOpen(false)} />}
    </div>
  );
}

/** Now → Needs you: trust-class actions done from a console (Part 2
 * §5.3), so a quiet change from a lost console can't go unnoticed. */
export function TrustCard({ list, onDone }: { list: Notice[]; onDone: () => void }) {
  const [busy, setBusy] = useState(false);
  if (list.length === 0) return null;
  const commands = removeCommands(list);
  const dismiss = async () => {
    setBusy(true);
    try {
      await api.trustSeen();
    } finally {
      setBusy(false);
      onDone();
    }
  };
  return (
    <div className="need-card need-cue" style={{ flexWrap: "wrap", alignItems: "flex-start" }}>
      <span className="chip mono">console</span>
      <div style={{ display: "flex", flexDirection: "column", gap: 8, flex: 1, minWidth: 0 }}>
        {list.slice(-5).map((n) => {
          const repo = trustRepoLink(n);
          return (
            <div key={`${n.node ?? ""}:${n.id}`} title={n.body ?? undefined}>
              {n.title} <span className="mono-meta">{new Date(n.ts * 1000).toLocaleString()}</span>
              {trustDetail(n).map((d, i) => (
                <div key={i} className="mono-meta" style={{ overflowWrap: "anywhere" }}>
                  {d}
                  {i === 0 && repo && <> · <Link to={repo}>open the repo</Link></>}
                </div>
              ))}
            </div>
          );
        })}
        {list.length > 5 && <span className="mono-meta">and {list.length - 5} more</span>}
        {commands.length > 0 && (
          <span className="mono-meta">
            If you didn't do this, remove that console. On the machine that holds the mesh's root key, run{" "}
            {commands.map((c, i) => (
              <Fragment key={c}>
                {i > 0 && " or "}
                <code style={{ userSelect: "all" }}>{c}</code>
              </Fragment>
            ))}
            .
          </span>
        )}
      </div>
      <button className="btn sm" disabled={busy} onClick={() => void dismiss()}>that was me</button>
    </div>
  );
}
