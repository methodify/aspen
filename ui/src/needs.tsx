// Needs-you cards: permission prompts and questions, answerable in place.
// Shared by Now (the operator's inbox of consequence) and anywhere else a
// prompt needs answering.

import { useMemo, useState } from "react";
import { conflictWords } from "./memoryConflict";
import { useNavigate } from "react-router-dom";
import {
  type MemoryConflict, api, type Adoption, type OpenPrompt, type PermissionAnswer } from "./api";
import { relTime } from "./components";
import { useAppData } from "./App";
import { buildQuestionUpdatedInput, hasSuggestions, parseQuestions, summarizeSuggestions, type QuestionSpec } from "./pages/sessionExtras";
import "./pages/command.css";

/* ── Collapsed key-field summary of a permission's tool input ───────── */

const KEY_FIELDS = ["file_path", "command", "path", "url", "pattern", "prompt", "description"];

export function summarizeInput(input: unknown): { k: string; v: string }[] {
  if (!input || typeof input !== "object") return [];
  const obj = input as Record<string, unknown>;
  const out: { k: string; v: string }[] = [];
  for (const k of KEY_FIELDS) {
    const v = obj[k];
    if (typeof v === "string" || typeof v === "number" || typeof v === "boolean") {
      out.push({ k, v: String(v) });
    }
  }
  if (out.length === 0) {
    for (const [k, v] of Object.entries(obj).slice(0, 3)) {
      if (typeof v === "string" || typeof v === "number" || typeof v === "boolean") {
        out.push({ k, v: String(v) });
      }
    }
  }
  return out;
}

export function prettyJson(v: unknown): string {
  try {
    return JSON.stringify(v, null, 2) ?? String(v);
  } catch {
    return String(v);
  }
}

export function NodeChip({ node }: { node: string | null }) {
  if (!node) return null;
  return <span className="node-chip">{node}</span>;
}

/* ── Permission gate card ───────────────────────────────────────────── */

/** A permission prompt (also the session pane's, for one card everywhere):
 *  `onAnswered` gets the answer that went to the node. */
