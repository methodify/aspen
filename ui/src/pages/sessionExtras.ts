// Pure helpers for the Session view's interactive extras: question cards
// (AskUserQuestion §7.6), always-allow suggestion summaries, slash-command
// autocomplete, model normalization, context-usage summarization, render
// modes, and status-event notes. No React, no I/O — unit-testable.

import { serverNow, type RuntimeInfo } from "../api";

function asRecord(v: unknown): Record<string, unknown> | null {
  return v !== null && typeof v === "object" && !Array.isArray(v)
    ? (v as Record<string, unknown>)
    : null;
}

// ---------------------------------------------------------------------------
// AskUserQuestion (§7.6)

export interface QuestionOption {
  label: string;
  description: string | null;
}

export interface QuestionSpec {
  question: string;
  header: string | null;
  multiSelect: boolean;
  options: QuestionOption[];
  /** CLI 2.1.27x: "choice" (options) — or "text" / "number", answered
   *  with a typed string (min/max bound a number). */
  kind: "choice" | "text" | "number";
  min?: number;
  max?: number;
}

/**
 * Parse an AskUserQuestion-shaped tool input into question specs.
 * Returns null when the input carries no usable `questions` array — the
 * caller should then fall back to a plain permission card.
 */
export function parseQuestions(input: unknown): QuestionSpec[] | null {
  const r = asRecord(input);
  const raw = r?.["questions"];
  if (!Array.isArray(raw)) return null;
  const out: QuestionSpec[] = [];
  for (const entry of raw) {
    const q = asRecord(entry);
    if (!q || typeof q["question"] !== "string" || !q["question"]) continue;
    const options: QuestionOption[] = [];
    const rawOpts = q["options"];
    if (Array.isArray(rawOpts)) {
      for (const o of rawOpts) {
        const or = asRecord(o);
        if (!or || typeof or["label"] !== "string" || !or["label"]) continue;
        options.push({
          label: or["label"],
          description: typeof or["description"] === "string" ? or["description"] : null,
        });
      }
    }
    const kind = q["kind"] === "text" ? "text" : q["kind"] === "number" ? "number" : "choice";
    out.push({
      question: q["question"],
      header: typeof q["header"] === "string" && q["header"] ? q["header"] : null,
      multiSelect: q["multiSelect"] === true,
      options,
      kind,
      ...(typeof q["min"] === "number" ? { min: q["min"] } : {}),
      ...(typeof q["max"] === "number" ? { max: q["max"] } : {}),
    });
  }
  return out.length > 0 ? out : null;
}

/**
 * Build the §7.6 `updated_input` for an allow: echo the original `questions`
 * verbatim, key `answers` by question text (label for single-select, label
 * array for multiSelect, the typed string for text/number; unanswered
 * questions omitted), and attach the operator's free text.
 *
 * Where the free text goes matters (CLI 2.1.273, read from the binary):
 * a non-empty `response` makes the tool result "The user responded: …"
 * and DROPS every selection — the operator's picks never reach the model.
 * So with any pick present the free text travels as `annotations`
 * (`{ "<question>": { notes } }` on the first answered question), which
 * the result folds in beside the picks; `response` only when there are no
 * picks at all.
 */
export function buildQuestionUpdatedInput(
  originalInput: unknown,
  questions: QuestionSpec[],
  picks: string[][],
  response: string,
): Record<string, unknown> {
  const r = asRecord(originalInput);
  const answers: Record<string, string | string[]> = {};
  let firstAnswered: string | null = null;
  questions.forEach((q, i) => {
    const picked = picks[i] ?? [];
    if (picked.length === 0) return;
    if (q.kind === "choice") answers[q.question] = q.multiSelect ? picked : picked[0]!;
    else {
      const t = picked[0]!.trim();
      if (!t) return;
      answers[q.question] = t;
    }
    if (firstAnswered === null) firstAnswered = q.question;
  });
  const out: Record<string, unknown> = {
    questions: r?.["questions"] ?? [],
    answers,
  };
  const trimmed = response.trim();
  if (trimmed) {
    if (firstAnswered !== null) out["annotations"] = { [firstAnswered]: { notes: trimmed } };
    else out["response"] = trimmed;
  }
  return out;
}

