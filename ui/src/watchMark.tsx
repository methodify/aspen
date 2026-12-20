// The watchdog's mark on an agent (PROPOSALS-2026-12-G §G3): "quiet 14m",
// "Bash running 40m", "retrying ×4", and "stuck or thinking?", which asks
// a side copy of the agent for one line without disturbing it.
import { useState } from "react";
import { api, type WatchMark, type WatchState } from "./api";
import { relTime } from "./components";

function markText(m: WatchMark): string {
  switch (m.kind) {
    case "quiet":
      return `quiet ${relTime(m.since)}`;
    case "tool":
      return `${m.tool ?? "tool"} running ${relTime(m.since)}`;
    case "retrying":
      return `retrying ×${m.retries ?? "?"}`;
  }
}

function markHint(m: WatchMark): string {
  switch (m.kind) {
    case "quiet":
      return "Busy, with no word from the runtime and no tool running. It may be thinking, or stuck.";
    case "tool":
      return "One tool call has run a long time. It may be a long build or test run, or it may hang.";
    case "retrying":
      return "The runtime keeps retrying its API calls. The service may be slow or down.";
  }
}

/** A chip for lists and cards; nothing without a mark. */
export function WatchChip({ watch }: { watch?: WatchState | null }) {
  const m = watch?.mark;
  if (!m) return null;
  return (
    <span className={`chip watch-chip ${m.kind}`} title={markHint(m)}>
      {markText(m)}
    </span>
  );
}

/** Whether this runtime can answer "stuck or thinking?". */
export function canGlance(harness?: string | null): boolean {
  return harness === "claude" || harness === "codex";
}

/** The mark, "stuck or thinking?", and the answer beside it. */
export function WatchLine({ name, harness, watch, compact }: { name: string; harness?: string | null; watch?: WatchState | null; compact?: boolean }) {
  const [asking, setAsking] = useState(false);
  const [answer, setAnswer] = useState<{ text: string; at: number } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const m = watch?.mark;
  const glance = answer ?? watch?.glance ?? null;
  if (!m && !glance) return null;
  const ask = () => {
    setAsking(true);
    setErr(null);
    api
      .glance(name)
      .then(setAnswer)
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)))
      .finally(() => setAsking(false));
  };
  return (
    <span className={`watch-line${compact ? " compact" : ""}`}>
      <WatchChip watch={watch} />
      {m && canGlance(harness) && (
        <button
          type="button"
          className="link watch-ask"
          disabled={asking}
          onClick={(e) => {
            e.stopPropagation();
            ask();
          }}
          title="Ask a side copy of the agent what it is doing. The agent is not disturbed."
        >
          {asking ? "asking…" : "stuck or thinking?"}
        </button>
      )}
      {glance && (
        <span className="watch-glance" title={`answered ${relTime(glance.at)} ago, by a side copy of the agent`}>
          “{glance.text}”
        </span>
      )}
      {err && <span className="watch-err">{err}</span>}
    </span>
  );
}
