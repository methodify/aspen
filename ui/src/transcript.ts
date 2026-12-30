// Pure transcript model + the three-layer streaming merge from
// docs/reference/CLAUDE_RUNTIME_REFERENCE.md §5.2 (snapshot-reconciling
// merge; tail-only merge keyed by upstream message id; chronology with tool
// cards) and §5.3–5.4 (turn end, interrupts).
//
// No React, no I/O — every function takes a TranscriptState and returns a
// new one, so this module is unit-testable in isolation.

import type { DecisionOption, HistoryImage, HistoryItem, PromptKind, ToolKind } from "./api";
import { transcriptKey } from "./profiles";
import type {
  SessionEvent,
  AssistantMessageEvent,
  TextDeltaEvent,
  ToolUseEvent,
  ToolResultEvent,
  UserReplayEvent,
  UserSentEvent,
  PermissionAskedEvent,
  PermissionSettledEvent,
  TurnEndedEvent,
  RawEvent,
} from "./events";

export const BUS_HEADER = "[aspen bus]";
/** Closes a bus segment (delivery.rs BUS_END). */
export const BUS_END = "[aspen bus end]";

/** A user line the harness merged from several writes — the operator's
 *  text and bus messages, in write order — split back into segments: a
 *  bus segment runs from its header line to `[aspen bus end]` (older ones
 *  to the end of the text); the rest is the operator's. */
export function splitSegments(text: string): { bus: boolean; text: string }[] {
  const out: { bus: boolean; text: string }[] = [];
  let cur: string[] = [];
  let inBus = false;
  const flush = (bus: boolean) => {
    const t = cur.join("\n").trim();
    if (t) out.push({ bus, text: t });
    cur = [];
  };
  for (const line of text.split("\n")) {
    if (!inBus && line.trimStart().startsWith(BUS_HEADER)) {
      flush(false);
      inBus = true;
      cur.push(line);
    } else if (inBus && line.trim() === BUS_END) {
      cur.push(line);
      flush(true);
      inBus = false;
    } else {
      cur.push(line);
    }
  }
  flush(inBus);
  return out;
}

/** The id of each segment of a line, as the node gives them: your first
 *  words stand for the line and keep its uuid (and its images); a line
 *  that's all from the bus has its first message for that. */
export function segmentIds(segs: { bus: boolean }[], uuid: string): string[] {
  const main = Math.max(0, segs.findIndex((s) => !s.bus));
  return segs.map((_, i) => (i === main ? uuid : `${uuid}#${i}`));
}

/** Claude's own reply to a turn that a missing sign-in stopped: "Not logged
 *  in · Please run /login". */
export const saysSignIn = (text: string): boolean => /^[^\n]{1,200}·\s*Please run \/login\.?$/.test(text.trim());

const INTERRUPT_MARKER = "[Request interrupted";

// ---------------------------------------------------------------------------
// Items

/** The longest thinking that shows as a progress note. */
const NOTE_MAX = 400;

/** Thinking that reads as a progress note, trimmed: a runtime writes most
 *  of what it saves as thinking as a sentence or two for the reader. Null
 *  when there is none, or when it is longer and stays collapsed. */
export function thinkingNote(thinking: string): string | null {
  const t = thinking.trim();
  return t && t.length <= NOTE_MAX ? t : null;
}

export interface AssistantBubbleItem {
  kind: "assistant";
  id: number;
  text: string;
  /** Thinking text (from text_delta with thinking=true, or the saved
   *  message). Short, it shows as a progress note (`thinkingNote`). */
  thinking: string;
  /** Upstream message id, once a snapshot has identified this bubble. */
  messageId: string | null;
  /** True while this is the streaming tail bubble. */
  open: boolean;
  /** The transcript line's uuid when rehydrated — a search hit's target. */
  uuid?: string | null;
  /** The model that produced it, when the transcript says. */
  model?: string | null;
  /** When it was written (epoch ms): the transcript's timestamp, or when
   *  this console saw it begin. */
  at?: number | null;
  /** The folder the message was written in, from the transcript. After a
   *  repo move it is the old repo, and relative paths resolve there. */
  cwd?: string | null;
}

export interface UserBubbleItem {
  kind: "user";
  id: number;
  text: string;
  uuid: string | null;
  /** Client-side key for optimistic sends, resolved by the POST response. */
  localKey: string | null;
  /** Awaiting the replay ack. */
  pending: boolean;
  failed: boolean;
  /** Pasted images, in marker order. */
  images?: HistoryImage[];
  /** From the node's input record (PROPOSALS-2026-09-H.md §4): the
   *  harness consumed this mid-turn without writing a transcript line
   *  ("mid-turn"), or still holds it ("queued"). */
  via?: string | null;
  /** The node could not reach the session's node and queued this on the
   *  bus: it delivers when the link returns (not a failure). */
  busQueued?: boolean;
  /** When it was sent (epoch ms). */
  at?: number | null;
}

/** A harness task notification (`<task-notification>…`): a background
 *  task, subagent or workflow reporting back. Rendered collapsed
 *  (PROPOSALS-B §12) — the full text can run to many screens. */
export interface TaskNoticeItem {
  kind: "notice";
  id: number;
  text: string;
  taskId: string | null;
  status: string | null;
  summary: string | null;
  /** When it arrived (epoch ms). */
  at?: number | null;
}

