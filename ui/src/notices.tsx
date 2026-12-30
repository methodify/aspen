// Notices (docs/NOTIFICATIONS.md, PROPOSALS-B §3): the node tells us when a
// turn ends, a session asks a question or needs a permission, a background
// activity settles, a session exits, or an agent writes to the operator.
// This module polls `/api/notices` with per-node cursors, keeps the unseen
// count in the tab title, shows a toast stack, and — when the operator has
// turned it on — raises a browser Notification while the page is hidden.
// Every preference is this browser's, in localStorage.

import { Icon } from "./icons";
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { scoped } from "./profiles";
import { createPortal } from "react-dom";
import { useNavigate } from "react-router-dom";
import { api, serverNow, type Notice, type NoticeKind } from "./api";
import { useNodeName } from "./nodeName";
import { pushCurrent, pushOnElsewhere, pushOnHere, pushSubscribe, pushSupported, pushUnsubscribe, senderKey } from "./pwa";
import { loadIdentity } from "./tunnel";
import { PanelFrame } from "./sessionBar";
import { every } from "./feed";

export const NOTICE_KINDS: { kind: NoticeKind; label: string; hint: string }[] = [
  { kind: "question", label: "questions", hint: "an agent asked you a question" },
  { kind: "permission", label: "permissions", hint: "an agent needs you to approve a tool" },
  { kind: "turn_ended", label: "turn ended", hint: "an agent finished a turn" },
  { kind: "activity_settled", label: "background done", hint: "a background task, subagent or workflow finished" },
  { kind: "exited", label: "exits", hint: "an agent stopped or crashed" },
  { kind: "node_stopped", label: "node stopped", hint: "a node stopped unexpectedly and was started again" },
  { kind: "usage_limit", label: "usage limits", hint: "a usage limit stopped agents until it resets" },
  { kind: "sign_in", label: "sign-in", hint: "a node's model sign-in ended or ends soon" },
  { kind: "runtime_update", label: "runtime updates", hint: "an update of Claude, Codex, or agy on a node failed or was cut off" },
  { kind: "org_update", label: "organization's updates", hint: "an organization updated Aspen or a runtime on your node, by the terms you accepted" },
  { kind: "trust_op", label: "console actions", hint: "a console signed a node in, moved an agent to another repo, added a repo, or did another trust-class action" },
  { kind: "work_request", label: "work requests", hint: "a project asked another for work, or a request you sent was answered or closed" },
  { kind: "catalog", label: "pattern catalog", hint: "an organization's catalog didn't take a pattern you published or withdrew" },
  { kind: "watch", label: "watchdog", hint: "an agent has been quiet, a tool has run long, the runtime keeps retrying, an agent exited mid-turn, or an agent stopped again with an item in progress" },
  { kind: "project_quiet", label: "project went quiet", hint: "the last agent at work on a project stopped, with nothing left in the background; or its goal waits for you, stands still, or is met" },
  { kind: "disk", label: "failing disk", hint: "a node can't save to its data folder, because its disk is full or failing" },
  { kind: "backup", label: "backups", hint: "a machine couldn't make its backup" },
  { kind: "inbox", label: "operator mail", hint: "an agent wrote to @operator on the bus" },
];

interface Prefs {
  browser: boolean;
  toasts: boolean;
  kinds: Record<string, boolean>;
  mutedNodes: Record<string, boolean>;
}

const PREFS_KEY = "aspen.notices.prefs";
const CURSORS_KEY = "aspen.notices.cursors";
const DEFAULT_PREFS: Prefs = {
  browser: false,
  toasts: true,
  kinds: { question: true, permission: true, turn_ended: true, activity_settled: true, exited: true, inbox: true, usage_limit: true, sign_in: true, watch: true, project_quiet: true },
  mutedNodes: {},
};

function loadPrefs(): Prefs {
  try {
    const raw = localStorage.getItem(scoped(PREFS_KEY));
    if (!raw) return DEFAULT_PREFS;
    const p = JSON.parse(raw) as Partial<Prefs>;
    return { ...DEFAULT_PREFS, ...p, kinds: { ...DEFAULT_PREFS.kinds, ...(p.kinds ?? {}) }, mutedNodes: p.mutedNodes ?? {} };
  } catch {
    return DEFAULT_PREFS;
  }
}
function loadCursors(): Record<string, number> {
  try {
    return JSON.parse(localStorage.getItem(scoped(CURSORS_KEY)) ?? "{}") as Record<string, number>;
  } catch {
    return {};
  }
}

