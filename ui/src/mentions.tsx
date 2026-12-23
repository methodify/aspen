// Typing `@` in a composer opens a list of everyone you can address, `#` a
// list of channels, `%` the project's work items, and `^` the files in the
// folder of the agent you're writing to. The list sits beside the cursor and filters as
// you type; Enter or Tab inserts the address as the bus expects it, the
// work item's id, or the file's path, and Esc closes it with the text left as typed. It only inserts text: where
// the message goes is up to the composer it's in.

import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type InputHTMLAttributes,
  type KeyboardEvent,
  type TextareaHTMLAttributes,
} from "react";
import { createPortal } from "react-dom";
import { useAppData } from "./App";
import { api, type Board, type WorkItem } from "./api";
import { useProjectId } from "./agentRoutes";
import { projectsOf } from "./boardOps";
import { used } from "./measure";
import {
  fileMention,
  filterMentions,
  mentionAt,
  mentionCandidates,
  relativeTo,
  stillMatching,
  workMentions,
  type MentionCandidate,
  type MentionToken,
} from "./mentionsLib";
import { peopleSoon, type Person } from "./people";

// ------------------------------------------------------------ boards, once

let boardsCache: { at: number; p: Promise<Board[]> } | null = null;
function boardsSoon(): Promise<Board[]> {
  const now = Date.now();
  if (!boardsCache || now - boardsCache.at > 15000) {
    boardsCache = { at: now, p: api.boards().catch(() => [] as Board[]) };
  }
  return boardsCache.p;
}

// ------------------------------------------------------------ work and files

const workCache = new Map<string, { at: number; p: Promise<WorkItem[]> }>();
function workSoon(project: string): Promise<WorkItem[]> {
  const now = Date.now();
  let c = workCache.get(project);
  if (!c || now - c.at > 15000) {
    c = { at: now, p: api.projectWork(project).then((r) => r.items).catch(() => [] as WorkItem[]) };
    workCache.set(project, c);
  }
  return c.p;
}

/** The work items `%` lists: those of the page's project, then those of the
 *  other projects the agent is on. */
function useWork(on: boolean, boards: Board[], project: string | null, agent: string | null): WorkItem[] {
  const ids = useMemo(
    () => [...new Set([...(project ? [project] : []), ...(agent ? projectsOf(boards, agent).map((b) => b.id) : [])])].join("\n"),
    [boards, project, agent],
  );
  const [items, setItems] = useState<{ ids: string; items: WorkItem[] }>({ ids: "", items: [] });
  useEffect(() => {
    if (!on || !ids) return;
    let live = true;
    void Promise.all(ids.split("\n").map(workSoon)).then((l) => live && setItems({ ids, items: l.flat() }));
    return () => {
      live = false;
    };
  }, [on, ids]);
  return items.ids === ids ? items.items : [];
}

/** The files `^` lists in `agent`'s folder: the newest until you type, then
 *  what the node finds. While it looks, the last answer stays, cut to what
 *  still matches. */
function useFiles(agent: string | null, query: string | null): string[] {
  const [found, setFound] = useState<{ agent: string; q: string; files: string[] } | null>(null);
  useEffect(() => {
    if (!agent || query === null) return;
    let live = true;
    const take = (files: string[]) => live && setFound({ agent, q: query, files });
    const t = window.setTimeout(
      () => {
        const looking = query
          ? api.filesFind(agent, query, undefined, 40).then((r) => r.files.map((f) => f.rel))
          : api.filesRecent(agent, 40).then((r) => r.files.flatMap((f) => relativeTo(r.repo, f.path) ?? []));
        void looking.then(take).catch(() => take([]));
      },
      query ? 120 : 0,
    );
    return () => {
      live = false;
      window.clearTimeout(t);
    };
  }, [agent, query]);
  return useMemo(() => {
    if (query === null || found?.agent !== agent) return [];
    return found.q === query ? found.files : stillMatching(found.files, query);
  }, [found, agent, query]);
}

// ------------------------------------------------------------ the caret

/** Where the caret is on screen (viewport coordinates): a mirror of the
 *  field with the text up to the caret, measured. */
function caretRect(el: HTMLTextAreaElement | HTMLInputElement, pos: number): { left: number; top: number; height: number } {
  const r = el.getBoundingClientRect();
  const cs = window.getComputedStyle(el);
  const div = document.createElement("div");
  const props = [
    "boxSizing", "width", "paddingTop", "paddingRight", "paddingBottom", "paddingLeft",
    "borderTopWidth", "borderRightWidth", "borderBottomWidth", "borderLeftWidth",
    "fontFamily", "fontSize", "fontWeight", "fontStyle", "letterSpacing", "lineHeight",
    "textTransform", "wordSpacing", "tabSize",
  ] as const;
  for (const p of props) (div.style as unknown as Record<string, string>)[p] = cs[p];
  div.style.position = "fixed";
  div.style.visibility = "hidden";
  div.style.left = `${r.left}px`;
  div.style.top = `${r.top}px`;
  div.style.whiteSpace = el.tagName === "INPUT" ? "pre" : "pre-wrap";
  div.style.overflowWrap = "break-word";
  div.style.overflow = "hidden";
  div.textContent = el.value.slice(0, pos);
  const mark = document.createElement("span");
  mark.textContent = "​";
  div.appendChild(mark);
  document.body.appendChild(div);
  const m = mark.getBoundingClientRect();
  document.body.removeChild(div);
  const lh = parseFloat(cs.lineHeight) || parseFloat(cs.fontSize) * 1.3 || 16;
  return {
    left: Math.min(Math.max(m.left - el.scrollLeft, r.left), r.right),
    top: Math.min(Math.max(m.top - el.scrollTop, r.top), r.bottom - lh),
    height: lh,
  };
}