// ---------------------------------------------------------------------------
// Always-allow suggestion summaries (§7.4 PermissionUpdate[])

/**
 * Human-readable summary of the CLI's suggested permission grant, when the
 * shape is recognizable; null otherwise (caller shows a generic caption).
 */
export function summarizeSuggestions(suggestions: unknown): string | null {
  if (!Array.isArray(suggestions) || suggestions.length === 0) return null;
  const parts: string[] = [];
  for (const entry of suggestions) {
    const r = asRecord(entry);
    if (!r) continue;
    const type = r["type"];
    if (type === "setMode" && typeof r["mode"] === "string") {
      parts.push(`mode → ${r["mode"]}`);
      continue;
    }
    if (type === "addDirectories" && Array.isArray(r["directories"])) {
      const dirs = r["directories"].filter((d): d is string => typeof d === "string");
      if (dirs.length) parts.push(`add dirs ${dirs.join(", ")}`);
      continue;
    }
    if ((type === "addRules" || type === "replaceRules") && Array.isArray(r["rules"])) {
      const rules: string[] = [];
      for (const rule of r["rules"]) {
        const rr = asRecord(rule);
        if (!rr || typeof rr["toolName"] !== "string") continue;
        rules.push(
          typeof rr["ruleContent"] === "string" && rr["ruleContent"]
            ? `${rr["toolName"]}(${rr["ruleContent"]})`
            : rr["toolName"],
        );
      }
      if (rules.length) {
        const dest = typeof r["destination"] === "string" ? ` · ${r["destination"]}` : "";
        parts.push(`allow ${rules.join(", ")}${dest}`);
      }
      continue;
    }
  }
  return parts.length > 0 ? parts.join("; ") : null;
}

/** True when the suggestions payload can back an "always allow" button. */
export function hasSuggestions(suggestions: unknown): boolean {
  return Array.isArray(suggestions) && suggestions.length > 0;
}

// ---------------------------------------------------------------------------
// Slash-command autocomplete

export interface SlashCommand {
  name: string;
  description: string | null;
  argumentHint: string | null;
}

export function slashCommandsOf(runtime: RuntimeInfo | null): SlashCommand[] {
  const raw = runtime?.handshake?.commands;
  if (!Array.isArray(raw)) return [];
  const out: SlashCommand[] = [];
  for (const c of raw) {
    const r = asRecord(c);
    if (!r || typeof r["name"] !== "string" || !r["name"]) continue;
    out.push({
      name: r["name"],
      description: typeof r["description"] === "string" ? r["description"] : null,
      argumentHint: typeof r["argumentHint"] === "string" ? r["argumentHint"] : null,
    });
  }
  return out.sort((a, b) => a.name.localeCompare(b.name));
}

/**
 * The partial command being typed, or null when the draft is not in the
 * "typing a slash command name" state (must be `/name-ish` with no spaces).
 */
export function slashPartialOf(draft: string): string | null {
  const m = /^\/([A-Za-z0-9:_-]*)$/.exec(draft);
  return m ? m[1]! : null;
}

/** Every command matching the partial — the list scrolls; a cap would hide
 *  commands the user can't otherwise discover. Prefix matches first, then
 *  substring matches, each group alphabetical. */
export function filterSlashCommands(commands: SlashCommand[], partial: string): SlashCommand[] {
  const p = partial.toLowerCase();
  const prefix = commands.filter((c) => c.name.toLowerCase().startsWith(p));
  const within =
    p === ""
      ? []
      : commands.filter(
          (c) => !c.name.toLowerCase().startsWith(p) && c.name.toLowerCase().includes(p),
        );
  const byName = (a: SlashCommand, b: SlashCommand) => a.name.localeCompare(b.name);
  return [...prefix.sort(byName), ...within.sort(byName)];
}

