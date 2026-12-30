import { backgroundLabel } from "./background";
import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { GoalPip } from "./goalMark";
import { MeasurePages } from "./measure";
import { scoped } from "./profiles";
import { Link, Navigate, NavLink, Route, Routes, useLocation, useNavigate } from "react-router-dom";
import { api, type Agent, type BusMessage, type NodeInfo } from "./api";
import { useMedia, usePoll } from "./hooks";
import { Icon, type IconName } from "./icons";
import { BoardMeter, Meter, presenceOf } from "./components";
import { ORG_PATH, openOrg, orgHint, useOrgLinks, type OrgLink } from "./orgLinks";
import { boardStatus, describeStatus, railProjects, useBoards } from "./boardStatus";
import Now from "./pages/Now";
import Conversations from "./pages/Conversations";
import Session from "./pages/Session";
import View from "./pages/View";
import Workflow from "./pages/Workflow";
import WorkPage from "./pages/Work";
import Organization from "./pages/Organization";
import BoardPage, { BoardsPage } from "./pages/Board";
import RemovedProjects from "./pages/RemovedProjects";
import Join from "./pages/Join";
import Plugins from "./pages/Plugins";
import Usage from "./pages/Usage";
import Settings from "./pages/Settings";
import Files from "./pages/Files";
import Changes from "./pages/Changes";
import Attach from "./pages/Attach";
import { wouldLose } from "./ownMachine";
import { UpdateDialog } from "./updateDialog";
import { noNodeWord, tunnel, isOwnFirst } from "./tunnel";
import Mesh from "./pages/Mesh";
import History from "./pages/History";
import Preview from "./pages/Preview";
import Search from "./pages/Search";
import Palette from "./Palette";
import { Feedback, openFeedback } from "./feedback";
import { NewMenu, NewProjectHost, openNewProject } from "./newProject";
import { isClosed } from "./yours";
import { NewSessionHost, openNewSession } from "./sessionStart";
import { setOwnerName, setSelfNode } from "./agentAddr";
import { NoticesBell, NoticesProvider } from "./notices";
import { GlobalHotkeys, HotkeysProvider } from "./hotkeys";
import { evictStaleTranscripts } from "./transcript";
import { pwa, setBadge } from "./pwa";
import { activeConnection, connectionSummary, hosted } from "./connections";
import { activeProfile, addProfile, listProfiles, onProfilesChange, profileName, setProfileMesh, switchTo } from "./profiles";
import { peek } from "./peek";
import { MenuGroup, MenuRow, SessionMenu } from "./sessionBar";
import { safeDecode } from "./util";
import { useLibraries } from "./libraries";
import { LibrariesPage, LibraryPage } from "./pages/LibraryPage";
import { agentPath, HomeRedirect } from "./agentRoutes";
import { projectsOf } from "./boardOps";

export interface AppData {
  agents: Agent[];
  agentsError: string | null;
  agentsLoaded: boolean;
  refreshAgents: () => Promise<void>;
  inbox: BusMessage[];
  refreshInbox: () => Promise<void>;
  /** Agents with a permission prompt or question open for the operator
   *  (`/api/needs` prompts), fleet-wide. */
  waiting: Set<string>;
  node: NodeInfo | null;
  refreshNode: () => Promise<void>;
}

const AppDataContext = createContext<AppData>({
  agents: [],
  agentsError: null,
  agentsLoaded: false,
  refreshAgents: async () => {},
  inbox: [],
  refreshInbox: async () => {},
  waiting: new Set(),
  node: null,
  refreshNode: async () => {},
});

/** Housekeeping for the browser-side transcript cache (transcript.ts). */
function useTranscriptEviction() {
  useEffect(() => {
    void evictStaleTranscripts();
    const t = window.setInterval(() => void evictStaleTranscripts(), 3600 * 1000);
    return () => window.clearInterval(t);
  }, []);
}

export function useAppData(): AppData {
  return useContext(AppDataContext);
}

// The rail (PROPOSALS-2026-12-D, W3): the surfaces as icons, their
// hotkey letters in the tooltips. `phone`: on the bottom bar at phone
// width; the rest are in the More sheet there. Nothing is hidden.
const NAV: { to: string; key: string; label: string; icon: IconName; hint: string; end?: boolean; phone?: boolean; low?: boolean }[] = [
  { to: "/", key: "N", label: "Now", icon: "now", hint: "what needs you, and the agents at work", end: true, phone: true },
  { to: "/projects", key: "B", label: "Projects", icon: "projects", hint: "every project, its desk and its brief", phone: true },
  { to: "/work", key: "W", label: "Work", icon: "work", hint: "what is open and finished, across your projects" },
  { to: "/library", key: "L", label: "Library", icon: "library", hint: "the patterns your projects start from" },
  { to: "/flow", key: "F", label: "Flow", icon: "flow", hint: "the messages between agents, and yours", phone: true },
  { to: "/search", key: "S", label: "Search", icon: "search", hint: "every transcript on the mesh", phone: true },
  { to: "/history", key: "H", label: "History", icon: "history", hint: "every session, by repo" },
  { to: "/mesh", key: "M", label: "Mesh", icon: "mesh", hint: "nodes, repositories, and the map", low: true },
  { to: "/plugins", key: "P", label: "Plugins", icon: "plugins", hint: "library, skills, and templates", low: true },
  { to: "/usage", key: "U", label: "Usage", icon: "usage", hint: "cost and tokens, by agent and day", low: true },
  { to: "/settings", key: ",", label: "Settings", icon: "settings", hint: "this device, your machines, projects, and repositories", low: true },
];

/** The phone's More sheet: every rail item that is not on the bottom bar,
 *  the palette, and this console's own (install, version, feedback). */
