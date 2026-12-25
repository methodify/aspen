// Queued messages (PROPOSALS-2026-12-F §F3): what you line up for an
// agent's next turns, kept on its node. Shown above the composer while
// anything is queued: each message can be edited, moved, sent now (it
// steers the running turn) or removed.

import { useEffect, useState } from "react";
import { api, type QueuedInput } from "./api";

export function useQueue(name: string, count: number | undefined) {
  const [items, setItems] = useState<QueuedInput[]>([]);
  useEffect(() => {
    let off = false;
    if (!count) {
      setItems([]);
      return;
    }
    api
      .queue(name)
      .then((r) => {
        if (!off) setItems(r.queue);
      })
      .catch(() => {});
    return () => {
      off = true;
    };
  }, [name, count]);
  return [items, setItems] as const;
}

/** What waits for the agent and doesn't wake it, such as "I accepted the
 *  draft": without this, it looks as if the agent was never told. */
export function WaitingNotes({ name, count }: { name: string; count: number | undefined }) {
  const [notes, setNotes] = useState<string[]>([]);
  useEffect(() => {
    let off = false;
    if (!count) {
      setNotes([]);
      return;
    }
    api
      .queue(name)
      .then((r) => {
        if (!off) setNotes((r.notes ?? []).map((n) => n.text));
      })
      .catch(() => {});
    return () => {
      off = true;
    };
  }, [name, count]);
  if (!notes.length) return null;
  return (
    <details className="notes-wait">
      <summary title="Aspen adds these before the next message the agent gets. They don't start a turn.">
        {notes.length === 1 ? "1 note goes" : `${notes.length} notes go`} with the next message: {notes[notes.length - 1]}
      </summary>
      <ul>
        {notes.map((t, i) => (
          <li key={i}>{t}</li>
        ))}
      </ul>
    </details>
  );
}

export function QueuePanel({
  name,
  items,
  setItems,
  paused,
}: {
  name: string;
  items: QueuedInput[];
  setItems: (q: QueuedInput[]) => void;
  paused: boolean;
}) {
  const [editing, setEditing] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [err, setErr] = useState<string | null>(null);
  if (items.length === 0) return null;
  const act = async (a: Parameters<typeof api.queueAct>[1]) => {
    setErr(null);
    try {
      const r = await api.queueAct(name, a);
      setItems(r.queue);
      return true;
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
      return false;
    }
  };
  return (
    <div className="queue-panel" aria-label="queued messages">
      <div className="queue-head mono-meta">
        {items.length} queued for the next turn{items.length === 1 ? "" : "s"}
        {paused ? " · held while the agent is paused" : " · sent one per turn when the agent is idle"}
      </div>
      {items.map((q, i) => (
        <div key={q.id} className="queue-item">
          {editing === q.id ? (
            <>
              <textarea
                className="queue-edit"
                value={text}
                autoFocus
                onChange={(e) => setText(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) {
                    e.preventDefault();
                    void act({ action: "edit", id: q.id, text }).then((ok) => ok && setEditing(null));
                  }
                  if (e.key === "Escape") setEditing(null);
                }}
              />
              <button className="btn sm" onClick={() => void act({ action: "edit", id: q.id, text }).then((ok) => ok && setEditing(null))}>save</button>
              <button className="btn ghost sm" onClick={() => setEditing(null)}>cancel</button>
            </>
          ) : (
            <>
              <span className="queue-n mono-meta">{i + 1}</span>
              <span className="queue-text" title={q.text}>{q.text}</span>
              <span className="queue-acts">
                <button className="btn ghost sm" disabled={i === 0} onClick={() => void act({ action: "move", id: q.id, by: -1 })} title="Move up" aria-label="move up">↑</button>
                <button className="btn ghost sm" disabled={i === items.length - 1} onClick={() => void act({ action: "move", id: q.id, by: 1 })} title="Move down" aria-label="move down">↓</button>
                <button className="btn ghost sm" onClick={() => { setText(q.text); setEditing(q.id); }}>edit</button>
                <button className="btn ghost sm" onClick={() => void act({ action: "send", id: q.id })} title="Send it now, into the running turn">send now</button>
                <button className="btn ghost sm" onClick={() => void act({ action: "remove", id: q.id })} title="Remove it from the queue" aria-label="remove">×</button>
              </span>
            </>
          )}
        </div>
      ))}
      {err && <div className="error-text mono-meta">{err}</div>}
    </div>
  );
}