// ---------------------------------------------------------------------------
// Model list normalization (handshake.models items: strings or objects)

export interface ModelOption {
  id: string;
  label: string;
  description?: string;
}

/** The harness's model list, wherever it put it: Claude's in the raw
 *  handshake, Codex's in the neutral runtime info (its handshake is the
 *  thread). Reading only the handshake left every Codex session with just
 *  "default" — no way to pick, so everything ran on the default model. */
export function runtimeModels(rt: { handshake?: { models?: unknown[] } | null; runtime?: { models?: unknown[] } | null } | null | undefined): unknown[] {
  const h = rt?.handshake?.models;
  if (Array.isArray(h) && h.length) return h;
  const r = rt?.runtime?.models;
  return Array.isArray(r) ? r : [];
}

export function normalizeModels(models: unknown): ModelOption[] {
  if (!Array.isArray(models)) return [];
  const out: ModelOption[] = [];
  for (const m of models) {
    if (typeof m === "string" && m) {
      out.push({ id: m, label: m });
      continue;
    }
    const r = asRecord(m);
    if (!r) continue;
    // The live handshake (2.1.251) uses `value` + `displayName` (with
    // `resolvedModel` and `description`); older shapes fall back below.
    const id = [r["value"], r["id"], r["name"], r["model"]].find(
      (v): v is string => typeof v === "string" && v !== "",
    );
    if (!id) continue;
    const label = [r["displayName"], r["display_name"], r["name"]].find(
      (v): v is string => typeof v === "string" && v !== "",
    );
    const description = [r["description"], r["resolvedModel"]].find(
      (v): v is string => typeof v === "string" && v !== "",
    );
    out.push({ id, label: label ?? id, ...(description ? { description } : {}) });
  }
  // Dedupe by id, keeping first occurrence.
  const seen = new Set<string>();
  return out.filter((o) => (seen.has(o.id) ? false : (seen.add(o.id), true)));
}

// ---------------------------------------------------------------------------
// Context-usage summarization (GET /api/agents/{name}/context)

export interface ContextCategory {
  name: string;
  tokens: number;
}

export interface ContextSummary {
  /** 0–100, or null when not derivable. */
  percent: number | null;
  usedTokens: number | null;
  maxTokens: number | null;
  autoCompactThreshold: number | null;
  /** Sorted descending by tokens. */
  categories: ContextCategory[];
}