/** A bus injection observed on the wire (user-role frame with the envelope header). */
export interface BusBubbleItem {
  kind: "bus";
  id: number;
  /** First line is the `[aspen bus] from …` envelope header. */
  text: string;
}

export interface ToolCardItem {
  kind: "tool";
  id: number;
  toolUseId: string;
  name: string;
  input: unknown;
  result: string | null;
  isError: boolean;
  /** Result attached, or the turn ended (a card may not stay "running" after the turn). */
  done: boolean;
  /** Wall-clock ms when the call was seen live; null for rehydrated history. */
  startedAt: number | null;
}

export interface PermissionCardItem {
  kind: "permission";
  id: number;
  requestId: string;
  toolName: string;
  input: unknown;
  suggestions: unknown;
  settled: boolean;
  /** "allowed" | "denied" | "settled" (source unknown). */
  outcome: string | null;
  promptKind?: PromptKind;
  toolKind?: ToolKind;
  /** The harness's own answers; the card offers these when present. */
  decisions?: DecisionOption[];
}

export interface TurnEndItem {
  kind: "turn_end";
  id: number;
  subtype: string;
  /** Session-cumulative cost as reported by the runtime. */
  costUsd: number | null;
  durationMs: number | null;
}

/** The harness compacted its context here (PROPOSALS-2026-10-Q.md Q-1). */
export interface CompactionItem {
  kind: "compaction";
  id: number;
  uuid: string | null;
  timestamp: string | null;
  trigger: string | null;
  preTokens: number | null;
  postTokens: number | null;
  summary: string | null;
}

export type TranscriptItem =
  | CompactionItem
  | AssistantBubbleItem
  | UserBubbleItem
  | BusBubbleItem
  | TaskNoticeItem
  | ToolCardItem
  | PermissionCardItem
  | TurnEndItem;

export interface TranscriptState {
  items: TranscriptItem[];
  nextId: number;
  /** Item id of the single open streaming bubble, or null. */
  openBubbleId: number | null;
  /** History before the first item that is not loaded: the cursor for
   *  the page before (`api.transcriptPage`), absent when it all is. */
  earlier?: string | null;
}

export function emptyTranscript(): TranscriptState {
  return { items: [], nextId: 1, openBubbleId: null };
}

/**
 * Seed a transcript from GET /api/agents/{name}/transcript (rehydrated
 * history from disk). Everything is finalized: assistant bubbles are closed,
 * tool chips carry no input/result (the on-disk rehydration is name+id only),
 * bus-flagged user items render as bus bubbles. Live WS events append after.
 */
/** Prompts still open on the node, for a page that connected after they
 *  were raised (mid-turn open): appended as unsettled permission cards,
 *  skipping any the transcript already holds. */
export function addOpenPrompts(
  state: TranscriptState,
  prompts: { request_id: string; tool_name: string; input: unknown; suggestions: unknown; prompt_kind?: PromptKind; tool_kind?: ToolKind; decisions?: DecisionOption[] }[],
): TranscriptState {
  const have = new Set(
    state.items.filter((it): it is PermissionCardItem => it.kind === "permission").map((it) => it.requestId),
  );
  const fresh = prompts.filter((p) => !have.has(p.request_id));
  if (fresh.length === 0) return state;
  let nextId = state.nextId;
  const items: TranscriptItem[] = [...state.items];
  for (const p of fresh) {
    items.push({
      kind: "permission",
      id: nextId++,
      requestId: p.request_id,
      toolName: p.tool_name,
      input: p.input,
      suggestions: p.suggestions,
      settled: false,
      outcome: null,
      promptKind: p.prompt_kind,
      toolKind: p.tool_kind,
      decisions: p.decisions,
    });
  }
  return { ...state, items, nextId };
}

/** Every tool card marked done — for a page that learns the turn is over
 *  (or was never running) after seeding history that ended mid-call. */
export function settleTools(state: TranscriptState): TranscriptState {
  if (!state.items.some((it) => it.kind === "tool" && !it.done)) return state;
  return {
    ...state,
    items: state.items.map((it) => (it.kind === "tool" && !it.done ? { ...it, done: true } : it)),
  };
}

export const TASK_NOTICE_MARKER = "<task-notification>";

function tagOf(text: string, tag: string): string | null {
  const m = text.match(new RegExp(`<${tag}>([\\s\\S]*?)</${tag}>`));
  return m ? m[1].trim() : null;
}

export function isTaskNotice(text: string): boolean {
  return text.trimStart().startsWith(TASK_NOTICE_MARKER);
}

export function taskNoticeItem(id: number, text: string, at: number | null = Date.now()): TaskNoticeItem {
  return {
    kind: "notice",
    id,
    text,
    taskId: tagOf(text, "task-id"),
    status: tagOf(text, "status"),
    summary: tagOf(text, "summary"),
    at,
  };
}

/** A transcript line's timestamp as epoch ms, or null. */
function atOf(ts: unknown): number | null {
  if (typeof ts !== "string") return null;
  const t = Date.parse(ts);
  return Number.isFinite(t) ? t : null;
}

