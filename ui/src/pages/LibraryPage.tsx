// The Library (docs/LIBRARIES.md): your libraries, and one library with its
// librarian's conversation beside its patterns.
import { useCallback, useMemo, useRef, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router-dom";
import { api, type LibraryNote, type LibrarySource, type LibraryView } from "../api";
import { addressOf, findAgent } from "../agentAddr";
import { useAppData } from "../App";
import { Empty, ErrorBar, relTime } from "../components";
import { Icon } from "../icons";
import { useMedia, usePoll } from "../hooks";
import { inFilter, openFaults, openQuestions, patternsOf, sortPatterns, testBuildPrompt, titleOf, usableOf, useCollections, useLibraries, useOnLibraries, usersOf, type Pattern, type PatternFilter, type PatternSort } from "../libraries";
import { AskDialog, errText, HarvestDialog, lookHint, lookWord, NewLibrary, PublishDialog } from "../libraryDialogs";
import { openNewProject } from "../newProject";
import { PageHeader, Segmented, Tabs } from "../pageHead";
import { scoped } from "../profiles";
import { wentOn } from "../joins";
import { useBoards } from "../boardStatus";
import { useJoinable } from "../joinable";
import { JoinBanner } from "./Join";
import { MenuRow, SessionMenu } from "../sessionBar";
import { SessionView } from "./Session";
import { Chip, PatternView } from "./libraryPattern";
import { CollectionCards, CollectionPage } from "./collections";
import { LibraryPeople, orgHas } from "./orgProject";
import { RequiredList } from "./requiredList";
import "./libraries.css";

const count = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

export function LibrariesPage() {
  const nav = useNavigate();
  const { waiting, agents } = useAppData();
  const { libraries, loaded, error } = useLibraries();
  const [making, setMaking] = useState(false);
  const collections = useCollections(libraries);
  const joinable = useJoinable();
  const sorted = [...libraries].sort((a, b) => a.name.localeCompare(b.name));
  return (
    <>
      <PageHeader
        title="Library"
        meta="what you've worked out once, ready for the next project"
        actions={
          <>
            {(libraries.some((l) => l.standards > 0) || collections.some((c) => c.patterns.length > 0)) && (
              <button type="button" className="btn" onClick={() => openNewProject()}>
                Start a project
              </button>
            )}
            {libraries.some((l) => joinable.has(l.id)) && <Link className="btn" to="/join" title="Bring libraries and projects of your own mesh to an organization that this machine is signed in to">Join an organization</Link>}
            <button type="button" className="btn primary" onClick={() => setMaking(true)}>
              New library
            </button>
          </>
        }
      />
      <div className="stage-body libs">
        <ErrorBar error={error} />
        {loaded && !libraries.length && !collections.length && (
          <Empty>
            <p>A library holds the patterns that your projects start from: how you build, sign in, host, and ship.</p>
            <p>You make one, and pick the projects that show your best work. A librarian reads them, writes down what it finds, and asks you about the rest.</p>
          </Empty>
        )}
        {sorted.map((l) => {
          const a = l.librarian ? findAgent(agents, l.librarian) : undefined;
          return (
            <Link key={l.id} className="lib-card" to={`/library/${encodeURIComponent(l.id)}`}>
              <span className="lib-card-name">{l.name}</span>
              <span className="lib-chips">
                {a && waiting.has(a.name) && <span className="chip gating">its librarian waits for you</span>}
                {l.questions > 0 && <span className="chip waiting">{count(l.questions, "question")} for you</span>}
                {l.drafts > 0 && <span className="chip idle">{l.drafts} to review</span>}
                {l.accepted > 0 && <span className="chip idle">{l.accepted} to publish</span>}
              </span>
              <span className="lib-card-about">{l.about}</span>
              <span className="mono-meta">
                {count(l.standards, "pattern")} · used by {count(l.used_by, "project")}
              </span>
            </Link>
          );
        })}
        <CollectionCards collections={collections} />
        <RequiredList />
      </div>
      {making && <NewLibrary onClose={() => setMaking(false)} onMade={(id) => nav(`/library/${encodeURIComponent(id)}?harvest=1`)} />}
    </>
  );
}

type Layout = "chat" | "both" | "list";
type Tab = "patterns" | "learns" | "uses" | "people";
const LAYOUT = "aspen.library.layout";
const SORT = "aspen.library.sort";

export function LibraryPage() {
  const { id = "" } = useParams();
  // Another library is another page: nothing of this one's state goes over.
  return <LibraryOrCollection key={id} id={id} />;
}

/** A library you're on opens whole; an organization's collection shows what
 *  it published. */
function LibraryOrCollection({ id }: { id: string }) {
  const { libraries, loaded } = useLibraries(true);
  const c = useCollections(libraries).find((x) => x.id === id);
  return loaded && c ? <CollectionPage c={c} /> : <OneLibrary id={id} />;
}

function OneLibrary({ id }: { id: string }) {
  const { agents } = useAppData();
  const { libraries, loaded } = useLibraries(true);
  const info = libraries.find((l) => l.id === id);
  const { data, error, refresh } = usePoll(
    useCallback(() => api.library(id), [id]),
    6_000,
  );
  useOnLibraries(refresh);
  const [params, setParams] = useSearchParams();
  const put = (k: string, v: string | null) =>
    setParams(
      (cur) => {
        const p = new URLSearchParams(cur);
        if (v) p.set(k, v);
        else p.delete(k);
        return p;
      },
      // A pattern is a place to come back from; the rest isn't.
      { replace: k !== "pattern" },
    );
  const tab = ([...(orgHas(info?.mesh) ? ["people"] : []), "learns", "uses"].includes(params.get("tab") ?? "") ? params.get("tab") : "patterns") as Tab;
  const narrow = useMedia("(max-width: 1000px)");
  const [kept, setKept] = useState<Layout>(() => (localStorage.getItem(LAYOUT) as Layout | null) ?? "both");
  const layout: Layout = narrow && kept === "both" ? "list" : kept;
  const setLayout = (l: Layout) => {
    localStorage.setItem(LAYOUT, l);
    setKept(l);
  };
  const [publishing, setPublishing] = useState(false);
  const [asking, setAsking] = useState(false);
  const patterns = useMemo(() => (data ? patternsOf(data) : []), [data]);
  const librarian = data?.librarian ? findAgent(agents, data.librarian) : undefined;
  const key = params.get("pattern");
  const open = key ? patterns.find((p) => p.key === key || p.name === key) : undefined;
  const accepted = patterns.filter((p) => p.state === "accepted").length;
  const board = useBoards().find((b) => b.id === id);
  // The original of one that joined an organization takes no changes.
  const admin = !!data?.admin && !(board && wentOn(board));

  const discuss = (about: string) => {
    if (!librarian) return;
    // The conversation's own draft: added to what is there, never over it.
    const dk = scoped(`aspen.draft.${librarian.name}`);
    const cur = localStorage.getItem(dk) ?? "";
    const draft = cur.trim() ? `${cur.trimEnd()}\n\n${about}` : about;
    localStorage.setItem(dk, draft);
    window.dispatchEvent(new CustomEvent("aspen:draft", { detail: { key: dk, draft } }));
    if (tab !== "patterns") put("tab", null);
    if (narrow) setLayout("chat");
    else if (layout === "list") setLayout("both");
    // To the end of it, once the conversation is on the page and has the draft.
    window.setTimeout(() => {
      const t = document.querySelector<HTMLTextAreaElement>(".lib-chat textarea");
      t?.focus();
      t?.setSelectionRange(t.value.length, t.value.length);
    }, 300);
  };

  // One change to the address: two would each start from the old one.
  const toChat = () => {
    setParams({}, { replace: true });
    if (layout === "list") setLayout(narrow ? "chat" : "both");
  };
  const start = () => openNewProject({ library: id, mesh: info?.mesh ?? undefined });
  const build = (p: Pattern) => {
    const v = usableOf(p.versions);
    if (!v) return;
    openNewProject({
      name: `Try ${p.name}`,
      what: `A test build of the standard ${p.name} from the library “${info?.name ?? ""}”.`,
      mesh: info?.mesh ?? undefined,
      library: id,
      standards: [{ library: id, name: v.name, version: v.version }],
      prompt: testBuildPrompt(p.title, v.name, v.version, info?.name ?? "", librarian ? addressOf(librarian) : data?.librarian),
    });
  };

  if (data && !data.library) {
    return (
      <>
        <PageHeader title="Library" />
        <div className="stage-body">
          <Empty>
            <p>This project isn't a library.</p>
            <Link className="btn" to={`/project/${encodeURIComponent(id)}`}>
              Open the project
            </Link>
          </Empty>
        </div>
      </>
    );
  }
  const machines = new Set((data?.sources ?? []).flatMap((s) => s.repos.map((r) => r.node))).size;
  const meta = data && [
    data.librarian ? `librarian ${librarian ? (librarian.live ? (librarian.turn_state === "busy" ? "at work" : "ready") : "stopped") : "starting"} on ${librarian?.node ?? data.librarian.split("@")[2] ?? "this mesh"}` : "no librarian yet",
    data.sources.length ? `learns from ${count(data.sources.length, "project")}${machines ? ` on ${count(machines, "machine")}` : ""}` : null,
  ].filter(Boolean).join(" · ");
  return (
    <div className="lib-page">
      <PageHeader
        title={
          <>
            <Link to="/library" className="lib-up">
              Library
            </Link>{" "}
            › {info?.name ?? (loaded ? "library" : "…")}
          </>
        }
        tabs={
          <Tabs
            label="library view"
            value={tab}
            onChange={(t) => put("tab", t === "patterns" ? null : t)}
            items={[
              { id: "patterns" as const, label: "Patterns" },
              { id: "learns" as const, label: "Learns from", title: "the projects that the librarian reads" },
              { id: "uses" as const, label: "Used by", title: "the projects that use its patterns" },
              ...(orgHas(info?.mesh) && info ? [{ id: "people" as const, label: "People", title: "who is on this library, and what your organization's catalog lists and requires" }] : []),
            ]}
          />
        }
        meta={meta}
        actions={
          <>
            {tab === "patterns" && (
              <Segmented
                label="what to show"
                value={layout}
                onChange={setLayout}
                items={[{ id: "chat" as const, label: "Conversation" }, ...(narrow ? [] : [{ id: "both" as const, label: "Both" }]), { id: "list" as const, label: "Patterns" }]}
              />
            )}
            {admin && (
              <button type="button" className="btn" onClick={() => put("harvest", "1")}>
                Harvest
              </button>
            )}
            {admin && (
              <button type="button" className="btn primary" onClick={() => setPublishing(true)}>
                Publish{accepted ? ` ${accepted}` : ""}
              </button>
            )}
            <More
              id={id}
              onStart={data?.standards.some((s) => s.latest) ? start : undefined}
              onAsk={admin && data?.librarian && data.sources.length && patterns.length ? () => setAsking(true) : undefined}
            />
          </>
        }
      />
      <ErrorBar error={error} />
      {board && <JoinBanner board={board} />}
      {!data ? (
        !error && <div className="stage-body mono-meta">reading the library…</div>
      ) : tab === "learns" ? (
        <Learns lib={id} view={data} admin={admin} onHarvest={() => put("harvest", "1")} />
      ) : tab === "people" ? (
        <LibraryPeople id={id} />
      ) : tab === "uses" ? (
        <Uses view={data} onStart={data.standards.some((s) => s.latest) ? start : undefined} />
      ) : (
        <div className={`lib-work ${layout}`}>
          {layout !== "list" && (
            <section className="lib-chat pane" aria-label="conversation with the librarian">
              {librarian ? (
                <div className="pane-body">
                  <SessionView key={librarian.name} name={librarian.name} pane={{ id: `library:${id}`, focused: false }} />
                </div>
              ) : (
                <Empty>
                  <p>{data.librarian ? "The librarian is on a machine that this console can't reach now." : admin ? "The conversation with the librarian starts with your first harvest." : "The people who publish here each talk with a librarian of their own."}</p>
                  {admin && !data.librarian && (
                    <button type="button" className="btn primary" onClick={() => put("harvest", "1")}>
                      Harvest projects
                    </button>
                  )}
                </Empty>
              )}
            </section>
          )}
          {layout !== "chat" && (
            <section className="lib-list" aria-label="patterns">
              {open ? (
                <PatternView
                  key={open.key}
                  lib={id}
                  p={open}
                  notes={data.notes}
                  admin={admin}
                  onBack={() => put("pattern", null)}
                  onBuild={admin ? () => build(open) : undefined}
                  onDiscuss={librarian ? () => discuss(`About ${open.title} (${open.name}): `) : undefined}
                />
              ) : (
                <List lib={id} view={data} patterns={patterns} admin={admin} onOpen={(p) => put("pattern", p.key)} onDiscuss={librarian ? discuss : undefined} />
              )}
            </section>
          )}
        </div>
      )}
      {params.get("harvest") && data && (
        <HarvestDialog
          lib={id}
          mesh={info?.mesh}
          view={data}
          onClose={() => put("harvest", null)}
          onStarted={toChat}
        />
      )}
      {asking && data && (
        <AskDialog
          lib={id}
          view={data}
          onClose={() => setAsking(false)}
          onAsked={() => {
            setAsking(false);
            toChat();
          }}
        />
      )}
      {publishing && data && <PublishDialog lib={id} view={data} patterns={patterns} onClose={() => setPublishing(false)} />}
    </div>
  );
}

/** The page's ⋯: a library is a project, so its people and settings are where a project's are. */
function More({ id, onStart, onAsk }: { id: string; onStart?: () => void; onAsk?: () => void }) {
  const nav = useNavigate();
  const btn = useRef<HTMLButtonElement | null>(null);
  const [at, setAt] = useState<{ top: number; left: number; right: number } | null>(null);
  return (
    <>
      <button
        ref={btn}
        type="button"
        className="ib bar-menu-btn"
        aria-label="more about this library"
        aria-haspopup="menu"
        aria-expanded={!!at}
        onClick={() => {
          const r = btn.current?.getBoundingClientRect();
          setAt((cur) => (cur || !r ? null : { top: r.bottom + 4, left: r.left, right: Math.max(8, window.innerWidth - r.right) }));
        }}
      >
        <Icon name="more" size={18} />
      </button>
      <SessionMenu open={!!at} anchor={at} onClose={() => setAt(null)}>
        {onStart && (
          <MenuRow
            label="Start a project"
            hint="from this library's patterns"
            onClick={() => {
              setAt(null);
              onStart();
            }}
          />
        )}
        {onAsk && (
          <MenuRow
            label="Ask the projects"
            hint="agents you pick read the librarian's drafts"
            onClick={() => {
              setAt(null);
              onAsk();
            }}
          />
        )}
        <MenuRow label="People and settings" hint="who is on the library, its settings, and deleting it" onClick={() => nav(`/project/${encodeURIComponent(id)}`)} />
      </SessionMenu>
    </>
  );
}

function List({ lib, view, patterns, admin, onOpen, onDiscuss }: { lib: string; view: LibraryView; patterns: Pattern[]; admin: boolean; onOpen: (p: Pattern) => void; onDiscuss?: (about: string) => void }) {
  const [filter, setFilter] = useState<PatternFilter>("all");
  const [err, setErr] = useState<string | null>(null);
  const n = (f: PatternFilter) => patterns.filter((p) => inFilter(p, f)).length;
  const filters: [PatternFilter, string][] = [
    ["all", "All"],
    ["review", "To review"],
    ["found", "Found"],
    ["skipped", "Not wanted"],
  ];
  const at = n(filter) || filter === "all" ? filter : "all";
  // The librarian's order when it gave one, until you choose.
  const [sort, setSort] = useState<PatternSort>(() => (localStorage.getItem(SORT) === "name" ? "name" : "place"));
  const ordered = patterns.some((p) => p.place);
  const by = ordered ? sort : "name";
  const shown = sortPatterns(patterns.filter((p) => inFilter(p, at)), by);
  const questions = openQuestions(view.notes);
  const faults = openFaults(view.notes);
  const set = (p: Pattern, state: "wanted" | "skipped") => {
    setErr(null);
    api.libraryDraft(lib, p.draft!.id, { state }).catch((e) => setErr(errText(e)));
  };
  return (
    <>
      {admin && questions.length > 0 && (
        <section className="lib-calls">
          <h3>Needs your call</h3>
          {questions.map((q) => (
            <Question key={q.id} lib={lib} q={q} onDiscuss={onDiscuss} />
          ))}
        </section>
      )}
      {patterns.length > 0 && (
        <div className="lib-files" role="group" aria-label="which patterns">
          {filters
            .filter(([f]) => f === "all" || n(f) > 0)
            .map(([f, label]) => (
              <button key={f} type="button" className={`btn ghost sm${at === f ? " on" : ""}`} aria-pressed={at === f} onClick={() => setFilter(f)}>
                {label} {n(f)}
              </button>
            ))}
          {ordered && (
            <Segmented
              className="lib-sort"
              label="sort the patterns"
              value={by}
              onChange={(s) => {
                localStorage.setItem(SORT, s);
                setSort(s);
              }}
              items={[
                { id: "place" as const, label: "Librarian's order", title: "the order the librarian suggests, because some patterns build on others" },
                { id: "name" as const, label: "Name", title: "by state, then by name" },
              ]}
            />
          )}
        </div>
      )}
      {err && <div className="error-text">{err}</div>}
      {patterns.length === 0 && (
        <Empty>
          <p>{view.sources.length ? "Nothing here yet. What the librarian finds shows up as it reads." : "Nothing here yet. Harvest the projects that show your best work."}</p>
        </Empty>
      )}
      {patterns.length > 0 && shown.length === 0 && <p className="np-hint">Everything that was found is under Not wanted.</p>}
      {shown.length > 0 && (
        <ul className="lib-rows">
          {shown.map((p) => (
            <li key={p.key} className={p.state}>
              <button type="button" className="lib-row" onClick={() => onOpen(p)}>
                <span className="lib-row-title">{by === "place" && p.place ? `${p.place}. ` : ""}{p.title}</span>
                <span className="lib-row-about">{p.description}</span>
              </button>
              <span className="lib-row-end">
                {p.look && <span className="chip idle" title={lookHint}>{lookWord}</span>}
                {admin && p.state === "found" ? (
                  <>
                    <button type="button" className="btn sm" onClick={() => set(p, "wanted")}>
                      Write it up
                    </button>
                    <button type="button" className="btn ghost sm" onClick={() => set(p, "skipped")}>
                      Not this
                    </button>
                  </>
                ) : (
                  <Chip p={p} />
                )}
              </span>
            </li>
          ))}
        </ul>
      )}
      {admin && faults.length > 0 && (
        <section className="lib-faults">
          <h3>Seen in your projects</h3>
          <p className="np-hint">The librarian saw these on the way. Nothing goes to a project until you send it.</p>
          {faults.map((f) => (
            <Fault key={f.id} lib={lib} f={f} source={view.sources.find((s) => s.project === f.project)} />
          ))}
        </section>
      )}
    </>
  );
}

function Question({ lib, q, onDiscuss }: { lib: string; q: LibraryNote; onDiscuss?: (about: string) => void }) {
  const [own, setOwn] = useState(!q.choices?.length);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const answer = (t: string) => {
    setBusy(true);
    setErr(null);
    api
      .libraryNote(lib, q.id, { answer: t })
      .catch((e) => setErr(errText(e)))
      .finally(() => setBusy(false));
  };
  return (
    <div className="lib-q">
      <p>{q.text}</p>
      {!!q.touches?.length && <span className="mono-meta">about {q.touches.map((t) => titleOf(undefined, t)).join(", ")}</span>}
      <div className="lib-files">
        {(q.choices ?? []).map((c) => (
          <button key={c} type="button" className="btn sm" disabled={busy} onClick={() => answer(c)}>
            {c}
          </button>
        ))}
        {!own && (
          <button type="button" className="btn ghost sm" onClick={() => setOwn(true)}>
            Another answer
          </button>
        )}
        {onDiscuss && (
          <button type="button" className="btn ghost sm" onClick={() => onDiscuss(`About your question “${q.text}”: `)}>
            Discuss
          </button>
        )}
      </div>
      {own && (
        <form
          className="lib-ask"
          onSubmit={(e) => {
            e.preventDefault();
            if (text.trim()) answer(text.trim());
          }}
        >
          <input value={text} onChange={(e) => setText(e.target.value)} placeholder="Your answer" aria-label="your answer" />
          <button type="submit" className="btn sm" disabled={busy || !text.trim()}>
            Answer
          </button>
        </form>
      )}
      {err && <div className="error-text">{err}</div>}
    </div>
  );
}

/** A fault that the librarian saw: it goes to its project as a request, or away. */
function Fault({ lib, f, source }: { lib: string; f: LibraryNote; source?: LibrarySource }) {
  const [title, setTitle] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  // Made in the project already: a retry only writes that down.
  const [sent, setSent] = useState<string | null>(null);
  const run = async (what: () => Promise<unknown>) => {
    setBusy(true);
    setErr(null);
    try {
      await what();
    } catch (e) {
      setErr(errText(e));
    }
    setBusy(false);
  };
  const send = () =>
    run(async () => {
      let item = sent;
      if (!item) {
        item = (await api.workRequest(lib, f.project!, title!.trim(), f.text)).item.id;
        setSent(item);
      }
      await api.libraryNote(lib, f.id, { sent: item });
    });
  return (
    <div className="lib-q">
      <p>{f.text}</p>
      {title === null ? (
        <div className="lib-files">
          {f.project && (
            <button type="button" className="btn sm" onClick={() => setTitle(f.text.split(/[.\n]/)[0].slice(0, 100))}>
              Send to {source?.name ?? "its project"}
            </button>
          )}
          <button type="button" className="btn ghost sm" disabled={busy} onClick={() => void run(() => api.libraryNote(lib, f.id, { drop: true }))}>
            Dismiss
          </button>
        </div>
      ) : (
        <form
          className="lib-ask"
          onSubmit={(e) => {
            e.preventDefault();
            void send();
          }}
        >
          <input value={title} onChange={(e) => setTitle(e.target.value)} aria-label="title of the work item" autoFocus />
          <button type="submit" className="btn primary sm" disabled={busy || !title.trim()}>
            Ask {source?.name ?? "the project"} for it
          </button>
          <button type="button" className="btn ghost sm" onClick={() => setTitle(null)}>
            Cancel
          </button>
        </form>
      )}
      {err && <div className="error-text">{err}</div>}
    </div>
  );
}

function Learns({ lib, view, admin, onHarvest }: { lib: string; view: LibraryView; admin: boolean; onHarvest: () => void }) {
  const [asking, setAsking] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const word = { on: "", off: " (off)", others: " (someone else's machine)" };
  if (!view.sources.length)
    return (
      <div className="stage-body">
        <Empty>
          <p>{admin ? "The projects you harvest are listed here." : "Only the people who publish here see which projects it learns from."}</p>
          {admin && (
            <button type="button" className="btn primary" onClick={onHarvest}>
              Harvest projects
            </button>
          )}
        </Empty>
      </div>
    );
  return (
    <div className="stage-body lib-tab">
      <div className="lib-table">
        <table className="table">
          <thead>
            <tr>
              <th>Project</th>
              <th>Repositories, and where they are</th>
              <th>Read</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {view.sources.map((s) => (
              <tr key={s.project}>
                <td>
                  <Link to={`/project/${encodeURIComponent(s.project)}`}>{s.name}</Link>
                  {s.note && <div className="np-hint">{s.note}</div>}
                  {s.ask?.length ? <div className="np-hint">Side copies of {s.ask.map((a) => `@${a}`).join(", ")}</div> : null}
                </td>
                <td>
                  {s.unreadable ? (
                    <span className="np-hint">{s.unreadable}</span>
                  ) : s.repos.length ? (
                    s.repos.map((r) => (
                      <div key={`${r.repo}@${r.node}`}>
                        <code>{r.repo}</code> on {r.node}
                        {word[r.state]}
                      </div>
                    ))
                  ) : (
                    <span className="np-hint">none: no agent of the project works in a repository</span>
                  )}
                </td>
                <td className="mono-meta">{s.read_at ? `${relTime(s.read_at)} ago` : "not yet"}</td>
                <td>
                  {admin &&
                    (asking === s.project ? (
                      <span className="inline-confirm">
                        <button
                          type="button"
                          className="btn sm"
                          onClick={() => {
                            setAsking(null);
                            api.librarySourceDrop(lib, s.project).catch((e) => setErr(errText(e)));
                          }}
                        >
                          Stop reading it
                        </button>
                        <button type="button" className="btn ghost sm" onClick={() => setAsking(null)}>
                          Keep it
                        </button>
                      </span>
                    ) : (
                      <button type="button" className="btn ghost sm" onClick={() => setAsking(s.project)}>
                        Remove
                      </button>
                    ))}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {err && <div className="error-text">{err}</div>}
      <p className="np-hint">The librarian reads each project's files, decisions, and work items over your mesh. It changes nothing there. When a machine is off, it says what it couldn't read. What it took from a project stays when you remove the project.</p>
    </div>
  );
}

function Uses({ view, onStart }: { view: LibraryView; onStart?: () => void }) {
  const users = usersOf(view.uses);
  if (!users.length)
    return (
      <div className="stage-body">
        <Empty>
          <p>No project that you can see uses this library yet.</p>
          {onStart && (
            <button type="button" className="btn primary" onClick={onStart}>
              Start a project
            </button>
          )}
        </Empty>
      </div>
    );
  return (
    <div className="stage-body lib-tab">
      <div className="lib-table">
        <table className="table">
          <thead>
            <tr>
              <th>Project</th>
              <th>Uses</th>
              <th>What it said about the newest version</th>
            </tr>
          </thead>
          <tbody>
            {users.flatMap((p) =>
              p.uses.map((u, i) => {
                const newest = view.standards.find((s) => s.name === u.name)?.latest;
                const r = u.reviewed && newest && u.reviewed.version >= newest.version ? u.reviewed : null;
                const behind = !!newest && u.version < newest.version;
                return (
                  <tr key={`${p.project}:${u.name}`}>
                    <td>{i === 0 && <Link to={`/project/${encodeURIComponent(p.project)}`}>{p.name}</Link>}</td>
                    <td>
                      {titleOf(newest?.title, u.name)} <span className="mono-meta">version {u.version}</span>
                    </td>
                    <td>
                      {!behind ? (
                        <span className="np-hint">has the newest</span>
                      ) : r ? (
                        <>
                          <span className="chip idle">{r.word}</span>
                          {r.word === "later" && r.until ? <span className="mono-meta"> until {new Date(r.until * 1000).toISOString().slice(0, 10)}</span> : null}
                        </>
                      ) : (
                        <span className="np-hint">nothing yet: version {newest.version} is out</span>
                      )}
                    </td>
                  </tr>
                );
              }),
            )}
          </tbody>
        </table>
      </div>
      <p className="np-hint">This is what each project said. It doesn't prove that a project follows a pattern.</p>
    </div>
  );
}
