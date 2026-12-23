// Mesh → Machines, below the cards: Claude, Codex, and agy on every
// machine, which version each has, and updating them (Proposal 2026-12-M).

import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { api, type MeshHostNode, type RuntimeOverview, type RuntimeRun } from "../api";
import { relTime } from "../components";
import { RUNTIMES, againLine, behindOn, cellOf, endingOf, published } from "../runtimeCell";
import { runtimeName } from "../signIn";

function secs(from: number): string {
  const s = Math.max(0, Math.round(Date.now() / 1000 - from));
  return s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${s % 60} s`;
}

function CellView({ n, harness, newest, known, onChange }: { n: MeshHostNode; harness: string; newest: string | null; known: boolean; onChange: () => Promise<unknown> | void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const c = cellOf(n, harness, newest, known);
  const st = n.runtimes?.find((r) => r.harness === harness);
  const now = Date.now() / 1000;
  const ending = c.updating ? null : endingOf(st, now);
  const again = againLine(st, now);
  const act = async (f: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await f();
      await onChange();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  const who = runtimeName(harness);
  return (
    <div className="rt-cell">
      <div className="rt-line">
        {c.version && <span className="mono rt-version">{c.version}</span>}
        {c.level === "current" && <span className="rt-ok" title="Nothing newer is known" aria-label="up to date">✓</span>}
        {c.note && <span className={c.level === "broken" ? "rt-bad" : "rt-note"}>{c.note}</span>}
        {c.updating && <span className="rt-live">updating… {secs(c.updating.started_at)}</span>}
        {c.canUpdate && (
          <button className="btn sm" disabled={busy} aria-label={`update ${who} on ${n.node}`} title={c.level === "behind" ? `Update ${who} on ${n.node} to ${newest}` : `Ask ${who}'s updater on ${n.node} for a newer version`} onClick={() => void act(() => api.runtimeUpdate(n.node, harness))}>
            update
          </button>
        )}
      </div>
      {ending && (
        <div className={ending.bad ? "rt-bad" : "rt-note"}>
          {ending.text}, {relTime(st!.run!.finished_at!)} ago
          {ending.output.length > 0 && (
            <details className="rt-out">
              <summary>what it said</summary>
              <pre>{ending.output.join("\n")}</pre>
            </details>
          )}
        </div>
      )}
      {c.stale && <div className="rt-note" title={c.staleTitle ?? undefined}>{c.stale}</div>}
      {again && (
        <div className="rt-note">
          {again.text}
          {again.left.length > 0 && (
            <details className="rt-out">
              <summary>why</summary>
              <ul>
                {again.left.map((l) => (
                  <li key={l.agent}><span className="mono">@{l.agent}</span>: {l.why}</li>
                ))}
              </ul>
            </details>
          )}
        </div>
      )}
      {c.canStartAgain && (
        <button className="btn ghost sm rt-again" disabled={busy} title="Each idle agent stops and starts again with its conversation, on the installed version. An agent that is working, waiting for you, or running something in the background is left as it is." onClick={() => void act(() => api.runtimeAgain(n.node, harness))}>
          start idle agents again
        </button>
      )}
      {error && <div className="rt-bad" role="alert">{error}</div>}
    </div>
  );
}

