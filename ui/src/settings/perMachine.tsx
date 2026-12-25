// The runtime defaults of one machine, where it differs from the others,
// and what each machine's agents start with (PROPOSALS-MCP.md §5).
import { useEffect, useState } from "react";
import { api, type Harness, type HarnessDefaultsView } from "../api";
import { ErrorBar } from "../components";
import { RuntimeOptions } from "../runtimeOptions";
import { errText } from "./kit";

export function PerMachine({ view, onChanged }: { view: HarnessDefaultsView; onChanged: () => Promise<unknown> }) {
  const [scope, setScope] = useState(view.me);
  const [harness, setHarness] = useState<Harness>("claude");
  const [args, setArgs] = useState("");
  /** Claude's compact point, in thousands of tokens; empty = Claude decides. */
  const [compactK, setCompactK] = useState("");
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The field shows the row for the chosen scope, if any.
  useEffect(() => {
    const row = view.rows.find((r) => r.scope === `node:${scope}` && r.harness === harness);
    setArgs(row?.args ?? "");
    setCompactK(row?.compact_window ? String(Math.round(row.compact_window / 1000)) : "");
    setSaved(false);
  }, [view, scope, harness]);
  const hasRow = view.rows.some((r) => r.scope === `node:${scope}` && r.harness === harness);

  async function save() {
    if (busy) return;
    setError(null);
    setSaved(false);
    const k = compactK.trim();
    let compact: number | null = null;
    if (harness === "claude" && k !== "") {
      const n = Number(k);
      if (!Number.isFinite(n) || n < 100) {
        setError("The compact point must be a number of thousands of tokens, at least 100 (Claude ignores a smaller one).");
        return;
      }
      compact = Math.round(n) * 1000;
    }
    setBusy(true);
    try {
      await api.putHarnessDefault(scope, harness, args.trim(), compact);
      await onChanged();
      setSaved(true);
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  }
  async function clear() {
    if (busy) return;
    setError(null);
    setBusy(true);
    try {
      await api.deleteHarnessDefault(scope, harness);
      await onChanged();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form
      className="mesh-card"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <h2 className="mesh-card-title">A machine that differs</h2>
      <p className="mesh-form-help">
        What you save here replaces the two settings above for one machine and one runtime. The table shows what each machine uses.
      </p>
      <div className="mesh-form-row hd-form">
        <select value={scope} onChange={(e) => setScope(e.target.value)} aria-label="machine">
          {view.nodes.map((n) => (
            <option key={n} value={n}>{n}</option>
          ))}
        </select>
        <select value={harness} onChange={(e) => setHarness(e.target.value as Harness)} aria-label="runtime">
          <RuntimeOptions here={false} />
        </select>
        <input
          value={args}
          onChange={(e) => {
            setArgs(e.target.value);
            setSaved(false);
          }}
          placeholder={harness === "claude" ? "for example, --chrome" : "for example, -c model=\"gpt-5.6-sol\""}
          className="mono mesh-grow"
          spellCheck={false}
          aria-label="default arguments"
        />
        {harness === "claude" && (
          <label className="mesh-compact" title="Where Claude agents compact their context, in thousands of tokens (CLAUDE_CODE_AUTO_COMPACT_WINDOW). Empty: each machine's Claude settings decide.">
            <span>compact at</span>
            <input
              value={compactK}
                  inputMode="numeric"
              onChange={(e) => {
                setCompactK(e.target.value.replace(/[^0-9]/g, ""));
                setSaved(false);
              }}
              placeholder="auto"
              className="mono"
              size={5}
              aria-label="compact at, thousands of tokens"
            />
            <span>k</span>
          </label>
        )}
        <span className="mesh-form-actions hd-acts">
        <button type="submit" className="btn sm" disabled={busy}>
          {busy ? "saving…" : saved ? "saved" : "save"}
        </button>
        {hasRow && (
          <button type="button" className="btn ghost sm" disabled={busy} onClick={() => void clear()} title={`${scope} then uses what every machine does`}>
            clear
          </button>
        )}
        </span>
      </div>
        <table className="mesh-table hd-table">
          <thead>
            <tr>
              <th>machine</th>
              <th>runtime</th>
              <th>starts with</th>
              <th>compacts at</th>
              <th>from</th>
            </tr>
          </thead>
          <tbody>
            {view.effective.map((e) => (
              <tr key={`${e.node}/${e.harness}`}>
                <td className="mono">{e.node}</td>
                <td className="mono">{e.harness}</td>
                <td className={e.args ? "mono" : "mono hd-none"} data-k="starts with">{e.args || <span className="dim">—</span>}</td>
                <td className={e.harness === "claude" ? "mono" : "mono hd-none"} data-k="compacts at">
                  {e.harness !== "claude" ? <span className="dim">—</span> : e.compact_window ? `${Math.round(e.compact_window / 1000)}k` : <span className="dim">Claude settings</span>}
                </td>
                <td className={e.source ? "dim" : "dim hd-none"} data-k="from">{e.source === "mesh" ? "every machine" : e.source ? `set for ${e.node}` : ""}</td>
              </tr>
            ))}
          </tbody>
        </table>
      <ErrorBar error={error} />
    </form>
  );
}