function MoreSheet({ open, onClose, asked, orgs }: { open: boolean; onClose: () => void; asked: number; orgs: OrgLink[] }) {
  const nav = useNavigate();
  const { node } = useAppData();
  const [, setTick] = useState(0);
  useEffect(() => pwa.onChange(() => setTick((n) => n + 1)), []);
  const go = (to: string) => {
    onClose();
    nav(to);
  };
  return (
    <SessionMenu open={open} onClose={onClose} anchor={null}>
      <div className="menu-head">
        <span>More</span>
      </div>
      <MenuGroup label="Start">
        <MenuRow label="New project" hint="a place for work, with its first agent" onClick={() => { onClose(); openNewProject(); }} />
        <MenuRow label="New agent" hint="in a project you have" onClick={() => { onClose(); openNewSession(); }} />
      </MenuGroup>
      <MenuGroup label="Pages">
        {NAV.filter((n) => !n.phone).map((n) => (
          <MenuRow key={n.to} label={n.label} hint={n.hint} mark={n.label === "Library" && asked > 0 ? `${asked} ${asked === 1 ? "question" : "questions"} for you` : undefined} onClick={() => go(n.to)} />
        ))}
        <MenuRow label="Command palette" hint="every agent control and page, by name" onClick={() => { onClose(); window.dispatchEvent(new Event("aspen:palette")); }} />
      </MenuGroup>
      {orgs.length > 0 && (
        <MenuGroup label={orgs.length === 1 ? "Organization" : "Organizations"}>
          {orgs.map((o) => (
            <MenuRow key={o.mesh} label={o.name} hint={orgHint(o)} onClick={() => { onClose(); openOrg(o, nav); }} />
          ))}
        </MenuGroup>
      )}
      <MenuGroup label="This console">
        {pwa.canInstall && <MenuRow label="Install as app" hint="its own window, and the needs-you count on the icon" onClick={() => { onClose(); void pwa.install(); }} />}
        {pwa.needRefresh ? (
          <MenuRow label={`Console v${__ASPEN_UI_VERSION__}`} hint="a newer build is available; to use it, reload" mark="reload for the new version" onClick={() => pwa.reload()} />
        ) : (
          <MenuRow label={`Console v${__ASPEN_UI_VERSION__}${node ? ` · node v${node.version}` : ""}`} hint={`build ${__ASPEN_UI_SHA__} · tap to check for a newer console and reload`} onClick={() => { onClose(); pwa.checkAndReload(); }} />
        )}
        <MenuRow label="Send feedback" hint="an issue on GitHub, and a report of how Aspen behaved to go with it" onClick={() => { onClose(); openFeedback(); }} />
      </MenuGroup>
    </SessionMenu>
  );
}

// ── working set: pinned + recently opened sessions (per browser) ──────────
const WS_KEY = "aspen.workingSet";
interface WorkingSet {
  pinned: string[];
  recent: string[];
}
function loadWorkingSet(): WorkingSet {
  try {
    const raw = localStorage.getItem(scoped(WS_KEY));
    if (raw) {
      const v = JSON.parse(raw) as Partial<WorkingSet>;
      return { pinned: v.pinned ?? [], recent: v.recent ?? [] };
    }
  } catch {
    /* storage unavailable */
  }
  return { pinned: [], recent: [] };
}
function saveWorkingSet(ws: WorkingSet) {
  try {
    localStorage.setItem(scoped(WS_KEY), JSON.stringify(ws));
  } catch {
    /* storage unavailable */
  }
}

/** The column's state: open or collapsed to the rail (remembered), and
 *  focus mode (this visit). Below 1100 px the column starts collapsed and
 *  opens only when asked, for this visit. */
function useShellState() {
  const narrowWindow = useMedia("(max-width: 1100px)");
  const [stored, setStored] = useState<boolean>(() => {
    try {
      return localStorage.getItem("aspen.rail") === "narrow";
    } catch {
      return false;
    }
  });
  const [narrowOpen, setNarrowOpen] = useState(false);
  const collapsed = narrowWindow ? !narrowOpen : stored;
  const toggle = () => {
    if (narrowWindow) {
      setNarrowOpen((o) => !o);
      return;
    }
    setStored((cur) => {
      const next = !cur;
      try {
        localStorage.setItem("aspen.rail", next ? "narrow" : "wide");
      } catch {
        // fine: this visit only
      }
      return next;
    });
  };
  // Settings has a switch for it.
  useEffect(() => {
    window.dispatchEvent(new Event("aspen:rail-is"));
  }, [stored]);
  const [focusMode, setFocusMode] = useState(false);
  useEffect(() => {
    document.body.classList.toggle("focus-mode", focusMode);
  }, [focusMode]);
  // The hotkeys and the palette signal these.
  const toggleRef = useRef(toggle);
  toggleRef.current = toggle;
  useEffect(() => {
    const onRail = () => toggleRef.current();
    const onFocus = (e: Event) => {
      const want = (e as CustomEvent<boolean | undefined>).detail;
      setFocusMode((f) => (typeof want === "boolean" ? want : !f));
    };
    window.addEventListener("aspen:rail", onRail);
    window.addEventListener("aspen:focus", onFocus);
    return () => {
      window.removeEventListener("aspen:rail", onRail);
      window.removeEventListener("aspen:focus", onFocus);
    };
  }, []);
  // Esc leaves focus mode, unless something else (a menu, a dialog, a
  // field) takes it first.
  useEffect(() => {
    if (!focusMode) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      const t = e.target as HTMLElement | null;
      if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable)) return;
      setFocusMode(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [focusMode]);
  return { collapsed, toggle, focusMode, setFocusMode };
}

/** The icon rail: the brand, the surfaces, and the bell. On a phone it is
 *  the bottom bar: four surfaces and More. */