export function seedFromHistory(history: HistoryItem[]): TranscriptState {
  if (!Array.isArray(history)) throw new Error("the history the node sent is not a list of items");
  const items: TranscriptItem[] = [];
  let nextId = 1;
  for (const [hi, h] of history.entries()) {
    const lastHistory = hi === history.length - 1;
    const text = typeof h.text === "string" ? h.text : "";
    if (h.role === "compaction") {
      items.push({
        kind: "compaction",
        id: nextId++,
        uuid: typeof h.uuid === "string" ? h.uuid : null,
        timestamp: typeof h.timestamp === "string" ? h.timestamp : null,
        trigger: typeof h.trigger === "string" ? h.trigger : null,
        preTokens: typeof h.pre_tokens === "number" ? h.pre_tokens : null,
        postTokens: typeof h.post_tokens === "number" ? h.post_tokens : null,
        summary: typeof h.summary === "string" ? h.summary : null,
      });
      continue;
    }
    if (h.role === "user") {
      const segs = h.bus === true && !text.includes(BUS_END) ? [{ bus: true, text }] : splitSegments(text);
      const ids = segmentIds(segs, typeof h.uuid === "string" ? h.uuid : "");
      for (const [si, seg] of segs.entries()) {
        if (seg.bus) {
          items.push({ kind: "bus", id: nextId++, text: seg.text });
        } else if (isTaskNotice(seg.text)) {
          items.push(taskNoticeItem(nextId++, seg.text, atOf(h.timestamp)));
        } else if (!seg.text.startsWith(INTERRUPT_MARKER)) {
          items.push({
            kind: "user",
            id: nextId++,
            text: seg.text,
            uuid: typeof h.uuid === "string" ? ids[si]! : null,
            localKey: null,
            pending: false,
            failed: false,
            images: ids[si] === (h.uuid ?? "") && h.images && h.images.length ? h.images : undefined,
            via: typeof h.via === "string" ? h.via : null,
            at: atOf(h.timestamp),
          });
        }
      }
    } else {
      const thinking = typeof h.thinking === "string" ? h.thinking : "";
      if (text || thinking) {
        items.push({
          kind: "assistant",
          id: nextId++,
          text,
          thinking,
          messageId: null,
          open: false,
          uuid: typeof h.uuid === "string" ? h.uuid : null,
          model: typeof h.model === "string" ? h.model : null,
          at: atOf(h.timestamp),
          cwd: typeof h.cwd === "string" ? h.cwd : null,
        });
      }
      for (const t of h.tools ?? []) {
        items.push({
          kind: "tool",
          id: nextId++,
          toolUseId: typeof t.id === "string" ? t.id : "",
          name: typeof t.name === "string" ? t.name : "tool",
          input: t.input === undefined ? null : t.input,
          result: typeof t.result === "string" ? t.result : null,
          isError: t.is_error === true,
          // A call with no result on the last line may still be running
          // (the page opened mid-turn); the page settles it if the agent
          // turns out to be idle.
          done: !(lastHistory && typeof t.result !== "string"),
          startedAt: null,
        });
      }
    }
  }
  return { items, nextId, openBubbleId: null };
}

// ---------------------------------------------------------------------------
// Small helpers

function asRecord(v: unknown): Record<string, unknown> | null {
  return v !== null && typeof v === "object" && !Array.isArray(v)
    ? (v as Record<string, unknown>)
    : null;
}

/**
 * §5.2 snapshot-reconciling rules:
 *  - incoming contains current → replace (fuller snapshot)
 *  - current ends with incoming → drop (duplicate re-emission)
 *  - else → append with a paragraph break
 */
export function reconcileSnapshot(current: string, incoming: string): string {
  if (!incoming) return current;
  if (!current) return incoming;
  if (incoming.includes(current)) return incoming;
  if (current.endsWith(incoming)) return current;
  return current + "\n\n" + incoming;
}

function indexOfItem(items: TranscriptItem[], id: number | null): number {
  if (id === null) return -1;
  return items.findIndex((it) => it.id === id);
}

/** Anything appended after the open bubble buries it — chronology is sacred. */
function isBuriedAt(items: TranscriptItem[], idx: number): boolean {
  return idx >= 0 && idx < items.length - 1;
}

function closeBubbleAt(items: TranscriptItem[], idx: number): TranscriptItem[] {
  if (idx < 0) return items;
  const it = items[idx];
  if (it.kind !== "assistant" || !it.open) return items;
  const next = items.slice();
  next[idx] = { ...it, open: false };
  return next;
}

// Text extraction from raw runtime envelopes -------------------------------

function contentOf(raw: unknown): unknown {
  const r = asRecord(raw);
  if (!r) return null;
  const msg = asRecord(r["message"]);
  if (msg && "content" in msg) return msg["content"];
  if ("content" in r) return r["content"];
  return null;
}

/** Join the text blocks of an envelope's content (skips thinking/tool blocks). */
function extractText(raw: unknown): string {
  const content = contentOf(raw);
  if (typeof content === "string") return content;
  if (Array.isArray(content)) {
    const parts: string[] = [];
    for (const block of content) {
      const b = asRecord(block);
      if (b && b["type"] === "text" && typeof b["text"] === "string") {
        parts.push(b["text"]);
      }
    }
    return parts.join("\n\n");
  }
  return "";
}

