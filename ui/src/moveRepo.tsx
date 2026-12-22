// Move an agent to another repo on its node, with its history
// (PROPOSALS-2026-12-I §I4). The history stays as it was: paths from
// before the move still name the old repo, which stays readable. The
// agent keeps its project at its new address.

import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { api, type Agent } from "./api";
import { Modal } from "./channels";
import { PathPicker } from "./pathPicker";
import { agentPath } from "./agentRoutes";

interface Plan {
  from: string;
  to: string;
  old_repo: string;
  new_repo: string;
  harness: string;
  memory_files: number;
  memory_clashes?: number;
  dirty: number;
  live: boolean;
  warnings: string[];
  blockers: string[];
}

export function MoveRepoDialog({ agent, onClose }: { agent: Agent; onClose: () => void }) {
  const nav = useNavigate();
  const node = agent.remote ? agent.node : undefined;
  const [repo, setRepo] = useState("");
  const [asName, setAsName] = useState("");
  const [memory, setMemory] = useState(true);
  const [picking, setPicking] = useState(false);
  const [plan, setPlan] = useState<Plan | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  // Read the plan whenever the target changes.
  useEffect(() => {
    setPlan(null);
    if (!repo.trim()) return;
    const t = window.setTimeout(() => {
      const q = new URLSearchParams({ repo: repo.trim() });
      if (asName.trim()) q.set("as", asName.trim());
      api
        .moveRepoPlan(agent.name, q)
        .then((r) => {
          setPlan(r.plan);
          setErr(null);
        })
        .catch((e) => setErr(e instanceof Error ? e.message : String(e)));
    }, 300);
    return () => window.clearTimeout(t);
  }, [repo, asName, agent.name]);

  async function go() {
    if (!plan) return;
    setBusy(true);
    setErr(null);
    try {
      const r = await api.moveRepo(agent.name, { repo: repo.trim(), name: asName.trim() || undefined, memory });
      onClose();
      nav(agentPath(r.name));
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  const bare = agent.name.split("@")[0];
  return (
    <Modal title={`Move @${bare} to another repo`} onClose={onClose} guard={!!repo}>
      <div className="work-form move-repo">
        <p className="mono-meta">
          @{bare} continues in the other repo with its whole history, on the same node{agent.remote ? ` (${agent.node})` : ""}. Its history isn't rewritten: paths from before the move still name {agent.repo ?? "its old repo"}, which stays readable from here and to the agent. It keeps its project, at its new address.
        </p>
        <label className="work-field">
          <span className="label">Repo</span>
          <span style={{ display: "flex", gap: 8 }}>
            <input value={repo} onChange={(e) => setRepo(e.target.value)} placeholder="a folder on the agent's node" spellCheck={false} style={{ flex: 1 }} autoFocus />
            <button type="button" className="btn sm" onClick={() => setPicking(true)}>browse…</button>
          </span>
        </label>
        <label className="work-field">
          <span className="label">Name there</span>
          <input value={asName} onChange={(e) => setAsName(e.target.value)} placeholder={bare} spellCheck={false} />
        </label>
        {plan?.harness === "claude" && (
          <label className="move-repo-memory">
            <input type="checkbox" checked={memory} onChange={(e) => setMemory(e.target.checked)} />
            Carry its memory to the new repo{plan.memory_files ? ` (${plan.memory_files} file${plan.memory_files === 1 ? "" : "s"})` : ""}. Clear it to start clean there.
            <span className="micro" style={{ display: "block", color: "var(--text-dim)" }}>
              Carrying copies every file, including notes that are only about the old repo.
              {plan.memory_clashes
                ? ` The new repo's memory already has ${plan.memory_clashes} of these files with other text. Each old copy goes next to the file with the same name and shows in Needs you, where you choose which to keep.`
                : ""}
            </span>
          </label>
        )}
        {plan && (
          <div className="move-repo-plan mono-meta">
            <div>
              @{plan.from} becomes @{plan.to}. {plan.live ? "It stops, moves, and starts again." : "It isn't running; it moves and stays stopped."}
            </div>
            {plan.warnings.map((w) => (
              <div key={w} className="warn-text">{w}</div>
            ))}
            {plan.blockers.map((b) => (
              <div key={b} className="error-text">{b}</div>
            ))}
          </div>
        )}
        {err && <div className="error-text">{err}</div>}
        <div className="work-actions">
          <span className="spacer" />
          <button type="button" className="btn ghost sm" onClick={onClose} disabled={busy}>cancel</button>
          <button type="button" className="btn primary sm" disabled={busy || !plan || plan.blockers.length > 0} onClick={() => void go()}>
            {busy ? "moving…" : "move"}
          </button>
        </div>
      </div>
      {picking && (
        <PathPicker
          node={node}
          mode="dir"
          start={repo || agent.repo || undefined}
          title="The repo the agent moves to"
          onPick={(p) => {
            setRepo(p);
            setPicking(false);
          }}
          onClose={() => setPicking(false)}
        />
      )}
    </Modal>
  );
}
