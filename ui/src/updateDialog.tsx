// Says that a new version of the console is ready (w-eb8b). The button at
// the foot of the page (App.tsx, PwaPill) stays, for anyone who closes this.
import { useEffect, useState } from "react";
import { Modal } from "./channels";
import { pwa } from "./pwa";
import { inDialog, unsaved } from "./ownMachine";

/** It waits until nobody has typed for this long. */
const QUIET = 3_000;

/** Whether to open it now: it's for a version not put off yet, and it
 *  doesn't come between someone and what they're doing. */
export const opens = (c: { ready: boolean; putOff: boolean; inDialog: boolean; typedAt: number; now: number }): boolean =>
  c.ready && !c.putOff && !c.inDialog && c.now - c.typedAt >= QUIET;

let typedAt = 0;
document.addEventListener("keydown", () => void (typedAt = Date.now()), true);

export function UpdateDialog() {
  const [, setTick] = useState(0);
  const [open, setOpen] = useState(false);
  useEffect(() => pwa.onChange(() => setTick((n) => n + 1)), []);
  const waits = pwa.needRefresh && !pwa.putOff && !open;
  useEffect(() => {
    if (!waits) return;
    const look = () => opens({ ready: pwa.needRefresh, putOff: pwa.putOff, inDialog: inDialog(), typedAt, now: Date.now() }) && setOpen(true);
    look();
    const t = window.setInterval(look, 1_000);
    return () => window.clearInterval(t);
  }, [waits]);
  if (!open) return null;
  const later = () => {
    pwa.later();
    setOpen(false);
  };
  return (
    <Modal title="A new version of the console is ready" onClose={later}>
      <div className="update-dialog">
        <p>This page still runs version {__ASPEN_UI_VERSION__}. Reloading it takes a moment and starts the new version. Agents keep working in the meantime.</p>
        {unsaved() && <p>This page has text that isn't saved. Reloading discards it.</p>}
        <p className="mono-meta">The update also stays available from the reload button in the console.</p>
        <div className="signin-actions">
          <button className="btn ghost" onClick={later}>Later</button>
          <button className="btn primary" onClick={() => pwa.reload()}>Reload now</button>
        </div>
      </div>
    </Modal>
  );
}
