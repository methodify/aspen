// A project's views beside its desk (PROPOSALS-2026-11-A §A-6; 2026-12-D
// W4): the Brief (charter, decisions, team, notes), Files, and Search.
import { ProjectPlayer } from "../mediaPlayer";
import { ProjectDownloadButton, TEXT_MAX, tooLarge, VIEW_MAX } from "../fileDownload";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { hasModes, isExternal, isMedia, kindOf, MarkdownBody, Numbered, pageBlob, prettyJson, type FileKind } from "../fileBody";
import "./view.css";
import { Link, useSearchParams } from "react-router-dom";
import { agentPath } from "../agentRoutes";
import { PathPicker } from "../pathPicker";
import { api, type Agent, type Board, type ProjectLink, type ProjectActivityItem, type ProjectDecision, type ProjectFile, type ProjectFiles, type ProjectSearch, type SearchSession, type IndexHit, type SearchResult } from "../api";
import { IndexResults, SearchWaiting } from "../searchResults";
import { streamSearch, type SearchStream } from "../searchStream";
import { MemoryCard } from "./projectMemory";
import { AnswersCard } from "./projectAnswers";
import { CodeCard } from "./projectCode";
import { GoalCard } from "./projectGoal";
import { PatternsCard } from "./projectPatterns";
import { WorkBriefCard } from "./projectWork";
import { PeopleCard } from "./orgProject";
import { WatchLine } from "../watchMark";
import { Meter, presenceOf, relTime } from "../components";
import { findAgent } from "../agentAddr";
import { MentionField } from "../mentions";
import { fmtMessageTime } from "./sessionExtras";
import { behindSays, can, isClosed, roleSays, whoseIs } from "../yours";

export interface TeamMember {
  agent: string;
  /** The desk pane it sits in; absent for a benched member. */
  pane?: string;
  benched: boolean;
}

const bare = (n: string) => n.split("@")[0];

function lookup(agents: Agent[], name: string): Agent | undefined {
  return findAgent(agents, name);
}

/** The first line of an agent's charter: its role on the team. */
function roleOf(a: Agent | undefined): string | null {
  const c = a?.charter?.trim();
  if (c) return c.split("\n")[0]!.replace(/^#+\s*/, "").slice(0, 140);
  return a?.role ?? a?.title ?? null;
}

const EVENT_TEXT: Record<string, (d: Record<string, unknown>) => string> = {
  project_joined: (d) => `@${bare(String(d.agent ?? "?"))} joined`,
  project_left: (d) => `@${bare(String(d.agent ?? "?"))} left`,
  goal_wake: (d) => {
    const why: Record<string, string> = { low: "a member runs out of work", stage: "a stage to check", stuck: "something is stuck", nothing_left: "no work is left", answered: "an answer" };
    return `Aspen woke ${who(String(d.agent ?? ""))}: ${((d.why as string[] | undefined) ?? []).map((w) => why[w] ?? w).join(", ")}`;
  },
  project_goal: (d) => {
    const g = d.goal as { life?: string; claim?: { refused?: string }; stage_ok_at?: number } | null;
    const was = d.before as typeof g;
    const life = g?.life;
    if (life === "active" && was?.life === "active") {
      if (g?.claim && !was.claim) return "the lead says that the goal is met";
      if (g?.claim?.refused && !was.claim?.refused) return "the goal isn't met yet";
      if (g?.stage_ok_at !== was.stage_ok_at) return "the next stage can start";
    }
    return life === "met" ? "the goal was met" : life === "stopped" ? "the goal was ended" : life === "paused" ? "the goal was paused" : (d.before as { life?: string } | null)?.life === "paused" ? "the goal goes on" : d.before ? "the goal changed" : "a goal was set";
  },
  project_charter: (d) => (d.charter ? "the charter changed" : "the charter was cleared"),
  project_status: (d) => (d.to === "active" ? "the project resumed" : `the project was ${String(d.to)}`),
  project_renamed: (d) => `renamed from “${String(d.from)}”`,
  work_changed: (d) => {
    const st = String(d.status ?? "");
    const who = d.assignee ? ` (@${bare(String(d.assignee))})` : "";
    const verb = st === "done" ? "closed" : st === "in_progress" ? "in progress" : st === "blocked" ? "blocked" : st === "deferred" ? "deferred" : "open";
    return `${String(d.id ?? "?")} ${verb}: ${String(d.title ?? "")}${who}`;
  },
  project_deleted: () => "the project was deleted",
};

const who = (by: string) => (by === "operator" || by.startsWith("(") ? "you" : `@${bare(by)}`);

const mdLink = (href: string, children: ReactNode) => (
  <a href={href} target="_blank" rel="noreferrer">
    {children}
  </a>
);

/** The charter, rendered, with edit in place. */
function CharterCard({ board, readOnly, onSave }: { board: Board; readOnly: boolean; onSave: (value: string | null) => void }) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(board.charter ?? "");
  useEffect(() => {
    if (!editing) setDraft(board.charter ?? "");
  }, [board.charter, editing]);
  const charter = board.charter?.trim() ?? "";
  return (
    <section className="brief-card">
      <div className="brief-card-head">
        <span className="brief-card-title">Charter</span>
        <span className="mono-meta">read by each agent when it starts</span>
        <span className="spacer" />
        {!readOnly && !editing && (
          <button type="button" className="btn ghost sm" onClick={() => setEditing(true)} title="Agents see a change on their next turn. Saving does not prompt them.">
            edit
          </button>
        )}
        {editing && (
          <>
            <button type="button" className="btn ghost sm" onClick={() => { setDraft(board.charter ?? ""); setEditing(false); }}>discard</button>
            <button type="button" className="btn primary sm" onClick={() => { onSave(draft.trim() ? draft : null); setEditing(false); }}>save</button>
          </>
        )}
      </div>
      <div className="brief-card-body">
        {editing ? (
          <textarea
            className="project-textarea"
            autoFocus
            rows={14}
            value={draft}
            placeholder="What this project is for, how the team works, what done means. Each agent's own charter (its role) comes after it."
            onChange={(e) => setDraft(e.target.value)}
          />
        ) : charter ? (
          <MarkdownBody text={charter} img={(_src, alt) => <span className="dim">[{alt || "image"}]</span>} link={mdLink} />
        ) : (
          <div className="brief-empty">
            No charter yet. A charter says what the project is for, how the team works, and what done means.
            {!readOnly && <> To write one, select <b>edit</b>.</>}
          </div>
        )}
      </div>
    </section>
  );
}

/** The decisions the team pinned, oldest first and numbered, under the box
 *  that posts to the team (or posts and pins). */