function Rail({ collapsed, onExpand, phone }: { collapsed: boolean; onExpand: () => void; phone: boolean }) {
  const { inbox } = useAppData();
  const needs = inbox.length;
  const { libraries } = useLibraries();
  const asked = libraries.reduce((n, l) => n + l.questions, 0);
  const orgs = useOrgLinks();
  const [moreOpen, setMoreOpen] = useState(false);
  const [pwaTick, setPwaTick] = useState({ needRefresh: pwa.needRefresh });
  useEffect(() => pwa.onChange(() => setPwaTick({ needRefresh: pwa.needRefresh })), []);
  // What More's mark stands for; the same words mark the row in its sheet.
  const moreWhy = [asked > 0 && `${asked} ${asked === 1 ? "question" : "questions"} for you in Library`, pwaTick.needRefresh && "a new console version is ready"].filter(Boolean).join(", ");
  const item = (n: (typeof NAV)[number]) => (
    <NavLink key={n.to} to={n.to} end={n.end} className={({ isActive }) => `ri${isActive ? " on" : ""}${n.phone ? " ri-phone" : ""}`} title={`${n.label} · ${n.key}`} aria-label={n.label}>
      <Icon name={n.icon} size={19} />
      <span className="ri-label">{n.label}</span>
      {(n.label === "Now" || n.label === "Flow") && needs > 0 && <span className="pill" title={`${needs} unread for you`}>{needs}</span>}
      {n.label === "Library" && asked > 0 && <span className="pill" title={`${asked} ${asked === 1 ? "question" : "questions"} for you in your libraries`}>{asked}</span>}
    </NavLink>
  );
  return (
    <nav className="irail" aria-label="primary">
      <Link to="/" className="irail-brand" title="Aspen" aria-label="Aspen, go to Now">
        <img className="brand-mark" src={`${import.meta.env.BASE_URL}aspen-mark.svg`} alt="" width="20" height="20" />
      </Link>
      {collapsed && !phone && (
        <>
          <button type="button" className="ri ri-tog" onClick={onExpand} title="Show the working-set column ( [ )" aria-label="show the working-set column">
            <Icon name="colopen" size={19} />
          </button>
          <span className="irail-rule" />
        </>
      )}
      {NAV.filter((n) => !n.low).map(item)}
      <span className="irail-gap" />
      {/* The controller's home page isn't the console's: a plain link leaves. */}
      {orgs.map((o) => o.views ? (
        <NavLink key={o.mesh} to={ORG_PATH} className={({ isActive }) => `ri${isActive ? " on" : ""}`} title={`${o.name}: ${orgHint(o)}`} aria-label={o.name}>
          <Icon name="org" size={19} />
        </NavLink>
      ) : (
        <a key={o.mesh} className="ri" href={o.url} {...(o.here ? {} : { target: "_blank", rel: "noreferrer" })} title={`${o.name}: ${orgHint(o)}${o.here ? "" : " (opens a new tab)"}`} aria-label={`${o.name}'s home page`}>
          <Icon name="org" size={19} />
        </a>
      ))}
      {NAV.filter((n) => n.low).map(item)}
      <button type="button" className="ri ri-more" onClick={() => setMoreOpen(true)} title={moreWhy ? `More: ${moreWhy}` : "More"} aria-label={moreWhy ? `More: ${moreWhy}` : "More"} aria-haspopup="menu" aria-expanded={moreOpen}>
        <Icon name="more" size={19} />
        <span className="ri-label">More</span>
        {asked > 0 ? <span className="pill" title={moreWhy}>{asked}</span> : pwaTick.needRefresh ? <span className="ri-note" title={moreWhy} /> : null}
      </button>
      <MoreSheet open={moreOpen} onClose={() => setMoreOpen(false)} asked={asked} orgs={orgs} />
      {!phone && (
        <>
          <span className="irail-rule" />
          <NoticesBell rail />
        </>
      )}
    </nav>
  );
}

/** The working-set column: the mesh and +, then pinned agents, the
 *  projects (the open one shows its members), and recent agents; at the
 *  foot, the fleet's counts and the version. The whole roster lives in
 *  Now. */