function extractToolUse(ev: ToolUseEvent): { id: string; name: string; input: unknown } {
  const candidates: unknown[] = [];
  const content = contentOf(ev.raw);
  if (Array.isArray(content)) {
    for (const block of content) {
      const b = asRecord(block);
      if (b && b["type"] === "tool_use") candidates.push(b);
    }
  }
  candidates.push(ev.raw, ev);
  for (const c of candidates) {
    const r = asRecord(c);
    if (!r) continue;
    const name = r["name"] ?? r["tool_name"];
    if (typeof name !== "string" || !name) continue;
    const id = r["id"] ?? r["tool_use_id"];
    return {
      id: typeof id === "string" ? id : "",
      name,
      input: r["input"] ?? null,
    };
  }
  return { id: typeof ev.tool_use_id === "string" ? ev.tool_use_id : "", name: "tool", input: ev.input ?? null };
}

function renderResultContent(content: unknown): string {
  if (content === null || content === undefined) return "";
  if (typeof content === "string") return content;
  if (Array.isArray(content)) {
    return content
      .map((block) => {
        const b = asRecord(block);
        if (b && b["type"] === "text" && typeof b["text"] === "string") return b["text"];
        return JSON.stringify(block, null, 2);
      })
      .join("\n");
  }
  return JSON.stringify(content, null, 2);
}

function extractToolResult(ev: ToolResultEvent): {
  toolUseId: string;
  text: string;
  isError: boolean;
} {
  const candidates: unknown[] = [];
  const content = contentOf(ev.raw);
  if (Array.isArray(content)) {
    for (const block of content) {
      const b = asRecord(block);
      if (b && b["type"] === "tool_result") candidates.push(b);
    }
  }
  candidates.push(ev.raw, ev);
  for (const c of candidates) {
    const r = asRecord(c);
    if (!r) continue;
    const id = r["tool_use_id"];
    if (typeof id !== "string" || !id) continue;
    return {
      toolUseId: id,
      text: renderResultContent(r["content"]),
      isError: r["is_error"] === true,
    };
  }
  return {
    toolUseId: "",
    text: renderResultContent(ev.content ?? ev.raw),
    isError: ev.is_error === true,
  };
}

/** One-line summary of a tool call's most interesting input, for compact cards. */
export function toolSummary(input: unknown): string {
  const KEYS = [
    "file_path",
    "path",
    "command",
    "pattern",
    "query",
    "url",
    "host",
    "description",
    "prompt",
    // agy names its inputs in PascalCase and adds its own one-line summary.
    "commandline",
    "absolutepath",
    "targetfile",
    "toolsummary",
  ];
  const r = asRecord(input);
  if (r) {
    const lower: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(r)) lower[k.toLowerCase()] ??= v;
    for (const k of KEYS) {
      const v = r[k] ?? lower[k];
      if (typeof v === "string" && v.trim()) {
        const line = v.trim().split("\n")[0]!;
        return line.length > 80 ? line.slice(0, 77) + "…" : line;
      }
    }
  }
  return "";
}

// ---------------------------------------------------------------------------
// Local (optimistic) operations

export function addLocalUserMessage(
  state: TranscriptState,
  text: string,
  localKey: string,
  images?: HistoryImage[],
): TranscriptState {
  const item: UserBubbleItem = {
    kind: "user",
    id: state.nextId,
    text,
    uuid: null,
    localKey,
    pending: true,
    failed: false,
    images: images && images.length ? images : undefined,
    at: Date.now(),
  };
  return { ...state, items: [...state.items, item], nextId: state.nextId + 1 };
}

export function markLocalUserMessage(
  state: TranscriptState,
  localKey: string,
  patch: { uuid?: string; failed?: boolean; busQueued?: boolean },
): TranscriptState {
  const idx = state.items.findIndex((it) => it.kind === "user" && it.localKey === localKey);
  if (idx < 0) return state;
  const items = state.items.slice();
  const bubble = items[idx] as UserBubbleItem;
  items[idx] = {
    ...bubble,
    uuid: patch.uuid ?? bubble.uuid,
    failed: patch.failed ?? bubble.failed,
    busQueued: patch.busQueued ?? bubble.busQueued,
    pending: patch.failed || patch.busQueued ? false : bubble.pending,
  };
  // The node's own word of it came first and didn't match by text (it
  // rewrites attachments' markers): this bubble is the one to keep.
  const twin = patch.uuid
    ? items.findIndex((it, i) => i !== idx && it.kind === "user" && it.localKey === null && it.uuid === patch.uuid)
    : -1;
  if (twin < 0) return { ...state, items };
  // It takes the other's place, after the notices written with it.
  items[twin] = { ...(items[idx] as UserBubbleItem), pending: false };
  return { ...state, items: items.filter((_, i) => i !== idx) };
}

// ---------------------------------------------------------------------------
// The reducer

export function applyEvent(state: TranscriptState, ev: SessionEvent): TranscriptState {
  switch (ev.kind) {
    case "text_delta":
      return applyDelta(state, ev);
    case "assistant_message":
      return applyAssistantMessage(state, ev);
    case "tool_use":
      return applyToolUse(state, ev);
    case "tool_result":
      return applyToolResult(state, ev);
    case "permission_asked":
      return applyPermissionAsked(state, ev);
    case "permission_settled":
      return applyPermissionSettled(state, ev);
    case "turn_ended":
      return applyTurnEnded(state, ev);
    case "user_sent":
      return applyUserSent(state, ev);
    case "user_replay":
      return applyUserReplay(state, ev);
    case "raw":
      return applyRaw(state, ev);
    default:
      // runtime_init / status / stderr / exited are handled at the page level.
      return state;
  }
}