function DecisionsCard({ board, readOnly, onChanged }: { board: Board; readOnly: boolean; onChanged: () => void }) {
  const [showOld, setShowOld] = useState(false);
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const all: ProjectDecision[] = board.decisions ?? [];
  const pinned = all.filter((d) => d.pinned !== false);
  const old = all.filter((d) => d.pinned === false);
  const pin = (d: ProjectDecision, on: boolean) => void api.projectDecisionPin(board.id, d.id, on).then(onChanged).catch(() => {});
  const send = (kind: "message" | "decision") => {
    const body = draft.trim();
    if (!body) return;
    setSending(true);
    setNote(null);
    api
      .projectPost(board.id, body, kind)
      .then((r) => {
        setDraft("");
        setNote(r.notes.join("; ") || (kind === "decision" ? "posted and pinned" : "posted to the team"));
        onChanged();
      })
      .catch((e) => setNote(e instanceof Error ? e.message : String(e)))
      .finally(() => setSending(false));
  };
  const row = (d: ProjectDecision, n: number | null) => (
    <div key={d.id} className={`brief-decision${n == null ? " old" : ""}`}>
      <span className="brief-decision-n mono">{n ?? "·"}</span>
      <div className="brief-decision-main">
        <div className="brief-decision-text">{d.text}</div>
        <div className="mono-meta">{who(d.by)} · {relTime(d.at)}{d.for_now ? " · for now, until you look at it" : ""}{d.instead ? " · you changed it" : ""}</div>
      </div>
      {!readOnly && !d.for_now && !d.instead && (
        <button type="button" className="btn ghost sm brief-decision-verb" onClick={() => pin(d, n == null)} title={n == null ? "Pin it again" : "Unpin it. It moves to the unpinned list."}>
          {n == null ? "pin again" : "unpin"}
        </button>
      )}
    </div>
  );
  return (
    <section className="brief-card">
      <div className="brief-card-head">
        <span className="brief-card-title">Decisions</span>
        <span className="mono-meta">{pinned.length} · pinned for every agent on the team</span>
      </div>
      {pinned.length === 0 && <div className="brief-card-body brief-empty">No decisions yet.{!readOnly && " To pin one for every agent, post it as a decision."}</div>}
      {pinned.map((d, i) => row(d, i + 1))}
      {old.length > 0 && (
        <button type="button" className="link mono-meta brief-more" onClick={() => setShowOld(!showOld)}>
          {showOld ? "hide" : "show"} unpinned ({old.length})
        </button>
      )}
      {showOld && old.map((d) => row(d, null))}
      {!readOnly && (
        <div className="brief-compose">
          <MentionField
            project={board.id}
            rows={2}
            value={draft}
            placeholder="A message to every agent on the team, on the project's thread. An idle agent starts a turn when it arrives."
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                e.preventDefault();
                send("message");
              }
            }}
          />
          <div className="brief-compose-row">
            <span className="mono-meta">{note ?? "agents' posts stay in Flow"}</span>
            <span className="spacer" />
            <button type="button" className="btn sm" disabled={sending || !draft.trim()} onClick={() => send("message")} title="Ctrl+Enter">
              post to the team
            </button>
            <button type="button" className="btn primary sm" disabled={sending || !draft.trim()} onClick={() => send("decision")} title="Post it, and pin it for every agent on the team">
              post as a decision
            </button>
          </div>
        </div>
      )}
    </section>
  );
}

/** The team: each member with its node, state, and desk or bench; the
 *  project's events, one line each, under it. */
function TeamCard({
  board,
  members,
  agents,
  attention,
  readOnly,
  reloadKey,
  onBench,
  onBringBack,
  onRemove,
  onAdd,
}: {
  board: Board;
  members: TeamMember[];
  agents: Agent[];
  attention: Set<string>;
  readOnly: boolean;
  reloadKey: number;
  onBench: (paneId: string) => void;
  onBringBack: (agent: string) => void;
  onRemove: (m: TeamMember) => void;
  onAdd: () => void;
}) {
  const [confirm, setConfirm] = useState<string | null>(null);
  const onDesk = members.filter((m) => !m.benched).length;
  const [events, setEvents] = useState<Extract<ProjectActivityItem, { kind: "event" }>[] | null>(null);
  const [allEvents, setAllEvents] = useState(false);
  const load = useCallback(
    () =>
      api
        .projectActivity(board.id)
        .then((r) => setEvents(r.items.filter((it): it is Extract<ProjectActivityItem, { kind: "event" }> => it.kind === "event").reverse()))
        .catch(() => setEvents([])),
    [board.id],
  );
  useEffect(() => {
    void load();
    const t = window.setInterval(() => void load(), 15_000);
    return () => window.clearInterval(t);
  }, [load, reloadKey]);
  const shown = allEvents ? events ?? [] : (events ?? []).slice(0, 5);
  return (
    <section className="brief-card">
      <div className="brief-card-head">
        <span className="brief-card-title">Team</span>
        <span className="mono-meta">{members.length} on the team · {onDesk} on the desk</span>
      </div>
      {members.length === 0 && <div className="brief-card-body brief-empty">No one on this project yet.</div>}
      {members.map((m) => {
        const a = lookup(agents, m.agent);
        const state = a?.live ? (a.turn_state === "busy" ? "busy" : a.summary?.limit ? "paused" : "idle") : "stopped";
        const name = bare(m.agent);
        const whose = whoseIs(board, m.agent);
        const closed = isClosed(board, m.agent);
        const removes = !readOnly && (!whose || can(board, "project.admin"));
        return (
          <div key={m.agent} className={`brief-member${m.benched ? " benched" : ""}`}>
            <Meter presence={presenceOf(a?.live ?? false, a?.turn_state ?? null)} />
            <div className="brief-member-who">
              {closed ? <span className="mono brief-member-name">@{name}</span> : <Link className="mono brief-member-name" to={agentPath(a?.name ?? m.agent, board.id)}>@{name}</Link>}
              <span className="brief-member-role" title={a?.charter ?? undefined}>{whose && `${whose}'s · `}{roleOf(a) ?? "no charter"}</span>
              {a?.summary?.watch && <WatchLine name={a.name} harness={a.harness} watch={a.summary.watch} />}
            </div>
            {attention.has(a?.name ?? m.agent) && <span className="rail-wait-pip" title="waiting on you" aria-label="waiting on you" />}
            <span className="chip mono">{a?.node ?? m.agent.split("@")[2] ?? "this node"}</span>
            <span className={`mono-meta brief-member-state ${state}`}>{state}{a?.last_active ? ` ${relTime(a.last_active)}` : ""}</span>
            {!closed && <span className="seg brief-member-place" role="group" aria-label={`where @${name} sits`}>
              <button
                type="button"
                className={m.benched ? "" : "on"}
                aria-pressed={!m.benched}
                disabled={readOnly || !m.benched}
                onClick={() => onBringBack(m.agent)}
                title="On the desk: shown as a pane."
              >
                desk
              </button>
              <button
                type="button"
                className={m.benched ? "on" : ""}
                aria-pressed={m.benched}
                disabled={readOnly || m.benched || !m.pane}
                onClick={() => m.pane && onBench(m.pane)}
                title="On the bench: still on the team and told project updates, but not shown on the desk and not started by &quot;start all&quot;."
              >
                bench
              </button>
            </span>}
            {removes &&
              (confirm === m.agent ? (
                <span className="brief-member-confirm">
                  <button type="button" className="btn sm" onClick={() => { setConfirm(null); onRemove(m); }}>remove</button>
                  <button type="button" className="btn ghost sm" onClick={() => setConfirm(null)}>keep</button>
                </span>
              ) : (
                <button type="button" className="ib brief-member-x" onClick={() => setConfirm(m.agent)} title="Take this agent off the project. It is told on its next turn, and it keeps running." aria-label={`remove @${name} from the team`}>
                  ×
                </button>
              ))}
          </div>
        );
      })}
      {!readOnly && can(board, "agent.run.read") && (
        <button type="button" className="brief-add" onClick={onAdd}>
          <span className="brief-add-plus">+</span> {can(board, "project.admin") ? "add an agent" : "add an agent of yours"} <span className="mono-meta">from anywhere on the mesh, or a new one</span>
        </button>
      )}
      {events && events.length > 0 && (
        <div className="brief-events">
          {shown.map((it, i) => (
            <div key={i} className="brief-event" title={new Date(it.ts * 1000).toLocaleString()}>
              <span className="brief-event-text">
                {(EVENT_TEXT[it.event] ?? ((d) => `${it.event} ${JSON.stringify(d)}`))(it.detail)}
              </span>
              <span className="mono-meta">{relTime(it.ts)}</span>
            </div>
          ))}
          {events.length > 5 && (
            <button type="button" className="link mono-meta brief-more" onClick={() => setAllEvents(!allEvents)}>
              {allEvents ? "show fewer" : `show all ${events.length}`}
            </button>
          )}
        </div>
      )}
    </section>
  );
}

