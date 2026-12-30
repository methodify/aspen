// How a machine or browser of the organization stands now (w-16f3): a dot
// before its name, and the words after it. See `machineStatus`.
import { machineStatus, type Standing } from "../orgApi";
import { When } from "../orgNew";

export function StatusDot({ m }: { m: Standing }) {
  const s = machineStatus(m);
  return s && <i className={`org-dot ${s.tone}`} aria-hidden />;
}

export function StatusWords({ m }: { m: Standing }) {
  const s = machineStatus(m);
  if (!s) return null;
  return (
    <span className={`org-status ${s.tone}`}>
      <span title={s.why}>{s.word}</span>
      {s.seen && <> · last seen <When at={s.seen} /></>}
    </span>
  );
}