export function PermCard({ prompt, onAnswered }: { prompt: OpenPrompt; onAnswered: (a: PermissionAnswer) => void }) {
  const [expanded, setExpanded] = useState(false);
  const [denying, setDenying] = useState(false);
  const [denyMsg, setDenyMsg] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const canAlways = hasSuggestions(prompt.suggestions);
  // What "always allow" grants, in words (the pane's card said it; now
  // this one, the only one, does).
  const grantScope = canAlways ? (summarizeSuggestions(prompt.suggestions) ?? "the runtime's suggested rule") : null;
  const summary = summarizeInput(prompt.input);
  // The harness's own decision set (HARNESSES.md §1); when present it is
  // the buttons, and the chosen id goes back verbatim.
  const decisions = prompt.decisions ?? [];
  const allowDecisions = decisions.filter((d) => d.allow);
  const denyDecision = decisions.find((d) => !d.allow);
  const [denyId, setDenyId] = useState<string | undefined>(undefined);
  // Codex's and agy's approval replies have no channel for a reason
  // (H-7; ACP has no field for it): deny is one click there, with no text
  // field that would go nowhere.
  const { agents } = useAppData();
  const promptHarness = agents.find((a) => a.name === prompt.agent)?.harness;
  const noDenyText = promptHarness === "codex" || promptHarness === "agy";

  async function answer(a: { allow: boolean; message?: string; updated_permissions?: unknown; decision_id?: string }) {
    setBusy(true);
    setErr(null);
    try {
      await api.answerPermission(prompt.agent, prompt.request_id, a);
      onAnswered(a);
    } catch (e) {
      setErr(e instanceof Error ? e.message : "answer failed");
      setBusy(false);
    }
  }

  return (
    <div className="needs-card perm">
      <div className="needs-head">
        <span className="needs-kind">gate</span>
        <span className="mono" style={{ fontWeight: 600 }}>@{prompt.agent}</span>
        <NodeChip node={prompt.node} />
        <span className="mono" style={{ fontSize: 12 }}>{prompt.tool_name}</span>
        {prompt.tool_kind && prompt.tool_kind !== "other" && (
          <span className="chip mono" title="what this tool does">{prompt.tool_kind.replace("_", " ")}</span>
        )}
        <span style={{ flex: 1 }} />
        {prompt.asked_at > 0 && <span className="mono-meta">asked {relTime(prompt.asked_at)} ago</span>}
      </div>
      <div className="needs-body">
        {summary.length === 0 && !expanded ? (
          <div className="mono-meta">no input to summarize</div>
        ) : (
          !expanded &&
          summary.map(({ k, v }) => (
            <div key={k} className="perm-kv">
              <span className="k">{k}</span>
              <span className="v" title={v}>{v}</span>
            </div>
          ))
        )}
        {expanded && <pre className="needs-input-full">{prettyJson(prompt.input)}</pre>}
        <button className="btn ghost sm" style={{ marginTop: 6 }} onClick={() => setExpanded((x) => !x)}>
          {expanded ? "collapse" : "expand input"}
        </button>
        {err && <div className="error-bar" style={{ marginTop: 8 }}>{err}</div>}
        <div className="needs-actions">
          {denying ? (
            <>
              <input
                autoFocus
                className="deny-input"
                placeholder="why not — the agent sees this"
                value={denyMsg}
                onChange={(e) => setDenyMsg(e.target.value)}
                onKeyDown={(e) => e.key === "Enter" && void answer({ allow: false, message: denyMsg.trim() || undefined, decision_id: denyId })}
              />
              <button className="btn ghost sm" disabled={busy} onClick={() => setDenying(false)}>cancel</button>
              <button
                className="btn danger sm"
                disabled={busy}
                onClick={() => answer({ allow: false, message: denyMsg.trim() || undefined, decision_id: denyId })}
              >
                {denyDecision?.label ?? "deny"}
              </button>
            </>
          ) : allowDecisions.length > 0 ? (
            <>
              {allowDecisions.map((d, i) => (
                <button
                  key={d.id}
                  className={i === 0 ? "btn primary sm" : "btn sm"}
                  disabled={busy}
                  title={d.scope && d.scope !== "once" ? `applies for the ${d.scope}` : undefined}
                  onClick={() =>
                    answer({
                      allow: true,
                      decision_id: d.id,
                      ...(d.scope === "always" && canAlways ? { updated_permissions: prompt.suggestions } : {}),
                    })
                  }
                >
                  {d.label}
                </button>
              ))}
              <button
                className="btn ghost sm"
                disabled={busy}
                title={noDenyText ? "Codex takes no reason with a denial" : undefined}
                onClick={() => {
                  if (noDenyText) {
                    void answer({ allow: false, decision_id: denyDecision?.id });
                    return;
                  }
                  setDenyId(denyDecision?.id);
                  setDenying(true);
                }}
              >
                {denyDecision?.label ?? "deny"}{noDenyText ? "" : "…"}
              </button>
            </>
          ) : (
            <>
              <button className="btn primary sm" disabled={busy} onClick={() => answer({ allow: true })}>
                allow
              </button>
              {canAlways && (
                <button
                  className="btn sm"
                  disabled={busy}
                  onClick={() => answer({ allow: true, updated_permissions: prompt.suggestions })}
                  title={grantScope ? `always allow: ${grantScope}` : undefined}
                >
                  always allow
                </button>
              )}
              <button className="btn ghost sm" disabled={busy} onClick={() => setDenying(true)}>
                deny…
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

/* ── Question card (AskUserQuestion) ────────────────────────────────── */

export function QuestionCard({ prompt, onAnswered }: { prompt: OpenPrompt; onAnswered: (a: PermissionAnswer) => void }) {
  const questions = useMemo(() => parseQuestions(prompt.input) ?? [], [prompt.input]);
  const [picks, setPicks] = useState<Record<string, string[]>>({});
  const [response, setResponse] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  function toggle(q: QuestionSpec, label: string) {
    setPicks((p) => {
      const cur = p[q.question] ?? [];
      if (q.multiSelect) {
        return {
          ...p,
          [q.question]: cur.includes(label) ? cur.filter((l) => l !== label) : [...cur, label],
        };
      }
      return { ...p, [q.question]: cur.includes(label) ? [] : [label] };
    });
  }

  async function submit(skip: boolean) {
    setBusy(true);
    setErr(null);
    // One builder for both cards (sessionExtras.ts): it decides where the
    // free text goes so the CLI keeps the picks.
    const updated_input = skip
      ? { questions: (prompt.input as { questions?: unknown } | null)?.questions, answers: {} }
      : buildQuestionUpdatedInput(prompt.input, questions, questions.map((q) => picks[q.question] ?? []), response);
    try {
      await api.answerPermission(prompt.agent, prompt.request_id, { allow: true, updated_input });
      onAnswered({ allow: true, updated_input });
    } catch (e) {
      setErr(e instanceof Error ? e.message : "answer failed");
      setBusy(false);
    }
  }

  const anyPick = Object.values(picks).some((v) => v.length > 0) || response.trim().length > 0;

  return (
    <div className="needs-card question">
      <div className="needs-head">
        <span className="needs-kind">question</span>
        <span className="mono" style={{ fontWeight: 600 }}>@{prompt.agent}</span>
        <NodeChip node={prompt.node} />
        <span style={{ flex: 1 }} />
        {prompt.asked_at > 0 && <span className="mono-meta">asked {relTime(prompt.asked_at)} ago</span>}
      </div>
      <div className="needs-body">
        {questions.length === 0 && <div className="mono-meta">malformed question payload</div>}
        {questions.map((q) => {
          const sel = picks[q.question] ?? [];
          return (
            <div key={q.question} className="q-block">
              {q.header && <div className="label" style={{ marginBottom: 4 }}>{q.header}</div>}
              <div className="q-text">{q.question}</div>
              {q.kind === "choice" ? (
                <div className="q-options">
                  {q.options.map((o) => (
                    <button
                      key={o.label}
                      type="button"
                      className="q-option"
                      aria-pressed={sel.includes(o.label)}
                      onClick={() => toggle(q, o.label)}
                    >
                      {o.label}
                      {o.description && <span className="q-desc">{o.description}</span>}
                    </button>
                  ))}
                </div>
              ) : (
                <input
                  className="q-response"
                  type={q.kind === "number" ? "number" : "text"}
                  min={q.min}
                  max={q.max}
                  value={sel[0] ?? ""}
                  placeholder={q.kind === "number" ? "a number" : "your answer"}
                  onChange={(e) => {
                    const v = e.target.value;
                    setPicks((p) => ({ ...p, [q.question]: v ? [v] : [] }));
                  }}
                />
              )}
              {q.multiSelect && <div className="mono-meta" style={{ marginTop: 4 }}>multi-select</div>}
            </div>
          );
        })}
        <textarea
          className="q-response"
          rows={2}
          placeholder="optional free-text response"
          value={response}
          onChange={(e) => setResponse(e.target.value)}
        />
        {err && <div className="error-bar" style={{ marginTop: 8 }}>{err}</div>}
        <div className="needs-actions">
          <button className="btn primary sm" disabled={busy || !anyPick} onClick={() => submit(false)}>
            submit answers
          </button>
          <button className="btn ghost sm" disabled={busy} onClick={() => submit(true)}>
            skip
          </button>
        </div>
      </div>
    </div>
  );
}

/** A memory conflict card (MEMORY.md): keep mine drops the incoming copy;
 *  take theirs replaces the file with it. After a repo move both files are
 *  the same agent's, so the card names the two repos instead. */
export function MemoryConflictCard({ c, onDone }: { c: MemoryConflict; onDone: () => void }) {
  const w = conflictWords(c);
  const moved = w.moved;
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  async function act(choice: "mine" | "theirs") {
    setBusy(true);
    setErr(null);
    try {
      await api.resolveMemory(c, choice);
      onDone();
    } catch (e) {
      setErr(e instanceof Error ? e.message : "failed");
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="need-card need-cue" style={{ flexWrap: "wrap" }}>
      <span className="chip mono" style={{ color: "var(--sig-normal)" }}>memory conflict</span>
      {moved ? (
        <span>
          An agent moved from <span className="mono">#{c.from}</span> to <span className="mono">#{c.handle}</span>. #{c.handle} already had a different <span className="mono">{c.rel}</span>, so the copy from #{c.from} is next to it as <span className="mono">{c.copy}</span>.
        </span>
      ) : (
        <span>
          <span className="mono">#{c.handle}</span> memory <span className="mono">{c.rel}</span> was changed here and on {c.from} since the two last matched; {c.from}'s copy is next to it as <span className="mono">{c.copy}</span>
        </span>
      )}
      <span className="mono-meta">{relTime(c.at)} ago</span>
      {c.node && <NodeChip node={c.node} />}
      <span style={{ flex: 1 }} />
      <button className="btn sm" disabled={busy} onClick={() => void act("mine")} title={w.mineTitle}>{w.mine}</button>
      <button className="btn sm" disabled={busy} onClick={() => void act("theirs")} title={w.theirsTitle}>{w.theirs}</button>
      {err && <span className="error-text mono-meta">{err}</span>}
    </div>
  );
}

/* ── adoption: a session happened to an agent outside Aspen ─────────── */

/** Which identity follows a session that was forked or driven from outside
 *  Aspen. Nothing moves until a human answers; ignore is the default. */
export function AdoptionCard({ a, onDone }: { a: Adoption; onDone: () => void }) {
  const nav = useNavigate();
  const [splitName, setSplitName] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const agent = a.of_agent ?? "?";
  const bare = agent.split("@")[0];
  const who = a.entrypoint === "sdk-cli" || a.entrypoint === "cli" ? "a terminal" : a.entrypoint ? `“${a.entrypoint}”` : "elsewhere";
  async function act(action: "carry" | "split" | "ignore" | "revive", name?: string) {
    setBusy(true);
    setErr(null);
    try {
      const r = await api.resolveAdoption(a.id, action, name, a.node);
      onDone();
      if ((action === "carry" || action === "split") && r.agent) {
        nav(`/session/${encodeURIComponent(a.node ? `${r.agent}@${a.node}` : r.agent)}`);
      }
    } catch (e) {
      setErr(e instanceof Error ? e.message : "failed");
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="need-card need-cue" style={{ flexWrap: "wrap" }}>
      <span className="chip mono" style={{ color: "var(--sig-normal)" }}>{a.kind === "fork" ? "forked" : "in use elsewhere"}</span>
      {a.kind === "fork" ? (
        <span>
          a branch of <span className="mono">@{bare}</span>’s session was started from {who}
          {a.title ? <span className="dim"> — “{a.title}”</span> : null}
        </span>
      ) : (
        <span>
          <span className="mono">@{bare}</span>’s session is in use from {who} while the agent is stopped
          {a.title ? <span className="dim"> — “{a.title}”</span> : null}
        </span>
      )}
      <span className="mono-meta">{a.session_id.slice(0, 8)} · {relTime(a.first_seen)} ago</span>
      {a.node && <NodeChip node={a.node} />}
      <span style={{ flex: 1 }} />
      {a.kind === "fork" && splitName === null && (
        <>
          <button className="btn sm" disabled={busy} onClick={() => void act("carry")} title={`@${bare} continues on the branch; its current transcript is kept as an earlier point`}>
            move @{bare} here
          </button>
          <button className="btn sm" disabled={busy} onClick={() => setSplitName(`${bare}-2`)} title="the branch becomes a new agent; the original keeps its session">
            new agent…
          </button>
        </>
      )}
      {a.kind === "fork" && splitName !== null && (
        <>
          <input
            className="mono"
            value={splitName}
            onChange={(e) => setSplitName(e.target.value)}
            autoFocus
            style={{ width: 140 }}
            aria-label="new agent name"
            onKeyDown={(e) => {
              if (e.key === "Enter") void act("split", splitName);
              if (e.key === "Escape") setSplitName(null);
            }}
          />
          <button className="btn primary sm" disabled={busy || !splitName.trim()} onClick={() => void act("split", splitName)}>
            start @{splitName.trim() || "…"}
          </button>
          <button className="btn ghost sm" onClick={() => setSplitName(null)}>cancel</button>
        </>
      )}
      {a.kind === "resumed" && (
        <button className="btn sm" disabled={busy} onClick={() => void act("revive")} title="start the agent again on this session (after the other program is done with it)">
          start @{bare} again
        </button>
      )}
      <button className="btn ghost sm" disabled={busy} onClick={() => void act("ignore")}>ignore</button>
      {err && <span className="mono-meta" style={{ color: "var(--sig-gate)", flexBasis: "100%" }}>{err}</span>}
    </div>
  );
}
