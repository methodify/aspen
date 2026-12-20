// The project's memory in Brief (PROPOSALS-2026-12-G §G2): keyed notes
// every member carries in its start instructions, within a budget.
import { useCallback, useEffect, useState } from "react";
import { api, type Board, type MemoryNote, type MemoryType } from "../api";
import { relTime } from "../components";

const who = (by: string) => (by === "operator" ? "you" : `@${by.split("@")[0]}`);
const size = (n: number) => (n < 1024 ? `${n} B` : `${(n / 1024).toFixed(1)} KB`);

type Draft = { key: string; text: string; type: MemoryType; editing: string | null };
const EMPTY: Draft = { key: "", text: "", type: "project", editing: null };

export function MemoryCard({ board, readOnly, reloadKey }: { board: Board; readOnly: boolean; reloadKey: number }) {
  const [data, setData] = useState<{ notes: MemoryNote[]; bytes: number; budget: number; left_out: number } | null>(null);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => {
    api
      .projectMemory(board.id)
      .then(setData)
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)));
  }, [board.id]);
  useEffect(load, [load, reloadKey, board.updated_at]);

  const save = async () => {
    if (!draft) return;
    setBusy(true);
    setErr(null);
    try {
      // A renamed key: the new note first, then forget the old one.
      await api.projectRemember(board.id, draft.key, draft.text, draft.type);
      if (draft.editing && draft.editing !== draft.key.trim().toLowerCase().split(/\s+/).join("-")) {
        await api.projectForget(board.id, draft.editing);
      }
      setDraft(null);
      load();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  const forget = (key: string) =>
    void api
      .projectForget(board.id, key)
      .then(load)
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)));

  const notes = data?.notes ?? [];
  const near = data ? data.bytes * 5 > data.budget * 4 : false;
  return (
    <section className="brief-card">
      <div className="brief-card-head">
        <span className="brief-card-title">Memory</span>
        <span className={`mono-meta${near ? " memory-near" : ""}`} title="what the notes take of the budget members' start instructions carry">
          {notes.length} · {data ? `${size(data.bytes)} of ${size(data.budget)}` : "…"}
        </span>
        <span className="spacer" />
        {!readOnly && !draft && (
          <button type="button" className="btn ghost sm" onClick={() => setDraft({ ...EMPTY })}>
            add a note
          </button>
        )}
      </div>
      {data && data.left_out > 0 && (
        <div className="brief-card-body memory-warn">
          Past the budget: the {data.left_out} oldest note{data.left_out === 1 ? " is" : "s are"} left out of start instructions. Agents can still find them with project_recall. To bring them back, forget what is no longer true.
        </div>
      )}
      {data && data.left_out === 0 && near && <div className="brief-card-body memory-warn">Near the budget. Past it, the oldest notes are left out of start instructions.</div>}
      {err && <div className="error-bar">{err}</div>}
      {notes.length === 0 && !draft && (
        <div className="brief-card-body brief-empty">
          Nothing yet. Notes here reach every agent on the team at its start, on every node: lessons such as which deploy flag to use. Agents add them with project_remember.
        </div>
      )}
      {[...notes].reverse().map((n) =>
        draft?.editing === n.key ? null : (
          <div key={n.key} className={`brief-decision${n.carried ? "" : " old"}`}>
            <div className="brief-decision-main">
              <div className="brief-decision-text">
                <span className="mono memory-key">{n.key}</span> {n.text}
              </div>
              <div className="mono-meta">
                {n.type} · {who(n.by)} · {relTime(n.edited)}
                {n.carried ? "" : " · left out of start instructions"}
              </div>
            </div>
            {!readOnly && (
              <span className="memory-verbs">
                <button type="button" className="btn ghost sm brief-decision-verb" onClick={() => setDraft({ key: n.key, text: n.text, type: n.type, editing: n.key })}>
                  edit
                </button>
                <button type="button" className="btn ghost sm brief-decision-verb" onClick={() => forget(n.key)} title="Remove it from the memory. Agents on the team hear of it.">
                  forget
                </button>
              </span>
            )}
          </div>
        ),
      )}
      {draft && (
        <div className="brief-compose memory-form">
          <div className="brief-compose-row">
            <input className="mono" value={draft.key} onChange={(e) => setDraft({ ...draft, key: e.target.value })} placeholder="key, for example staging-deploy" aria-label="key" autoFocus={!draft.editing} />
            <select value={draft.type} onChange={(e) => setDraft({ ...draft, type: e.target.value as MemoryType })} aria-label="type" title="project: how the work goes; feedback: what you asked for; reference: where something lives">
              <option value="project">project</option>
              <option value="feedback">feedback</option>
              <option value="reference">reference</option>
            </select>
          </div>
          <textarea rows={3} value={draft.text} onChange={(e) => setDraft({ ...draft, text: e.target.value })} placeholder="The lesson, in a sentence or two" aria-label="note" autoFocus={!!draft.editing} />
          <div className="brief-compose-row">
            <span className="mono-meta">agents on the team hear of the change</span>
            <span className="spacer" />
            <button type="button" className="btn ghost sm" onClick={() => setDraft(null)}>
              cancel
            </button>
            <button type="button" className="btn primary sm" disabled={busy || !draft.key.trim() || !draft.text.trim()} onClick={() => void save()}>
              {draft.editing ? "save" : "remember"}
            </button>
          </div>
        </div>
      )}
    </section>
  );
}