/**
 * Ensure the open streaming bubble is at the tail; if it is buried (tool
 * cards or other items after it), finalize it and open a fresh bubble after
 * them. Returns the state plus the tail bubble's index.
 */
function withOpenTailBubble(state: TranscriptState): {
  state: TranscriptState;
  index: number;
} {
  const idx = indexOfItem(state.items, state.openBubbleId);
  if (idx >= 0 && !isBuriedAt(state.items, idx)) {
    return { state, index: idx };
  }
  let items = closeBubbleAt(state.items, idx);
  const bubble: AssistantBubbleItem = {
    kind: "assistant",
    id: state.nextId,
    text: "",
    thinking: "",
    messageId: null,
    open: true,
    at: Date.now(),
  };
  items = [...items, bubble];
  return {
    state: { items, nextId: state.nextId + 1, openBubbleId: bubble.id },
    index: items.length - 1,
  };
}

function applyDelta(state: TranscriptState, ev: TextDeltaEvent): TranscriptState {
  if (typeof ev.text !== "string" || ev.text === "") return state;
  const { state: s, index } = withOpenTailBubble(state);
  const items = s.items.slice();
  const bubble = items[index] as AssistantBubbleItem;
  items[index] = ev.thinking
    ? { ...bubble, thinking: bubble.thinking + ev.text }
    : { ...bubble, text: bubble.text + ev.text };
  return { ...s, items };
}

function applyAssistantMessage(
  state: TranscriptState,
  ev: AssistantMessageEvent,
): TranscriptState {
  const text = extractText(ev.raw);
  const mid = typeof ev.message_id === "string" ? ev.message_id : "";

  // 1. A bubble already keyed to this upstream message id (open or buried):
  //    this is a re-emission of a message we have — reconcile in place.
  if (mid) {
    const idIdx = state.items.findIndex(
      (it) => it.kind === "assistant" && it.messageId === mid,
    );
    if (idIdx >= 0) {
      const items = state.items.slice();
      const bubble = items[idIdx] as AssistantBubbleItem;
      items[idIdx] = { ...bubble, text: reconcileSnapshot(bubble.text, text) };
      return { ...state, items };
    }
  }

  // A snapshot with no text (e.g. a tools-only message) creates nothing.
  if (!text) return state;

  const openIdx = indexOfItem(state.items, state.openBubbleId);

  // 2. Open bubble at the tail: reconcile the snapshot into it and adopt the id.
  if (openIdx >= 0 && !isBuriedAt(state.items, openIdx)) {
    const items = state.items.slice();
    const bubble = items[openIdx] as AssistantBubbleItem;
    items[openIdx] = {
      ...bubble,
      text: reconcileSnapshot(bubble.text, text),
      messageId: mid || bubble.messageId,
    };
    return { ...state, items };
  }

  // 3. Buried open bubble + a NEW message id (or none at all): a new phase of
  //    the turn — finalize the buried bubble and open a new one after the tools.
  const items = closeBubbleAt(state.items, openIdx);
  const bubble: AssistantBubbleItem = {
    kind: "assistant",
    id: state.nextId,
    text,
    thinking: "",
    messageId: mid || null,
    open: true,
    at: Date.now(),
  };
  return {
    items: [...items, bubble],
    nextId: state.nextId + 1,
    openBubbleId: bubble.id,
  };
}

function applyToolUse(state: TranscriptState, ev: ToolUseEvent): TranscriptState {
  // A subagent's call (marked with its parent Agent call): the activity
  // panel and the status line's "N agents" cover it; the transcript is
  // the session's own conversation.
  if (ev.parent_tool_use_id) return state;
  const t = extractToolUse(ev);
  const item: ToolCardItem = {
    kind: "tool",
    id: state.nextId,
    toolUseId: t.id,
    name: t.name,
    input: t.input,
    result: null,
    isError: false,
    done: false,
    startedAt: Date.now(),
  };
  return { ...state, items: [...state.items, item], nextId: state.nextId + 1 };
}

function applyToolResult(state: TranscriptState, ev: ToolResultEvent): TranscriptState {
  const r = extractToolResult(ev);
  let idx = -1;
  for (let i = state.items.length - 1; i >= 0; i--) {
    const it = state.items[i]!;
    if (it.kind !== "tool") continue;
    if (r.toolUseId ? it.toolUseId === r.toolUseId : !it.done) {
      idx = i;
      break;
    }
  }
  if (idx < 0) return state;
  const items = state.items.slice();
  const card = items[idx] as ToolCardItem;
  items[idx] = { ...card, result: r.text, isError: r.isError, done: true };
  return { ...state, items };
}

function applyPermissionAsked(
  state: TranscriptState,
  ev: PermissionAskedEvent,
): TranscriptState {
  if (
    state.items.some((it) => it.kind === "permission" && it.requestId === ev.request_id)
  ) {
    return state;
  }
  const item: PermissionCardItem = {
    kind: "permission",
    id: state.nextId,
    requestId: ev.request_id,
    toolName: ev.tool_name,
    input: ev.input ?? null,
    suggestions: ev.suggestions ?? null,
    settled: false,
    outcome: null,
    promptKind: ev.prompt_kind,
    toolKind: ev.tool_kind,
    decisions: ev.decisions,
  };
  return { ...state, items: [...state.items, item], nextId: state.nextId + 1 };
}