export interface NoticesApi {
  /** Notices received this page-life, newest first (capped). */
  recent: Notice[];
  unseen: number;
  markSeen: () => void;
  prefs: Prefs;
  setPrefs: (p: Prefs) => void;
  /** Ask the browser for Notification permission; resolves to the result. */
  requestBrowser: () => Promise<NotificationPermission>;
  dismissToast: (key: string) => void;
  toasts: Notice[];
}

const Ctx = createContext<NoticesApi | null>(null);
export function useNotices(): NoticesApi {
  const c = useContext(Ctx);
  if (!c) throw new Error("useNotices outside NoticesProvider");
  return c;
}

function noticeKey(n: Notice): string {
  return `${n.node ?? "local"}:${n.id}`;
}

export function NoticesProvider({ children }: { children: ReactNode }) {
  const [prefs, setPrefsRaw] = useState<Prefs>(loadPrefs);
  const [recent, setRecent] = useState<Notice[]>([]);
  const [unseen, setUnseen] = useState(0);
  const [toasts, setToasts] = useState<Notice[]>([]);
  const cursors = useRef<Record<string, number>>(loadCursors());
  const prefsRef = useRef(prefs);
  prefsRef.current = prefs;
  // The page's own title, without any "(N) " a previous mount left on it:
  // the provider remounts on a mesh switch or a reconnect, and taking the
  // title as it stood stacked one count per remount — "(81) (7) (7) …".
  const baseTitle = useRef(document.title.replace(/^(\(\d+\)\s*)+/, ""));

  const setPrefs = useCallback((p: Prefs) => {
    setPrefsRaw(p);
    try {
      localStorage.setItem(scoped(PREFS_KEY), JSON.stringify(p));
    } catch {
      // storage unavailable
    }
  }, []);

  const requestBrowser = useCallback(async () => {
    if (!("Notification" in window)) return "denied" as NotificationPermission;
    if (Notification.permission === "granted") return "granted" as NotificationPermission;
    return Notification.requestPermission();
  }, []);

  const dismissToast = useCallback((key: string) => {
    setToasts((t) => t.filter((n) => noticeKey(n) !== key));
  }, []);

  useEffect(() => {
    let live = true;
    const poll = async () => {
      try {
        const since = Object.entries(cursors.current)
          .map(([n, id]) => `${n}=${id}`)
          .join(",");
        const res = await api.notices(since);
        if (!live) return;
        const first = Object.keys(cursors.current).length === 0;
        cursors.current = { ...cursors.current, ...res.cursors };
        try {
          localStorage.setItem(scoped(CURSORS_KEY), JSON.stringify(cursors.current));
        } catch {
          // storage unavailable
        }
        // The first poll of a fresh browser only learns where "now" is.
        if (first) return;
        const p = prefsRef.current;
        const fresh = res.notices.filter((n) => p.kinds[n.kind] !== false && !p.mutedNodes[n.node ?? ""]);
        if (fresh.length === 0) return;
        setRecent((r) => [...fresh.slice().reverse(), ...r].slice(0, 200));
        setUnseen((u) => u + fresh.length);
        if (p.toasts) setToasts((t) => [...t, ...fresh].slice(-5));
        if (p.browser && "Notification" in window && Notification.permission === "granted" && document.visibilityState !== "visible") {
          for (const n of fresh.slice(-3)) {
            try {
              const note = new Notification(n.title, { body: n.body ?? undefined, tag: noticeKey(n) });
              note.onclick = () => {
                window.focus();
                if (n.link) window.location.hash = "";
                if (n.link) window.history.pushState({}, "", n.link);
                window.dispatchEvent(new PopStateEvent("popstate"));
                note.close();
              };
            } catch {
              // notification blocked
            }
          }
        }
      } catch {
        // node unreachable; try again next tick
      }
    };
    const end = every(poll, 3000, ["notices"], { hidden: true });
    return () => {
      live = false;
      end();
    };
  }, []);

  // Toasts age out on their own after 12 s.
  useEffect(() => {
    if (toasts.length === 0) return;
    const t = window.setTimeout(() => setToasts((x) => x.slice(1)), 12000);
    return () => window.clearTimeout(t);
  }, [toasts]);

  // The tab title carries the unseen count — the same number as the
  // bell's badge, cleared when the bell is opened.
  useEffect(() => {
    document.title = unseen > 0 ? `(${unseen}) ${baseTitle.current}` : baseTitle.current;
  }, [unseen]);

  const markSeen = useCallback(() => setUnseen(0), []);

  const value = useMemo<NoticesApi>(
    () => ({ recent, unseen, markSeen, prefs, setPrefs, requestBrowser, dismissToast, toasts }),
    [recent, unseen, markSeen, prefs, setPrefs, requestBrowser, dismissToast, toasts],
  );
  return (
    <Ctx.Provider value={value}>
      {children}
      <ToastStack />
    </Ctx.Provider>
  );
}