/** Set a controlled field's value the way typing does, so the owner's
 *  onChange sees it. */
function setFieldValue(el: HTMLTextAreaElement | HTMLInputElement, v: string) {
  const proto = el.tagName === "INPUT" ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")?.set?.call(el, v);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

// ------------------------------------------------------------ the field

type Common = {
  /** The project whose members come first; defaults to the page's. */
  project?: string | null;
  /** The agent the text goes to: `^` lists the files in its folder, and `%`
   *  the work of its projects too. */
  agent?: string | null;
};
type TextareaProps = Common & TextareaHTMLAttributes<HTMLTextAreaElement> & { as?: "textarea" };
type InputProps = Common & InputHTMLAttributes<HTMLInputElement> & { as: "input" };

/** A textarea (or, with `as="input"`, an input) that completes `@`, `#`,
 *  `%` and `^`.
 *  A drop-in: the owner's value, onChange and onKeyDown work as before;
 *  onKeyDown sees a key only when the list didn't use it. */
export const MentionField = forwardRef<HTMLTextAreaElement | HTMLInputElement, TextareaProps | InputProps>(function MentionField(props, ref) {
  const { project, agent = null, as, onKeyDown, onBlur, onSelect, ...rest } = props as Omit<TextareaProps, "as"> & { as?: "textarea" | "input" };
  const inner = useRef<HTMLTextAreaElement | HTMLInputElement | null>(null);
  useImperativeHandle(ref, () => inner.current as HTMLTextAreaElement);
  const routeProject = useProjectId();
  const projectId = project === undefined ? routeProject : project;
  const { agents } = useAppData();
  const [boards, setBoards] = useState<Board[]>([]);
  const [tok, setTok] = useState<MentionToken | null>(null);
  const [idx, setIdx] = useState(0);
  // Esc closes the list for the token at this position until the caret
  // leaves it.
  const [dismissed, setDismissed] = useState<number | null>(null);
  const [pos, setPos] = useState<{ left: number; top: number; height: number } | null>(null);

  const recompute = useCallback(() => {
    const el = inner.current;
    if (!el) return;
    const caret = el.selectionStart ?? el.value.length;
    const t = el.selectionStart === el.selectionEnd ? mentionAt(el.value, caret) : null;
    setTok((old) => (old?.start === t?.start && old?.query === t?.query && old?.sigil === t?.sigil ? old : t));
    // From the state as it is now: the key that closed the list can bring a
    // selection event with it, which must not open the list again.
    setDismissed((d) => (t && t.start === d ? d : null));
  }, []);

  // Value changes from typing or from the owner.
  const value = (rest as { value?: unknown }).value;
  useEffect(() => {
    if (document.activeElement === inner.current) recompute();
  }, [value, recompute]);

  const [people, setPeople] = useState<Person[]>([]);
  useEffect(() => {
    if (tok) {
      void boardsSoon().then(setBoards);
      void peopleSoon().then(setPeople);
    }
  }, [tok !== null]); // eslint-disable-line react-hooks/exhaustive-deps

  const all = useMemo(() => mentionCandidates(agents, boards, projectId ?? null, people), [agents, boards, projectId, people]);
  const shown = tok && tok.start !== dismissed ? tok : null;
  const work = useWork(shown?.sigil === "%", boards, projectId ?? null, agent);
  const files = useFiles(agent, shown?.sigil === "^" ? shown.query : null);
  const matches = useMemo(
    () => {
      if (!shown) return [];
      if (shown.sigil === "%") return workMentions(work, shown.query);
      if (shown.sigil === "^") return files.map(fileMention);
      return filterMentions(all, shown);
    },
    [all, work, files, shown],
  );
  const open = matches.length > 0;

  useEffect(() => setIdx(0), [tok?.start, tok?.query, files]);

  useLayoutEffect(() => {
    const el = inner.current;
    if (!open || !el || !tok) {
      setPos(null);
      return;
    }
    setPos(caretRect(el, tok.start));
  }, [open, tok, value]);

  function pick(c: MentionCandidate | undefined) {
    const el = inner.current;
    if (!c || !el || !tok) return;
    used(c.sigil === "%" ? "mention_work" : c.sigil === "^" ? "mention_file" : "mention_name");
    const caret = el.selectionStart ?? el.value.length;
    const after = el.value.slice(caret);
    const ins = `${c.insert ?? c.sigil + c.address}${after.startsWith(" ") ? "" : " "}`;
    const next = el.value.slice(0, tok.start) + ins + after;
    setFieldValue(el, next);
    const at = tok.start + ins.length + (after.startsWith(" ") ? 1 : 0);
    requestAnimationFrame(() => {
      el.focus();
      el.setSelectionRange(at, at);
    });
    setTok(null);
  }

  function keyDown(e: KeyboardEvent<HTMLTextAreaElement & HTMLInputElement>) {
    if (open && !e.nativeEvent.isComposing) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const n = matches.length;
        setIdx((i) => (i + (e.key === "ArrowDown" ? 1 : n - 1)) % n);
        return;
      }
      if ((e.key === "Enter" && !e.shiftKey && !e.altKey) || e.key === "Tab") {
        e.preventDefault();
        e.stopPropagation();
        pick(matches[idx]);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setDismissed(tok?.start ?? null);
        return;
      }
    }
    (onKeyDown as ((e: KeyboardEvent<HTMLTextAreaElement & HTMLInputElement>) => void) | undefined)?.(e);
  }

  const shared = {
    ...rest,
    ref: (el: HTMLTextAreaElement | HTMLInputElement | null) => {
      inner.current = el;
    },
    onKeyDown: keyDown,
    onSelect: (e: React.SyntheticEvent<HTMLTextAreaElement & HTMLInputElement>) => {
      recompute();
      (onSelect as ((e: React.SyntheticEvent<HTMLTextAreaElement & HTMLInputElement>) => void) | undefined)?.(e);
    },
    onBlur: (e: React.FocusEvent<HTMLTextAreaElement & HTMLInputElement>) => {
      setTok(null);
      (onBlur as ((e: React.FocusEvent<HTMLTextAreaElement & HTMLInputElement>) => void) | undefined)?.(e);
    },
    "aria-autocomplete": "list" as const,
    "aria-expanded": open,
  };

  return (
    <>
      {as === "input" ? (
        <input {...(shared as unknown as InputHTMLAttributes<HTMLInputElement>)} />
      ) : (
        <textarea {...(shared as unknown as TextareaHTMLAttributes<HTMLTextAreaElement>)} />
      )}
      {open && pos && createPortal(<MentionList matches={matches} idx={idx} setIdx={setIdx} pick={pick} pos={pos} />, document.body)}
    </>
  );
});