function applyPermissionSettled(
  state: TranscriptState,
  ev: PermissionSettledEvent,
): TranscriptState {
  const idx = state.items.findIndex(
    (it) => it.kind === "permission" && it.requestId === ev.request_id,
  );
  if (idx < 0) return state;
  const card = state.items[idx] as PermissionCardItem;
  if (card.settled) return state;
  // The node says `allowed`; this page's own optimistic settle says
  // `allow`/`behavior`. Reading only the latter showed every settle from
  // the wire as a bare "settled" (the 2026-10 quality pass).
  const allow = ev.allowed ?? ev.allow;
  let outcome = "settled";
  if (allow === true || ev.behavior === "allow") outcome = "allowed";
  else if (allow === false || ev.behavior === "deny") outcome = "denied";
  if (ev.by_policy && outcome !== "settled") outcome += " by policy";
  const items = state.items.slice();
  items[idx] = { ...card, settled: true, outcome };
  return { ...state, items };
}

function applyTurnEnded(state: TranscriptState, ev: TurnEndedEvent): TranscriptState {
  // §5.3: finalize the open bubble and settle any tool card still "running".
  let items: TranscriptItem[] = state.items.map((it) => {
    if (it.kind === "assistant" && it.open) return { ...it, open: false };
    if (it.kind === "tool" && !it.done) return { ...it, done: true };
    return it;
  });
  const marker: TurnEndItem = {
    kind: "turn_end",
    id: state.nextId,
    subtype: typeof ev.subtype === "string" ? ev.subtype : "success",
    costUsd: typeof ev.total_cost_usd === "number" ? ev.total_cost_usd : null,
    durationMs: typeof ev.duration_ms === "number" ? ev.duration_ms : null,
  };
  items = [...items, marker];
  return { items, nextId: state.nextId + 1, openBubbleId: null };
}

/** `before`: the bubble of the words it was written in front of. */
function pushBusBubble(state: TranscriptState, text: string, before = -1): TranscriptState {
  // Dedupe: the same injection may surface via both `raw` and `user_replay`.
  if (state.items.some((it) => it.kind === "bus" && it.text === text)) return state;
  const item: BusBubbleItem = { kind: "bus", id: state.nextId, text };
  const items = state.items.slice();
  items.splice(before < 0 ? items.length : before, 0, item);
  return { ...state, items, nextId: state.nextId + 1 };
}

/** A message the node wrote. One this console sent is here already: known by
 *  its uuid, or, when this comes before the POST's answer, by its text. */
function applyUserSent(state: TranscriptState, ev: UserSentEvent): TranscriptState {
  const uuid = typeof ev.uuid === "string" ? ev.uuid : "";
  const text = typeof ev.text === "string" ? ev.text : "";
  if (!uuid || !text) return state;
  let st = state;
  const segs = splitSegments(text);
  const ids = segmentIds(segs, uuid);
  const own = (id: string, words: string): number => {
    const known = st.items.findIndex((it) => it.kind === "user" && it.uuid === id);
    return known >= 0 ? known : st.items.findIndex((it) => it.kind === "user" && it.localKey !== null && it.uuid === null && !it.failed && it.text === words);
  };
  for (const [si, seg] of segs.entries()) {
    if (seg.bus) {
      const next = segs.findIndex((x, i) => i > si && !x.bus);
      st = pushBusBubble(st, seg.text, next < 0 ? -1 : own(ids[next]!, segs[next]!.text));
      continue;
    }
    if (!seg.text || isTaskNotice(seg.text)) continue;
    const id = ids[si]!;
    const at = own(id, seg.text);
    if (at >= 0) {
      const items = st.items.slice();
      const bubble = items[at] as UserBubbleItem;
      items[at] = { ...bubble, uuid: id, pending: bubble.pending && ev.taken !== true };
      st = { ...st, items };
      continue;
    }
    const item: UserBubbleItem = { kind: "user", id: st.nextId, text: seg.text, uuid: id, localKey: null, pending: false, failed: false, at: Date.now() };
    st = { ...st, items: [...st.items, item], nextId: st.nextId + 1 };
  }
  return st;
}

