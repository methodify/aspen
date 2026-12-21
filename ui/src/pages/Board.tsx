// Boards (PROPOSALS-2026-09 §6): a named split-tree layout of panes —
// sessions from any node, artifact viewers, Now — stored on the node and
// synced across the mesh. Dividers drag; panes split, close, swap, zoom;
// one pane has focus and takes the keyboard; a pane needing attention is
// marked; broadcast sends one message to every session pane.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router-dom";
import { agentPath } from "../agentRoutes";
import { api, isProjectTemplate, type Agent, type Board, type BoardNode, type BoardPane, type BusMessage, type OpenPrompt, type ProjectTemplateSpec, type Template, type TemplateSpec } from "../api";
import { FocusExit, useAppData, useShell } from "../App";
import { Icon } from "../icons";
import { useHotkeys } from "../hotkeys";
import { BoardMeter, ErrorBar, Meter, presenceOf, relTime } from "../components";
import { scoped } from "../profiles";
import { boardStatus, describeStatus, matchQuery, projectStatus, useBoards, type DynamicQuery } from "../boardStatus";
import { BriefView, SearchView, type TeamMember } from "./projectViews";
import { WorkView } from "./projectWork";
import { ProjectFilesTab } from "./projectRepos";
import { MenuGroup, MenuRow, PanelFrame, SessionMenu } from "../sessionBar";
import { StartDialog, startFields, type StartChoice } from "../startDialog";
import { findAgent, sameAgent } from "../agentAddr";
import { SessionView } from "./Session";
import View from "./View";
import { addMember, benchPane, benchSwap, boardPatch, leaveOtherProjects, mapTree, panesOf, placeOnBoard, placeOnBoardId, projectsOf, removePane, stageBench, unbench } from "../boardOps";
import { useTrustedStart } from "../trust";
import "./board.css";
import "./projects.css";
import { Modal } from "../channels";
import { PageHeader, Segmented } from "../pageHead";

// ------------------------------------------------------------ layout ops

let paneSeq = 0;
function newId(): string {
  paneSeq += 1;
  return `${Date.now().toString(36)}-${paneSeq}`;
}

export function emptyPane(): BoardPane {
  return { kind: "empty", id: newId() };
}

/** Presets: split trees with empty panes. */
export const PRESETS: { key: string; label: string; make: () => BoardNode }[] = [
  { key: "1", label: "1", make: () => emptyPane() },
  { key: "1|2", label: "1 | 2", make: () => ({ kind: "split", id: newId(), dir: "row", sizes: [50, 50], children: [emptyPane(), emptyPane()] }) },
  { key: "1/2", label: "1 / 2", make: () => ({ kind: "split", id: newId(), dir: "col", sizes: [50, 50], children: [emptyPane(), emptyPane()] }) },
  {
    key: "1|2/3",
    label: "1 | 2/3",
    make: () => ({
      kind: "split",
      id: newId(),
      dir: "row",
      sizes: [50, 50],
      children: [emptyPane(), { kind: "split", id: newId(), dir: "col", sizes: [50, 50], children: [emptyPane(), emptyPane()] }],
    }),
  },
  {
    key: "2x2",
    label: "2 × 2",
    make: () => ({
      kind: "split",
      id: newId(),
      dir: "col",
      sizes: [50, 50],
      children: [
        { kind: "split", id: newId(), dir: "row", sizes: [50, 50], children: [emptyPane(), emptyPane()] },
        { kind: "split", id: newId(), dir: "row", sizes: [50, 50], children: [emptyPane(), emptyPane()] },
      ],
    }),
  },
  {
    key: "main+stack",
    label: "main + stack",
    make: () => ({
      kind: "split",
      id: newId(),
      dir: "row",
      sizes: [62, 38],
      children: [emptyPane(), { kind: "split", id: newId(), dir: "col", sizes: [50, 50], children: [emptyPane(), emptyPane()] }],
    }),
  },
];

/** Replace a pane by id with a split of it and a new empty pane. */
function splitPane(root: BoardNode, id: string, dir: "row" | "col"): BoardNode {
  return mapTree(root, (p) =>
    p.id === id ? { kind: "split", id: newId(), dir, sizes: [50, 50], children: [p, emptyPane()] } : p,
  );
}

function swapPanes(root: BoardNode, a: string, b: string): BoardNode {
  const pa = panesOf(root).find((p) => p.id === a);
  const pb = panesOf(root).find((p) => p.id === b);
  if (!pa || !pb) return root;
  return mapTree(root, (p) => (p.id === a ? { ...pb, id: a } : p.id === b ? { ...pa, id: b } : p));
}

function setSizes(root: BoardNode, splitId: string, sizes: number[]): BoardNode {
  if (root.kind !== "split") return root;
  if (root.id === splitId) return { ...root, sizes };
  return { ...root, children: root.children.map((c) => setSizes(c, splitId, sizes)) };
}

function setPane(root: BoardNode, id: string, pane: BoardPane): BoardNode {
  return mapTree(root, (p) => (p.id === id ? { ...pane, id } : p));
}

/** Auto layout for N panes: a grid by count, or main + stack. */
function autoLayout(panes: BoardPane[], style: "grid" | "main"): BoardNode {
  if (panes.length === 0) return emptyPane();
  if (panes.length === 1) return panes[0]!;
  if (style === "main") {
    const [main, ...rest] = panes;
    return {
      kind: "split",
      id: "auto-root",
      dir: "row",
      sizes: [60, 40],
      children: [main!, { kind: "split", id: "auto-stack", dir: "col", sizes: rest.map(() => 100 / rest.length), children: rest }],
    };
  }
  const cols = Math.ceil(Math.sqrt(panes.length));
  const rows: BoardNode[] = [];
  for (let i = 0; i < panes.length; i += cols) {
    const slice = panes.slice(i, i + cols);
    rows.push(
      slice.length === 1
        ? slice[0]!
        : { kind: "split", id: `auto-r${i}`, dir: "row", sizes: slice.map(() => 100 / slice.length), children: slice },
    );
  }
  return rows.length === 1 ? rows[0]! : { kind: "split", id: "auto-root", dir: "col", sizes: rows.map(() => 100 / rows.length), children: rows };
}

// ------------------------------------------------------------ dynamic

export type { DynamicQuery } from "../boardStatus";

// ------------------------------------------------------------ the page

/** The picker's "add a member" mode (the + tab), as opposed to a pane id. */
const ADD = "\u0000add";

