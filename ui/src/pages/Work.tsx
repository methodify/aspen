// Work across projects (docs/WORK.md). Open: every open item you can see,
// by whose turn it is, because a status doesn't say who has to act.
// Finished: what was closed, day by day, and what is new since you looked.
// The projects beside the list show the shape of each, and filter it.
import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import "./work.css";
import "./workPage.css";
import { useAppData } from "../App";
import { ApiError, api, type FinishedWork, type OpenWork, type WorkItem, type WorkLinks, type WorkPatch, type WorkShape, type WorkTurn } from "../api";
import { findAgent } from "../agentAddr";
import { agentPath } from "../agentRoutes";
import { relTime } from "../components";
import { every, type Topic } from "../feed";
import { useHotkeys } from "../hotkeys";
import { Icon } from "../icons";
import { HeadFilter, PageHeader, Segmented, Tabs } from "../pageHead";
import { usePeople, whoLabel } from "../people";
import { scoped } from "../profiles";
import { daysOf, groupsOf, matches, OWNER, plural, TURNS, whyText, type GroupBy } from "../workGroups";
import { above, rowsOf, treeOf, type WorkNode } from "../workLinks";
import { AddItem, agentKey, bare, RequestRow, WorkRow } from "./projectWork";

/** How many finished items of a day show before you ask for the rest. */
const FOLD = 12;
/** How many days the small charts show. */
const SHOWN = 14;

type Tab = "open" | "finished";
const SEEN = "aspen.work.seen";
const BY = "aspen.work.by";
const LAST = "aspen.work.project";
const errText = (e: unknown) => (e instanceof Error ? e.message : String(e));

function recall(key: string): string | null {
  try {
    return localStorage.getItem(scoped(key));
  } catch {
    return null;
  }
}
function keep(key: string, v: string) {
  try {
    localStorage.setItem(scoped(key), v);
  } catch {
    // storage unavailable
  }
}

// Whose turn an open item is also depends on who is running.
const OPEN_ON: readonly Topic[] = ["work", "boards", "live"];
const FINISHED_ON: readonly Topic[] = ["work", "boards"];

function useLoad<T>(load: () => Promise<T>, ms: number, topics: readonly Topic[]) {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<unknown>(null);
  const refresh = useCallback(
    () =>
      load()
        .then((d) => {
          setData(d);
          setError(null);
        })
        .catch(setError),
    [load],
  );
  useEffect(() => {
    return every(refresh, ms, topics);
  }, [refresh, ms, topics]);
  return { data, error, refresh };
}