/** The operator's notes: only you read them. Folded until opened. */
function NotesCard({ board, readOnly, onSave }: { board: Board; readOnly: boolean; onSave: (value: string | null) => void }) {
  const [draft, setDraft] = useState(board.notes ?? "");
  const [editing, setEditing] = useState(false);
  useEffect(() => {
    if (!editing) setDraft(board.notes ?? "");
  }, [board.notes, editing]);
  const saved = board.notes ?? "";
  const lines = saved.trim() ? saved.trim().split("\n").length : 0;
  return (
    <details className="brief-card brief-notes">
      <summary className="brief-card-head">
        <span className="brief-card-title">{board.yours ? "Notes" : "Your notes"}</span>
        <span className="mono-meta">{board.yours ? "everyone on the project can read them" : "only you"} · never sent to an agent{lines ? ` · ${lines} line${lines === 1 ? "" : "s"}` : ""}</span>
      </summary>
      <div className="brief-card-body">
        <textarea
          className="project-textarea"
          rows={8}
          value={draft}
          readOnly={readOnly}
          placeholder="Anything for your own reference: links, what to check next."
          onFocus={() => setEditing(true)}
          onChange={(e) => setDraft(e.target.value)}
        />
        {draft !== saved && !readOnly && (
          <div className="brief-compose-row">
            <span className="spacer" />
            <button type="button" className="btn ghost sm" onClick={() => { setDraft(saved); setEditing(false); }}>discard</button>
            <button type="button" className="btn primary sm" onClick={() => { onSave(draft.trim() ? draft : null); setEditing(false); }}>save</button>
          </div>
        )}
      </div>
    </details>
  );
}

/** The project's Brief (PROPOSALS-2026-12-D, W4): the charter and the
 *  decisions in one column; the team, its events, and your notes in the
 *  other. It replaces Team, Charter & notes, and Activity. */
export function BriefView({
  board,
  members,
  agents,
  attention,
  readOnly,
  onSave,
  onGoal,
  onChanged,
  reloadKey,
  onBench,
  onBringBack,
  onRemove,
  onAdd,
}: {
  board: Board;
  members: TeamMember[];
  agents: Agent[];
  attention: Set<string>;
  readOnly: boolean;
  onSave: (field: "charter" | "notes", value: string | null) => void;
  onGoal: (goal: NonNullable<Board["goal"]>) => Promise<unknown>;
  onChanged: () => void;
  reloadKey: number;
  onBench: (paneId: string) => void;
  onBringBack: (agent: string) => void;
  onRemove: (m: TeamMember) => void;
  onAdd: () => void;
}) {
  const fixed = (cap: string) => readOnly || !can(board, cap);
  const admin = fixed("project.admin");
  const says = roleSays(board);
  const behind = behindSays(board, fmtMessageTime);
  return (
    <div className="brief">
      {says && <p className="brief-role">{says}</p>}
      {behind && <p className="brief-role">{behind}</p>}
      <div className="brief-col">
        <GoalCard board={board} members={members} readOnly={admin} reloadKey={reloadKey} onSave={onGoal} onChanged={onChanged} />
        <CharterCard board={board} readOnly={admin} onSave={(v) => onSave("charter", v)} />
        <DecisionsCard board={board} readOnly={fixed("proposal.approve")} onChanged={onChanged} />
        <PatternsCard board={board} readOnly={admin} reloadKey={reloadKey} />
        {board.settings?.memory && <MemoryCard board={board} readOnly={fixed("memory.write")} reloadKey={reloadKey} />}
      </div>
      <div className="brief-col">
        <TeamCard
          board={board}
          members={members}
          agents={agents}
          attention={attention}
          readOnly={readOnly}
          reloadKey={reloadKey}
          onBench={onBench}
          onBringBack={onBringBack}
          onRemove={onRemove}
          onAdd={onAdd}
        />
        <PeopleCard board={board} />
        <AnswersCard board={board} agents={agents} readOnly={readOnly} reloadKey={reloadKey} />
        <CodeCard board={board} readOnly={readOnly} reloadKey={reloadKey} />
        {board.settings?.work && <WorkBriefCard board={board} reloadKey={reloadKey} />}
        <NotesCard board={board} readOnly={admin} onSave={(v) => onSave("notes", v)} />
      </div>
    </div>
  );
}

const size = (n: number) => (n < 1024 ? `${n} B` : n < 1024 * 1024 ? `${(n / 1024).toFixed(1)} KB` : `${(n / (1024 * 1024)).toFixed(1)} MB`);

