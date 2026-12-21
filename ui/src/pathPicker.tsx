// A path on a node (PROPOSALS-2026-10-U §U-1): browse its directories and
// pick a file or a folder. Names only — nothing here opens a file.
import { useEffect, useState } from "react";
import { api, type FsList } from "./api";
import { useNodeName } from "./nodeName";
import { relTime } from "./components";
import { fmtBytes } from "./pages/sessionExtras";
import "./pages/board.css";

export function PathPicker({
  node,
  mode,
  ext,
  start,
  title,
  onPick,
  onClose,
}: {
  /** The node, as the mesh names it; undefined for the console's own. */
  node?: string;
  /** A file (a click picks it) or a folder (the one shown is picked). */
  mode: "file" | "dir";
  /** Files with this ending come first; others are dimmed (file mode). */
  ext?: string;
  /** Where to open (a path the operator typed), else the starting points. */
  start?: string;
  title?: string;
  onPick: (path: string) => void;
  onClose: () => void;
}) {
  const where = useNodeName(node);
  const [list, setList] = useState<FsList | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [q, setQ] = useState("");
  const [hidden, setHidden] = useState(false);
  // A new folder in the one shown (PROPOSALS-2026-11-B §B-1).
  const [naming, setNaming] = useState<string | null>(null);
  const mkdir = () => {
    const name = (naming ?? "").trim();
    if (!name || !list?.dir) return;
    api
      .fsMkdir(node, list.dir, name)
      .then((r) => {
        setNaming(null);
        open(r.path);
      })
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)));
  };
  const open = (dir?: string | null) => {
    setErr(null);
    setQ("");
    api
      .fsList(node, dir ?? null)
      .then(setList)
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)));
  };
  useEffect(() => {
    open(start?.trim() || null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [node]);
  useEffect(() => {
    const k = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [onClose]);
  const sep = list?.sep ?? "/";
  const join = (dir: string, name: string) => (dir.endsWith(sep) ? `${dir}${name}` : `${dir}${sep}${name}`);
  const matches = (name: string) => !q || name.toLowerCase().includes(q.toLowerCase());
  const wanted = (name: string) => !ext || name.endsWith(ext);
  const entries = (list?.entries ?? [])
    .filter((e) => (hidden || !e.hidden) && matches(e.name))
    .sort((a, b) => Number(b.is_dir) - Number(a.is_dir) || Number(wanted(b.name)) - Number(wanted(a.name)));
  return (
    <div className="trust-backdrop" onClick={onClose} role="presentation">
      <div className="trust-panel picker path-picker" role="dialog" aria-label={title ?? "choose a path"} onClick={(e) => e.stopPropagation()}>
        <div className="trust-head">
          <span className="label">{title ?? (mode === "dir" ? "Choose a folder" : "Choose a file")}</span>
          <span className="mono-meta">on {where} · shows names only and opens no file</span>
          <span style={{ flex: 1 }} />
          <button className="btn ghost sm" onClick={onClose}>esc</button>
        </div>
        <div className="path-starts">
          {(list?.starts ?? []).map((s) => (
            <button key={s.path} type="button" className="btn ghost sm mono" title={s.path} onClick={() => open(s.path)}>
              {s.label}
            </button>
          ))}
        </div>
        {list?.dir && (
          <div className="path-here">
            {list.parent && list.parent !== list.dir && (
              <button type="button" className="btn ghost sm" onClick={() => open(list.parent)} title="up one folder">↑</button>
            )}
            <span className="mono path-dir" title={list.dir}>{list.dir}</span>
            <span style={{ flex: 1 }} />
            {mode === "dir" && naming === null && (
              <button type="button" className="btn ghost sm" onClick={() => setNaming("")} title="make a folder here and open it">new folder…</button>
            )}
            {mode === "dir" && (
              <button type="button" className="btn primary sm" onClick={() => onPick(list.dir!)}>use this folder</button>
            )}
          </div>
        )}
        {naming !== null && (
          <form
            className="path-tools"
            onSubmit={(e) => {
              e.preventDefault();
              mkdir();
            }}
          >
            <input className="picker-search mono" placeholder="folder name" value={naming} onChange={(e) => setNaming(e.target.value)} autoFocus aria-label="new folder name" />
            <button type="submit" className="btn primary sm" disabled={!naming.trim()}>make folder</button>
            <button type="button" className="btn ghost sm" onClick={() => setNaming(null)}>cancel</button>
          </form>
        )}
        {err && <div className="error-text mono-meta" style={{ padding: "4px 12px" }}>{err}</div>}
        {list?.dir && (
          <div className="path-tools">
            <input className="picker-search" placeholder="filter" value={q} onChange={(e) => setQ(e.target.value)} autoFocus />
            <label className="mono-meta"><input type="checkbox" checked={hidden} onChange={(e) => setHidden(e.target.checked)} /> dotfiles</label>
          </div>
        )}
        <div className="picker-list">
          {!list && !err && <div className="dim" style={{ padding: 8 }}>loading…</div>}
          {list && !list.dir && <div className="dim" style={{ padding: 8 }}>start from one of the places above</div>}
          {list?.dir &&
            entries.map((e) => {
              const path = join(list.dir!, e.name);
              const pickable = e.is_dir || mode === "file";
              return (
                <button
                  key={e.name}
                  type="button"
                  className={`picker-row${!e.is_dir && mode === "dir" ? " dim" : ""}${!e.is_dir && ext && !wanted(e.name) ? " dim" : ""}`}
                  disabled={!pickable}
                  onClick={() => (e.is_dir ? open(path) : onPick(path))}
                  title={e.is_dir ? "open" : mode === "file" ? "choose this file" : undefined}
                >
                  <span className="mono">{e.is_dir ? "▸" : " "}</span>
                  <span className="mono">{e.name}{e.is_dir ? sep : ""}</span>
                  <span style={{ flex: 1 }} />
                  {e.size != null && <span className="mono-meta">{fmtBytes(e.size)}</span>}
                  {e.mtime != null && <span className="mono-meta">{relTime(e.mtime)}</span>}
                </button>
              );
            })}
          {list?.dir && entries.length === 0 && <div className="dim" style={{ padding: 8 }}>{q ? "nothing matches" : "empty"}</div>}
          {list?.truncated && <div className="mono-meta" style={{ padding: 8 }}>showing the first 2,000 entries. To see others, type a filter.</div>}
        </div>
      </div>
    </div>
  );
}