export default function WorkPage() {
  const [params, setParams] = useSearchParams();
  const tab: Tab = params.get("view") === "finished" ? "finished" : "open";
  const project = params.get("project") ?? "";
  const put = (k: string, v: string) =>
    setParams(
      (p) => {
        const n = new URLSearchParams(p);
        if (v) n.set(k, v);
        else n.delete(k);
        return n;
      },
      { replace: true },
    );
  const [by, setByState] = useState<GroupBy>(() => (["turn", "project", "person"].includes(recall(BY) ?? "") ? (recall(BY) as GroupBy) : "turn"));
  const setBy = (v: GroupBy) => {
    setByState(v);
    keep(BY, v);
  };
  const [query, setQuery] = useState("");
  // As far back as you've been away, within a week.
  const [seen] = useState(() => Number(recall(SEEN)) || null);
  const [days, setDays] = useState(() => (seen ? Math.min(7, Math.max(2, Math.ceil((Date.now() / 1000 - seen) / 86400) + 1)) : 2));
  const [open, setOpen] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const work = useLoad(api.workOpen, 10_000, OPEN_ON);
  const done = useLoad(
    useCallback(() => api.workFinished(days), [days]),
    tab === "finished" ? 60_000 : 300_000,
    FINISHED_ON,
  );
  useHotkeys("work", [{ key: "/", description: "filter items", handler: () => document.getElementById("work-filter")?.focus() }]);

  // What you had seen when you came. It moves on once you've read Finished.
  const now = done.data?.now;
  useEffect(() => {
    if (tab === "finished" && now) keep(SEEN, String(now));
  }, [tab, now]);
  const fresh = seen && done.data ? done.data.items.filter((w) => w.closed_at > seen).length : 0;

  const shapes = work.data?.projects ?? [];
  const nameOf = (id: string) => shapes.find((p) => p.id === id)?.name ?? done.data?.projects.find((p) => p.id === id)?.name ?? id;
  const items = useMemo(() => (work.data?.items ?? []).map((w) => ({ ...w, body: w.body ?? "" })), [work.data]);
  const shown = items.filter((w) => (!project || w.project === project) && matches(w, query));
  const finished = (done.data?.items ?? []).filter((w) => (!project || w.project === project) && matches(w, query));
  const yours = items.filter((w) => w.turn === "you").length;

  const reload = () => {
    void work.refresh();
    void done.refresh();
  };
  const [reveal, setReveal] = useState<string | null>(null);
  const navigate = useNavigate();
  const onJump = (proj: string, id: string) => {
    if (tab === "open" && items.some((w) => w.id === id)) {
      setQuery("");
      setOpen(id);
      setReveal(id);
    } else navigate(`/project/${encodeURIComponent(proj)}?view=work&item=${encodeURIComponent(id)}`);
  };
  const list = { items, shapes, open, reveal, onJump, onLabel: setQuery, setOpen: (id: string | null) => { setReveal(null); setOpen(id); }, onError: setErr, reload, showProject: !project && !(tab === "open" && by === "project") };

  if (!work.data && work.error) {
    const old = work.error instanceof ApiError && work.error.status === 404;
    return (
      <>
        <PageHeader title="Work" />
        <div className="stage-body">{old ? <p className="page-lede">The node this console talks to runs an earlier version of Aspen, without this page. To see work across projects, update that node.</p> : <div className="error-bar">{errText(work.error)}</div>}</div>
      </>
    );
  }
  return (
    <>
      <PageHeader
        title="Work"
        tabs={
          <Tabs<Tab>
            label="which work"
            value={tab}
            onChange={(v) => put("view", v === "finished" ? v : "")}
            items={[
              { id: "open", label: "Open", count: work.data ? items.length : undefined },
              { id: "finished", label: "Finished", count: fresh || undefined, title: fresh ? `${fresh} finished since you last looked` : "What was closed, day by day" },
            ]}
          />
        }
        meta={work.data && yours > 0 ? `${yours} for you` : undefined}
        actions={
          <>
            <HeadFilter id="work-filter" value={query} onChange={setQuery} placeholder="Filter by title, id, agent, or label" />
            <button type="button" className="btn primary sm btn-icon" disabled={!shapes.some((p) => p.writes)} onClick={() => setAdding(true)}>
              <Icon name="plus" size={15} /> Add item
            </button>
          </>
        }
      />
      <div className="stage-body wp">
        <div className="wp-main">
          {err && <div className="error-bar">{err}</div>}
          {tab === "open" ? (
            <>
              <div className="wp-bar">
                <Segmented<GroupBy>
                  label="how items group"
                  value={by}
                  onChange={setBy}
                  items={[
                    { id: "turn", label: "By whose turn", title: "Who has to act for the item to move" },
                    { id: "project", label: "By project" },
                    { id: "person", label: "By who has it" },
                  ]}
                />
              </div>
              <OpenList {...list} shown={shown} by={by} nameOf={nameOf} loaded={!!work.data} filtered={!!query || !!project} />
            </>
          ) : (
            <Finished {...list} shown={finished} nameOf={nameOf} seen={seen} now={now} older={project || query ? 0 : (done.data?.older ?? 0)} days={days} onMore={() => setDays(days < 7 ? 7 : 28)} filtered={!!query || !!project} />
          )}
        </div>
        {shapes.length > 0 && <Shapes shapes={shapes} items={items} project={project} onPick={(id) => put("project", id === project ? "" : id)} />}
      </div>
      {adding && <Adding shapes={shapes.filter((p) => p.writes)} items={items} first={project || recall(LAST) || ""} onClose={() => setAdding(false)} onAdded={(id) => { setAdding(false); put("view", ""); setOpen(id); reload(); }} />}
    </>
  );
}