/** A path inside the project, from a reference in `from` (a file there). */
function projectPath(from: string, rel: string): string {
  const base = rel.startsWith("/") ? [] : from.split("/").slice(0, -1);
  for (const part of rel.replace(/^\//, "").split("/")) {
    if (part === "" || part === ".") continue;
    if (part === "..") base.pop();
    else base.push(part);
  }
  return base.join("/");
}

/** An image a project document refers to: fetched from the project's files. */
function ProjectImg({ board, path, alt }: { board: Board; path: string; alt: string }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    let u: string | null = null;
    let stop = false;
    api
      .projectFileBlob(board.id, path)
      .then((b) => {
        if (stop) return;
        u = URL.createObjectURL(b);
        setUrl(u);
      })
      .catch(() => {});
    return () => {
      stop = true;
      if (u) URL.revokeObjectURL(u);
    };
  }, [board.id, path]);
  return url ? <img src={url} alt={alt} /> : <span className="mono-meta">[{alt || path}]</span>;
}

/** One file opened, read the way the file viewer reads it (fileBody.tsx):
 *  markdown rendered (or its source), JSON indented, text with line
 *  numbers, images and PDFs shown; text files can be edited. */
function FilePreview({ board, file, version, readOnly, onSaved, onOpen }: { board: Board; file: ProjectFile; version: string | null; readOnly: boolean; onSaved: () => void; onOpen: (path: string) => void }) {
  const [text, setText] = useState<string | null>(null);
  const [blobUrl, setBlobUrl] = useState<string | null>(null);
  const [kind, setKind] = useState<FileKind | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [edit, setEdit] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [mode, setMode] = useState<"rendered" | "source">("rendered");
  useEffect(() => {
    let url: string | null = null;
    let stop = false;
    setText(null);
    setBlobUrl(null);
    setKind(null);
    setErr(null);
    setEdit(null);
    const want = version ? file.history.find((h) => h.sha === version) : file;
    const named = kindOf("", file.path);
    if (want && isMedia(named)) return setKind(named);
    if (want && want.size > VIEW_MAX) return setErr(tooLarge(want.size));
    (want ? api.projectFileWhole(board.id, file.path, want, () => !stop) : api.projectFileBlob(board.id, file.path, version ?? undefined))
      .then(async (b) => {
        if (stop) return;
        const k = kindOf(b.type, file.path);
        setKind(k);
        if (k === "image" || k === "pdf") {
          url = URL.createObjectURL(k === "pdf" ? pageBlob(b, k) : b);
          setBlobUrl(url);
        } else if (k === "markdown" || k === "json" || k === "text") {
          if (b.size > TEXT_MAX) setErr(tooLarge(b.size));
          else setText(await b.text());
        } else setErr(`a binary file (${size(b.size)}). To open it, download it.`);
      })
      .catch((e) => !stop && setErr(e instanceof Error ? e.message : String(e)));
    return () => {
      stop = true;
      if (url) URL.revokeObjectURL(url);
    };
  }, [board.id, file.path, file.sha, version]);
  const save = () => {
    if (edit === null) return;
    setSaving(true);
    api
      .projectFileUpload(board.id, file.path, new Blob([edit], { type: "text/plain" }))
      .then(() => {
        setEdit(null);
        onSaved();
      })
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)))
      .finally(() => setSaving(false));
  };
  const body = (() => {
    const shown = version ? file.history.find((h) => h.sha === version) : file;
    if (isMedia(kind) && shown) return <ProjectPlayer project={board.id} path={file.path} version={shown} kind={kind} />;
    if (blobUrl && kind === "image") return <img src={blobUrl} alt={file.path} className="project-file-img" />;
    if (blobUrl && kind === "pdf") return <iframe className="view-frame project-file-frame" src={blobUrl} title={file.path} />;
    if (text === null) return null;
    if (kind === "markdown" && mode === "rendered")
      return (
        <MarkdownBody
          text={text}
          img={(src, alt) => (isExternal(src) ? <img src={src} alt={alt} /> : <ProjectImg board={board} path={projectPath(file.path, src)} alt={alt} />)}
          link={(href, children) =>
            isExternal(href) ? (
              <a href={href} target="_blank" rel="noreferrer">{children}</a>
            ) : (
              <button type="button" className="link" onClick={() => onOpen(projectPath(file.path, href.split("#")[0]))}>{children}</button>
            )
          }
        />
      );
    if (kind === "json" && mode === "rendered") return <Numbered text={prettyJson(text)} />;
    return <Numbered text={text} />;
  })();
  return (
    <div className="project-file-preview">
      {(version || hasModes(kind)) && edit === null && (
        <div className="project-compose-row">
          {version && <span className="mono-meta">an earlier version ({version.slice(0, 10)})</span>}
          <span style={{ flex: 1 }} />
          {hasModes(kind) && text !== null && (
            <span className="seg">
              <button type="button" className={mode === "rendered" ? "on" : ""} onClick={() => setMode("rendered")}>
                {kind === "json" ? "pretty" : "rendered"}
              </button>
              <button type="button" className={mode === "source" ? "on" : ""} onClick={() => setMode("source")}>
                source
              </button>
            </span>
          )}
        </div>
      )}
      {err && <div className="mono-meta">{err}</div>}
      {edit === null && body && <div className="project-file-body view-body">{body}</div>}
      {text !== null && edit === null && !readOnly && !version && (
        <button type="button" className="btn ghost sm" onClick={() => setEdit(text)}>
          edit
        </button>
      )}
      {edit !== null && (
        <>
          <textarea className="project-textarea mono" rows={16} value={edit} onChange={(e) => setEdit(e.target.value)} />
          <div className="project-compose-row">
            <span style={{ flex: 1 }} />
            <button type="button" className="btn ghost sm" onClick={() => setEdit(null)}>discard</button>
            <button type="button" className="btn primary sm" disabled={saving || edit === text} onClick={save}>save</button>
          </div>
        </>
      )}
    </div>
  );
}

/** A linked folder's settings: what can change after it's linked, and the
 *  parts that can't, to read. */