function WorkingColumn({ onCollapse }: { onCollapse: () => void }) {
  // The shared hook (boardStatus.ts). Saves and deletes signal
  // `aspen:boards`, so it follows them at once.
  const boards = useBoards();
  const [strayOpen, setStrayOpen] = useState(() => localStorage.getItem("aspen.strayOpen") === "1");
  // Boards load after agents: until they do, no one counts as homeless.
  const { agents, waiting, node } = useAppData();
  const homeless = boards.length === 0 ? [] : agents.filter((a) => !a.moved_to && projectsOf(boards, a.address ?? a.name).length === 0);
  const rail = useMemo(() => railProjects(boards, agents, waiting), [boards, agents, waiting]);
  const location = useLocation();
  const [ws, setWs] = useState<WorkingSet>(loadWorkingSet);
  // The member focused on the open project's desk (Board.tsx says).
  const [deskFocus, setDeskFocus] = useState<{ id: string | null; agent: string | null }>({ id: null, agent: null });
  useEffect(() => {
    const on = (e: Event) => setDeskFocus((e as CustomEvent<{ id: string | null; agent: string | null }>).detail);
    window.addEventListener("aspen:board-focus", on);
    return () => window.removeEventListener("aspen:board-focus", on);
  }, []);
  // Visiting a session adds it to the recents.
  useEffect(() => {
    const m = /^\/session\/([^/]+)/.exec(location.pathname) ?? /^\/project\/[^/]+\/agent\/([^/]+)/.exec(location.pathname);
    if (!m) return;
    const name = safeDecode(m[1]);
    setWs((cur) => {
      if (cur.recent[0] === name) return cur;
      const recent = [name, ...cur.recent.filter((n) => n !== name)].slice(0, 8);
      const next = { ...cur, recent };
      saveWorkingSet(next);
      return next;
    });
  }, [location.pathname]);
  const openProject = /^\/(?:project|board)\/([^/?]+)/.exec(location.pathname)?.[1] ?? null;

  function togglePin(name: string) {
    setWs((cur) => {
      const pinned = cur.pinned.includes(name) ? cur.pinned.filter((n) => n !== name) : [...cur.pinned, name];
      const next = { ...cur, pinned };
      saveWorkingSet(next);
      return next;
    });
  }

  const byName = new Map(agents.map((a) => [a.name, a] as const));
  const busy = agents.filter((a) => a.live && a.turn_state === "busy").length;
  const idle = agents.filter((a) => a.live && a.turn_state !== "busy").length;
  const off = agents.length - busy - idle;
  const pinnedRows = ws.pinned.map((n) => byName.get(n)).filter((a): a is Agent => !!a);
  const recentRows = ws.recent
    .filter((n) => !ws.pinned.includes(n))
    .map((n) => byName.get(n))
    .filter((a): a is Agent => !!a);

  const agentRow = (a: Agent, pinned: boolean) => {
    const bare = a.bare ?? a.name.split("@")[0];
    const pres = presenceOf(a.live, a.turn_state);
    // Its page lives in its project (PROPOSALS-2026-12-H).
    const home = projectsOf(boards, a.name)[0];
    const to = agentPath(a.name, home?.id);
    const on = location.pathname === to || location.pathname === `/session/${encodeURIComponent(a.name)}`;
    return (
      <NavLink
        key={a.name}
        to={to}
        className={() => `col-row col-agent${on ? " on" : ""}`}
        title={`${[a.title, a.repo ?? `remote · ${a.node}`].filter(Boolean).join(" · ")} · ${a.live ? (a.turn_state ?? "running") : "not running"}`}
      >
        <Meter presence={pres} />
        <span className="col-name mono">@{bare}</span>
        {waiting.has(a.name) && <span className="rail-wait-pip" title="waiting on you: a permission prompt or question is open" aria-label="waiting on you" />}
        {(a.activities?.running ?? 0) > 0 && (
          <span className="rail-activity-pip" title={backgroundLabel(a.activities)} aria-label="background activity running" />
        )}
        <GoalPip goal={a.summary?.goal} />
        {a.pending > 0 && (
          <span className="badge-count" title={`${a.pending} ${a.pending === 1 ? "message" : "messages"} not yet delivered: a notice waits for the agent's next turn, and goes in with the next message it gets`}>
            {a.pending}
          </span>
        )}
        <span className="col-end" title={home ? `on the project “${home.name}”` : a.remote ? `on ${a.node}` : undefined}>{home ? home.name : a.remote ? a.node : `#${a.channel}`}</span>
        <button
          type="button"
          className="col-pin"
          title={pinned ? "Unpin" : "Pin to this column"}
          aria-label={pinned ? `unpin @${bare}` : `pin @${bare}`}
          aria-pressed={pinned}
          onClick={(e) => {
            e.preventDefault();
            e.stopPropagation();
            togglePin(a.name);
          }}
        >
          <Icon name={pinned ? "x" : "pin"} size={13} />
        </button>
      </NavLink>
    );
  };

  // What + offers: its menu, open at the button.
  const plusRef = useRef<HTMLButtonElement | null>(null);
  const [newAt, setNewAt] = useState<{ top: number; left: number; right: number } | null>(null);

  const stateWord = (a: Agent) => {
    const m = a.live && a.turn_state === "busy" ? a.summary?.watch?.mark : null;
    if (m) return m.kind === "quiet" ? "quiet" : m.kind === "tool" ? "long tool" : "retrying";
    return !a.live ? "stopped" : a.turn_state === "busy" ? "working" : a.summary?.limit ? "paused" : "idle";
  };

  return (
    <aside className="wcol" aria-label="working set">
      <div className="wcol-head">
        <MeshSwitcher node={node} stacked />
        <span className="spacer" />
        <button type="button" className="ib" onClick={onCollapse} title="Collapse the column ( [ )" aria-label="collapse the working-set column">
          <Icon name="colclose" size={18} />
        </button>
        <button
          ref={plusRef}
          type="button"
          className="ib bar-menu-btn"
          onClick={() => {
            const r = plusRef.current?.getBoundingClientRect();
            setNewAt((cur) => (cur || !r ? null : { top: r.bottom + 4, left: r.left, right: Math.max(8, window.innerWidth - r.left - 220) }));
          }}
          title="New project or agent"
          aria-label="new project or agent"
          aria-haspopup="menu"
          aria-expanded={!!newAt}
        >
          <Icon name="plus" size={18} />
        </button>
        <NewMenu open={!!newAt} anchor={newAt} onClose={() => setNewAt(null)} />
      </div>
      <div className="wcol-scroll">
        {pinnedRows.length > 0 && (
          <>
            <div className="wcol-sec">Pinned</div>
            {pinnedRows.map((a) => agentRow(a, true))}
          </>
        )}
        {(rail.shown.length > 0 || rail.hiddenWaiting.length > 0) && (
          <>
            <Link to="/projects" className="wcol-sec wcol-sec-link" title="All projects: show, hide and order them">
              Projects<span className="col-end">{rail.shown.length}</span>
            </Link>
            {rail.shown.map((b) => {
              // The project's members at a glance (BOARDS.md §10): a bar
              // each, busy first; the pips say who waits on you and who
              // runs background work.
              const st = boardStatus(b, agents, waiting);
              const open = b.id === openProject;
              return (
                <div key={b.id} className={`col-proj${open ? " open" : ""}`}>
                  <NavLink to={`/project/${b.id}`} className={({ isActive }) => `col-row col-board${isActive ? " on" : ""}`} title={`${b.name}: ${describeStatus(st)}`}>
                    <BoardMeter bars={st.bars} label={describeStatus(st)} />
                    <span className={`col-name${st.presence === "off" ? " dim" : ""}`}>{b.name}</span>
                    {st.waiting > 0 && <span className="rail-wait-pip" title={`${st.waiting} agent${st.waiting === 1 ? "" : "s"} in this project waiting on you`} aria-label="an agent in this project is waiting on you" />}
                    {st.activity > 0 && <span className="rail-activity-pip" title={`${st.activity} agent${st.activity === 1 ? "" : "s"} in this project with work running in the background`} aria-label="background activity in this project" />}
                  </NavLink>
                  {open &&
                    st.members.filter((a) => !isClosed(b, a.name)).map((a) => (
                      <Link
                        key={a.name}
                        to={`/project/${b.id}?agent=${encodeURIComponent(a.name)}`}
                        className={`col-row col-mem${deskFocus.id === b.id && deskFocus.agent === a.name ? " on" : ""}`}
                        title={`Focus @${a.bare ?? a.name.split("@")[0]} on the desk`}
                      >
                        <Meter presence={presenceOf(a.live, a.turn_state)} />
                        <span className="col-name mono">@{a.bare ?? a.name.split("@")[0]}</span>
                        {waiting.has(a.name) && <span className="rail-wait-pip" aria-label="waiting on you" />}
                        <span className={`col-end${a.summary?.watch?.mark && a.turn_state === "busy" ? " col-watch" : ""}`}>{stateWord(a)}</span>
                      </Link>
                    ))}
                </div>
              );
            })}
            {rail.hiddenWaiting.length > 0 && (
              <NavLink to="/projects" className="col-row" title={`Hidden from this column, waiting on you: ${rail.hiddenWaiting.map((b) => b.name).join(", ")}`}>
                <span className="col-name dim">hidden · {rail.hiddenWaiting.length} waiting</span>
                <span className="rail-wait-pip" aria-label="waiting on you" />
              </NavLink>
            )}
            {/* Agents on no project (PROPOSALS-2026-12-H): folded, so
                long-idle ones don't crowd the column. */}
            {homeless.length > 0 && (
              <button
                type="button"
                className="col-row col-fold"
                aria-expanded={strayOpen}
                onClick={() => {
                  localStorage.setItem("aspen.strayOpen", strayOpen ? "0" : "1");
                  setStrayOpen(!strayOpen);
                }}
                title="Agents on no project. To give one work, notes, and a desk, open it and add it to a project."
              >
                <span className="col-name dim">{strayOpen ? "▾" : "▸"} Not on a project</span>
                <span className="col-end">{homeless.length}</span>
              </button>
            )}
            {strayOpen && homeless.map((a) => agentRow(a, false))}
          </>
        )}
        <div className="wcol-sec">Recent</div>
        {recentRows.length === 0 && <div className="wcol-empty">Agents you open appear here. To keep one in this column, pin it.</div>}
        {recentRows.map((a) => agentRow(a, false))}
      </div>
      <div className="wcol-foot">
        <div className="wcol-counts" title="agents in a turn · live and idle · not running">
          <span><i className="presence-dot busy" /><b>{busy}</b> busy</span>
          <span><i className="presence-dot idle" /><b>{idle}</b> idle</span>
          <span><i className="presence-dot off" /><b>{off}</b> off</span>
        </div>
        <div className="wcol-ver">
          <VersionBadge node={node} />
          <TunnelPill />
          <MovePill />
          <PwaPill />
        </div>
      </div>
    </aside>
  );
}

