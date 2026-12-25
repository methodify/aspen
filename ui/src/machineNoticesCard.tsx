// The notices on a machine's card: what every agent there is told with the
// next turn it takes (docs/SERVICING.md §8f).
import { useCallback, useState } from "react";
import { api, type MachineNotice } from "./api";
import { Modal } from "./channels";
import { usePoll } from "./hooks";
import { errText } from "./libraryDialogs";
import { ENDS, endOf, untilWord, type Ends } from "./machineNotices";

const agents = (n: number) => `${n} agent${n === 1 ? "" : "s"}`;

function seen(n: MachineNotice): string {
  if (!n.told.length) return n.waiting ? `not seen yet, ${agents(n.waiting)} to go` : "no agent here yet";
  return `seen by ${agents(n.told.length)}${n.waiting ? `, ${n.waiting} to go` : ""}`;
}

export function MachineNoticeRows({ node }: { node: string }) {
  const { data, error, refresh } = usePoll(
    useCallback(() => api.machineNotices(node), [node]),
    20_000,
  );
  const [writing, setWriting] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  // Someone else's machine, or one before v0.83.
  if (!data) return error && /older version/.test(String(error)) ? <p className="mono-meta">Update {node} to post notices for its agents.</p> : null;
  const retract = (id: string) => {
    setErr(null);
    api
      .machineNoticeRetract(node, id)
      .catch((e) => setErr(errText(e)))
      .finally(() => void refresh());
  };
  return (
    <div className="mach-notices">
      {data.notices.map((n) => (
        <div key={n.id} className="mach-notice">
          <p className="mach-notice-text">{n.text}</p>
          <span className="mono-meta" title={n.told.map((a) => `@${a}`).join("\n") || undefined}>
            {untilWord(n.expires, new Date())} · {seen(n)}
          </span>
          <button type="button" className="btn ghost sm" title="Agents that haven't seen it won't. Those that have aren't told." onClick={() => retract(n.id)}>
            Retract
          </button>
        </div>
      ))}
      {err && <div className="error-text">{err}</div>}
      <button type="button" className="btn ghost sm mach-notice-new" onClick={() => setWriting(true)}>
        Post a notice
      </button>
      {writing && (
        <NoticeDialog
          node={node}
          onClose={() => {
            setWriting(false);
            void refresh();
          }}
        />
      )}
    </div>
  );
}

function NoticeDialog({ node, onClose }: { node: string; onClose: () => void }) {
  const [text, setText] = useState("");
  const [ends, setEnds] = useState<Ends>("4h");
  const [at, setAt] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const go = async () => {
    const end = endOf(ends, at, new Date());
    if (end === undefined) return setErr("Pick a time that's still to come.");
    setBusy(true);
    setErr(null);
    try {
      await api.machineNoticePost(node, text.trim(), end);
      onClose();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  };
  return (
    <Modal title={`Notice for the agents on ${node}`} onClose={onClose} guard={!!text.trim() && !busy}>
      <div className="np-dialog np-form">
        <label className="np-field">
          <span className="label">What should they know?</span>
          <textarea rows={3} value={text} onChange={(e) => setText(e.target.value)} placeholder="for example, the GPU is in use until 5, so don't start training runs" autoFocus />
        </label>
        <label className="np-field">
          <span className="label">It ends</span>
          <select value={ends} onChange={(e) => setEnds(e.target.value as Ends)}>
            {ENDS.map((e) => (
              <option key={e.id} value={e.id}>
                {e.label}
              </option>
            ))}
          </select>
        </label>
        {ends === "at" && <input type="datetime-local" aria-label="when it ends" value={at} onChange={(e) => setAt(e.target.value)} />}
        <p className="np-hint">Each agent on {node} sees it once, with the next turn it takes. It starts no turn. An agent that takes no turn before the notice ends never sees it.</p>
        {err && <div className="error-text">{err}</div>}
        <div className="np-actions">
          <button type="button" className="btn ghost" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn primary" disabled={busy || !text.trim()} onClick={() => void go()}>
            Post
          </button>
        </div>
      </div>
    </Modal>
  );
}