function LinkSettings({ board, link: l, onSaved, onClose }: { board: Board; link: ProjectLink; onSaved: (l: ProjectLink, failed: string[], deleted: string[]) => void; onClose: () => void }) {
  const [label, setLabel] = useState(l.label ?? "");
  const [cap, setCap] = useState(l.cap_mb ? String(l.cap_mb) : "");
  const [mirror, setMirror] = useState(!!l.mirror_deletes);
  // What to do with the deletes that wait, asked when deletes are turned on.
  const [clear, setClear] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const waiting = (l.pending_deletes ?? []).map((p) => p.path);
  const asks = mirror && !l.mirror_deletes && waiting.length > 0;
  const name = label.trim() || "linked folder";
  const many = waiting.length === 1 ? "1 file" : `${waiting.length} files`;
  const save = () => {
    setBusy(true);
    setErr(null);
    void api
      .projectLinkUpdate(board.id, l.id, {
        // Only what changed, so a save here keeps what someone else set.
        ...(label.trim() !== (l.label ?? "") ? { label: label.trim() } : {}),
        ...((Number(cap) || null) !== (l.cap_mb ?? null) ? { cap_mb: Number(cap) || null } : {}),
        ...(mirror !== !!l.mirror_deletes ? { mirror_deletes: mirror } : {}),
        // The files listed here, and no others that came to wait since.
        ...(asks && clear ? { delete_waiting: waiting } : {}),
      })
      .then((d) => onSaved(d.link, d.failed, asks && clear ? waiting : []))
      .catch((e) => (setErr(e instanceof Error ? e.message : String(e)), setBusy(false)));
  };
  return (
    <div className="project-link-form">
      <div className="mono-meta project-link-help">
        <span className="mono">{l.prefix}/</span> ↔ <span className="mono">{l.path}</span> on {l.node}. To change any of these, unlink the folder and link it again. Its files stay in both places.
      </div>
      <label className="mono-meta">
        display name
        <input className="input" value={label} onChange={(e) => setLabel(e.target.value)} placeholder="for example, SharePoint (empty: linked folder)" />
      </label>
      <label className="mono-meta">
        size limit (MB)
        <input className="input mono" inputMode="numeric" value={cap} onChange={(e) => setCap(e.target.value.replace(/[^0-9]/g, ""))} placeholder="2048" />
      </label>
      <label className="mono-meta">
        <input type="checkbox" checked={mirror} onChange={(e) => setMirror(e.target.checked)} /> deletes on the mesh delete the folder's copy too
      </label>
      <div className="mono-meta project-link-help">
        {mirror
          ? `When an agent or a person deletes a file under ${l.prefix}/, ${l.node} deletes it from the folder without asking.`
          : `When an agent or a person deletes a file under ${l.prefix}/, the folder keeps its copy until you confirm the delete here.`}
      </div>
      {asks && (
        <fieldset className="project-link-waiting">
          <legend className="mono-meta">{many} already deleted on the mesh, still in the folder</legend>
          <ul className="mono-meta mono">
            {waiting.map((p) => (
              <li key={p}>{l.prefix}/{p}</li>
            ))}
          </ul>
          <label className="mono-meta">
            <input type="radio" name={`waiting-${l.id}`} checked={!clear} onChange={() => setClear(false)} /> keep waiting for me to decide on each one
          </label>
          <label className="mono-meta">
            <input type="radio" name={`waiting-${l.id}`} checked={clear} onChange={() => setClear(true)} /> delete {many} from the folder when I save
          </label>
        </fieldset>
      )}
      {err && <div className="error-text mono-meta">{err}</div>}
      <div className="project-compose-row">
        <span style={{ flex: 1 }} />
        <button type="button" className="btn ghost sm" onClick={onClose}>cancel</button>
        <button type="button" className="btn primary sm" disabled={busy} onClick={save} title={`Save the settings of ${name}`}>{asks && clear ? `save and delete ${many}` : "save"}</button>
      </div>
    </div>
  );
}

/** Folders kept in sync with part of the project's files
 *  (PROPOSALS-2026-12-C): a SharePoint library synced by OneDrive, for
 *  example. Linked by the operator only, on the node that has the folder. */