/** The phone's top bar: the brand, the mesh, the palette and the bell. */
function PhoneTop() {
  const { node } = useAppData();
  return (
    <header className="phone-top">
      <span className="brand"><img className="brand-mark" src={`${import.meta.env.BASE_URL}aspen-mark.svg`} alt="" width="18" height="18" /><span className="brand-word">ASP<b>E</b>N</span></span>
      <MeshSwitcher node={node} />
      <span className="spacer" />
      <button type="button" className="ib" onClick={() => window.dispatchEvent(new Event("aspen:palette"))} title="Command palette" aria-label="open the command palette">
        <Icon name="palette" size={18} />
      </button>
      <NoticesBell />
      <MovePill />
    </header>
  );
}

/** Focus mode's way out, where no page head carries it. */
export function FocusExit({ inline = false }: { inline?: boolean } = {}) {
  return (
    <button type="button" className={`focus-exit${inline ? " inline" : ""}`} onClick={() => window.dispatchEvent(new CustomEvent("aspen:focus", { detail: false }))} title="Leave focus mode (Esc or \)">
      <Icon name="unfocus" size={14} /> Leave focus <kbd>Esc</kbd>
    </button>
  );
}

/** The oldest node this console works against (hosted builds). */
const MIN_NODE_VERSION = "0.25.0";
function cmpVersion(a: string, b: string): number {
  const pa = a.split(".").map((n) => parseInt(n, 10) || 0);
  const pb = b.split(".").map((n) => parseInt(n, 10) || 0);
  for (let i = 0; i < 3; i++) {
    if ((pa[i] ?? 0) !== (pb[i] ?? 0)) return (pa[i] ?? 0) - (pb[i] ?? 0);
  }
  return 0;
}

/** Daemon (API) version next to the UI's own build stamp. They come from the
 *  same workspace version, so a difference means this page is stale — a
 *  cached bundle after `aspen update --restart` — and needs a reload. */
function VersionBadge({ node }: { node: NodeInfo | null }) {
  const ui = __ASPEN_UI_VERSION__;
  const uiSha = __ASPEN_UI_SHA__;
  const nav = useNavigate();
  const { refreshNode } = useAppData();
  const [checking, setChecking] = useState<null | "…" | string>(null);
  if (!node) return null;
  // Hosted: the console and the node are on separate release trains
  // (PROPOSALS-2026-09-D.md §3); skew is normal, too old is a banner.
  if (hosted) {
    const old = cmpVersion(node.version, MIN_NODE_VERSION) < 0;
    return (
      <button
        type="button"
        className="btn ghost sm"
        onClick={() => (old ? nav("/mesh?view=machines#nodes") : pwa.checkAndReload())}
        title={old ? `this node runs v${node.version}; this console needs v${MIN_NODE_VERSION} or newer — update the node` : `node v${node.version} · console v${ui} (${uiSha}) — click to check for a newer console and reload`}
        style={old ? { color: "var(--sig-gate)" } : undefined}
      >
        {old ? `node v${node.version} — too old for this console` : `node v${node.version} · console v${ui}`}
      </button>
    );
  }
  async function checkNow() {
    setChecking("…");
    try {
      const r = await api.checkUpdatesAll();
      await refreshNode();
      const n = Object.keys(r.results).length;
      setChecking(r.behind > 0 ? `update available on ${r.behind} of ${n} nodes` : `up to date (${n} node${n === 1 ? "" : "s"})`);
      if (r.behind > 0) nav("/mesh?view=machines#nodes");
    } catch (e) {
      setChecking(e instanceof Error ? e.message : "check failed");
    }
    window.setTimeout(() => setChecking(null), 4000);
  }
  const stale = node.version !== ui || (node.sha && uiSha !== "unknown" && node.sha !== uiSha);
  const title = `api ${node.version}${node.sha ? ` (${node.sha})` : ""} · ui ${ui} (${uiSha})${
    stale ? " — reload to use the new console" : ""
  }`;
  const available = node.update_available && !node.update_skipped ? node.update_available : null;
  const servicing = node.service_state && node.service_state !== "ready" ? node.service_state : null;
  if (!stale && (available || servicing)) {
    return (
      <button
        type="button"
        className="btn ghost sm"
        onClick={() => nav("/mesh?view=machines#nodes")}
        title={
          servicing
            ? `this node is ${servicing}${node.service_detail ? ` — ${node.service_detail}` : ""}`
            : `v${available} is available — open Nodes to update`
        }
        style={{ color: "var(--sig-normal)" }}
      >
        ● v{node.version}
        {servicing ? ` · ${servicing}` : ` → v${available}`}
      </button>
    );
  }
  return stale ? (
    <button
      type="button"
      className="btn ghost sm"
      onClick={() => window.location.reload()}
      title={title}
      style={{ color: "var(--sig-normal)" }}
    >
      api {node.version} · ui {ui} — reload
    </button>
  ) : (
    <button
      type="button"
      className="btn ghost sm"
      onClick={() => void checkNow()}
      disabled={checking === "…"}
      title={`${title} — click to check for updates on every node`}
      style={{ color: "var(--text-dim)" }}
    >
      {checking === "…"
        ? "checking…"
        : checking
          ? checking
          : `v${node.version}${node.sha ? ` ${node.sha}` : ""}`}
    </button>
  );
}

