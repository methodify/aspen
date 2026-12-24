// The answer to a work item about a new version of a standard
// (docs/LIBRARIES.md): what changed, and one word about it. Such an item
// has no plain close, so the project's record always says what was decided.
import { useState } from "react";
import { api, type StandardAbout, type StandardChanges } from "../api";

const errText = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** A date field's day as the node keeps it, its start in UTC; null when it's empty or past. */
export function untilOf(day: string, now = Date.now()): number | null {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(day)) return null;
  const t = Date.parse(`${day}T00:00:00Z`);
  return Number.isFinite(t) && t > now ? t / 1000 : null;
}

export function diffClass(line: string): string | undefined {
  if (line.startsWith("+++") || line.startsWith("---")) return "diff-file";
  return line.startsWith("+") ? "diff-add" : line.startsWith("-") ? "diff-del" : undefined;
}

export function StandardAnswer({ project, about, onDone }: { project: string; about: StandardAbout; onDone: () => void }) {
  const [changes, setChanges] = useState<StandardChanges | null>(null);
  const [note, setNote] = useState("");
  const [day, setDay] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const until = untilOf(day);

  const run = (p: Promise<unknown>) => {
    setBusy(true);
    setErr(null);
    return p.catch((e) => setErr(errText(e))).finally(() => setBusy(false));
  };
  const answer = (word: "taken" | "later" | "differs") =>
    void run(
      api
        .standardReview(project, { library: about.library, name: about.name, word, note: note.trim(), until: word === "later" && until ? until : undefined })
        .then(onDone),
    );

  return (
    <div className="std-answer">
      <div className="work-actions">
        <button
          type="button"
          className="btn ghost sm"
          disabled={busy}
          aria-expanded={!!changes}
          onClick={() => (changes ? setChanges(null) : void run(api.standardChanges(project, about.library, about.name).then(setChanges)))}
        >
          {changes ? "hide the changes" : "show the changes"}
        </button>
      </div>
      {changes && (
        <pre className="tool-diff std-diff" tabIndex={0} aria-label={`what changed from version ${changes.from} to ${changes.to}`}>
          {changes.diff.split("\n").map((l, i) => (
            <span key={i} className={diffClass(l)}>{`${l}\n`}</span>
          ))}
        </pre>
      )}
      <input value={note} onChange={(e) => setNote(e.target.value)} placeholder="Why, if it helps whoever reads it later" aria-label="note with your answer" />
      <div className="work-actions">
        <button type="button" className="btn primary sm" disabled={busy} onClick={() => answer("taken")} title="The project uses the new version from now on. An owner of the project can do this.">
          take version {about.version}
        </button>
        <button type="button" className="btn sm" disabled={busy || (!!day && !until)} onClick={() => answer("later")} title="The project stays on its version. With a date, this item comes back then.">
          later
        </button>
        <label className="std-until">
          <span className="mono-meta">ask again on</span>
          <input type="date" value={day} onChange={(e) => setDay(e.target.value)} />
        </label>
        {day && !until && <span className="mono-meta">Choose a date after today.</span>}
        <button type="button" className="btn sm" disabled={busy} onClick={() => answer("differs")} title="The project stays on its version and goes another way.">
          differs
        </button>
      </div>
      {err && <div className="error-bar">{err}</div>}
    </div>
  );
}