interface ListProps {
  items: OpenWork[];
  shapes: WorkShape[];
  open: string | null;
  setOpen: (id: string | null) => void;
  onError: (e: string | null) => void;
  reload: () => void;
  showProject: boolean;
  onLabel: (label: string) => void;
  /** Go to an item: in this list, or on its project when it isn't here. */
  onJump: (project: string, id: string) => void;
  reveal: string | null;
}

/** One item in the page: its row, and its text once it's open. */
function Row({ w, sub, list, extra, tree }: { w: WorkItem; sub: ReactNode; list: ListProps; extra?: ReactNode; tree?: { depth: number; context: boolean; unfolded: boolean | null; onFold: () => void } }) {
  const [full, setFull] = useState<WorkItem | null>(null);
  const [links, setLinks] = useState<WorkLinks | undefined>();
  const isOpen = list.open === w.id;
  const { onError, reload } = list;
  // Read again when someone changes it while it's open.
  useEffect(() => {
    if (!isOpen) return;
    let live = true;
    api
      .workItem(w.project, w.id)
      .then((r) => {
        if (!live) return;
        setFull(r.item);
        setLinks(r.links);
      })
      .catch((e) => live && onError(errText(e)));
    return () => {
      live = false;
    };
  }, [isOpen, w.project, w.id, w.edited, onError]);
  const shape = list.shapes.find((p) => p.id === w.project);
  const save = (patch: WorkPatch) =>
    api
      .projectWorkUpdate(w.project, w.id, patch)
      .then((r) => {
        onError(null);
        setFull(r.item);
        reload();
      })
      .catch((e) => onError(errText(e)));
  return (
    <div className="wp-item">
      <WorkRow
        w={{ ...w, ...full, body: full?.body ?? "", reason: full?.reason ?? w.reason }}
        all={list.items}
        links={links}
        tree={tree}
        reveal={list.reveal === w.id}
        onLabel={list.onLabel}
        lead={list.showProject && <ProjectLink id={w.project} item={w.id} name={shape?.name ?? w.project} />}
        sub={sub}
        quiet
        loading={!full}
        assignees={shape?.team ?? []}
        open={isOpen}
        readOnly={!shape?.writes}
        onToggle={() => list.setOpen(isOpen ? null : w.id)}
        onJump={(id) => list.onJump(w.project, id)}
        onSave={save}
        onAnswered={reload}
      />
      {extra && <div className="wp-extra">{extra}</div>}
    </div>
  );
}

function ProjectLink({ id, item, name }: { id: string; item: string; name: string }) {
  return (
    <Link className="chip wp-project" to={`/project/${encodeURIComponent(id)}?view=work&item=${encodeURIComponent(item)}`} title={`Open it in ${name}`}>
      {name}
    </Link>
  );
}

