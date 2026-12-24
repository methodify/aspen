// A project's Work view (PROPOSALS-2026-12-G §G1): the work ledger the
// team works from. Items sync to every node; agents use the work_* tools,
// and you use this view. Requests from other projects sit apart until a
// member or you accepts or declines them (PROPOSALS-2026-12-I §I3).
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { personKey, usePeople, whoLabel } from "../people";
import { Link, useSearchParams } from "react-router-dom";
import "./work.css";
import { api, type Board, type WorkItem, type WorkKind, type WorkRequestInfo, type WorkStatus } from "../api";
import { Modal } from "../channels";
import { MarkdownBody } from "../fileBody";
import { Segmented } from "../pageHead";
import { relTime } from "../components";
import { MentionField } from "../mentions";
import { StandardAnswer } from "./standardAnswer";
import { NOBODY, WorkTimeline } from "./workTimeline";

/** Minutes a member is idle before it's asked to go on. */
export const NUDGE_STEPS = [5, 10, 15, 30];
export const NUDGE_MIN = 5;

type Filter = "ready" | "progress" | "blocked" | "open" | "done" | "all";
type View = "list" | "timeline";
/** Where items came from: being a request is part of what an item is, not
 *  a status, so it filters beside the status tabs instead of being one. */
type Source = "all" | "from" | "sent";
const VIEW_KEY = "aspen.work.view";

const STATUS_LABEL: Record<WorkStatus, string> = {
  open: "open",
  in_progress: "in progress",
  blocked: "blocked",
  deferred: "deferred",
  done: "done",
};

export const bare = (n: string) => (n === "operator" ? "you" : n === "aspen" ? "Aspen" : `@${n.split("@")[0]}`);
/** An agent as the ledger names it: name@repo, without the node. */
export const agentKey = (n: string) => n.split("@").slice(0, 2).join("@");

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** Whether something open still blocks it. */
function waitingOn(w: WorkItem, all: WorkItem[]): string[] {
  return (w.blocks ?? []).filter((b) => {
    const x = all.find((i) => i.id === b);
    return x && x.status !== "done";
  });
}

