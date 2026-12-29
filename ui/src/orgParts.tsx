// Parts the organization's views share (Organization.tsx, orgProject.tsx,
// orgWorkgroups.tsx).
import { useState, type FormEvent, type ReactNode } from "react";
import { Modal } from "./channels";
import { said } from "./orgApi";

/** A change to confirm: what it does, and the button that does it. */
export function Confirm({ title, verb, children, run, onClose }: { title: string; verb: string; children: ReactNode; run: () => Promise<void>; onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const go = async () => {
    setBusy(true);
    setErr(null);
    try {
      await run();
      onClose();
    } catch (e) {
      setErr(said(e));
      setBusy(false);
    }
  };
  return (
    <Modal title={title} onClose={onClose}>
      <div className="org-confirm">
        {children}
        {err && <div className="error-bar" role="alert">{err}</div>}
        <div className="signin-actions">
          <button className="btn ghost" onClick={onClose}>Cancel</button>
          <button className="btn danger" disabled={busy} onClick={() => void go()}>{verb}</button>
        </div>
      </div>
    </Modal>
  );
}

/** Run one change at a time, and keep what the controller said of the last. */
export function useChange() {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const run = async (f: () => Promise<unknown>): Promise<boolean> => {
    setBusy(true);
    setErr(null);
    try {
      await f();
      return true;
    } catch (e) {
      setErr(said(e));
      return false;
    } finally {
      setBusy(false);
    }
  };
  return { busy, err, run, say: setErr };
}

/** One line to fill in, with its button. */
export function LineForm({ children, verb, busy, ready, onSubmit }: { children: ReactNode; verb: string; busy: boolean; ready: boolean; onSubmit: () => void }) {
  const go = (e: FormEvent) => {
    e.preventDefault();
    if (ready && !busy) onSubmit();
  };
  return (
    <form className="org-line" onSubmit={go}>
      {children}
      <button className="btn sm" disabled={busy || !ready}>{verb}</button>
    </form>
  );
}
