import { touchFirst } from "../hooks";
import { ACTIVITY_RANGES, backgroundLabel, inActivityRange, KIND, storeActivityRange, storedActivityRange, type ActivityRange } from "../background";
import { Segmented } from "../pageHead";
import { ForgetAgentDialog } from "../forgetAgent";
import { MoveRepoDialog } from "../moveRepo";
import { placeOnBoard, projectsOf, type PlaceMode } from "../boardOps";
import { HomeBanner, useHomeless } from "../homeBanner";
import { agentPath, ProjectCrumb, useAgentBase, useMovedRedirect, useProjectId, viewPath } from "../agentRoutes";
import { QueuePanel, useQueue, WaitingNotes } from "../queuePanel";
import { CONTINUE_TEXT, LimitLine } from "../usageLimit";
import { SignInDialog } from "../signIn";
import { useNodeName } from "../nodeName";
import { WatchLine } from "../watchMark";
import { GoalChip } from "../goalMark";
import { scoped } from "../profiles";
import {
  createContext,
  Fragment,
  memo,
  useContext,
  useEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  useCallback,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router-dom";
import { createPortal } from "react-dom";
import { PermCard, QuestionCard as NeedsQuestionCard } from "../needs";
import { libraryIndex, PluginFinder, ProvidesChips, providesParts, sumProvides } from "../pluginLib";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import {
  api,
  openSessionEvents,
  type BookmarksInfo,
  type PermissionAnswer,
  type RuntimeInfo,
  type OpenPrompt,
  type Artifact,
  type HistoryImage,
  type OutgoingAttachment,
  type Board,
  type ActivePlugin,
  type PluginUpdate,
  type CatalogPlugin,
  type PluginRegistry,
  type HistoryItem,
  type PluginRule,
  type Activity,
  type UsageRow,
  type ReplicaInfo,
  type MovePreflight,
  serverNow,
  type ActivityCounts,
  type McpList,
  type McpServerState,
  type ProcessInfo,
  type TemplateSpec,
} from "./../api";
import { parseSessionEvent, type SessionEvent } from "./../events";
import {
  addLocalUserMessage,
  applyEvent,
  emptyTranscript,
  markLocalUserMessage,
  seedFromHistory,
  toolSummary,
  type AssistantBubbleItem,
  type BusBubbleItem,
  type PermissionCardItem,
  type ToolCardItem,
  type TranscriptItem,
  type CompactionItem,
  type TranscriptState,
  type TurnEndItem,
  type UserBubbleItem,
  type TaskNoticeItem,
  settleTools,
  addOpenPrompts,
  cachedTranscript,
  forgetTranscript,
  rememberTranscript,
  loadPersistedTranscript,
  persistTranscript,
  transcriptHead,
  mergeAfter,
  uuidOf,
  prependHistory,
  saysSignIn,
} from "./../transcript";
import { useAppData } from "./../App";
import { relTime } from "./../components";
import { BarVerb, MenuField, MenuGroup, MenuRow, PanelFrame, PresenceGlyph, SessionMenu, barPresence, panelAnchor } from "./../sessionBar";
import { BranchCard, type BranchChoice } from "../branchCard";
import { TranscriptsPanel } from "../sessionRows";
import { clearSessionCommands, setSessionCommands, type SessionCommand } from "./../sessionCommands";
import { useHotkeys } from "./../hotkeys";
import { useLiveGate } from "./../trust";
import { ToolBody, resultHint } from "./../toolViews";
import { codePathTarget, linkifyPaths, resolveIn, viewHref } from "./../pathLinks";
import { parseRef, refToFile, type AspenFileRef } from "../fileActions";
import "./view.css";
import {
  filterSlashCommands,
  fmtElapsed,
  fmtTokens,
  loadRenderMode,
  loadShowTimes,
  storeShowTimes,
  fmtMessageParts,
  fmtMessageStamp,
  fmtAgo,
  normalizeModels,
  runtimeModels,
  parseQuestions,
  slashCommandsOf,
  slashPartialOf,
  statusModeOf,
  statusNoteOf,
  storeRenderMode,
  summarizeContext,
  toolUseNameOf,
  type ContextSummary,
  type RenderMode,
  type SlashCommand,
  meterMax,
} from "./sessionExtras";
import "./session.css";
import { RepoMenu, type TeamVerbs } from "../repoMenu";
import { loadDraftAttachments, saveDraftAttachments, stillMarked } from "../draftAttachments";

function base64Blob(data: string, type: string): Blob {
  const bin = atob(data);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return new Blob([bytes], { type });
}
import { AWAY_SECS, CatchUpBar, computeCatchUp, markerOf, readMarker, writeMarker, type SeenMarker } from "./catchUp";
import { MentionField } from "../mentions";

// ---------------------------------------------------------------------------
// Transcript reducer (thin shell over the pure module)

/** Items rendered on open; the rest are one click away. */
const RECENT_WINDOW = 150;
const EARLIER_STEP = 300;

/** The plugins the runtime reports it loaded on its own (Claude's init
 *  inventory carries `plugins: [{name, path}]`). */
function harnessPluginsOf(rt: RuntimeInfo | null): { name: string; path?: string; version?: string }[] {
  const raw = rt?.inventory?.["plugins"];
  if (!Array.isArray(raw)) return [];
  return raw
    .map((p) => {
      if (typeof p === "string") return { name: p };
      const o = p as Record<string, unknown>;
      return { name: String(o["name"] ?? o["id"] ?? ""), path: typeof o["path"] === "string" ? (o["path"] as string) : undefined, version: typeof o["version"] === "string" ? (o["version"] as string) : undefined };
    })
    .filter((p) => p.name);
}

interface PendingAttachment {
  n: number;
  name: string;
  media_type: string;
  data: string;
  size: number;
  preview: string | null;
}

type Action =
  | { type: "seed"; state: TranscriptState }
  | { type: "prepend"; history: HistoryItem[]; earlier: string | null }
  | { type: "event"; ev: SessionEvent }
  | { type: "local_send"; text: string; localKey: string; images?: HistoryImage[] }
  | { type: "sent"; localKey: string; uuid: string }
  | { type: "send_failed"; localKey: string }
  | { type: "send_queued"; localKey: string }
  | { type: "settle_tools" }
  | { type: "open_prompts"; prompts: OpenPrompt[] };

function reducer(state: TranscriptState, action: Action): TranscriptState {
  switch (action.type) {
    case "seed":
      return action.state;
    case "prepend":
      return prependHistory(state, action.history, action.earlier);
    case "event":
      return applyEvent(state, action.ev);
    case "local_send":
      return addLocalUserMessage(state, action.text, action.localKey, action.images);
    case "sent":
      return markLocalUserMessage(state, action.localKey, { uuid: action.uuid });
    case "send_failed":
      return markLocalUserMessage(state, action.localKey, { failed: true });
    case "send_queued":
      // Not lost: queued on the bus until the node's link returns.
      return markLocalUserMessage(state, action.localKey, { busQueued: true });
    case "settle_tools":
      return settleTools(state);
    case "open_prompts":
      return addOpenPrompts(state, action.prompts);
  }
}

type WsState = "connecting" | "open" | "reconnecting";

interface TurnInfo {
  subtype: string;
  costUsd: number | null;
  durationMs: number | null;
}

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

const PERMISSION_MODES = [
  "default",
  "acceptEdits",
  "plan",
  "bypassPermissions",
  "dontAsk",
] as const;

// ---------------------------------------------------------------------------
// Item renderers

/** Internal links (the viewer) route in-app; everything else opens a tab. */
function MdLink({ href, children }: { href?: string; children?: React.ReactNode }) {
  if (href && href.startsWith("/view/")) {
    return (
      <Link to={href} className="path-link" title="open in the viewer">
        {children}
      </Link>
    );
  }
  return (
    <a href={href} target="_blank" rel="noreferrer">
      {children}
    </a>
  );
}

/** `dir` is `root` or a folder under it. */
function within(dir: string, root: string): boolean {
  const n = (p: string) => p.replace(/\\/g, "/").replace(/\/+$/, "");
  const d = n(dir);
  const r = n(root);
  return d === r || d.startsWith(`${r}/`);
}

/** Inline code that names a file (`docs/report.md`) links to the viewer,
 *  like a path in prose; block code and other spans render as code. */
function pathCode(agent?: string, base?: string | null) {
  return function PathCode({ className, children }: { className?: string; children?: React.ReactNode }) {
    const text = typeof children === "string" ? children : Array.isArray(children) && children.every((c) => typeof c === "string") ? children.join("") : null;
    const target = agent && !className && text && !text.includes("\n") ? codePathTarget(text) : null;
    if (!target || !agent) return <code className={className}>{children}</code>;
    return (
      <Link to={viewHref(agent, resolveIn(target, base))} className="path-link" title="open in the viewer">
        <code>{children}</code>
      </Link>
    );
  };
}

const Md = memo(function Md({ text, agent, base }: { text: string; agent?: string; base?: string | null }) {
  const src = agent ? linkifyPaths(text, agent, base) : text;
  const code = useMemo(() => pathCode(agent, base), [agent, base]);
  return (
    <div className="md">
      <ReactMarkdown remarkPlugins={[remarkGfm]} components={{ a: MdLink, code }}>
        {src}
      </ReactMarkdown>
    </div>
  );
});

/**
 * Markdown rendered the way a terminal renders it — the claude TUI look.
 * One monospace size throughout; structure carried by weight, color, and
 * character prefixes (• bullets, │ quotes, ─ rules), never by font size.
 */
const TuiMd = memo(function TuiMd({ text, agent }: { text: string; agent?: string }) {
  const src = agent ? linkifyPaths(text, agent) : text;
  const code = useMemo(() => pathCode(agent), [agent]);
  return (
    <div className="tui-md">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        components={{
          a: MdLink,
          code,
          h1: ({ children }) => <div className="tui-h tui-h1">{children}</div>,
          h2: ({ children }) => <div className="tui-h tui-h2">{children}</div>,
          h3: ({ children }) => <div className="tui-h">{children}</div>,
          h4: ({ children }) => <div className="tui-h">{children}</div>,
          h5: ({ children }) => <div className="tui-h">{children}</div>,
          h6: ({ children }) => <div className="tui-h">{children}</div>,
          hr: () => <div className="tui-hr" aria-hidden />,
        }}
      >
        {src}
      </ReactMarkdown>
    </div>
  );
});

/** Whether messages show their times (the ⋯ menu's *times*). */
const TimesContext = createContext(false);

/** A message's time: always in its tooltip, on the message when *times* is on. */
function MsgTime({ at }: { at?: number | null }) {
  const show = useContext(TimesContext);
  if (!at || !show) return null;
  // Day and time apart, so the gutter can stack them; inline they read
  // as one stamp (fmtMessageTime's form).
  const { day, hm } = fmtMessageParts(at);
  return (
    <span className="msg-time mono-meta" title={fmtMessageStamp(at)}>
      {day && <span className="mt-day">{day} </span>}
      <span className="mt-hm">{hm}</span>
    </span>
  );
}

/** The status line's "last reply 2h 14m ago": when the agent last wrote to
 *  you, so its own "two hours ago" has a reference. Ticks every 30 s. */
function LastReply({ at }: { at: number | null }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(t);
  }, []);
  if (!at) return null;
  return (
    <span className="last-reply mono-meta" title={`its last reply: ${fmtMessageStamp(at)}`}>
      <span className="last-reply-long">last reply </span>
      {fmtAgo(at, now)} ago
    </span>
  );
}

const AssistantBubble = memo(function AssistantBubble({ item, source, agent, repo, onSignIn }: { item: AssistantBubbleItem; source?: boolean; agent?: string; repo?: string | null; onSignIn?: () => void }) {
  // Written in another folder (before a repo move): relative paths resolve there.
  const base = item.cwd && repo && !within(item.cwd, repo) ? item.cwd : null;
  return (
    <div className="bubble bubble-assistant" data-uuid={item.uuid ?? undefined} title={item.at ? fmtMessageStamp(item.at) : undefined}>
      <MsgTime at={item.at} />
      {item.thinking && (
        <details className="thinking">
          <summary>thinking</summary>
          <div className="thinking-body">{item.thinking}</div>
        </details>
      )}
      {item.text ? (
        source ? (
          <pre className="src-body">{item.text}</pre>
        ) : (
          <Md text={item.text} agent={agent} base={base} />
        )
      ) : (
        item.open && <span className="dim">…</span>
      )}
      {onSignIn && saysSignIn(item.text) && <button type="button" className="btn primary sm bubble-act" onClick={onSignIn}>Sign in</button>}
      {item.open && item.text && <span className="caret" aria-hidden="true" />}
    </div>
  );
});

const UserBubble = memo(function UserBubble({ item }: { item: UserBubbleItem }) {
  return (
    <div className="bubble bubble-user" data-uuid={item.uuid ?? undefined} title={item.at ? fmtMessageStamp(item.at) : undefined}>
      <div className="bubble-tag mono">
        @operator
        <MsgTime at={item.at} />
      </div>
      <div className="user-text">{item.text}</div>
      {item.images && item.images.length > 0 && (
        <div className="user-images">
          {item.images.map((im, i) =>
            im.data ? (
              <img key={i} src={`data:${im.media_type};base64,${im.data}`} alt={`attachment ${i + 1}`} />
            ) : (
              <span key={i} className="mono-meta">{`[image ${i + 1}: ${Math.round((im.omitted_bytes ?? 0) / 1024)} KB, not loaded]`}</span>
            ),
          )}
        </div>
      )}
      {item.pending && !item.failed && <div className="bubble-note dim">sending…</div>}
      {item.failed && <div className="bubble-note error-text">send failed — not delivered</div>}
      {item.busQueued && <div className="bubble-note dim" title="this node cannot reach the agent's node; the message goes out when the connection returns">queued — sent when the node is reachable again</div>}
      {!item.pending && item.via === "mid-turn" && <div className="bubble-note dim" title="the agent received this during a running turn, between two of its steps; the runtime wrote no transcript line for it, so this line comes from the node's record">delivered mid-turn</div>}
      {!item.pending && item.via === "queued" && <div className="bubble-note dim" title="sent during a running turn; the agent had not picked it up when the transcript was read">queued for the agent</div>}
    </div>
  );
});

/** A task notification, collapsed to one line (PROPOSALS-B §12): the
 *  harness reporting a background task, subagent or workflow back to the
 *  model. Click to read the full text. */
const NoticeCard = memo(function NoticeCard({ item, tui }: { item: TaskNoticeItem; tui?: boolean }) {
  const status = item.status ?? "done";
  const bad = status === "failed" || status === "error" || status === "killed";
  return (
    <details className={`tool-card notice-card${tui ? " tool-card-tui" : ""}`}>
      <summary title={item.at ? fmtMessageStamp(item.at) : undefined}>
        <span className={bad ? "dot dot-error" : "dot dot-idle"} />
        <span className="tool-name mono">task notification</span>
        {item.summary && <span className="tool-summary mono">{item.summary}</span>}
        <span className={`tool-hint mono-meta${bad ? " error-text" : ""}`}>
          {status}
          {item.taskId ? ` · ${item.taskId.slice(0, 12)}` : ""}
        </span>
        <MsgTime at={item.at} />
      </summary>
      <div className="tool-detail">
        <pre className="src-body notice-body">{item.text}</pre>
      </div>
    </details>
  );
});

/** The status bar's cost figure, opening into the session's usage
 *  (USAGE.md): tokens by model, subagents folded in, the harness's own
 *  session total. */