function MentionList({
  matches,
  idx,
  setIdx,
  pick,
  pos,
}: {
  matches: MentionCandidate[];
  idx: number;
  setIdx: (i: number) => void;
  pick: (c: MentionCandidate) => void;
  pos: { left: number; top: number; height: number };
}) {
  const box = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<{ left: number; top: number }>({ left: pos.left, top: pos.top + pos.height });
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const left = Math.max(8, Math.min(pos.left, vw - w - 8));
    // Below the line when it fits, else above it (a composer at the
    // bottom of the screen).
    const below = pos.top + pos.height + 4;
    const top = below + h <= vh - 8 ? below : Math.max(8, pos.top - h - 4);
    setPlace({ left, top });
  }, [pos, matches.length]);
  return (
    <div ref={box} className={matches[0]?.kind === "work" || matches[0]?.kind === "file" ? "mention-pop wide" : "mention-pop"} role="listbox" aria-label={matches[0]?.kind === "work" ? "work items" : matches[0]?.kind === "file" ? "files" : "addresses"} style={{ left: place.left, top: place.top }}>
      {matches.map((c, i) => (
        <div
          key={`${c.sigil}${c.address}`}
          role="option"
          aria-selected={i === idx}
          className={i === idx ? "mention-item sel" : "mention-item"}
          ref={(el) => {
            if (el && i === idx) el.scrollIntoView({ block: "nearest" });
          }}
          onMouseDown={(e) => {
            e.preventDefault();
            pick(c);
          }}
          onMouseEnter={() => setIdx(i)}
        >
          {c.kind === "work" || c.kind === "file" ? (
            <>
              <span className="mono mention-name" title={c.address}>{c.kind === "file" ? c.address.slice(c.address.lastIndexOf("/") + 1) : c.address}</span>
              <span className={c.kind === "file" ? "mention-text mono-meta" : "mention-text"} title={c.where}>{c.where}</span>
              {c.state && <span className={c.live ? "mention-kind mono-meta on" : "mention-kind mono-meta"}>{c.state}</span>}
            </>
          ) : (
            <>
              {c.kind === "agent" ? (
                <span className={c.live ? "mention-dot on" : "mention-dot"} title={c.live ? "running" : "stopped"} aria-label={c.live ? "running" : "stopped"} />
              ) : (
                <span className="mention-dot none" aria-hidden />
              )}
              <span className="mono mention-name">
                {c.sigil}
                {c.address}
              </span>
              <span className="mention-kind mono-meta">{c.kind}</span>
              <span className="mention-where">{c.where}</span>
            </>
          )}
        </div>
      ))}
      <div className="mention-foot mono-meta">↑↓ move · Enter or Tab insert · Esc close</div>
    </div>
  );
}