function kindGlyph(kind: string): string {
  switch (kind) {
    case "question":
      return "?";
    case "permission":
      return "!";
    case "turn_ended":
      return "✓";
    case "activity_settled":
      return "◆";
    case "mcp_failed":
      return "✕";
    case "mcp_recovered":
      return "↻";
    case "exited":
    case "node_stopped":
    case "backup":
    case "disk":
      return "×";
    case "usage_limit":
      return "⏸";
    case "sign_in":
      return "⚿";
    case "runtime_update":
    case "org_update":
      return "↥";
    case "trust_op":
      return "⚑";
    case "catalog":
      return "▤";
    case "work_request":
      return "⇄";
    case "watch":
      return "◔";
    case "project_quiet":
      return "○";
    case "inbox":
      return "✉";
    default:
      return "•";
  }
}

function ToastStack() {
  const { toasts, dismissToast } = useNotices();
  const nav = useNavigate();
  if (toasts.length === 0) return null;
  return createPortal(
    <div className="toast-stack" role="status" aria-live="polite">
      {toasts.map((n) => {
        const key = noticeKey(n);
        return (
          <div
            className={`toast toast-${n.kind}`}
            key={key}
            onClick={() => {
              dismissToast(key);
              if (n.link) nav(n.link);
            }}
          >
            <span className={`toast-glyph mono k-${n.kind}`}>{kindGlyph(n.kind)}</span>
            <span className="toast-body">
              <span className="toast-title">{n.title}</span>
              {n.body && <span className="toast-text">{n.body}</span>}
              <span className="mono-meta">{n.node ?? ""}</span>
            </span>
            <button
              className="toast-x"
              aria-label="dismiss"
              onClick={(e) => {
                e.stopPropagation();
                dismissToast(key);
              }}
            >
              ×
            </button>
          </div>
        );
      })}
    </div>,
    document.body,
  );
}

/** The bell: the unseen count and the recent list. What raises a notice is
 *  in Settings. */
export function NoticesBell({ rail = false }: { rail?: boolean } = {}) {
  const { recent, unseen, markSeen } = useNotices();
  const [open, setOpen] = useState(false);
  const [at, setAt] = useState({ top: 0, left: 0 });
  // The phone's More sheet opens the panel by event (the bell sits behind
  // a sideways scroll there).
  useEffect(() => {
    const onOpen = () => {
      setAt({ top: 52, left: 8 });
      setOpen(true);
    };
    window.addEventListener("aspen:notices", onOpen);
    return () => window.removeEventListener("aspen:notices", onOpen);
  }, []);
  const nav = useNavigate();

  useEffect(() => {
    if (open) markSeen();
  }, [open, markSeen]);

  return (
    <span className="artifacts-wrap">
      <button
        className={`${rail ? "ri" : "btn ghost sm"} bell${unseen > 0 ? " has-unseen" : ""}`}
        title="Notifications"
        aria-label="notifications"
        onClick={(e) => {
          const r = (e.currentTarget as HTMLButtonElement).getBoundingClientRect();
          // From the rail the panel opens beside the bell; from a top bar,
          // under it.
          setAt(rail ? { top: Math.max(8, r.bottom - 560), left: r.right + 8 } : { top: r.bottom + 4, left: Math.max(8, Math.min(r.left - 380, window.innerWidth - 480)) });
          setOpen((o) => !o);
        }}
      >
        <Icon name="bell" size={rail ? 19 : 16} />
        {unseen > 0 && <span className="bell-count mono">{unseen}</span>}
      </button>
      {open && (
        <PanelFrame
          at={at}
          width={470}
          className="notices-menu"
          title="Notifications"
          extra={
            <button
              type="button"
              className="btn ghost sm"
              onClick={() => {
                setOpen(false);
                nav("/settings/notices");
              }}
              title="Which events notify you, and notices on this device"
            >
              settings
            </button>
          }
          onClose={() => setOpen(false)}
        >
            <div className="notices-list">
              {recent.length === 0 ? (
                <div className="empty" style={{ padding: "18px 12px" }}>
                  <span className="empty-mark">◌</span>
                  no notices yet. A notice appears when an agent finishes a turn, asks you something, or stops.
                </div>
              ) : (
                recent.slice(0, 40).map((n) => (
                  <div
                    className="row notice-row"
                    key={noticeKey(n)}
                    onClick={() => {
                      setOpen(false);
                      if (n.link) nav(n.link);
                    }}
                  >
                    <span className={`toast-glyph mono k-${n.kind}`}>{kindGlyph(n.kind)}</span>
                    <span className="toast-body">
                      <span className="toast-title">{n.title}</span>
                      {n.body && <span className="toast-text">{n.body}</span>}
                    </span>
                    <span className="mono-meta">{relTime(n.ts)}</span>
                  </div>
                ))
              )}
            </div>
        </PanelFrame>
      )}
    </span>
  );
}