function applyUserReplay(state: TranscriptState, ev: UserReplayEvent): TranscriptState {
  const uuid =
    typeof ev.uuid === "string" && ev.uuid
      ? ev.uuid
      : (() => {
          const r = asRecord(ev.raw);
          const u = r?.["uuid"];
          return typeof u === "string" ? u : "";
        })();
  const text = typeof ev.text === "string" && ev.text ? ev.text : extractText(ev.raw);

  // 1. Replay ack for one of our own sends, matched by uuid.
  if (uuid) {
    const idx = state.items.findIndex(
      (it) => it.kind === "user" && it.uuid === uuid && it.pending,
    );
    if (idx >= 0) {
      const items = state.items.slice();
      const bubble = items[idx] as UserBubbleItem;
      items[idx] = { ...bubble, pending: false };
      return { ...state, items };
    }
  }

  // 2. The synthetic interrupt message — never render as something typed. §5.4
  if (text.startsWith(INTERRUPT_MARKER)) return state;

  // 3. Everything else, segment by segment: a merged line (the harness
  //    coalesced an operator write with bus messages) yields the
  //    operator's words and each message on its own. A bus segment is a
  //    bus bubble; a task notice a card; operator text matches a pending
  //    bubble by text (the ack racing the POST response), else — traffic
  //    from another console, or merged — shows as a user bubble.
  let st = state;
  const segs = splitSegments(text);
  const ids = segmentIds(segs, uuid);
  for (const [si, seg] of segs.entries()) {
    if (seg.bus) {
      st = pushBusBubble(st, seg.text);
      continue;
    }
    if (isTaskNotice(seg.text)) {
      if (!st.items.some((it) => it.kind === "notice" && it.text === seg.text)) {
        st = { ...st, items: [...st.items, taskNoticeItem(st.nextId, seg.text)], nextId: st.nextId + 1 };
      }
      continue;
    }
    if (!seg.text) continue;
    const pendIdx = st.items.findIndex((it) => it.kind === "user" && it.pending && it.text === seg.text);
    if (pendIdx >= 0) {
      const items = st.items.slice();
      const bubble = items[pendIdx] as UserBubbleItem;
      items[pendIdx] = { ...bubble, pending: false, uuid: uuid || bubble.uuid };
      st = { ...st, items };
      continue;
    }
    const segUuid = uuid ? ids[si]! : null;
    if (st.items.some((it) => it.kind === "user" && ((segUuid && it.uuid === segUuid) || it.text === seg.text))) continue;
    st = {
      ...st,
      items: [...st.items, { kind: "user", id: st.nextId, text: seg.text, uuid: segUuid, localKey: null, pending: false, failed: false, at: Date.now() }],
      nextId: st.nextId + 1,
    };
  }
  return st;
}

function applyRaw(state: TranscriptState, ev: RawEvent): TranscriptState {
  const r = asRecord(ev.raw);
  if (!r || r["type"] !== "user") return state;
  const text = extractText(ev.raw);
  let st = state;
  for (const seg of splitSegments(text)) {
    if (seg.bus) st = pushBusBubble(st, seg.text);
    else if (isTaskNotice(seg.text) && !st.items.some((it) => it.kind === "notice" && it.text === seg.text)) {
      st = { ...st, items: [...st.items, taskNoticeItem(st.nextId, seg.text)], nextId: st.nextId + 1 };
    }
  }
  return st;
}


// ---------------------------------------------------------------------------
// Transcript cache: a session view keeps its state across mounts (zoom,
// navigation, a pane in two boards) and fetches only what happened after
// its last user line, instead of the whole history each time.

const CACHE_MAX = 24;
const cache = new Map<string, TranscriptState>();

// Keyed by profile as well as name (profiles.ts transcriptKey): two
// meshes' same-named sessions stay apart across a live switch.
export function cachedTranscript(name: string): TranscriptState | undefined {
  return cache.get(transcriptKey(name));
}

/** Drop every cached copy of a session's transcript — memory and disk —
 *  so the next load is a full fetch from the node (the ⋯ menu's
 *  *reload transcript*). */
export async function forgetTranscript(name: string): Promise<void> {
  cache.delete(transcriptKey(name));
  const db = await openDb();
  if (!db) return;
  await new Promise<void>((resolve) => {
    try {
      const tx = db.transaction(STORE, "readwrite");
      tx.objectStore(STORE).delete(transcriptKey(name));
      tx.oncomplete = () => resolve();
      tx.onerror = () => resolve();
      tx.onabort = () => resolve();
    } catch {
      resolve();
    }
  });
}

export function rememberTranscript(name: string, state: TranscriptState): void {
  const key = transcriptKey(name);
  cache.delete(key);
  cache.set(key, state);
  while (cache.size > CACHE_MAX) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) break;
    cache.delete(oldest);
  }
}

/** The uuid of the last user line in the state — the delta anchor. User
 *  lines are immutable once written; anything after one may still grow. */
export function transcriptHead(state: TranscriptState): string | null {
  for (let i = state.items.length - 1; i >= 0; i--) {
    const it = state.items[i]!;
    if (it.kind === "user" && it.uuid) return it.uuid;
  }
  return null;
}

/** Keep everything up to and including the anchor user line; replace what
 *  followed with the freshly fetched items. */
/** An item's transcript uuid, for the kinds that carry one. */
export function uuidOf(it: TranscriptItem): string | null {
  return "uuid" in it && typeof it.uuid === "string" ? it.uuid : null;
}

export function mergeAfter(state: TranscriptState, head: string, history: HistoryItem[]): TranscriptState {
  const idx = state.items.findIndex((it) => it.kind === "user" && it.uuid === head);
  if (idx < 0) return seedFromHistory(history);
  const kept = state.items.slice(0, idx + 1);
  const tail = state.items.slice(idx + 1);
  const fresh = seedFromHistory(history);
  let nextId = state.nextId;
  // An item already shown keeps its id (the same place after the head,
  // the same kind, the same uuid when both have one): views keyed by id —
  // an expanded tool card, an open bus row — stay as the operator left
  // them. Renumbering every merge closed them each time a stopped
  // agent's page reconnected (v0.51.2).
  const renumbered = fresh.items.map((it, i) => {
    const old = tail[i];
    const a = old ? uuidOf(old) : null;
    const b = uuidOf(it);
    const same = !!old && old.kind === it.kind && (!a || !b || a === b);
    return { ...it, id: same ? old.id : nextId++ };
  });
  return { items: [...kept, ...renumbered], nextId, openBubbleId: null, earlier: state.earlier ?? null };
}

/** Put an earlier page of history in front (load earlier history). The
 *  page's items take fresh ids after the current ones; order is by
 *  position, and ids already handed out (the open bubble) keep theirs. */
