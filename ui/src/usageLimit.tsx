// Usage limits (PROPOSALS-2026-12-F §F1): an agent a subscription's limit
// stopped reads as paused until the reset, wherever it is listed, and its
// status line offers to continue at the reset or now.

import { useState } from "react";
import { api, type Harness, type UsageLimitState } from "./api";

/** What the operator sends to continue now; the node sends the same at
 *  the reset. */
export const CONTINUE_TEXT = "Your usage limit has reset. Continue where you left off.";

/** "Claude's 5-hour limit". */
export function limitName(l: UsageLimitState, harness?: Harness | string | null): string {
  const who = harness === "codex" ? "Codex" : harness === "agy" ? "agy" : "Claude";
  const what =
    l.limit === "five_hour"
      ? "5-hour limit"
      : l.limit === "seven_day"
        ? "weekly limit"
        : l.limit === "seven_day_opus"
          ? "weekly Opus limit"
          : l.limit === "seven_day_sonnet"
            ? "weekly Sonnet limit"
            : !l.limit || l.limit === "usage"
              ? "usage limit"
              : `${l.limit.replace(/_/g, " ")} limit`;
  return `${who}'s ${what}`;
}

/** The reset as a clock time: "4:00 PM", or "Tue 4:00 PM" past a day. */
export function resetClock(at: number): string {
  const d = new Date(at * 1000);
  const time = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  return at * 1000 - Date.now() > 20 * 3600 * 1000 ? `${d.toLocaleDateString([], { weekday: "short" })} ${time}` : time;
}

/** A chip for lists: "paused until 4:00 PM". */
export function PausedChip({ limit, harness }: { limit?: UsageLimitState | null; harness?: Harness | string | null }) {
  if (!limit) return null;
  const until = limit.resets_at ? ` until ${resetClock(limit.resets_at)}` : "";
  return (
    <span className="chip paused-chip" title={`${limitName(limit, harness)} stopped it${limit.continue_at_reset ? "; it continues at the reset" : ""}`}>
      paused{until}
    </span>
  );
}

/** The status line's paused reading and its two actions. */
export function LimitLine({
  name,
  limit,
  harness,
  onContinueNow,
}: {
  name: string;
  limit: UsageLimitState;
  harness?: Harness | string | null;
  onContinueNow: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const clock = limit.resets_at ? resetClock(limit.resets_at) : null;
  const toggle = async () => {
    setBusy(true);
    setErr(null);
    try {
      await api.limitContinue(name, !limit.continue_at_reset);
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <span className="limit-line">
      <span className="limit-paused">paused</span>
      <span className="dim"> · {limitName(limit, harness)}</span>
      {clock && <span className="dim"> · resets {clock}</span>}
      {clock && (
        <button
          className={`btn ghost sm limit-btn${limit.continue_at_reset ? " on" : ""}`}
          aria-pressed={limit.continue_at_reset}
          disabled={busy}
          onClick={() => void toggle()}
          title={
            limit.continue_at_reset
              ? `At ${clock} the node tells the agent to continue${limit.by_project ? " (the project's setting)" : ""}. Select to turn it off.`
              : `At ${clock}, tell the agent to continue where it left off`
          }
        >
          {limit.continue_at_reset ? `continues at ${clock}` : `continue at ${clock}`}
        </button>
      )}
      <button className="btn ghost sm limit-btn" onClick={onContinueNow} title="Tell the agent to continue now. If the limit still holds, it stops again.">
        continue now
      </button>
      {err && <span className="error-text"> {err}</span>}
    </span>
  );
}