function relTime(epochSeconds: number): string {
  const s = Math.max(0, Math.round(serverNow() - epochSeconds));
  return s < 60 ? `${s}s ago` : s < 3600 ? `${Math.floor(s / 60)}m ago` : s < 86400 ? `${Math.floor(s / 3600)}h ago` : `${Math.floor(s / 86400)}d ago`;
}

/** This browser's name to the node it subscribes on: the console
 *  identity when there is one, else an id kept in this browser. */
function consoleName(): string {
  const id = loadIdentity();
  if (id?.node) return id.node;
  try {
    let v = localStorage.getItem(scoped("aspen.console.id"));
    if (!v) {
      v = `browser-${Math.random().toString(36).slice(2, 8)}`;
      localStorage.setItem(scoped("aspen.console.id"), v);
    }
    return v;
  } catch {
    return "browser";
  }
}

const PUSH_KINDS_KEY = "aspen.push.kinds";
const PUSH_DEFAULT = ["question", "permission", "usage_limit", "sign_in", "trust_op", "watch", "project_quiet", "backup", "disk"];
function loadPushKinds(): string[] {
  try {
    const raw = localStorage.getItem(scoped(PUSH_KINDS_KEY));
    return raw ? (JSON.parse(raw) as string[]) : PUSH_DEFAULT;
  } catch {
    return PUSH_DEFAULT;
  }
}

/** Web Push (CONSOLE_APP.md §5): notices as OS notifications with the
 *  console closed, from the node this console talks to. Off by default;
 *  needs-you kinds by default. One browser subscription, on or off per mesh
 *  (pwa.ts): `on` is this mesh's; the subscription itself lives as long as
 *  any mesh uses it. */
export function usePush() {
  const here = useNodeName("");
  const [sub, setSub] = useState<PushSubscription | null>(null);
  const [onHere, setOnHere] = useState<boolean>(pushOnHere);
  const [kinds, setKinds] = useState<string[]>(loadPushKinds);
  const supported = pushSupported();
  useEffect(() => {
    if (supported) pushCurrent().then(setSub).catch(() => setSub(null));
  }, [supported]);
  const on = !!sub && onHere;
  return {
    supported,
    ios: /iPhone|iPad|iPod/.test(navigator.userAgent),
    on,
    elsewhere: pushOnElsewhere(),
    kinds,
    choose: async (next: string[]) => {
      if (sub && on) await api.pushSubscribe(sub.toJSON(), consoleName(), next, await senderKey());
      setKinds(next);
      try {
        localStorage.setItem(scoped(PUSH_KINDS_KEY), JSON.stringify(next));
      } catch {
        /* ignore */
      }
    },
    turn: async (want: boolean) => {
      if (want) {
        setSub(await pushSubscribe(consoleName(), kinds));
        setOnHere(true);
        return `${here} sends them.`;
      }
      await pushUnsubscribe();
      setOnHere(false);
      setSub(await pushCurrent());
      return pushOnElsewhere().length > 0 ? `Off here. Still on in ${pushOnElsewhere().join(", ")}.` : undefined;
    },
    test: async () => {
      if (sub) await api.pushTest(sub.endpoint);
      return "Sent. The push service accepted it.";
    },
  };
}
