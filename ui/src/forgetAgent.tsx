// Forget an agent that is finished (w-0c31, forget.rs). The dialog says
// what goes and what stays before anything happens.

import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { api, type ForgetPlan } from "./api";
import { Modal } from "./channels";

const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

/** What forgetting takes away, a line each. */
export function forgetLines(p: ForgetPlan): string[] {
  const out: string[] = [];
  if (p.projects.length) out.push(`It leaves ${p.projects.map((n) => `“${n}”`).join(" and ")}.`);
  if (p.work.length) out.push(`${count(p.work.length, "unfinished work item")} ${p.work.length === 1 ? "goes" : "go"} back to nobody: ${p.work.join("; ")}.`);
  if (p.waiting) out.push(`${count(p.waiting, "message")} waiting for it ${p.waiting === 1 ? "is" : "are"} dropped.`);
  if (p.earlier) out.push(`Its list of ${count(p.earlier, "earlier point")} goes.`);
  return out;
}

export function ForgetAgentDialog({ name, onClose }: { name: string; onClose: () => void }) {
  const nav = useNavigate();
  const [plan, setPlan] = useState<ForgetPlan | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const bare = name.split("@")[0];
  useEffect(() => {
    api
      .forgetPlan(name)
      .then((r) => setPlan(r.plan))
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)));
  }, [name]);
  async function go() {
    setBusy(true);
    setErr(null);
    try {
      await api.forgetAgent(name);
      window.dispatchEvent(new Event("aspen:boards"));
      onClose();
      nav("/", { replace: true });
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  }
  return (
    <Modal title={`Forget @${bare}`} onClose={onClose}>
      <div className="work-form">
        <p className="mono-meta">
          @{bare} goes from every list, and nothing can message it or start it. Its repo and files, and its past in History, stay.
          {plan?.transcript ? " Its conversation stays on disk too: to pick it up again, resume it from the repo’s sessions under a new name." : ""}
        </p>
        {plan && forgetLines(plan).map((l) => <div key={l} className="mono-meta">{l}</div>)}
        {plan?.blockers.map((b) => <div key={b} className="error-text">{b}</div>)}
        {err && <div className="error-text">{err}</div>}
        <div className="work-actions">
          <span className="spacer" />
          <button type="button" className="btn ghost sm" onClick={onClose} disabled={busy}>cancel</button>
          <button type="button" className="btn danger sm" disabled={busy || !plan || plan.blockers.length > 0} onClick={() => void go()}>
            {busy ? "forgetting…" : "forget"}
          </button>
        </div>
      </div>
    </Modal>
  );
}