function LinkedFolders({ board, readOnly, onChange }: { board: Board; readOnly: boolean; onChange: () => void }) {
  const [links, setLinks] = useState<ProjectLink[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [form, setForm] = useState<{ node: string; path: string; prefix: string; label: string; mirror: boolean; cap: string } | null>(null);
  const [picking, setPicking] = useState(false);
  const [nodes, setNodes] = useState<string[]>([]);
  const [self, setSelf] = useState("");
  const [unlink, setUnlink] = useState<string | null>(null);
  const [settings, setSettings] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const load = useCallback(
    () =>
      api
        .projectLinks(board.id)
        .then((d) => setLinks(d.links))
        .catch((e) => setErr(e instanceof Error ? e.message : String(e))),
    [board.id],
  );
  useEffect(() => {
    void load();
    const t = window.setInterval(() => void load(), 10_000);
    return () => window.clearInterval(t);
  }, [load]);
  useEffect(() => {
    if (form === null || nodes.length) return;
    void api
      .mesh()
      .then((m) => {
        setSelf(m.identity?.node ?? "");
        setNodes((m.peers ?? []).map((p) => p.node).filter((n) => !!n));
      })
      .catch(() => setNodes([]));
  }, [form, nodes.length]);
  const act = (l: ProjectLink, action: "delete" | "keep" | "download" | "rescan", path?: string) =>
    api
      .projectLinkAct(board.id, l.id, action, path)
      .then(() => (load(), onChange()))
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)));
  const add = () => {
    if (!form) return;
    setBusy(true);
    setErr(null);
    void api
      .projectLinkAdd(board.id, {
        node: form.node,
        path: form.path.trim(),
        prefix: form.prefix.trim() || undefined,
        label: form.label.trim() || undefined,
        mirror_deletes: form.mirror,
        cap_mb: Number(form.cap) > 0 ? Number(form.cap) : undefined,
      })
      .then(() => (setForm(null), load(), onChange()))
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)))
      .finally(() => setBusy(false));
  };
  if (!links) return null;
  if (links.length === 0 && readOnly) return null;
  return (
    <div className="project-links">
      <div className="project-text-head">
        <span className="label">linked folders</span>
        <span className="mono-meta">{links.length || ""}</span>
        <span style={{ flex: 1 }} />
        {!readOnly && form === null && (
          <button
            type="button"
            className="btn ghost sm"
            title="Keep a folder on one node in sync with part of the project's files, for example a SharePoint library that OneDrive syncs."
            onClick={() => setForm({ node: "", path: "", prefix: "", label: "", mirror: false, cap: "" })}
          >
            link a folder…
          </button>
        )}
      </div>
      {err && <div className="error-text mono-meta">{err}</div>}
      {form && (
        <div className="project-link-form">
          <label className="mono-meta">
            node
            <select className="ctl-select" value={form.node} onChange={(e) => setForm({ ...form, node: e.target.value })}>
              <option value="">{self ? `this node (${self})` : "this node"}</option>
              {nodes.map((n) => (
                <option key={n} value={n}>{n}</option>
              ))}
            </select>
          </label>
          <label className="mono-meta project-link-path">
            folder
            <input className="input mono" value={form.path} onChange={(e) => setForm({ ...form, path: e.target.value })} placeholder="C:\Users\you\Company\Site - Documents\Projects\Name" />
            <button type="button" className="btn ghost sm" onClick={() => setPicking(true)}>browse…</button>
          </label>
          <label className="mono-meta">
            project folder
            <input className="input mono" value={form.prefix} onChange={(e) => setForm({ ...form, prefix: e.target.value })} placeholder="for example, sharepoint (empty: the linked folder's own name)" />
          </label>
          <div className="mono-meta project-link-help">
            Where the linked files appear in the project: <span className="mono">{(form.prefix.trim() || "sharepoint")}/…</span> in this list, and <span className="mono">.aspen/projects/{board.name.toLowerCase().replace(/[^a-z0-9]+/g, "-")}/{form.prefix.trim() || "sharepoint"}/</span> in each agent's repo. What an agent writes there goes to the linked folder.
          </div>
          <label className="mono-meta">
            display name
            <input className="input" value={form.label} onChange={(e) => setForm({ ...form, label: e.target.value })} placeholder="for example, SharePoint (empty: linked folder)" />
          </label>
          <div className="mono-meta project-link-help">
            How this page and each file's history name the folder, for example &ldquo;{form.label.trim() || "SharePoint"} on {form.node || self || "this node"}&rdquo;.
          </div>
          <label className="mono-meta">
            size limit (MB)
            <input className="input mono" value={form.cap} onChange={(e) => setForm({ ...form, cap: e.target.value.replace(/[^0-9]/g, "") })} placeholder="2048" />
          </label>
          <label className="mono-meta" title="Off: a file deleted on the mesh stays in the folder until you confirm the delete here.">
            <input type="checkbox" checked={form.mirror} onChange={(e) => setForm({ ...form, mirror: e.target.checked })} /> deletes on the mesh delete the folder's copy too
          </label>
          <div className="mono-meta">
            You can change the name, the size limit, and what deletes do later, in the folder's settings. The node that has the folder checks and approves it. Files already in the folder and files already under that path in the project are merged; nothing is deleted.
          </div>
          <div className="project-compose-row">
            <span style={{ flex: 1 }} />
            <button type="button" className="btn ghost sm" onClick={() => setForm(null)}>cancel</button>
            <button type="button" className="btn primary sm" disabled={busy || !form.path.trim()} onClick={add}>link</button>
          </div>
          {picking && (
            <PathPicker
              node={form.node || undefined}
              mode="dir"
              start={form.path || undefined}
              title="The folder to link"
              onPick={(p) => {
                setForm({ ...form, path: p });
                setPicking(false);
              }}
              onClose={() => setPicking(false)}
            />
          )}
        </div>
      )}
      {links.map((l) => {
        const st = l.status;
        const pend = l.pending_deletes ?? [];
        const name = l.label || "linked folder";
        return (
          <div key={l.id} className="project-link">
            <div className="project-file-row">
              <span className="mono">{l.prefix}/</span>
              <span className="mono-meta">↔ {name} on {l.node}</span>
              {l.mirror_deletes && <span className="chip mono" title={`A file deleted on the mesh is deleted from ${name} too. To change this, open settings.`}>deletes too</span>}
              <span className="mono-meta project-link-where" title={l.path}>{l.path}</span>
              <span style={{ flex: 1 }} />
              {l.reachable === false ? (
                <span className="chip mono" title={`${l.node} did not answer; its last sync stands.`}>{l.node} away</span>
              ) : l.approved === false ? (
                <span className="chip mono" title="The node has no approval for this folder, so it does not sync it. To fix it, unlink it and link it again.">not approved</span>
              ) : st?.error ? (
                <span className="chip mono" title={st.error}>error</span>
              ) : st ? (
                <span className="mono-meta" title={new Date(st.scanned_at * 1000).toLocaleString()}>
                  {st.files} file{st.files === 1 ? "" : "s"} · checked {relTime(st.scanned_at)}
                </span>
              ) : (
                <span className="mono-meta">not checked yet</span>
              )}
              {!readOnly && (
                <button type="button" className="btn ghost sm" onClick={() => void act(l, "rescan")} title="Check the folder for changes now.">check now</button>
              )}
              {!readOnly && (
                <button
                  type="button"
                  className="btn ghost sm"
                  aria-expanded={settings === l.id}
                  disabled={l.reachable === false || l.approved === false}
                  title={l.reachable === false ? `${l.node} keeps this folder and did not answer. To change its settings, wait until ${l.node} is back.` : "Change its name, its size limit, and what a delete on the mesh does."}
                  onClick={() => setSettings(settings === l.id ? null : l.id)}
                >
                  settings…
                </button>
              )}
              {!readOnly &&
                (unlink === l.id ? (
                  <>
                    <button type="button" className="btn sm" onClick={() => void api.projectLinkRemove(board.id, l.id).then(() => (setUnlink(null), load(), onChange())).catch((e) => setErr(String(e)))}>unlink</button>
                    <button type="button" className="btn ghost sm" onClick={() => setUnlink(null)}>keep</button>
                  </>
                ) : (
                  <button type="button" className="btn ghost sm" onClick={() => setUnlink(l.id)} title="Stop syncing this folder. Its files stay in the folder and in the project.">unlink…</button>
                ))}
            </div>
            {settings === l.id && !readOnly && (
              <LinkSettings
                board={board}
                link={l}
                onClose={() => setSettings(null)}
                onSaved={(now, failed, deleted) => {
                  setSettings(null);
                  setErr(failed.length ? `Saved, but not deleted from the folder: ${failed.join("; ")}` : null);
                  setLinks((ls) => (ls ?? []).map((x) => (x.id === now.id ? { ...x, ...now, pending_deletes: (x.pending_deletes ?? []).filter((p) => !deleted.includes(p.path)) } : x)));
                  void load();
                  onChange();
                }}
              />
            )}
            {st?.error && <div className="mono-meta error-text">{st.error}</div>}
            {pend.length > 0 && (
              <div className="project-link-pending">
                <div className="mono-meta">
                  Deleted on the mesh, still in {name}. To remove them there, confirm each delete. To keep one, put it back in the project.
                </div>
                {pend.map((p) => (
                  <div key={p.path} className="project-file-row">
                    <span className="mono">{l.prefix}/{p.path}</span>
                    <span style={{ flex: 1 }} />
                    {!readOnly && (
                      <>
                        <button type="button" className="btn sm" onClick={() => void act(l, "delete", p.path)}>delete in {name}</button>
                        <button type="button" className="btn ghost sm" onClick={() => void act(l, "keep", p.path)}>put back</button>
                      </>
                    )}
                  </div>
                ))}
              </div>
            )}
            {(st?.offline.length ?? 0) > 0 && (
              <div className="project-link-pending">
                <div className="mono-meta">Only in the cloud, not downloaded to {l.node} yet, so not in the project. To add one, download it.</div>
                {st!.offline.map((p) => (
                  <div key={p} className="project-file-row">
                    <span className="mono">{p}</span>
                    <span style={{ flex: 1 }} />
                    {!readOnly && <button type="button" className="btn ghost sm" onClick={() => void act(l, "download", p)}>download</button>}
                  </div>
                ))}
              </div>
            )}
            {(st?.left_out ?? 0) > 0 && (
              <div className="mono-meta">
                {st!.left_out} {st!.left_out === 1 ? "file" : "files"} left out: the folder's files are at its size limit
              </div>
            )}
            {(st?.too_large.length ?? 0) > 0 && (
              <div className="mono-meta">Over the size limit, left out: {st!.too_large.join(", ")}</div>
            )}
          </div>
        );
      })}
    </div>
  );
}