function OpenList({ shown, by, nameOf, loaded, filtered, ...list }: ListProps & { shown: OpenWork[]; by: GroupBy; nameOf: (id: string) => string; loaded: boolean; filtered: boolean }) {
  const people = usePeople();
  const who = (k: string) => (k === "operator" ? "You" : k === OWNER ? "The mesh's owner" : whoLabel(bare(k), people));
  const [folded, setFolded] = useState<Set<string>>(new Set());
  const fold = (id: string) =>
    setFolded((cur) => {
      const n = new Set(cur);
      if (!n.delete(id)) n.add(id);
      return n;
    });
  const { reveal, items: every } = list;
  // Going to an item unfolds what it's under.
  useEffect(() => {
    if (!reveal) return;
    const ups = above(reveal, new Map(every.map((w) => [w.id, w])));
    setFolded((cur) => new Set([...cur].filter((id) => !ups.some((w) => w.id === id))));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [reveal]);
  /** By project, each item sits under what it's part of. */
  const placed = (l: OpenWork[]): WorkNode<OpenWork>[] => {
    if (by !== "project") return l.map((w) => ({ w, depth: 0, kids: [], context: false }));
    const at = new Map(l.map((w, i) => [w.id, i]));
    const mine = every.filter((w) => w.project === l[0]?.project).sort((a, b) => (at.get(a.id) ?? -1) - (at.get(b.id) ?? -1));
    return rowsOf(treeOf(mine, (w) => at.has(w.id)), (n) => !folded.has(n.w.id));
  };
  if (!loaded) return <div className="work-empty">Loading…</div>;
  if (!shown.length)
    return (
      <div className="work-empty">
        {filtered ? "No open item matches." : list.shapes.length ? "Nothing is open in your projects. To give an agent something to do, add an item." : "No project here has work items on. To turn them on, open a project and select Work."}
      </div>
    );
  return (
    <>
      {groupsOf(shown, by, { project: nameOf, person: who }).map((g) => (
        <section key={g.key} className="wp-group" aria-label={g.label}>
          <h2 className="wp-group-head">
            {g.turn && <span className={`wp-dot ${g.turn}`} aria-hidden />}
            {g.label} <span className="mono-meta">{g.items.length}</span>
            {g.hint && <span className="wp-hint">{g.hint}</span>}
          </h2>
          <div className="work-list" role="list">
            {placed(g.items).map(({ w, ...n }) =>
              w.kind === "request" ? (
                <AskedRow key={w.id} w={w} list={list} />
              ) : (
                <Row
                  key={w.id}
                  w={w}
                  list={list}
                  tree={by === "project" ? { depth: n.depth, context: n.context, unfolded: n.kids.length ? !folded.has(w.id) : null, onFold: () => fold(w.id) } : undefined}
                  sub={
                    <>
                      <In w={w} skip={by === "project"} />
                      <Why w={w} items={list.items} turn={by !== "turn"} />
                    </>
                  }
                  extra={<Move w={w} list={list} />}
                />
              ),
            )}
          </div>
        </section>
      ))}
    </>
  );
}

/** A request from another project, answered in place. Its text comes when it's read. */
function AskedRow({ w, list }: { w: OpenWork; list: ListProps }) {
  const [full, setFull] = useState<WorkItem>(w);
  useEffect(() => {
    let live = true;
    api
      .workItem(w.project, w.id)
      .then((r) => live && setFull(r.item))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [w.project, w.id, w.edited]);
  const shape = list.shapes.find((p) => p.id === w.project);
  return <RequestRow board={{ id: w.project }} w={full} lead={<ProjectLink id={w.project} item={w.id} name={shape?.name ?? w.project} />} readOnly={!shape?.writes} focus={false} onDone={list.reload} />;
}

/** What an item is part of, over its reason. */
function In({ w, skip }: { w: WorkItem; skip?: boolean }) {
  if (skip || !w.part_of?.length) return null;
  return <span className="work-in">in {w.part_of.map((x) => x.title).join(" › ")}</span>;
}

/** The line under a title: why the item is where it is, and the last word on it. */
function Why({ w, items, turn }: { w: OpenWork; items: OpenWork[]; turn: boolean }) {
  const people = usePeople();
  const who = w.assignee ? whoLabel(bare(w.assignee), people, w.project) : "nobody";
  // Only where the note is the reason, or the answer to it.
  const note = w.note && ["said", "assigned", "idle", "stopped", "works", "between", "unblocked", "due", "deferred"].includes(w.why) ? w.note : null;
  return (
    <>
      <span className="wp-why">
        {turn && <span className={`wp-dot ${w.turn}`} title={TURNS.find((t) => t.id === w.turn)?.label} />}
        {/* Under "For you", who asked says more than that it's yours. */}
        {w.why === "assigned" && w.turn === "you" && w.status !== "blocked" && !turn ? `From ${whoLabel(bare(w.by), people)}, ${relTime(w.at)} ago` : whyText(w, who, (id) => items.find((x) => x.id === id)?.title)}
        {w.parts && ` · ${w.parts.done} of ${plural(w.parts.total, "part")} done`}
        {w.frees > 0 && ` · ${w.frees === 1 ? "1 item waits" : `${w.frees} items wait`} on it`}
        {w.metadata?.request?.from_project_name && ` · asked for by ${w.metadata.request.from_project_name}`}
        {w.asks_operator && <> <span className="chip wp-names">the note names you</span></>}
      </span>
      {note && (
        <span className="wp-note">
          {whoLabel(bare(note.by), people)}: {note.text.replace(/`/g, "")}
        </span>
      )}
    </>
  );
}

/** What gets an item going when nobody is on it. */
function Move({ w, list }: { w: OpenWork; list: ListProps }) {
  const { agents, refreshAgents } = useAppData();
  const [busy, setBusy] = useState(false);
  const shape = list.shapes.find((p) => p.id === w.project);
  if (w.turn !== "nobody") return null;
  const agent = w.assignee ? findAgent(agents, agentKey(w.assignee)) : undefined;
  const run = (p: Promise<unknown>) => {
    setBusy(true);
    list.onError(null);
    void p
      .then(list.reload)
      .catch((e) => list.onError(errText(e)))
      .finally(() => setBusy(false));
  };
  const at = agent && agentPath(agent.name, w.project);
  switch (w.why) {
    case "stopped":
      return agent && !agent.live ? (
        <button type="button" className="btn sm" disabled={busy} onClick={() => run(api.revive(agent.name).then(refreshAgents))}>
          start {bare(agent.name)}
        </button>
      ) : null;
    case "idle":
    case "not_started":
      return at ? (
        <Link className="btn sm" to={at}>
          open {bare(agent.name)}
        </Link>
      ) : null;
    case "unblocked":
    case "due":
      return shape?.writes ? (
        <button type="button" className="btn sm" disabled={busy} onClick={() => run(api.projectWorkUpdate(w.project, w.id, { status: "open" }))}>
          set to open
        </button>
      ) : null;
    default:
      return null;
  }
}

function Finished({ shown, nameOf, seen, now, older, days, onMore, filtered, ...list }: ListProps & { shown: FinishedWork[]; nameOf: (id: string) => string; seen: number | null; now?: number; older: number; days: number; onMore: () => void; filtered: boolean }) {
  const people = usePeople();
  const [all, setAll] = useState<Set<string>>(new Set());
  if (!now) return <div className="work-empty">Loading…</div>;
  // The line between what is new and what you've seen, when both are here.
  const firstSeen = seen && shown.length && shown[0].closed_at > seen ? shown.find((w) => w.closed_at <= seen)?.id : undefined;
  return (
    <>
      {shown.length === 0 && <div className="work-empty">{filtered ? "No finished item matches." : `Nothing was finished in the last ${days} days.`}</div>}
      {daysOf(shown, now).map((d) => {
        const per = new Map<string, number>();
        for (const w of d.items) per.set(w.project, (per.get(w.project) ?? 0) + 1);
        return (
          <section key={d.key} className="wp-group" aria-label={d.label}>
            <h2 className="wp-group-head">
              {d.label} <span className="mono-meta">{d.items.length}</span>
              {list.showProject && <span className="wp-hint">{[...per].sort((a, b) => b[1] - a[1]).map(([id, n]) => `${nameOf(id)} ${n}`).join(" · ")}</span>}
            </h2>
            <div className="work-list" role="list">
              {(all.has(d.key) ? d.items : d.items.slice(0, FOLD)).map((w) => (
                <div key={w.id}>
                  {w.id === firstSeen && <div className="wp-seen">You've seen what's below</div>}
                  <Row
                    w={w}
                    list={list}
                    sub={
                      <>
                        <In w={w} />
                        {w.reason && <span className="wp-note">{w.reason.replace(/`/g, "")}</span>}
                        <span className="wp-why">
                          {w.assignee ? whoLabel(bare(w.assignee), people, w.project) : "nobody"} · {relTime(w.closed_at)} ago
                        </span>
                      </>
                    }
                  />
                </div>
              ))}
              {d.items.length > FOLD && !all.has(d.key) && (
                <button type="button" className="wp-rest" onClick={() => setAll(new Set(all).add(d.key))}>
                  show {d.items.length - FOLD} more
                </button>
              )}
            </div>
          </section>
        );
      })}
      {older > 0 && days < 28 && (
        <div>
          <button type="button" className="btn sm" onClick={onMore}>
            show the last {days < 7 ? 7 : 28} days
          </button>
        </div>
      )}
    </>
  );
}

