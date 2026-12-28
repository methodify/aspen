// A project's goal, first in its Brief (docs/GOALS.md): what must be true
// when the work is done, whose move it is, and how far each stage is.
import { useCallback, useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { api, type Board, type GoalMove, type GoalView, type ProjectDecision, type ProjectGoal } from "../api";
import { Modal } from "../channels";
import { errText } from "../libraryDialogs";
import { goalSays, heldSays, newGoal, wakeResult, type SavedGoal } from "../goalWords";
import type { TeamMember } from "./projectViews";
import { bare } from "./projectWork";

type Save = (goal: ProjectGoal) => Promise<unknown>;

export function GoalCard({ board, members, readOnly, reloadKey, onSave, onChanged }: { board: Board; members: TeamMember[]; readOnly: boolean; reloadKey: number; onSave: Save; onChanged: () => void }) {
  const [data, setData] = useState<GoalView | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const [ending, setEnding] = useState(false);
  const load = useCallback(() => {
    api
      .projectGoal(board.id)
      .then((d) => setData(d))
      // A node from before goals has no such route, and no card.
      .catch(() => setData(null));
  }, [board.id]);
  useEffect(() => {
    load();
    const t = window.setInterval(load, 15_000);
    return () => window.clearInterval(t);
  }, [load, reloadKey, board.updated_at]);
  if (!data) return null;
  const g = data.goal;
  const choices = (board.decisions ?? []).filter((d) => d.for_now);
  const going = !!g && (g.life === "active" || g.life === "paused");
  const save = (next: ProjectGoal) => {
    setErr(null);
    return onSave(next).then(load, (e) => {
      setErr(errText(e));
      throw e;
    });
  };
  const set = (life: ProjectGoal["life"]) => {
    if (!g) return;
    setEnding(false);
    const ended = life === "met" || life === "stopped";
    void save({ ...g, life, ended_at: ended ? Date.now() / 1000 : undefined }).catch(() => {});
  };
  return (
    <section className="brief-card goal-card">
      <div className="brief-card-head">
        <span className="brief-card-title">Goal</span>
        {going && g.lead && <span className="mono-meta">led by {bare(g.lead)}</span>}
        <span className="spacer" />
        {!readOnly && going && (
          <>
            <button type="button" className="btn ghost sm" onClick={() => setEditing(true)}>edit</button>
            <button type="button" className="btn ghost sm" onClick={() => set(g.life === "paused" ? "active" : "paused")} title={g.life === "paused" ? "Members take work again" : "Members finish what they have in progress, and take nothing new"}>
              {g.life === "paused" ? "resume" : "pause"}
            </button>
            <button type="button" className="btn ghost sm" onClick={() => setEnding(true)}>close</button>
          </>
        )}
        {!readOnly && !going && (
          <button type="button" className="btn ghost sm" onClick={() => setEditing(true)}>set a goal</button>
        )}
      </div>
      <div className="brief-card-body">
        {err && <div className="error-bar">{err}</div>}
        {!g ? (
          <div className="brief-empty">No goal. A goal says what must be true when the work is done. One member leads, and Aspen keeps the team going until it's met.</div>
        ) : (
          <>
            <p className="goal-text">{g.text}</p>
            {going ? <State data={data} goal={g} actions={readOnly ? undefined : { met: () => set("met"), save }} /> : <p className="goal-over">{g.life === "met" ? "Met" : "Ended without being met"}{g.ended_at ? `, ${new Date(g.ended_at * 1000).toLocaleDateString([], { year: "numeric", month: "long", day: "numeric" })}` : ""}.</p>}
            {(g.lines ?? []).length > 0 && (
              <details className="goal-lines">
                <summary>How we'll know: {g.lines!.length}</summary>
                <ul>{g.lines!.map((l) => <li key={l}>{l}</li>)}</ul>
              </details>
            )}
            {data.stages.length > 0 && (
              <ol className="goal-stages">
                {data.stages.map((s) => (
                  <li key={s.id}>
                    <span className="goal-bar" aria-hidden="true"><i style={{ width: `${(100 * s.done) / s.total}%` }} /></span>
                    <Link className="goal-stage" title={`Open “${s.title}” in Work`} to={`?view=work&item=${s.id}`}>{s.title}</Link>
                    <span className="mono-meta">{s.closed ? "closed" : `${s.done} of ${s.total}`}</span>
                  </li>
                ))}
              </ol>
            )}
            {going && (data.needs_you ?? []).length > 0 && (
              <div className="goal-part">
                <h4>Needs you</h4>
                {data.needs_you!.map((n) => (
                  <div key={n.id} className="goal-row">
                    <Link to={`?view=work&item=${n.id}`}>{n.title}</Link>
                    {n.note && <span>{n.note.text.replace(/`/g, "")}</span>}
                    <span className="mono-meta">{n.id}{n.frees > 0 ? ` · holds up ${n.frees} ${n.frees === 1 ? "item" : "items"}` : ""}</span>
                  </div>
                ))}
              </div>
            )}
            {going && data.wakes && data.wakes.log.length > 0 && <Wakes data={data} />}
          </>
        )}
        {choices.length > 0 && (
          <div className="goal-part">
            <h4>Decided for you: {choices.length}</h4>
            {choices.map((d) => <Choice key={d.id} project={board.id} d={d} readOnly={readOnly} onDone={onChanged} />)}
          </div>
        )}
      </div>
      {editing && <GoalDialog board={board} members={members} goal={going ? g : null} onSave={save} onClose={() => setEditing(false)} />}
      {ending && (
        <Modal title="Close the goal" onClose={() => setEnding(false)}>
          <div className="np-dialog">
            <p className="np-hint">Is it met? Either way, the work items stay, and members go on with what they have in progress.</p>
            <div className="np-actions">
              <button type="button" className="btn ghost" onClick={() => set("stopped")}>end it without being met</button>
              <button type="button" className="btn primary" onClick={() => set("met")}>it's met</button>
            </div>
          </div>
        </Modal>
      )}
    </section>
  );
}

const UNDO = { easy: "easy to undo", some_work: "some work to undo", hard: "hard to undo" };

/** A choice the team made without you: keep it, or say what instead. */
function Choice({ project, d, readOnly, onDone }: { project: string; d: ProjectDecision; readOnly: boolean; onDone: () => void }) {
  const [instead, setInstead] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const c = d.for_now!;
  const answer = (a: { keep: true } | { instead: string }) => {
    setBusy(true);
    setErr(null);
    api
      .projectDecisionAnswer(project, d.id, a)
      .then(onDone)
      .catch((e) => setErr(errText(e)))
      .finally(() => setBusy(false));
  };
  return (
    <div className="goal-row">
      {c.question && <span>{c.question}</span>}
      <b>{d.text}</b>
      {c.why && <span>{c.why}</span>}
      {(c.instead_of ?? []).length > 0 && <span>Instead of: {c.instead_of!.join("; ")}</span>}
      <span className="mono-meta">
        {[bare(d.by), c.undo && UNDO[c.undo], (c.items ?? []).length > 0 && `relied on by ${c.items!.join(", ")}`].filter(Boolean).join(" · ")}
      </span>
      {err && <div className="error-bar">{err}</div>}
      {!readOnly && instead === null && (
        <div className="goal-acts">
          <button type="button" className="btn sm" disabled={busy} onClick={() => answer({ keep: true })}>keep</button>
          <button type="button" className="btn ghost sm" disabled={busy} onClick={() => setInstead("")}>change</button>
        </div>
      )}
      {!readOnly && instead !== null && (
        <div className="goal-missing">
          <textarea rows={2} value={instead} onChange={(e) => setInstead(e.target.value)} placeholder="What do you want instead?" aria-label="What do you want instead?" autoFocus />
          <div className="goal-acts">
            <button type="button" className="btn primary sm" disabled={busy || !instead.trim()} onClick={() => answer({ instead: instead.trim() })}>change it</button>
            <button type="button" className="btn ghost sm" onClick={() => setInstead(null)}>cancel</button>
          </div>
        </div>
      )}
    </div>
  );
}

const TONE: Record<GoalMove["state"], string> = { under_way: "live", needs_lead: "lead", waiting_for_you: "you", stage_end: "you", said_met: "you", waiting: "" };

function State({ data, goal, actions }: { data: GoalView; goal: SavedGoal; actions?: { met: () => void; save: Save } }) {
  const [missing, setMissing] = useState<string | null>(null);
  const held = data.wakes && data.move?.state !== "under_way" ? heldSays(data.wakes, data.wakes_a_day, goal) : null;
  const move = goal.life === "active" ? data.move?.state : undefined;
  const says = goalSays(data, goal);
  const items = data.move && "items" in data.move ? (data.move.items ?? []) : [];
  return (
    <div className={`goal-state ${data.move ? TONE[data.move.state] : ""}`}>
      <b>{says.title}</b>
      <span>{says.text}</span>
      {items.length > 0 && (
        <Link to="?view=work" className="mono-meta">
          {items.slice(0, 6).join(", ")}
          {items.length > 6 ? `, and ${items.length - 6} more` : ""}
        </Link>
      )}
      {held && <span>{held}</span>}
      {move === "said_met" && goal.claim && (
        <ul className="goal-shows">
          {(goal.claim.evidence ?? []).map((e, i) => (
            <li key={i}>
              {goal.lines?.[i] && <b>{goal.lines[i]}</b>} {e}
            </li>
          ))}
        </ul>
      )}
      {actions && move === "stage_end" && (
        <div className="goal-acts">
          <button type="button" className="btn primary sm" onClick={() => void actions.save({ ...goal, stage_ok_at: Date.now() / 1000 }).catch(() => {})}>go on</button>
        </div>
      )}
      {actions && move === "said_met" && missing === null && (
        <div className="goal-acts">
          <button type="button" className="btn primary sm" onClick={actions.met}>close the goal</button>
          <button type="button" className="btn ghost sm" onClick={() => setMissing("")}>not yet</button>
        </div>
      )}
      {actions && move === "said_met" && missing !== null && goal.claim && (
        <div className="goal-missing">
          <textarea id="goal-missing" rows={2} value={missing} onChange={(e) => setMissing(e.target.value)} placeholder="What's missing?" aria-label="What's missing?" autoFocus />
          <div className="goal-acts">
            <button type="button" className="btn primary sm" disabled={!missing.trim()} onClick={() => void actions.save({ ...goal, claim: { ...goal.claim!, refused: missing.trim() } }).then(() => setMissing(null)).catch(() => {})}>tell the lead</button>
            <button type="button" className="btn ghost sm" onClick={() => setMissing(null)}>cancel</button>
          </div>
        </div>
      )}
    </div>
  );
}

/** Each time Aspen woke the lead: why, and what came of it. */
function Wakes({ data }: { data: GoalView }) {
  const w = data.wakes!;
  return (
    <details className="goal-lines">
      <summary>
        Aspen woke the lead {w.today} {w.today === 1 ? "time" : "times"} in 24 hours, of {data.wakes_a_day} at most
      </summary>
      <ul className="goal-wakes">
        {w.log.map((x) => (
          <li key={x.at}>
            <span className="mono-meta">{new Date(x.at * 1000).toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" })}</span>
            {x.reasons.map(([k, t], i) => <span key={k + i}>{t}</span>)}
            <span className="mono-meta">{wakeResult(x.result)}</span>
          </li>
        ))}
      </ul>
    </details>
  );
}

function GoalDialog({ board, members, goal, onSave, onClose }: { board: Board; members: TeamMember[]; goal: SavedGoal | null; onSave: Save; onClose: () => void }) {
  const [g, setG] = useState<SavedGoal>(() => goal ?? newGoal(members.map((m) => m.agent)));
  const [lines, setLines] = useState((goal?.lines ?? []).join("\n"));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const put = (p: Partial<SavedGoal>) => setG((x) => ({ ...x, ...p }));
  const dirty = JSON.stringify(g) !== JSON.stringify(goal) || lines !== (goal?.lines ?? []).join("\n");
  const work = !!board.settings?.work;
  const save = () => {
    setBusy(true);
    setErr(null);
    onSave({ ...g, text: g.text.trim(), lines: lines.split("\n").map((l) => l.trim()).filter(Boolean), set_at: goal?.set_at || Date.now() / 1000 })
      .then(onClose)
      .catch((e) => {
        setErr(errText(e));
        setBusy(false);
      });
  };
  return (
    <Modal title={goal ? "Change the goal" : `Set a goal for ${board.name}`} onClose={onClose} guard={dirty && !!g.text.trim()}>
      <div className="np-dialog np-form">
        {!work && <p className="np-hint">A goal works through the project's work items, and they're off. Turn them on in the project's settings.</p>}
        <label className="np-field">
          <span className="label">What must be true when it's done?</span>
          <textarea id="goal-text" rows={3} value={g.text} onChange={(e) => put({ text: e.target.value })} placeholder="for example, the full product design works on the local stack" autoFocus />
        </label>
        <label className="np-field">
          <span className="label">How we'll know</span>
          <textarea id="goal-lines" rows={3} value={lines} onChange={(e) => setLines(e.target.value)} placeholder="One line for each thing that can be shown" />
        </label>
        <label className="np-field">
          <span className="label">Who leads?</span>
          <select id="goal-lead" value={g.lead ?? ""} onChange={(e) => put({ lead: e.target.value || undefined })}>
            <option value="">Choose a member</option>
            {members.map((m) => <option key={m.agent} value={m.agent}>{bare(m.agent)}</option>)}
            {g.lead && !members.some((m) => m.agent === g.lead) && <option value={g.lead}>{bare(g.lead)}, no longer on the project</option>}
          </select>
          <span className="np-hint">The lead plans the next work, checks each stage, and helps whoever is stuck.</span>
        </label>
        <label className="np-field">
          <span className="label">When a question comes up</span>
          <select id="goal-decide" value={g.decide} onChange={(e) => put({ decide: e.target.value as SavedGoal["decide"] })}>
            <option value="ask_first">Ask me first</option>
            <option value="undoable">Decide what can be undone, and note it for me</option>
            <option value="all_but_list">Decide everything except what's on my list</option>
          </select>
        </label>
        <label className="np-field">
          <span className="label">Always ask me about</span>
          <textarea id="goal-ask" rows={2} value={g.always_ask ?? ""} onChange={(e) => put({ always_ask: e.target.value })} />
          <span className="np-hint">Agents are told this. What they can do still depends on their permission mode.</span>
        </label>
        <label className="np-field">
          <span className="label">When a stage ends</span>
          <select id="goal-stage" value={g.stage_waits ? "wait" : "go"} onChange={(e) => put({ stage_waits: e.target.value === "wait" })}>
            <option value="go">Tell me and go on</option>
            <option value="wait">Wait for me</option>
          </select>
        </label>
        {err && <div className="error-bar">{err}</div>}
        <div className="np-actions">
          <button type="button" className="btn ghost" onClick={onClose}>cancel</button>
          <button type="button" className="btn primary" disabled={busy || !g.text.trim() || !g.lead || !work} onClick={save}>{goal ? "save" : "set the goal"}</button>
        </div>
      </div>
    </Modal>
  );
}