export function prependHistory(state: TranscriptState, history: HistoryItem[], earlier: string | null): TranscriptState {
  const fresh = seedFromHistory(history);
  let nextId = state.nextId;
  const renumbered = fresh.items.map((it) => ({ ...it, id: nextId++ }));
  return { ...state, items: [...renumbered, ...state.items], nextId, earlier };
}

// ---- persisted across page loads (IndexedDB: transcripts run to MBs, past
// localStorage's budget). The delta protocol makes a stale copy harmless:
// the anchor is re-checked on the node and everything refetches if gone.

const DB_NAME = "aspen";
const STORE = "transcripts";
/** The saved copy's format. 2: only a session's own view saves its copy
 *  (v0.62.1); earlier copies are not read. */
const PERSIST_VERSION = 2;
// No size cap: the browser's storage quota is the only real limit, and it
// reports itself as a failed write. On that, the copy is retried without
// image data (images refetch with the tail); if even that fails, the
// in-memory copy still serves the page.

function openDb(): Promise<IDBDatabase | null> {
  return new Promise((resolve) => {
    try {
      const req = indexedDB.open(DB_NAME, 1);
      req.onupgradeneeded = () => {
        if (!req.result.objectStoreNames.contains(STORE)) req.result.createObjectStore(STORE);
      };
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => resolve(null);
    } catch {
      resolve(null);
    }
  });
}

export async function loadPersistedTranscript(name: string): Promise<TranscriptState | undefined> {
  const db = await openDb();
  if (!db) return undefined;
  return new Promise((resolve) => {
    try {
      const tx = db.transaction(STORE, "readonly");
      const req = tx.objectStore(STORE).get(transcriptKey(name));
      req.onsuccess = () => {
        const v = req.result as { state?: TranscriptState; v?: number } | undefined;
        // An unstamped copy may hold a subagent's lines saved under the
        // parent's name (before v0.62.1): refetch instead.
        resolve(v?.v === PERSIST_VERSION && v.state && Array.isArray(v.state.items) ? v.state : undefined);
      };
      req.onerror = () => resolve(undefined);
    } catch {
      resolve(undefined);
    }
  });
}

let persistTimers = new Map<string, number>();
/** Persist (debounced) — called on unmount and at every turn end. */
export function persistTranscript(name: string, state: TranscriptState, now = false): void {
  const write = async () => {
    persistTimers.delete(name);
    const db = await openDb();
    if (!db) return;
    const put = (toSave: TranscriptState) =>
      new Promise<boolean>((resolve) => {
        try {
          const tx = db.transaction(STORE, "readwrite");
          const req = tx.objectStore(STORE).put({ state: toSave, savedAt: Date.now(), v: PERSIST_VERSION }, transcriptKey(name));
          req.onsuccess = () => resolve(true);
          req.onerror = () => resolve(false);
          tx.onabort = () => resolve(false);
        } catch {
          resolve(false);
        }
      });
    if (await put(state)) return;
    const stripped: TranscriptState = {
      ...state,
      items: state.items.map((it) =>
        it.kind === "user" && it.images
          ? { ...it, images: it.images.map((im) => ({ media_type: im.media_type, omitted_bytes: im.data?.length ?? im.omitted_bytes ?? 0 })) }
          : it,
      ),
    };
    await put(stripped);
  };
  const t = persistTimers.get(name);
  if (t) window.clearTimeout(t);
  if (now) {
    void write();
    return;
  }
  persistTimers.set(name, window.setTimeout(() => void write(), 250));
}

/** Drop persisted copies not saved in the last day. A session you come
 *  back to later simply refetches. Run at app start and hourly. */
export const TRANSCRIPT_TTL_MS = 24 * 3600 * 1000;
export async function evictStaleTranscripts(now = Date.now()): Promise<number> {
  const db = await openDb();
  if (!db) return 0;
  return new Promise((resolve) => {
    let n = 0;
    try {
      const tx = db.transaction(STORE, "readwrite");
      const req = tx.objectStore(STORE).openCursor();
      req.onsuccess = () => {
        const cur = req.result;
        if (!cur) return;
        const v = cur.value as { savedAt?: number } | undefined;
        if (!v?.savedAt || now - v.savedAt > TRANSCRIPT_TTL_MS) {
          cur.delete();
          n++;
        }
        cur.continue();
      };
      tx.oncomplete = () => resolve(n);
      tx.onerror = () => resolve(n);
      tx.onabort = () => resolve(n);
    } catch {
      resolve(n);
    }
  });
}

/** Forget every persisted transcript whose key starts with `prefix` — a
 *  mesh being removed from this console (profiles.ts). */
export async function dropTranscriptsWithPrefix(prefix: string): Promise<void> {
  const db = await openDb();
  if (!db) return;
  await new Promise<void>((resolve) => {
    try {
      const tx = db.transaction(STORE, "readwrite");
      const req = tx.objectStore(STORE).openCursor();
      req.onsuccess = () => {
        const cur = req.result;
        if (!cur) return;
        if (typeof cur.key === "string" && cur.key.startsWith(prefix)) cur.delete();
        cur.continue();
      };
      tx.oncomplete = () => resolve();
      tx.onerror = () => resolve();
      tx.onabort = () => resolve();
    } catch {
      resolve();
    }
  });
}