function UsagePopover({ agent, liveCost }: { agent: string; liveCost: number | null }) {
  const [open, setOpen] = useState(false);
  const [row, setRow] = useState<UsageRow | null>(null);
  const [at, setAt] = useState({ top: 0, left: 0 });
  // The session's figure up front, not only once the panel opens: before,
  // the bar read "$—" until a turn ended on this page or it was clicked.
  useEffect(() => {
    let stop = false;
    const load = () =>
      api
        .agentUsage(agent)
        .then((rows) => !stop && setRow(rows[0] ?? null))
        .catch(() => {});
    void load();
    const t = window.setInterval(load, 120_000);
    return () => {
      stop = true;
      window.clearInterval(t);
    };
  }, [agent]);
  useEffect(() => {
    if (!open) return;
    api
      .agentUsage(agent)
      .then((rows) => setRow(rows[0] ?? null))
      .catch(() => {});
  }, [open, agent]);
  const cost = liveCost ?? row?.usage.cost_usd ?? (row && row.window.cost_usd > 0 ? row.window.cost_usd : null);
  const observedOnly = liveCost === null && row?.usage.cost_usd === null;
  const fmtT = (n: number) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${(n / 1e3).toFixed(0)}k` : String(n));
  return (
    <span className="artifacts-wrap">
      <button
        className="status-right mono usage-btn"
        title="session cost as the runtime reports it; click for tokens by model"
        onClick={(e) => {
          const r = (e.currentTarget as HTMLButtonElement).getBoundingClientRect();
          setAt({ top: r.top - 8, left: Math.max(8, r.right - 420) });
          setOpen((o) => !o);
        }}
      >
        {cost !== null ? `session $${cost.toFixed(2)}` : "session $—"}
      </button>
      {open && (
        <PanelFrame at={at} width={420} className="usage-pop" title="this session's spend" onClose={() => setOpen(false)} style={{ transform: "translateY(-100%)" }}>
            {row === null ? (
              <div className="row dim">loading…</div>
            ) : (
              <>
                <div className="row">
                  <span className="label">Usage</span>
                  <span className="spacer" />
                  <span className="mono-meta">
                    {row.usage.turns} turns · {row.usage.total.calls} calls
                    {row.usage.subagents > 0 ? ` · ${row.usage.subagents} subagents (${fmtT(row.usage.subagent_tokens)} tokens)` : ""}
                  </span>
                </div>
                <table className="usage-mini">
                  <thead>
                    <tr>
                      <th>model</th>
                      <th>in</th>
                      <th>cache rd</th>
                      <th>cache wr</th>
                      <th>out</th>
                      <th>cost</th>
                    </tr>
                  </thead>
                  <tbody>
                    {Object.entries(row.usage.models).filter(([m, u]) => !m.startsWith("<") || u.output > 0).map(([m, u]) => (
                      <tr key={m}>
                        <td className="mono">{m.replace(/^claude-/, "")}</td>
                        <td className="mono num">{fmtT(u.input)}</td>
                        <td className="mono num">{fmtT(u.cache_read)}</td>
                        <td className="mono num">{fmtT(u.cache_create)}</td>
                        <td className="mono num">{fmtT(u.output)}</td>
                        <td className="mono num">{u.cost_usd !== null ? `$${u.cost_usd.toFixed(2)}` : "—"}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
                <div className="row mono-meta">
                  {observedOnly ? `observed $${row.window.cost_usd.toFixed(2)} over ${row.window.turns} turns (the runtime reported no cost for this session)` : `session total $${(row.usage.cost_usd ?? 0).toFixed(2)}`}
                  {row.usage.lines_added !== null ? ` · +${row.usage.lines_added}/−${row.usage.lines_removed ?? 0} lines` : ""}
                  {" · "}
                  <Link to="/usage" onClick={() => setOpen(false)}>
                    all sessions
                  </Link>
                </div>
              </>
            )}
        </PanelFrame>
      )}
    </span>
  );
}

/** The envelope's first line, taken apart for the collapsed row. */
function busHeaderParts(header: string): { urgency: string; sender: string; rest: string } {
  const m = /^\s*\[aspen bus\]\s+(\w+)\s+from\s+(@\S+)(.*)$/.exec(header);
  if (!m) return { urgency: "", sender: "", rest: header.replace(/^\s*\[aspen bus\]\s*/, "") };
  return { urgency: m[1], sender: m[2], rest: m[3].trim() };
}

/** A message from another agent (PROPOSALS-2026-09-H.md §5): collapsed by
 *  default to one row — sender, channel, the body's first line, ellipsized
 *  to the width — a click expands; `gating` opens expanded. The body's
 *  end marker is not shown. */
const BusBubble = memo(function BusBubble({ item, source, agent, tui }: { item: BusBubbleItem; source?: boolean; agent?: string; tui?: boolean }) {
  const nl = item.text.indexOf("\n");
  const header = nl >= 0 ? item.text.slice(0, nl) : item.text;
  const rawBody = nl >= 0 ? item.text.slice(nl + 1) : "";
  const body = rawBody.replace(/\n?\[aspen bus end\]\s*$/, "").trimEnd();
  const parts = busHeaderParts(header);
  const [open, setOpen] = useState(parts.urgency === "gating");
  const firstLine = body.split("\n").find((l) => l.trim()) ?? "";
  return (
    <div className={`${tui ? "cline cline-bus " : ""}bubble bubble-bus${open ? " open" : ""}`}>
      <button type="button" className="bus-row" onClick={() => setOpen((o) => !o)} title={open ? "collapse" : "expand"} aria-expanded={open}>
        <span className="bus-header mono">
          {parts.sender ? (
            <>
              <b>{parts.sender}</b>
              {parts.rest ? ` ${parts.rest}` : ""}
              {parts.urgency && parts.urgency !== "normal" ? <span className={`chip mono bus-urgency u-${parts.urgency}`}>{parts.urgency}</span> : null}
            </>
          ) : (
            header
          )}
        </span>
        {!open && <span className="bus-preview">— {firstLine}</span>}
        <span className="bus-caret mono-meta" aria-hidden>{open ? "▾" : "▸"}</span>
      </button>
      {open && body && (source ? <pre className="src-body">{body}</pre> : tui ? <TuiMd text={body} agent={agent} /> : <Md text={body} agent={agent} />)}
    </div>
  );
});

/** A tool call. Open while it is the active call (the newest item of a
 *  busy turn) or when the operator pinned it open; a click toggles and
 *  pins. `now` ticks while the turn is busy so the running timer moves. */
/** Finished tool cards in a row of at least this many fold into a summary. */
const TOOL_RUN_MIN = 3;

/** One line for a run of finished tool cards: how many, which tools (with
 *  counts), how many failed; click to open the cards. */
function ToolRunSummary({ items, open, tui, onToggle }: { items: ToolCardItem[]; open: boolean; tui: boolean; onToggle: () => void }) {
  const counts = new Map<string, number>();
  let errors = 0;
  for (const it of items) {
    counts.set(it.name, (counts.get(it.name) ?? 0) + 1);
    if (it.isError) errors += 1;
  }
  const names = [...counts.entries()]
    .sort((a, b) => b[1] - a[1])
    .map(([n, c]) => (c > 1 ? `${n} ×${c}` : n))
    .join(", ");
  const label = `${items.length} tool uses`;
  if (tui) {
    return (
      <div className="cline cline-tool tool-run tool-run-tui" onClick={onToggle} role="button" tabIndex={0} title={open ? "collapse" : "expand the tool cards"}>
        <span className="mono">{open ? "▾" : "▸"} [{label}] {names}{errors ? ` · ${errors} failed` : ""}</span>
      </div>
    );
  }
  return (
    <div className={`tool-card tool-run${open ? " open" : ""}${errors ? " has-error" : ""}`} onClick={onToggle} role="button" tabIndex={0} title={open ? "collapse these tool cards" : "expand the tool cards"}>
      <span className="tool-dot" aria-hidden />
      <span className="tool-name">{label}</span>
      <span className="tool-summary">{names}</span>
      <span className="tool-hint mono-meta">{errors ? `${errors} failed` : open ? "▾" : "▸"}</span>
    </div>
  );
}

const ToolCard = memo(function ToolCard({
  item,
  open,
  onToggle,
  now,
  tui,
  agent,
}: {
  item: ToolCardItem;
  open: boolean;
  onToggle: (open: boolean) => void;
  now: number;
  tui?: boolean;
  agent?: string;
}) {
  const expandable = item.input !== null || item.result !== null;
  const summary = toolSummary(item.input);
  if (!expandable) {
    // History without inputs (older nodes): a plain chip.
    return (
      <div className={tui ? "cline cline-tool" : "tool-chip"}>
        <span className="mono">{tui ? `[tool] ${item.name}` : item.name}</span>
      </div>
    );
  }
  const hint = resultHint(item);
  const elapsed =
    !item.done && item.startedAt !== null ? Math.max(0, Math.floor((now - item.startedAt) / 1000)) : null;
  return (
    <details
      className={tui ? "tool-card tool-card-tui" : "tool-card"}
      open={open}
      onToggle={(e) => {
        const next = (e.currentTarget as HTMLDetailsElement).open;
        if (next !== open) onToggle(next);
      }}
    >
      <summary>
        <span
          className={
            !item.done ? "dot dot-busy" : item.isError ? "dot dot-error" : "dot dot-idle"
          }
        />
        <span className="tool-name mono">{item.name}</span>
        {summary && <span className="tool-summary mono">{summary}</span>}
        {hint && <span className={`tool-hint mono-meta${item.isError ? " error-text" : ""}`}>{hint}</span>}
        {!item.done && (
          <span className="chip chip-busy">{elapsed === null ? "running" : `running ${elapsed}s`}</span>
        )}
      </summary>
      <div className="tool-detail">
        <ToolBody item={item} agent={agent} />
      </div>
    </details>
  );
});
const TurnEndMarker = memo(function TurnEndMarker({ item }: { item: TurnEndItem }) {
  return (
    <div className="turn-end mono">
      turn ended · {item.subtype}
      {item.durationMs !== null && <> · {(item.durationMs / 1000).toFixed(1)}s</>}
      {item.costUsd !== null && <> · session ${item.costUsd.toFixed(2)}</>}
    </div>
  );
});

// ---------------------------------------------------------------------------
// The page

/** "activity ▾": the session's ledger (PROPOSALS §8) — background tasks,
 *  subagents, workflows, monitors — running first; agents open their own
 *  transcript. */
/** A workflow's second line in the Activity menu: live progress while it
 *  runs (from the streamed task_progress), its totals once it ended. */
function workflowRowLine(a: Activity): string {
  const p = a.detail["progress"] as { agents?: number; done?: number; running?: number; phase?: string | null; tokens?: number | null } | undefined;
  const parts: string[] = [];
  if (a.status === "running" && p && p.agents) {
    if (p.phase) parts.push(p.phase);
    parts.push(`${p.done ?? 0} of ${p.agents} done`);
    if (p.tokens) parts.push(`${fmtTokens(p.tokens)} tok`);
  } else {
    const n = a.detail["agent_count"];
    const tk = a.detail["total_tokens"];
    if (typeof n === "number") parts.push(`${n} agent${n === 1 ? "" : "s"}`);
    if (typeof tk === "number") parts.push(`${fmtTokens(tk)} tok`);
  }
  const att = a.detail["attempts"];
  if (typeof att === "number" && att > 1) parts.push(`${att} attempts`);
  const desc = typeof a.detail["description"] === "string" ? String(a.detail["description"]) : "";
  return [parts.join(" · "), desc.slice(0, 110)].filter(Boolean).join(" — ");
}

function ActivityMenu({ agent, counts, openSignal }: { agent: string; counts: ActivityCounts | null; openSignal?: number }) {
  const base = useAgentBase(agent);
  const [open, setOpen] = useState(false);
  const [acts, setActs] = useState<Activity[] | null>(null);
  const [procs, setProcs] = useState<ProcessInfo[]>([]);
  const [detail, setDetail] = useState<string | null>(null);
  const [stopping, setStopping] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [range, setRange] = useState<ActivityRange>(storedActivityRange);
  const [at, setAt] = useState({ top: 0, left: 0 });
  const [, setTick] = useState(0);
  const btnRef = useRef<HTMLButtonElement | null>(null);
  // The status line's count opens this menu (PROPOSALS-MCP.md §6.4).
  useEffect(() => {
    if (!openSignal) return;
    setAt(panelAnchor(btnRef.current, 580));
    setOpen(true);
  }, [openSignal]);
  useEffect(() => {
    if (!open) return;
    const load = () => {
      api.activities(agent).then(setActs).catch(() => setActs([]));
      api.processes(agent).then((p) => setProcs(p.processes)).catch(() => setProcs([]));
    };
    void load();
    const t = window.setInterval(() => {
      void load();
      setTick((n) => n + 1);
    }, 3000);
    return () => window.clearInterval(t);
  }, [open, agent]);
  const running = counts?.running ?? 0;
  const label = backgroundLabel(counts);
  const keyOf = (a: Activity) => `${a.kind}:${a.id}:${a.tool_use_id}`;
  const now = Date.now();
  // The row being read stays, though it grows older than the range.
  const sorted = (acts ?? [])
    .filter((a) => inActivityRange(a, range, now) || keyOf(a) === detail)
    .sort((x, y) => Number(y.status === "running") - Number(x.status === "running"));
  const older = (acts?.length ?? 0) - sorted.length;
  const pickRange = (r: ActivityRange) => {
    setRange(r);
    storeActivityRange(r);
  };
  // Child processes no ledger row explains: what hooks and plugins started.
  const orphans = procs.filter((p) => !p.activity);
  async function stop(what: { activity?: string; pid?: number }, key: string) {
    setStopping(key);
    setNote(null);
    try {
      const r = await api.processStop(agent, what);
      setNote(`stopped pid ${r.pid}`);
      api.activities(agent).then(setActs).catch(() => undefined);
      api.processes(agent).then((p) => setProcs(p.processes)).catch(() => undefined);
    } catch (e) {
      setNote(e instanceof Error ? e.message : "stop failed");
    } finally {
      setStopping(null);
    }
  }
  return (
    <span className="artifacts-wrap">
      <button
        ref={btnRef}
        className={`charter-toggle${running ? " activity-live" : ""}`}
        onClick={(e) => {
          setAt(panelAnchor(e.currentTarget as HTMLButtonElement, 580));
          setOpen((o) => !o);
        }}
        title="commands, subagents, workflows, and monitors this agent runs in the background"
      >
        activity{label ? `: ${label}` : ""} ▾
      </button>
      {open && (
        <PanelFrame at={at} width={560} className="activity-menu" title="activity" onClose={() => setOpen(false)}
          extra={<Segmented label="how far back" value={range} onChange={pickRange} items={ACTIVITY_RANGES.map((r) => ({ id: r.id, label: r.id, title: r.id === "all" ? "everything this session ran" : `what runs now, and what ended in ${r.words}` }))} />}
        >
            {acts === null ? (
              <div className="row dim">loading…</div>
            ) : sorted.length === 0 && older > 0 ? (
              <div className="row dim">nothing ran in {ACTIVITY_RANGES.find((r) => r.id === range)?.words}</div>
            ) : sorted.length === 0 ? (
              <div className="row dim">no commands, subagents, workflows, or monitors in the background yet</div>
            ) : (
              sorted.map((a) => {
                const key = keyOf(a);
                const script = typeof a.detail["command"] === "string" ? String(a.detail["command"]) : null;
                const output = typeof a.detail["output"] === "string" ? String(a.detail["output"]) : typeof a.detail["summary"] === "string" ? String(a.detail["summary"]) : null;
                const isOpen = detail === key;
                return (
                  <div className={`act-block${isOpen ? " open" : ""}`} key={key}>
                    <div className={`row act-row act-${a.status}`} onClick={() => setDetail(isOpen ? null : key)} style={{ cursor: "pointer" }} title="click for details">
                      <span className={`chip mono act-kind act-${a.kind}`}>{KIND[a.kind] ?? a.kind}</span>
                      <span className="act-body">
                        <span className="act-label">
                          {a.kind === "agent" && a.has_transcript ? (
                            <Link to={`${base}/agent/${encodeURIComponent(a.id)}`} onClick={() => setOpen(false)} title="open this agent's transcript">
                              {a.label}
                            </Link>
                          ) : a.kind === "workflow" && typeof a.detail["run_id"] === "string" ? (
                            <Link to={`${base}/workflow/${encodeURIComponent(String(a.detail["run_id"]))}`} onClick={() => setOpen(false)} title="open this workflow: its phases, agents and results">
                              {a.label}
                            </Link>
                          ) : (
                            a.label
                          )}
                        </span>
                        <span className="mono-meta act-detail">
                          {(a.kind === "task" || a.kind === "monitor") && script ? `$ ${script.slice(0, 120)}` : ""}
                          {a.kind === "agent" && typeof a.detail["resumes"] === "number" ? `resumed${Number(a.detail["resumes"]) > 1 ? ` ×${a.detail["resumes"]}` : ""} · ` : ""}
                          {a.kind === "agent" && typeof a.detail["agent_type"] === "string" ? `${a.detail["agent_type"]} · ` : ""}
                          {a.kind === "agent" && typeof a.detail["prompt"] === "string" ? String(a.detail["prompt"]).slice(0, 120) : ""}
                          {a.kind === "monitor" && !script && typeof a.detail["delay_seconds"] === "number" ? `in ${a.detail["delay_seconds"]}s` : ""}
                          {a.kind === "workflow" ? workflowRowLine(a) : typeof a.detail["summary"] === "string" ? ` — ${a.detail["summary"]}` : ""}
                        </span>
                      </span>
                      <span className={`mono-meta act-status ${a.status === "running" ? "live" : ""}`}>
                        {a.status === "running" ? `running ${fmtElapsed(typeof a.detail["resumed_at"] === "string" ? a.detail["resumed_at"] : a.started_at, null)}` : `${a.status}${a.ended_at ? ` · ${fmtElapsed(typeof a.detail["resumed_at"] === "string" ? a.detail["resumed_at"] : a.started_at, a.ended_at)}` : ""}`}
                      </span>
                    </div>
                    {isOpen && (
                      <div className="act-details">
                        <div className="act-kv"><span className="k">status</span><span className={`v mono ${a.status === "running" ? "live" : ""}`}>{a.status}{a.detail["stopped_by"] === "operator" ? " (by you)" : ""}{typeof a.detail["note"] === "string" ? ` — ${a.detail["note"]}` : ""}</span></div>
                        <div className="act-kv"><span className="k">runtime</span><span className="v mono">{a.status === "running" ? fmtElapsed(a.started_at, null) : fmtElapsed(a.started_at, a.ended_at)}</span></div>
                        {script && <div className="act-kv"><span className="k">script</span><pre className="v mono act-script">{script}</pre></div>}
                        {typeof a.detail["description"] === "string" && <div className="act-kv"><span className="k">purpose</span><span className="v">{String(a.detail["description"])}</span></div>}
                        <div className="act-kv"><span className="k">output</span>{output ? <pre className="v mono act-output">{output}</pre> : <span className="v dim">no output yet</span>}</div>
                        {a.status === "running" && script && (
                          <div className="act-actions">
                            <button className="btn danger sm" disabled={stopping === key} onClick={(e) => { e.stopPropagation(); void stop({ activity: a.id }, key); }} title="terminate the process running this script">
                              {stopping === key ? "stopping…" : "stop"}
                            </button>
                          </div>
                        )}
                      </div>
                    )}
                  </div>
                );
              })
            )}
            {older > 0 && (
              <div className="row act-older">
                <span className="mono-meta">{older} older {older === 1 ? "item" : "items"} not shown</span>
                <button type="button" className="btn ghost sm" onClick={() => pickRange("all")}>show all</button>
              </div>
            )}
            {orphans.length > 0 && (
              <>
                <div className="row"><span className="label">processes under this session</span><span className="mono-meta">not from a tool call — a hook or a plugin started them</span></div>
                {orphans.map((p) => (
                  <div className="row act-row" key={p.pid}>
                    <span className="chip mono act-kind">pid {p.pid}</span>
                    <span className="act-body"><span className="mono-meta act-detail" title={p.cmdline}>{p.cmdline.slice(0, 140)}</span></span>
                    <span className="mono-meta">{typeof p.age_secs === "number" ? `${Math.floor(p.age_secs / 60)}m` : ""}</span>
                    <button className="btn ghost sm" disabled={stopping === `pid:${p.pid}`} onClick={() => void stop({ pid: p.pid }, `pid:${p.pid}`)} title="terminate this process">stop</button>
                  </div>
                ))}
              </>
            )}
            {note && <div className="row mono-meta">{note}</div>}
        </PanelFrame>
      )}
    </span>
  );
}

/** Which of a server's tools this agent's side copies may use when another
 *  agent consults one (CONSULT.md): none, all, or the ones picked. */
function SideTools({ server, allow, onChange }: { server: McpServerState; allow: string[]; onChange: (next: string[]) => void }) {
  const [open, setOpen] = useState(false);
  const all = allow.includes(server.name);
  const picked = server.tools.filter((t) => allow.includes(`${server.name}/${t}`));
  const rest = allow.filter((a) => a !== server.name && !a.startsWith(`${server.name}/`));
  const set = (tools: string[]) => onChange([...rest, ...tools.map((t) => `${server.name}/${t}`)]);
  return (
    <div className="mono-meta side-tools">
      <button type="button" className="btn ghost sm" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        side copies may use: {all ? "all tools" : picked.length ? `${picked.length} of ${server.tools.length} tools` : "none"} {open ? "▴" : "▾"}
      </button>
      {open && (
        <div role="group" aria-label={`tools of ${server.name} that side copies may use`}>
          <p className="dim">A side copy answers when another agent consults this one. Pick tools that only read: nobody is asked before a copy uses one.</p>
          <label>
            <input type="checkbox" checked={all} onChange={(e) => onChange(e.target.checked ? [...rest, server.name] : rest)} /> all tools, also ones added later
          </label>
          {server.tools.map((t) => (
            <label key={t}>
              <input
                type="checkbox"
                disabled={all}
                checked={all || picked.includes(t)}
                onChange={(e) => set(e.target.checked ? [...picked, t] : picked.filter((p) => p !== t))}
              />{" "}
              <span className="mono">{t}</span>
            </label>
          ))}
        </div>
      )}
    </div>
  );
}

/** "mcp ▾" (PROPOSALS-MCP.md §3.3): the session's MCP servers as the
 *  harness sees them — status, tools, error, and the controls the harness
 *  offers. Refresh asks the harness now, so what the operator sees is the
 *  current picture, not the last turn boundary's. */
function McpMenu({ agent, summary, openSignal }: { agent: string; summary: { total: number; failed: number; needs_auth: number } | null | undefined; openSignal?: number }) {
  const [open, setOpen] = useState(false);
  const [list, setList] = useState<McpList | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [rowErr, setRowErr] = useState<Record<string, string>>({});
  const [adding, setAdding] = useState(false);
  const [addName, setAddName] = useState("");
  const [addKind, setAddKind] = useState<"stdio" | "http">("stdio");
  const [addTarget, setAddTarget] = useState("");
  const [at, setAt] = useState({ top: 0, left: 0 });
  const btnRef = useRef<HTMLButtonElement | null>(null);
  const load = useCallback((refresh: boolean) => {
    setBusy(refresh ? "refresh" : null);
    api.mcp(agent, refresh)
      .then((l) => { setList(l); setErr(null); })
      .catch((e) => setErr(e instanceof Error ? e.message : "could not read MCP status"))
      .finally(() => setBusy(null));
  }, [agent]);
  useEffect(() => {
    if (!openSignal) return;
    setAt(panelAnchor(btnRef.current, 580));
    setOpen(true);
    load(false);
  }, [openSignal, load]);
  const down = (summary?.failed ?? 0) + (summary?.needs_auth ?? 0);
  async function act(server: string, what: "reconnect" | "enable" | "disable" | "auth") {
    setBusy(`${what}:${server}`);
    setRowErr((m) => ({ ...m, [server]: "" }));
    try {
      if (what === "reconnect") {
        const r = await api.mcpReconnect(agent, server);
        if (!r.ok) setRowErr((m) => ({ ...m, [server]: r.error ?? "reconnect failed" }));
        setList((l) => (l ? { ...l, servers: r.servers, refreshed_at: Date.now() / 1000 } : l));
      } else if (what === "auth") {
        const r = await api.mcpAuth(agent, server);
        if (r.url) window.open(r.url, "_blank", "noopener");
        else setRowErr((m) => ({ ...m, [server]: "no authentication URL was offered" }));
      } else {
        const r = await api.mcpToggle(agent, server, what === "enable");
        setList((l) => (l ? { ...l, servers: r.servers, refreshed_at: Date.now() / 1000 } : l));
      }
    } catch (e) {
      setRowErr((m) => ({ ...m, [server]: e instanceof Error ? e.message : String(e) }));
    } finally {
      setBusy(null);
    }
  }
  async function add() {
    if (!addName.trim() || !addTarget.trim()) return;
    setBusy("add");
    setErr(null);
    try {
      const parts = addTarget.trim().split(/\s+/);
      const config = addKind === "stdio" ? { type: "stdio", command: parts[0], args: parts.slice(1) } : { type: "http", url: addTarget.trim() };
      const r = await api.mcpAdd(agent, addName.trim(), config);
      setList((l) => (l ? { ...l, servers: r.servers, refreshed_at: Date.now() / 1000 } : l));
      setAdding(false);
      setAddName("");
      setAddTarget("");
    } catch (e) {
      setErr(e instanceof Error ? e.message : "add failed");
    } finally {
      setBusy(null);
    }
  }
  const statusColor = (st: string) => (st === "connected" ? "var(--sig-normal)" : st === "failed" ? "var(--sig-gate)" : st === "needs_auth" ? "var(--sig-busy, #c80)" : "var(--text-dim)");
  return (
    <span className="artifacts-wrap">
      <button
        ref={btnRef}
        className="charter-toggle"
        style={down ? { color: "var(--sig-gate)" } : undefined}
        onClick={(e) => {
          setAt(panelAnchor(e.currentTarget as HTMLButtonElement, 580));
          setOpen((o) => !o);
          if (!open) load(false);
        }}
        title="MCP servers of this session: status, tools, reconnect, enable/disable, authenticate"
      >
        mcp{summary?.total ? ` ${summary.total}` : ""}{down ? ` · ${down} down` : ""} ▾
      </button>
      {open && (
        <PanelFrame at={at} width={560} className="mcp-menu" onClose={() => setOpen(false)}>
            <div className="row">
              <span className="label">MCP servers</span>
              <span style={{ flex: 1 }} />
              {list && list.refreshed_at > 0 && <span className="mono-meta" title="when the runtime last reported">as of {relTime(list.refreshed_at)} ago</span>}
              <button className="btn ghost sm" disabled={busy === "refresh"} onClick={() => load(true)} title="ask the runtime for the current state now">
                {busy === "refresh" ? "asking…" : "refresh"}
              </button>
            </div>
            {err && <div className="row error-text mono-meta">{err}</div>}
            {list === null && !err && <div className="row dim">loading…</div>}
            {list && list.servers.length === 0 && <div className="row dim">no MCP servers in this session</div>}
            {list?.servers.map((m) => (
              <div className="act-block" key={m.name}>
                <div className="row act-row">
                  <span className="chip mono" style={{ color: statusColor(m.status), borderColor: statusColor(m.status) }}>{m.status.replace("_", " ")}</span>
                  <span className="act-body">
                    <span className="act-label mono">
                      {m.name}
                      {m.plugin && <span className="mono-meta"> · plugin {m.plugin}</span>}
                      {m.scope && !m.plugin && <span className="mono-meta"> · {m.scope}</span>}
                    </span>
                    <span className="mono-meta act-detail" title={m.tools.join(", ")}>
                      {m.tools.length ? `${m.tools.length} tool${m.tools.length === 1 ? "" : "s"}` : "no tools"}
                      {m.server ? ` · ${m.server}` : ""}
                      {m.command ? ` · ${m.transport ?? ""} ${m.command}` : ""}
                    </span>
                    {(m.error || rowErr[m.name]) && <span className="error-text mono-meta">{rowErr[m.name] || m.error}</span>}
                  </span>
                  <span className="act-actions">
                    {list.can.reconnect && m.status !== "disabled" && (
                      <button className="btn ghost sm" disabled={busy === `reconnect:${m.name}`} onClick={() => void act(m.name, "reconnect")} title={list.can.toggle ? "reconnect this server" : "reload every server (this runtime cannot reconnect a single server)"}>
                        {busy === `reconnect:${m.name}` ? "…" : "reconnect"}
                      </button>
                    )}
                    {list.can.toggle &&
                      (m.status === "disabled" ? (
                        <button className="btn ghost sm" disabled={busy === `enable:${m.name}`} onClick={() => void act(m.name, "enable")}>enable</button>
                      ) : (
                        <button className="btn ghost sm" disabled={busy === `disable:${m.name}`} onClick={() => void act(m.name, "disable")}>disable</button>
                      ))}
                    {list.can.auth && m.status === "needs_auth" && (
                      <button className="btn sm" disabled={busy === `auth:${m.name}`} onClick={() => void act(m.name, "auth")} title="open the authentication flow in a new tab">authenticate</button>
                    )}
                  </span>
                </div>
                {list.side_tools && list.side_servers?.includes(m.name) && m.tools.length > 0 && (
                  <SideTools
                    server={m}
                    allow={list.side_tools}
                    onChange={(next) =>
                      void api
                        .setSideTools(agent, next)
                        .then((r) => setList((l) => (l ? { ...l, side_tools: r.side_tools } : l)))
                        .catch((e) => setErr(errText(e)))
                    }
                  />
                )}
              </div>
            ))}
            {list?.can.add && (
              <div className="row" style={{ flexWrap: "wrap", gap: 6 }}>
                {!adding ? (
                  <button className="btn ghost sm" onClick={() => setAdding(true)} title="add a server to this running session (no restart); not written to .mcp.json">add server…</button>
                ) : (
                  <>
                    <input className="mono" placeholder="name" value={addName} onChange={(e) => setAddName(e.target.value)} style={{ width: 120 }} />
                    <select value={addKind} onChange={(e) => setAddKind(e.target.value as "stdio" | "http")}>
                      <option value="stdio">stdio</option>
                      <option value="http">http</option>
                    </select>
                    <input className="mono" placeholder={addKind === "stdio" ? "command and args" : "https://…"} value={addTarget} onChange={(e) => setAddTarget(e.target.value)} style={{ flex: 1, minWidth: 200 }} />
                    <button className="btn primary sm" disabled={busy === "add" || !addName.trim() || !addTarget.trim()} onClick={() => void add()}>{busy === "add" ? "adding…" : "add"}</button>
                    <button className="btn ghost sm" onClick={() => setAdding(false)}>cancel</button>
                  </>
                )}
              </div>
            )}
        </PanelFrame>
      )}
    </span>
  );
}

/** The session's plugin surface (PROPOSALS-2026-09-E.md, reshaped by
 *  PROPOSALS-2026-10-P.md L-2): what is on for this session (running or
 *  starting next time, with versions, update and restart), the rest of
 *  the library with an on toggle (a session-scope rule), and a search
 *  over every marketplace; never the whole store. Below, what the harness
 *  loaded from its own configuration. */
function PluginsMenu({
  agent,
  bare,
  running,
  updates,
  harnessPlugins,
  onRestart,
  restarting,
  openSignal,
}: {
  /** Open from elsewhere (the palette, `/plugins` in the composer). */
  openSignal?: number;
  agent: string;
  /** The session's local key on its home node — what session rules name. */
  bare: string;
  running: ActivePlugin[];
  updates: PluginUpdate[];
  harnessPlugins: { name: string; path?: string; version?: string }[];
  onRestart: () => Promise<void>;
  restarting: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [eff, setEff] = useState<{ would_start_with: ActivePlugin[]; missing: string[] } | null>(null);
  const [catalog, setCatalog] = useState<CatalogPlugin[] | null>(null);
  const [rules, setRules] = useState<PluginRule[]>([]);
  const [reg, setReg] = useState<PluginRegistry | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [at, setAt] = useState({ top: 0, left: 0 });
  const btnRef = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    if (!openSignal) return;
    setAt(panelAnchor(btnRef.current, 600));
    setOpen(true);
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [openSignal]);
  const load = useCallback(() => {
    api.pluginsEffective(agent).then(setEff).catch(() => setEff({ would_start_with: [], missing: [] }));
    api
      .plugins()
      .then((r) => {
        setReg(r);
        setCatalog(r.catalog.plugins);
        setRules(r.rules.filter((x) => !x.deleted));
      })
      .catch(() => setCatalog([]));
  }, [agent]);
  const key = (m: string, p: string) => `${p}@${m}`;
  const runningOf = (m: string, p: string) => running.find((r) => r.marketplace === m && r.plugin === p);
  const nextOf = (m: string, p: string) => eff?.would_start_with.find((r) => r.marketplace === m && r.plugin === p);
  const sessionRule = (m: string, p: string) => rules.find((r) => r.scope_kind === "session" && r.scope === bare && r.marketplace === m && r.plugin === p);
  async function toggle(c: CatalogPlugin, on: boolean) {
    const k = key(c.marketplace, c.name);
    setBusy(k);
    setNote(null);
    try {
      const r = sessionRule(c.marketplace, c.name);
      await api.putPluginRule({
        id: r?.id ?? `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`,
        marketplace: c.marketplace,
        plugin: c.name,
        scope_kind: "session",
        scope: bare,
        enabled: on,
        pin: r?.pin ?? null,
        updated_at: 0,
      });
      setNote(on ? `${c.name} on for this agent from its next start; to use it now, restart` : `${c.name} off for this agent from its next start`);
      window.setTimeout(load, 1500);
    } catch (e) {
      setNote(e instanceof Error ? e.message : "could not save");
    } finally {
      setBusy(null);
    }
  }
  async function update(c: CatalogPlugin) {
    const k = key(c.marketplace, c.name);
    setBusy(k);
    setNote(`syncing ${c.marketplace}…`);
    try {
      await api.pluginsSync(c.marketplace);
      setNote("restarting the agent on the new version…");
      await onRestart();
      setNote(null);
      setOpen(false);
    } catch (e) {
      setNote(e instanceof Error ? e.message : "update failed");
    } finally {
      setBusy(null);
    }
  }
  const lib = libraryIndex(reg);
  const isOn = (c: CatalogPlugin) => !!(runningOf(c.marketplace, c.name) || nextOf(c.marketplace, c.name));
  const onRows = (catalog ?? []).filter(isOn).sort((a, b) => a.name.localeCompare(b.name));
  const shelfRows = (catalog ?? []).filter((c) => !isOn(c) && lib.has(key(c.marketplace, c.name))).sort((a, b) => a.name.localeCompare(b.name));
  const weight = providesParts(sumProvides(onRows.map((c) => c.provides)));
  const renderRow = (c: CatalogPlugin) => {
    const k = key(c.marketplace, c.name);
    const run = runningOf(c.marketplace, c.name);
    const next = nextOf(c.marketplace, c.name);
    const on = !!(run || next);
    const via = next?.via ?? run?.via;
    const latest = c.current;
    const newer = run && run.version !== latest && c.cached.includes(latest);
    return (
      <div className="row plug-row" key={k}>
        <label className="plug-toggle" title={via ? `set by the ${via} rule; changing it here adds a rule for this agent, which overrides that` : "off for this agent; turning it on adds a rule for this agent"}>
          <input type="checkbox" checked={on} disabled={busy === k} onChange={(e) => void toggle(c, e.target.checked)} />
        </label>
        <span className="plug-body">
          <span className="mono">{c.name}<span className="mono-meta"> @{c.marketplace}{via ? ` · via ${via}` : ""}</span></span>
          <span className="mono-meta plug-versions">
            {run ? `running ${run.version}` : next ? `starts with ${next.version} next time` : `off · ${latest}`}
            {run && !newer && run.version === latest ? " · latest" : ""}
            {newer ? ` · latest ${latest}` : ""}
          </span>
          {on && c.provides && <ProvidesChips p={c.provides} />}
        </span>
        {newer && (
          <button className="btn sm primary" disabled={busy === k || restarting} onClick={() => void update(c)} title="sync this marketplace, then restart the agent on the latest version in the same conversation">
            {busy === k ? "…" : "update"}
          </button>
        )}
        {!run && next && (
          <button className="btn ghost sm" disabled={restarting} onClick={() => void onRestart()} title="restart the agent in the same conversation to load this plugin">
            restart
          </button>
        )}
      </div>
    );
  };
  return (
    <span className="artifacts-wrap">
      <button
        ref={btnRef}
        className="charter-toggle"
        onClick={(e) => {
          setAt(panelAnchor(e.currentTarget as HTMLButtonElement, 600));
          setOpen((o) => !o);
          if (!open) load();
        }}
        title="plugins: which ones this agent runs, on or off for this agent, versions, and updates"
      >
        plugins{running.length ? ` ${running.length}` : ""}{updates.length ? " ↑" : ""} ▾
      </button>
      {open && (
        <PanelFrame at={at} width={580} className="plugins-menu" onClose={() => setOpen(false)}>
            <div className="row">
              <span className="label">on for this agent</span>
              <span className="mono-meta" title="what the plugins that are on bring into the session, where known">{onRows.length ? `${onRows.length}${weight.length ? ` · ${weight.join(" · ")}` : ""}` : ""}</span>
              <span style={{ flex: 1 }} />
              <Link to="/plugins" className="mono-meta" onClick={() => setOpen(false)}>manage plugins…</Link>
            </div>
            {catalog === null && <div className="row dim">loading…</div>}
            {catalog?.length === 0 && <div className="row dim">no plugins yet — add a marketplace on the Plugins page</div>}
            {catalog !== null && catalog.length > 0 && onRows.length === 0 && <div className="row dim">none</div>}
            {onRows.map((c) => renderRow(c))}
            {shelfRows.length > 0 && (
              <div className="row" style={{ marginTop: 4 }}>
                <span className="label">in your library</span>
                <span className="mono-meta">off for this agent · turn one on here</span>
              </div>
            )}
            {shelfRows.map((c) => renderRow(c))}
            {catalog !== null && catalog.length > 0 && (
              <div className="row" style={{ display: "block" }}>
                <PluginFinder
                  catalog={catalog}
                  library={lib}
                  limit={8}
                  action={(c) =>
                    isOn(c)
                      ? null
                      : { label: busy === key(c.marketplace, c.name) ? "…" : "on here", disabled: busy === key(c.marketplace, c.name), run: () => toggle(c, true) }
                  }
                />
              </div>
            )}
            {eff && eff.missing.length > 0 && <div className="row error-text mono-meta">would start without: {eff.missing.join("; ")}</div>}
            <div className="row" style={{ marginTop: 6 }}>
              <span className="label">from the runtime's own configuration</span>
              <span className="mono-meta" title="what the runtime loaded from its own plugin tree; Aspen shows these but does not manage them (PLUGINS.md §1)">read-only</span>
            </div>
            {harnessPlugins.length === 0 ? (
              <div className="row dim">none reported{running.length ? " beside the library's" : ""}</div>
            ) : (
              harnessPlugins.map((p) => (
                <div className="row" key={`h-${p.name}`}>
                  <span className="mono">{p.name}</span>
                  <span className="mono-meta" title={p.path}>{p.version ? `${p.version} · ` : ""}{p.path ? p.path.replace(/^.*[\\/]plugins[\\/]/, "…/plugins/") : "runtime"}</span>
                </div>
              ))
            )}
            {note && <div className="row mono-meta">{note}</div>}
        </PanelFrame>
      )}
    </span>
  );
}

/** Where the harness compacted its context (PROPOSALS-2026-10-Q.md Q-1):
 *  a rule across the transcript, with the summary it continued from
 *  behind a disclosure. The same in chat and console renderings. */
function CompactionDivider({ item, tui }: { item: CompactionItem; tui?: boolean }) {
  const tokens =
    item.preTokens != null && item.postTokens != null ? ` · ${fmtTokens(item.preTokens)} → ${fmtTokens(item.postTokens)} tokens` : "";
  const when = item.timestamp ? new Date(item.timestamp).toLocaleString() : "";
  return (
    <div className={`compaction${tui ? " tui" : ""}`} title={when}>
      <div className="compaction-rule">
        <span className="compaction-label">context compacted{item.trigger ? ` · ${item.trigger}` : ""}{tokens}</span>
      </div>
      {item.summary && (
        <details className="compaction-summary">
          <summary className="mono-meta">the summary it continued from</summary>
          <div className="md">
            <ReactMarkdown remarkPlugins={[remarkGfm]}>{item.summary}</ReactMarkdown>
          </div>
        </details>
      )}
    </div>
  );
}

/** A new agent made from `from` (a copy, a branch) joins its project
 *  (PROPOSALS-2026-12-H); best effort. */
async function joinProjectOf(from: string, agent: string) {
  try {
    const home = projectsOf(await api.boards(), from)[0];
    if (home) await placeOnBoard(home, agent, "right");
  } catch {
    /* the agent still runs; it can be added from the project */
  }
}

/** "add to board": put this session in a board's first empty pane, or
 *  split its last pane. */
function AddToBoard({ agent, openSignal }: { agent: string; openSignal?: number }) {
  const [open, setOpen] = useState(false);
  const [boards, setBoards] = useState<Board[] | null>(null);
  const [at, setAt] = useState({ top: 0, left: 0 });
  const btnRef = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    if (!openSignal) return;
    setAt(panelAnchor(btnRef.current, 400));
    setOpen(true);
    api.boards().then(setBoards).catch(() => setBoards([]));
  }, [openSignal]);
  const nav = useNavigate();
  async function add(b: Board, how: PlaceMode) {
    // One project per agent (PROPOSALS-2026-12-H): this moves it here.
    await placeOnBoard(b, agent, how).catch(() => {});
    setOpen(false);
    nav(`/project/${b.id}`);
  }
  const mine = boards ? projectsOf(boards, agent) : [];
  return (
    <span className="artifacts-wrap">
      <button
        ref={btnRef}
        className="charter-toggle"
        onClick={(e) => {
          setAt(panelAnchor(e.currentTarget as HTMLButtonElement, 400));
          setOpen((o) => !o);
          if (!open) api.boards().then(setBoards).catch(() => setBoards([]));
        }}
        title="put this agent on a project's desk"
      >
        project ▾
      </button>
      {open && (
        <PanelFrame at={at} width={380} title="add to a project" onClose={() => setOpen(false)}>
            {boards === null ? (
              <div className="row dim">loading…</div>
            ) : (
              <>
                <div className="row mono-meta">
                  {mine.length === 0
                    ? "Not on a project. An agent belongs to one project."
                    : `On ${mine.map((m) => `“${m.name}”`).join(" and ")}. Adding it to another project moves it there.`}
                </div>
                {boards.filter((b) => !b.query && !b.deleted).map((b) => (
                  <div className="row" key={b.id}>
                    <span className="mono" style={{ flex: 1 }}>{b.name}</span>
                    {mine.some((m) => m.id === b.id) ? (
                      <Link to={`/project/${b.id}?agent=${encodeURIComponent(agent)}`} className="btn sm" onClick={() => setOpen(false)} title="its project; open it there">open</Link>
                    ) : (
                    <>
                    <button className="btn sm" onClick={() => void add(b, "fill")} title={mine.length ? `move it here from ${mine.map((m) => m.name).join(" and ")}: it leaves that desk and takes work from this project` : "put it in the first empty pane, or in a new pane on the right when none is empty"}>{mine.length ? "move here" : "add"}</button>
                    <button className="btn sm" onClick={() => void add(b, "right")} title="put it in a new pane on the right">⫿</button>
                    <button className="btn sm" onClick={() => void add(b, "down")} title="put it in a new pane at the bottom">⫽</button>
                    </>
                    )}
                  </div>
                ))}
                <div className="row">
                  <Link to="/projects" className="mono-meta" onClick={() => setOpen(false)}>new project…</Link>
                </div>
              </>
            )}
        </PanelFrame>
      )}
    </span>
  );
}

/** How a session view behaves inside a board pane (PROPOSALS §6):
 *  pane-scoped draft, focus-driven autofocus, compact chrome, and a
 *  hook after each send for broadcast. */
export interface PaneMode {
  id: string;
  focused: boolean;
  compact?: boolean;
  onFocus?: () => void;
  onSent?: (text: string) => void;
  /** The board's pane number, first on the bar. */
  leading?: ReactNode;
  /** The board's chips (needs you, broadcast, paired), after the name. */
  chips?: ReactNode;
  /** The board's layout buttons, after a hairline at the end of the bar. */
  trailing?: ReactNode;
  /** The board's rows for the ⋯ menu (open as a page, change contents, zoom). */
  menu?: ReactNode;
  /** Drag-to-swap and the like: spread onto the bar element. */
  barProps?: React.HTMLAttributes<HTMLDivElement>;
  /** The board's verbs for the repo menu: a sibling in this pane, or
   *  beside it (PROPOSALS-2026-10-T §2). */
  team?: TeamVerbs;
}

export function SessionView({ name, pane, subagent }: { name: string; pane?: PaneMode; subagent?: string }) {
  // Its pages live under the project the URL is in (PROPOSALS-2026-12-H).
  const base = useAgentBase(name);
  const projectId = useProjectId();
  const homeless = useHomeless(name);
  const liveGate = useLiveGate();
  const nav = useNavigate();
  const { agents, agentsLoaded, refreshAgents, node: nodeInfo } = useAppData();
  const agent = agents.find((a) => a.name === name);
  useMovedRedirect(name, agentsLoaded && !agent && !pane);

  const [transcript, dispatch] = useReducer(reducer, undefined, emptyTranscript);
  const subPollRef = useRef<number | null>(null);
  const transcriptRef = useRef(transcript);
  transcriptRef.current = transcript;
  useEffect(() => {
    // A subagent's view shows another transcript under the parent's name:
    // it keeps nothing, or the parent's page would open on the subagent's
    // lines (and stay there across reloads).
    if (subagent) return;
    // A page unload skips React's cleanup; save what we have first.
    const onHide = () => {
      if (transcriptRef.current.items.length) persistTranscript(name, transcriptRef.current, true);
    };
    window.addEventListener("pagehide", onHide);
    return () => {
      window.removeEventListener("pagehide", onHide);
      if (transcriptRef.current.items.length) {
        rememberTranscript(name, transcriptRef.current);
        persistTranscript(name, transcriptRef.current);
      }
    };
  }, [name, subagent]);
  const [wsState, setWsState] = useState<WsState>("connecting");
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [loadingEarlier, setLoadingEarlier] = useState(false);
  /** The page of history before what is loaded (v0.49.1 paging). */
  async function loadEarlier() {
    const cursor = transcriptRef.current.earlier;
    if (!cursor || loadingEarlier) return;
    setLoadingEarlier(true);
    try {
      const page = await api.transcriptPage(name, { before: cursor });
      dispatch({ type: "prepend", history: page.items, earlier: page.earlier });
    } catch (e) {
      setActionError(`earlier history: ${errText(e)}`);
    } finally {
      setLoadingEarlier(false);
    }
  }
  const [busy, setBusy] = useState(false);
  const [interrupting, setInterrupting] = useState(false);
  const [lastTurn, setLastTurn] = useState<TurnInfo | null>(null);
  const [exited, setExited] = useState<{ code: number | null } | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  // The composer draft survives leaving the view (PROPOSALS §1): per
  // agent, per browser, cleared on send. One draft per session on this
  // console, wherever the session is shown — the page, a board pane, two
  // panes of one board — not per view (a pane-scoped key used to split
  // it). Views mounted at once follow each other through a window event.
  const draftKey = scoped(`aspen.draft.${name}`);
  const [draft, setDraft] = useState(() => {
    try {
      const own = localStorage.getItem(draftKey);
      if (own) return own;
      // Adopt a draft an older pane-scoped key left behind, then drop it.
      const prefix = `${draftKey}.`;
      for (let i = 0; i < localStorage.length; i++) {
        const k = localStorage.key(i);
        if (k && k.startsWith(prefix)) {
          const v = localStorage.getItem(k) ?? "";
          localStorage.removeItem(k);
          if (v) return v;
        }
      }
      return "";
    } catch {
      return "";
    }
  });
  const draftFromElsewhere = useRef(false);
  useEffect(() => {
    if (draftFromElsewhere.current) {
      draftFromElsewhere.current = false;
      return;
    }
    const t = window.setTimeout(() => {
      try {
        if (draft) localStorage.setItem(draftKey, draft);
        else localStorage.removeItem(draftKey);
      } catch {
        // storage unavailable: the draft just doesn't persist
      }
      window.dispatchEvent(new CustomEvent("aspen:draft", { detail: { key: draftKey, draft } }));
    }, 300);
    return () => window.clearTimeout(t);
  }, [draft, draftKey]);
  useEffect(() => {
    // Another view of this session (a board pane beside the page, two
    // panes of one session) edited the draft: follow it.
    const onDraft = (e: Event) => {
      const d = (e as CustomEvent<{ key: string; draft: string }>).detail;
      if (!d || d.key !== draftKey) return;
      setDraft((cur) => {
        if (cur === d.draft) return cur;
        draftFromElsewhere.current = true;
        return d.draft;
      });
    };
    window.addEventListener("aspen:draft", onDraft);
    return () => window.removeEventListener("aspen:draft", onDraft);
  }, [draftKey]);
  useEffect(() => {
    if (pane?.focused && !touchFirst()) composerRef.current?.focus({ preventScroll: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pane?.focused]);
  // Tool cards the operator opened or closed by hand; auto open/close
  // (the active call) applies only to untouched cards.
  const [pinnedTools, setPinnedTools] = useState<Map<number, boolean>>(() => new Map());
  // Pasted/dropped attachments (PROPOSALS §4): each gets a marker in the
  // text at the caret; the node places the content where the marker is.
  const [attachments, setAttachments] = useState<PendingAttachment[]>([]);
  const attachSeq = useRef(0);
  // Kept with the draft (draftAttachments.ts, v0.51.2): coming back to the
  // session finds the files whose markers the draft still holds. Nothing
  // is saved until the stored ones are read, so an empty start cannot
  // overwrite them.
  const draftNow = useRef(draft);
  draftNow.current = draft;
  const attachLoaded = useRef(false);
  useEffect(() => {
    attachLoaded.current = false;
    setAttachments([]);
    let live = true;
    void loadDraftAttachments(draftKey).then((items) => {
      if (!live) return;
      const keep = stillMarked(items, draftNow.current);
      if (keep.length) {
        const restored: PendingAttachment[] = keep.map((k) => ({
          ...k,
          preview: k.media_type.startsWith("image/") ? URL.createObjectURL(base64Blob(k.data, k.media_type)) : null,
        }));
        setAttachments((cur) => [...restored.filter((r) => !cur.some((c) => c.n === r.n)), ...cur]);
        attachSeq.current = Math.max(attachSeq.current, ...keep.map((k) => k.n));
      }
      attachLoaded.current = true;
    });
    return () => {
      live = false;
    };
  }, [draftKey]);
  useEffect(() => {
    if (!attachLoaded.current) return;
    const t = window.setTimeout(() => {
      void saveDraftAttachments(
        draftKey,
        attachments.map(({ n, name: an, media_type, data, size }) => ({ n, name: an, media_type, data, size })),
      );
    }, 300);
    return () => window.clearTimeout(t);
  }, [attachments, draftKey]);
  const composerRef = useRef<HTMLTextAreaElement | null>(null);
  const ATTACH_MAX = 8 * 1024 * 1024;
  const ATTACH_TOTAL = 24 * 1024 * 1024;
  const attachTotal = attachments.reduce((n, a) => n + a.size, 0);
  const attachOver = attachments.some((a) => a.size > ATTACH_MAX) || attachTotal > ATTACH_TOTAL;
  async function addFiles(files: File[]) {
    if (files.length === 0) return;
    const added: PendingAttachment[] = [];
    for (const f of files) {
      const n = ++attachSeq.current;
      const buf = new Uint8Array(await f.arrayBuffer());
      let bin = "";
      for (let i = 0; i < buf.length; i += 0x8000) bin += String.fromCharCode(...buf.subarray(i, i + 0x8000));
      const name = f.name || (f.type.startsWith("image/") ? `pasted-${n}.${f.type.split("/")[1] ?? "png"}` : `pasted-${n}`);
      added.push({
        n,
        name,
        media_type: f.type || "application/octet-stream",
        data: btoa(bin),
        size: f.size,
        preview: f.type.startsWith("image/") ? URL.createObjectURL(f) : null,
      });
    }
    setAttachments((cur) => [...cur, ...added]);
    // Markers at the caret, in order.
    const el = composerRef.current;
    const markers = added.map((a) => `[attachment ${a.n}: ${a.name}]`).join(" ");
    const start = el?.selectionStart ?? draft.length;
    const end = el?.selectionEnd ?? draft.length;
    const before = draft.slice(0, start);
    const after = draft.slice(end);
    const sep1 = before && !/\s$/.test(before) ? " " : "";
    const sep2 = after && !/^\s/.test(after) ? " " : "";
    const next = `${before}${sep1}${markers}${sep2}${after}`;
    setDraft(next);
    requestAnimationFrame(() => {
      if (el) {
        const pos = (before + sep1 + markers).length;
        el.focus();
        el.setSelectionRange(pos, pos);
      }
    });
  }
  function removeAttachment(n: number) {
    setAttachments((cur) => cur.filter((a) => a.n !== n));
    setDraft((d) => d.replace(new RegExp(`\\s?\\[attachment ${n}: [^\\]]*\\]`), ""));
  }
  // A file copied or dragged from Files (any Aspen console) arrives as a
  // reference: fetch it and attach it like a dropped file
  // (PROPOSALS-2026-10-R.md R-3).
  function attachRef(ref: AspenFileRef) {
    setActionError(null);
    void refToFile(ref, nodeInfo?.node)
      .then((f) => addFiles([f]))
      .catch((err) => setActionError(`attach ${ref.name}: ${errText(err)}`));
  }
  function onComposerPaste(e: React.ClipboardEvent<HTMLTextAreaElement>) {
    const files: File[] = [];
    for (const it of Array.from(e.clipboardData.items)) {
      if (it.kind === "file") {
        const f = it.getAsFile();
        if (f) files.push(f);
      }
    }
    if (files.length) {
      e.preventDefault();
      void addFiles(files);
      return;
    }
    const ref = parseRef(e.clipboardData.getData("text/html"));
    if (ref) {
      e.preventDefault();
      attachRef(ref);
    }
  }
  function onComposerDrop(e: React.DragEvent<HTMLElement>) {
    const files = Array.from(e.dataTransfer.files);
    if (files.length) {
      e.preventDefault();
      void addFiles(files);
      return;
    }
    const ref = parseRef(e.dataTransfer.getData("text/html"));
    if (ref) {
      e.preventDefault();
      attachRef(ref);
    }
  }
  const [reloading, setReloading] = useState(false);
  const [reloadNote, setReloadNote] = useState<string | null>(null);
  const [confirmStop, setConfirmStop] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [reviving, setReviving] = useState(false);

  // Liveness truth comes from the polled roster, not just the WS `exited`
  // event — a page that loads (or reconnects) after the process died would
  // otherwise never learn it and strand the operator with dead controls.
  // The roster also clears the banner when the session is revived from
  // another surface. Remote agents count too: a remote row is present only
  // while its node's link is up (rosters vanish with the link), so
  // `live=false` on one means "not running there", and revive proxies to
  // that node. Before this, a down remote agent showed "reconnecting"
  // forever with no way to start it (seen live from the mac).
  useEffect(() => {
    if (!agentsLoaded || !agent) return;
    if (!agent.live) {
      // While a revive is in flight the roster lags a beat; don't flash
      // the banner back over it.
      if (reviving) return;
      setExited((x) => x ?? { code: null });
      setBusy(false);
      setInterrupting(false);
    } else {
      setExited(null);
    }
  }, [agentsLoaded, agent, reviving]);

  // --- interactive extras state ---
  const [runtime, setRuntime] = useState<RuntimeInfo | null>(null);
  const [ctx, setCtx] = useState<ContextSummary | null>(null);
  const [ctxOpen, setCtxOpen] = useState(false);
  const [renderMode, setRenderMode] = useState<RenderMode>(loadRenderMode);
  const [queue, setQueue] = useQueue(name, agent?.summary?.queued);
  const [showTimes, setShowTimes] = useState<boolean>(loadShowTimes);
  const [modelValue, setModelValue] = useState("default");
  const [modeValue, setModeValue] = useState("default");
  // Signals that open the header menus from elsewhere (the status line,
  // `/mcp` in the composer); each increment opens once.
  const [mcpSignal, setMcpSignal] = useState(0);
  // The spawn note (how this process started) is dismissable; the
  // dismissal is remembered per session and note in this browser.
  const noteKey = scoped(`aspen.note.${name}`);
  const [noteDismissed, setNoteDismissed] = useState(false);
  useEffect(() => {
    try {
      setNoteDismissed(!!agent?.spawn_note && localStorage.getItem(noteKey) === agent.spawn_note);
    } catch {
      setNoteDismissed(false);
    }
  }, [agent?.spawn_note, noteKey]);
  function dismissNote() {
    setNoteDismissed(true);
    try {
      if (agent?.spawn_note) localStorage.setItem(noteKey, agent.spawn_note);
    } catch {
      // per-viewer convenience only
    }
  }
  const [activitySignal, setActivitySignal] = useState(0);
  // The other panels, opened from the palette or the composer.
  const [pluginsSignal, setPluginsSignal] = useState(0);
  const [boardSignal, setBoardSignal] = useState(0);
  const [artifactsSignal, setArtifactsSignal] = useState(0);
  useEffect(() => {
    if (!artifactsSignal) return;
    setArtifactsAt(panelAnchor(null, 640));
    setArtifactsOpen(true);
    void loadArtifacts();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [artifactsSignal]);
  const [ctlNote, setCtlNote] = useState<string | null>(null);
  const [signIn, setSignIn] = useState(false);
  const openSignIn = useCallback(() => setSignIn(true), []);
  const isClaude = !subagent && (agent?.harness ?? "claude") === "claude";
  const agentWhere = useNodeName(agent?.remote ? agent.node : null);
  const [ctlError, setCtlError] = useState<string | null>(null);
  // The ⋯ menu (PROPOSALS-2026-09-G.md): the controls, folded.
  const [menuOpen, setMenuOpen] = useState(false);
  const [menuAt, setMenuAt] = useState<{ top: number; left: number; right: number } | null>(null);
  const menuBtnRef = useRef<HTMLButtonElement | null>(null);
  const closeMenu = useCallback(() => setMenuOpen(false), []);
  function openMenu() {
    const r = menuBtnRef.current?.getBoundingClientRect();
    if (r) setMenuAt({ top: r.bottom + 4, left: r.left, right: Math.max(8, window.innerWidth - r.right) });
    setMenuOpen((o) => !o);
  }
  const [statusNote, setStatusNote] = useState<string | null>(null);
  const [localLastTool, setLocalLastTool] = useState<string | null>(null);
  const [nowTick, setNowTick] = useState(() => Date.now());
  const [titleEditing, setTitleEditing] = useState(false);
  const [repoMenu, setRepoMenu] = useState(false);
  const [titleDraft, setTitleDraft] = useState("");
  const [titleOverride, setTitleOverride] = useState<string | null | undefined>(undefined);
  const [charterOpen, setCharterOpen] = useState(false);
  // Branching: the agent name points at a head; branch-here leaves a
  // bookmark and forks; the history drawer lists lineage + bookmarks.
  const [historyOpen, setHistoryOpen] = useState(false);
  // Artifacts: files this session wrote/edited/read (PROPOSALS §3).
  const [artifactsOpen, setArtifactsOpen] = useState(false);
  // Move / copy to another node (PROPOSALS §5).
  const [moveOpen, setMoveOpen] = useState(false);
  const [moveRepoOpen, setMoveRepoOpen] = useState(false);
  const [forgetOpen, setForgetOpen] = useState(false);
  const [moveMode, setMoveMode] = useState<"move" | "copy">("move");
  const [moveTo, setMoveTo] = useState("");
  const [moveRepo, setMoveRepo] = useState("");
  const [moveBusy, setMoveBusy] = useState(false);
  const [moveErr, setMoveErr] = useState<string | null>(null);
  const [nodes, setNodes] = useState<{ node: string; up: boolean; me: boolean }[]>([]);
  async function loadNodes(preferMe = false) {
    try {
      const m = await api.mesh();
      const mine = m.node ?? "";
      const list = [{ node: mine, up: true, me: true }, ...(m.peers ?? []).map((p) => ({ node: p.node, up: !!p.link_up, me: false }))];
      setNodes(list);
      const home = agent?.node ?? name.split("@")[2] ?? mine;
      if (preferMe && home !== mine) {
        setMoveTo(mine);
        return;
      }
      const first = list.find((n) => n.node !== home && n.up);
      if (first) setMoveTo(first.node);
    } catch {
      setNodes([]);
    }
  }
  // Preflight (MIGRATION.md): what the move would carry and whether the
  // target can take it, fetched whenever the dialog's target changes.
  const [preflight, setPreflight] = useState<MovePreflight | null>(null);
  useEffect(() => {
    if (!moveOpen || !moveTo) {
      setPreflight(null);
      return;
    }
    let live = true;
    setPreflight(null);
    api
      .movePreflight(name, moveTo)
      .then((p) => live && setPreflight(p))
      .catch((e) => live && setPreflight({ source_up: true, blockers: [e instanceof Error ? e.message : "preflight failed"] }));
    return () => {
      live = false;
    };
  }, [moveOpen, moveTo, name]);
  // "bring here" from Now (or a link) opens the dialog aimed at this node.
  const [searchParams, setSearchParams] = useSearchParams();
  useEffect(() => {
    if (searchParams.get("bring") === null || subagent) return;
    setMoveMode("move");
    setMoveErr(null);
    setMoveOpen(true);
    void loadNodes(true);
    setSearchParams({}, { replace: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [searchParams, subagent]);
  // A replica held here of a remote session whose home is down
  // (REPLICATION.md): the transcript endpoint serves it; this tells the
  // page to say so and to offer starting from it.
  const [replica, setReplica] = useState<{ replica: ReplicaInfo | null; home_up: boolean } | null>(null);
  // A remote address has a node segment (`bare@repo@node`); the agent row
  // itself vanishes from the fleet list while its node is down, so the
  // check keys off the name.
  const remoteName = name.split("@").length >= 3;
  useEffect(() => {
    if (!remoteName || subagent) {
      setReplica(null);
      return;
    }
    let live = true;
    const load = () => api.agentReplica(name).then((r) => live && setReplica(r)).catch(() => {});
    void load();
    const t = window.setInterval(load, 10000);
    return () => {
      live = false;
      window.clearInterval(t);
    };
  }, [name, remoteName, subagent]);
  const replicaShown = !!(replica && !replica.home_up && replica.replica);

  async function doMove() {
    if (!moveTo) return;
    setMoveBusy(true);
    setMoveErr(null);
    try {
      const r = await api.moveAgent(name, { to: moveTo, mode: moveMode, repo: moveRepo.trim() || undefined, from_replica: replicaShown || undefined });
      setMoveOpen(false);
      const target = r.node === (nodes.find((n) => n.me)?.node ?? "") ? r.name : `${r.name}@${r.node}`;
      setCtlNote(`${moveMode === "copy" ? "copied" : "moved"} to ${r.node} · ${r.files} files · ${Math.round(r.bytes / 1024)} KB${r.notes.length ? ` · ${r.notes.length} note(s)` : ""}`);
      // A copy joins this agent's project (a move keeps its place there:
      // the node re-addresses it).
      if (moveMode === "copy") await joinProjectOf(name, target);
      void refreshAgents();
      nav(agentPath(target, projectId));
    } catch (e) {
      setMoveErr(errText(e));
    } finally {
      setMoveBusy(false);
    }
  }
  const [artifacts, setArtifacts] = useState<Artifact[] | null>(null);
  const [artifactsAt, setArtifactsAt] = useState<{ top: number; left: number }>({ top: 0, left: 0 });
  useEffect(() => {
    if (!artifactsOpen) return;
    const close = (e: MouseEvent) => {
      const t = e.target as HTMLElement | null;
      if (t && t.closest(".artifacts-menu, .artifacts-wrap")) return;
      setArtifactsOpen(false);
    };
    const esc = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") setArtifactsOpen(false);
    };
    document.addEventListener("mousedown", close);
    document.addEventListener("keydown", esc);
    return () => {
      document.removeEventListener("mousedown", close);
      document.removeEventListener("keydown", esc);
    };
  }, [artifactsOpen]);
  async function loadArtifacts() {
    try {
      setArtifacts(await api.artifacts(name));
    } catch {
      setArtifacts([]);
    }
  }
  const [, setHistory] = useState<BookmarksInfo | null>(null);
  // One drawer under the bar at a time: opening the charter closes
  // history and the other way round.
  useEffect(() => {
    if (charterOpen) setHistoryOpen(false);
  }, [charterOpen]);
  useEffect(() => {
    if (historyOpen) setCharterOpen(false);
  }, [historyOpen]);
  const [branching, setBranching] = useState(false);
  // The branch card (PROPOSALS-2026-09-J §4.2): open with a preselected
  // choice; null = closed. `undoable` = a move branch that has not taken a
  // turn yet, which the confirmation can undo in place.
  const [branchCard, setBranchCard] = useState<{ choice: BranchChoice; name?: string; label?: string } | null>(null);
  const [branchAt, setBranchAt] = useState<{ top: number; left: number }>({ top: 52, left: 8 });
  const [undoable, setUndoable] = useState(false);
  const [renaming, setRenaming] = useState<string | null>(null);
  async function renameTo(to: string) {
    const t = to.trim();
    if (!t) return;
    setActionError(null);
    try {
      const r = await api.rename(name, t);
      setRenaming(null);
      refreshAgents();
      nav(agentPath(r.name, projectId));
    } catch (e) {
      setActionError(`rename: ${errText(e)}`);
    }
  }
  const branchBtnRef = useRef<HTMLButtonElement | null>(null);
  function openBranchCard(card: { choice: BranchChoice; name?: string; label?: string }, from?: HTMLElement | null) {
    setBranchAt(panelAnchor(from ?? branchBtnRef.current, 440));
    setBranchCard(card);
  }
  const [charterDraft, setCharterDraft] = useState<string | null>(null);
  const [charterSaving, setCharterSaving] = useState(false);
  const [charterOverride, setCharterOverride] = useState<string | null | undefined>(undefined);
  const [acDismissed, setAcDismissed] = useState(false);
  const [acIdx, setAcIdx] = useState(0);
  const busyLocalStartRef = useRef<number | null>(null);
  const ctlTimerRef = useRef<number | undefined>(undefined);

  function flashCtlNote(msg: string) {
    setCtlError(null);
    setCtlNote(msg);
    if (ctlTimerRef.current !== undefined) window.clearTimeout(ctlTimerRef.current);
    ctlTimerRef.current = window.setTimeout(() => setCtlNote(null), 4000);
  }

  async function fetchContext() {
    // Only called at turn end or when idle — never mid-turn (docs §9).
    try {
      const payload = await api.contextUsage(name);
      setCtx(summarizeContext(payload));
    } catch {
      setCtx(null); // hide gracefully
    }
  }

  // What it's set to can change elsewhere: Mesh → Agents, or another console.
  const keptModel = useRef<string | null>(null);
  const setup = agent?.setup;
  useEffect(() => {
    const now = setup?.model ?? null;
    if (now) setModelValue(now);
    else if (keptModel.current) setModelValue("default");
    keptModel.current = now;
  }, [setup?.model]);
  useEffect(() => {
    if (setup?.mode) setModeValue(setup.mode);
  }, [setup?.mode]);

  async function loadRuntime() {
    try {
      const rt = await api.runtime(name);
      setRuntime(rt);
      const inv = rt.inventory;
      const m = inv?.["model"];
      // The model kept for it, when the node says one (setup.rs).
      if (keptModel.current) setModelValue(keptModel.current);
      else if (typeof m === "string" && m) setModelValue(m);
      const pm = inv?.["permissionMode"] ?? inv?.["permission_mode"] ?? rt.runtime?.mode;
      if (typeof pm === "string" && pm) setModeValue(pm);
    } catch {
      setRuntime(null); // autocomplete/model list degrade gracefully
    }
  }

  useEffect(() => {
    void loadRuntime();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [name]);

  // A session opened while stopped has no runtime to ask; when it comes up
  // (revived here, from the rail, or by another console) ask again — the
  // model list, commands and mode come from the running harness. Without
  // this a pane opened on a stopped session kept an empty model menu after
  // the session was started (2026-10-02).
  const liveNow = !!agent?.live;
  const wasLiveRef = useRef(liveNow);
  useEffect(() => {
    if (liveNow && !wasLiveRef.current) {
      // The harness answers its model list a moment after it starts.
      const t1 = window.setTimeout(() => void loadRuntime(), 1500);
      const t2 = window.setTimeout(() => void loadRuntime(), 6000);
      wasLiveRef.current = liveNow;
      return () => {
        window.clearTimeout(t1);
        window.clearTimeout(t2);
      };
    }
    wasLiveRef.current = liveNow;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [liveNow]);

  // Context on mount, but only once the agent is known idle (never mid-turn).
  // Opened mid-turn, the page starts busy: the composer locks and the
  // active tool card opens, exactly as if the turn had begun on screen;
  // `turn_ended` on the socket unlocks it as usual.
  const ctxSeededRef = useRef(false);
  const agentRef = useRef(agent);
  agentRef.current = agent;
  const busyRef = useRef(busy);
  busyRef.current = busy;
  /** When the socket last carried this session's own activity. */
  const lastActivityRef = useRef(0);
  // The node's turn state, all along (not only at load): busy there is busy
  // here, however the turn began; idle there clears a busy that the socket
  // never ended (a turn_ended lost to a reconnect), once nothing has
  // streamed for a while, so a send from this page is never undercut by a
  // roster a poll behind.
  const turnState = agent?.live ? agent.turn_state : null;
  useEffect(() => {
    if (!ctxSeededRef.current) return;
    if (turnState === "busy" && !busyRef.current) {
      setBusy(true);
      if (busyLocalStartRef.current === null) busyLocalStartRef.current = Date.now();
      setNowTick(Date.now());
    } else if (turnState === "idle" && busyRef.current) {
      const quiet = Date.now() - Math.max(lastActivityRef.current, busyLocalStartRef.current ?? 0);
      if (quiet > 10000) {
        setBusy(false);
        busyLocalStartRef.current = null;
        dispatch({ type: "settle_tools" });
      }
    }
  }, [turnState]);
  useEffect(() => {
    if (ctxSeededRef.current || !agent) return;
    ctxSeededRef.current = true;
    if (agent.turn_state === "busy" && agent.live) {
      setBusy(true);
      if (busyLocalStartRef.current === null) busyLocalStartRef.current = Date.now();
      setNowTick(Date.now());
    } else {
      dispatch({ type: "settle_tools" });
    }
    if (agent.turn_state !== "busy") void fetchContext();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agent]);

  // Event handling (transcript + session meta) behind a ref so the WS
  // callbacks always see the latest closure.
  const handleEventRef = useRef<(ev: SessionEvent) => void>(() => {});
  useEffect(() => {
    handleEventRef.current = (ev: SessionEvent) => {
      dispatch({ type: "event", ev });
      // A turn this page did not start (a bus message from another agent,
      // another console, a queued delivery) still streams here: the first
      // sign of it marks the page busy. Before, only a send from this page
      // did, and the status line read "last turn: success" while the
      // transcript filled with a running turn (2026-10-07).
      if (
        (ev.kind === "text_delta" || ev.kind === "assistant_message" || ev.kind === "tool_use" || ev.kind === "permission_asked") &&
        !("parent_tool_use_id" in ev && ev.parent_tool_use_id)
      ) {
        lastActivityRef.current = Date.now();
        if (!busyRef.current) {
          setBusy(true);
          if (busyLocalStartRef.current === null) busyLocalStartRef.current = Date.now();
          setNowTick(Date.now());
        }
      }
      switch (ev.kind) {
        case "turn_ended":
          // §5.3: `turn_ended` is the single unlock signal for the composer.
          setBusy(false);
          // The state after this event is the one worth keeping across
          // page loads (the reducer has applied it by the next tick).
          window.setTimeout(() => persistTranscript(name, transcriptRef.current), 0);
          setInterrupting(false);
          setStatusNote(null);
          busyLocalStartRef.current = null;
          setLastTurn({
            subtype: typeof ev.subtype === "string" ? ev.subtype : "success",
            costUsd: typeof ev.total_cost_usd === "number" ? ev.total_cost_usd : null,
            durationMs: typeof ev.duration_ms === "number" ? ev.duration_ms : null,
          });
          void fetchContext();
          break;
        case "exited":
          setExited({ code: ev.code ?? null });
          setBusy(false);
          setInterrupting(false);
          setStatusNote(null);
          break;
        case "tool_use": {
          // A subagent's call (parent set) is not this session's last tool.
          if (ev.parent_tool_use_id) break;
          const tn = toolUseNameOf(ev);
          if (tn) setLocalLastTool(tn);
          setStatusNote(null);
          break;
        }
        case "text_delta":
        case "assistant_message":
          setStatusNote(null);
          break;
        case "status": {
          const note = statusNoteOf(ev.raw);
          if (note !== null) setStatusNote(note);
          const mode = statusModeOf(ev.raw);
          if (mode) setModeValue(mode);
          break;
        }
        default:
          break;
      }
    };
  });

  // History first, then live WS with reconnect + backoff.
  useEffect(() => {
    let disposed = false;
    let closeEvents: (() => void) | null = null;
    let timer: number | undefined;
    let attempt = 0;
    let openedAt = 0;

    function connect() {
      if (disposed) return;
      closeEvents = openSessionEvents(name, {
        onOpen: () => {
          if (disposed) return;
          // The backoff resets only once a socket has held (onClose): a
          // stopped agent on a peer accepts the socket and drops it at once,
          // and resetting here reconnected — and refetched — every second.
          openedAt = Date.now();
          setWsState("open");
          // Whatever happened while the socket was down never streamed
          // here: on a reconnect, fetch what follows the newest user line
          // this page has and merge it, so the transcript has no gap until
          // a reload (the 2026-10 quality pass). This page's own unsent
          // bubbles are kept. (The first open follows the history read.)
          if (openedOnce) void catchUp();
          openedOnce = true;
        },
        onMessage: (data) => {
          if (disposed) return;
          const ev = parseSessionEvent(data);
          if (ev) handleEventRef.current(ev);
        },
        onClose: () => {
          if (disposed) return;
          setWsState("reconnecting");
          if (openedAt && Date.now() - openedAt > 10000) attempt = 0;
          openedAt = 0;
          attempt += 1;
          const delay = Math.min(15000, 1000 * 2 ** Math.min(attempt - 1, 4));
          timer = window.setTimeout(connect, delay);
        },
      });
    }

    let openedOnce = false;
    async function catchUp() {
      const cur = transcriptRef.current;
      const head = transcriptHead(cur);
      if (!head) return;
      try {
        const delta = await api.transcriptPage(name, { after: head });
        if (disposed || !delta.after_found || delta.items.length === 0) return;
        const now = transcriptRef.current;
        if (transcriptHead(now) !== head) return; // moved on meanwhile
        // Nothing new since the head: leave the page as it is.
        const shown = new Set(now.items.map(uuidOf).filter(Boolean));
        if (delta.items.every((x) => typeof x.uuid === "string" && shown.has(x.uuid))) return;
        const merged = mergeAfter(now, head, delta.items);
        const unsent = now.items.filter((it) => it.kind === "user" && it.localKey && !it.uuid);
        const known = new Set(merged.items.map((it) => it.id));
        dispatch({
          type: "seed",
          state: { ...merged, items: [...merged.items, ...unsent.filter((it) => !known.has(it.id))] },
        });
      } catch {
        // the live stream carries on; a reload fetches the rest
      }
    }

    async function start() {
      if (subagent) {
        // Read-only view of a subagent's transcript: no socket, no cache;
        // re-read every 3s while the page is open (the file grows while
        // the agent runs). connect() is never reached.
        const poll = async () => {
          try {
            const items = await api.subagent(name, subagent);
            if (disposed) return;
            dispatch({ type: "seed", state: settleTools(seedFromHistory(items)) });
          } catch (e) {
            if (!disposed) setActionError(`subagent: ${errText(e)}`);
          }
        };
        await poll();
        if (!disposed) subPollRef.current = window.setInterval(() => void poll(), 3000);
        return;
      }
      try {
        // A cached state shows at once; only the tail after its last user
        // line is fetched (the whole history if that line is gone).
        const cached = cachedTranscript(name) ?? (await loadPersistedTranscript(name));
        if (disposed) return;
        const head = cached ? transcriptHead(cached) : null;
        if (cached) dispatch({ type: "seed", state: cached });
        // Whatever was fetched is persisted at once — the moment we have
        // it, not at teardown, which a hard reload may skip.
        // History comes a page at a time (the newest ~8 MB): a long
        // session sent whole outgrew the relay's reply cap (v0.49.1).
        if (cached && head) {
          const delta = await api.transcriptPage(name, { after: head });
          if (disposed) return;
          const merged = delta.after_found
            ? mergeAfter(cached, head, delta.items)
            : { ...seedFromHistory(delta.items), earlier: delta.earlier };
          dispatch({ type: "seed", state: merged });
          if (delta.items.length || !delta.after_found) persistTranscript(name, merged);
        } else {
          const page = await api.transcriptPage(name);
          if (disposed) return;
          const seeded = { ...seedFromHistory(page.items), earlier: page.earlier };
          dispatch({ type: "seed", state: seeded });
          persistTranscript(name, seeded);
        }
        // History that ends mid-call shows the call running only while
        // the agent really is busy.
        const a = agentRef.current;
        if (a && !(a.live && a.turn_state === "busy")) dispatch({ type: "settle_tools" });
        // Prompts raised before this page connected are still waiting on
        // the node; the socket only carries new ones.
        try {
          const needs = await api.needs();
          const mine = needs.prompts.filter((p) => p.agent === name);
          if (mine.length) dispatch({ type: "open_prompts", prompts: mine });
        } catch {
          // needs unavailable: prompts appear when the next one is raised
        }
        setHistoryError(null);
      } catch (e) {
        if (disposed) return;
        setHistoryError(errText(e));
      }
      connect();
    }

    void start();
    return () => {
      disposed = true;
      if (subPollRef.current) window.clearInterval(subPollRef.current);
      if (timer !== undefined) window.clearTimeout(timer);
      closeEvents?.();
    };
  }, [name]);

  // Working-seconds tick while busy.
  useEffect(() => {
    if (!busy) return;
    const t = window.setInterval(() => setNowTick(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [busy]);

  // Auto-scroll: stick to the bottom unless the operator scrolled away.
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const stickRef = useRef(true);
  // Scroll the transcript pane alone: scrollIntoView would also scroll
  // the stage and push the header off the top.
  const scrollTranscriptTo = (el: Element, align: "start" | "center") => {
    const pane = scrollRef.current;
    if (!pane) return;
    const delta = el.getBoundingClientRect().top - pane.getBoundingClientRect().top;
    const offset = align === "center" ? pane.clientHeight / 2 - (el as HTMLElement).offsetHeight / 2 : 8;
    pane.scrollTop += delta - offset;
    stickRef.current = false;
  };
  // "Since you last looked" (catchUp.tsx): the marker this browser left
  // for this session, captured when the page opens and again whenever it
  // comes back into view; the bar is derived from it and the items.
  const [seen, setSeen] = useState<SeenMarker | null>(() => (subagent ? null : readMarker(name)));
  const seenName = useRef(name);
  useEffect(() => {
    if (seenName.current !== name) {
      seenName.current = name;
      setSeen(subagent ? null : readMarker(name));
    }
  }, [name, subagent]);
  // Where the eyes are: written while the page is in view. Frozen while
  // hidden, so what happened meanwhile is what the bar sums up on return.
  useEffect(() => {
    if (subagent || transcript.items.length === 0 || document.visibilityState !== "visible") return;
    writeMarker(name, transcript.items);
  }, [name, subagent, transcript.items]);
  useEffect(() => {
    if (subagent) return;
    const onVis = () => {
      if (document.visibilityState === "visible") {
        const m = readMarker(name);
        if (m && Date.now() - m.at >= AWAY_SECS * 1000) setSeen(m);
        if (transcript.items.length) writeMarker(name, transcript.items);
      }
    };
    document.addEventListener("visibilitychange", onVis);
    return () => document.removeEventListener("visibilitychange", onVis);
  }, [name, subagent, transcript.items]);
  // A recap on demand (the ⋯ menu): the bar opens from "now" — nothing
  // new, no time away — and asks at once. The system's own bar (time
  // away, unseen items) is untouched by this.
  const [recapForced, setRecapForced] = useState<SeenMarker | null>(null);
  const [recapSignal, setRecapSignal] = useState(0);
  // Capabilities ride the agent JSON only for a session local to the node
  // the console talks to; for one on another node they come with the
  // runtime info (proxied), and failing that from what this node knows
  // of the harness. Without this the menu's recap and the bar's recap
  // button both vanished for every remote session.
  const recapCapable =
    agent?.capabilities?.recap ??
    runtime?.capabilities?.recap ??
    nodeInfo?.harnesses?.find((h) => h.name === agent?.harness)?.capabilities?.recap ??
    false;
  const canRecap = recapCapable === true && agent?.live === true;
  function recapNow() {
    if (transcript.items.length === 0) return;
    // The bar is not showing (dismissed, or nothing new and not long
    // away): open it from "now".
    if (!catchUp) setRecapForced(markerOf(transcript.items));
    setRecapSignal((n) => n + 1);
  }
  const catchUp = useMemo(() => {
    if (subagent || transcript.items.length === 0) return null;
    if (seen) {
      const cu = computeCatchUp(transcript.items, seen);
      if (cu && (cu.unseen > 0 || cu.awaySecs >= AWAY_SECS)) return cu;
    }
    return recapForced ? computeCatchUp(transcript.items, recapForced) : null;
  }, [seen, recapForced, subagent, transcript.items]);
  // A search hit (`?at=<uuid>`): show everything and scroll to the line.
  const atParam = new URLSearchParams(window.location.search).get("at");
  useEffect(() => {
    if (!atParam || transcript.items.length === 0) return;
    setShowEarlier(Infinity);
    const t = window.setTimeout(() => {
      const el = scrollRef.current?.querySelector(`[data-uuid="${CSS.escape(atParam)}"]`);
      if (el) {
        scrollTranscriptTo(el, "center");
        el.classList.add("flash");
        window.setTimeout(() => el.classList.remove("flash"), 2400);
      }
    }, 80);
    return () => window.clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [atParam, transcript.items.length > 0]);
  useEffect(() => {
    const el = scrollRef.current;
    if (el && stickRef.current) el.scrollTop = el.scrollHeight;
  }, [transcript.items]);

  /** Queue the draft on the node for the agent's next turn (F3). */
  async function queueDraft() {
    const text = draft.trim();
    if (!text || exited) return;
    if (attachments.length > 0) {
      setActionError("a queued message can't carry attachments; send it now instead");
      return;
    }
    try {
      const r = await api.queueAct(name, { action: "add", text });
      setQueue(r.queue);
      setDraft("");
    } catch (e) {
      setActionError(`queue: ${errText(e)}`);
    }
  }

  /** Send the draft, or `fixed` text (a button's message: the draft and
   *  attachments stay as they are). */
  async function send(fixed?: string) {
    setSeen(null);
    setRecapForced(null);
    const text = (fixed ?? draft).trim();
    if (!text || exited) return;
    if (fixed !== undefined) return sendText(text, []);
    // TUI-local commands the console has a surface for open it instead
    // of going to a harness that cannot run them (PROPOSALS-MCP.md §3.3).
    if (/^\/mcp(\s|$)/.test(text)) {
      setDraft("");
      setMcpSignal((n) => n + 1);
      return;
    }
    if (/^\/(tasks|bashes|monitors|activity)(\s|$)/.test(text)) {
      setDraft("");
      setActivitySignal((n) => n + 1);
      return;
    }
    // Console surfaces with a name of their own (SESSION_BAR.md §3).
    if (/^\/plugins?(\s|$)/.test(text)) {
      setDraft("");
      setPluginsSignal((n) => n + 1);
      return;
    }
    if (/^\/artifacts?(\s|$)/.test(text)) {
      setDraft("");
      setArtifactsSignal((n) => n + 1);
      return;
    }
    // Claude takes neither in a session Aspen runs (w-6204).
    if (/^\/login\s*$/.test(text) && isClaude) {
      setDraft("");
      setSignIn(true);
      return;
    }
    if (/^\/logout\s*$/.test(text) && isClaude) {
      setDraft("");
      setCtlNote(`Signing out would stop every Claude agent on ${agentWhere}. To do it, run "claude auth logout" on that machine.`);
      return;
    }
    if (/^\/recap(\s|$)/.test(text) && canRecap) {
      setDraft("");
      recapNow();
      return;
    }
    // Aspen-level command, handled here, never sent: `/branch` or `/fork`
    // opens the card with move preselected; `/branch <name>` (or
    // `/branch as <name>`) with "start a new agent" preselected and the
    // name filled; a trailing `now` skips the card.
    if (/^\/(branch|fork)(\s|$)/.test(text)) {
      setDraft("");
      const rest = text.replace(/^\/(branch|fork)\s*/, "").trim();
      const m = /^(?:as\s+)?@?([A-Za-z0-9_-]+)?\s*(now)?$/.exec(rest);
      const asName = m?.[1] && m[1] !== "now" ? m[1] : undefined;
      const now = !!m?.[2] || m?.[1] === "now";
      if (now) {
        await branchHere(asName ? "new" : "move", { name: asName ?? "", label: "" });
      } else if (asName) {
        openBranchCard({ choice: "new", name: asName });
      } else {
        openBranchCard({ choice: "move" });
      }
      return;
    }
    if (attachOver) {
      setActionError("an attachment is over the size cap (8 MB each, 24 MB per message)");
      return;
    }
    setDraft("");
    const sent = attachments;
    setAttachments([]);
    return sendText(text, sent);
  }

  async function sendText(text: string, withAttachments: typeof attachments) {
    const localKey = crypto.randomUUID();
    const outgoing: OutgoingAttachment[] = withAttachments.map(({ n, name: an, media_type, data }) => ({ n, name: an, media_type, data }));
    const images: HistoryImage[] = withAttachments
      .filter((a) => a.media_type.startsWith("image/"))
      .map((a) => ({ media_type: a.media_type, data: a.data }));
    dispatch({ type: "local_send", text, localKey, images });
    setBusy(true);
    busyLocalStartRef.current = Date.now();
    setNowTick(Date.now());
    setActionError(null);
    try {
      const res = await api.sendMessage(name, text, outgoing);
      if (res.queued) {
        // Not lost: it rides the bus until the node's link returns. (It
        // showed as "send failed — not delivered"; the 2026-10 quality pass.)
        dispatch({ type: "send_queued", localKey });
        setBusy(false);
        busyLocalStartRef.current = null;
        setCtlNote(res.note ?? "queued — sent when the node is reachable again");
        return;
      }
      dispatch({ type: "sent", localKey, uuid: res.uuid ?? localKey });
      pane?.onSent?.(text);
    } catch (e) {
      dispatch({ type: "send_failed", localKey });
      setBusy(false);
      busyLocalStartRef.current = null;
      setActionError(`send: ${errText(e)}`);
    }
  }

  async function loadHistory() {
    try {
      setHistory(await api.bookmarks(name));
    } catch (e) {
      setActionError(`history: ${errText(e)}`);
    }
  }

  /// Branch here. Move: this name continues on the fork and this point is
  /// kept as an earlier transcript (the head moves at the first turn on
  /// the branch; until then the branch can be undone in place). New: the
  /// fork starts as a new agent, this one keeps its transcript; we open it.
  async function branchHere(choice: BranchChoice, opts: { name: string; label: string }) {
    if (branching) return;
    setBranching(true);
    setActionError(null);
    try {
      const asName = choice === "new" ? opts.name.trim() : undefined;
      const res = await api.branch(name, opts.label.trim() || undefined, undefined, asName);
      setBranchCard(null);
      if (asName) {
        setCtlNote(`started @${res.name.split("@")[0]} on a branch of this transcript — @${bareName} is unchanged`);
        await joinProjectOf(name, res.name);
        refreshAgents();
        nav(agentPath(res.name, projectId));
        return;
      }
      setCtlNote(`@${bareName} is now on the branch — this point is kept as an earlier transcript${opts.label.trim() ? ` (“${opts.label.trim()}”)` : ""}`);
      setUndoable(true);
      await loadHistory();
    } catch (e) {
      setActionError(`branch: ${errText(e)}`);
    } finally {
      setBranching(false);
    }
  }

  /// Undo a move branch before its first turn: the name goes back onto its
  /// transcript in place and the earlier point it left is removed.
  async function undoBranch() {
    setActionError(null);
    try {
      await api.undoBranch(name);
      setUndoable(false);
      setCtlNote(`undone — @${bareName} is back on its transcript`);
      await loadHistory();
      refreshAgents();
    } catch (e) {
      setActionError(`undo: ${errText(e)}`);
    }
  }
  const bareName = name.split("@")[0];
  const takenNames = agents
    .filter((a) => a.channel === agent?.channel && a.node === agent?.node && a.name !== name)
    .map((a) => a.name.split("@")[0]);

  async function interrupt() {
    setInterrupting(true);
    setActionError(null);
    try {
      await api.interrupt(name);
      // Stay "busy" until the error-flavored turn_ended lands. §5.4
    } catch (e) {
      setInterrupting(false);
      setActionError(`interrupt: ${errText(e)}`);
    }
  }

  useHotkeys("session", [
    {
      key: "alt+r",
      description: "the agents in this repo",
      when: () => !!agent,
      handler: () => setRepoMenu((x) => !x),
    },
    {
      key: "i",
      description: "interrupt the running turn",
      when: () => busy && !interrupting,
      handler: () => void interrupt(),
    },
    {
      key: "x",
      description: "stop this agent (asks to confirm)",
      when: () => exited === null,
      handler: () => setConfirmStop(true),
    },
    { key: "Enter", description: "send (Shift+Enter for a newline)" },
    { key: "/", description: "slash-command autocomplete in the composer" },
    { key: "@", description: "pick an agent, a person or (with #) a channel to address" },
    { key: "%", description: "pick one of the project's work items to refer to" },
    { key: "^", description: "pick a file in the agent's repo to refer to" },
  ]);

  async function stopSession() {
    setStopping(true);
    setActionError(null);
    try {
      await api.deleteAgent(name);
      // The exited banner arrives via the WS `exited` event; the process
      // takes the clean shutdown ladder.
    } catch (e) {
      setActionError(`stop: ${errText(e)}`);
    } finally {
      setStopping(false);
      setConfirmStop(false);
    }
  }

  const [restarting, setRestarting] = useState(false);
  /** Stop and revive in place: same session id, new process, new plugin set. */
  async function restartForPlugins() {
    setRestarting(true);
    setActionError(null);
    try {
      await api.deleteAgent(name);
      await new Promise((r) => window.setTimeout(r, 800));
      await api.revive(name, "in_place");
      void refreshAgents();
    } catch (e) {
      setActionError(`restart: ${errText(e)}`);
    } finally {
      setRestarting(false);
    }
  }

  async function reviveSession() {
    setReviving(true);
    setActionError(null);
    try {
      // The live-elsewhere gate (409) puts fork / resume-anyway to the
      // operator here, exactly as a start would; cancel leaves it down.
      if ((await liveGate.guard((c) => api.revive(name, c))) === null) return;
      // Same session id resumes; the WS reconnect loop picks the live
      // session back up and history is already on screen.
      setExited(null);
      setBusy(false);
      void refreshAgents();
    } catch (e) {
      setActionError(`resume: ${errText(e)}`);
    } finally {
      setReviving(false);
    }
  }

  /** Full refetch of the transcript from the node (the ⋯ menu): drops the
   *  browser's cached copy — memory and IndexedDB — and seeds from the
   *  whole history, instead of the usual tail-after-head delta. For when
   *  the cached copy and the node disagree. */
  const [reloadingTranscript, setReloadingTranscript] = useState(false);
  async function reloadTranscript() {
    if (reloadingTranscript) return;
    setReloadingTranscript(true);
    setCtlNote("reloading transcript…");
    try {
      await forgetTranscript(name);
      const page = await api.transcriptPage(name);
      const seeded = { ...settleTools(seedFromHistory(page.items)), earlier: page.earlier };
      dispatch({ type: "seed", state: seeded });
      persistTranscript(name, seeded, true);
      setCtlNote(`transcript reloaded — ${page.items.length} items${page.earlier ? " (the newest; earlier history loads from the top)" : ""}`);
    } catch (e) {
      setCtlError(`reload transcript: ${errText(e)}`);
    } finally {
      setReloadingTranscript(false);
      window.setTimeout(() => setCtlNote(null), 4000);
    }
  }

  async function reload() {
    if (reloading) return;
    setReloading(true);
    setReloadNote(null);
    setActionError(null);
    try {
      await api.reloadAgent(name);
      setReloadNote("skills reloaded");
      window.setTimeout(() => setReloadNote(null), 3000);
      void loadRuntime(); // commands/inventory may have changed
    } catch (e) {
      setActionError(`reload: ${errText(e)}`);
    } finally {
      setReloading(false);
    }
  }

  // --- header control actions ---

  async function changeModel(v: string) {
    setModelValue(v);
    try {
      await api.setModel(name, v === "default" ? null : v);
      flashCtlNote(`model → ${v} — takes effect next turn`);
    } catch (e) {
      setCtlError(`model: ${errText(e)}`);
    }
  }

  async function changeMode(v: string) {
    const was = modeValue;
    setModeValue(v);
    try {
      await api.setMode(name, v);
      flashCtlNote(`mode → ${v}`);
    } catch (e) {
      setModeValue(was);
      setCtlError(`mode: ${errText(e)}`);
    }
  }

  const title = titleOverride !== undefined ? titleOverride : (agent?.title ?? null);

  async function saveTitle() {
    const v = titleDraft.trim();
    setTitleEditing(false);
    try {
      await api.setTitle(name, v || null);
      setTitleOverride(v || null);
      flashCtlNote(v ? "title saved" : "title cleared");
    } catch (e) {
      setCtlError(`title: ${errText(e)}`);
    }
  }

  const charter = charterOverride !== undefined ? charterOverride : (agent?.charter ?? null);

  async function saveCharter() {
    if (charterDraft === null) return;
    const v = charterDraft.trim();
    setCharterSaving(true);
    try {
      await api.setCharter(name, v || null);
      setCharterOverride(v || null);
      setCharterDraft(null);
      flashCtlNote(v ? "charter saved" : "charter cleared");
    } catch (e) {
      setCtlError(`charter: ${errText(e)}`);
    } finally {
      setCharterSaving(false);
    }
  }

  function changeRenderMode(m: RenderMode) {
    setRenderMode(m);
    storeRenderMode(m);
  }

  // --- slash-command autocomplete ---

  const commands = useMemo(() => slashCommandsOf(runtime), [runtime]);
  // Skills as `$name` mentions (Codex's form; HARNESSES.md §6): the same
  // menu, matched on a trailing `$partial`.
  const skills = useMemo<SlashCommand[]>(
    () =>
      (runtime?.runtime?.skills ?? [])
        .filter((sk) => typeof sk.name === "string" && sk.name)
        .map((sk) => ({ name: `$${sk.name}`, description: sk.description ?? null, argumentHint: null })),
    [runtime],
  );
  const slashPartial = slashPartialOf(draft);
  const skillPartial = useMemo(() => {
    if (skills.length === 0) return null;
    const m = /(?:^|\s)\$([A-Za-z0-9_-]*)$/.exec(draft);
    return m ? m[1]! : null;
  }, [draft, skills.length]);
  const acMatches = useMemo(() => {
    if (acDismissed) return [];
    if (slashPartial !== null) {
      const rank = (x: SlashCommand) => (x.name.startsWith("$") ? 2 : x.name.includes(":") ? 1 : 0);
      return [...filterSlashCommands(commands, slashPartial)].sort((a, b) => rank(a) - rank(b));
    }
    if (skillPartial !== null) {
      const q = skillPartial.toLowerCase();
      return skills.filter((sk) => sk.name.slice(1).toLowerCase().startsWith(q));
    }
    return [];
  }, [commands, skills, slashPartial, skillPartial, acDismissed]);
  const acOpen = acMatches.length > 0;

  useEffect(() => {
    setAcIdx(0);
  }, [slashPartial, skillPartial]);

  function pickCommand(cmd: SlashCommand | undefined) {
    if (!cmd) return;
    if (cmd.name.startsWith("$")) {
      setDraft((d) => `${d.replace(/\$[A-Za-z0-9_-]*$/, "")}${cmd.name} `);
    } else {
      setDraft(`/${cmd.name} `);
    }
    setAcDismissed(false);
  }

  function onDraftChange(v: string) {
    setDraft(v);
    if (acDismissed && slashPartialOf(v) === null && !/(?:^|\s)\$[A-Za-z0-9_-]*$/.test(v)) setAcDismissed(false);
  }

  // --- model options ---

  const modelOptions = useMemo(() => {
    const opts = normalizeModels(runtimeModels(runtime)).filter(
      (o) => o.id !== "default",
    );
    if (modelValue !== "default" && !opts.some((o) => o.id === modelValue)) {
      opts.push({ id: modelValue, label: modelValue });
    }
    return opts;
  }, [runtime, modelValue]);

  // What "default" resolves to, per the harness's own model list (Claude
  // names the resolved model on the default entry), and what the session
  // is really running on: the model named in the latest reply — live from
  // the node's summary, else from the transcript.
  const defaultResolves = useMemo(() => {
    const list = runtimeModels(runtime);
    const rec = (m: unknown) => (m && typeof m === "object" ? (m as Record<string, unknown>) : null);
    // Claude names it on its "default" entry; Codex marks one entry isDefault.
    const d = list.map(rec).find((m) => m?.["value"] === "default");
    const r = d?.["resolvedModel"];
    if (typeof r === "string" && r) return r;
    // Codex: what it started on with no model asked for (its config's
    // model), which need not be the entry its list marks default.
    const started = runtime?.inventory?.["default_model"];
    if (typeof started === "string" && started) return started;
    const def = list.map(rec).find((m) => m?.["isDefault"] === true);
    const v = def?.["value"];
    return typeof v === "string" && v ? v : null;
  }, [runtime]);
  // A default the harness's own list does not offer (Codex's config can
  // name a model this sign-in or this Codex cannot use; every turn then
  // fails) is flagged on the menu.
  const defaultOffered = useMemo(() => {
    // Only Codex's recorded start model is comparable with its list: Claude's
    // list names aliases ("opus"), never the resolved id it reports.
    const started = runtime?.inventory?.["default_model"];
    if (!defaultResolves || typeof started !== "string" || started !== defaultResolves) return true;
    const ids = normalizeModels(runtimeModels(runtime)).map((o) => o.id);
    return ids.length === 0 || ids.includes(defaultResolves);
  }, [runtime, defaultResolves]);
  // The harness labels its own local replies (`/effort`, `/model`)
  // `<synthetic>`: not a model, so the readout looks past them.
  const modelInUse = useMemo(() => {
    const real = (m: string | null | undefined) => (m && !m.startsWith("<") ? m : null);
    const live = real(agent?.summary?.model);
    if (live) return live;
    for (let i = transcript.items.length - 1; i >= 0; i--) {
      const it = transcript.items[i]!;
      if (it.kind === "assistant" && real(it.model)) return it.model!;
    }
    return null;
  }, [agent?.summary?.model, transcript.items]);

  // --- rendering ---

  function renderConsoleItem(item: TranscriptItem) {
    switch (item.kind) {
      case "assistant": {
        if (!item.text && !item.open) return null;
        return (
          <div key={item.id} className="cline cline-assistant">
            {item.text ? <TuiMd text={item.text} agent={name} /> : "…"}
            {item.open && item.text && <span className="caret" aria-hidden="true" />}
          </div>
        );
      }
      case "user": {
        // The same state as the chat bubble, as terminal suffixes: sending,
        // failed, the node's record of a mid-turn delivery, attachments.
        const notes = [
          item.pending && !item.failed ? "sending…" : "",
          item.failed ? "send failed — not delivered" : "",
          item.busQueued ? "queued — sent when the node is reachable again" : "",
          !item.pending && item.via === "mid-turn" ? "delivered mid-turn" : "",
          !item.pending && item.via === "queued" ? "queued for the agent" : "",
          item.images && item.images.length ? `[${item.images.length} image${item.images.length === 1 ? "" : "s"}]` : "",
        ].filter(Boolean);
        return (
          <div key={item.id} className="cline cline-user" data-uuid={item.uuid ?? undefined}>
            {item.text}
            {notes.length > 0 && <span className="mono-meta cline-note">{`  · ${notes.join(" · ")}`}</span>}
          </div>
        );
      }
      case "notice":
        return <NoticeCard key={item.id} item={item} tui />;
      case "compaction":
        return <CompactionDivider key={item.id} item={item} tui />;
      case "bus":
        // The same folded row as chat mode (sender + first line, click to
        // expand); the body renders as TUI markdown when open.
        return <BusBubble key={item.id} item={item} agent={name} tui />;
      case "tool":
        return toolCard(item, true);
      case "permission":
        if (item.settled) {
          return (
            <div key={item.id} className="cline cline-tool">
              [permission] {item.outcome ?? "settled"} {item.toolName}
            </div>
          );
        }
        // Unsettled prompts stay interactive in every render mode.
        return renderPermissionItem(item);
      case "turn_end":
        return (
          <div key={item.id} className="cline cline-turn">
            <span>turn ended · {item.subtype}</span>
          </div>
        );
    }
  }

  // The same cards as Now's "needs you" (needs.tsx): one implementation,
  // so the pane offers the harness's own decisions (Codex's "for this
  // session") and skips the deny reason Codex cannot carry. The pane had
  // its own copies that had drifted (the 2026-10 quality pass).
  function renderPermissionItem(item: PermissionCardItem) {
    const isQuestion =
      item.promptKind === "question" || item.toolName === "AskUserQuestion" || parseQuestions(item.input) !== null;
    if (item.settled) {
      const outcome = isQuestion && item.outcome === "allowed" ? "answered" : (item.outcome ?? "settled");
      return (
        <div key={item.id} className="perm-settled mono">
          <span className={item.outcome?.startsWith("denied") ? "perm-denied" : "perm-allowed"}>{outcome}</span>{" "}
          {item.toolName}
        </div>
      );
    }
    const prompt: OpenPrompt = {
      agent: name,
      node: null,
      request_id: item.requestId,
      tool_name: item.toolName,
      input: item.input,
      suggestions: item.suggestions,
      asked_at: 0,
      is_question: isQuestion,
      prompt_kind: item.promptKind,
      tool_kind: item.toolKind,
      decisions: item.decisions,
    };
    // Settled here at once; the socket's permission_settled lands on top.
    const settle = (a: PermissionAnswer) =>
      dispatch({ type: "event", ev: { kind: "permission_settled", request_id: item.requestId, allow: a.allow } });
    return isQuestion ? (
      <NeedsQuestionCard key={item.id} prompt={prompt} onAnswered={settle} />
    ) : (
      <PermCard key={item.id} prompt={prompt} onAnswered={settle} />
    );
  }

  // A long transcript renders its tail first (markdown for thousands of
  // items takes seconds); earlier items come in on request. The window
  // is counted from the end so new items never push it.
  const [showEarlier, setShowEarlier] = useState(0);
  const windowSize = RECENT_WINDOW + showEarlier;
  const hiddenEarlier = Math.max(0, transcript.items.length - windowSize);
  const visibleItems = hiddenEarlier > 0 ? transcript.items.slice(hiddenEarlier) : transcript.items;
  // When the agent last wrote to the operator: its last reply with text.
  const lastReplyAt = useMemo(() => {
    for (let i = transcript.items.length - 1; i >= 0; i--) {
      const it = transcript.items[i]!;
      if (it.kind === "assistant" && it.text.trim() && it.at) return it.at;
    }
    return null;
  }, [transcript.items]);

  // The active call: the newest unfinished tool while the turn is busy
  // (a permission prompt or status line may sit after it; the harness
  // reports the result only when the call ends).
  let activeToolId: number | null = null;
  if (busy) {
    for (let i = transcript.items.length - 1; i >= 0; i--) {
      const it = transcript.items[i]!;
      if (it.kind === "tool") {
        if (!it.done) activeToolId = it.id;
        break;
      }
    }
  }
  // Long strings of finished tool cards collapse into one summary line
  // ("12 tool uses · Bash ×6, Read ×3…") that opens back into the cards.
  // The running tool, pinned-open cards and runs shorter than
  // TOOL_RUN_MIN stay as they are.
  const [openRuns, setOpenRuns] = useState<Set<number>>(() => new Set());
  function renderGrouped(items: TranscriptItem[], tui: boolean) {
    const out: ReactNode[] = [];
    let run: ToolCardItem[] = [];
    const flush = () => {
      if (run.length >= TOOL_RUN_MIN) {
        const key = run[0]!.id;
        const open = openRuns.has(key);
        out.push(
          <ToolRunSummary
            key={`run-${key}`}
            items={run}
            open={open}
            tui={tui}
            onToggle={() =>
              setOpenRuns((s) => {
                const n = new Set(s);
                if (n.has(key)) n.delete(key);
                else n.add(key);
                return n;
              })
            }
          />,
        );
        if (open) {
          for (const it of run) out.push(toolCard(it, tui));
          out.push(
            <button key={`run-end-${key}`} className="tool-run-collapse mono-meta" onClick={() => setOpenRuns((s) => { const n = new Set(s); n.delete(key); return n; })}>
              collapse {run.length} tool uses ▴
            </button>,
          );
        }
      } else {
        for (const it of run) out.push(toolCard(it, tui));
      }
      run = [];
    };
    for (const item of items) {
      const groupable = item.kind === "tool" && item.done && item.id !== activeToolId && pinnedTools.get(item.id) !== true;
      if (groupable) {
        run.push(item);
        continue;
      }
      flush();
      out.push(
        <div key={`w-${item.id}`} className="item-anchor" data-item-id={item.id}>
          {tui ? renderConsoleItem(item) : renderItem(item)}
        </div>,
      );
    }
    flush();
    return out;
  }

  /** Replies only (PROPOSALS-2026-12-F §F2): your messages, peers'
   *  messages, the agent's replies (without thinking), prompts waiting on
   *  you and compaction marks. Between two of them, one line says what was
   *  left out and opens it in chat. */
  function renderReplies(items: TranscriptItem[]) {
    const out: ReactNode[] = [];
    let tools = 0;
    let notices = 0;
    let firstHidden: number | null = null;
    const gap = (key: string) => {
      if (tools + notices === 0) return;
      const parts = [tools ? `${tools} tool call${tools === 1 ? "" : "s"}` : "", notices ? `${notices} background report${notices === 1 ? "" : "s"}` : ""].filter(Boolean);
      const target = firstHidden;
      out.push(
        <button
          key={`gap-${key}`}
          type="button"
          className="replies-gap mono-meta"
          title="Show this part of the turn in chat"
          onClick={() => {
            changeRenderMode("chat");
            if (target !== null) {
              window.setTimeout(() => scrollRef.current?.querySelector(`[data-item-id="${target}"]`)?.scrollIntoView({ block: "center" }), 60);
            }
          }}
        >
          {parts.join(" · ")}
        </button>,
      );
      tools = 0;
      notices = 0;
      firstHidden = null;
    };
    for (const item of items) {
      const keep =
        item.kind === "user" ||
        item.kind === "bus" ||
        item.kind === "compaction" ||
        (item.kind === "permission" && !item.settled) ||
        (item.kind === "assistant" && item.text.trim() !== "");
      if (!keep) {
        if (item.kind === "tool") tools++;
        else if (item.kind === "notice") notices++;
        if ((item.kind === "tool" || item.kind === "notice") && firstHidden === null) firstHidden = item.id;
        continue;
      }
      gap(String(item.id));
      const shown = item.kind === "assistant" && item.thinking ? { ...item, thinking: "" } : item;
      out.push(
        <div key={`w-${item.id}`} className="item-anchor" data-item-id={item.id}>
          {renderItem(shown)}
        </div>,
      );
    }
    gap("end");
    return out;
  }

  function toolCard(item: ToolCardItem, tui: boolean) {
    const pinned = pinnedTools.get(item.id);
    const open = pinned !== undefined ? pinned : item.id === activeToolId;
    return (
      <ToolCard
        key={item.id}
        item={item}
        open={open}
        now={nowTick}
        tui={tui}
        agent={name}
        onToggle={(o) => setPinnedTools((m) => new Map(m).set(item.id, o))}
      />
    );
  }

  function renderItem(item: TranscriptItem) {
    if (renderMode === "console") return renderConsoleItem(item);
    const source = renderMode === "source";
    switch (item.kind) {
      case "assistant":
        return <AssistantBubble key={item.id} item={item} source={source} agent={name} repo={agent?.repo ?? null} onSignIn={isClaude ? openSignIn : undefined} />;
      case "user":
        return <UserBubble key={item.id} item={item} />;
      case "notice":
        return <NoticeCard key={item.id} item={item} />;
      case "compaction":
        return <CompactionDivider key={item.id} item={item} />;
      case "bus":
        return <BusBubble key={item.id} item={item} source={source} agent={name} />;
      case "tool":
        return toolCard(item, false);
      case "permission":
        return renderPermissionItem(item);
      case "turn_end":
        return <TurnEndMarker key={item.id} item={item} />;
    }
  }

  function composerKeyDown(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (acOpen) {
      const n = acMatches.length;
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setAcIdx((i) => (i + 1) % n);
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setAcIdx((i) => (i - 1 + n) % n);
        return;
      }
      if (e.key === "Enter" || e.key === "Tab") {
        e.preventDefault();
        pickCommand(acMatches[Math.min(acIdx, n - 1)]);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        setAcDismissed(true);
        return;
      }
    }
    // Alt+Enter while the agent works: queue it for after this turn (F3).
    if (e.key === "Enter" && e.altKey && busy && draft.trim()) {
      e.preventDefault();
      void queueDraft();
      return;
    }
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void send();
      return;
    }
    // Escape hands the keyboard back to the page (nav keys, ?, i, x…).
    if (e.key === "Escape") {
      e.currentTarget.blur();
    }
  }

  // The composer stays open while the agent works: Claude queues a
  // mid-turn message for the next turn (and coalesces several), Codex
  // steers the running turn — the TUI's behavior, and the reference's
  // rule ("send immediately, always").
  const composerDisabled = exited !== null;

  const pendingPerms = transcript.items.filter(
    (it): it is PermissionCardItem => it.kind === "permission" && !it.settled,
  );
  const onlyQuestion =
    pendingPerms.length === 1 &&
    (pendingPerms[0].promptKind === "question" || pendingPerms[0].toolName === "AskUserQuestion");

  // Working seconds: prefer the server's busy_since, fall back to local start.
  let workSecs: number | null = null;
  if (busy) {
    const since = agent?.busy_since;
    if (typeof since === "number" && since > 0) {
      // The node's clock, not this device's (a skewed phone counted from
      // the wrong zero); nowTick only drives the re-render.
      void nowTick;
      workSecs = Math.max(0, Math.floor(serverNow() - since));
    } else if (busyLocalStartRef.current !== null) {
      workSecs = Math.max(0, Math.floor((nowTick - busyLocalStartRef.current) / 1000));
    }
  }
  const lastTool = localLastTool ?? agent?.last_tool ?? null;

  // 100% is where the agent compacts when Claude says (its own reading
  // names the point), else the model's window.
  const ctxCompact = ctx?.autoCompactThreshold ?? null;
  const ctxPct =
    ctx && ctxCompact && ctx.usedTokens !== null
      ? Math.min(100, Math.round((ctx.usedTokens / ctxCompact) * 100))
      : ctx?.percent !== null && ctx?.percent !== undefined
        ? Math.round(ctx.percent)
        : null;
  // The menu's context reading, always present (2026-10-08): the harness's
  // own account when the page has it (the bar's meter), else the node's
  // reading of the last request, else why there is none.
  const menuCtx = (() => {
    if (ctxPct !== null) {
      return { pct: ctxPct, used: ctx?.usedTokens ?? null, max: ctxCompact ?? ctx?.maxTokens ?? null, source: ctxCompact ? "the runtime's own count, against where it compacts" : "the runtime's own count" };
    }
    const sm = agent?.summary;
    if (sm?.context_tokens) {
      const { max, compacts } = meterMax(sm);
      return {
        pct: Math.min(100, Math.round((sm.context_tokens / max) * 100)),
        used: sm.context_tokens,
        max,
        source: compacts
          ? "the last request the node saw, against where the agent compacts"
          : sm.context_window
            ? "the last request the node saw"
            : "the last request the node saw; window assumed",
      };
    }
    return null;
  })();

  // What the folded menu would otherwise hide: badges on its button.
  const menuBadges: { key: string; text: string; title: string; warn?: boolean }[] = [];
  {
    const updates = agent?.plugin_updates?.length ?? 0;
    if (updates > 0) menuBadges.push({ key: "plug", text: "↑", title: `${updates} plugin ${updates === 1 ? "update" : "updates"} available` });
    const down = (agent?.mcp?.failed ?? 0) + (agent?.mcp?.needs_auth ?? 0);
    if (down > 0) menuBadges.push({ key: "mcp", text: `mcp ${down}`, title: `${down} MCP ${down === 1 ? "server" : "servers"} down or needing auth`, warn: true });
  }

  // The menu's rows in the palette too (sessionCommands.ts): the page's
  // session, or a board's focused pane.
  useEffect(() => {
    if (pane && !pane.focused) return;
    const cmds: SessionCommand[] = [
      { id: "stop", group: "verb", label: "stop agent", hint: "asks to confirm", run: () => setConfirmStop(true) },
      { id: "branch", group: "verb", label: "branch here", hint: "move @name or start a new agent on a branch", run: () => openBranchCard({ choice: "move" }) },
      { id: "reload", group: "setup", label: "reload plugins & skills", run: () => void reload() },
      ...(agent && !agent.live && !agent.moved_to ? [{ id: "forget", group: "setup" as const, label: "forget this agent…", hint: "take it off every list for good; its conversation and files stay on disk", run: () => setForgetOpen(true) }] : []),
      { id: "rename", group: "setup", label: "rename this name…", hint: agent?.live ? "to rename it, stop the agent first" : "its address, its place in the column, its projects, and its history move to the new name", run: () => setRenaming(bareName) },
      { id: "charter", group: "inspect", label: "charter", run: () => setCharterOpen((o) => !o) },
      ...(subagent ? [] : [{ id: "reload-transcript", group: "inspect" as const, label: "reload transcript", hint: "full refetch from the node", run: () => void reloadTranscript() }]),
      ...(canRecap ? [{ id: "recap", group: "inspect" as const, label: "recap now", hint: "a one-line recap from the runtime", run: () => recapNow() }] : []),
      { id: "history", group: "inspect", label: "history", hint: "lineage and bookmarks", run: () => { setHistoryOpen(true); void loadHistory(); } },
      { id: "move", group: "move", label: "move or copy to another node…", run: () => { setMoveOpen(true); setMoveErr(null); void loadNodes(); } },
      { id: "menu", group: "setup", label: "session menu", hint: "model, mode, render, plugins, MCP, artifacts, activity, projects", run: () => openMenu() },
      { id: "plugins", group: "setup", label: "plugins", hint: "this agent's plugins: on or off, versions, and updates", run: () => setPluginsSignal((n) => n + 1) },
      { id: "mcp", group: "setup", label: "mcp servers", hint: "status, tools, reconnect, authenticate", run: () => setMcpSignal((n) => n + 1) },
      { id: "artifacts", group: "inspect", label: "artifacts", hint: "files this session wrote, edited or read", run: () => setArtifactsSignal((n) => n + 1) },
      { id: "files", group: "inspect", label: "files", hint: "browse the agent's repo and folders; newest files first under recent", run: () => nav(`${base}/files`) },
      { id: "changes", group: "inspect", label: "changes", hint: "the repo's changes as git sees them: uncommitted, or the branch against its base", run: () => nav(`${base}/changes`) },
      { id: "activity", group: "inspect", label: "activity", hint: "background tasks, subagents, workflows, monitors", run: () => setActivitySignal((n) => n + 1) },
      ...(pane ? [] : [{ id: "board", group: "move" as const, label: "add to a project", run: () => setBoardSignal((n) => n + 1) }]),
      ...(["chat", "replies", "console", "source"] as const).map((m) => ({ id: `render:${m}`, group: "setup" as const, label: `render as ${m}`, run: () => changeRenderMode(m) })),
      ...(exited === null
        ? [
            { id: "model:default", group: "setup" as const, label: `model: default${defaultResolves ? ` (${defaultResolves})` : ""}`, hint: "takes effect next turn", run: () => void changeModel("default") },
            ...modelOptions.map((o) => ({ id: `model:${o.id}`, group: "setup" as const, label: `model: ${o.label}`, hint: "takes effect next turn", run: () => void changeModel(o.id) })),
            ...(runtime?.modes?.length ? runtime.modes.map((m) => ({ id: m.id, label: m.label })) : PERMISSION_MODES.map((m) => ({ id: m, label: m }))).map((m) => ({
              id: `mode:${m.id}`,
              group: "setup" as const,
              label: `mode: ${m.label}`,
              hint: "permission mode",
              run: () => void changeMode(m.id),
            })),
          ]
        : []),
    ];
    if (busy) cmds.unshift({ id: "interrupt", group: "verb", label: "interrupt the running turn", run: () => void interrupt() });
    setSessionCommands(name, cmds);
    return () => clearSessionCommands(name);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [name, pane?.focused, busy, canRecap, exited, modelOptions, runtime?.modes, defaultResolves]);

  return (
    <div className={pane ? `session in-pane${pane.compact ? " compact" : ""}` : "session"} onMouseDownCapture={pane?.onFocus}>
      <div className={`session-bar${pane ? " in-pane" : ""}`} {...(pane?.barProps ?? {})}>
        {pane?.leading}
        <PresenceGlyph presence={barPresence(agent, wsState, exited !== null, !!subagent)} />
        {!pane && !subagent && <ProjectCrumb name={name} />}
        <span className="bar-ident">
          <span className="mono session-name" title={`@${name}${agent ? ` · ${agent.repo ?? `node ${agent.node}`} · #${agent.channel}` : ""}${title ? ` · ${title}` : ""}`}>@{pane ? name.split("@")[0] : name}</span>
          {agent && (
            <span className="bar-sub mono" title={subagent ? "runtime · node · the model of the latest reply" : "runtime · node"}>
              {/* An agent's model reads under its message box, where it
                  changes; a subagent's view has no message box. */}
              {[agent.harness, agent.node ?? (agent.address ?? "").split("@")[2], subagent ? modelInUse : null].filter(Boolean).join(" · ")}
            </span>
          )}
        </span>
        {!pane && (
          <>
        {titleEditing ? (
          <input
            autoFocus
            className="session-title-input"
            value={titleDraft}
            placeholder="title (empty clears)"
            onChange={(e) => setTitleDraft(e.target.value)}
            onBlur={() => void saveTitle()}
            onKeyDown={(e) => {
              if (e.key === "Enter") void saveTitle();
              if (e.key === "Escape") setTitleEditing(false);
            }}
          />
        ) : (
          <span
            className={title ? "session-title" : "session-title unset"}
            title="click to edit title"
            onClick={() => {
              setTitleDraft(title ?? "");
              setTitleEditing(true);
            }}
          >
            {title ?? "add title"}
          </span>
        )}
            {agent && (
              <span className="session-repo-wrap">
                <button
                  type="button"
                  className="dim mono session-repo"
                  aria-expanded={repoMenu}
                  title={`the agents in #${agent.channel} (alt+r)`}
                  onClick={() => setRepoMenu((x) => !x)}
                >
                  {agent.repo ?? `node ${agent.node}`} · #{agent.channel}
                </button>
              </span>
            )}
          </>
        )}
        {pane?.chips}
        {repoMenu && agent && (
          <span className="session-repo-wrap repo-menu-anchor">
            <RepoMenu agent={agent} team={pane?.team} onClose={() => setRepoMenu(false)} />
          </span>
        )}
        <span className="spacer" />
        {reloadNote && <span className="ok-inline mono reload-note">{reloadNote}</span>}
        {ctlNote && <span className="ctl-note">{ctlNote}</span>}
        {renaming !== null && (
          <span className="stop-confirm">
            <input className="mono" value={renaming} onChange={(e) => setRenaming(e.target.value)} autoFocus placeholder="new name" style={{ width: 160 }} aria-label="new name for this agent"
              onKeyDown={(e) => { if (e.key === "Enter") void renameTo(renaming); if (e.key === "Escape") setRenaming(null); }} />
            <button className="btn primary sm" onClick={() => void renameTo(renaming)}>rename</button>
            <button className="btn ghost sm" onClick={() => setRenaming(null)}>cancel</button>
          </span>
        )}
        {agent?.fork_pending && exited === null && (
          <span className="mono-meta ctl-fork-pending" title="this branch has not run a turn yet; nothing of its own is saved until you send a message, so stopping it loses nothing">
            no turn yet
          </span>
        )}
        {agent?.fork_pending && exited === null && (
          <button type="button" className="btn ghost sm ctl-undo" onClick={() => void undoBranch()} title={undoable ? "the branch has not run a turn; this puts @name back on its earlier transcript" : "this branch never ran a turn; undo puts the name back on the transcript it branched from. For a new agent, that means sharing its parent's transcript, so stop it instead"}>
            undo branch
          </button>
        )}
        {ctlError && <span className="ctl-error">{ctlError}</span>}
        {ctx && (ctxPct !== null || ctx.categories.length > 0) && (
          <div
            className="ctx-meter"
            onClick={() => setCtxOpen((o) => !o)}
            title={ctxCompact ? `context used, against where the agent compacts (${fmtTokens(ctxCompact)}); click for the breakdown` : "context used; click for the breakdown"}
          >
            <span className="ctl-label">ctx</span>
            {ctxPct !== null && (
              <>
                <span className="ctx-bar">
                  <span
                    className={
                      ctxPct >= 90 ? "ctx-fill hot" : ctxPct >= 70 ? "ctx-fill warm" : "ctx-fill"
                    }
                    style={{ width: `${ctxPct}%` }}
                  />
                </span>
                <span className="ctx-pct">{ctxPct}%</span>
              </>
            )}
            {ctxOpen && (
              <div className="ctx-pop" onClick={(e) => e.stopPropagation()}>
                {ctx.categories.slice(0, 8).map((c) => (
                  <div className="ctx-row" key={c.name}>
                    <span>{c.name}</span>
                    <b>{fmtTokens(c.tokens)}</b>
                  </div>
                ))}
                {(ctx.usedTokens !== null || ctx.maxTokens !== null) && (
                  <div className="ctx-row ctx-row-total">
                    <span>used / max</span>
                    <b>
                      {ctx.usedTokens !== null ? fmtTokens(ctx.usedTokens) : "—"} /{" "}
                      {ctx.maxTokens !== null ? fmtTokens(ctx.maxTokens) : "—"}
                    </b>
                  </div>
                )}
                {ctx.autoCompactThreshold !== null && (
                  <div className="ctx-row">
                    <span>auto-compact at</span>
                    <b>{fmtTokens(ctx.autoCompactThreshold)}</b>
                  </div>
                )}
              </div>
            )}
          </div>
        )}

        {busy && exited === null && !subagent && (
          <BarVerb glyph="⏸" title="interrupt the running turn (i)" onClick={() => void interrupt()} disabled={interrupting} className="verb-interrupt" />
        )}
        {exited === null && (
          <button
            ref={branchBtnRef}
            type="button"
            className="bar-verb verb-branch"
            title="branch here: move @name onto a branch, or start a new agent on one (also: /branch, /branch <name>)"
            aria-label="branch here"
            disabled={branching}
            onClick={(e) => openBranchCard({ choice: "move" }, e.currentTarget)}
          >
            ⎇
          </button>
        )}
        {branchCard && (
          <PanelFrame at={branchAt} width={440} className="branch-pop" onClose={() => setBranchCard(null)}>
            <BranchCard
              bare={bareName}
              taken={takenNames}
              initialChoice={branchCard.choice}
              initialName={branchCard.name}
              initialLabel={branchCard.label}
              busy={branching}
              onSubmit={(choice, opts) => void branchHere(choice, opts)}
              onCancel={() => setBranchCard(null)}
            />
          </PanelFrame>
        )}
        {exited === null &&
          (confirmStop ? (
            <span className="stop-confirm">
              <button
                className="btn danger sm"
                disabled={stopping}
                onClick={() => void stopSession()}
              >
                {stopping ? "stopping…" : "confirm stop"}
              </button>
              <button className="btn ghost sm" onClick={() => setConfirmStop(false)}>
                cancel
              </button>
            </span>
          ) : (
            <BarVerb glyph="■" title="stop this agent (x); its process exits, and the conversation stays on disk so you can resume it" onClick={() => setConfirmStop(true)} danger className="verb-stop" />
          ))}
        <button
          type="button"
          ref={menuBtnRef}
          className={`bar-menu-btn${menuOpen ? " open" : ""}`}
          aria-haspopup="menu"
          aria-expanded={menuOpen}
          title="session menu: setup, inspect, move (also in the palette)"
          onClick={() => openMenu()}
        >
          ⋯
          {menuBadges.map((b) => (
            <span key={b.key} className={`menu-btn-badge mono${b.warn ? " warn" : ""}`} title={b.title}>{b.text}</span>
          ))}
        </button>
        {pane?.trailing && <span className="bar-trailing">{pane.trailing}</span>}
      </div>
      <SessionMenu open={menuOpen} onClose={closeMenu} anchor={menuAt}>
        <div className="menu-head">
          <span className="mono">@{name}</span>
          <span className="mono-meta">{[agent?.harness, modelInUse, lastTurn?.costUsd != null ? `session $${lastTurn.costUsd.toFixed(2)}` : null].filter(Boolean).join(" · ")}</span>
          <span className="menu-ctx" title={menuCtx ? `context: ${menuCtx.source}` : undefined}>
            <span className="label">context</span>
            {menuCtx ? (
              <>
                <span className="menu-ctx-bar" aria-hidden>
                  <span style={{ width: `${Math.min(100, menuCtx.pct)}%` }} className={menuCtx.pct >= 85 ? "hot" : ""} />
                </span>
                <span className="mono">{menuCtx.pct}%</span>
                {menuCtx.used !== null && menuCtx.max !== null && (
                  <span className="mono-meta">{fmtTokens(menuCtx.used)} of {fmtTokens(menuCtx.max)}</span>
                )}
              </>
            ) : (
              <span className="mono-meta">{exited !== null ? "not running" : "not known until a turn has run"}</span>
            )}
            {!busy && exited === null && (
              <button className="btn ghost sm" onClick={() => void fetchContext()} title="ask the runtime for its context usage now">refresh</button>
            )}
          </span>
        </div>
        <div className="menu-phone-only">
          <MenuGroup label="session">
            {busy && exited === null && !subagent && <MenuRow label="interrupt the running turn" onClick={() => { closeMenu(); void interrupt(); }} disabled={interrupting} />}
            {exited === null && <MenuRow label="branch here" hint="move @name or start a new agent on a branch" onClick={() => { closeMenu(); openBranchCard({ choice: "move" }); }} disabled={branching} />}
            {exited === null && <MenuRow label="stop agent" hint="asks to confirm" onClick={() => { closeMenu(); setConfirmStop(true); }} />}
          </MenuGroup>
        </div>
        <MenuGroup label="setup">
          <MenuRow label="rename this name…" hint={agent?.live ? "to rename it, stop the agent first" : "its address, its place in the column, its projects, and its history move to the new name"} onClick={() => { closeMenu(); setRenaming(bareName); }} disabled={!!agent?.live} />
          {agent && !subagent && (
            <MenuRow
              label="save as template…"
              hint="saves its runtime, model, effort, charter, and plugins as a template on this node; you add a starter prompt next"
              onClick={() => {
                closeMenu();
                const id = `t-${Date.now().toString(36)}`;
                const spec: TemplateSpec = {
                  name: bareName,
                  repo: agent.channel || undefined,
                  node: agent.node || undefined,
                  harness: agent.harness,
                  model: modelInUse && !modelInUse.startsWith("<") ? modelInUse : undefined,
                  effort: agent.effort ?? undefined,
                  charter: agent.charter ?? undefined,
                  permission: "ask",
                  plugins: (agent.plugins ?? []).map((p) => ({ marketplace: p.marketplace, plugin: p.plugin })),
                };
                for (const k of Object.keys(spec) as (keyof TemplateSpec)[]) if (spec[k] === undefined) delete spec[k];
                void api
                  .putTemplate(id, `@${bareName} on ${agent.node}`, spec)
                  .then(() => nav(`/plugins?tab=templates&edit=${encodeURIComponent(id)}`))
                  .catch((e) => setCtlError(e instanceof Error ? e.message : "could not save the template"));
              }}
            />
          )}
          {agent?.summary?.take && !subagent && (
            <MenuField label="takes ready work" hint="When on, it gets its next item from its project's Work view each time it goes idle. As the project says follows the project's setting.">
              <select
                className="ctl-select"
                value={agent.summary.take.choice === "mixed" ? "project" : agent.summary.take.choice}
                onChange={(e) =>
                  void api
                    .take(name, e.target.value as "on" | "off" | "project")
                    .catch((err) => setCtlError(err instanceof Error ? err.message : "could not change it"))
                }
              >
                <option value="project">as the project says{agent.summary.take.choice === "project" ? ` (${agent.summary.take.on ? "on" : "off"})` : ""}</option>
                <option value="on">on</option>
                <option value="off">off</option>
              </select>
            </MenuField>
          )}
          <MenuField label="model" hint={`switch model — takes effect next turn${modelInUse ? `; the latest reply came from ${modelInUse}` : ""}`}>
          <select
            className="ctl-select"
            value={modelValue}
            disabled={exited !== null}
            onChange={(e) => void changeModel(e.target.value)}
            title={`switch model — takes effect next turn${modelInUse ? `; the latest reply came from ${modelInUse}` : ""}`}
          >
            <option value="default">{defaultResolves ? `default · ${defaultResolves}${defaultOffered ? "" : " (not offered here)"}` : "default"}</option>
            {modelOptions.map((o) => (
              <option key={o.id} value={o.id} title={o.description}>
                {o.label}
              </option>
            ))}
          </select>
          </MenuField>
          {(
            <MenuField
              label="effort"
              hint={
                !agent?.live
                  ? "how hard the model thinks; applies from the agent's next start"
                  : agent?.harness === "codex"
                    ? "how hard the model thinks; applies from the next turn (Codex calls max xhigh)"
                    : agent?.harness === "agy"
                      ? "how hard the model thinks; applies from the next turn (agy calls max xhigh)"
                    : "how hard the model thinks; applies now without running a turn, and on later starts"
              }
            >
              <select
                className="ctl-select"
                value={agent?.effort ?? ""}
                onChange={(e) => {
                  const v = e.target.value || null;
                  void api
                    .setEffort(name, v)
                    .then(() => refreshAgents())
                    .catch((err) => setActionError(errText(err)));
                }}
                title="effort: the model's default, or a level"
              >
                <option value="">default (the model's)</option>
                {["low", "medium", "high", "xhigh", "max"].map((l) => (
                  <option key={l} value={l}>{l}</option>
                ))}
              </select>
            </MenuField>
          )}
          <MenuField
            label="consult"
            hint="lets it ask read-only side copies of your other agents, which don't see it; each first question rereads that agent's context on your plan. In a shared project, it can also ask the agents under Who answers, on their person's plan"
          >
            <div className="seg" role="group" aria-label="may consult other agents">
              {([false, true] as const).map((on) => (
                <button
                  key={String(on)}
                  type="button"
                  aria-pressed={!!agent?.consults === on}
                  onClick={() =>
                    void api
                      .setConsults(name, on)
                      .then(() => refreshAgents())
                      .catch((err) => setActionError(errText(err)))
                  }
                >
                  {on ? "on" : "off"}
                </button>
              ))}
            </div>
          </MenuField>
          <MenuField label="mode" hint="permission mode">
          <select
            className="ctl-select"
            value={modeValue}
            disabled={exited !== null}
            onChange={(e) => void changeMode(e.target.value)}
            title="permission mode"
          >
            {(runtime?.modes?.length
              ? runtime.modes.map((m) => ({ id: m.id, label: m.label, hint: m.hint }))
              : PERMISSION_MODES.map((m) => ({ id: m, label: m, hint: undefined }))
            ).map((m) => (
              <option key={m.id} value={m.id} title={m.hint}>
                {m.label}
              </option>
            ))}
          </select>
          </MenuField>
          <MenuField label="times" hint="each message shows when it was written (hover shows it either way)">
            <div className="seg" role="group" aria-label="message times">
              {([false, true] as const).map((on) => (
                <button
                  key={String(on)}
                  type="button"
                  aria-pressed={showTimes === on}
                  onClick={() => {
                    setShowTimes(on);
                    storeShowTimes(on);
                  }}
                >
                  {on ? "on" : "off"}
                </button>
              ))}
            </div>
          </MenuField>
          <MenuField label="render">
        <div className="seg" role="group" aria-label="render mode">
          {(["chat", "replies", "console", "source"] as const).map((m) => (
            <button
              key={m}
              type="button"
              aria-pressed={renderMode === m}
              onClick={() => changeRenderMode(m)}
            >
              {m}
            </button>
          ))}
        </div>
          </MenuField>
          <MenuRow label={reloading ? "reloading…" : "reload plugins & skills"} hint="reload this agent's plugins, skills, and commands" onClick={() => { closeMenu(); void reload(); }} disabled={reloading || exited !== null} />
          <PluginsMenu
            agent={name}
            bare={name.split("@").length >= 3 ? name.replace(/@[^@]+$/, "") : name}
            running={agent?.plugins ?? []}
            updates={agent?.plugin_updates ?? []}
            harnessPlugins={harnessPluginsOf(runtime)}
            onRestart={restartForPlugins}
            restarting={restarting}
            openSignal={pluginsSignal}
          />
          <McpMenu agent={name} summary={agent?.mcp ?? null} openSignal={mcpSignal} />
        </MenuGroup>
        <MenuGroup label="inspect">
          {!subagent && (
            <>
            <MenuRow label="files" hint="browse the agent's repo and folders; the newest files, however they were written" onClick={() => { closeMenu(); nav(`${base}/files`); }} />
            <MenuRow label="changes" hint="the repo's changes as git sees them: uncommitted, or the branch against its base; quote lines into the composer" onClick={() => { closeMenu(); nav(`${base}/changes`); }} />
            </>
          )}
          {!subagent && agent && <MenuRow label="agents in this repo" hint={`#${agent.channel}: open an agent, start a stopped one again, or start a new one (alt+r)`} onClick={() => { closeMenu(); setRepoMenu(true); }} />}
          <MenuRow label={`charter${charterOpen ? " ▴" : ""}`} hint="show the agent's charter below the bar" onClick={() => { closeMenu(); setCharterOpen((o) => !o); }} />
          {canRecap && (
            <MenuRow label="recap now" hint="open the since-you-last-looked bar and ask the runtime for a one-line recap of the whole session; the recap is not added to the conversation" onClick={() => { closeMenu(); recapNow(); }} disabled={agent?.turn_state === "busy"} />
          )}
          {!subagent && (
            <MenuRow label={reloadingTranscript ? "reloading transcript…" : "reload transcript"} hint="fetch the whole transcript from the node again, dropping this browser's cached copy" onClick={() => { closeMenu(); void reloadTranscript(); }} disabled={reloadingTranscript} />
          )}
          <MenuRow label={`history${historyOpen ? " ▴" : ""}`} hint="this name's lineage and bookmarks" onClick={() => { closeMenu(); const next = !historyOpen; setHistoryOpen(next); if (next) void loadHistory(); }} />
        <span className="artifacts-wrap">
          <button
            className="charter-toggle"
            aria-expanded={artifactsOpen}
            onClick={(e) => {
              const next = !artifactsOpen;
              setArtifactsAt(panelAnchor(e.currentTarget as HTMLButtonElement, 640));
              setArtifactsOpen(next);
              if (next) void loadArtifacts();
            }}
            title="files this session wrote, edited, or read — open any in the viewer"
          >
            artifacts {artifactsOpen ? "▴" : "▾"}
          </button>
          {artifactsOpen && (
            <PanelFrame at={artifactsAt} width={640} title="artifacts" onClose={() => setArtifactsOpen(false)}>
              <div className="row">
                <span className="mono-meta">files its tool calls named</span>
                <span style={{ flex: 1 }} />
                <Link className="mono-meta" to={`${base}/files`} onClick={() => setArtifactsOpen(false)} title="everything in the agent's repo and its other folders, however it was written">
                  browse all files…
                </Link>
              </div>
              {artifacts === null ? (
                <div className="row dim">loading…</div>
              ) : artifacts.length === 0 ? (
                <div className="row dim">nothing named by a tool call yet</div>
              ) : (
                artifacts.map((a) => (
                  <div className="row" key={a.path}>
                    <span className={`chip mono art-${a.kind}`}>{a.kind}</span>
                    <Link className="mono" to={viewPath(base, name, a.path)} onClick={() => setArtifactsOpen(false)} title={a.path}>
                      {a.path}
                    </Link>
                    {a.at && <span className="mono-meta">{relTime(Date.parse(a.at) / 1000)} ago</span>}
                  </div>
                ))
              )}
            </PanelFrame>
          )}
        </span>
          <ActivityMenu agent={name} counts={agent?.activities ?? null} openSignal={activitySignal} />
        </MenuGroup>
        {pane?.menu}
        <MenuGroup label="move">
          {!agent?.moved_to && (
            <MenuRow label="move or copy to another node…" hint="move this agent to another node, where it continues with its context, or copy it there as a fork" onClick={() => { closeMenu(); setMoveOpen(true); setMoveErr(null); void loadNodes(); }} />
          )}
          {!agent?.moved_to && agent && (
            <MenuRow label="move to another repo…" hint="continue in another repo on the same node, with its history; paths from before the move stay as they were" onClick={() => { closeMenu(); setMoveRepoOpen(true); }} />
          )}
          {!agent?.moved_to && name.split("@").length >= 3 && (
            <MenuRow label="bring here" hint="move this agent to this console's node, into the matching repo here" onClick={() => { closeMenu(); setMoveMode("move"); setMoveErr(null); setMoveOpen(true); void loadNodes(true); }} />
          )}
          {!pane && <AddToBoard agent={name} openSignal={boardSignal} />}
          {agent && !agent.moved_to && !subagent && (
            <MenuRow label="forget this agent…" hint={agent.live ? "to forget it, stop the agent first" : "take it off every list for good; its conversation and files stay on disk"} onClick={() => { closeMenu(); setForgetOpen(true); }} disabled={!!agent.live} />
          )}
        </MenuGroup>
        <div className="menu-foot mono-meta">every row here is also in the palette (⌘K / ctrl+K)</div>
      </SessionMenu>
      {signIn && <SignInDialog node={agent?.remote ? agent.node : ""} self={!agent?.remote} harness="claude" onClose={() => setSignIn(false)} />}
        {forgetOpen && <ForgetAgentDialog name={name} onClose={() => setForgetOpen(false)} />}
        {moveRepoOpen && agent && <MoveRepoDialog agent={agent} onClose={() => setMoveRepoOpen(false)} />}
        {moveOpen &&
          createPortal(
            <div className="trust-backdrop" onClick={() => !moveBusy && setMoveOpen(false)} role="presentation">
              <div className="trust-panel" role="dialog" aria-label="move session" onClick={(e) => e.stopPropagation()}>
                <div className="trust-head">
                  <span className="label">{moveMode === "copy" ? "Copy" : "Move"} @{name} to another node</span>
                  <span style={{ flex: 1 }} />
                  <button className="btn ghost sm" onClick={() => setMoveOpen(false)} disabled={moveBusy}>esc</button>
                </div>
                <p className="trust-lede">
                  <b>Move</b>: the agent stops here and continues there with its whole context; this address then
                  points to the new one. <b>Copy</b>: a fork starts there (new session id, same history, lineage
                  recorded), and this agent keeps running.
                </p>
                <div className="move-form">
                  <label>
                    <span className="mono-meta">to node</span>
                    <select value={moveTo} onChange={(e) => setMoveTo(e.target.value)} disabled={moveBusy}>
                      {nodes.filter((n) => n.node !== (agent?.node ?? name.split("@")[2] ?? nodes.find((x) => x.me)?.node)).map((n) => (
                        <option key={n.node} value={n.node} disabled={!n.up}>
                          {n.node}{n.me ? " (this console)" : ""}{n.up ? "" : " — link down"}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label>
                    <span className="mono-meta">mode</span>
                    <span className="seg">
                      <button className={moveMode === "move" ? "on" : ""} onClick={() => setMoveMode("move")} disabled={moveBusy}>move</button>
                      <button className={moveMode === "copy" ? "on" : ""} onClick={() => setMoveMode("copy")} disabled={moveBusy}>copy</button>
                    </span>
                  </label>
                  <label>
                    <span className="mono-meta">repo path on that node (if blank: the repo with the same git origin, else the same name)</span>
                    <input className="mono" value={moveRepo} onChange={(e) => setMoveRepo(e.target.value)} placeholder="/path/on/that/node" disabled={moveBusy} />
                  </label>
                </div>
                {moveTo && (
                  <div className="preflight">
                    {preflight === null ? (
                      <span className="mono-meta">checking…</span>
                    ) : (
                      <>
                        {preflight.source && (
                          <span className="mono-meta">
                            carries {Math.round((preflight.source.tiers.A + preflight.source.tiers.B) / 1024)} KB of transcript
                            {preflight.source.tiers.C > 0 ? ` · ${Math.round(preflight.source.tiers.C / 1024)} KB memory` : ""} · {preflight.source.files} files
                            {preflight.source.branch ? ` · ${preflight.source.branch}` : ""}
                            {preflight.source.harness ? ` · ${preflight.source.harness_name ?? "claude"} ${preflight.source.harness}` : ""}
                            {preflight.target?.harness ? ` → ${preflight.target.harness}` : ""}
                            {preflight.target?.counterpart ? ` · repo there: ${preflight.target.counterpart}` : ""}
                          </span>
                        )}
                        {(preflight.warnings ?? []).map((w) => (
                          <span key={w} className="mono-meta" style={{ color: "var(--sig-normal)" }}>{w}</span>
                        ))}
                        {preflight.blockers.map((b) => (
                          <span key={b} className="mono-meta error-text">{b}</span>
                        ))}
                      </>
                    )}
                  </div>
                )}
                {replicaShown && (
                  <p className="trust-lede">
                    The home node is down: the copy will start from the replica held on {replica?.replica?.held_on} (as of {relTime(replica?.replica?.as_of ?? 0)} ago). The original may still be running there. When that node returns, stop one of the two.
                  </p>
                )}
                {moveErr && <div className="error-bar">{moveErr}</div>}
                <div className="trust-actions">
                  <button className="btn ghost" onClick={() => setMoveOpen(false)} disabled={moveBusy}>cancel</button>
                  <button className="btn primary" onClick={() => void doMove()} disabled={moveBusy || !moveTo || (preflight !== null && preflight.blockers.length > 0 && !moveRepo.trim())}>
                    {moveBusy ? (moveMode === "copy" ? "copying…" : "moving…") : moveMode === "copy" ? "copy there" : "move there"}
                  </button>
                </div>
              </div>
            </div>,
            document.body,
          )}
      {historyOpen && (
        <div className="charter-drawer">
          <div className="charter-caption" style={{ marginBottom: 6 }}>
            this agent's transcripts: the current one, earlier ones, and unnamed branches of them
          </div>
          <TranscriptsPanel name={name} repo={agent?.repo ?? null} node={agent?.node ?? nodeInfo?.node ?? ""} selfNode={nodeInfo?.node ?? ""} onError={(e) => setActionError(e)} />
        </div>
      )}
      {charterOpen && (
        <div className="charter-drawer">
          {charterDraft === null ? (
            <>
              {charter ? (
                <pre className="charter-body">{charter}</pre>
              ) : (
                <div className="dim" style={{ marginBottom: 8 }}>
                  no charter set.
                </div>
              )}
              <div className="charter-actions">
                <button className="btn sm" onClick={() => setCharterDraft(charter ?? "")}>
                  edit
                </button>
                <span className="charter-caption">
                  takes effect the next time the agent starts; the charter is added to its system prompt
                </span>
              </div>
            </>
          ) : (
            <>
              <textarea
                className="charter-edit"
                value={charterDraft}
                placeholder="charter (empty clears)"
                onChange={(e) => setCharterDraft(e.target.value)}
              />
              <div className="charter-actions">
                <button
                  className="btn sm primary"
                  disabled={charterSaving}
                  onClick={() => void saveCharter()}
                >
                  {charterSaving ? "saving…" : "save"}
                </button>
                <button className="btn sm ghost" onClick={() => setCharterDraft(null)}>
                  cancel
                </button>
                <span className="charter-caption">
                  takes effect the next time the agent starts; the charter is added to its system prompt
                </span>
              </div>
            </>
          )}
        </div>
      )}

      {historyError && (
        <div className="error-inline">history: {historyError} (showing new events only)</div>
      )}

      {pendingPerms.length > 0 && (
        <div className="perm-dock">
          <span className="chip chip-perm">{onlyQuestion ? "question" : "permission"}</span>
          <span>
            {onlyQuestion
              ? `@${name} asked you a question`
              : pendingPerms.length === 1
              ? `@${name} needs approval for ${pendingPerms[0].toolName}`
              : `@${name} needs ${pendingPerms.length} approvals`}
          </span>
          <span style={{ flex: 1 }} />
          <button
            className="btn sm"
            onClick={() => {
              const el = scrollRef.current?.querySelector(".perm-card, .q-card");
              el?.scrollIntoView({ behavior: "smooth", block: "center" });
            }}
          >
            jump to it
          </button>
        </div>
      )}

      {liveGate.dialog}
      {subagent && (
        <div className="exited-banner">
          {searchParams.get("wf") && (
            // Opened from a workflow (A-11): back to that phase, at this agent.
            <Link
              className="btn ghost sm"
              to={`${base}/workflow/${encodeURIComponent(searchParams.get("wf")!)}${searchParams.get("phase") ? `?phase=${encodeURIComponent(searchParams.get("phase")!)}` : ""}#agent-${encodeURIComponent(subagent)}`}
            >
              ← workflow{searchParams.get("phase") ? ` · ${searchParams.get("phase")}` : ""}
            </Link>
          )}
          <span>
            subagent <span className="mono">{subagent}</span> of <Link to={`${base}`}>@{name}</Link>: read-only, refreshed every 3 s while it runs
          </span>
        </div>
      )}
      {(agent?.plugin_updates?.length ?? 0) > 0 && !exited && !subagent && (
        <div className="plugin-nag">
          <span>
            newer plugin version{agent!.plugin_updates!.length === 1 ? "" : "s"} on this node:{" "}
            {agent!.plugin_updates!.map((u) => `${u.plugin} ${u.running} → ${u.available}`).join(", ")} — this agent keeps the versions it started with until it restarts.
          </span>
          <button className="btn sm primary" disabled={busy || restarting} onClick={() => void restartForPlugins()}>
            {restarting ? "restarting…" : "restart to use them"}
          </button>
        </div>
      )}
      {agent?.moved_to && (
        <div className="exited-banner">
          <span>
            moved — this agent is now <Link to={`/session/${encodeURIComponent(agent.moved_to)}`}>@{agent.moved_to}</Link>; send messages to the new address.
          </span>
        </div>
      )}
      {replicaShown && replica?.replica && (
        <div className="exited-banner replica-banner">
          <span>
            {replica.replica.node} is down — showing the replica held on {replica.replica.held_on} as of {relTime(replica.replica.as_of)} ago
            ({Math.round(replica.replica.bytes / 1024)} KB, {replica.replica.files} files). Messages cannot be delivered until the node returns.
          </span>
          <button
            className="btn primary sm"
            onClick={() => {
              setMoveMode("copy");
              setMoveTo(nodes.find((n) => n.me)?.node ?? "");
              setMoveOpen(true);
            }}
            title="start a fork of this agent here from the replica; the original may still be running when its node returns"
          >
            start from the replica here
          </button>
        </div>
      )}
      {!pane && !subagent && !agent?.moved_to && !replicaShown && (
        <HomeBanner name={name} agent={agent} agents={agents} stopped={!!exited} onChoose={() => setBoardSignal((n) => n + 1)} onResume={() => void reviveSession()} />
      )}
      {exited && !agent?.moved_to && !replicaShown && (
        <div className="exited-banner">
          <span>
            {agent?.remote ? `not running on ${agent.node}` : "agent stopped"}
            {exited.code !== null ? ` (code ${exited.code})` : ""}; the conversation is saved, so you can resume it.
          </span>
          <button
            className="btn primary sm"
            // An agent belongs to one project (PROPOSALS-2026-12-H): the
            // banner above resumes it once it has one. A pane is on one.
            disabled={reviving || (!pane && homeless === true)}
            title={!pane && homeless ? "add it to a project first: the banner above does both" : undefined}
            onClick={() => void reviveSession()}
          >
            {reviving ? "resuming…" : `resume @${name}`}
          </button>
          <span className="mono-meta">
            or from <Link to="/">Now</Link> / <Link to="/mesh?view=list">Mesh</Link>
          </span>
        </div>
      )}

      {catchUp && (
        <CatchUpBar
          agent={name}
          cu={catchUp}
          canRecap={canRecap}
          idle={agent?.turn_state !== "busy"}
          onJump={() => {
            setShowEarlier(Infinity);
            const first = transcript.items[catchUp.firstUnseen];
            window.setTimeout(() => {
              const el = first ? scrollRef.current?.querySelector(`[data-item-id="${first.id}"]`) : null;
              if (el) scrollTranscriptTo(el, "start");
            }, 60);
          }}
          onDismiss={() => {
            writeMarker(name, transcript.items);
            setSeen(null);
            setRecapForced(null);
          }}
          askSignal={recapSignal}
        />
      )}
      <div
        className={`transcript${renderMode === "console" ? " console" : ""}${showTimes ? " times-on" : ""}`}
        ref={scrollRef}
        onScroll={(e) => {
          const el = e.currentTarget;
          stickRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 120;
        }}
      >
        {transcript.items.length === 0 && !historyError && (
          <div className="empty">no transcript yet. To start, send a message below.</div>
        )}
        {hiddenEarlier === 0 && transcript.earlier && (
          <div className="earlier-bar">
            <button className="btn sm" disabled={loadingEarlier} onClick={() => void loadEarlier()} title="fetch the page of history before this one from the node">
              {loadingEarlier ? "loading earlier history…" : "load earlier history"}
            </button>
          </div>
        )}
        {hiddenEarlier > 0 && (
          <div className="earlier-bar">
            <button className="btn sm" onClick={() => setShowEarlier((n) => n + EARLIER_STEP)}>
              show {Math.min(EARLIER_STEP, hiddenEarlier)} earlier
            </button>
            <button className="btn ghost sm" onClick={() => setShowEarlier(Infinity)}>
              show all {hiddenEarlier} earlier
            </button>
          </div>
        )}
        <TimesContext.Provider value={showTimes}>{renderMode === "replies" ? renderReplies(visibleItems) : renderGrouped(visibleItems, renderMode === "console")}</TimesContext.Provider>
      </div>

      <div className="status-line">
        <span className="status-left mono">
          {!subagent && <GoalChip goal={agent?.summary?.goal} />}
          {busy ? (
            <>
              <span className="working">
                {workSecs !== null ? `working ${workSecs}s` : "working…"}
              </span>
              {lastTool && <span className="status-tool" title="the last tool it ran">· {lastTool}</span>}
              {statusNote && <span className="status-note">{statusNote}</span>}
              {!subagent && agent?.summary?.watch && <WatchLine name={name} harness={agent.harness} watch={agent.summary.watch} compact />}
              {/* One interrupt: the head's ⏸, which a subagent's view
                  does not draw; there, this one stands in. */}
              {subagent && (
                <button
                  className="btn-interrupt"
                  onClick={() => void interrupt()}
                  disabled={interrupting}
                >
                  {interrupting ? "interrupting…" : "interrupt"}
                </button>
              )}
            </>
          ) : (
            <>
              {agent?.summary?.limit ? (
                <LimitLine name={name} limit={agent.summary.limit} harness={agent.harness} node={agent.remote ? agent.node : null} onContinueNow={() => void send(CONTINUE_TEXT)} />
              ) : (
                <span className="dim">{lastTurn ? `last turn: ${lastTurn.subtype}` : "idle"}</span>
              )}
              {statusNote && <span className="status-note">{statusNote}</span>}
              {agent?.spawn_note && !noteDismissed && (
                <span className="status-note" title={agent.spawn_note}>
                  {agent.spawn_note.split(" — ")[0]}
                  <button className="status-note-x" onClick={() => dismissNote()} title="dismiss" aria-label="dismiss this note">×</button>
                </span>
              )}
            </>
          )}
          {backgroundLabel(agent?.activities) && (
            <button className="status-activity" onClick={() => setActivitySignal((n) => n + 1)} title="see what is running in the background, and stop it">
              · {backgroundLabel(agent?.activities)}
            </button>
          )}
        </span>
        {actionError && <span className="error-text">{actionError}</span>}
        <LastReply at={lastReplyAt} />
        <UsagePopover agent={name} liveCost={lastTurn?.costUsd ?? null} />
      </div>

      {!subagent && <div className="composer">
        {acOpen && (
          <div className="ac-pop" role="listbox" aria-label="slash commands">
            <div className="ac-list">
            {acMatches.map((c, i) => {
              // Grouped by where a command comes from: skills ($name), a
              // plugin (namespace:command), or the harness's own.
              const sourceOf = (x: SlashCommand) => (x.name.startsWith("$") ? "skills" : x.name.includes(":") ? "plugins" : "commands");
              const src = sourceOf(c);
              const head = i === 0 || sourceOf(acMatches[i - 1]!) !== src;
              return (
              <Fragment key={c.name}>
              {head && <div className="ac-group label">{src}</div>}
              <div
                role="option"
                aria-selected={i === acIdx}
                className={i === acIdx ? "ac-item sel" : "ac-item"}
                ref={(el) => {
                  // Arrow keys move the selection; keep it visible in the
                  // scrolling list.
                  if (el && i === acIdx) el.scrollIntoView({ block: "nearest" });
                }}
                onMouseDown={(e) => {
                  e.preventDefault();
                  pickCommand(c);
                }}
                onMouseEnter={() => setAcIdx(i)}
              >
                <span className="mono ac-name">{c.name.startsWith("$") ? c.name : `/${c.name}`}</span>
                {c.argumentHint && <span className="mono ac-args">{c.argumentHint}</span>}
                {c.description && <span className="ac-desc">{c.description}</span>}
              </div>
              </Fragment>
              );
            })}
            </div>
            <div className="ac-foot mono-meta">
              {acMatches.length} command{acMatches.length === 1 ? "" : "s"} · ↑↓ move · Tab/Enter pick · Esc close
            </div>
          </div>
        )}
        {attachments.length > 0 && (
          <div className="attach-row">
            {attachments.map((a) => (
              <span key={a.n} className={`attach-chip${a.size > ATTACH_MAX ? " over" : ""}`} title={`${a.name} · ${Math.round(a.size / 1024)} KB · marker [attachment ${a.n}: ${a.name}]`}>
                {a.preview ? <img src={a.preview} alt="" /> : <span className="attach-icon">📄</span>}
                <span className="mono attach-name">{a.n}: {a.name}</span>
                <span className="mono-meta">{Math.round(a.size / 1024)} KB</span>
                <button className="attach-x" onClick={() => removeAttachment(a.n)} title="remove">×</button>
              </span>
            ))}
            {attachOver && <span className="error-text mono-meta">too large: the limit is 8 MB per file and 24 MB in total</span>}
          </div>
        )}
        <WaitingNotes name={name} count={agent?.summary?.notes} />
        <QueuePanel name={name} items={queue} setItems={setQueue} paused={!!agent?.summary?.limit} />
        <div className="composer-box">
        <MentionField
          agent={name}
          ref={composerRef as React.Ref<HTMLTextAreaElement | HTMLInputElement>}
          value={draft}
          onChange={(e) => onDraftChange(e.target.value)}
          onKeyDown={composerKeyDown}
          onPaste={onComposerPaste}
          onDrop={onComposerDrop}
          onDragOver={(e) => e.preventDefault()}
          placeholder={
            exited
              ? "agent stopped"
              : busy
                ? agent?.harness === "codex" || agent?.harness === "agy"
                  ? "working… Enter steers this turn, Alt+Enter queues for after it"
                  : "working… Enter sends now, Alt+Enter queues for after this turn"
                : window.matchMedia("(max-width: 720px)").matches
                  ? `message @${bareName} — / for commands`
                  : `message @${name} — Enter sends, Shift+Enter for a newline, / for commands, % for work, ^ for files`
          }
          disabled={composerDisabled}
          rows={2}
          autoFocus={(!pane || pane.focused) && !touchFirst()}
        />
        {/* Readouts of state sit where you read them and open their own
            surface (docs/CONSOLE_STYLE.md); actions stay in ⋯. */}
        <div className="composer-tools">
          <label className="ct-btn ct-attach" title="attach files (pasting or dropping them works too)">
            <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true"><path d="M10.5 4.5 5.8 9.2a1.4 1.4 0 0 0 2 2l5-5a2.8 2.8 0 0 0-4-4l-5.1 5.1a4.2 4.2 0 0 0 6 6L14 9" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" /></svg>
            <input type="file" multiple hidden disabled={composerDisabled} onChange={(e) => { const f = Array.from(e.target.files ?? []); e.target.value = ""; if (f.length) void addFiles(f); }} />
            <span className="sr-only">attach files</span>
          </label>
          {(modelInUse || agent?.effort) && (
            <button type="button" className="ct-btn ct-readout mono" title="model and effort: open the agent's setup" onClick={() => openMenu()}>
              {modelInUse ?? "default model"}
              {agent?.effort ? ` · ${agent.effort}` : ""} ▾
            </button>
          )}
          {agent?.repo && (
            <button type="button" className="ct-btn ct-readout mono" title={`${agent.repo}: open the agent's files`} onClick={() => nav(`${base}/files`)}>
              {agent.repo.replace(/[\\/]+$/, "").split(/[\\/]/).pop()}/
            </button>
          )}
          {(agent?.git?.dirty ?? 0) > 0 && (
            <button type="button" className="ct-btn ct-readout mono" title={`${agent!.git!.dirty} uncommitted change${agent!.git!.dirty === 1 ? "" : "s"} in the repo: open Changes`} onClick={() => nav(`${base}/changes`)}>
              ±{agent!.git!.dirty}
            </button>
          )}
          <span className="spacer" />
          {busy && (
            <button
              type="button"
              className="ct-btn ct-queue"
              onClick={() => void queueDraft()}
              disabled={composerDisabled || !draft.trim()}
              title="Queue it for after this turn (Alt+Enter). Queued messages wait on the node and go one per turn."
            >
              queue
            </button>
          )}
          <button
            type="button"
            className="ct-send"
            onClick={() => void send()}
            disabled={composerDisabled || !draft.trim() || attachOver}
            title="send (Enter)"
            aria-label="send"
          >
            <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true"><path d="M8 13V3.5M3.8 7.6 8 3.4l4.2 4.2" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" /></svg>
          </button>
        </div>
        </div>
      </div>}
    </div>
  );
}

export default function Session() {
  const { name, agentId } = useParams<{ name: string; agentId?: string }>();
  if (!name) return <div className="page">no session name.</div>;
  // Keyed so switching agents fully resets transcript + socket state.
  return <SessionView key={`${name}:${agentId ?? ""}`} name={name} subagent={agentId} />;
}