/** The project's shared files (§5): every member's node keeps them, and
 *  each member's repo links them at `.aspen/projects/<slug>/`. */
export function FilesView({ board, readOnly }: { board: Board; readOnly: boolean }) {
  const [data, setData] = useState<ProjectFiles | null>(null);
  const [err, setErr] = useState<string | null>(null);
  // `?file=` (a search result) opens that file.
  const [params] = useSearchParams();
  const fileParam = params.get("file");
  const [open, setOpen] = useState<{ path: string; version: string | null; history: boolean } | null>(fileParam ? { path: fileParam, version: null, history: false } : null);
  useEffect(() => {
    if (fileParam) setOpen({ path: fileParam, version: null, history: false });
  }, [fileParam]);
  const [confirm, setConfirm] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [newPath, setNewPath] = useState<string | null>(null);
  const [drag, setDrag] = useState(false);
  const input = useRef<HTMLInputElement | null>(null);
  const load = useCallback(
    () =>
      api
        .projectFiles(board.id)
        .then((d) => (setData(d), setErr(null)))
        .catch((e) => setErr(e instanceof Error ? e.message : String(e))),
    [board.id],
  );
  useEffect(() => {
    void load();
    const t = window.setInterval(() => void load(), 10_000);
    return () => window.clearInterval(t);
  }, [load]);
  const upload = async (files: FileList | File[]) => {
    for (const f of Array.from(files)) {
      setBusy(`uploading ${f.name}…`);
      try {
        await api.projectFileUpload(board.id, f.name, f);
      } catch (e) {
        setErr(`${f.name}: ${e instanceof Error ? e.message : String(e)}`);
      }
    }
    setBusy(null);
    void load();
  };
  const files = [...(data?.files ?? [])].sort((a, b) => a.path.localeCompare(b.path));
  return (
    <div
      className={`project-files${drag ? " drag" : ""}`}
      onDragOver={(e) => {
        if (readOnly) return;
        e.preventDefault();
        setDrag(true);
      }}
      onDragLeave={() => setDrag(false)}
      onDrop={(e) => {
        e.preventDefault();
        setDrag(false);
        if (!readOnly && e.dataTransfer.files.length) void upload(e.dataTransfer.files);
      }}
    >
      <div className="project-text-head">
        <span className="label">files</span>
        <span className="mono-meta">
          {data ? `${files.length} · ${size(data.total)} of ${size(data.limit)}` : ""}
          {data?.folder ? ` · here at ${data.folder}` : ""}
        </span>
        <span style={{ flex: 1 }} />
        {busy && <span className="mono-meta">{busy}</span>}
        {!readOnly && (
          <>
            <button type="button" className="btn ghost sm" onClick={() => setNewPath(newPath === null ? "notes.md" : null)}>new text file</button>
            <button type="button" className="btn sm" onClick={() => input.current?.click()}>upload</button>
            <input ref={input} type="file" multiple hidden onChange={(e) => e.target.files && void upload(e.target.files)} />
          </>
        )}
      </div>
      <div className="mono-meta project-files-hint">
        Each agent's node keeps a copy. Each agent finds them in its repo at <span className="mono">.aspen/projects/…</span> (ignored by git), and a change there reaches the others within seconds.
      </div>
      <LinkedFolders board={board} readOnly={readOnly} onChange={() => void load()} />
      {newPath !== null && (
        <form
          className="project-compose-row"
          onSubmit={(e) => {
            e.preventDefault();
            const p = newPath.trim();
            if (!p) return;
            void api
              .projectFileUpload(board.id, p, new Blob([""], { type: "text/plain" }))
              .then(() => {
                setNewPath(null);
                setOpen({ path: p, version: null, history: false });
                return load();
              })
              .catch((er) => setErr(er instanceof Error ? er.message : String(er)));
          }}
        >
          <input className="input mono" value={newPath} onChange={(e) => setNewPath(e.target.value)} placeholder="specs/api.md" autoFocus />
          <button type="submit" className="btn primary sm">create</button>
          <button type="button" className="btn ghost sm" onClick={() => setNewPath(null)}>cancel</button>
        </form>
      )}
      {err && <div className="error-text mono-meta">{err}</div>}
      {data && files.length === 0 && <div className="empty">no files yet. Upload files or drop them here, or an agent writes one.</div>}
      {files.map((f) => {
        const isOpen = open?.path === f.path;
        return (
          <div key={f.path} className={`project-file${isOpen ? " open" : ""}`}>
            <div className="project-file-row">
              <button type="button" className="link mono project-file-path" onClick={() => setOpen(isOpen ? null : { path: f.path, version: null, history: false })}>
                {f.path}
              </button>
              {(board.links ?? []).some((l) => f.path.startsWith(`${l.prefix}/`)) && (
                <span className="chip mono" title={(() => {
                  const l = (board.links ?? []).find((x) => f.path.startsWith(`${x.prefix}/`));
                  return l ? `Kept in sync with ${l.label || "a linked folder"} on ${l.node}.` : "";
                })()}>linked</span>
              )}
              {f.conflict && <span className="chip mono" title="Conflict copy: this file and the original were changed at the same time, so this version was saved under a new name. Both versions are kept.">conflict copy</span>}
              {f.here === false && <span className="mono-meta" title={`The file is on ${f.node}. It is copied here when you open it.`}>not here yet</span>}
              <span className="mono-meta">{size(f.size)}</span>
              <span className="mono-meta" title={f.edited_by ? `by ${f.edited_by.name} on ${f.edited_by.node}` : undefined}>
                {who(f.by)}
                {f.via ? `, via ${f.via}` : ""}
              </span>
              <span className="mono-meta" title={new Date(f.at * 1000).toLocaleString()}>{relTime(f.at)}</span>
              <span style={{ flex: 1 }} />
              <ProjectDownloadButton project={board.id} file={f} onError={setErr} />
              {f.history.length > 0 && (
                <button type="button" className="btn ghost sm" onClick={() => setOpen({ path: f.path, version: null, history: !(isOpen && open?.history) })}>
                  history · {f.history.length}
                </button>
              )}
              {!readOnly &&
                (confirm === f.path ? (
                  <>
                    <button type="button" className="btn sm" onClick={() => void api.projectFileDelete(board.id, f.path).then(() => (setConfirm(null), load())).catch((e) => setErr(String(e)))}>delete</button>
                    <button type="button" className="btn ghost sm" onClick={() => setConfirm(null)}>keep</button>
                  </>
                ) : (
                  <button type="button" className="btn ghost sm" onClick={() => setConfirm(f.path)} title="Delete it from every agent's copy. Its history is kept, so you can restore it.">delete…</button>
                ))}
            </div>
            {isOpen && open?.history && (
              <div className="project-file-history">
                {f.history.map((h) => (
                  <div key={h.sha + h.at} className="project-file-row">
                    <button type="button" className="link mono-meta" onClick={() => setOpen({ path: f.path, version: h.sha, history: true })}>
                      {new Date(h.at * 1000).toLocaleString()}
                    </button>
                    <span className="mono-meta">{size(h.size)}</span>
                    <span className="mono-meta">{who(h.by)}</span>
                    <span style={{ flex: 1 }} />
                    {!readOnly && (
                      <button type="button" className="btn ghost sm" onClick={() => void api.projectFileRestore(board.id, f.path, h.sha).then(() => (setOpen({ path: f.path, version: null, history: false }), load())).catch((e) => setErr(String(e)))}>
                        restore
                      </button>
                    )}
                  </div>
                ))}
              </div>
            )}
            {isOpen && (
              <FilePreview
                board={board}
                file={f}
                version={open?.version ?? null}
                readOnly={readOnly}
                onSaved={() => void load()}
                onOpen={(p) => {
                  if (files.some((x) => x.path === p)) setOpen({ path: p, version: null, history: false });
                  else setErr(`${p} is not one of this project's files`);
                }}
              />
            )}
          </div>
        );
      })}
    </div>
  );
}