/** An address no page answers: say so, instead of an empty stage. */
function NoPage() {
  const loc = useLocation();
  return (
    <div className="empty" style={{ padding: 24 }}>
      <p>This address matches no page: <span className="mono">{loc.pathname}</span></p>
      <p><Link to="/">Go to Now</Link></p>
    </div>
  );
}

function FlowRedirect() {
  const location = useLocation();
  return <Navigate to={location.pathname.replace(/^\/conversations/, "/flow")} replace />;
}

/** "via relay → node" while the console is attached through a relay
 *  (RELAY.md §11); click opens the attach page. */
function TunnelPill() {
  const [, setTick] = useState(0);
  useEffect(() => tunnel.onChange(() => setTick((n) => n + 1)), []);
  const nav = useNavigate();
  const conn = activeConnection();
  // An attached tunnel is what requests ride, whatever connection is
  // marked active: say that first.
  if (conn?.kind === "direct" && !tunnel.enabled) {
    return (
      <button className="btn ghost sm mono" onClick={() => nav("/settings/connections")} title={`talking to ${conn.url} directly`}>
        {conn.name}
      </button>
    );
  }
  if (!tunnel.enabled && tunnel.state === "off") return null;
  if (isOwnFirst(tunnel.error))
    return (
      <button className="btn ghost sm mono" onClick={() => nav("/settings/connections")} title={tunnel.error ?? undefined}>
        no machine for this console is on
      </button>
    );
  const color = tunnel.state === "up" ? "var(--live)" : tunnel.state === "down" ? "var(--sig-gate)" : "var(--sig-normal)";
  return (
    <button className="btn ghost sm mono" style={{ color: tunnel.error ? "var(--sig-gate)" : color }} onClick={() => nav("/settings/connections")} title={tunnel.error ?? `console attached through ${tunnel.config.relay}`}>
      {tunnel.directNode ? `direct → ${tunnel.directNode} · relay on standby` : tunnel.config.node ? `via relay → ${tunnel.config.node} · ${tunnel.state}` : `via relay · ${tunnel.state}`}{tunnel.error ? " · error" : ""}{!tunnel.directNode && tunnel.directNodes.length > 0 ? ` · direct to ${tunnel.directNodes.join(", ")}` : ""}
    </button>
  );
}

/** The console went to the person's own machine, or can go there
 *  (ownMachine.ts). */