function num(v: unknown): number | null {
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

/** Defensive summary of the context-usage payload; null when nothing usable. */
export function summarizeContext(payload: unknown): ContextSummary | null {
  const r = asRecord(payload);
  if (!r) return null;

  const categories: ContextCategory[] = [];
  const rawCats = r["categories"];
  if (Array.isArray(rawCats)) {
    for (const c of rawCats) {
      const cr = asRecord(c);
      if (!cr) continue;
      const name = [cr["name"], cr["label"], cr["id"], cr["category"]].find(
        (v): v is string => typeof v === "string" && v !== "",
      );
      const tokens =
        num(cr["tokens"]) ?? num(cr["tokenCount"]) ?? num(cr["used"]) ?? num(cr["count"]);
      if (name && tokens !== null) categories.push({ name, tokens });
    }
  } else {
    const cr = asRecord(rawCats);
    if (cr) {
      for (const [name, v] of Object.entries(cr)) {
        const tokens = num(v) ?? num(asRecord(v)?.["tokens"]);
        if (tokens !== null) categories.push({ name, tokens });
      }
    }
  }
  categories.sort((a, b) => b.tokens - a.tokens);

  const maxTokens = num(r["maxTokens"]) ?? num(r["max_tokens"]);
  const catSum = categories.reduce((s, c) => s + c.tokens, 0);
  const usedTokens =
    num(r["usedTokens"]) ??
    num(r["used_tokens"]) ??
    num(r["totalTokens"]) ??
    num(r["total_tokens"]) ??
    (categories.length > 0 ? catSum : null);

  // Tokens first, when both are known: exact. A stated percentage is
  // already 0–100 (Claude's /context says 4 for 4%); reading a value of 1
  // or less as a fraction showed a 1% session as 100% (the 2026-10
  // quality pass).
  let percent: number | null = null;
  const explicit = num(r["percentage"]) ?? num(r["percent"]) ?? num(r["percentUsed"]);
  if (usedTokens !== null && maxTokens !== null && maxTokens > 0) {
    percent = (usedTokens / maxTokens) * 100;
  } else if (explicit !== null) {
    percent = explicit;
  }
  if (percent !== null) percent = Math.max(0, Math.min(100, percent));

  const autoCompactThreshold =
    num(r["autoCompactThreshold"]) ?? num(r["auto_compact_threshold"]);

  if (percent === null && categories.length === 0) return null;
  return { percent, usedTokens, maxTokens, autoCompactThreshold, categories };
}

// One formatter each (the 2026-10 quality pass: copies had drifted —
// "44k" on Usage, "44.3k" in a session; "MB" with no GB tier in the viewer).

export function fmtTokens(n: number): string {
  if (n >= 1e9) return `${(n / 1e9).toFixed(2)}B`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(1)}M`;
  if (n >= 1e3) return `${(n / 1e3).toFixed(1)}k`;
  return String(n);
}

export function fmtBytes(n: number): string {
  if (n >= 1 << 30) return `${(n / (1 << 30)).toFixed(1)} GB`;
  if (n >= 1 << 20) return `${(n / (1 << 20)).toFixed(1)} MB`;
  if (n >= 1 << 10) return `${(n / (1 << 10)).toFixed(1)} KB`;
  return `${n} B`;
}

/** How long from `startIso` to `endIso` (or now, on the node's clock). */
export function fmtElapsed(startIso: string | null, endIso: string | null = null): string {
  if (!startIso) return "";
  const a = Date.parse(startIso);
  const b = endIso ? Date.parse(endIso) : serverNow() * 1000;
  if (!Number.isFinite(a) || !Number.isFinite(b)) return "";
  const s = Math.max(0, Math.round((b - a) / 1000));
  return s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
}

// ---------------------------------------------------------------------------
// Render modes

/** chat, console (the TUI's look), source (raw), or replies: only your
 *  messages and the agent's replies (PROPOSALS-2026-12-F §F2). */
export type RenderMode = "chat" | "console" | "source" | "replies";

const RENDER_MODE_KEY = "aspen.session.renderMode";

export function loadRenderMode(): RenderMode {
  try {
    const v = localStorage.getItem(RENDER_MODE_KEY);
    if (v === "console" || v === "source" || v === "chat" || v === "replies") return v;
  } catch {
    /* private mode */
  }
  return "chat";
}

export function storeRenderMode(mode: RenderMode): void {
  try {
    localStorage.setItem(RENDER_MODE_KEY, mode);
  } catch {
    /* private mode */
  }
}

// ---------------------------------------------------------------------------
// Status-event notes (raw `status` frames) + tool-use names

/**
 * A transient status-line note from a raw `status` WS frame:
 * compacting / api_retry — null when the frame carries neither.
 */
export function statusNoteOf(raw: unknown): string | null {
  const r = asRecord(raw);
  if (!r) return null;
  if (r["status"] === "compacting" || r["subtype"] === "compacting") {
    return "compacting context…";
  }
  if (r["subtype"] === "api_retry" || r["status"] === "api_retry") {
    const attempt = num(r["attempt"]) ?? num(r["retry"]) ?? num(r["retry_count"]);
    const max =
      num(r["max_attempts"]) ?? num(r["maxAttempts"]) ?? num(r["max_retries"]);
    if (attempt !== null && max !== null) return `API retry ${attempt}/${max}…`;
    if (attempt !== null) return `API retry ${attempt}…`;
    return "API retry…";
  }
  return null;
}

/** A skill, command, or plugin came or went while the agent ran. */
export function commandsChanged(raw: unknown): boolean {
  return asRecord(raw)?.["subtype"] === "commands_changed";
}

/** Permission-mode echo in a `status` frame (§7.1), when present. */
export function statusModeOf(raw: unknown): string | null {
  const r = asRecord(raw);
  if (!r) return null;
  const m = r["permissionMode"] ?? r["permission_mode"] ?? r["mode"];
  return typeof m === "string" && m ? m : null;
}

/** Best-effort tool name from a tool_use event (top-level or raw envelope). */
export function toolUseNameOf(ev: {
  tool_name?: string;
  name?: string;
  raw?: unknown;
}): string | null {
  if (typeof ev.tool_name === "string" && ev.tool_name) return ev.tool_name;
  if (typeof ev.name === "string" && ev.name) return ev.name;
  const r = asRecord(ev.raw);
  if (r) {
    const n = r["name"] ?? r["tool_name"];
    if (typeof n === "string" && n) return n;
    const msg = asRecord(r["message"]);
    const content = msg?.["content"] ?? r["content"];
    if (Array.isArray(content)) {
      for (const block of content) {
        const b = asRecord(block);
        if (b && b["type"] === "tool_use" && typeof b["name"] === "string" && b["name"]) {
          return b["name"];
        }
      }
    }
  }
  return null;
}

// ---------------------------------------------------------------------------
// Message times

const SHOW_TIMES_KEY = "aspen.session.showTimes";

/** Whether each message shows when it was written (the ⋯ menu's *times*). */
export function loadShowTimes(): boolean {
  try {
    return localStorage.getItem(SHOW_TIMES_KEY) === "1";
  } catch {
    return false;
  }
}

export function storeShowTimes(on: boolean): void {
  try {
    localStorage.setItem(SHOW_TIMES_KEY, on ? "1" : "0");
  } catch {
    /* private mode */
  }
}

/** A message's time, as short as it can be and still say which day:
 *  "21:04" today, "Sat 21:04" this week, "22 Nov 21:04" before. */
export function fmtMessageTime(ms: number, now = Date.now()): string {
  const d = new Date(ms);
  const hm = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const today = new Date(now);
  if (d.toDateString() === today.toDateString()) return hm;
  if (now - ms < 6 * 86400_000 && ms <= now) return `${d.toLocaleDateString([], { weekday: "short" })} ${hm}`;
  return `${d.toLocaleDateString([], { day: "numeric", month: "short" })} ${hm}`;
}

/** The same, in two parts for the time gutter: the day when it is not
 *  today (else null), and the clock time. */
export function fmtMessageParts(ms: number, now = Date.now()): { day: string | null; hm: string } {
  const d = new Date(ms);
  const hm = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const today = new Date(now);
  if (d.toDateString() === today.toDateString()) return { day: null, hm };
  if (now - ms < 6 * 86400_000 && ms <= now) return { day: d.toLocaleDateString([], { weekday: "short" }), hm };
  return { day: d.toLocaleDateString([], { day: "numeric", month: "short" }), hm };
}

/** The full stamp for a tooltip: local date and time, and UTC. */
export function fmtMessageStamp(ms: number): string {
  const d = new Date(ms);
  const utc = d.toISOString().slice(0, 16).replace("T", " ");
  return `${d.toLocaleString([], { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit", second: "2-digit" })} (${utc} UTC)`;
}

/** How long ago, coarse: "40s", "12m", "2h 14m", "1d 3h". */
export function fmtAgo(ms: number, now = Date.now()): string {
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h}h ${m % 60}m`;
  return `${Math.floor(h / 24)}d ${h % 24}h`;
}

/** The meter's 100% for a fleet summary: where the agent compacts when
 *  the node knows it, else the model's window, else a guess (a session
 *  past 200k tokens is on a 1M-context model). */
export function meterMax(s: { context_tokens: number | null; context_window: number | null; compact_window?: number | null }): {
  max: number;
  compacts: boolean;
} {
  if (s.compact_window) return { max: s.compact_window, compacts: true };
  return { max: s.context_window ?? ((s.context_tokens ?? 0) > 200000 ? 1000000 : 200000), compacts: false };
}
