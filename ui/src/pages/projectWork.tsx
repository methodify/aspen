// A project's Work view (PROPOSALS-2026-12-G §G1): the work ledger the
// team works from. Items sync to every node; agents use the work_* tools,
// and you use this view. Requests from other projects sit apart until a
// member or you accepts or declines them (PROPOSALS-2026-12-I §I3).
import { useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { assignable, usePeople, whoLabel } from "../people";
import { Link, useSearchParams } from "react-router-dom";
import "./work.css";
import { api, type Board, type ProjectDecision, type WorkItem, type WorkLinks, type WorkKind, type WorkRequestInfo, type WorkStatus } from "../api";
import { Modal } from "../channels";
import { MarkdownBody } from "../fileBody";
import { HeadFilter, Segmented } from "../pageHead";
import { relTime } from "../components";
import { MentionField } from "../mentions";
import { StandardAnswer } from "./standardAnswer";
import { NOBODY, WorkTimeline } from "./workTimeline";
import { PartOf, WorkBody, WorkRelations } from "./workDetail";
import { matches } from "../workGroups";
import { above, dateTime, dateValue, linksOf, rowsOf, span, treeOf, type WorkNode } from "../workLinks";
import { every } from "../feed";

/** Minutes a member is idle before it's asked to go on. */
export const NUDGE_STEPS = [5, 10, 15, 30];
export const NUDGE_MIN = 5;

type Filter = "ready" | "progress" | "blocked" | "open" | "done" | "all";
type View = "tree" | "list" | "timeline";
/** Where items came from: being a request is part of what an item is, not
 *  a status, so it filters beside the status tabs instead of being one. */
type Source = "all" | "from" | "sent";
const VIEW_KEY = "aspen.work.view";
/** A tree with more rows than this opens folded. */
const SMALL_TREE = 40;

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
  onOpenSettings,
}: {
  board: Board;
  members: string[];
  readOnly: boolean;
  onSettings: (patch: Partial<NonNullable<Board["settings"]>>) => void;
  /** Open the project's settings. */
  onOpenSettings: () => void;
}) {
  const [items, setItems] = useState<WorkItem[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [picked, setPicked] = useState<View | null>(() => {
    const v = localStorage.getItem(VIEW_KEY);
    return v === "tree" || v === "list" || v === "timeline" ? v : null;
  });
  // Until you choose: a tree where items have parts, and a list elsewhere.
  const nested = !!items?.some((w) => w.parent);
  const view: View = picked ?? (nested ? "tree" : "list");
  const [filter, setFilter] = useState<Filter>(() => (view === "timeline" ? "all" : "open"));
  const [who, setWho] = useState("");
  const [source, setSource] = useState<Source>("all");
  const setView = (v: View) => {
    setPicked(v);
    localStorage.setItem(VIEW_KEY, v);
    // A chain is mostly done items, so the timeline opens on everything.
    if (v === "timeline" && filter === "open") setFilter("all");
    if (v !== "timeline" && view === "timeline" && filter === "all") setFilter("open");
  };
  const [query, setQuery] = useState("");
  /** The headings you folded or unfolded yourself. */
  const [folds, setFolds] = useState<Record<string, boolean>>({});
  /** The item to bring into view: you came to it from somewhere else. */
  const [reveal, setReveal] = useState<string | null>(null);
  const [partOf, setPartOf] = useState<string | null>(null);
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
    const own = api
      .projectWork(board.id)
      .then((r) => {
        setItems(r.items);
        setErr(null);
      })
      .catch((e) => setErr(errText(e)));
    const sent = api
      .workSent(board.id)
      .then((r) => setSent(r.items))
      .catch(() => {});
    return Promise.all([own, sent]);
  }, [board.id]);
  // `live`: an item says when nobody is on it.
  useEffect(() => every(load, 5000, ["work", "live"]), [load]);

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
    if (!all.some((x) => x.id === itemParam)) return;
    setSource("all");
    jump(itemParam);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [itemParam, all.length]);
  /** Open an item wherever it is, and bring it into view. */
  function jump(id: string) {
    const w = all.find((x) => x.id === id);
    if (!w) return;
    const has = filter === "all" || (filter === "done") === (w.status === "done");
    if (!has || (filter !== "open" && filter !== "all" && filter !== "done")) setFilter(w.status === "done" ? "done" : "open");
    setWho("");
    setQuery("");
    setFolds((f) => ({ ...f, ...Object.fromEntries(above(id, new Map(all.map((x) => [x.id, x]))).map((x) => [x.id, true])) }));
    setOpen(id);
    setReveal(id);
  }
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
    if (query.trim()) l = l.filter((w) => matches(w, query));
    return [...l].sort((a, b) =>
      filter === "done" ? b.edited - a.edited : a.priority - b.priority || a.at - b.at,
    );
  }, [scope, lookup, filter, who, source, query]);
  const tree = useMemo(() => {
    const keep = new Set(shown.map((w) => w.id));
    return treeOf([...lookup].sort((a, b) => a.priority - b.priority || a.at - b.at), (w) => keep.has(w.id));
  }, [shown, lookup]);
  // A search or a narrow filter unfolds what it found.
  const wide = !query.trim() && !who && (filter === "open" || filter === "all");
  const heads = tree.filter((n) => n.kids.length > 0);
  // One heading over everything says nothing when it's folded.
  const unfolded = (n: WorkNode<WorkItem>) => folds[n.w.id] ?? (!wide || shown.length <= SMALL_TREE || (heads.length === 1 && n === heads[0]));
  const rows = rowsOf(tree, unfolded);
  const anyFolded = rows.some((n) => n.kids.length > 0 && !unfolded(n));
  const foldAll = (to: boolean) => setFolds(Object.fromEntries(rowsOf(tree, () => true).filter((n) => n.kids.length).map((n) => [n.w.id, to])));

  const links = useMemo(() => {
    const byId = new Map(lookup.map((w) => [w.id, w]));
    return new Map(lookup.map((w) => [w.id, linksOf(w, lookup, byId)]));
  }, [lookup]);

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
            <option key={a} value={a}>{whoLabel(bare(a), people, board.id)}</option>
          ))}
        </select>
        <Segmented<View>
          label="how to show the items"
          value={view}
          onChange={setView}
          items={[
            { id: "tree", label: "Tree", title: "Each item under what it's part of" },
            { id: "list", label: "List", title: "Every item on its own, the most urgent first" },
            { id: "timeline", label: "Timeline", title: "Bars show real time, claimed to closed. Arrows show what an item waits on." },
          ]}
        />
        <HeadFilter value={query} onChange={setQuery} placeholder="Filter by title, id, agent, or label" />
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
        <div className="work-take mono-meta">
          <span>
            {board.settings?.take_work ? (board.settings.take === "assigned_only" ? "An idle member takes items assigned to it." : "An idle member takes items assigned to it, then any that are ready.") : "Members take items only when you or they claim them."}{" "}
            {board.settings?.nudge ? `One that stops partway is asked to go on after ${board.settings.nudge_min ?? NUDGE_MIN} minutes.` : "One that stops partway waits for you."}
          </span>
          <button type="button" className="btn ghost sm" onClick={onOpenSettings}>change</button>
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
          laneLabel={(k) => (k === NOBODY ? "nobody yet" : whoLabel(bare(k), people, board.id))}
          onOpen={(id) => {
            setView(nested ? "tree" : "list");
            jump(id);
          }}
        />
      ) : (
        <>
        {view === "tree" && heads.length > 0 && (
          <div className="work-folds">
            <button type="button" className="btn ghost sm" onClick={() => foldAll(anyFolded)}>
              {anyFolded ? "unfold all" : "fold all"}
            </button>
          </div>
        )}
        <div className="work-list" role={view === "tree" ? "tree" : "list"} aria-label="work items">
          {(view === "tree" ? rows : shown.map((w): WorkNode<WorkItem> => ({ w, depth: 0, kids: [], context: false }))).map((n, i) => {
            const { w } = n;
            const place = links.get(w.id)!;
            // The first item on its own, after the headings.
            const rest = view === "tree" && heads.length > 0 && n.depth === 0 && !n.kids.length && (i === 0 || rows[i - 1].depth > 0 || rows[i - 1].kids.length > 0);
            const row = (
            <WorkRow
              key={w.id}
              w={w}
              all={all}
              links={place}
              choices={(board.decisions ?? []).filter((d) => (d.for_now ?? d.was_for_now)?.items?.includes(w.id))}
              tree={view === "tree" ? { depth: n.depth, context: n.context, unfolded: n.kids.length ? unfolded(n) : null, onFold: () => setFolds({ ...folds, [w.id]: !unfolded(n) }) } : undefined}
              sub={view === "list" && place.part_of.length > 0 ? <span className="work-in">in {place.part_of.map((x) => x.title).join(" › ")}</span> : undefined}
              reveal={reveal === w.id}
              onLabel={setQuery}
              onAddPart={() => setPartOf(w.id)}
              assignees={team}
              open={open === w.id}
              readOnly={readOnly}
              onToggle={() => {
                setReveal(null);
                setOpen(open === w.id ? null : w.id);
              }}
              onJump={jump}
              onSave={(p) => save(w, p)}
              onAnswered={load}
            />
            );
            return rest ? [<div key="rest" className="work-rest">Not part of anything</div>, row] : row;
          })}
        </div>
        </>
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
      {(adding || partOf) && (
        <AddItem
          board={board}
          parent={partOf ?? undefined}
          assignees={team}
          all={all}
          onClose={() => {
            setAdding(false);
            setPartOf(null);
          }}
          onAdded={(w) => {
            setAdding(false);
            setPartOf(null);
            if (w.parent) setFolds((f) => ({ ...f, [w.parent!]: true }));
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
  links,
  choices = [],
  tree,
  reveal,
  lead,
  sub,
  quiet,
  loading,
  onLabel,
  onAddPart,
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
  /** How it stands to other items; on the Work page, once it's open. */
  links?: WorkLinks;
  /** What agents decided that relies on it. */
  choices?: ProjectDecision[];
  /** Its place in the tree. `unfolded` is null when nothing is under it. */
  tree?: { depth: number; context: boolean; unfolded: boolean | null; onFold: () => void };
  /** Bring it into view. */
  reveal?: boolean;
  onLabel?: (label: string) => void;
  onAddPart?: () => void;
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
  const [edit, setEdit] = useState<{ title: string; body: string; blocks: string; labels: string; parent: string; until: string } | null>(null);
  const [noteText, setNoteText] = useState("");
  const [closing, setClosing] = useState<string | null>(null);
  const done = w.status === "done";
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (reveal) ref.current?.scrollIntoView({ block: "center" });
  }, [reveal]);
  const parts = links?.parts ?? [];
  const partsDone = parts.filter((x) => x.status === "done").length;
  const heldUp = done || quiet ? 0 : (links?.holds_up ?? []).filter((x) => x.status !== "done").length;
  const now = Date.now() / 1000;
  const putOff = !done && !!w.defer_until && w.defer_until > now;
  const closedAt = w.stamps?.status ?? w.edited;
  return (
    <div
      ref={ref}
      className={`work-row${open ? " open" : ""}${done ? " done" : ""}${tree?.context ? " context" : ""}${tree && tree.unfolded !== null ? " heading" : ""}`}
      role={tree ? "treeitem" : "listitem"}
      aria-level={tree ? tree.depth + 1 : undefined}
      aria-expanded={tree && tree.unfolded !== null ? tree.unfolded : undefined}
      style={tree ? ({ "--depth": tree.depth } as React.CSSProperties) : undefined}
    >
      <div className="work-line">
        {tree &&
          (tree.unfolded === null ? (
            <span className="work-fold" aria-hidden />
          ) : (
            <button type="button" className="work-fold" onClick={tree.onFold} aria-label={`${tree.unfolded ? "fold" : "unfold"} ${w.title}`}>
              <span aria-hidden>{tree.unfolded ? "▾" : "▸"}</span>
            </button>
          ))}
        <button type="button" className="work-title-btn" onClick={onToggle} aria-expanded={open}>
          <span className={`work-pri p${w.priority} mono`} title="priority: 0 is most urgent">p{w.priority}</span>
          <span className="work-id mono">{w.id}</span>
          {!done && w.labels?.includes("outline") && (
            <span className="chip" title="Planned, and without the detail to work from. No agent is given it until you take the label off or it has parts.">
              outline
            </span>
          )}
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
          {parts.length > 0 && !quiet && (
            <span className="work-progress" title={`${partsDone} of ${parts.length} parts done`}>
              <span className="work-bar" aria-hidden>
                <i style={{ width: `${(100 * partsDone) / parts.length}%` }} />
              </span>
              <span className="mono-meta">
                {partsDone} of {parts.length}
              </span>
            </span>
          )}
          {putOff && !quiet && <span className="mono-meta">until {dateValue(w.defer_until)}</span>}
          {heldUp > 0 && (
            <span className="mono-meta" title={links!.holds_up.filter((x) => x.status !== "done").map((x) => `${x.id} ${x.title}`).join("\n")}>
              holds up {heldUp}
            </span>
          )}
          {w.status === "in_progress" && w.claimed_at && !quiet && (
            <span className="mono-meta" title="how long it has been in progress">
              {span(now - w.claimed_at)}
            </span>
          )}
          {lead}
          {w.nobody_on_it && !quiet && (
            <span className="chip work-orphan" title="Its assignee is stopped. To hand it on, change who it is for, or set it back to open.">
              nobody on it
            </span>
          )}
          {waits.length > 0 && !done && !quiet && (
            <span className="mono-meta work-waits" title={waits.map((b) => `${b} ${all.find((x) => x.id === b)?.title ?? ""}`).join("\n")}>
              waits on{" "}
              <button type="button" className="link mono" onClick={() => onJump(waits[0])}>
                {waits[0]}
              </button>
              {waits.length > 1 && `+${waits.length - 1}`}
            </span>
          )}
          {quiet && !open ? null : readOnly || done ? (
            <span className="mono-meta">{w.assignee ? whoLabel(bare(w.assignee), people, w.project) : "nobody"}</span>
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
                const offered = [...new Set([...assignees, ...assignable(people, w.project)])];
                const cur = w.assignee ? agentKey(w.assignee) : "";
                return [
                  ...offered.map((a) => (
                    <option key={a} value={a}>{whoLabel(bare(a), people, w.project)}</option>
                  )),
                  // Who it is for now, though no longer on the project.
                  cur && !offered.includes(cur) ? (
                    <option key={cur} value={cur}>{whoLabel(bare(cur), people, w.project)} (not on the project)</option>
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
          {links && <PartOf links={links} onJump={onJump} />}
          <div className="mono-meta">
            added by {bare(w.by)} {relTime(w.at)} ago
            {w.edited > w.at + 1 ? ` · changed ${relTime(w.edited)} ago` : ""}
            {w.edited_by && w.edited > w.at + 1 ? ` by ${w.edited_by.name}` : ""}
            {w.via ? `, via ${w.via}` : ""}
            {w.claimed_at && w.status === "in_progress" ? ` · taken ${relTime(w.claimed_at)} ago${w.claimed_on ? ` on ${w.claimed_on}` : ""}` : ""}
            {w.claimed_at && done && closedAt > w.claimed_at ? ` · took ${span(closedAt - w.claimed_at)}` : ""}
            {typeof w.metadata?.["was"] === "string" ? ` · was ${w.metadata["was"]}` : ""}
            {putOff ? ` · put off until ${dateValue(w.defer_until)}` : ""}
            {w.metadata?.request ? ` · requested by ${senderText(w.metadata.request)}${w.metadata.request.decided_by ? `, ${w.metadata.request.state} by ${bare(w.metadata.request.decided_by)}` : ""}` : ""}
          </div>
          {(w.labels ?? []).length > 0 && (
            <div className="work-labels">
              {w.labels!.map((l) => (
                <button key={l} type="button" className="chip" disabled={!onLabel} onClick={() => onLabel?.(l)} title={`Show the items with ${l}`}>
                  {l}
                </button>
              ))}
            </div>
          )}
          {done && w.reason && <div className="work-reason">Closed: {w.reason}</div>}
          {edit ? (
            <div className="work-edit">
              <input value={edit.title} onChange={(e) => setEdit({ ...edit, title: e.target.value })} aria-label="title" />
              <textarea rows={8} value={edit.body} onChange={(e) => setEdit({ ...edit, body: e.target.value })} aria-label="body" placeholder="What done looks like, and anything the taker needs (markdown)" />
              <PartOfField value={edit.parent} all={all} project={w.project} self={w.id} onChange={(parent) => setEdit({ ...edit, parent })} />
              <label className="work-field">
                <span className="label">Put off until</span>
                <input type="date" value={edit.until} onChange={(e) => setEdit({ ...edit, until: e.target.value })} />
              </label>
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
                      ...(edit.parent.trim() !== (w.parent ?? "") ? { parent: edit.parent.trim() } : {}),
                      ...(edit.until !== dateValue(w.defer_until) ? { defer_until: dateTime(edit.until) } : {}),
                    }).then(() => setEdit(null))
                  }
                >
                  save
                </button>
              </div>
            </div>
          ) : (
            <>
              {loading ? <div className="work-empty-body">reading it…</div> : <WorkBody w={w} />}
              {links && <WorkRelations links={links} choices={choices} onAddPart={readOnly || done ? undefined : onAddPart} onJump={onJump} />}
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
                  <button type="button" className="btn ghost sm" onClick={() => setEdit({ title: w.title, body: w.body, blocks: (w.blocks ?? []).join(", "), labels: (w.labels ?? []).join(", "), parent: w.parent ?? "", until: dateValue(w.defer_until) })}>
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

/** The item another is part of: its id, offered with titles, headings first. */
function PartOfField({ value, all, project, self, onChange }: { value: string; all: WorkItem[]; project: string; self?: string; onChange: (id: string) => void }) {
  const id = useId();
  const mine = all.filter((w) => w.project === project);
  const ups = new Set(mine.map((w) => w.parent));
  const offered = mine.filter((w) => w.id !== self && w.kind !== "request" && w.status !== "done").sort((a, b) => Number(ups.has(b.id)) - Number(ups.has(a.id)));
  const at = value.trim();
  const it = mine.find((w) => w.id === at);
  return (
    <label className="work-field">
      <span className="label">Part of (optional)</span>
      <input className="mono" list={id} value={value} onChange={(e) => onChange(e.target.value)} placeholder="the id of a larger item" />
      <datalist id={id}>
        {offered.map((w) => (
          <option key={w.id} value={w.id}>
            {w.title}
          </option>
        ))}
      </datalist>
      {at && <span className="mono-meta">{it ? it.title : "not in this list"}</span>}
    </label>
  );
}

/** `pick`: the field that chooses the project, when the page shows several. */
export function AddItem({ board, pick, parent, assignees, all, onClose, onAdded }: { board: Pick<Board, "id">; pick?: ReactNode; parent?: string; assignees: string[]; all: WorkItem[]; onClose: () => void; onAdded: (w: WorkItem) => void }) {
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [kind, setKind] = useState<WorkKind>("task");
  const [priority, setPriority] = useState(2);
  const [assignee, setAssignee] = useState("");
  const people = usePeople();
  const [blocks, setBlocks] = useState("");
  const [up, setUp] = useState(parent ?? "");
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
        parent: up.trim() || undefined,
      });
      onAdded(r.item);
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  }
  return (
    <Modal title={parent ? "Add a part" : "Add a work item"} onClose={onClose} guard={!!(title.trim() || body.trim())}>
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
              {[...new Set([...assignees, ...assignable(people, board.id)])].map((a) => (
                <option key={a} value={a}>{whoLabel(bare(a), people, board.id)}</option>
              ))}
            </select>
          </label>
        </div>
        <PartOfField value={up} all={all} project={board.id} onChange={setUp} />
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
    const end = every(load, 15_000, ["work", "live"]);
    return () => {
      live = false;
      end();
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
              <Link key={w.id} className="mono-meta work-going" to={`?view=work&item=${encodeURIComponent(w.id)}`}>
                {w.id} {w.title} ({bare(w.assignee ?? "?")})
              </Link>
            ))}
        </div>
      )}
    </section>
  );
}
