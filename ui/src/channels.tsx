// Custom-channel creation: the one dialog for wiring a bus connection
// between agents/nodes/operator, used from Conversations and the Map.

import { Icon } from "./icons";
import { createPortal } from "react-dom";
import { useCallback, useEffect, useState, type ReactNode } from "react";
import { api } from "./api";

/** Create a custom channel: a bus connection between any mix of agents
 *  (local or name@node), nodes, and the operator. Shared by Conversations
 *  and the Map (which pre-fills the selected agents). */
export function NewChannelDialog({
  agents,
  initialMembers,
  onClose,
  onCreated,
}: {
  agents: string[];
  /** Pre-selected member addresses (e.g. from a map selection). */
  initialMembers?: string[];
  onClose: () => void;
  onCreated: (name: string) => void;
}) {
  const [name, setName] = useState("");
  const [topic, setTopic] = useState("");
  const [members, setMembers] = useState<Set<string>>(
    () => new Set(["@operator", ...(initialMembers ?? [])]),
  );
  const [err, setErr] = useState<string | null>(null);
  const [custom, setCustom] = useState("");

  function toggle(addr: string) {
    setMembers((m) => {
      const n = new Set(m);
      if (n.has(addr)) n.delete(addr); else n.add(addr);
      return n;
    });
  }

  async function create() {
    const clean = name.trim().replace(/^#/, "");
    if (!clean) { setErr("name required"); return; }
    setErr(null);
    try {
      await api.createChannel(clean, topic.trim() || undefined, [...members]);
      onCreated(clean);
    } catch (e) {
      setErr(e instanceof Error ? e.message : "create failed");
    }
  }

  return (
    <Modal onClose={onClose} title="New channel">
      <div className="label" style={{ marginBottom: 4 }}>Name</div>
      <input style={{ width: "100%", marginBottom: 12 }} placeholder="release-train" value={name} onChange={(e) => setName(e.target.value)} autoFocus />
      <div className="label" style={{ marginBottom: 4 }}>Topic (optional)</div>
      <input style={{ width: "100%", marginBottom: 12 }} placeholder="what this channel coordinates" value={topic} onChange={(e) => setTopic(e.target.value)} />
      <div className="label" style={{ marginBottom: 8 }}>Members: agents, nodes, and you (@operator)</div>
      <div style={{ display: "flex", flexWrap: "wrap", gap: 6, marginBottom: 10 }}>
        <button className={`chip${members.has("@operator") ? " op" : ""}`} onClick={() => toggle("@operator")}>@operator</button>
        {agents.map((a) => (
          <button key={a} className={`chip${members.has(`@${a}`) ? " op" : ""}`} onClick={() => toggle(`@${a}`)}>@{a}</button>
        ))}
      </div>
      <div style={{ display: "flex", gap: 6, marginBottom: 12 }}>
        <input style={{ flex: 1 }} placeholder="add by address: name@node" value={custom} onChange={(e) => setCustom(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter" && custom.trim()) { toggle(custom.trim()); setCustom(""); } }} />
        <button className="btn sm" onClick={() => { if (custom.trim()) { toggle(custom.trim()); setCustom(""); } }}>add</button>
      </div>
      <div style={{ marginBottom: 12 }}>
        {[...members].map((m) => (
          <span key={m} className="chip op" style={{ marginRight: 6 }}>{m}<span className="rm" onClick={() => toggle(m)}>×</span></span>
        ))}
      </div>
      {err && <div className="error-bar">{err}</div>}
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <button className="btn ghost" onClick={onClose}>cancel</button>
        <button className="btn primary" onClick={create}>create channel</button>
      </div>
    </Modal>
  );
}


/** A dialog. With `guard` (a form holding a draft), a click outside it or
 *  Esc asks before it throws the draft away; × still closes at once. */
export function Modal({ title, children, onClose, guard = false }: { title: string; children: ReactNode; onClose: () => void; guard?: boolean }) {
  const [asking, setAsking] = useState(false);
  const leave = useCallback(() => (guard ? setAsking(true) : onClose()), [guard, onClose]);
  useEffect(() => {
    const h = (e: KeyboardEvent) => e.key === "Escape" && leave();
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [leave]);
  // Portaled to <body>: a modal opened from inside a strip would otherwise
  // be clipped by that strip's stacking context.
  return createPortal(
    <div className="modal-backdrop" onClick={leave} role="presentation">
      <div className="modal" role="dialog" aria-modal="true" aria-label={title} onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <span className="modal-title">{title}</span>
          <span className="spacer" />
          <button className="ib" onClick={onClose} title="Close" aria-label="close">
            <Icon name="x" size={16} />
          </button>
        </div>
        {asking && (
          <div className="modal-ask">
            <span>Close it and lose what you wrote?</span>
            <span className="spacer" />
            <button className="btn ghost sm" onClick={() => setAsking(false)}>keep editing</button>
            <button className="btn sm" onClick={onClose}>discard</button>
          </div>
        )}
        {children}
      </div>
    </div>,
    document.body,
  );
}