function MovePill() {
  const [, setTick] = useState(0);
  useEffect(() => tunnel.onChange(() => setTick((n) => n + 1)), []);
  const [said, setSaid] = useState<string | null>(null);
  const moved = tunnel.moved;
  useEffect(() => {
    const left = moved ? moved.at + MOVED_FOR - Date.now() : 0;
    if (!moved || left <= 0) return;
    setSaid(moved.node);
    const t = window.setTimeout(() => setSaid(null), left);
    return () => window.clearTimeout(t);
  }, [moved?.node, moved?.at]); // eslint-disable-line react-hooks/exhaustive-deps
  const [stop, setStop] = useState(false);
  const offer = tunnel.offer;
  if (offer)
    return (
      <span className="move-pill" role="status">
        {offer.workspace ? "Your workspace is on." : `${offer.node} is on.`}{" "}
        <button type="button" className="btn sm" onClick={() => (wouldLose() ? setStop(true) : tunnel.switchTo(offer.node))} title={`Work through ${offer.node}, in place of the organization's machine. The page stays open.`}>
          Switch to it
        </button>
        {stop && <span> First save or clear what you're writing on this page.</span>}
      </span>
    );
  return said && said === tunnel.config.node ? <span className="move-pill" role="status">Now on {said}.</span> : null;
}
const MOVED_FOR = 60_000;

/** Which mesh this console is looking at (PROPOSALS-2026-09-F.md §2.2):
 *  a label always — served by a node, that node's mesh; hosted, the
 *  active profile's — and, hosted with more than one mesh, a menu that
 *  switches. The node's answer also names a profile that reached it
 *  directly before it knew where it was. */
function MeshSwitcher({ node, stacked = false }: { node: NodeInfo | null; stacked?: boolean }) {
  const meshPoll = usePoll(api.mesh, 60000);
  const [open, setOpen] = useState(false);
  const [, setTick] = useState(0);
  useEffect(() => onProfilesChange(() => setTick((n) => n + 1)), []);
  // Peek (F-6): needs-you counts for the meshes not in view.
  useEffect(() => peek.onChange(() => setTick((n) => n + 1)), []);
  const info = meshPoll.data;
  // The node's answer names a profile that does not know its mesh yet;
  // a profile that does keeps its name — a node in another mesh is a
  // misfiled connection, said in the label, not a rename.
  useEffect(() => {
    if (!hosted || !info) return;
    if (info.in_mesh && info.mesh) setProfileMesh(info.mesh, undefined, true);
    else if (!info.in_mesh) setProfileMesh(null, info.node, true);
  }, [info]);
  useEffect(() => {
    if (!open) return;
    const close = () => setOpen(false);
    window.addEventListener("click", close);
    return () => window.removeEventListener("click", close);
  }, [open]);
  useEffect(() => tunnel.onChange(() => setTick((n) => n + 1)), []);
  const none = noNodeWord(tunnel);
  const nodeLabel = node ? `node ${node.node}` : none;
  if (!hosted) {
    const mesh = info ? (info.in_mesh && info.mesh ? info.mesh : "no mesh") : null;
    if (stacked)
      return (
        <span className="wcol-ctx" title={mesh ? `this node is in mesh ${mesh}` : undefined}>
          <span className="wcol-ctx-name">{mesh ?? "…"}</span>
          <small>{node ? node.node : none}</small>
        </span>
      );
    return <span className="mono-meta" title={mesh ? `this node is in mesh ${mesh}` : undefined}>{mesh ? `${mesh} · ${nodeLabel}` : nodeLabel}</span>;
  }
  const active = activeProfile();
  const profiles = listProfiles();
  const name = active ? profileName(active) : "no mesh";
  const actual = info ? (info.in_mesh && info.mesh ? info.mesh : "no mesh") : null;
  const misfiled = active?.mesh && actual && actual !== active.mesh ? ` (in ${actual})` : "";
  return (
    <span className="mesh-switch" onClick={(e) => e.stopPropagation()}>
      {stacked ? (
        <button type="button" className="wcol-ctx" onClick={() => setOpen((o) => !o)} title={profiles.length > 1 ? "Switch mesh" : "Connect to another mesh"} aria-haspopup="menu" aria-expanded={open}>
          <span className="wcol-ctx-name">{name}{misfiled}</span>
          <small>{node ? node.node : none}</small>
          <Icon name="down" size={14} className="wcol-ctx-chev" />
        </button>
      ) : (
        <button
          type="button"
          className="btn ghost sm mono"
          onClick={() => setOpen((o) => !o)}
          title={profiles.length > 1 ? "switch mesh" : "connect to another mesh"}
          aria-haspopup="menu"
          aria-expanded={open}
        >
          {name} · {nodeLabel}{misfiled} ▾
        </button>
      )}
      {open && (
        <div className="mesh-switch-menu" role="menu">
          {profiles.map((p) => {
            const conn = connectionSummary(p.id);
            const isActive = p.id === active?.id;
            const pk = isActive ? undefined : peek.get(p.id);
            return (
              <button
                key={p.id}
                type="button"
                role="menuitem"
                className={`mesh-switch-row${isActive ? " active" : ""}`}
                onClick={() => {
                  if (!isActive) switchTo(p.id);
                  setOpen(false);
                }}
                title={isActive ? "the mesh you are looking at" : "switch to this mesh"}
              >
                <span className="mono">
                  {profileName(p)}
                  {!isActive && (pk?.needs ?? 0) > 0 && <span className="badge-count" title={`${pk!.needs} waiting on you there`}>{pk!.needs}</span>}
                </span>
                <span className="mono-meta">
                  {isActive ? `${conn} · here` : conn}
                  {!isActive && pk?.state === "down" ? ` · unreachable${pk.error ? `: ${pk.error}` : ""}` : ""}
                  {!isActive && pk?.state === "up" && pk.needs === 0 ? " · nothing waiting" : ""}
                </span>
              </button>
            );
          })}
          <button type="button" role="menuitem" className="mesh-switch-row" onClick={() => addProfile()} title="connect this console to another mesh">
            <span>connect to another mesh…</span>
          </button>
        </div>
      )}
    </span>
  );
}

/** The service worker's word (pwa.ts): a new console build is ready, or
 *  the app can be installed. */
function PwaPill() {
  const [, setTick] = useState(0);
  useEffect(() => pwa.onChange(() => setTick((n) => n + 1)), []);
  if (pwa.needRefresh) {
    return (
      <button className="btn sm" onClick={() => pwa.reload()} title="a newer console build is ready; to use it, reload">
        new console — reload
      </button>
    );
  }
  if (pwa.canInstall) {
    return (
      <button className="btn ghost sm" onClick={() => void pwa.install()} title="install Aspen as an app: its own window, a dock icon with the needs-you count">
        install
      </button>
    );
  }
  return null;
}

// For a browser-console check of the attached tunnel (docs/TLS.md §8,
// MAINTAINING): `aspenTunnel.directNodes`, `aspenTunnel.probeDirect(true)`.
(window as unknown as { aspenTunnel?: unknown }).aspenTunnel = tunnel;

/** `web+aspen://…` links (the manifest's protocol handler) land here as
 *  `/open?u=`: session/<agent> opens the session; connect?relay=&node=
 *  goes to the attach page with those filled in. */
function OpenLink() {
  const nav = useNavigate();
  const { search } = useLocation();
  useEffect(() => {
    const u = new URLSearchParams(search).get("u") ?? "";
    const m = /^web\+aspen:\/\/([^/?]+)\/?([^?]*)(\?.*)?$/.exec(u);
    if (!m) {
      nav("/", { replace: true });
      return;
    }
    const [, kind, rest, qs] = m;
    if (kind === "session" && rest) nav(`/session/${encodeURIComponent(safeDecode(rest))}`, { replace: true });
    else if (kind === "connect") nav(`/attach${qs ?? ""}`, { replace: true });
    else nav("/", { replace: true });
  }, [search, nav]);
  return null;
}

/** The shell's state, for a page head that carries focus mode's way out. */
const ShellContext = createContext<{ focusMode: boolean }>({ focusMode: false });
export function useShell(): { focusMode: boolean } {
  return useContext(ShellContext);
}

/** The shell: the rail, the working-set column and the stage; on a phone,
 *  a top bar, the stage and the bottom bar. Focus mode keeps the stage. */
function Shell({ children }: { children: ReactNode }) {
  const phone = useMedia("(max-width: 720px)");
  const { collapsed, toggle, focusMode } = useShellState();
  const loc = useLocation();
  // A project's header carries its own way out of focus mode.
  const ownExit = /^\/(project|board)\//.test(loc.pathname);
  return (
    <div className={`shell${collapsed || phone ? " col-collapsed" : ""}${focusMode ? " focused-mode" : ""}`}>
      {phone && <PhoneTop />}
      <Rail collapsed={collapsed} onExpand={toggle} phone={phone} />
      {!phone && !collapsed && <WorkingColumn onCollapse={toggle} />}
      <main className="stage">
        {focusMode && !ownExit && <FocusExit />}
        <ShellContext.Provider value={{ focusMode }}>{children}</ShellContext.Provider>
      </main>
    </div>
  );
}

export default function App() {
  const agentsPoll = usePoll(api.agents, 2000, ["agents"]);
  // The operator's mail from every node (PROPOSALS-2026-11-D): unread is
  // the dock badge, Now's count and Flow's.
  const mailPoll = usePoll(api.operatorMail, 5000, ["mail"], { hidden: true });
  const needsPoll = usePoll(api.needs, 3000, ["needs"], { hidden: true });
  const waiting = useMemo(() => new Set((needsPoll.data?.prompts ?? []).map((p) => p.agent)), [needsPoll.data]);
  const nodePoll = usePoll(api.node, 15000, ["node"]);
  // The dock badge is the needs-you count (PROPOSALS-2026-09-D.md §1).
  const unreadMail = useMemo(() => (mailPoll.data?.mail ?? []).filter((m) => m.delivered_at == null), [mailPoll.data]);
  const needsCount = unreadMail.length;
  useEffect(() => setBadge(needsCount), [needsCount]);
  // Which node this console talks to: a local name's full address.
  useEffect(() => setSelfNode(nodePoll.data?.node), [nodePoll.data?.node]);
  useEffect(() => setOwnerName(nodePoll.data?.owner_name), [nodePoll.data?.owner_name]);
  // Hosted with nothing to talk to: the front door is the connect page.
  const loc = useLocation();
  const navTo = useNavigate();
  useEffect(() => {
    // Attached through steps 1–3 counts as connected, saved or not.
    if (hosted && !activeConnection() && !tunnel.enabled && loc.pathname !== "/attach" && loc.pathname !== "/open") navTo("/attach", { replace: true });
  }, [loc.pathname, navTo]);

  const data: AppData = {
    agents: agentsPoll.data ?? [],
    agentsError: agentsPoll.error,
    agentsLoaded: agentsPoll.data !== null,
    refreshAgents: agentsPoll.refresh,
    inbox: unreadMail,
    refreshInbox: mailPoll.refresh,
    waiting,
    node: nodePoll.data,
    refreshNode: nodePoll.refresh,
  };

  useTranscriptEviction();
  return (
    <AppDataContext.Provider value={data}>
      <HotkeysProvider>
        <NoticesProvider>
        <MeasurePages />
        <GlobalHotkeys />
        <Palette />
        <UpdateDialog />
        <Feedback />
        <NewSessionHost />
        <NewProjectHost />
        <Shell>
            <Routes>
              <Route path="/" element={<Now />} />
              <Route path="/flow" element={<Conversations />} />
              <Route path="/flow/:channel" element={<Conversations />} />
              {/* An agent's pages, inside its project (PROPOSALS-2026-12-H);
                  the /session and /view routes go there when it has one. */}
              <Route path="/session/:name" element={<HomeRedirect><Session /></HomeRedirect>} />
              <Route path="/session/:name/agent/:agentId" element={<HomeRedirect><Session /></HomeRedirect>} />
              <Route path="/session/:name/workflow/:run" element={<HomeRedirect><Workflow /></HomeRedirect>} />
              <Route path="/view/:name" element={<HomeRedirect><View /></HomeRedirect>} />
              <Route path="/session/:name/files" element={<HomeRedirect><Files /></HomeRedirect>} />
              <Route path="/session/:name/changes" element={<HomeRedirect><Changes /></HomeRedirect>} />
              <Route path="/project/:id/agent/:name" element={<Session />} />
              <Route path="/project/:id/agent/:name/agent/:agentId" element={<Session />} />
              <Route path="/project/:id/agent/:name/workflow/:run" element={<Workflow />} />
              <Route path="/project/:id/agent/:name/view" element={<View />} />
              <Route path="/project/:id/agent/:name/files" element={<Files />} />
              <Route path="/project/:id/agent/:name/changes" element={<Changes />} />
              <Route path="/boards" element={<BoardsPage />} />
              <Route path="/projects" element={<BoardsPage />} />
              <Route path="/join" element={<Join />} />
              <Route path="/projects/removed" element={<RemovedProjects />} />
              <Route path="/project/:id" element={<BoardPage />} />
              <Route path="/work" element={<WorkPage />} />
              <Route path={ORG_PATH} element={<Organization />} />
              <Route path="/library" element={<LibrariesPage />} />
              <Route path="/library/:id" element={<LibraryPage />} />
              <Route path="/plugins" element={<Plugins />} />
              <Route path="/usage" element={<Usage />} />
              <Route path="/settings" element={<Settings />} />
              <Route path="/settings/:section" element={<Settings />} />
              <Route path="/attach" element={<Attach />} />
              <Route path="/board/:id" element={<BoardPage />} />
              <Route path="/mesh" element={<Mesh />} />
              <Route path="/history" element={<History />} />
              <Route path="/preview" element={<Preview />} />
              <Route path="/search" element={<Search />} />
              <Route path="/open" element={<OpenLink />} />
              {/* old surfaces → their new homes */}
              <Route path="/command" element={<Navigate to="/" replace />} />
              <Route path="/sessions" element={<Navigate to="/" replace />} />
              <Route path="/conversations" element={<Navigate to="/flow" replace />} />
              <Route path="/conversations/:channel" element={<FlowRedirect />} />
              <Route path="/map" element={<Navigate to="/mesh" replace />} />
              <Route path="*" element={<NoPage />} />
            </Routes>
        </Shell>
        </NoticesProvider>
      </HotkeysProvider>
    </AppDataContext.Provider>
  );
}