/** Each project: what is open by whose turn, and how much was finished on
 *  each of the last days. Picking one filters the list. */
function Shapes({ shapes, items, project, onPick }: { shapes: WorkShape[]; items: OpenWork[]; project: string; onPick: (id: string) => void }) {
  const open = (id: string) => items.filter((w) => w.project === id);
  const top = Math.max(1, ...shapes.flatMap((p) => p.days.slice(-SHOWN)));
  const week = (p: WorkShape) => p.days.slice(-7).reduce((a, b) => a + b, 0);
  const sorted = [...shapes].sort((a, b) => open(b.id).length - open(a.id).length || week(b) - week(a) || a.name.localeCompare(b.name));
  return (
    <aside className="wp-side" aria-label="projects">
      {sorted.map((p) => {
        const mine = open(p.id);
        const n = (t: WorkTurn) => mine.filter((w) => w.turn === t).length;
        const parts = TURNS.filter((t) => n(t.id) > 0);
        return (
          <button key={p.id} type="button" className={`wp-shape${project === p.id ? " on" : ""}`} aria-pressed={project === p.id} onClick={() => onPick(p.id)} title={project === p.id ? "Show every project" : `Show only ${p.name}`}>
            <span className="wp-shape-name">
              {p.name}
              <span className="mono-meta">{mine.length} open</span>
            </span>
            <span className="wp-stack" role="img" aria-label={parts.map((t) => `${t.label} ${n(t.id)}`).join(", ") || "nothing open"} title={parts.map((t) => `${t.label}: ${n(t.id)}`).join("\n")}>
              {parts.map((t) => (
                <span key={t.id} className={t.id} style={{ flexGrow: n(t.id) }} />
              ))}
            </span>
            <span className="wp-days" role="img" aria-label={`finished on each of the last ${SHOWN} days`} title={`Finished on each of the last ${SHOWN} days. The tallest bar is ${top}.`}>
              {p.days.slice(-SHOWN).map((d, i) => (
                <span key={i} className={d ? "" : "none"} style={{ height: d ? `${Math.max(12, (d / top) * 100)}%` : undefined }} />
              ))}
            </span>
            <span className="mono-meta">
              7 days: {week(p)} finished, {p.added_7d} added
            </span>
          </button>
        );
      })}
      <div className="wp-legend mono-meta">
        {TURNS.map((t) => (
          <span key={t.id}>
            <span className={`wp-dot ${t.id}`} aria-hidden /> {t.label}
          </span>
        ))}
      </div>
    </aside>
  );
}

function Adding({ shapes, items, first, onClose, onAdded }: { shapes: WorkShape[]; items: OpenWork[]; first: string; onClose: () => void; onAdded: (id: string) => void }) {
  const [id, setId] = useState(shapes.some((p) => p.id === first) ? first : shapes[0].id);
  const p = shapes.find((x) => x.id === id);
  return (
    <AddItem
      board={{ id }}
      assignees={p?.team ?? []}
      all={items.filter((w) => w.project === id)}
      onClose={onClose}
      onAdded={(w) => {
        keep(LAST, id);
        onAdded(w.id);
      }}
      pick={
        <label className="work-field">
          <span className="label">Project</span>
          <select value={id} onChange={(e) => setId(e.target.value)}>
            {shapes.map((x) => (
              <option key={x.id} value={x.id}>
                {x.name}
              </option>
            ))}
          </select>
        </label>
      }
    />
  );
}