/** Search within the project: its members' transcripts, its files and its
 *  team thread (A-8). */
export function SearchView({ board, members }: { board: Board; members: string[] }) {
  const [q, setQ] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [res, setRes] = useState<{ q: string; mine: ProjectSearch; sessions: SearchSession[]; self: string } | null>(null);
  // From the index (PROPOSALS-2026-12-I §I1): every kind, ranked.
  const [ranked, setRanked] = useState<{ q: string; results: IndexHit[]; self: string } | null>(null);
  // The streamed answer so far, for the "waiting on" line (w-771b).
  const [live, setLive] = useState<SearchResult | null>(null);
  const stream = useRef<SearchStream | null>(null);
  useEffect(() => () => stream.current?.stop(), []);
  const run = (e: React.FormEvent) => {
    e.preventDefault();
    const needle = q.trim();
    if (needle.length < 2) return;
    setBusy(true);
    setErr(null);
    setRes(null);
    setRanked(null);
    setLive(null);
    stream.current?.stop();
    // A member is `bare@repo@node` (or `bare@repo` on this node).
    const keys = new Set(members);
    // Each node's results join as it answers; a replaced search's late
    // words land nowhere.
    const s: SearchStream = streamSearch(needle, { limit: 200, project: board.id }, (r) => {
      if (stream.current !== s) return;
      setLive(r);
      if (r.results) setRanked({ q: needle, results: r.results, self: r.self });
    });
    stream.current = s;
    s.done
      .then((r) => {
        if (stream.current !== s || r.results) return;
        // A node before the index: the project's files and thread, and
        // the members' transcripts.
        setRanked(null);
        return Promise.all([api.projectSearch(board.id, needle), api.search(needle, { limit: 200 })]).then(([mine, all]) => {
        const sessions = all.sessions.filter((s) => s.agent && (keys.has(`${s.agent}@${s.node}`) || keys.has(s.agent)));
        setRes({ q: needle, mine, sessions, self: all.self });
        });
      })
      .catch((er) => {
        if (stream.current === s) setErr(er instanceof Error ? er.message : String(er));
      })
      .finally(() => {
        if (stream.current === s) setBusy(false);
      });
  };
  const waiting = !!live && !!live.job && !live.done;
  const nothing = res && res.mine.files.length === 0 && res.mine.messages.length === 0 && res.sessions.length === 0;
  return (
    <div className="project-search">
      <form className="project-compose-row" onSubmit={run}>
        <input className="input" value={q} onChange={(e) => setQ(e.target.value)} placeholder="search the transcripts, files, decisions, work, notes, and messages" autoFocus />
        <button type="submit" className="btn primary sm" disabled={busy || q.trim().length < 2}>{busy ? "searching…" : "search"}</button>
      </form>
      {err && <div className="error-text mono-meta">{err}</div>}
      <SearchWaiting res={live} onStop={() => stream.current?.stop()} />
      {ranked && !waiting && ranked.results.length === 0 && <div className="empty">Nothing in this project mentions “{ranked.q}”.</div>}
      {ranked && ranked.results.length > 0 && <IndexResults results={ranked.results} self={ranked.self} showProject={false} />}
      {nothing && <div className="empty">nothing in this project mentions “{res.q}”</div>}
      {res && res.mine.files.length > 0 && (
        <div className="project-search-group">
          <div className="label">files</div>
          {res.mine.files.map((f) => (
            <div key={f.path} className="project-search-hit">
              <span className="mono">{f.path}</span>
              {f.lines.map((l) => (
                <div key={l.n} className="mono-meta">
                  {l.n}: {l.text}
                </div>
              ))}
            </div>
          ))}
        </div>
      )}
      {res && res.mine.messages.length > 0 && (
        <div className="project-search-group">
          <div className="label">team thread</div>
          {res.mine.messages.map((m, i) => (
            <div key={i} className="project-search-hit">
              <span className="mono">{who(m.sender)}</span> <span className="mono-meta">{relTime(m.created_at)}</span>
              <div>{m.body.length > 300 ? `${m.body.slice(0, 300)}…` : m.body}</div>
            </div>
          ))}
        </div>
      )}
      {res && res.sessions.length > 0 && (
        <div className="project-search-group">
          <div className="label">transcripts</div>
          {res.sessions.map((s) => {
            const name = s.node === res.self ? s.agent! : `${s.agent}@${s.node}`;
            return (
              <div key={`${s.node}:${s.session_id}`} className="project-search-hit">
                <Link className="mono" to={agentPath(name, board.id)}>@{bare(s.agent!)}</Link> <span className="mono-meta">{s.title ?? ""}</span>
                {s.hits.slice(0, 3).map((h, i) => (
                  <Link key={i} className="project-search-line" to={`${agentPath(name, board.id)}${h.uuid ? `?at=${encodeURIComponent(h.uuid)}` : ""}`}>
                    {h.snippet.before}
                    <mark>{h.snippet.match}</mark>
                    {h.snippet.after}
                  </Link>
                ))}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