/** The state of "update all", and the buttons that start it. */
function UpdateAll({ nodes, o, onChange }: { nodes: MeshHostNode[]; o: RuntimeOverview; onChange: () => Promise<unknown> | void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const a = o.update_all;
  const act = async (f: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await f();
      await onChange();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  const running = a && !a.finished_at;
  const offers = RUNTIMES.map((h) => ({ h, on: behindOn(nodes, h, o.newest[h] ?? null, published(o, h)) })).filter((x) => x.on.length > 1);
  if (!a && offers.length === 0) return null;
  return (
    <div className="rt-all">
      {running && (
        <>
          <span className="rt-live">
            Updating {runtimeName(a.harness)}, one machine at a time: {a.done.length} of {a.order.length} done{a.current ? `, now ${a.current}` : ""}
          </span>
          <button className="btn sm" disabled={busy} title="The machine being updated finishes; the rest are left" onClick={() => void act(api.runtimeUpdateAllStop)}>stop after this one</button>
        </>
      )}
      {a && !running && (
        <span className={a.failed ? "rt-bad" : "rt-note"}>
          {a.failed
            ? `Updating ${runtimeName(a.harness)} everywhere stopped at ${a.failed[0]}: ${a.failed[1]}. ${a.done.length} of ${a.order.length} done.`
            : `${a.stopped ? "You stopped updating" : "Updated"} ${runtimeName(a.harness)}${a.stopped ? ":" : " on"} ${a.done.length} of ${a.order.length} machines${a.stopped ? " done" : ""}, ${relTime(a.finished_at!)} ago.`}
        </span>
      )}
      {!running && offers.map(({ h, on }) => (
        <button key={h} className="btn sm" disabled={busy} title={`One machine at a time, stopping at the first failure: ${on.join(", ")}`} onClick={() => void act(() => api.runtimeUpdateAll(h))}>
          update {runtimeName(h)} on {on.length} machines
        </button>
      ))}
      {error && <span className="rt-bad" role="alert">{error}</span>}
    </div>
  );
}

export function RuntimeTable({ nodes, o, onChange }: { nodes: MeshHostNode[]; o: RuntimeOverview; onChange: () => Promise<unknown> | void }) {
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const own = nodes.find((n) => n.self);
  const read = own?.runtimes?.[0]?.checked_at;
  const live = nodes.some((n) => n.runtimes?.some((r) => r.run?.state === "running"));
  // The seconds of a running update count between polls.
  const [, tick] = useState(0);
  useEffect(() => {
    if (!live) return;
    const t = window.setInterval(() => tick((x) => x + 1), 1000);
    return () => window.clearInterval(t);
  }, [live]);
  const check = async () => {
    setChecking(true);
    setError(null);
    try {
      await api.runtimesCheck();
      await onChange();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setChecking(false);
    }
  };
  return (
    <section className="rt" aria-labelledby="rt-title">
      <div className="rt-head">
        <h2 id="rt-title">Runtimes</h2>
        <span className="spacer" />
        {read ? <span className="mono-meta">checked {relTime(read)} ago</span> : null}
        <button className="btn ghost sm" disabled={checking} onClick={() => void check()}>{checking ? "checking…" : "check now"}</button>
      </div>
      <p className="mach-note">
        The version installed on each machine. An update runs the runtime's own updater there. Running agents keep their version until they start again.
      </p>
      {error && <div className="error-inline" role="alert">{error}</div>}
      <table className="rt-table">
        <thead>
          <tr>
            <th scope="col">Machine</th>
            {RUNTIMES.map((h) => <th key={h} scope="col">{runtimeName(h)}</th>)}
          </tr>
        </thead>
        <tbody>
          <tr className="rt-newest">
            <th scope="row" title={o.newest_error ?? undefined}>Newest{o.newest_error ? " (couldn't check them all)" : ""}</th>
            {RUNTIMES.map((h) => (
              <td key={h} data-runtime={runtimeName(h)} title={!published(o, h) ? `The newest on your machines. The newest published ${runtimeName(h)} isn't known.` : h === "agy" ? "The newest on agy's release server, or on one of your machines" : "The newest on npm, or on one of your machines"}>
                <span className="mono">{o.newest[h] ?? "–"}</span>
              </td>
            ))}
          </tr>
          {nodes.map((n) => (
            <tr key={n.node} className={n.link_up === false ? "rt-off" : undefined}>
              <th scope="row" className="mono">
                {n.node}
                {n.link_up === false && n.runtimes && <span className="rt-note"> no link</span>}
              </th>
              {RUNTIMES.map((h) => (
                <td key={h} data-runtime={runtimeName(h)}>
                  <CellView n={n} harness={h} newest={o.newest[h] ?? null} known={published(o, h)} onChange={onChange} />
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      <UpdateAll nodes={nodes} o={o} onChange={onChange} />
    </section>
  );
}

/** Now → Needs you: a runtime update that ended badly. */
export function RuntimeUpdateCard({ run, onDone }: { run: RuntimeRun & { node: string; said: string }; onDone: () => void }) {
  const [busy, setBusy] = useState(false);
  const dismiss = async () => {
    setBusy(true);
    try {
      await api.runtimeDismiss(run.node, run.harness);
    } finally {
      setBusy(false);
      onDone();
    }
  };
  return (
    <div className="need-card need-cue" style={{ flexWrap: "wrap" }}>
      <span className="chip mono" style={{ color: "var(--sig-error)" }}>runtime</span>
      <div style={{ flex: 1, minWidth: 0 }}>
        {run.said}. <span className="mono-meta">{run.finished_at ? `${relTime(run.finished_at)} ago` : ""}</span>
        {run.output.length > 0 && <pre className="rt-said">{run.output.slice(-4).join("\n")}</pre>}
      </div>
      <Link className="btn sm" to="/mesh?view=machines">open Machines</Link>
      <button className="btn ghost sm" disabled={busy} onClick={() => void dismiss()}>dismiss</button>
    </div>
  );
}