export function WorkView({
  board,
  members,
  readOnly,
  onSettings,
}: {
  board: Board;
  members: string[];
  readOnly: boolean;
  onSettings: (patch: Partial<NonNullable<Board["settings"]>>) => void;
}) {
  const [items, setItems] = useState<WorkItem[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [view, setViewState] = useState<View>(() => (localStorage.getItem(VIEW_KEY) === "timeline" ? "timeline" : "list"));
  const [filter, setFilter] = useState<Filter>(() => (view === "timeline" ? "all" : "open"));
  const [who, setWho] = useState("");
  const [source, setSource] = useState<Source>("all");
  const setView = (v: View) => {
    setViewState(v);
    localStorage.setItem(VIEW_KEY, v);
    // A chain is mostly done items, so the timeline opens on everything.
    if (v === "timeline" && filter === "open") setFilter("all");
    if (v === "list" && filter === "all") setFilter("open");
  };
  const people = usePeople();
  const [open, setOpen] = useState<string | null>(null);
  // `?item=` (a search result) opens that item, in the list that holds it.
  const [params] = useSearchParams();
  const itemParam = params.get("item");
  const [adding, setAdding] = useState(false);
  const [asking, setAsking] = useState(false);
  const [sent, setSent] = useState<Awaited<ReturnType<typeof api.workSent>>["items"]>([]);
  const [note, setNote] = useState<string | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const off = !board.settings?.work;

  const load = useCallback(() => {
    api
      .projectWork(board.id)
      .then((r) => {
        setItems(r.items);
        setErr(null);
      })
      .catch((e) => setErr(errText(e)));
    api
      .workSent(board.id)
      .then((r) => setSent(r.items))
      .catch(() => {});
  }, [board.id]);
  useEffect(() => {
    load();
    const t = window.setInterval(load, 5000);
    return () => window.clearInterval(t);
  }, [load]);

  const everything = items ?? [];
  // Open requests from other projects aren't the team's work yet.
  const requests = everything.filter((w) => w.kind === "request" && w.status !== "done");
  const all = everything.filter((w) => !(w.kind === "request" && w.status !== "done"));
  // Accepted requests: ordinary items that remember who asked.
  const fromOthers = all.filter((w) => !!w.metadata?.request);
  const hasRequests = requests.length > 0 || fromOthers.length > 0 || sent.length > 0;
  // What the status tabs count and list: this project's items, the ones
  // other projects asked for, or the ones this project asked of others.
  const scope: WorkItem[] = source === "sent" ? sent : source === "from" ? fromOthers : all;
  const lookup: WorkItem[] = source === "sent" ? sent : all;
  useEffect(() => {
    if (!itemParam) return;
    const w = all.find((x) => x.id === itemParam);
    if (!w) return;
    setSource("all");
    setFilter(w.status === "done" ? "done" : "open");
    setOpen(itemParam);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [itemParam, all.length]);
  const counts = useMemo(() => {
    const c = { ready: 0, progress: 0, blocked: 0, open: 0, done: 0, all: scope.length };
    for (const w of scope) {
      if (w.status === "done") c.done++;
      else c.open++;
      if (w.status === "in_progress") c.progress++;
      if (w.status === "blocked" || (w.status === "open" && waitingOn(w, lookup).length > 0)) c.blocked++;
      if (w.ready) c.ready++;
    }
    return c;
  }, [scope, lookup]);

  const shown = useMemo(() => {
    let l = scope.filter((w) => {
      switch (filter) {
        case "ready":
          return !!w.ready;
        case "progress":
          return w.status === "in_progress";
        case "blocked":
          return w.status === "blocked" || (w.status === "open" && waitingOn(w, lookup).length > 0);
        case "open":
          return w.status !== "done";
        case "done":
          return w.status === "done";
        case "all":
          return true;
      }
    });
    if (who && source !== "sent") l = l.filter((w) => (who === "-" ? !w.assignee : (w.assignee ? agentKey(w.assignee) : "") === who));
    return [...l].sort((a, b) =>
      filter === "done" ? b.edited - a.edited : a.priority - b.priority || a.at - b.at,
    );
  }, [scope, lookup, filter, who, source]);

  // Members come as name@repo@node and the ledger keeps name@repo, so
  // one agent would show twice; keep one entry for each name@repo.
  // Work goes to the team as it is now (w-a5e9): an agent removed from the
  // project is no longer offered, though the filter still finds its items.
  const team = useMemo(() => [...new Set(members.map(agentKey))].sort(), [members]);
  const assignees = useMemo(() => {
    const s = new Set<string>(team);
    for (const w of all) if (w.assignee) s.add(agentKey(w.assignee));
    return [...s].sort();
  }, [all, team]);

  const save = (w: WorkItem, patch: Parameters<typeof api.projectWorkUpdate>[2]) =>
    api
      .projectWorkUpdate(board.id, w.id, patch)
      .then((r) => {
        setItems((cur) => (cur ?? []).map((x) => (x.id === w.id ? { ...r.item, ready: x.ready } : x)));
        load();
      })
      .catch((e) => setErr(errText(e)));

  async function importFile(f: File) {
    setNote(null);
    try {
      const r = await api.projectWorkImport(board.id, await f.text());
      setNote(`Imported from ${f.name}: ${r.added} added, ${r.updated} updated.`);
      load();
    } catch (e) {
      setErr(errText(e));
    }
  }

  async function exportFile() {
    try {
      const b = await api.projectWorkExport(board.id);
      const url = URL.createObjectURL(b);
      const a = document.createElement("a");
      a.href = url;
      a.download = `${board.name || "project"}-issues.jsonl`;
      a.click();
      window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
    } catch (e) {
      setErr(errText(e));
    }
  }

  if (off) {
    return (
      <div className="work">
        <div className="work-empty">
          Work items are off for this project. When they are on, the team works from a list of items: you add and assign them here, and agents list, claim and close them with their work tools.
          {all.length > 0 && ` The project already holds ${all.length} item${all.length === 1 ? "" : "s"}; they come back as they were.`}
        </div>
        {!readOnly && (
          <div>
            <button type="button" className="btn primary sm" onClick={() => onSettings({ work: true })}>
              turn on work items
            </button>
          </div>
        )}
      </div>
    );
  }
  return (
    <div className="work">
      <div className="work-head">
        <Segmented<Filter>
          label="which items"
          value={filter}
          onChange={setFilter}
          items={[
            { id: "open", label: `Open ${counts.open}`, title: "everything not done" },
            { id: "ready", label: `Ready ${counts.ready}`, title: "open, nothing blocking it, not deferred" },
            { id: "progress", label: `In progress ${counts.progress}` },
            { id: "blocked", label: `Blocked ${counts.blocked}`, title: "marked blocked, or waiting on an open item" },
            { id: "done", label: `Done ${counts.done}` },
            { id: "all", label: `All ${counts.all}` },
          ]}
        />
        {hasRequests && (
          <Segmented<Source>
            label="where items came from"
            value={source}
            onChange={setSource}
            items={[
              { id: "all", label: "All items", title: "Everything on this project's list" },
              {
                id: "from",
                label: `From other projects ${fromOthers.filter((w) => w.status !== "done").length + requests.length}`,
                title: "Items other projects asked this one for. The count is the open ones, and those still waiting for an answer.",
              },
              { id: "sent", label: `Sent ${sent.filter((w) => w.status !== "done").length}`, title: "Requests this project sent to others, and where each stands. The count is the open ones." },
            ]}
          />
        )}
        <select value={who} onChange={(e) => setWho(e.target.value)} aria-label="assignee" disabled={source === "sent"}>
          <option value="">anyone</option>
          <option value="-">nobody yet</option>
          {assignees.map((a) => (
            <option key={a} value={a}>{whoLabel(bare(a), people)}</option>
          ))}
        </select>
        <Segmented<View>
          label="how to show the items"
          value={view}
          onChange={setView}
          items={[
            { id: "list", label: "List" },
            { id: "timeline", label: "Timeline", title: "Bars show real time, claimed to closed. Arrows show what an item waits on." },
          ]}
        />
        <span className="spacer" />
        {!readOnly && (
          <>
            <button type="button" className="btn ghost sm" onClick={() => fileRef.current?.click()} title="Bring in items from a Beads issues.jsonl file">
              import from Beads…
            </button>
            <input
              ref={fileRef}
              type="file"
              accept=".jsonl,.json,application/x-ndjson"
              hidden
              onChange={(e) => {
                const f = e.target.files?.[0];
                e.target.value = "";
                if (f) void importFile(f);
              }}
            />
          </>
        )}
        <button type="button" className="btn ghost sm" onClick={() => void exportFile()} title="Download the items as Beads JSONL">
          export
        </button>
        {!readOnly && (
          <button type="button" className="btn ghost sm" onClick={() => setAsking(true)} title="Ask another project for work, without joining it">
            ask another project…
          </button>
        )}
        {!readOnly && (
          <button type="button" className="btn primary sm" onClick={() => setAdding(true)}>
            add item
          </button>
        )}
      </div>
      {!readOnly && (
        <div className="work-take">
          <label className="work-take-switch" title="When on, an idle member gets its next item from here and starts on it. An agent's own ⋯ menu can override this.">
            <input type="checkbox" checked={!!board.settings?.take_work} onChange={(e) => onSettings({ take_work: e.target.checked })} />
            Members take ready work when idle
          </label>
          <Segmented<"assigned_then_ready" | "assigned_only">
            label="what members take"
            value={board.settings?.take === "assigned_only" ? "assigned_only" : "assigned_then_ready"}
            onChange={(v) => onSettings({ take: v })}
            items={[
              { id: "assigned_then_ready", label: "Assigned, then ready", title: "Items assigned to the agent first, then unassigned ready items by priority" },
              { id: "assigned_only", label: "Assigned only", title: "Only items assigned to the agent" },
            ]}
          />
          <span className="mono-meta">{board.settings?.take_work ? "one item at a time per agent; permission prompts apply as always" : "off: agents take items only when you or they claim them"}</span>
        </div>
      )}
      {!readOnly && (
        <div className="work-take">
          <label className="work-take-switch" title="When a member stops with an item in progress, and nothing runs that would wake it, Aspen sends it one message: go on, or say on the item what you're waiting for. If it stops again, you get a notice.">
            <input type="checkbox" checked={!!board.settings?.nudge} onChange={(e) => onSettings({ nudge: e.target.checked })} />
            Members that stop with an item in progress are asked to go on
          </label>
          <Segmented<string>
            label="how long they're idle first"
            value={String(board.settings?.nudge_min ?? NUDGE_MIN)}
            onChange={(v) => onSettings({ nudge_min: Number(v) })}
            items={NUDGE_STEPS.map((m) => ({ id: String(m), label: `${m}m`, title: `After ${m} minutes idle` }))}
          />
          <span className="mono-meta">{board.settings?.nudge ? "one message for each stop; then you hear of it" : "off: a member that stops waits for you"}</span>
        </div>
      )}
      {err && <div className="error-bar">{err}</div>}
      {note && <div className="work-note mono-meta">{note}</div>}
      {requests.length > 0 && source !== "sent" && <Requests board={board} requests={requests} readOnly={readOnly} focus={itemParam} onDone={load} />}
      {source === "sent" ? (
        shown.length === 0 ? (
          <div className="work-empty">{sent.length === 0 ? "This project hasn't sent requests to other projects. To send one, use ask another project." : "No sent requests here."}</div>
        ) : (
          <section className="work-sent" aria-label="requests this project sent">
            {(shown as SentItem[]).map((w) => (
              <SentRow key={w.id} w={w} />
            ))}
          </section>
        )
      ) : items === null ? (
        <div className="work-empty">Loading…</div>
      ) : all.length === 0 ? (
        <div className="work-empty">
          No work items yet. Add what the team should do, and agents on the project can list, claim and close items with their work tools.
        </div>
      ) : shown.length === 0 ? (
        <div className="work-empty">{source === "from" && fromOthers.length === 0 ? "No item here came from another project yet. Requests waiting for an answer are above." : "No items here."}</div>
      ) : view === "timeline" ? (
        <WorkTimeline
          items={shown}
          all={all}
          laneLabel={(k) => (k === NOBODY ? "nobody yet" : whoLabel(bare(k), people))}
          onOpen={(id) => {
            setView("list");
            setFilter(all.find((x) => x.id === id)?.status === "done" ? "done" : "open");
            setWho("");
            setOpen(id);
          }}
        />
      ) : (
        <div className="work-list" role="list">
          {shown.map((w) => (
            <WorkRow
              key={w.id}
              w={w}
              all={all}
              assignees={team}
              open={open === w.id}
              readOnly={readOnly}
              onToggle={() => setOpen(open === w.id ? null : w.id)}
              onJump={(id) => {
                setFilter(all.find((x) => x.id === id)?.status === "done" ? "done" : "open");
                setWho("");
                setOpen(id);
              }}
              onSave={(p) => save(w, p)}
              onAnswered={load}
            />
          ))}
        </div>
      )}
      {source === "all" && <Sent items={sent} />}
      {asking && (
        <AskProject
          board={board}
          onClose={() => setAsking(false)}
          onSent={(w, to) => {
            setAsking(false);
            setNote(`Sent ${w.id} to \u201c${to}\u201d. Nobody there takes it until a member accepts it.`);
            load();
          }}
        />
      )}
      {adding && (
        <AddItem
          board={board}
          assignees={team}
          all={all}
          onClose={() => setAdding(false)}
          onAdded={(w) => {
            setAdding(false);
            setOpen(w.id);
            load();
          }}
        />
      )}
    </div>
  );
}

/** One item. `sub` and `lead` are for a list of several projects: a line under
 *  the title, and the project's name. `loading`: its text isn't here yet. */
export function WorkRow({
  w,
  all,
  lead,
  sub,
  quiet,
  loading,
  assignees,
  open,
  readOnly,
  onToggle,
  onJump,
  onSave,
  onAnswered,
}: {
  w: WorkItem;
  all: WorkItem[];
  lead?: ReactNode;
  sub?: ReactNode;
  /** Its assignee and status show only while it's open. */
  quiet?: boolean;
  loading?: boolean;
  assignees: string[];
  open: boolean;
  readOnly: boolean;
  onToggle: () => void;
  onJump: (id: string) => void;
  onSave: (p: Parameters<typeof api.projectWorkUpdate>[2]) => Promise<void>;
  onAnswered: () => void;
}) {
  const waits = waitingOn(w, all);
  const people = usePeople();
  const [edit, setEdit] = useState<{ title: string; body: string; blocks: string; labels: string } | null>(null);
  const [noteText, setNoteText] = useState("");
  const [closing, setClosing] = useState<string | null>(null);
  const done = w.status === "done";
  return (
    <div className={`work-row${open ? " open" : ""}${done ? " done" : ""}`} role="listitem">
      <div className="work-line">
        <button type="button" className="work-title-btn" onClick={onToggle} aria-expanded={open}>
          <span className={`work-pri p${w.priority} mono`} title="priority: 0 is most urgent">p{w.priority}</span>
          <span className="work-id mono">{w.id}</span>
          {w.kind !== "task" && <span className={`chip work-kind ${w.kind}`}>{w.kind}</span>}
          {w.metadata?.request && !(quiet && !open) && (
            <span className="chip work-from" title={`requested by ${senderText(w.metadata.request)}`}>
              from {w.metadata.request.from_project_name ? `\u201c${w.metadata.request.from_project_name}\u201d` : senderText(w.metadata.request)}
            </span>
          )}
          {sub ? (
            <span className="work-two">
              <span className="work-title">{w.title}</span>
              <span className="work-sub">{sub}</span>
            </span>
          ) : (
            <span className="work-title">{w.title}</span>
          )}
        </button>
        <span className="work-meta">
          {lead}
          {w.nobody_on_it && !quiet && (
            <span className="chip work-orphan" title="Its assignee is stopped. To hand it on, change who it is for, or set it back to open.">
              nobody on it
            </span>
          )}
          {waits.length > 0 && !done && !sub && (
            <span className="mono-meta work-waits" title="waiting on these open items">
              waits on{" "}
              {waits.map((b) => (
                <button key={b} type="button" className="link mono" onClick={() => onJump(b)}>
                  {b}
                </button>
              ))}
            </span>
          )}
          {quiet && !open ? null : readOnly || done ? (
            <span className="mono-meta">{w.assignee ? whoLabel(bare(w.assignee), people) : "nobody"}</span>
          ) : (
            <select
              className="work-assignee"
              value={w.assignee ? agentKey(w.assignee) : ""}
              onChange={(e) => void onSave({ assignee: e.target.value })}
              aria-label="assignee"
              title="who it is for"
            >
              <option value="">nobody</option>
              {(() => {
                const offered = [...new Set([...assignees, "operator", ...people.map(personKey)])];
                const cur = w.assignee ? agentKey(w.assignee) : "";
                return [
                  ...offered.map((a) => (
                    <option key={a} value={a}>{whoLabel(bare(a), people)}</option>
                  )),
                  // Who it is for now, though no longer on the project.
                  cur && !offered.includes(cur) ? (
                    <option key={cur} value={cur}>{whoLabel(bare(cur), people)} (not on the project)</option>
                  ) : null,
                ];
              })()}
            </select>
          )}
          {quiet && !open ? null : readOnly ? (
            <span className={`work-status ${w.status}`}>{STATUS_LABEL[w.status]}</span>
          ) : (
            <select
              className={`work-status ${w.status}`}
              value={w.status}
              onChange={(e) => {
                const s = e.target.value as WorkStatus;
                // One about a new version closes with an answer, in its details.
                if (s === "done" && w.metadata?.standard) {
                  if (!open) onToggle();
                } else if (s === "done") setClosing("");
                else void onSave({ status: s });
              }}
              aria-label="status"
            >
              {(Object.keys(STATUS_LABEL) as WorkStatus[]).map((s) => (
                <option key={s} value={s}>{STATUS_LABEL[s]}</option>
              ))}
            </select>
          )}
        </span>
      </div>
      {closing !== null && (
        <div className="work-close">
          <input
            autoFocus
            value={closing}
            placeholder="What was done, or why it won't be"
            onChange={(e) => setClosing(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && closing.trim()) void onSave({ status: "done", reason: closing.trim() }).then(() => setClosing(null));
              if (e.key === "Escape") setClosing(null);
            }}
          />
          <button type="button" className="btn sm" disabled={!closing.trim()} onClick={() => void onSave({ status: "done", reason: closing.trim() }).then(() => setClosing(null))}>
            close item
          </button>
          <button type="button" className="btn ghost sm" onClick={() => setClosing(null)}>cancel</button>
        </div>
      )}
      {open && (
        <div className="work-detail">
          <div className="mono-meta">
            added by {bare(w.by)} {relTime(w.at)} ago
            {w.edited > w.at + 1 ? ` · changed ${relTime(w.edited)} ago` : ""}
            {w.edited_by && w.edited > w.at + 1 ? ` by ${w.edited_by.name}` : ""}
            {w.via ? `, via ${w.via}` : ""}
            {w.parent ? ` · part of ${w.parent}` : ""}
            {w.found_from ? ` · found from ${w.found_from}` : ""}
            {!done && w.defer_until && w.defer_until * 1000 > Date.now() ? ` · put off until ${new Date(w.defer_until * 1000).toISOString().slice(0, 10)}` : ""}
            {w.labels && w.labels.length > 0 ? ` · ${w.labels.join(", ")}` : ""}
            {w.metadata?.request ? ` · requested by ${senderText(w.metadata.request)}${w.metadata.request.decided_by ? `, ${w.metadata.request.state} by ${bare(w.metadata.request.decided_by)}` : ""}` : ""}
          </div>
          {done && w.reason && <div className="work-reason">Closed: {w.reason}</div>}
          {edit ? (
            <div className="work-edit">
              <input value={edit.title} onChange={(e) => setEdit({ ...edit, title: e.target.value })} aria-label="title" />
              <textarea rows={8} value={edit.body} onChange={(e) => setEdit({ ...edit, body: e.target.value })} aria-label="body" placeholder="What done looks like, and anything the taker needs (markdown)" />
              <label className="work-field">
                <span className="label">Waits on</span>
                <input className="mono" value={edit.blocks} onChange={(e) => setEdit({ ...edit, blocks: e.target.value })} placeholder="w-3f9a, w-1c2d" />
              </label>
              <label className="work-field">
                <span className="label">Labels</span>
                <input value={edit.labels} onChange={(e) => setEdit({ ...edit, labels: e.target.value })} placeholder="backend, docs" />
              </label>
              <div className="work-actions">
                <span className="spacer" />
                <button type="button" className="btn ghost sm" onClick={() => setEdit(null)}>cancel</button>
                <button
                  type="button"
                  className="btn primary sm"
                  disabled={!edit.title.trim()}
                  onClick={() =>
                    void onSave({
                      title: edit.title.trim(),
                      body: edit.body,
                      blocks: split(edit.blocks),
                      labels: split(edit.labels),
                    }).then(() => setEdit(null))
                  }
                >
                  save
                </button>
              </div>
            </div>
          ) : (
            <>
              {loading ? <div className="work-empty-body">reading it…</div> : w.body.trim() ? <MarkdownBody
                  text={w.body}
                  img={(_src, alt) => <span className="dim">[{alt || "image"}]</span>}
                  link={(href, children) => (
                    <a href={href} target="_blank" rel="noreferrer">
                      {children}
                    </a>
                  )}
                /> : <div className="work-empty-body">No details.</div>}
              {!readOnly && !done && w.metadata?.standard && <StandardAnswer key={w.metadata.standard.version} project={w.project} about={w.metadata.standard} onDone={onAnswered} />}
              {!readOnly && (
                <div className="work-actions">
                  <select value={String(w.priority)} onChange={(e) => void onSave({ priority: Number(e.target.value) })} aria-label="priority">
                    {[0, 1, 2, 3].map((p) => (
                      <option key={p} value={p}>priority {p}{p === 0 ? " (most urgent)" : ""}</option>
                    ))}
                  </select>
                  <select value={w.kind} onChange={(e) => void onSave({ kind: e.target.value as WorkKind })} aria-label="kind">
                    <option value="task">task</option>
                    <option value="bug">bug</option>
                    <option value="question">question</option>
                  </select>
                  <span className="spacer" />
                  <button type="button" className="btn ghost sm" onClick={() => setEdit({ title: w.title, body: w.body, blocks: (w.blocks ?? []).join(", "), labels: (w.labels ?? []).join(", ") })}>
                    edit
                  </button>
                  <button type="button" className="btn ghost sm" onClick={() => void onSave({ deleted: true })} title="Remove it from the ledger">
                    delete
                  </button>
                </div>
              )}
              {!readOnly && (
                <div className="work-note-add">
                  <MentionField
                    as="input"
                    value={noteText}
                    onChange={(e) => setNoteText(e.target.value)}
                    placeholder="Add a note (kept on the item, with your name and the time)"
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && noteText.trim()) void onSave({ note: noteText.trim() }).then(() => setNoteText(""));
                    }}
                  />
                  <button type="button" className="btn sm" disabled={!noteText.trim()} onClick={() => void onSave({ note: noteText.trim() }).then(() => setNoteText(""))}>
                    add note
                  </button>
                </div>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
}

/** "@ana@web@node-b on “Site”" or "you". */
function senderText(r: WorkRequestInfo): string {
  const who = r.from === "operator" ? "you" : `@${r.from.split("@")[0]}`;
  return r.from_project_name ? `${who} on \u201c${r.from_project_name}\u201d` : who;
}

/** Requests other projects sent this one, waiting for an answer. */
function Requests({ board, requests, readOnly, focus, onDone }: { board: Board; requests: WorkItem[]; readOnly: boolean; focus: string | null; onDone: () => void }) {
  return (
    <section className="work-requests" aria-label="requests from other projects">
      <div className="work-requests-head">
        <span className="label">Requests</span>
        <span className="mono-meta">
          {requests.length} from other projects. Nobody takes one until a member or you accepts it.
        </span>
      </div>
      {requests.map((w) => (
        <RequestRow key={w.id} board={board} w={w} readOnly={readOnly} focus={focus === w.id} onDone={onDone} />
      ))}
    </section>
  );
}

/** `lead`: where it was sent, in a list of several projects. */
export function RequestRow({ board, w, lead, readOnly, focus, onDone }: { board: Pick<Board, "id">; w: WorkItem; lead?: ReactNode; readOnly: boolean; focus: boolean; onDone: () => void }) {
  const [declining, setDeclining] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  // Folded unless you came to read it (a toast or a search result), so
  // one long request doesn't fill the view.
  const [reading, setReading] = useState(focus);
  useEffect(() => {
    if (focus) {
      setReading(true);
      ref.current?.scrollIntoView({ block: "center" });
    }
  }, [focus]);
  const r = w.metadata?.request;
  async function act(f: () => Promise<unknown>) {
    setBusy(true);
    setErr(null);
    try {
      await f();
      onDone();
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div ref={ref} className={`work-request${focus ? " focus" : ""}`}>
      <div className="work-line">
        <span className="work-id mono">{w.id}</span>
        <button type="button" className="work-title work-request-toggle" aria-expanded={reading} onClick={() => setReading(!reading)} title={reading ? "Fold the request" : "Read the request"}>
          {w.title}
        </button>
        {lead}
        <span className="mono-meta">
          {r ? senderText(r) : bare(w.by)} · {relTime(w.at)} ago
        </span>
      </div>
      {reading && w.body.trim() && (
        <div className="work-request-body">
          <MarkdownBody text={w.body} img={(_src, alt) => <span className="dim">[{alt || "image"}]</span>} link={(href, children) => <a href={href} target="_blank" rel="noreferrer">{children}</a>} />
        </div>
      )}
      {!readOnly &&
        (declining === null ? (
          <div className="work-actions">
            <span className="spacer" />
            <button type="button" className="btn ghost sm" disabled={busy} onClick={() => setDeclining("")}>decline…</button>
            <button type="button" className="btn primary sm" disabled={busy} onClick={() => void act(() => api.workAccept(board.id, w.id))} title="It becomes an ordinary task, ready for the team; the sender is told">
              accept
            </button>
          </div>
        ) : (
          <div className="work-close">
            <input
              autoFocus
              value={declining}
              placeholder="Why not (the sender reads this)"
              onChange={(e) => setDeclining(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && declining.trim()) void act(() => api.workDecline(board.id, w.id, declining.trim()));
                if (e.key === "Escape") setDeclining(null);
              }}
            />
            <button type="button" className="btn sm" disabled={busy || !declining.trim()} onClick={() => void act(() => api.workDecline(board.id, w.id, declining.trim()))}>
              decline
            </button>
            <button type="button" className="btn ghost sm" onClick={() => setDeclining(null)}>cancel</button>
          </div>
        ))}
      {err && <div className="error-text mono-meta">{err}</div>}
    </div>
  );
}

type SentItem = WorkItem & { to_name?: string | null; state_text: string };

/** One request this project sent: where it went and where it stands. */
function SentRow({ w }: { w: SentItem }) {
  return (
    <div className="work-sent-row">
      <Link className="mono" to={`/project/${encodeURIComponent(w.project)}?view=work&item=${encodeURIComponent(w.id)}`}>
        {w.id}
      </Link>
      <span className="work-title">{w.title}</span>
      <span className="mono-meta">
        to {w.to_name ? `\u201c${w.to_name}\u201d` : w.project} · {w.state_text}
      </span>
    </div>
  );
}

/** Requests this project sent, still open or answered in the last week.
 *  All of them are under the Sent source. */
function Sent({ items }: { items: SentItem[] }) {
  const weekAgo = Date.now() / 1000 - 7 * 86400;
  const shown = items.filter((w) => w.status !== "done" || w.edited > weekAgo);
  if (shown.length === 0) return null;
  return (
    <section className="work-sent" aria-label="requests this project sent">
      <div className="work-requests-head">
        <span className="label">Sent</span>
        <span className="mono-meta">requests this project sent to others</span>
      </div>
      {shown.map((w) => (
        <SentRow key={w.id} w={w} />
      ))}
    </section>
  );
}

/** Ask another project for work, on behalf of this one. */
function AskProject({ board, onClose, onSent }: { board: Board; onClose: () => void; onSent: (w: WorkItem, to: string) => void }) {
  const [boards, setBoards] = useState<Board[]>([]);
  const [to, setTo] = useState("");
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    void api
      .boards()
      .then((bs) => setBoards(bs.filter((b) => b.id !== board.id && !!b.settings?.work && b.status !== "archived")))
      .catch((e) => setErr(errText(e)));
  }, [board.id]);
  const target = boards.find((b) => b.id === to);
  async function send() {
    if (!target || !title.trim()) return;
    setBusy(true);
    setErr(null);
    try {
      const r = await api.workRequest(board.id, target.id, title.trim(), body);
      onSent(r.item, target.name);
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Modal title={`Ask another project, for \u201c${board.name}\u201d`} onClose={onClose} guard={!!(title || body)}>
      <div className="work-form">
        <p className="mono-meta">
          The request lands in that project's work as a request. Nobody there takes it until a member or you accepts it, and this project's Work view shows where it stands.
        </p>
        <label className="work-field">
          <span className="label">Project</span>
          <select value={to} onChange={(e) => setTo(e.target.value)} autoFocus>
            <option value="">choose a project…</option>
            {boards.map((b) => (
              <option key={b.id} value={b.id}>{b.name}</option>
            ))}
          </select>
        </label>
        {boards.length === 0 && <div className="mono-meta">No other project takes requests: a project takes them when its work items are on.</div>}
        <input value={title} onChange={(e) => setTitle(e.target.value)} placeholder="What you need" aria-label="title" />
        <textarea rows={6} value={body} onChange={(e) => setBody(e.target.value)} placeholder="Why, and what done looks like (markdown)" aria-label="body" />
        {err && <div className="error-text">{err}</div>}
        <div className="work-actions">
          <span className="spacer" />
          <button type="button" className="btn ghost sm" onClick={onClose}>cancel</button>
          <button type="button" className="btn primary sm" disabled={busy || !target || !title.trim()} onClick={() => void send()}>
            send request
          </button>
        </div>
      </div>
    </Modal>
  );
}

const split = (s: string) =>
  s
    .split(/[,\s]+/)
    .map((x) => x.trim())
    .filter(Boolean);

/** `pick`: the field that chooses the project, when the page shows several. */
export function AddItem({ board, pick, assignees, all, onClose, onAdded }: { board: Pick<Board, "id">; pick?: ReactNode; assignees: string[]; all: WorkItem[]; onClose: () => void; onAdded: (w: WorkItem) => void }) {
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [kind, setKind] = useState<WorkKind>("task");
  const [priority, setPriority] = useState(2);
  const [assignee, setAssignee] = useState("");
  const people = usePeople();
  const [blocks, setBlocks] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // The team of another project is another one.
  useEffect(() => setAssignee(""), [board.id]);
  const unknown = split(blocks).filter((b) => !all.some((w) => w.id === b));
  async function add() {
    setBusy(true);
    setErr(null);
    try {
      const r = await api.projectWorkAdd(board.id, {
        title: title.trim(),
        body: body.trim() || undefined,
        kind,
        priority,
        assignee: assignee || undefined,
        blocks: split(blocks),
      });
      onAdded(r.item);
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  }
  return (
    <Modal title="Add a work item" onClose={onClose} guard={!!(title.trim() || body.trim())}>
      <div className="work-form">
        {pick}
        <label className="work-field">
          <span className="label">Title</span>
          <input autoFocus value={title} onChange={(e) => setTitle(e.target.value)} placeholder="Make the export resumable" />
        </label>
        <label className="work-field">
          <span className="label">Details (optional)</span>
          <textarea rows={6} value={body} onChange={(e) => setBody(e.target.value)} placeholder="What done looks like, and anything the taker needs (markdown)" />
        </label>
        <div className="work-form-row">
          <label className="work-field">
            <span className="label">Kind</span>
            <select value={kind} onChange={(e) => setKind(e.target.value as WorkKind)}>
              <option value="task">task</option>
              <option value="bug">bug</option>
              <option value="question">question</option>
            </select>
          </label>
          <label className="work-field">
            <span className="label">Priority</span>
            <select value={priority} onChange={(e) => setPriority(Number(e.target.value))}>
              {[0, 1, 2, 3].map((p) => (
                <option key={p} value={p}>{p}{p === 0 ? " (most urgent)" : ""}</option>
              ))}
            </select>
          </label>
          <label className="work-field">
            <span className="label">For</span>
            <select value={assignee} onChange={(e) => setAssignee(e.target.value)}>
              <option value="">anyone on the team</option>
              {[...new Set([...assignees, "operator", ...people.map(personKey)])].map((a) => (
                <option key={a} value={a}>{whoLabel(bare(a), people)}</option>
              ))}
            </select>
          </label>
        </div>
        <label className="work-field">
          <span className="label">Waits on (optional)</span>
          <input className="mono" value={blocks} onChange={(e) => setBlocks(e.target.value)} placeholder="w-3f9a, w-1c2d" />
          {unknown.length > 0 && <span className="mono-meta">not in this project: {unknown.join(", ")}</span>}
        </label>
        {err && <div className="error-bar">{err}</div>}
        <div className="work-actions">
          <span className="spacer" />
          <button type="button" className="btn ghost" onClick={onClose}>cancel</button>
          <button type="button" className="btn primary" disabled={busy || !title.trim()} onClick={() => void add()}>
            add item
          </button>
        </div>
      </div>
    </Modal>
  );
}

/** Brief's view of the work: counts, what is in progress, and items
 *  whose assignee is stopped (nobody on it). */
export function WorkBriefCard({ board, reloadKey }: { board: Board; reloadKey: number }) {
  const [items, setItems] = useState<WorkItem[] | null>(null);
  useEffect(() => {
    let live = true;
    const load = () =>
      api
        .projectWork(board.id)
        .then((r) => live && setItems(r.items))
        .catch(() => {});
    load();
    const t = window.setInterval(load, 15_000);
    return () => {
      live = false;
      window.clearInterval(t);
    };
  }, [board.id, reloadKey]);
  if (!items || items.length === 0) return null;
  const open = items.filter((w) => w.status !== "done");
  const ready = items.filter((w) => w.ready).length;
  const going = open.filter((w) => w.status === "in_progress");
  const orphans = going.filter((w) => w.nobody_on_it);
  return (
    <section className="brief-card">
      <div className="brief-card-head">
        <span className="brief-card-title">Work</span>
        <span className="mono-meta">
          {open.length} open · {ready} ready · {going.length} in progress
        </span>
        <span className="spacer" />
        <Link className="btn ghost sm" to="?view=work">
          open Work
        </Link>
      </div>
      {orphans.length > 0 && (
        <div className="brief-card-body work-orphans">
          <div className="memory-warn">Nobody on it: the agent working on {orphans.length === 1 ? "this item is" : "these items is"} stopped. To hand it to someone else, change who it is for, or set it back to open.</div>
          {orphans.map((w) => (
            <div key={w.id} className="mono-meta">
              {w.id} {w.title} ({bare(w.assignee ?? "?")})
            </div>
          ))}
        </div>
      )}
      {going.length > 0 && (
        <div className="brief-card-body">
          {going
            .filter((w) => !w.nobody_on_it)
            .slice(0, 6)
            .map((w) => (
              <div key={w.id} className="mono-meta">
                {w.id} {w.title} ({bare(w.assignee ?? "?")})
              </div>
            ))}
        </div>
      )}
    </section>
  );
}
