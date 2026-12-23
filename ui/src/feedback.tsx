// Send feedback: a GitHub issue, with a report of how Aspen behaved to go
// with it (docs/MEASUREMENTS.md, PROPOSALS-2026-12-N §3 and §6). The person
// reads the report here, copies or saves it, and attaches it themselves.
// Nothing is sent from the console: the link opens GitHub in a new tab.
import { useEffect, useState } from "react";
import { api, type MeasuredReport } from "./api";
import { Modal } from "./channels";
import { Copy } from "./meshPanel";
import { saveBlob } from "./util";
import "./feedback.css";

/** GitHub takes at most 65,536 characters in an issue. */
const PASTE_LIMIT = 60_000;

/** Open the dialog from anywhere; `node` limits the report to one machine. */
export function openFeedback(node?: string) {
  window.dispatchEvent(new CustomEvent("aspen:feedback", { detail: node }));
}

/** A new issue, with only the console's version filled in. */
export function issueUrl(version: string): string {
  const body = `**What happened, or what would help?**\n\n\n\n**What did you expect?**\n\n\n\nAspen ${version}\n`;
  return `https://github.com/methodify/aspen/issues/new?body=${encodeURIComponent(body)}`;
}

/** Mounted once, in the shell. */
export function Feedback() {
  const [open, setOpen] = useState<{ node?: string } | null>(null);
  useEffect(() => {
    const on = (e: Event) => setOpen({ node: (e as CustomEvent<string | undefined>).detail || undefined });
    window.addEventListener("aspen:feedback", on);
    return () => window.removeEventListener("aspen:feedback", on);
  }, []);
  return open && <FeedbackDialog node={open.node} onClose={() => setOpen(null)} />;
}

function FeedbackDialog({ node, onClose }: { node?: string; onClose: () => void }) {
  const [report, setReport] = useState<MeasuredReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    api
      .meshReport(4, node)
      .then((r) => live && setReport(r))
      .catch((e) => live && setError(e instanceof Error ? e.message : String(e)));
    return () => {
      live = false;
    };
  }, [node]);
  return (
    <Modal title="Send feedback" onClose={onClose}>
      <div className="feedback">
        <p>
          Tell the people who make Aspen what went wrong, or what would help. You write it as an issue on GitHub, which needs a GitHub account. <strong>Anyone can read an issue there.</strong>
        </p>
        <p>
          If Aspen is slow or loses its links, this report helps to find out why. It shows how Aspen behaved on {node ?? "your machines"} in the last 4 weeks, without names, paths, or message text. Read it first. Nothing is sent until you add it to an issue yourself.
        </p>
        {error ? (
          <div className="error-inline" role="alert">The report couldn't be made: {error}</div>
        ) : !report ? (
          <div className="mono-meta">making the report…</div>
        ) : report.machines === 0 ? (
          <p>There's nothing to report yet: no measurements are kept on {node ?? "your machines"}.</p>
        ) : (
          <textarea className="feedback-report" readOnly value={report.text} aria-label="The report" spellCheck={false} />
        )}
        {report && report.text.length > PASTE_LIMIT && <p>The report is too long to paste into an issue. Save it, and attach the file.</p>}
        <div className="feedback-acts">
          {report && report.machines > 0 && (
            <>
              <Copy text={report.text} label="Copy report" />
              <button type="button" className="btn ghost sm" onClick={() => saveBlob(new Blob([report.text], { type: "text/markdown" }), report.name)}>Save report</button>
            </>
          )}
          <span className="spacer" />
          <a className="btn primary sm" href={issueUrl(__ASPEN_UI_VERSION__)} target="_blank" rel="noopener noreferrer">Open an issue on GitHub</a>
        </div>
      </div>
    </Modal>
  );
}