export default function BoardPage() {
  const { id = "" } = useParams<{ id: string }>();
  // The project's view (PROPOSALS-2026-11-A §A-6), in the URL so a reload
  // or a link keeps it.
  const [params, setParams] = useSearchParams();
  // Desk · Brief · Files (PROPOSALS-2026-12-D, W4); Search is the
  // header's search. The old views (team, charter, activity) are Brief.
  const rawView = params.get("view");
  const oldView = rawView === "team" || rawView === "charter" || rawView === "activity";
  const view = rawView === "files" || rawView === "search" || rawView === "work" ? rawView : rawView === "brief" || oldView ? "brief" : "desk";
  useEffect(() => {
    if (oldView)
      setParams((p) => {
        const n = new URLSearchParams(p);
        n.set("view", "brief");
        return n;
      }, { replace: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [oldView]);
  const setView = (v: string) =>
    setParams((p) => {
      const n = new URLSearchParams(p);
      if (v === "desk") n.delete("view");
      else n.set("view", v);
      return n;
    });
  const nav = useNavigate();
  const { agents, waiting, refreshAgents } = useAppData();
  const [reviving, setReviving] = useState(false);
  const [reviveNote, setReviveNote] = useState<string | null>(null);
  const [board, setBoard] = useState<Board | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [focus, setFocus] = useState<string | null>(null);
  const [zoom, setZoom] = useState<string | null>(null);
  const [broadcast, setBroadcast] = useState(false);
  // Pair mode (BOARDS.md §pairs): the pane whose ⇄ was clicked first, and
  // per-pair mirroring of the operator's messages to the partner.
  const [pairFrom, setPairFrom] = useState<string | null>(null);
  // "move to another project…" (PROPOSALS-2026-12-H): the agent it moves.
  const [moving, setMoving] = useState<string | null>(null);
  const [mirror, setMirror] = useState<Record<string, boolean>>({});
  const [picker, setPicker] = useState<string | null>(null); // pane id being filled
  const [attention, setAttention] = useState<Set<string>>(new Set());
  const [narrow, setNarrow] = useState(() => window.innerWidth < 900);
  // A phone: the header folds into one line and the ⋯ menu.
  const [phone, setPhone] = useState(() => window.innerWidth <= 720);
  const [projMenu, setProjMenu] = useState(false);
  const [projMenuAt, setProjMenuAt] = useState<{ top: number; left: number; right: number } | null>(null);
  const openProjMenu = (el: HTMLElement) => {
    const r = el.getBoundingClientRect();
    setProjMenuAt({ top: r.bottom + 4, left: r.left, right: Math.max(8, window.innerWidth - r.right) });
    setProjMenu((o) => !o);
  };
  const closeProjMenu = useCallback(() => setProjMenu(false), []);
  // Tabs or layout (PROPOSALS-2026-10-T §4): per board on this console,
  // the last choice the default for a board never set. Below 900px a
  // board is always tabs.
  const [viewPref, setViewPref] = useState<"layout" | "tabs">("layout");
  useEffect(() => {
    try {
      const v = localStorage.getItem(scoped(`aspen.board.view.${id}`)) ?? localStorage.getItem(scoped("aspen.board.view"));
      setViewPref(v === "tabs" ? "tabs" : "layout");
    } catch {
      setViewPref("layout");
    }
  }, [id]);
  const chooseView = (v: "layout" | "tabs") => {
    setViewPref(v);
    try {
      localStorage.setItem(scoped(`aspen.board.view.${id}`), v);
      localStorage.setItem(scoped("aspen.board.view"), v);
    } catch {
      // storage unavailable: this visit only
    }
  };
  const tabsMode = narrow || viewPref === "tabs";
  const [activeTab, setActiveTab] = useState<string | null>(null);
  const [mounted, setMounted] = useState<string[]>([]);
  // The bench (§3): the pane whose × asked, the member peeked at, and
  // whether the strip is folded (per board, this console).
  const [closeAsk, setCloseAsk] = useState<string | null>(null);
  const [peek, setPeek] = useState<string | null>(null);
  const [benchFolded, setBenchFolded] = useState(false);
  useEffect(() => {
    try {
      setBenchFolded(localStorage.getItem(scoped(`aspen.board.benchFolded.${id}`)) === "1");
    } catch {
      setBenchFolded(false);
    }
  }, [id]);
  const [renaming, setRenaming] = useState(false);
  const [bcastAsk, setBcastAsk] = useState(false);
  const [bcastArmed, setBcastArmed] = useState(false);
  const [deleteAsk, setDeleteAsk] = useState(false);
  const [nameDraft, setNameDraft] = useState("");
  const saveTimer = useRef<number | null>(null);
  // The board as the node last had it: saves send only what changed from
  // it (A-9), and a re-read replaces it while nothing local is pending.
  const savedRef = useRef<Board | null>(null);
  const pending = useRef(false);
  // A write made outside the patch path (a decision) asks for a re-read.
  const [reloadTick, setReloadTick] = useState(0);
  // "stop all" asks first (it interrupts agents mid-turn).
  const [stopAsk, setStopAsk] = useState(false);
  const [stopping, setStopping] = useState(false);
  const { focusMode } = useShell();
  // The tab strip, pinned (the default) or unpinned: hidden, and shown over
  // the desk while you hover or select Desk (W4). Per console.
  const [stripPinned, setStripPinned] = useState<boolean>(() => {
    try {
      return localStorage.getItem(scoped("aspen.board.tabsPinned")) !== "0";
    } catch {
      return true;
    }
  });
  const [stripShown, setStripShown] = useState(false);
  const stripHide = useRef<number | null>(null);
  const hideStripSoon = () => {
    if (stripHide.current != null) window.clearTimeout(stripHide.current);
    stripHide.current = window.setTimeout(() => setStripShown(false), 350);
  };
  // The Files tab's count, read once a minute.
  const [projectFileCount, setProjectFileCount] = useState<number | null>(null);
  useEffect(() => {
    let gone = false;
    const read = () =>
      void api
        .projectFiles(id)
        .then((r) => !gone && setProjectFileCount(r.total))
        .catch(() => {});
    read();
    const t = window.setInterval(read, 60_000);
    return () => {
      gone = true;
      window.clearInterval(t);
    };
  }, [id]);

  // Load, and re-read every 10 s: an edit made on another console (a
  // charter, a status, the rail) shows up here.
  useEffect(() => {
    let cancelled = false;
    const load = async (first: boolean) => {
      try {
        const all = await api.boards();
        const b = all.find((x) => x.id === id);
        if (cancelled) return;
        if (b) {
          if (first || (!pending.current && JSON.stringify(b.stamps) !== JSON.stringify(savedRef.current?.stamps))) {
            savedRef.current = b;
            setBoard(b);
          }
          setErr(null);
        } else if (first) setErr("no such project (it may be on a node that has not synced yet)");
      } catch (e) {
        if (!cancelled && first) setErr(e instanceof Error ? e.message : "failed to load projects");
      }
    };
    void load(true);
    const t = window.setInterval(() => void load(false), 10_000);
    return () => {
      cancelled = true;
      window.clearInterval(t);
    };
  }, [id, reloadTick]);

  useEffect(() => {
    const onResize = () => {
      setNarrow(window.innerWidth < 900);
      setPhone(window.innerWidth <= 720);
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  // Attention: prompts open anywhere on the fleet.
  useEffect(() => {
    let stop = false;
    const tick = async () => {
      try {
        const n = await api.needs();
        if (!stop) setAttention(new Set(n.prompts.map((p: OpenPrompt) => p.agent)));
      } catch {
        // keep the last set
      }
    };
    void tick();
    const t = window.setInterval(() => void tick(), 3000);
    return () => {
      stop = true;
      window.clearInterval(t);
    };
  }, []);

  // Persist (debounced) on every layout change.
  const update = useCallback(
    (f: (b: Board) => Board) => {
      setBoard((cur) => {
        if (!cur) return cur;
        const next = { ...f(cur), updated_at: Date.now() / 1000 };
        if (saveTimer.current) window.clearTimeout(saveTimer.current);
        pending.current = true;
        saveTimer.current = window.setTimeout(() => {
          const patch = boardPatch(savedRef.current, next);
          if (Object.keys(patch).length === 0) {
            pending.current = false;
            return;
          }
          api
            .patchBoard(next.id, patch)
            .then(async () => {
              // The node's stamps, so the next re-read sees no change.
              const fresh = (await api.boards()).find((x) => x.id === next.id);
              savedRef.current = fresh ?? next;
            })
            .catch((e) => setErr(`save: ${e instanceof Error ? e.message : "failed"}`))
            .finally(() => {
              pending.current = false;
            });
        }, 400);
        return next;
      });
    },
    [],
  );

  // The effective tree: a dynamic board computes its panes from the fleet.
  const tree: BoardNode | null = useMemo(() => {
    if (!board) return null;
    const q = board.query;
    if (q) {
      const matched = agents.filter((a) => matchQuery(a, q, attention));
      const panes: BoardPane[] = matched.map((a) => ({ kind: "session", id: `dyn-${a.name}`, agent: a.name }));
      if (q.style === "main") panes.sort((x, y) => (attention.has(y.agent ?? "") ? 1 : 0) - (attention.has(x.agent ?? "") ? 1 : 0));
      return autoLayout(panes, q.style ?? "grid");
    }
    return board.layout;
  }, [board, agents, attention]);

  const panes = useMemo(() => (tree ? panesOf(tree) : []), [tree]);
  const sessionPanes = panes.filter((p) => p.kind === "session" && p.agent);
  const bench = useMemo(() => (board && !board.query ? stageBench(board) : []), [board]);
  const byName = useMemo(() => new Map(agents.map((a) => [a.name, a] as const)), [agents]);
  const agentOf = (n: string): Agent | undefined => byName.get(n) ?? findAgent(agents, n);
  // Unread (§4.1): the member wrote since the operator last had it in view.
  const seenKey = (n: string) => scoped(`aspen.seen.${n}`);
  const seenAt = (n: string): number => {
    try {
      return Number(localStorage.getItem(seenKey(n)) ?? 0);
    } catch {
      return 0;
    }
  };
  const markSeen = (n: string) => {
    try {
      localStorage.setItem(seenKey(n), String(Date.now() / 1000));
    } catch {
      // storage unavailable
    }
  };
  const unread = (n: string): boolean => {
    const la = agentOf(n)?.last_active;
    return !!la && la > seenAt(n) + 1;
  };
  type Tab = { key: string; pane?: BoardPane; agent?: string; benched: boolean };
  // The tabs' own order (U-4): `tab_order` first, then the rest in layout
  // order; the stage and the bench each keep their section.
  const orderKey = (t: Tab) => t.agent ?? `pane:${t.pane?.id ?? ""}`;
  const ordered = (list: Tab[]): Tab[] => {
    const order = board?.tab_order ?? [];
    const rank = (t: Tab) => {
      const i = order.indexOf(orderKey(t));
      return i < 0 ? order.length : i;
    };
    return list.map((t, i) => ({ t, i })).sort((a, b) => rank(a.t) - rank(b.t) || a.i - b.i).map((x) => x.t);
  };
  const stageTabs = ordered(panes.map((p) => ({ key: p.id, pane: p, agent: p.kind === "session" ? p.agent : undefined, benched: false })));
  const benchTabs = ordered(bench.map((e) => ({ key: `bench:${e.agent}`, agent: e.agent, benched: true })));
  const tabs: Tab[] = [...stageTabs, ...benchTabs];
  /** Move tab `key` to just before (or after) tab `at`, within its section. */
  const moveTab = (key: string, at: string, after: boolean) => {
    const from = tabs.find((t) => t.key === key);
    const to = tabs.find((t) => t.key === at);
    if (!from || !to || from === to || from.benched !== to.benched) return;
    const section = (from.benched ? benchTabs : stageTabs).filter((t) => t.key !== key);
    const i = section.findIndex((t) => t.key === at) + (after ? 1 : 0);
    section.splice(i, 0, from);
    const other = from.benched ? stageTabs : benchTabs;
    const all = from.benched ? [...other, ...section] : [...section, ...other];
    update((b) => ({ ...b, tab_order: all.map(orderKey) }));
  };
  const dynamic0 = !!board?.query;
  const [dragTab, setDragTab] = useState<string | null>(null);
  const [dropAt, setDropAt] = useState<{ key: string; after: boolean } | null>(null);
  const active = tabs.find((t) => t.key === activeTab) ?? tabs[0];
  const selectTab = (key: string) => {
    setActiveTab(key);
    const t = tabs.find((x) => x.key === key);
    if (t?.pane) setFocus(t.pane.id);
    else setFocus(key);
    if (t?.agent) markSeen(t.agent);
  };
  // A member just added from the + tab: select its tab once it exists.
  const [selectAgent, setSelectAgent] = useState<string | null>(null);
  useEffect(() => {
    if (!selectAgent) return;
    // The column names a member as the fleet does (`a@repo` for this
    // node's own), the layout as it was written (often `a@repo@node`):
    // match them as the same agent.
    const want = agentOf(selectAgent)?.name ?? selectAgent;
    const t = tabs.find((x) => x.agent === selectAgent || (!!x.agent && (sameAgent(x.agent, selectAgent) || (agentOf(x.agent)?.name ?? x.agent) === want)));
    if (t) {
      selectTab(t.key);
      setSelectAgent(null);
      // The page may mount before the project loads: `?agent=` goes only
      // once the member is selected, so a remount still finds it.
      if (params.get("agent")) {
        setParams((p) => {
          const n = new URLSearchParams(p);
          n.delete("agent");
          return n;
        }, { replace: true });
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectAgent, tabs.map((t) => t.key).join(","), agents]);
  // The working-set column links a member as `?agent=` (W3): select it.
  const agentParam = params.get("agent");
  useEffect(() => {
    if (!agentParam) return;
    setSelectAgent(agentParam);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agentParam]);
  // The column marks the focused member.
  const focusedTab = tabs.find((t) => t.pane?.id === focus || t.key === focus)?.agent ?? null;
  const focusedAgent = focusedTab ? (agentOf(focusedTab)?.name ?? focusedTab) : null;
  useEffect(() => {
    window.dispatchEvent(new CustomEvent("aspen:board-focus", { detail: { id, agent: focusedAgent } }));
  }, [id, focusedAgent]);
  useEffect(() => () => void window.dispatchEvent(new CustomEvent("aspen:board-focus", { detail: { id: null, agent: null } })), []);
  // The last three tabs stay mounted (hidden), so switching is instant.
  useEffect(() => {
    if (active) setMounted((m) => [active.key, ...m.filter((k) => k !== active.key)].slice(0, 3));
  }, [active?.key]);
  // What is in view counts as seen while the window has focus.
  useEffect(() => {
    const visible = (): string[] => {
      if (tabsMode) return active?.agent ? [active.agent] : [];
      return [...sessionPanes.map((p) => p.agent!), ...(peek ? [peek] : [])];
    };
    const tick = () => {
      if (document.hasFocus()) for (const n of visible()) markSeen(n);
    };
    tick();
    const t = window.setInterval(tick, 5000);
    return () => window.clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tabsMode, active?.key, peek, sessionPanes.map((p) => p.agent).join(",")]);
  // Peek closes on Escape.
  useEffect(() => {
    if (!peek) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setPeek(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [peek]);

  // Focus follows the first pane until the operator chooses.
  useEffect(() => {
    // Functional: a selection made in the same commit (`?agent=`) wins.
    if (!focus && panes.length) setFocus((f) => f ?? panes[0]!.id);
    if (focus && !panes.some((p) => p.id === focus)) setFocus(panes[0]?.id ?? null);
  }, [panes, focus]);

  function moveFocus(dir: "left" | "right" | "up" | "down") {
    if (!focus) return;
    const cur = document.querySelector<HTMLElement>(`[data-pane="${focus}"]`);
    if (!cur) return;
    const r = cur.getBoundingClientRect();
    const cx = r.left + r.width / 2;
    const cy = r.top + r.height / 2;
    let best: { id: string; d: number } | null = null;
    for (const p of panes) {
      if (p.id === focus) continue;
      const el = document.querySelector<HTMLElement>(`[data-pane="${p.id}"]`);
      if (!el) continue;
      const q = el.getBoundingClientRect();
      const qx = q.left + q.width / 2;
      const qy = q.top + q.height / 2;
      const ok =
        dir === "left" ? qx < cx - 10 : dir === "right" ? qx > cx + 10 : dir === "up" ? qy < cy - 10 : qy > cy + 10;
      if (!ok) continue;
      const d = Math.hypot(qx - cx, qy - cy);
      if (!best || d < best.d) best = { id: p.id, d };
    }
    if (best) setFocus(best.id);
  }

  function nextAttention() {
    const order = panes.filter((p) => p.kind === "session" && p.agent && attention.has(agentOf(p.agent)?.name ?? p.agent));
    if (order.length === 0) return;
    const i = order.findIndex((p) => p.id === focus);
    setFocus(order[(i + 1) % order.length]!.id);
  }

  useHotkeys("board", [
    { key: "alt+ArrowLeft", description: "focus pane to the left", handler: () => moveFocus("left") },
    { key: "alt+ArrowRight", description: "focus pane to the right", handler: () => moveFocus("right") },
    { key: "alt+ArrowUp", description: "focus pane above", handler: () => moveFocus("up") },
    { key: "alt+ArrowDown", description: "focus pane below", handler: () => moveFocus("down") },
    { key: "alt+.", description: "focus the next pane needing attention", handler: nextAttention },
    { key: "alt+z", description: "zoom the focused pane / back", handler: () => setZoom((z) => (z ? null : focus)) },
    ...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((n) => ({
      key: `alt+${n}`,
      description: `focus pane ${n} (tab ${n} in tabs view)`,
      handler: () => {
        if (tabsMode) {
          const t = tabs[n - 1];
          if (t) selectTab(t.key);
          return;
        }
        const p = panes[n - 1];
        if (p) setFocus(p.id);
      },
    })),
    { key: "/", description: "search this project", handler: () => setView("search") },
    { key: "alt+[", description: "previous tab (tabs view)", handler: () => stepTab(-1) },
    { key: "alt+]", description: "next tab (tabs view)", handler: () => stepTab(1) },
    { key: "alt+shift+[", description: "move this tab left (tabs view)", handler: () => shiftTab(-1) },
    { key: "alt+shift+]", description: "move this tab right (tabs view)", handler: () => shiftTab(1) },
  ]);

  function shiftTab(d: number) {
    if (!tabsMode || !active || dynamic0) return;
    const section = active.benched ? benchTabs : stageTabs;
    const i = section.findIndex((t) => t.key === active.key);
    const j = i + d;
    if (i < 0 || j < 0 || j >= section.length) return;
    moveTab(active.key, section[j]!.key, d > 0);
  }

  function stepTab(d: number) {
    if (!tabsMode || tabs.length === 0) return;
    const i = Math.max(0, tabs.findIndex((t) => t.key === active?.key));
    selectTab(tabs[(i + d + tabs.length) % tabs.length]!.key);
  }

  // Broadcast: after the focused pane sends, the same text goes to every
  // other session pane.
  const pairs: [string, string][] = useMemo(() => (board?.pairs ?? []) as [string, string][], [board?.pairs]);
  const pairKey = (a: string, b: string) => `pair:${board?.id ?? ""}:${a}:${b}`;
  const partnerOf = (paneId: string): { pane: BoardPane; key: string } | null => {
    for (const [a, b] of pairs) {
      const other = a === paneId ? b : b === paneId ? a : null;
      if (!other) continue;
      const pane = sessionPanes.find((p) => p.id === other);
      if (pane) return { pane, key: pairKey(a, b) };
    }
    return null;
  };
  const onSent = useCallback(
    (fromPane: string, text: string) => {
      if (broadcast) {
        for (const p of sessionPanes) {
          if (p.id !== fromPane && p.agent) api.sendMessage(p.agent, text).catch(() => {});
        }
        return;
      }
      // Mirror to the pair partner as operator mail on the pair's thread.
      for (const [a, b] of pairs) {
        const other = a === fromPane ? b : b === fromPane ? a : null;
        const key = pairKey(a, b);
        if (!other || !mirror[key]) continue;
        const partner = sessionPanes.find((p) => p.id === other)?.agent;
        if (partner) api.busSend({ to: `@${partner}`, body: text, urgency: "normal", thread: key }).catch(() => {});
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [broadcast, sessionPanes, pairs, mirror, board?.id],
  );

  async function pair(aId: string, bId: string) {
    if (!board) return;
    const a = sessionPanes.find((p) => p.id === aId)?.agent;
    const b = sessionPanes.find((p) => p.id === bId)?.agent;
    if (!a || !b || a === b) return;
    const key = pairKey(aId, bId);
    update((bd) => ({ ...bd, pairs: [...((bd.pairs ?? []) as [string, string][]).filter(([x, y]) => x !== aId && y !== aId && x !== bId && y !== bId), [aId, bId]] }));
    try {
      await api.addLink({ from: `agent:${a}`, to: `agent:${b}`, two_way: true, purpose: `paired on board "${board.name}" — coordinate directly; carry thread ${key} on bus_send so the operator sees the exchange in one place` });
    } catch {
      // a link may already exist
    }
    const note = (them: string) =>
      `You are paired with @${them} on the operator's board "${board.name}". Coordinate with them directly using bus_send to @${them}, and pass thread="${key}" so the operator sees your exchange in one strip. Reply to this notice only if something needs the operator.`;
    await Promise.all([
      api.busSend({ to: `@${a}`, body: note(b), urgency: "notice", thread: key }).catch(() => {}),
      api.busSend({ to: `@${b}`, body: note(a), urgency: "notice", thread: key }).catch(() => {}),
    ]);
  }
  async function unpair(aId: string, bId: string) {
    if (!board) return;
    const a = sessionPanes.find((p) => p.id === aId)?.agent;
    const b = sessionPanes.find((p) => p.id === bId)?.agent;
    update((bd) => ({ ...bd, pairs: ((bd.pairs ?? []) as [string, string][]).filter(([x, y]) => !(x === aId && y === bId)) }));
    setMirror((m) => ({ ...m, [pairKey(aId, bId)]: false }));
    if (a && b) {
      try {
        const links = await api.links();
        for (const l of links) {
          const ends = [l.src, l.dst];
          if (ends.includes(`agent:${a}`) && ends.includes(`agent:${b}`) && (l.purpose ?? "").startsWith("paired on board")) await api.deleteLink(l.id).catch(() => {});
        }
      } catch {
        // links unavailable
      }
    }
  }

  if (err && !board) return <div className="page"><ErrorBar error={err} /><Link to="/boards">← boards</Link></div>;
  if (!board || !tree) return <div className="page dim">loading board…</div>;
  const dynamic = !!board.query;
  // An archived project is read-only (A-1); its desk is locked as a
  // dynamic one's layout is.
  const pstatus = projectStatus(board);
  const archived = pstatus === "archived";
  const locked = dynamic || archived;
  const members: TeamMember[] = [
    ...sessionPanes.map((p) => ({ agent: p.agent!, pane: p.id, benched: false })),
    ...bench.map((e) => ({ agent: e.agent, benched: true })),
  ];

  // ---- renderers
  const renderPane = (p: BoardPane, index: number) => {
    const focused = p.id === focus;
    const needs = p.kind === "session" && !!p.agent && attention.has(agentOf(p.agent)?.name ?? p.agent);
    // The bar's pieces (PROPOSALS-2026-09-G.md §2): a session pane hands
    // them to its own bar; a view or empty pane keeps the pane bar.
    const barProps = {
      draggable: !locked,
      onDragStart: (e: React.DragEvent<HTMLDivElement>) => {
        e.dataTransfer.setData("text/aspen-pane", p.id);
        e.dataTransfer.effectAllowed = "move";
      },
      title: "drag onto another pane to swap",
    };
    const leading = <span className="mono-meta pane-index">{index + 1}</span>;
    const chips = (
      <>
        {needs && <span className="chip chip-error">needs you</span>}
        {broadcast && p.kind === "session" && <span className="chip chip-busy" title="Broadcast is on: what you type in any pane is also sent to this agent.">bcast</span>}
        {p.kind === "session" && partnerOf(p.id) && (
          <span className="chip mono pair-chip" title="Paired: these two agents can message each other directly; their conversation shows in the strip below.">⇄ @{partnerOf(p.id)!.pane.agent?.split("@")[0]}</span>
        )}
      </>
    );
    const menu = (
      <MenuGroup label="pane">
        {p.kind === "session" && p.agent && <MenuRow label="open as a page" hint="this agent full width, still in the project" onClick={() => nav(agentPath(p.agent!, board.id))} />}
        {!locked && <MenuRow label="change what this pane shows" hint="pick another agent or a file to view" onClick={() => setPicker(p.id)} />}
        <MenuRow label={zoom === p.id ? "unzoom" : "zoom this pane"} hint="alt+z" onClick={() => setZoom((z) => (z === p.id ? null : p.id))} />
        {/* Pair and bench live here; the head keeps zoom, split and close
            (PROPOSALS-2026-12-D, decision 6). */}
        {!locked && p.kind === "session" && p.agent && (
          partnerOf(p.id) ? (
            <MenuRow label="unpair" hint="stop pairing these two agents" onClick={() => { const pr = pairs.find(([a, b]) => a === p.id || b === p.id); if (pr) void unpair(pr[0], pr[1]); }} />
          ) : (
            <MenuRow label="pair with another agent…" hint="then click pair on the other agent's pane; the two can message each other directly" onClick={() => setPairFrom(p.id)} />
          )
        )}
        {!locked && p.kind === "session" && p.agent && (
          <MenuRow label="move to the bench" hint="off the desk, still on the team; it keeps running" onClick={() => update((b) => benchPane(b, p.id))} />
        )}
        {!locked && !dynamic && p.kind === "session" && p.agent && (
          <MenuRow label="move to another project…" hint="it leaves this project and joins the one you pick; it keeps running" onClick={() => setMoving(p.agent!)} />
        )}
      </MenuGroup>
    );
    const trailing = (
      <>
        {/* While you pick a partner: cancel here, pair there. */}
        {!locked && p.kind === "session" && p.agent && pairFrom && !partnerOf(p.id) && (
          pairFrom === p.id ? (
            <button className="pane-btn on" onClick={() => setPairFrom(null)} title="Pick the other agent's pane, or click this to cancel.">⇄ cancel</button>
          ) : (
            <button className="pane-btn on" onClick={() => { void pair(pairFrom, p.id); setPairFrom(null); }} title="Pair this agent with the one you picked.">⇄ pair here</button>
          )
        )}
        {/* In Tabs the head keeps branch, stop and ⋯; zoom, split and
            close are Layout's (PROPOSALS-2026-12-D, decision 18). */}
        {!tabsMode && (
        <>
        <button className="pane-btn" onClick={() => setZoom((z) => (z === p.id ? null : p.id))} title={zoom === p.id ? "Back to the layout (Alt+Z)" : "Show only this pane (Alt+Z)"} aria-label={zoom === p.id ? "back to the layout" : "zoom this pane"}><Icon name={zoom === p.id ? "unfocus" : "focus"} size={15} /></button>
        {!locked && (
          <>
            <button className="pane-btn" onClick={() => update((b) => ({ ...b, layout: splitPane(b.layout, p.id, "row") }))} title="Add an empty pane to the right of this one." aria-label="split right"><Icon name="split" size={15} /></button>
            <button className="pane-btn" onClick={() => update((b) => ({ ...b, layout: splitPane(b.layout, p.id, "col") }))} title="Add an empty pane below this one." aria-label="split down"><Icon name="splitdown" size={15} /></button>
            {closeAsk === p.id ? (
              <span className="inline-confirm">
                <button className="btn primary sm" onClick={() => { setCloseAsk(null); update((b) => benchPane(b, p.id)); }} title="Take this agent off the desk but keep it on the team (it keeps running).">
                  bench @{p.agent?.split("@")[0]}
                </button>
                <button className="btn sm" onClick={() => { setCloseAsk(null); update((b) => ({ ...b, layout: removePane(b.layout, p.id) ?? emptyPane() })); }} title="Remove this agent from the project; the other agents are told. The agent keeps running.">
                  remove from team
                </button>
                <button className="btn ghost sm" onClick={() => setCloseAsk(null)}>keep</button>
              </span>
            ) : (
              <button
                className="pane-btn"
                onClick={() => (p.kind === "session" && p.agent ? setCloseAsk(p.id) : update((b) => ({ ...b, layout: removePane(b.layout, p.id) ?? emptyPane() })))}
                title={p.kind === "session" ? "Close: move it to the bench, or remove it from the team" : "Close this pane"}
                aria-label="close"
              >
                <Icon name="x" size={15} />
              </button>
            )}
          </>
        )}
        </>
        )}
      </>
    );
    const body = (() => {
      switch (p.kind) {
        case "session":
          return p.agent ? (
            <SessionView
              key={p.agent}
              name={agentOf(p.agent)?.name ?? p.agent}
              pane={{ id: `${board.id}:${p.id}`, focused, compact: zoom !== p.id, onFocus: () => setFocus(p.id), onSent: (t) => onSent(p.id, t), leading, chips, trailing, menu, barProps, team: dynamic ? undefined : teamVerbs(p.id) }}
            />
          ) : null;
        case "view":
          return p.agent && p.path ? <View key={`${p.agent}:${p.path}`} agent={p.agent} path={p.path} embedded /> : null;
        default:
          return (
            <div className="pane-empty">
              <button className="btn primary sm" onClick={() => setPicker(p.id)}>choose what to show…</button>
              <span className="mono-meta">or drop one here</span>
              {bench.length > 0 && (
                <span className="pane-empty-bench">
                  <span className="mono-meta">or bring back:</span>
                  {bench.map((e) => (
                    <button key={e.agent} className="btn ghost sm mono" onClick={() => update((b) => benchSwap(b, p.id, e.agent))}>@{e.agent.split("@")[0]}</button>
                  ))}
                </span>
              )}
            </div>
          );
      }
    })();
    return (
      <section
        key={p.id}
        data-pane={p.id}
        className={`pane${focused ? " focused" : ""}${needs ? " attention" : ""}${p.kind === "empty" ? " empty" : ""}`}
        onMouseDownCapture={() => setFocus(p.id)}
        onDragOver={(e) => {
          const t = e.dataTransfer.types;
          if (t.includes("text/aspen-agent") || t.includes("text/aspen-pane") || t.includes("text/aspen-bench")) e.preventDefault();
        }}
        onDrop={(e) => {
          const other = e.dataTransfer.getData("text/aspen-pane");
          const ag = e.dataTransfer.getData("text/aspen-agent");
          const benched = e.dataTransfer.getData("text/aspen-bench");
          if (benched && !locked) {
            e.preventDefault();
            update((b) => benchSwap(b, p.id, benched));
          } else if (other && other !== p.id && !locked) {
            e.preventDefault();
            update((b) => ({ ...b, layout: swapPanes(b.layout, other, p.id) }));
          } else if (ag && !locked) {
            e.preventDefault();
            update((b) => ({ ...b, layout: setPane(b.layout, p.id, { kind: "session", id: p.id, agent: ag }), bench: (b.bench ?? []).filter((x) => x.agent !== ag) }));
          }
        }}
      >
        {p.kind !== "session" && (
          <div className="pane-bar" {...barProps}>
            {leading}
            <span className="mono pane-title">{p.kind === "view" ? p.path?.split("/").pop() : "empty"}</span>
            {chips}
            <span style={{ flex: 1 }} />
            {trailing}
          </div>
        )}
        <div className="pane-body">{body}</div>
      </section>
    );
  };

  // The repo menu's board verbs for a pane (§2): a sibling in this pane
  // (whoever was here goes to the bench), or beside it. One already on
  // the board is focused instead.
  const teamVerbs = (paneId: string) => {
    const onStage = (ag: string) => panes.find((x) => x.kind === "session" && x.agent === ag);
    const focusOn = (pid: string) => (tabsMode ? selectTab(pid) : setFocus(pid));
    return {
      showHere: (ag: string) => {
        const there = onStage(ag);
        if (there) focusOn(there.id);
        else update((b) => benchSwap(b, paneId, ag));
      },
      addBeside: (ag: string) => {
        const there = onStage(ag);
        if (there) {
          focusOn(there.id);
          return;
        }
        update((b) => ({
          ...b,
          bench: (b.bench ?? []).filter((e) => e.agent !== ag),
          layout: mapTree(b.layout, (q) => (q.id === paneId ? { kind: "split", id: newId(), dir: "row", sizes: [50, 50], children: [q, { kind: "session", id: newId(), agent: ag }] } : q)),
        }));
      },
    };
  };

  // A benched member at full size: a bench tab, or the peek sheet (§3.2).
  const renderBenched = (agent: string, key: string) => {
    const focused = focus === key;
    const needs = attention.has(agent);
    const trailing = (
      <>
        <button className="pane-btn" onClick={() => { setPeek(null); update((b) => unbench(b, agent)); }} title="Put this agent back on the desk.">⤒</button>
        {!tabsMode && <button className="pane-btn" onClick={() => setPeek(null)} title="close (esc)">×</button>}
      </>
    );
    return (
      <section key={key} className={`pane${focused ? " focused" : ""}${needs ? " attention" : ""}`} onMouseDownCapture={() => setFocus(key)}>
        <div className="pane-body">
          <SessionView
            key={agent}
            name={agentOf(agent)?.name ?? agent}
            pane={{
              id: `${board.id}:${key}`,
              focused,
              compact: false,
              onFocus: () => setFocus(key),
              onSent: () => {},
              leading: <span className="mono-meta pane-index">bench</span>,
              chips: needs ? <span className="chip chip-error">needs you</span> : null,
              trailing,
              menu: (
                <MenuGroup label="bench">
                  <MenuRow label="put back on the desk" hint="in its old place, if that pane is still there" onClick={() => { setPeek(null); update((b) => unbench(b, agent)); }} />
                  <MenuRow label="open as a page" hint="this agent full width, still in the project" onClick={() => nav(agentPath(agent, board.id))} />
                </MenuGroup>
              ),
              barProps: {},
            }}
          />
        </div>
      </section>
    );
  };

  // The bench strip (§3.2): who waits on the operator first, then the
  // most recently active.
  const benchSorted = [...bench].sort((x, y) => {
    const w = (attention.has(y.agent) ? 1 : 0) - (attention.has(x.agent) ? 1 : 0);
    return w || (agentOf(y.agent)?.last_active ?? 0) - (agentOf(x.agent)?.last_active ?? 0);
  });
  const benchStrip = bench.length > 0 && !tabsMode && (
    <div className={`bench-strip${benchFolded ? " folded" : ""}`}>
      <button
        type="button"
        className="bench-label"
        aria-expanded={!benchFolded}
        title={benchFolded ? "show the bench" : "hide the bench"}
        onClick={() => {
          const v = !benchFolded;
          setBenchFolded(v);
          try {
            localStorage.setItem(scoped(`aspen.board.benchFolded.${id}`), v ? "1" : "0");
          } catch {
            // storage unavailable
          }
        }}
      >
        bench ({bench.length}) {benchFolded ? "▸" : "▾"}
      </button>
      {!benchFolded &&
        benchSorted.map((e) => {
          const a = agentOf(e.agent);
          return (
            <span
              key={e.agent}
              className={`bench-chip${peek === e.agent ? " on" : ""}`}
              draggable
              onDragStart={(ev) => {
                ev.dataTransfer.setData("text/aspen-bench", e.agent);
                ev.dataTransfer.effectAllowed = "move";
              }}
            >
              <button type="button" className="bench-chip-main" onClick={() => setPeek((x) => (x === e.agent ? null : e.agent))} title="Look at this benched agent (or answer it) without putting it back on the desk.">
                <Meter presence={presenceOf(a?.live ?? false, a?.turn_state ?? null)} />
                <span className="mono">@{e.agent.split("@")[0]}</span>
                {a?.last_active ? <span className="mono-meta">{relTime(a.last_active)}</span> : null}
                {attention.has(e.agent) && <span className="rail-wait-pip" aria-label="waiting on you" />}
                {(a?.activities?.running ?? 0) > 0 && <span className="rail-activity-pip" aria-label="background work" />}
                {unread(e.agent) && <span className="unread-dot" aria-label="new since you looked" />}
              </button>
              <button type="button" className="pane-btn" onClick={() => update((b) => unbench(b, e.agent))} title="Put this agent back on the desk.">⤒</button>
            </span>
          );
        })}
      {!benchFolded && <span className="mono-meta bench-hint">click to view · drag onto a pane to swap</span>}
    </div>
  );

  const tabLabel = (t: Tab) => (t.agent ? `@${t.agent.split("@")[0]}` : t.pane?.kind === "view" ? "view" : "empty");

  let paneIndex = 0;
  const renderNode = (n: BoardNode): React.ReactNode => {
    if (n.kind !== "split") return renderPane(n, paneIndex++);
    return (
      <SplitBox key={n.id} node={n} onSizes={(sizes) => !locked && update((b) => ({ ...b, layout: setSizes(b.layout, n.id, sizes) }))} locked={dynamic}>
        {n.children.map((c) => renderNode(c))}
      </SplitBox>
    );
  };

  const zoomed = zoom ? panes.find((p) => p.id === zoom) : null;

  // The project's own verbs (save as template, export, delete, and on a
  // phone the status ones too) live in its ⋯ menu, so the team gets the
  // room.
  const saveTemplate = () => {
    const roles = members
      .map((m) => agentOf(m.agent))
      .filter((a): a is Agent => !!a)
      .map((a) => ({
        name: a.bare ?? a.name.split("@")[0]!,
        repo: a.channel,
        node: a.node,
        harness: a.harness,
        effort: a.effort ?? undefined,
        charter: a.charter ?? undefined,
      }));
    const tname = `${board.name} team`;
    void api
      .putTemplate(crypto.randomUUID().slice(0, 8), tname, { kind: "project", charter: board.charter ?? undefined, roles } as unknown as TemplateSpec)
      .then(() => setErr(`saved as the template “${tname}” (${roles.length} role${roles.length === 1 ? "" : "s"}); start it from New project`))
      .catch((e) => setErr(e instanceof Error ? e.message : "failed to save the template"));
  };
  const exportJson = () => {
    void navigator.clipboard?.writeText(JSON.stringify(board, null, 2));
    setErr("project JSON copied to the clipboard");
  };
  const benchedNames = new Set(bench.map((e) => agentOf(e.agent)?.name ?? e.agent));
  const stoppedOnStage = boardStatus(board, agents, waiting).members.filter((a) => !a.live && !a.moved_to && !benchedNames.has(a.name));
  // Every running member, desk and bench: what "stop all" stops.
  const runningMembers = boardStatus(board, agents, waiting).members.filter((a) => a.live);
  const stopAll = () => {
    setStopping(true);
    setReviveNote(null);
    void (async () => {
      let ok = 0;
      const failed: string[] = [];
      for (const a of runningMembers) {
        try {
          await api.deleteAgent(a.name);
          ok++;
        } catch {
          failed.push(`@${a.bare ?? a.name.split("@")[0]}`);
        }
      }
      await refreshAgents();
      setStopping(false);
      setStopAsk(false);
      setReviveNote(failed.length ? `stopped ${ok}; could not stop ${failed.join(", ")}` : `stopped ${ok}`);
    })();
  };
  const startStopped = () => {
    setReviving(true);
    setReviveNote(null);
    void (async () => {
      let ok = 0;
      const skipped: string[] = [];
      for (const a of stoppedOnStage) {
        try {
          await api.revive(a.name);
          ok++;
        } catch {
          skipped.push(`@${a.bare ?? a.name.split("@")[0]}`);
        }
      }
      await refreshAgents();
      setReviving(false);
      setReviveNote(skipped.length ? `started ${ok}; ${skipped.join(", ")} could not start; open ${skipped.length === 1 ? "it" : "them"} to see why` : `started ${ok}`);
    })();
  };
  const st = boardStatus(board, agents, waiting);
  const fileCount = projectFileCount;
  const pinStrip = (on: boolean) => {
    setStripPinned(on);
    try {
      localStorage.setItem(scoped("aspen.board.tabsPinned"), on ? "1" : "0");
    } catch {
      // this visit only
    }
  };

  return (
    <div className={`board-page${tabsMode && view === "desk" && !stripPinned ? " strip-unpinned" : ""}`}>
      <div className="phone-note">On a phone you see one pane at a time: pick an agent from the tabs. To split panes or pair agents, use a larger screen.</div>
      <div className="board-head">
        {focusMode && <FocusExit inline />}
        <span className="board-ident">
          {renaming ? (
            <input
              autoFocus
              className="board-name-input"
              value={nameDraft}
              onChange={(e) => setNameDraft(e.target.value)}
              onBlur={() => {
                setRenaming(false);
                if (nameDraft.trim()) update((b) => ({ ...b, name: nameDraft.trim() }));
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") (e.currentTarget as HTMLInputElement).blur();
                if (e.key === "Escape") setRenaming(false);
              }}
            />
          ) : (
            <button className="board-name" onClick={() => { setNameDraft(board.name); setRenaming(true); }} title="Rename">
              {board.name}
            </button>
          )}
          <BoardMeter bars={st.bars} label={describeStatus(st)} />
          {dynamic && <span className="chip mono" title={JSON.stringify(board.query)}>dynamic · {panes.length}</span>}
          {pstatus !== "active" && <span className={`chip mono project-status ${pstatus}`} title={pstatus === "paused" ? "Paused: hidden from the column, and its agents get no project updates until you resume it. The agents keep running and stay on the team." : "Archived: closed and read-only. Its agents are no longer a team. The agents keep running. To reopen it, resume the project."}>{pstatus}</span>}
        </span>
        <span
          className="tabs project-views"
          role="tablist"
          aria-label="project view"
          onMouseEnter={() => {
            if (!tabsMode || stripPinned || view !== "desk") return;
            if (stripHide.current != null) window.clearTimeout(stripHide.current);
            setStripShown(true);
          }}
          onMouseLeave={() => !stripPinned && stripShown && hideStripSoon()}
        >
          {(
            [
              ["desk", "Desk"],
              ["brief", "Brief"],
              ...(board.settings?.work || view === "work" ? ([["work", "Work"]] as const) : []),
              ["files", "Files"],
            ] as const
          ).map(([k, label]) => (
            <button
              key={k}
              type="button"
              role="tab"
              aria-selected={view === k}
              className={view === k ? "on" : ""}
              onClick={() => {
                if (k === "desk" && view === "desk" && tabsMode && !stripPinned) setStripShown((v) => !v);
                else setView(k);
              }}
              onFocus={() => k === "desk" && view === "desk" && tabsMode && !stripPinned && setStripShown(true)}
              // Double-click Desk to pin or unpin the tab strip, like its pin.
              onDoubleClick={() => {
                if (k !== "desk" || !tabsMode) return;
                setView("desk");
                setStripShown(false);
                pinStrip(!stripPinned);
              }}
              title={
                k === "desk" && tabsMode
                  ? stripPinned
                    ? "The desk. To unpin the tab strip, double-click Desk."
                    : "The desk. The tab strip is unpinned: to show it, hover or select Desk. To pin it, double-click Desk."
                  : undefined
              }
            >
              {label}
              {k === "files" && fileCount != null && fileCount > 0 && <span className="tab-count mono">{fileCount}</span>}
            </button>
          ))}
        </span>
        <span className="spacer" />
        <button type="button" className={`head-search${view === "search" ? " on" : ""}`} onClick={() => setView(view === "search" ? "desk" : "search")} title="Search this project's files and its agents' transcripts ( / )">
          <Icon name="search" size={15} />
          <span>Search project</span>
          <kbd>/</kbd>
        </button>
        <span className="mono-meta head-counts" title={st.unknown ? `${st.unknown} agent${st.unknown === 1 ? "" : "s"} on this project can't be seen from this console (removed, or on a node that isn't connected).` : undefined}>
          {describeStatus(st)}
          {bench.length > 0 && !phone ? ` · ${bench.length} benched` : ""}
        </span>
        {stoppedOnStage.length > 0 && !locked && !phone && (
          <button
            className="btn sm"
            disabled={reviving}
            title={`Start the ${stoppedOnStage.length} stopped agent${stoppedOnStage.length === 1 ? "" : "s"} on the desk: ${stoppedOnStage.map((a) => `@${a.bare ?? a.name.split("@")[0]}`).join(", ")}. Agents on the bench are not started.`}
            onClick={startStopped}
          >
            {reviving ? "starting…" : `start all (${stoppedOnStage.length})`}
          </button>
        )}
        {reviveNote && <span className="mono-meta">{reviveNote}</span>}
        {stopAsk && (
          <span className="inline-confirm">
            <span className="mono-meta">
              stop {runningMembers.length} running agent{runningMembers.length === 1 ? "" : "s"}
              {runningMembers.some((a) => a.turn_state === "busy") ? ` (${runningMembers.filter((a) => a.turn_state === "busy").length} in a turn will be interrupted)` : ""}?
            </span>
            <button className="btn sm" onClick={stopAll} disabled={stopping}>{stopping ? "stopping…" : "stop them"}</button>
            <button className="btn ghost sm" onClick={() => setStopAsk(false)}>keep running</button>
          </span>
        )}
        {broadcast && (
          <button type="button" className="chip chip-busy" onClick={() => setBroadcast(false)} title="Broadcast is on: what you type in any pane goes to every agent on the desk. To turn it off, select this.">
            broadcast on ×
          </button>
        )}
        {bcastAsk && (
          <span className="inline-confirm">
            <span className="mono-meta">every message you send in any pane goes to all {sessionPanes.length} agents on the desk:</span>
            <button className="btn sm primary" onClick={() => { setBcastArmed(true); setBroadcast(true); setBcastAsk(false); }}>turn on</button>
            <button className="btn sm" onClick={() => setBcastAsk(false)}>cancel</button>
          </span>
        )}
        {dynamic && (
          <button
            className="btn sm"
            onClick={() => update((b) => ({ ...b, query: undefined, layout: tree }))}
            title="Make this a normal project that keeps the agents it shows now. It stops adding and removing agents on its own."
          >
            keep these agents
          </button>
        )}
        {deleteAsk && (
          <span className="inline-confirm">
            <span className="mono-meta">delete "{board.name}"?</span>
            <button className="btn sm" onClick={async () => { await api.deleteBoard(board.id).catch(() => {}); nav("/projects"); }}>yes, delete</button>
            <button className="btn sm" onClick={() => setDeleteAsk(false)}>keep</button>
          </span>
        )}
        {!narrow && view === "desk" && (
          <span className="seg seg-icons view-toggle" role="group" aria-label="desk view">
            <button type="button" className={viewPref === "layout" ? "on" : ""} aria-pressed={viewPref === "layout"} onClick={() => chooseView("layout")} title="Layout: the desk's agents side by side" aria-label="layout">
              <Icon name="split" size={16} />
            </button>
            <button type="button" className={viewPref === "tabs" ? "on" : ""} aria-pressed={viewPref === "tabs"} onClick={() => chooseView("tabs")} title="Tabs: one agent at a time, full size (Alt+1…9, Alt+[ and Alt+])" aria-label="tabs">
              <Icon name="tabs" size={16} />
            </button>
          </span>
        )}
        <button type="button" className="ib project-menu-btn" aria-haspopup="menu" aria-expanded={projMenu} onClick={(e) => openProjMenu(e.currentTarget)} title="More for this project" aria-label="more for this project">
          <Icon name="more" size={18} />
        </button>
      </div>
      <SessionMenu open={projMenu} onClose={closeProjMenu} anchor={projMenuAt}>
        <div className="menu-head">
          <span>{board.name}</span>
          <span className="mono-meta">{pstatus}</span>
        </div>
        {!dynamic && (
          <MenuGroup label="Project">
            <MenuRow
              label={board.rail?.shown !== false ? "Hide from the column" : "Show in the column"}
              hint="Show or hide this project in the working-set column, on every console."
              disabled={pstatus !== "active"}
              onClick={() => { setProjMenu(false); update((b) => ({ ...b, rail: { ...(b.rail ?? {}), shown: b.rail?.shown === false } })); }}
            />
            {pstatus === "active" ? (
              <>
                <MenuRow label="Pause" hint="Hide it from the column and stop sending its agents project updates. The agents keep running and stay on the team." onClick={() => { setProjMenu(false); update((b) => ({ ...b, status: "paused" })); }} />
                <MenuRow label="Archive" hint="Close it: read-only, and no longer a team. Each agent is told on its next turn. The agents keep running." onClick={() => { setProjMenu(false); update((b) => ({ ...b, status: "archived" })); }} />
              </>
            ) : (
              <MenuRow label="Resume" onClick={() => { setProjMenu(false); update((b) => ({ ...b, status: null })); }} />
            )}
          </MenuGroup>
        )}
        <MenuGroup label="Team">
          {phone && stoppedOnStage.length > 0 && !locked && (
            <MenuRow label={reviving ? "Starting…" : `Start all (${stoppedOnStage.length})`} hint="Start the stopped agents on the desk. Agents on the bench are not started." disabled={reviving} onClick={() => { setProjMenu(false); startStopped(); }} />
          )}
          {runningMembers.length > 0 && !dynamic && (
            <MenuRow label={`Stop all (${runningMembers.length})…`} hint="Stop every running agent on this project, desk and bench. An agent in a turn is interrupted. You confirm first." onClick={() => { setProjMenu(false); setStopAsk(true); }} />
          )}
          <MenuRow
            label={broadcast ? "Broadcast: on. Turn it off" : "Broadcast to every pane…"}
            hint="Send what you type in any pane to every agent on the desk."
            onClick={() => {
              setProjMenu(false);
              if (broadcast) setBroadcast(false);
              else if (bcastArmed) setBroadcast(true);
              else setBcastAsk(true);
            }}
          />
          {!dynamic && (
            <MenuRow
              label={board.settings?.continue_at_reset ? "Continue at the reset: on" : "Continue at the reset: off"}
              hint="When a usage limit stops an agent in the middle of work, tell it to continue once the limit resets. Agents that were idle stay idle."
              onClick={() => {
                setProjMenu(false);
                update((b) => ({ ...b, settings: { ...(b.settings ?? {}), continue_at_reset: !b.settings?.continue_at_reset } }));
              }}
            />
          )}
          {!dynamic && (
            <>
              <MenuRow
                label={board.settings?.work ? "Work items: on" : "Work items: off"}
                hint={board.settings?.work ? "The Work tab and the agents' work tools. Turning it off hides them and keeps the items." : "Turn on a list of work items the team works from: a Work tab for you, and work tools for the agents."}
                onClick={() => {
                  setProjMenu(false);
                  update((b) => ({ ...b, settings: { ...(b.settings ?? {}), work: !b.settings?.work } }));
                }}
              />
              <MenuRow
                label={board.settings?.memory ? "Project memory: on" : "Project memory: off"}
                hint={board.settings?.memory ? "Notes every agent on the team carries at its start. Turning it off leaves them out and keeps them." : "Turn on notes the team keeps: every agent on the team carries them at its start, and agents add them with project_remember."}
                onClick={() => {
                  setProjMenu(false);
                  update((b) => ({ ...b, settings: { ...(b.settings ?? {}), memory: !b.settings?.memory } }));
                }}
              />
            </>
          )}
          {!dynamic && board.settings?.work && (
            <>
              <MenuRow
                label={board.settings?.take_work ? "Members take ready work: on" : "Members take ready work: off"}
                hint="When on, an idle member gets its next work item from the Work view and starts on it. An agent's own ⋯ menu can override this."
                onClick={() => {
                  setProjMenu(false);
                  update((b) => ({ ...b, settings: { ...(b.settings ?? {}), take_work: !b.settings?.take_work } }));
                }}
              />
              <MenuRow
                label={board.settings?.take === "assigned_only" ? "They take: assigned only" : "They take: assigned, then ready"}
                hint="Assigned, then ready: items assigned to the agent first, then unassigned ready items by priority. Assigned only: only items assigned to it."
                onClick={() => {
                  setProjMenu(false);
                  update((b) => ({ ...b, settings: { ...(b.settings ?? {}), take: b.settings?.take === "assigned_only" ? "assigned_then_ready" : "assigned_only" } }));
                }}
              />
              <MenuRow
                label={`Quiet after: ${board.settings?.watch_quiet_min ?? 15}m`}
                hint="The watchdog tells you when a busy member has had no word from its runtime, and no tool running, for this long. Select to change."
                onClick={() => {
                  const steps = [5, 10, 15, 30, 60];
                  const cur = board.settings?.watch_quiet_min ?? 15;
                  const next = steps[(steps.indexOf(cur) + 1) % steps.length] ?? 15;
                  update((b) => ({ ...b, settings: { ...(b.settings ?? {}), watch_quiet_min: next } }));
                }}
              />
              <MenuRow
                label={`Long tool after: ${board.settings?.watch_tool_min ?? 30}m`}
                hint="The watchdog tells you when one tool call of a member runs this long. Select to change."
                onClick={() => {
                  const steps = [10, 15, 30, 60, 120];
                  const cur = board.settings?.watch_tool_min ?? 30;
                  const next = steps[(steps.indexOf(cur) + 1) % steps.length] ?? 30;
                  update((b) => ({ ...b, settings: { ...(b.settings ?? {}), watch_tool_min: next } }));
                }}
              />
            </>
          )}
          {tabsMode && (
            <MenuRow label={stripPinned ? "Unpin the tab strip" : "Pin the tab strip"} hint="Unpinned, the tab strip shows over the desk when you hover or select Desk." onClick={() => { setProjMenu(false); pinStrip(!stripPinned); }} />
          )}
        </MenuGroup>
        <MenuGroup label="More">
          {!dynamic && <MenuRow label="Save as template" hint="Save the charter and each agent's setup, to start the same team again later." onClick={() => { setProjMenu(false); saveTemplate(); }} />}
          <MenuRow label="Export" hint="Copy this project's settings as JSON." onClick={() => { setProjMenu(false); exportJson(); }} />
          <MenuRow label="Delete…" hint="Delete this project (asks first). The agents keep running." onClick={() => { setProjMenu(false); setDeleteAsk(true); }} />
        </MenuGroup>
      </SessionMenu>
      <ErrorBar error={err} />
      {archived && <div className="project-banner mono-meta">archived: read-only, and its agents are no longer a team. To work on it again, <button type="button" className="link" onClick={() => update((b) => ({ ...b, status: null }))}>resume it</button>.</div>}
      {view === "brief" ? (
        <div className="project-view">
          <BriefView
            board={board}
            members={members}
            agents={agents}
            attention={attention}
            readOnly={locked}
            reloadKey={reloadTick}
            onSave={(f, v) => update((b) => ({ ...b, [f]: v }))}
            onChanged={() => setReloadTick((t) => t + 1)}
            onBench={(paneId) => update((b) => benchPane(b, paneId))}
            onBringBack={(ag) => update((b) => unbench(b, ag))}
            onRemove={(m) =>
              update((b) =>
                m.pane ? { ...b, layout: removePane(b.layout, m.pane) ?? emptyPane() } : { ...b, bench: (b.bench ?? []).filter((e) => e.agent !== m.agent) },
              )
            }
            onAdd={() => setPicker(ADD)}
          />
        </div>
      ) : view === "work" ? (
        <div className="project-view">
          <WorkView
            board={board}
            members={members.map((m) => m.agent)}
            readOnly={locked}
            onSettings={(patch) => update((b) => ({ ...b, settings: { ...(b.settings ?? {}), ...patch } }))}
          />
        </div>
      ) : view === "files" ? (
        <div className="project-view">
          <ProjectFilesTab board={board} readOnly={archived} />
        </div>
      ) : view === "search" ? (
        <div className="project-view">
          <SearchView board={board} members={members.map((m) => m.agent)} />
        </div>
      ) : tabsMode ? (
        <div className="board-tabs-wrap">
          <div
            className={`board-tabs${stripPinned ? "" : " floating"}${!stripPinned && stripShown ? " shown" : ""}`}
            role="tablist"
            onMouseEnter={() => stripHide.current != null && window.clearTimeout(stripHide.current)}
            onMouseLeave={() => !stripPinned && hideStripSoon()}
            onBlur={(e) => !stripPinned && !e.currentTarget.contains(e.relatedTarget as Node | null) && hideStripSoon()}
          >
            {tabs.map((t, i) => {
              const a = t.agent ? agentOf(t.agent) : undefined;
              // (the + after the last tab adds a member: below)
              return (
                <span key={t.key} className="board-tab-slot">
                  {t.benched && !tabs[i - 1]?.benched && <span className="board-tabs-sep mono-meta">bench</span>}
                  <button
                    role="tab"
                    aria-selected={t.key === active?.key}
                    className={`${t.key === active?.key ? "on" : ""}${t.benched ? " benched" : ""}${dragTab === t.key ? " dragging" : ""}${dropAt?.key === t.key ? (dropAt.after ? " drop-after" : " drop-before") : ""}`}
                    onClick={() => {
                      selectTab(t.key);
                      if (!stripPinned) setStripShown(false);
                    }}
                    draggable={!locked}
                    title={dynamic ? undefined : "drag to reorder (alt+shift+[ / ])"}
                    onDragStart={(e) => {
                      e.dataTransfer.setData("text/aspen-tab", t.key);
                      e.dataTransfer.effectAllowed = "move";
                      setDragTab(t.key);
                    }}
                    onDragEnd={() => {
                      setDragTab(null);
                      setDropAt(null);
                    }}
                    onDragOver={(e) => {
                      const from = tabs.find((x) => x.key === dragTab);
                      if (!from || from.key === t.key || from.benched !== t.benched) return;
                      e.preventDefault();
                      const r = e.currentTarget.getBoundingClientRect();
                      const after = e.clientX > r.left + r.width / 2;
                      if (dropAt?.key !== t.key || dropAt.after !== after) setDropAt({ key: t.key, after });
                    }}
                    onDragLeave={() => setDropAt((d) => (d?.key === t.key ? null : d))}
                    onDrop={(e) => {
                      e.preventDefault();
                      const key = e.dataTransfer.getData("text/aspen-tab");
                      if (key && dropAt) moveTab(key, t.key, dropAt.after);
                      setDragTab(null);
                      setDropAt(null);
                    }}
                  >
                    {i < 9 && <span className="mono">{i + 1}</span>}
                    {t.agent && <Meter presence={presenceOf(a?.live ?? false, a?.turn_state ?? null)} />}
                    {tabLabel(t)}
                    {t.agent && a?.summary?.limit ? <span className="tab-paused" title="paused by a usage limit">⏸</span> : null}
                    {t.agent && attention.has(t.agent) ? <i className="rail-wait-pip" aria-label="waiting on you" /> : null}
                    {t.agent && t.key !== active?.key && unread(t.agent) ? <i className="unread-dot" aria-label="new since you looked" /> : null}
                  </button>
                </span>
              );
            })}
            {!locked && (
              <button type="button" className="board-tab-add" onClick={() => setPicker(ADD)} title="Add an agent to this project: one that exists, or start a new one. It gets a pane next to the largest one." aria-label="add an agent">
                +
              </button>
            )}
            <span className="spacer" />
            <button
              type="button"
              className={`ib board-tabs-pin${stripPinned ? " on" : ""}`}
              onClick={() => {
                pinStrip(!stripPinned);
                setStripShown(false);
              }}
              aria-pressed={stripPinned}
              title={stripPinned ? "Unpin the tab strip: hide it, and show it over the desk when you hover or select Desk" : "Pin the tab strip above the desk"}
              aria-label={stripPinned ? "unpin the tab strip" : "pin the tab strip"}
            >
              <Icon name="pin" size={15} />
            </button>
          </div>
          <div className="board-body">
            {tabs
              .filter((t) => t.key === active?.key || mounted.includes(t.key))
              .map((t) => (
                <div key={t.key} className="board-tab-body" style={t.key === active?.key ? undefined : { display: "none" }}>
                  {t.pane ? renderPane(t.pane, panes.indexOf(t.pane)) : renderBenched(t.agent!, t.key)}
                </div>
              ))}
          </div>
        </div>
      ) : zoomed ? (
        <div className="board-body">{renderPane(zoomed, panes.indexOf(zoomed))}</div>
      ) : (
        <div className="board-body">{renderNode(tree)}</div>
      )}
      {view === "desk" && benchStrip}
      {view === "desk" && peek && !tabsMode && bench.some((e) => e.agent === peek) && (
        <div className="bench-peek panel-in" role="dialog" aria-label={`@${peek.split("@")[0]} on the bench`}>
          {renderBenched(peek, `peek:${peek}`)}
        </div>
      )}
      {view === "desk" && pairs.length > 0 && (
        <div className="pair-strips">
          {pairs.map(([aId, bId]) => {
            const a = sessionPanes.find((p) => p.id === aId)?.agent;
            const b = sessionPanes.find((p) => p.id === bId)?.agent;
            if (!a || !b) return null;
            const key = pairKey(aId, bId);
            return (
              <PairStrip
                key={key}
                a={a}
                b={b}
                thread={key}
                mirror={!!mirror[key]}
                onMirror={(v) => setMirror((m) => ({ ...m, [key]: v }))}
                onUnpair={() => void unpair(aId, bId)}
              />
            );
          })}
        </div>
      )}
      {moving && <MoveToProject agent={moving} from={board} onClose={() => setMoving(null)} />}
      {picker && (
        <Picker
          agents={agents}
          attention={attention}
          title={picker === ADD ? "Add to the project" : undefined}
          project={dynamic ? undefined : { id: board.id, name: board.name }}
          members={new Set([...sessionPanes.map((p) => p.agent!), ...bench.map((e) => e.agent)])}
          onPick={(pane) => {
            if (pane.agent && !dynamic) void leaveOtherProjects(pane.agent, board.id).then((left) => left.length && window.dispatchEvent(new Event("aspen:boards")));
            if (picker === ADD) {
              update((b) => addMember(b, pane));
              if (pane.agent) setSelectAgent(pane.agent);
            } else {
              update((b) => ({ ...b, layout: setPane(b.layout, picker, pane), bench: (b.bench ?? []).filter((x) => x.agent !== pane.agent) }));
            }
            setPicker(null);
          }}
          onClose={() => setPicker(null)}
        />
      )}
    </div>
  );
}

// ------------------------------------------------------------ split box

function SplitBox({
  node,
  children,
  onSizes,
  locked,
}: {
  node: Extract<BoardNode, { kind: "split" }>;
  children: React.ReactNode[];
  onSizes: (sizes: number[]) => void;
  locked: boolean;
}) {
  const ref = useRef<HTMLDivElement | null>(null);
  const row = node.dir === "row";
  const sizes = node.sizes.length === children.length ? node.sizes : children.map(() => 100 / children.length);

  function startDrag(i: number, e: React.PointerEvent) {
    if (locked) return;
    e.preventDefault();
    const box = ref.current;
    if (!box) return;
    const rect = box.getBoundingClientRect();
    const total = row ? rect.width : rect.height;
    const start = row ? e.clientX : e.clientY;
    const a0 = sizes[i]!;
    const b0 = sizes[i + 1]!;
    const move = (ev: PointerEvent) => {
      const d = (((row ? ev.clientX : ev.clientY) - start) / total) * 100;
      const a = Math.max(10, Math.min(a0 + b0 - 10, a0 + d));
      const next = [...sizes];
      next[i] = a;
      next[i + 1] = a0 + b0 - a;
      onSizes(next);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  }

  return (
    <div ref={ref} className={`split ${row ? "split-row" : "split-col"}`}>
      {children.map((c, i) => (
        <div key={i} className="split-cell" style={{ flexBasis: `${sizes[i]}%` }}>
          {c}
          {i < children.length - 1 && (
            <div
              className={`divider${locked ? " locked" : ""}`}
              onPointerDown={(e) => startDrag(i, e)}
              onDoubleClick={() => !locked && onSizes(children.map(() => 100 / children.length))}
              title={locked ? undefined : "drag to resize · double-click for equal sizes"}
            />
          )}
        </div>
      ))}
    </div>
  );
}

// ------------------------------------------------------------ picker

/** Move a member to another project (PROPOSALS-2026-12-H): it joins that
 *  project's desk and leaves this one. */
function MoveToProject({ agent, from, onClose }: { agent: string; from: Board; onClose: () => void }) {
  const boards = useBoards();
  const [err, setErr] = useState<string | null>(null);
  const targets = boards.filter((b) => b.id !== from.id && !b.deleted && !b.query && projectStatus(b) !== "archived");
  async function move(to: Board) {
    try {
      await placeOnBoard(to, agent, "fill");
      window.dispatchEvent(new Event("aspen:boards"));
      onClose();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  }
  return (
    <PanelFrame at={{ top: 96, left: Math.max(8, window.innerWidth / 2 - 180) }} width={360} title={`move @${agent.split("@")[0]} to`} onClose={onClose}>
      <div className="row mono-meta">It leaves “{from.name}” and takes work from the project you pick.</div>
      {targets.map((b) => (
        <div className="row" key={b.id}>
          <span className="mono" style={{ flex: 1 }}>{b.name}</span>
          <button className="btn sm" onClick={() => void move(b)}>move here</button>
        </div>
      ))}
      {targets.length === 0 && <div className="row dim">No other active project.</div>}
      {err && <div className="row error-text mono-meta">{err}</div>}
    </PanelFrame>
  );
}

function Picker({
  agents,
  attention,
  onPick,
  onClose,
  title = "What goes in this pane?",
  members,
  project,
}: {
  agents: Agent[];
  attention: Set<string>;
  onPick: (p: BoardPane) => void;
  onClose: () => void;
  title?: string;
  /** Who is on the board already (stage or bench): marked in the list. */
  members?: Set<string>;
  /** The project a new agent joins (its starter prompt's {{project}}). */
  project?: { id: string; name: string };
}) {
  const [q, setQ] = useState("");
  // One project per agent (PROPOSALS-2026-12-H): picking one that is on
  // another project moves it here, so the row says where it is now.
  const allBoards = useBoards();
  const elsewhere = (name: string) => (project ? projectsOf(allBoards, name).filter((b) => b.id !== project.id) : []);
  const [viewPath, setViewPath] = useState("");
  const [viewAgent, setViewAgent] = useState("");
  // A new agent, started into the board (T §4): a repo on any node, a name.
  const trust = useTrustedStart();
  const [repos, setRepos] = useState<{ key: string; node: string; self: boolean; path: string; handle: string }[]>([]);
  const [newRepo, setNewRepo] = useState("");
  const [starting, setStarting] = useState(false);
  const [newErr, setNewErr] = useState<string | null>(null);
  useEffect(() => {
    api
      .meshRepos()
      .then((r) => {
        const list = r.nodes
          .filter((n) => n.self || n.reachable)
          .flatMap((n) => n.repos.map((x) => ({ key: `${n.node}\u0000${x.path}`, node: n.node, self: n.self, path: x.path, handle: x.handle ?? x.path.split(/[\\/]/).pop() ?? x.path })));
        setRepos(list);
      })
      .catch(() => {});
  }, []);
  // A template that fits the repo, a starter prompt (PROPOSALS-2026-11-B):
  // the same start dialog as the Mesh view's, joining this project.
  async function startNew(c: StartChoice) {
    const r = repos.find((x) => x.key === newRepo);
    if (!r) return;
    setStarting(true);
    setNewErr(null);
    try {
      const a = await trust.start({
        repo: r.path,
        node: r.self ? undefined : r.node,
        ...startFields(c),
      });
      if (a) onPick({ kind: "session", id: "", agent: a.name });
    } catch (e) {
      setNewErr(e instanceof Error ? e.message : String(e));
    } finally {
      setStarting(false);
    }
  }
  const list = agents
    .filter((a) => !a.moved_to && (!q || a.name.toLowerCase().includes(q.toLowerCase()) || (a.title ?? "").toLowerCase().includes(q.toLowerCase())))
    .sort((x, y) => Number(y.live) - Number(x.live) || x.name.localeCompare(y.name));
  return (
    <div className="trust-backdrop" onClick={onClose} role="presentation">
      <div className="trust-panel picker" role="dialog" aria-label="choose what this pane shows" onClick={(e) => e.stopPropagation()}>
        <div className="trust-head">
          <span className="label">{title}</span>
          <span style={{ flex: 1 }} />
          <button className="btn ghost sm" onClick={onClose}>esc</button>
        </div>
        <input autoFocus className="picker-search" placeholder="filter agents by name or title" value={q} onChange={(e) => setQ(e.target.value)} />
        <div className="picker-list">
          {list.map((a) => (
            <button key={a.name} className="picker-row" onClick={() => onPick({ kind: "session", id: "", agent: a.name })}>
              <span className={`dot ${a.live ? (a.turn_state === "busy" ? "dot-busy" : "dot-idle") : "dot-down"}`} />
              <span className="mono">@{a.name}</span>
              {a.title && <span className="mono-meta">{a.title}</span>}
              <span style={{ flex: 1 }} />
              <span className="mono-meta">{a.node}</span>
              {attention.has(a.name) && <span className="chip chip-error">needs you</span>}
              {members?.has(a.name) && <span className="chip mono" title="already on this project; picking it shows it">on the project</span>}
              {!members?.has(a.name) && elsewhere(a.name).length > 0 && (
                <span className="chip mono" title="an agent belongs to one project: picking it moves it here, and it leaves that desk">
                  moves from {elsewhere(a.name).map((b) => b.name).join(", ")}
                </span>
              )}
            </button>
          ))}
          {list.length === 0 && <div className="dim" style={{ padding: 8 }}>no agents match</div>}
        </div>
        <div className="picker-view">
          <span className="mono-meta">or a new agent in:</span>
          <select value={newRepo} onChange={(e) => setNewRepo(e.target.value)} aria-label="repo for the new agent">
            <option value="">repo…</option>
            {repos.map((r) => (
              <option key={r.key} value={r.key}>#{r.handle}{r.self ? "" : ` · ${r.node}`}</option>
            ))}
          </select>
          {starting && <span className="mono-meta">starting…</span>}
          {newErr && <span className="error-text mono-meta">{newErr}</span>}
        </div>
        {(() => {
          const r = repos.find((x) => x.key === newRepo);
          return r && !starting ? (
            <StartDialog
              key={r.key}
              node={r.node}
              self={r.self}
              repo={{ path: r.path, handle: r.handle }}
              project={project}
              onStart={(c) => void startNew(c)}
              onCancel={() => setNewRepo("")}
            />
          ) : null;
        })()}
        {trust.dialog}
        <div className="picker-view">
          <span className="mono-meta">or a file on an agent's node:</span>
          <select value={viewAgent} onChange={(e) => setViewAgent(e.target.value)}>
            <option value="">agent…</option>
            {agents.map((a) => (
              <option key={a.name} value={a.name}>@{a.name}</option>
            ))}
          </select>
          <input className="mono" placeholder="/path/on/its/node/report.md" value={viewPath} onChange={(e) => setViewPath(e.target.value)} />
          <button className="btn sm" disabled={!viewAgent || !viewPath.trim()} onClick={() => onPick({ kind: "view", id: "", agent: viewAgent, path: viewPath.trim() })}>
            show file
          </button>
        </div>
      </div>
    </div>
  );
}

// ------------------------------------------------------------ boards list

export function BoardsPage() {
  const nav = useNavigate();
  const { agents, waiting } = useAppData();
  const [boards, setBoards] = useState<Board[]>([]);
  const [err, setErr] = useState<string | null>(null);
  // New project is one dialog, opened from the page head; it makes a blank
  // project, starts one from a template, makes a dynamic one, or imports JSON.
  const [newOpen, setNewOpen] = useState(false);
  const [newKind, setNewKind] = useState<"blank" | "template" | "dynamic" | "import">("blank");
  const [newErr, setNewErr] = useState<string | null>(null);
  const [preset, setPreset] = useState("1|2");
  const [name, setName] = useState("");
  const [dyn, setDyn] = useState<DynamicQuery>({ state: "live", style: "grid" });
  const [dynName, setDynName] = useState("");
  // Start a team from a project template (PROPOSALS-2026-11-A §5).
  const [ptemplates, setPtemplates] = useState<Template[]>([]);
  const [ptid, setPtid] = useState("");
  const [ptName, setPtName] = useState("");
  const [ptLines, setPtLines] = useState<string[]>([]);
  const [ptBusy, setPtBusy] = useState(false);
  const [ptMade, setPtMade] = useState<string | null>(null);
  // Projects this node was taken off (PROPOSALS-2026-12-J §4.5).
  const [removedCount, setRemovedCount] = useState(0);
  useEffect(() => {
    api
      .removedProjects()
      .then((r) => setRemovedCount(r.projects.length))
      .catch(() => setRemovedCount(0));
  }, []);
  useEffect(() => {
    api
      .templates()
      .then((ts) => setPtemplates(ts.filter((t) => !t.deleted && isProjectTemplate(t))))
      .catch(() => setPtemplates([]));
  }, []);
  async function fromTemplate() {
    const t = ptemplates.find((x) => x.id === ptid);
    if (!t) return;
    const spec = t.spec as unknown as ProjectTemplateSpec;
    const id = crypto.randomUUID().slice(0, 8);
    const nm = ptName.trim() || t.name.replace(/ team$/, "");
    setPtBusy(true);
    const lines: string[] = [];
    const say = (l: string) => {
      lines.push(l);
      setPtLines([...lines]);
    };
    try {
      await api.putBoard({ id, name: nm, layout: emptyPane(), updated_at: Date.now() / 1000 });
      if (spec.charter) await api.patchBoard(id, { charter: spec.charter });
      say(`made “${nm}”`);
      let failed = 0;
      for (const [i, role] of (spec.roles ?? []).entries()) {
        say(`starting @${role.name} in ${role.repo}${role.node ? ` on ${role.node}` : ""}…`);
        try {
          const r = await api.templateSpawn(t.id, { role: i, node: role.node });
          await placeOnBoardId(id, r.name, "fill");
          lines[lines.length - 1] = `@${role.name}: started and on the desk`;
        } catch (e) {
          failed++;
          lines[lines.length - 1] = `@${role.name}: not started — ${e instanceof Error ? e.message : String(e)}`;
        }
        setPtLines([...lines]);
      }
      if (failed === 0) nav(`/project/${id}`);
      else {
        say("the project was made; the other roles are listed above");
        setPtMade(id);
        void load();
      }
    } catch (e) {
      say(e instanceof Error ? e.message : "failed");
    } finally {
      setPtBusy(false);
    }
  }

  async function load() {
    try {
      setBoards(await api.boards());
    } catch (e) {
      setErr(e instanceof Error ? e.message : "failed");
    }
  }
  useEffect(() => {
    void load();
  }, []);

  async function create(layout: BoardNode, nm: string, query?: DynamicQuery) {
    const b: Board = { id: crypto.randomUUID().slice(0, 8), name: nm, layout, query, updated_at: Date.now() / 1000 };
    try {
      await api.putBoard(b);
      nav(`/project/${b.id}`);
    } catch (e) {
      setNewErr(e instanceof Error ? e.message : "failed to create");
    }
  }
  const [importText, setImportText] = useState("");
  async function importJson() {
    const text = importText;
    if (!text.trim()) return;
    try {
      const b = JSON.parse(text) as Board;
      b.id = crypto.randomUUID().slice(0, 8);
      b.updated_at = Date.now() / 1000;
      await api.putBoard(b);
      setNewOpen(false);
      setImportText("");
      await load();
    } catch (e) {
      setNewErr(`import: ${e instanceof Error ? e.message : "bad JSON"}`);
    }
  }
  const nodes = Array.from(new Set(agents.map((a) => a.node))).sort();
  const channels = Array.from(new Set(agents.map((a) => a.channel))).sort();
  const nActive = boards.filter((b) => projectStatus(b) === "active").length;
  const nPaused = boards.filter((b) => projectStatus(b) === "paused").length;
  const nArchived = boards.filter((b) => projectStatus(b) === "archived").length;
  const openNew = () => {
    setNewErr(null);
    setNewOpen(true);
  };

  return (
    <>
      <PageHeader
        title="Projects"
        meta={
          <>
            {boards.length} {boards.length === 1 ? "project" : "projects"} · {nActive} active
            {nPaused > 0 && ` · ${nPaused} paused`}
            {nArchived > 0 && ` · ${nArchived} archived`}
          </>
        }
        actions={
          <>
            {removedCount > 0 && (
              <Link to="/projects/removed" className="mono-meta">
                Removed projects ({removedCount})
              </Link>
            )}
            <button className="btn primary" onClick={openNew}>
              <Icon name="plus" size={15} />
              New project
            </button>
          </>
        }
      />
      <div className="stage-body boards-page projects-page">
        <p className="page-lede">
          A project is a place for work: its team, on the desk or the bench, a charter every member reads, and your notes. Each project syncs to the nodes
          of the people on it, so their consoles show the same project in the same order. An agent is on one project.
        </p>
        <ErrorBar error={err} />
        {(() => {
          const active = boards.filter((b) => projectStatus(b) === "active");
          const order = (b: Board) => b.rail?.order ?? Number.MAX_SAFE_INTEGER;
          const inRail = active.filter((b) => b.rail?.shown !== false).sort((x, y) => order(x) - order(y) || x.name.localeCompare(y.name));
          const groups: [string, string, Board[]][] = [
            ["In the column", "Drag to reorder. Every console shows this order.", inRail],
            ["Not in the column", "", active.filter((b) => b.rail?.shown === false)],
            ["Paused", "Agents stay on the team but get no project updates until you resume it.", boards.filter((b) => projectStatus(b) === "paused")],
            ["Archived", "Closed and read-only.", boards.filter((b) => projectStatus(b) === "archived")],
          ];
          const reorder = (fromId: string, toId: string) => {
            const ids = inRail.map((b) => b.id).filter((x) => x !== fromId);
            ids.splice(ids.indexOf(toId), 0, fromId);
            ids.forEach((pid, i) => {
              const b = inRail.find((x) => x.id === pid)!;
              if (b.rail?.order !== i) void api.patchBoard(pid, { rail: { ...(b.rail ?? {}), order: i } });
            });
            setBoards((cur) => cur.map((b) => (ids.includes(b.id) ? { ...b, rail: { ...(b.rail ?? {}), order: ids.indexOf(b.id) } } : b)));
          };
          const card = (b: Board, draggable: boolean) => (
            <div
              key={b.id}
              className={`board-card project-card ${projectStatus(b)}`}
              draggable={draggable}
              onDragStart={(e) => {
                e.dataTransfer.setData("text/aspen-project", b.id);
                e.dataTransfer.effectAllowed = "move";
              }}
              onDragOver={(e) => {
                if (draggable && e.dataTransfer.types.includes("text/aspen-project")) e.preventDefault();
              }}
              onDrop={(e) => {
                const from = e.dataTransfer.getData("text/aspen-project");
                if (from && from !== b.id) {
                  e.preventDefault();
                  reorder(from, b.id);
                }
              }}
            >
              <Link className="project-card-link" to={`/project/${b.id}`}>
                <span className="board-card-head">
                  <BoardMeter bars={boardStatus(b, agents, waiting).bars} />
                  <span className="board-card-name">{b.name}</span>
                  {boardStatus(b, agents, waiting).waiting > 0 && <span className="rail-wait-pip" aria-label="waiting on you" />}
                </span>
                {b.charter && <span className="project-card-charter">{b.charter.split("\n")[0]}</span>}
                <span className="mono-meta">
                  {b.query ? `dynamic · ${describeQuery(b.query)}` : `${panesOf(b.layout).filter((p) => p.kind === "session").length + (b.bench?.length ?? 0)} members`}
                  {" · "}
                  {describeStatus(boardStatus(b, agents, waiting))}
                </span>
              </Link>
              {projectStatus(b) === "active" && (
                <label className="project-card-rail" title="Show this project in the working-set column, on every console.">
                  <input
                    type="checkbox"
                    checked={b.rail?.shown !== false}
                    onChange={(e) => {
                      const rail = { ...(b.rail ?? {}), shown: e.target.checked };
                      setBoards((cur) => cur.map((x) => (x.id === b.id ? { ...x, rail } : x)));
                      void api.patchBoard(b.id, { rail });
                    }}
                  />
                  in the column
                </label>
              )}
            </div>
          );
          return groups.map(([title, hint, list], gi) =>
            list.length === 0 && gi > 0 ? null : (
              <section key={title} className="project-group">
                <div className="project-group-head">
                  <h2 className="project-group-title">{title}</h2>
                  <span className="project-group-count mono">{list.length}</span>
                  {hint && <span className="project-group-hint">{hint}</span>}
                </div>
                <div className="boards-grid">
                  {list.map((b) => card(b, gi === 0))}
                  {gi === 0 && list.length === 0 && (
                    <div className="dim">
                      {boards.length === 0 ? (
                        <>
                          No projects yet. To make one, use <b>New project</b>.
                        </>
                      ) : (
                        "None in the column."
                      )}
                    </div>
                  )}
                </div>
              </section>
            ),
          );
        })()}
      </div>
      {newOpen && (
        <Modal title="New project" onClose={() => setNewOpen(false)}>
          <div className="np-dialog">
            <Segmented
              label="Kind of project"
              value={newKind}
              onChange={(k) => {
                setNewErr(null);
                setNewKind(k);
              }}
              items={[
                { id: "blank" as const, label: "Blank" },
                ...(ptemplates.length > 0 ? [{ id: "template" as const, label: "From a template" }] : []),
                { id: "dynamic" as const, label: "Dynamic" },
                { id: "import" as const, label: "Import JSON" },
              ]}
            />
            <ErrorBar error={newErr} />
            {newKind === "blank" && (
              <form
                className="np-form"
                onSubmit={(e) => {
                  e.preventDefault();
                  void create(PRESETS.find((p) => p.key === preset)!.make(), name.trim() || preset);
                }}
              >
                <label className="np-field">
                  <span className="label">Name</span>
                  <input value={name} onChange={(e) => setName(e.target.value)} placeholder="for example, billing rewrite" autoFocus />
                </label>
                <div className="np-field">
                  <span className="label">Desk layout</span>
                  <Segmented label="Desk layout" value={preset} onChange={setPreset} items={PRESETS.map((p) => ({ id: p.key, label: <span className="mono">{p.label}</span> }))} />
                </div>
                <div className="np-actions">
                  <button type="button" className="btn ghost" onClick={() => setNewOpen(false)}>Cancel</button>
                  <button type="submit" className="btn primary">Create project</button>
                </div>
              </form>
            )}
            {newKind === "template" && (
              <form
                className="np-form"
                onSubmit={(e) => {
                  e.preventDefault();
                  void fromTemplate();
                }}
              >
                <p className="np-hint">
                  A saved team: the charter, then each role started in its repo on its node and put on the desk. If a role can't start, you see why, and the
                  other roles still start.
                </p>
                <label className="np-field">
                  <span className="label">Template</span>
                  <select value={ptid} onChange={(e) => setPtid(e.target.value)}>
                    <option value="">choose a template…</option>
                    {ptemplates.map((t) => (
                      <option key={t.id} value={t.id}>
                        {t.name} · {((t.spec as unknown as ProjectTemplateSpec).roles ?? []).length} roles
                      </option>
                    ))}
                  </select>
                </label>
                <label className="np-field">
                  <span className="label">Project name</span>
                  <input value={ptName} onChange={(e) => setPtName(e.target.value)} placeholder="the template's name" />
                </label>
                {ptLines.length > 0 && (
                  <div className="mono-meta project-template-log">
                    {ptLines.map((l, i) => (
                      <div key={i}>{l}</div>
                    ))}
                    {ptMade && <Link to={`/project/${ptMade}`}>open the project</Link>}
                  </div>
                )}
                <div className="np-actions">
                  <button type="button" className="btn ghost" onClick={() => setNewOpen(false)}>{ptMade ? "Close" : "Cancel"}</button>
                  <button type="submit" className="btn primary" disabled={!ptid || ptBusy}>{ptBusy ? "Starting…" : "Start the team"}</button>
                </div>
              </form>
            )}
            {newKind === "dynamic" && (
              <form
                className="np-form"
                onSubmit={(e) => {
                  e.preventDefault();
                  void create(emptyPane(), dynName.trim() || describeQuery(dyn), dyn);
                }}
              >
                <p className="np-hint">It shows every agent that matches these filters, laid out automatically. Agents appear and leave as they change state.</p>
                <label className="np-field">
                  <span className="label">Name</span>
                  <input value={dynName} onChange={(e) => setDynName(e.target.value)} placeholder={describeQuery(dyn)} autoFocus />
                </label>
                <div className="np-row">
                  <label className="np-field">
                    <span className="label">State</span>
                    <select value={dyn.state ?? "live"} onChange={(e) => setDyn({ ...dyn, state: e.target.value as DynamicQuery["state"] })}>
                      <option value="busy">busy now</option>
                      <option value="live">live</option>
                      <option value="attention">needs attention</option>
                      <option value="activity">has background activity</option>
                      <option value="any">any, including stopped</option>
                    </select>
                  </label>
                  <label className="np-field">
                    <span className="label">Node</span>
                    <select value={dyn.node ?? ""} onChange={(e) => setDyn({ ...dyn, node: e.target.value || undefined })}>
                      <option value="">any node</option>
                      {nodes.map((n) => <option key={n} value={n}>{n}</option>)}
                    </select>
                  </label>
                  <label className="np-field">
                    <span className="label">Repo</span>
                    <select value={dyn.channel ?? ""} onChange={(e) => setDyn({ ...dyn, channel: e.target.value || undefined })}>
                      <option value="">any repo</option>
                      {channels.map((c) => <option key={c} value={c}>#{c}</option>)}
                    </select>
                  </label>
                </div>
                <label className="np-field">
                  <span className="label">Agent name contains</span>
                  <input value={dyn.name ?? ""} onChange={(e) => setDyn({ ...dyn, name: e.target.value || undefined })} spellCheck={false} />
                </label>
                <div className="np-field">
                  <span className="label">Layout</span>
                  <Segmented
                    label="Layout"
                    value={dyn.style ?? "grid"}
                    onChange={(v) => setDyn({ ...dyn, style: v })}
                    items={[
                      { id: "grid" as const, label: "Grid" },
                      { id: "main" as const, label: "Main + stack" },
                    ]}
                  />
                </div>
                <div className="np-actions">
                  <button type="button" className="btn ghost" onClick={() => setNewOpen(false)}>Cancel</button>
                  <button type="submit" className="btn primary">Create project</button>
                </div>
              </form>
            )}
            {newKind === "import" && (
              <form
                className="np-form"
                onSubmit={(e) => {
                  e.preventDefault();
                  void importJson();
                }}
              >
                <label className="np-field">
                  <span className="label">Project JSON</span>
                  <textarea className="mono" rows={8} placeholder="Paste a project's JSON, from its export." value={importText} onChange={(e) => setImportText(e.target.value)} autoFocus />
                </label>
                <div className="np-actions">
                  <button type="button" className="btn ghost" onClick={() => setNewOpen(false)}>Cancel</button>
                  <button type="submit" className="btn primary" disabled={!importText.trim()}>Import project</button>
                </div>
              </form>
            )}
          </div>
        </Modal>
      )}
    </>
  );
}

function describeQuery(q: DynamicQuery): string {
  const parts = [q.state ?? "live", q.node ? `on ${q.node}` : "", q.channel ? `#${q.channel}` : "", q.name ? `~${q.name}` : ""].filter(Boolean);
  return parts.join(" · ");
}


/** The pair's thread (BOARDS.md §pairs): what the two agents say to each
 *  other on the thread (or to each other at all), live, with an operator
 *  composer that posts to both on the thread. */
function PairStrip({ a, b, thread, mirror, onMirror, onUnpair }: { a: string; b: string; thread: string; mirror: boolean; onMirror: (v: boolean) => void; onUnpair: () => void }) {
  const [rows, setRows] = useState<BusMessage[]>([]);
  const [open, setOpen] = useState(true);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let live = true;
    const load = async () => {
      try {
        const [t, fa, fb] = await Promise.all([api.busLog(60, { thread }), api.busLog(40, { sender: a }), api.busLog(40, { sender: b })]);
        if (!live) return;
        const seen = new Set<number>();
        const all: BusMessage[] = [];
        for (const m of [...t, ...fa, ...fb]) {
          const between = (m.sender === a && m.recipient === b) || (m.sender === b && m.recipient === a);
          if ((m.thread === thread || between) && !seen.has(m.id)) {
            seen.add(m.id);
            all.push(m);
          }
        }
        all.sort((x, y) => x.created_at - y.created_at);
        setRows(all.slice(-60));
      } catch {
        // node unreachable
      }
    };
    void load();
    const t = window.setInterval(() => void load(), 3000);
    return () => {
      live = false;
      window.clearInterval(t);
    };
  }, [a, b, thread]);
  async function send() {
    const body = text.trim();
    if (!body) return;
    setBusy(true);
    try {
      await Promise.all([api.busSend({ to: `@${a}`, body, urgency: "normal", thread }), api.busSend({ to: `@${b}`, body, urgency: "normal", thread })]);
      setText("");
    } finally {
      setBusy(false);
    }
  }
  const short = (n: string) => n.split("@")[0];
  return (
    <div className={`pair-strip${open ? "" : " closed"}`}>
      <div className="pair-head">
        <button className="pane-btn" onClick={() => setOpen((o) => !o)} title={open ? "collapse" : "expand"}>{open ? "▾" : "▸"}</button>
        <span className="mono">@{short(a)} ⇄ @{short(b)}</span>
        <span className="mono-meta">{rows.length} on the thread</span>
        <label className={`bcast-toggle${mirror ? " on" : ""}`} title="Also send what you type in either paired pane to the other agent.">
          <input type="checkbox" checked={mirror} onChange={(e) => onMirror(e.target.checked)} /> mirror
        </label>
        <span style={{ flex: 1 }} />
        <button className="btn ghost sm" onClick={onUnpair}>unpair</button>
      </div>
      {open && (
        <>
          <div className="pair-log">
            {rows.length === 0 && <span className="dim">no messages yet; both agents were told to use this thread</span>}
            {rows.map((m) => (
              <div className="pair-row" key={m.id}>
                <span className="mono pair-who">{short(m.sender)} → {short(m.recipient)}</span>
                <span className="pair-body">{m.body}</span>
                <span className="mono-meta">{relTime(m.created_at)} ago</span>
              </div>
            ))}
          </div>
          <form
            className="pair-compose"
            onSubmit={(e) => {
              e.preventDefault();
              void send();
            }}
          >
            <input value={text} onChange={(e) => setText(e.target.value)} placeholder={`to both @${short(a)} and @${short(b)}, on the thread`} disabled={busy} />
            <button className="btn sm primary" type="submit" disabled={busy || !text.trim()}>send to both</button>
          </form>
        </>
      )}
    </div>
  );
}
