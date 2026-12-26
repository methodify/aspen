// Bring something back from a backup (docs/BACKUP.md): open it with the
// recovery key, look at what would change, then fill in what's missing or
// go back.
import { useEffect, useRef, useState } from "react";
import { api, type BackupPlan, type BackupProject, type BackupRestored, type BackupState } from "../api";
import { Modal } from "../channels";
import { Segmented } from "../pageHead";
import { count, dayTime, madeTimes } from "./backup";
import { errText } from "./kit";
import { copyOnly, offered, stepWords, summary, type Mode } from "./restorePlan";

/** Where the dialog starts: a backup, and which way. */
export interface RestoreAt {
  id?: string;
  mode?: Mode;
}

/** `20261225T030012Z-…` in the machine's folder names: when it was made. */
const madeAt = (id: string): string => {
  const m = /^(\d{4})-?(\d\d)-?(\d\d)T(\d\d)-?(\d\d)-?(\d\d)/.exec(id);
  return m ? dayTime(Date.UTC(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6]) / 1000) : id;
};

function Steps({ p, mode }: { p: BackupProject; mode: Mode }) {
  const list = mode === "back" ? p.steps : p.steps.filter((s) => s.why === "gone" || p.state !== "here");
  const [all, setAll] = useState(false);
  if (list.length === 0) return null;
  const shown = all ? list : list.slice(0, 40);
  return (
    <details>
      <summary>What changes</summary>
      <ul>{shown.map((s, i) => <li key={i}>{stepWords(s)}</li>)}</ul>
      {list.length > shown.length && <button type="button" className="btn ghost sm" onClick={() => setAll(true)}>Show all {list.length}</button>}
      {p.lost.length > 0 && <p className="bk-bad">The backup doesn't have the content of {p.lost.join(", ")}, so {p.lost.length === 1 ? "it stays" : "they stay"} as now.</p>}
    </details>
  );
}

/** What came of it, in words. */
export function restoredLine(r: BackupRestored): { text: string; bad?: boolean } {
  const did = [
    r.projects.length > 0 && count(r.projects.length, "project"),
    r.agents.length > 0 && count(r.agents.length, "agent"),
    r.conversations > 0 && count(r.conversations, "conversation"),
    r.shared > 0 && count(r.shared, "template or skill", "templates and skills"),
  ].filter(Boolean);
  const what = did.length > 0 ? did.join(", ") : "Nothing";
  const text = r.back ? `${what} went back to ${madeAt(r.backup)}.` : `${what} came back from the backup of ${madeAt(r.backup)}.`;
  if (r.failed.length === 0) return { text };
  return { text: `${text} Not done: ${r.failed.map(([n, w]) => (n ? `${n} (${w})` : w)).join("; ")}.`, bad: true };
}

export function RestoreDialog({ node, name, s, at, onClose, onDone }: { node?: string; name: string; s: BackupState; at: RestoreAt; onClose: () => void; onDone: () => void }) {
  const first = at.id ?? s.history[0]?.id ?? (s.others[0] ? `${s.others[0].part}/${s.others[0].ids[0]}` : "");
  const [from, setFrom] = useState(first);
  const [key, setKey] = useState("");
  const [mode, setMode] = useState<Mode>(at.mode ?? "fill");
  const [plan, setPlan] = useState<BackupPlan | null>(null);
  const [projects, setProjects] = useState<Set<string>>(new Set());
  const [copies, setCopies] = useState<Set<string>>(new Set());
  const [agents, setAgents] = useState<Set<string>>(new Set());
  const [conversations, setConversations] = useState(false);
  const [shared, setShared] = useState(false);
  const [sure, setSure] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [run, setRun] = useState<string | null>(null);
  const [step, setStep] = useState("Starting");
  const [out, setOut] = useState<BackupRestored | null>(null);
  const running = useRef(false);
  running.current = run !== null && out === null;

  // The machine forgets the key when the dialog goes.
  useEffect(() => () => void (running.current || api.closeBackup(node).catch(() => {})), [node]);

  useEffect(() => {
    if (!run || out) return;
    let off = false;
    const look = async () => {
      try {
        const b = await api.backup(node);
        if (off) return;
        if (b.restoring) setStep(b.restoring.step);
        if (b.restored?.run === run && !b.restoring) {
          setOut(b.restored);
          onDone();
          void api.closeBackup(node).catch(() => {});
        } else if (!b.restoring) {
          setErr(`${name} stopped before it was done. Open the backup again to see what's left.`);
          setRun(null);
          setPlan(null);
        }
      } catch {
        // It can't be reached now. The next look may work.
      }
    };
    const t = window.setInterval(() => void look(), 1000);
    return () => {
      off = true;
      window.clearInterval(t);
    };
  }, [run, out, node, name, onDone]);

  const toggle = (set: Set<string>, put: (s: Set<string>) => void, id: string, on: boolean) => {
    const n = new Set(set);
    if (on) n.add(id);
    else n.delete(id);
    put(n);
    setSure(false);
  };
  const open = async () => {
    setBusy(true);
    setErr(null);
    try {
      const cut = from.lastIndexOf("/");
      const p = await api.openBackup({ id: from.slice(cut + 1), key, part: cut < 0 ? undefined : from.slice(0, cut) }, node);
      setKey("");
      setPlan(p);
      setProjects(new Set());
      setCopies(new Set());
      setAgents(new Set());
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  };
  const start = async () => {
    if (!plan) return;
    setBusy(true);
    setErr(null);
    const back = mode === "back";
    try {
      const picked = plan.projects.filter((p) => projects.has(p.id) && offered(p, mode));
      const r = await api.restoreBackup(
        {
          session: plan.session,
          back,
          projects: picked.map((p) => ({ id: p.id, mark: p.mark, copy: copyOnly(p) || copies.has(p.id) })),
          agents: back ? [] : [...agents],
          conversations: !back && conversations,
          shared: !back && shared,
        },
        node,
      );
      setRun(r.run);
    } catch (e) {
      setErr(errText(e));
      setSure(false);
      // Something may have changed since: show how it is now.
      const now = await api.planBackup(plan.session, node).catch(() => null);
      if (now) setPlan(now);
    } finally {
      setBusy(false);
    }
  };

  const times = madeTimes(s.history);
  const title = plan ? `Backup of ${dayTime(plan.at)}` : `Bring something back on ${name}`;
  if (out) {
    const r = restoredLine(out);
    const lost = out.projects.flatMap((p) => p.lost.map((f) => `${p.name}: ${f}`));
    return (
      <Modal title={title} onClose={onClose}>
        <div className="set-copy" role="status">
          <p className={r.bad ? "bk-bad" : undefined}>{r.text}</p>
          {lost.length > 0 && <p className="bk-bad">The backup didn't have the content of {lost.join(", ")}.</p>}
          {out.agents.length > 0 && <p>The agents are stopped. Start one when you want it to go on.</p>}
          {out.safety && <p>To undo this, select <b>Undo</b> on the Backup page. It opens the backup made right before this one, marked "before going back" in the list and kept for 30 days.</p>}
          <div className="set-acts"><button type="button" className="btn primary" onClick={onClose}>Done</button></div>
        </div>
      </Modal>
    );
  }
  if (run)
    return (
      <Modal title={title} onClose={onClose}>
        <div className="set-copy" role="status">
          <p>{step}…</p>
          <p className="set-note">You can close this. {name} goes on, and says here how it went.</p>
        </div>
      </Modal>
    );
  if (!plan)
    return (
      <Modal title={title} onClose={onClose}>
        <form
          className="set-copy bk-open"
          onSubmit={(e) => {
            e.preventDefault();
            void open();
          }}
        >
          <p className="set-note">Nothing changes until you've seen what would.</p>
          <div>
            <label htmlFor="bk-from">Backup</label>
            <select id="bk-from" value={from} onChange={(e) => setFrom(e.target.value)}>
              <optgroup label={name}>
                {s.history.map((b) => <option key={b.id} value={b.id}>{times.get(b.id) + (b.why ? `, ${b.why}` : "")}</option>)}
              </optgroup>
              {s.others.map((o) => (
                <optgroup key={o.part} label={o.part}>
                  {o.ids.map((id) => <option key={id} value={`${o.part}/${id}`}>{madeAt(id)}</option>)}
                </optgroup>
              ))}
            </select>
          </div>
          <div>
            <label htmlFor="bk-key">Recovery key</label>
            <input id="bk-key" className="mono" value={key} autoComplete="off" spellCheck={false} placeholder="XXXX-XXXX-XXXX-…" onChange={(e) => setKey(e.target.value)} />
            <small>{name} uses it to open the backup, and forgets it when you close this.</small>
          </div>
          {err && <p className="set-said bad" role="alert">{err}</p>}
          <div className="set-acts">
            <button type="button" className="btn" onClick={onClose}>Cancel</button>
            <button type="submit" className="btn primary" disabled={busy || !from || !key.trim()}>{busy ? "Opening…" : "Open"}</button>
          </div>
        </form>
      </Modal>
    );

  const list = plan.projects.filter((p) => offered(p, mode));
  const same = plan.projects.length - list.length;
  const nShared = plan.templates.length + plan.skills.length;
  const fill = mode === "fill";
  const picked = list.filter((p) => projects.has(p.id));
  const any = picked.length > 0 || (fill && (agents.size > 0 || conversations || shared));
  const goes = picked.filter((p) => !copies.has(p.id) && !copyOnly(p)).map((p) => [p, p.steps.filter((x) => x.why === "added").length] as const).filter(([, n]) => n > 0);
  return (
    <Modal title={title} onClose={onClose}>
      <div className="set-copy">
        <Segmented<Mode> label="What to do" value={mode} onChange={(m) => { setMode(m); setSure(false); }} items={[{ id: "fill", label: "Fill in what's missing" }, { id: "back", label: "Go back" }]} />
        <p className="set-note">
          {fill
            ? "What's gone comes back. What's here now stays as it is."
            : "A project you pick reads as it did then, on every machine. What was made since goes away. Agents' conversations and repositories don't change."}
        </p>
        {list.map((p) => (
          <div key={p.id} className="bk-pick">
            <label>
              <input type="checkbox" checked={projects.has(p.id)} onChange={(e) => toggle(projects, setProjects, p.id, e.target.checked)} />
              <span>{p.name}</span>
              <small>{summary(p, mode)}</small>
            </label>
            {!copyOnly(p) && <Steps p={p} mode={mode} />}
            {projects.has(p.id) && !copyOnly(p) && (
              <label className="bk-copy">
                <input type="checkbox" checked={copies.has(p.id)} onChange={(e) => toggle(copies, setCopies, p.id, e.target.checked)} />
                <span>As a copy, and leave this one alone</span>
              </label>
            )}
          </div>
        ))}
        {fill && plan.agents.map((a) => (
          <label key={a.name}>
            <input type="checkbox" checked={agents.has(a.name)} onChange={(e) => toggle(agents, setAgents, a.name, e.target.checked)} />
            <span>@{a.name}</span>
            <small>It comes back stopped, with its conversations.{!a.there && ` Its folder, ${a.repo}, isn't there now, so clone the repository again before you start it.`}</small>
          </label>
        ))}
        {fill && plan.conversations > 0 && (
          <label>
            <input type="checkbox" checked={conversations} onChange={(e) => setConversations(e.target.checked)} />
            <span>{count(plan.conversations, "conversation that isn't", "conversations that aren't")} on {name} any more</span>
            <small>Claude Code and Codex remove old ones themselves, so this can be many.</small>
          </label>
        )}
        {fill && nShared > 0 && (
          <label>
            <input type="checkbox" checked={shared} onChange={(e) => setShared(e.target.checked)} />
            <span>{count(nShared, "template or skill", "templates and skills")}</span>
            <small>{[...plan.templates, ...plan.skills].join(", ")}</small>
          </label>
        )}
        {list.length === 0 && (!fill || (plan.agents.length === 0 && !plan.conversations && !nShared)) && (
          <p>{fill ? "Nothing in this backup is missing here." : "Every project reads as it did then."}</p>
        )}
        {list.length > 0 && same > 0 && <p className="set-note">{count(same, "other project has", "other projects have")} {fill ? "nothing missing" : "no changes since"}.</p>}
        {plan.theirs.length > 0 && (
          <p className="set-note">
            This backup doesn't have {plan.theirs.map(([n]) => n).join(", ")}. {plan.theirs.length === 1 ? "It belongs" : "They belong"} to an organization, whose project home backs up its projects.
          </p>
        )}
        {sure && (
          <div className="bk-sure" role="alert">
            {goes.length > 0 && <p>{goes.map(([p, n]) => `${p.name} loses ${count(n, "thing", "things")} made since`).join(". ")}.</p>}
            <p>{name} makes a backup of how things are now before it starts. To undo this, go back to that one.</p>
          </div>
        )}
        {err && <p className="set-said bad" role="alert">{err}</p>}
        <div className="set-acts">
          <button type="button" className="btn" onClick={onClose}>Cancel</button>
          {fill || sure ? (
            <button type="button" className="btn primary" disabled={!any || busy} onClick={() => void start()}>{fill ? "Fill in" : `Go back to ${dayTime(plan.at)}`}</button>
          ) : (
            <button type="button" className="btn primary" disabled={!any || busy} onClick={() => setSure(true)}>Go back</button>
          )}
        </div>
      </div>
    </Modal>
  );
}
