/* A project's Files tab (PROPOSALS-2026-12-E): a column of places — the
 * pins, the project's own files, and every repo the members work in —
 * beside what the place holds. Repo files open read-only through a member
 * of that repo, by the agent file API, so nothing here serves more than
 * the agent's own Files page does. */
import { IGNORED_WHY, ignoredFolder, isDotfile, notInGit } from "../notInGit";
import { useCallback, useEffect, useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router-dom";
import { useAgentBase } from "../agentRoutes";
import { api, type Agent, type Board, type FileEntry, type FileListing, type ProjectPin } from "../api";
import { useAppData } from "../App";
import { boardStatus, useBoards, projectStatus } from "../boardStatus";
import { relTime } from "../components";
import { hasModes, isExternal, isMedia, kindOf, MarkdownBody, Numbered, pageBlob, prettyJson, type FileKind } from "../fileBody";
import { GoToFile } from "../goToFile";
import { viewHref } from "../pathLinks";
import { FilesView } from "./projectViews";
import { fmtBytes } from "./sessionExtras";
import { AgentPlayer } from "../mediaPlayer";
import { DownloadButton, TEXT_MAX, tooLarge, VIEW_MAX } from "../fileDownload";
import { baseName, joinPath, normPath, relOf, resolveRel } from "../repoPaths";
import "./files.css";

function who(by: string): string {
  return by === "operator" || !by ? "you" : `@${by.split("@")[0]}`;
}

/** One repo the members work in, on its node. */
interface RepoPlace {
  key: string;
  node: string;
  root: string;
  name: string;
  members: Agent[];
}

type Place = "pinned" | "project" | `repo:${string}`;

interface Saved {
  place?: Place;
  dirs?: Record<string, string>;
}

const SEEN_KEY = "aspen.pinSeen";
function seenMap(): Record<string, number> {
  try {
    return JSON.parse(localStorage.getItem(SEEN_KEY) ?? "{}") as Record<string, number>;
  } catch {
    return {};
  }
}
function markSeen(id: string, mtime: number | null | undefined) {
  if (!mtime) return;
  const m = seenMap();
  m[id] = mtime;
  try {
    localStorage.setItem(SEEN_KEY, JSON.stringify(m));
  } catch {
    /* private mode: no dots */
  }
}

/** The repos of a project's members, each with the members that work in
 *  it, found from each member's file space. */
function useRepos(members: Agent[]): { repos: RepoPlace[]; loading: boolean } {
  const [roots, setRoots] = useState<Record<string, string | null>>({});
  const names = members.map((m) => m.name).join("\n");
  useEffect(() => {
    let stop = false;
    for (const name of names.split("\n").filter(Boolean)) {
      if (name in roots) continue;
      api
        .files(name)
        .then((l) => !stop && setRoots((r) => ({ ...r, [name]: l.roots?.find((x) => x.label === "repo")?.path ?? null })))
        .catch(() => !stop && setRoots((r) => ({ ...r, [name]: null })));
    }
    return () => {
      stop = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [names]);
  const repos = useMemo(() => {
    const by = new Map<string, RepoPlace>();
    for (const m of members) {
      const root = roots[m.name];
      if (!root) continue;
      const key = `${m.node}|${normPath(root)}`;
      const cur = by.get(key);
      if (cur) cur.members.push(m);
      else by.set(key, { key, node: m.node, root, name: m.name.split("@")[1] ?? baseName(root), members: [m] });
    }
    return [...by.values()].sort((a, b) => a.name.localeCompare(b.name) || a.node.localeCompare(b.node));
  }, [members, roots]);
  return { repos, loading: members.some((m) => !(m.name in roots)) };
}

/** The member to open a repo's files through: a running one first. */
function viaOf(r: RepoPlace): string {
  return (r.members.find((m) => m.live) ?? r.members[0]).name;
}

export function ProjectFilesTab({ board, readOnly }: { board: Board; readOnly: boolean }) {
  const { agents } = useAppData();
  const members = useMemo(() => boardStatus(board, agents, new Set()).members, [board, agents]);
  const { repos, loading } = useRepos(members);
  const [pins, setPins] = useState<ProjectPin[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const storeKey = `aspen.projectFiles.${board.id}`;
  const [saved, setSaved] = useState<Saved>(() => {
    try {
      return JSON.parse(localStorage.getItem(storeKey) ?? "{}") as Saved;
    } catch {
      return {};
    }
  });
  const save = (s: Saved) => {
    setSaved(s);
    try {
      localStorage.setItem(storeKey, JSON.stringify(s));
    } catch {
      /* not kept */
    }
  };
  const loadPins = useCallback(
    () =>
      api
        .projectPins(board.id)
        .then((r) => (setPins(r.pins), setErr(null)))
        .catch((e) => setErr(e instanceof Error ? e.message : String(e))),
    [board.id],
  );
  useEffect(() => {
    void loadPins();
    const t = window.setInterval(() => void loadPins(), 30_000);
    return () => window.clearInterval(t);
  }, [loadPins]);

  // A link to one of the project's own files (`?file=`) shows them.
  const [params] = useSearchParams();
  const place: Place = params.get("file") ? "project" : (saved.place ?? (pins && pins.length > 0 ? "pinned" : "project"));
  const repo = place.startsWith("repo:") ? repos.find((r) => `repo:${r.key}` === place) : undefined;
  const go = (p: Place, dir?: string) => {
    const dirs = { ...(saved.dirs ?? {}) };
    if (dir !== undefined && p.startsWith("repo:")) dirs[p.slice(5)] = dir;
    save({ place: p, dirs });
  };

  const pinFor = (node: string, abs: string) => (pins ?? []).find((p) => p.node === node && p.abs && normPath(p.abs) === normPath(abs));
  const togglePin = async (r: RepoPlace, abs: string) => {
    const cur = pinFor(r.node, abs);
    try {
      if (cur) await api.projectPinRemove(board.id, cur.id);
      else await api.projectPinAdd(board.id, viaOf(r), abs);
      await loadPins();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <div className="pfiles">
      <nav className="pfiles-places" aria-label="places">
        <button type="button" className={`pfiles-place${place === "pinned" ? " on" : ""}`} onClick={() => go("pinned")}>
          <span className="pfiles-ico">★</span>
          <span>Pinned</span>
          <span className="mono-meta">{pins?.length ?? ""}</span>
        </button>
        <button type="button" className={`pfiles-place${place === "project" ? " on" : ""}`} onClick={() => go("project")}>
          <span className="pfiles-ico">▣</span>
          <span>Project</span>
        </button>
        <div className="label pfiles-group">repositories</div>
        {repos.map((r) => (
          <button key={r.key} type="button" className={`pfiles-place pfiles-repo${place === `repo:${r.key}` ? " on" : ""}`} onClick={() => go(`repo:${r.key}`)} title={`${r.root} on ${r.node}`}>
            <span className="pfiles-ico">⎇</span>
            <span className="pfiles-repo-name">{r.name}</span>
            <span className="mono-meta pfiles-repo-sub">
              {r.node} · {r.members.map((m) => `@${m.name.split("@")[0]}`).join(", ")}
            </span>
          </button>
        ))}
        {loading && <div className="mono-meta pfiles-group">finding repos…</div>}
        {!loading && repos.length === 0 && <div className="mono-meta pfiles-group">No member's repo can be shown.</div>}
      </nav>
      <div className="pfiles-main">
        {err && <div className="error-text mono-meta">{err}</div>}
        {place === "project" && <FilesView board={board} readOnly={readOnly} />}
        {place === "pinned" && (
          <PinnedPlace
            board={board}
            pins={pins}
            repos={repos}
            readOnly={readOnly}
            onChange={() => void loadPins()}
            onOpenDir={(p) => {
              const r = repos.find((x) => x.node === p.node && relOf(x.root, p.abs ?? "") !== null);
              if (r && p.abs) go(`repo:${r.key}`, p.abs);
              else setErr(`No member of the project works in ${p.repo_name} on ${p.node} now.`);
            }}
          />
        )}
        {repo && (
          <RepoView
            key={repo.key}
            board={board}
            repo={repo}
            dir={saved.dirs?.[repo.key] ?? repo.root}
            onDir={(d) => go(`repo:${repo.key}`, d)}
            readOnly={readOnly}
            isPinned={(abs) => !!pinFor(repo.node, abs)}
            onTogglePin={(abs) => void togglePin(repo, abs)}
          />
        )}
        {place.startsWith("repo:") && !repo && <div className="empty">{loading ? "loading…" : "That repo is no longer one of the members' repos."}</div>}
      </div>
    </div>
  );
}

const STATE_TEXT: Record<string, string> = {
  missing: "missing",
  away: "node away",
  refused: "not served",
  no_member: "no agent of this repo",
};

function PinnedPlace({
  board,
  pins,
  repos,
  readOnly,
  onChange,
  onOpenDir,
}: {
  board: Board;
  pins: ProjectPin[] | null;
  repos: RepoPlace[];
  readOnly: boolean;
  onChange: () => void;
  onOpenDir: (p: ProjectPin) => void;
}) {
  // The pin open, and the file shown: a link inside it opens in its place.
  const [open, setOpen] = useState<{ id: string; path: string } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [seen, setSeen] = useState(seenMap);
  if (!pins) return <div className="dim">loading…</div>;
  return (
    <div className="pfiles-pinned">
      <div className="project-text-head">
        <span className="label">pinned</span>
        <span className="mono-meta">files and folders in the members' repos</span>
      </div>
      {err && <div className="error-text mono-meta">{err}</div>}
      {pins.length === 0 && (
        <div className="empty">
          Nothing pinned yet. To pin a file or folder, open a repo on the left and select ☆ beside it. Agents can pin files in their own repos too.
        </div>
      )}
      {pins.map((p) => {
        const isOpen = open?.id === p.id;
        const changed = !!p.mtime && seen[p.id] !== undefined && p.mtime > seen[p.id];
        const title = p.label || (p.path ? baseName(p.path) : p.repo_name);
        const repo = repos.find((r) => r.node === p.node && relOf(r.root, p.repo) === "");
        return (
          <div key={p.id} className={`project-file${isOpen ? " open" : ""}`}>
            <div className="project-file-row">
              <span className="pfiles-star" aria-hidden>
                ★
              </span>
              <button
                type="button"
                className="link mono project-file-path"
                onClick={() => {
                  if (p.state !== "ok") return setErr(`${title}: ${p.error ?? STATE_TEXT[p.state ?? ""] ?? "can't open it now"}`);
                  if (p.kind === "dir") return onOpenDir(p);
                  setOpen(isOpen || !p.abs ? null : { id: p.id, path: p.abs });
                  markSeen(p.id, p.mtime);
                  setSeen(seenMap());
                }}
                title={p.abs}
              >
                {title}
                {p.kind === "dir" ? "/" : ""}
              </button>
              {changed && <span className="pfiles-dot" title="Changed since you last opened it here." />}
              {p.label && <span className="mono-meta">{p.path}</span>}
              <span className="mono-meta" title={p.repo}>
                {p.label ? "" : p.path.includes("/") ? `${p.path.slice(0, p.path.lastIndexOf("/"))} · ` : ""}
                {p.repo_name} on {p.node}
              </span>
              {p.state && p.state !== "ok" && (
                <span className="chip mono" title={p.error ?? ""}>
                  {STATE_TEXT[p.state] ?? p.state}
                </span>
              )}
              {p.kind === "file" && p.size != null && <span className="mono-meta">{fmtBytes(p.size)}</span>}
              {p.mtime && (
                <span className="mono-meta" title={new Date(p.mtime * 1000).toLocaleString()}>
                  {relTime(p.mtime)} ago
                </span>
              )}
              <span className="mono-meta" title={new Date(p.at * 1000).toLocaleString()}>
                pinned by {who(p.by)}
              </span>
              <span style={{ flex: 1 }} />
              {!readOnly && (
                <button type="button" className="btn ghost sm" onClick={() => void api.projectPinRemove(board.id, p.id).then(onChange).catch((e) => setErr(String(e)))}>
                  unpin
                </button>
              )}
            </div>
            {isOpen && p.via && open && (
              <FileOpen
                board={board}
                via={p.via}
                path={open.path}
                root={repo?.root ?? p.repo}
                readOnly={readOnly}
                pinned={open.path === p.abs}
                onTogglePin={() => (open.path === p.abs ? void api.projectPinRemove(board.id, p.id).then(onChange) : void api.projectPinAdd(board.id, p.via!, open.path).then(onChange))}
                onOpenPath={(abs) => setOpen({ id: p.id, path: abs })}
                onClose={open.path !== p.abs ? () => setOpen({ id: p.id, path: p.abs! }) : undefined}
              />
            )}
          </div>
        );
      })}
    </div>
  );
}

type SortKey = "name" | "mtime" | "size";

function RepoView({
  board,
  repo,
  dir,
  onDir,
  readOnly,
  isPinned,
  onTogglePin,
}: {
  board: Board;
  repo: RepoPlace;
  dir: string;
  onDir: (d: string) => void;
  readOnly: boolean;
  isPinned: (abs: string) => boolean;
  onTogglePin: (abs: string) => void;
}) {
  const via = viaOf(repo);
  const viaBase = useAgentBase(via);
  const [listing, setListing] = useState<FileListing | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [q, setQ] = useState("");
  const [hidden, setHidden] = useState(false);
  const [sort, setSort] = useState<{ key: SortKey; desc: boolean }>({ key: "name", desc: false });
  const [file, setFile] = useState<string | null>(null);
  useEffect(() => {
    setListing(null);
    setErr(null);
    setQ("");
    api
      .files(via, dir)
      .then(setListing)
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)));
  }, [via, dir]);
  const entries = useMemo(() => {
    const list = (listing?.entries ?? []).filter((e) => (hidden || !isDotfile(e)) && (!q || e.name.toLowerCase().includes(q.toLowerCase())));
    const by = (a: FileEntry, b: FileEntry) => {
      const k = sort.key;
      const v = k === "name" ? a.name.toLowerCase().localeCompare(b.name.toLowerCase()) : ((a[k] ?? 0) as number) - ((b[k] ?? 0) as number);
      return sort.desc ? -v : v;
    };
    return list.slice().sort((a, b) => Number(b.is_dir) - Number(a.is_dir) || by(a, b));
  }, [listing, hidden, q, sort]);
  const hiddenCount = (listing?.entries ?? []).filter(isDotfile).length;
  const inIgnored = ignoredFolder(listing?.entries);
  const shown = listing?.dir ?? dir;
  const rel = relOf(repo.root, shown) ?? "";
  const crumbs = [{ label: repo.name, path: repo.root }];
  let acc = repo.root;
  for (const seg of rel.split("/").filter(Boolean)) {
    acc = joinPath(acc, seg);
    crumbs.push({ label: seg, path: acc });
  }
  const head = (key: SortKey, label: string) => (
    <button type="button" className={`fl-sort${sort.key === key ? " on" : ""}`} onClick={() => setSort((s) => ({ key, desc: s.key === key ? !s.desc : key !== "name" }))}>
      {label}
      {sort.key === key ? (sort.desc ? " ↓" : " ↑") : ""}
    </button>
  );
  const star = (abs: string, label: string) =>
    readOnly ? (
      isPinned(abs) ? <span className="pfiles-star">★</span> : <span />
    ) : (
      <button type="button" className={`pfiles-pin${isPinned(abs) ? " on" : ""}`} onClick={() => onTogglePin(abs)} title={isPinned(abs) ? `unpin ${label}` : `pin ${label} to the project`} aria-label={isPinned(abs) ? "unpin" : "pin"}>
        {isPinned(abs) ? "★" : "☆"}
      </button>
    );
  return (
    <div className="pfiles-repo-view">
      <div className="project-text-head">
        <span className="label">{repo.name}</span>
        <span className="mono-meta">
          on {repo.node} · {repo.members.map((m) => `@${m.name.split("@")[0]}`).join(", ")} · read-only
        </span>
        <span style={{ flex: 1 }} />
        <GoToFile agent={via} root={repo.root} onPick={(f) => setFile(f.path)} />
        <Link className="btn ghost sm" to={`${viaBase}/files?dir=${encodeURIComponent(shown)}`} title="Open this folder on the agent's Files page.">
          open in Files
        </Link>
      </div>
      {file && (
        <div className="project-file open">
          <FileOpen
            board={board}
            via={via}
            path={file}
            root={repo.root}
            readOnly={readOnly}
            pinned={isPinned(file)}
            onTogglePin={() => onTogglePin(file)}
            onOpenPath={setFile}
            onClose={() => setFile(null)}
          />
        </div>
      )}
      <div className="fl-bar">
        <span className="fl-crumbs mono">
          {crumbs.map((c, i) => (
            <span key={c.path}>
              {i > 0 && <span className="dim"> / </span>}
              {i === crumbs.length - 1 ? (
                <b>{c.label}</b>
              ) : (
                <button type="button" className="linklike" onClick={() => onDir(c.path)}>
                  {c.label}
                </button>
              )}
            </span>
          ))}
          {inIgnored && <span className="mono-meta fl-nogit" title={IGNORED_WHY}>not in git</span>}
          {rel && <span className="pfiles-crumb-pin">{star(shown, "this folder")}</span>}
        </span>
        <span style={{ flex: 1 }} />
        <input className="fl-filter" type="search" placeholder="filter" value={q} onChange={(e) => setQ(e.target.value)} spellCheck={false} />
        {hiddenCount > 0 && (
          <label className="mono-meta fl-check">
            <input type="checkbox" checked={hidden} onChange={(e) => setHidden(e.target.checked)} /> hidden ({hiddenCount})
          </label>
        )}
      </div>
      {err && <div className="error-text mono-meta">{err}</div>}
      {!listing && !err && <div className="dim">loading…</div>}
      {listing && (
        <div className="fl-list pfiles-list" role="table">
          <div className="fl-row fl-headrow" role="row">
            <span />
            {head("name", "name")}
            {head("size", "size")}
            {head("mtime", "modified")}
          </div>
          {rel && (
            <div className="fl-row" role="row">
              <span />
              <button type="button" className="linklike fl-name" onClick={() => onDir(listing.parent ?? repo.root)}>
                ..
              </button>
              <span />
              <span />
            </div>
          )}
          {entries.map((e) => {
            const full = joinPath(listing.dir ?? dir, e.name);
            return (
              <div key={e.name} className={`fl-row${isDotfile(e) || (notInGit(e) && !inIgnored) ? " hidden" : ""}${e.served ? "" : " unserved"}${file === full ? " on" : ""}`} role="row">
                {e.served ? star(full, e.name) : <span />}
                {!e.served ? (
                  <span className="fl-name dim" title="A link to something outside this agent's files. Aspen doesn't show it.">
                    {e.name}
                    {e.is_dir ? "/" : ""} ↗
                  </span>
                ) : e.is_dir ? (
                  <button type="button" className="linklike fl-name" onClick={() => onDir(full)}>
                    {e.name}/{notInGit(e) && !inIgnored && <span className="mono-meta fl-nogit" title={IGNORED_WHY}>not in git</span>}
                  </button>
                ) : (
                  <button type="button" className="linklike fl-name" onClick={() => setFile(full)}>
                    {e.name}{notInGit(e) && !inIgnored && <span className="mono-meta fl-nogit" title={IGNORED_WHY}>not in git</span>}
                  </button>
                )}
                <span className="mono-meta fl-size">{e.is_dir ? "" : fmtBytes(e.size ?? 0)}</span>
                <span className="mono-meta fl-time" title={e.mtime ? new Date(e.mtime * 1000).toLocaleString() : ""}>
                  {e.mtime ? `${relTime(e.mtime)} ago` : ""}
                </span>
              </div>
            );
          })}
          {entries.length === 0 && <div className="dim fl-empty">{q ? "nothing here matches" : "empty"}</div>}
          {listing.truncated && <div className="mono-meta dim fl-empty">Showing the first 2,000 entries. To find another, use go to file.</div>}
        </div>
      )}
    </div>
  );
}

/** An image a markdown file refers to, from the same agent's files. */
function AgentImg({ via, path, alt }: { via: string; path: string; alt: string }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    let u: string | null = null;
    let stop = false;
    api
      .fileBlob(via, path)
      .then((b) => {
        if (stop) return;
        u = URL.createObjectURL(b);
        setUrl(u);
      })
      .catch(() => undefined);
    return () => {
      stop = true;
      if (u) URL.revokeObjectURL(u);
    };
  }, [via, path]);
  return url ? <img src={url} alt={alt} /> : <span className="mono-meta">[{alt || baseName(path)}]</span>;
}

/** A repo file, open in place: rendered by the shared renderer, with pin,
 *  copy to project, open in the viewer, and download. */
function FileOpen({
  board,
  via,
  path,
  root,
  readOnly,
  pinned,
  onTogglePin,
  onOpenPath,
  onClose,
}: {
  board: Board;
  via: string;
  path: string;
  root: string;
  readOnly: boolean;
  pinned: boolean;
  onTogglePin: () => void;
  onOpenPath: (abs: string) => void;
  onClose?: () => void;
}) {
  const [size, setSize] = useState<number | null>(null);
  const [copying, setCopying] = useState(false);
  // The file's bytes, once a preview has them, so a copy needn't fetch again.
  const [blob, setBlob] = useState<Blob | null>(null);
  const [text, setText] = useState<string | null>(null);
  const [blobUrl, setBlobUrl] = useState<string | null>(null);
  const [kind, setKind] = useState<FileKind | null>(null);
  const [err, setErr] = useState<string | null>(null);
  // Why there is no preview, when that is not a failure.
  const [why, setWhy] = useState<string | null>(null);
  const [mode, setMode] = useState<"rendered" | "source">("rendered");
  const [copy, setCopy] = useState<{ name: string; replaces: boolean } | null>(null);
  const [note, setNote] = useState<string | null>(null);
  useEffect(() => {
    let url: string | null = null;
    let stop = false;
    setText(null);
    setBlobUrl(null);
    setKind(null);
    setErr(null);
    setBlob(null);
    setSize(null);
    setWhy(null);
    setCopy(null);
    setNote(null);
    // What the file is comes first: one there's no view of isn't fetched.
    (async () => {
      const st = await api.fileStat(via, path);
      if (stop) return;
      if (!st.exists) throw new Error("There's no file here any more.");
      const n = st.size ?? 0;
      const k = kindOf(st.media_type ?? "", path);
      setSize(n);
      setKind(k);
      if (isMedia(k)) return;
      const asText = k === "markdown" || k === "json" || k === "text";
      if (n > VIEW_MAX || (asText && n > TEXT_MAX)) return setWhy(tooLarge(n));
      if (k === "binary") return setWhy(`There's no view for this kind of file (${fmtBytes(n)}). To open it, download it.`);
      const b = await api.fileWhole(via, path, () => !stop);
      if (stop) return;
      setBlob(b);
      if (asText) {
        const t = await b.text();
        if (!stop) setText(t);
      } else {
        url = URL.createObjectURL(k === "pdf" ? pageBlob(b, k) : b);
        setBlobUrl(url);
      }
    })().catch((e) => !stop && setErr(e instanceof Error ? e.message : String(e)));
    return () => {
      stop = true;
      if (url) URL.revokeObjectURL(url);
    };
  }, [via, path]);
  const rel = relOf(root, path) ?? baseName(path);
  const startCopy = async () => {
    const name = baseName(path);
    try {
      const have = await api.projectFiles(board.id);
      setCopy({ name, replaces: have.files.some((f) => f.path === name) });
    } catch {
      setCopy({ name, replaces: false });
    }
  };
  const doCopy = async () => {
    if (!copy) return;
    const target = copy.name.trim();
    if (!target) return;
    setCopying(true);
    try {
      await api.projectFileUpload(board.id, target, blob ?? (await api.fileWhole(via, path)));
      setNote(`Copied to the project's files as ${target}. The copy doesn't follow later changes.`);
      setCopy(null);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setCopying(false);
    }
  };
  const body = (() => {
    if (isMedia(kind)) return <AgentPlayer agent={via} path={path} kind={kind} size={size ?? 0} />;
    if (blobUrl && kind === "image") return <img src={blobUrl} alt={rel} className="project-file-img" />;
    if (blobUrl && kind === "pdf") return <iframe className="view-frame project-file-frame" src={blobUrl} title={rel} />;
    if (text === null) return null;
    if (kind === "markdown" && mode === "rendered")
      return (
        <MarkdownBody
          text={text}
          img={(src, alt) => (isExternal(src) ? <img src={src} alt={alt} /> : <AgentImg via={via} path={resolveRel(path, src)} alt={alt} />)}
          link={(href, children) =>
            isExternal(href) ? (
              <a href={href} target="_blank" rel="noreferrer">
                {children}
              </a>
            ) : (
              <button type="button" className="link" onClick={() => onOpenPath(resolveRel(path, href))}>
                {children}
              </button>
            )
          }
        />
      );
    if (kind === "json" && mode === "rendered") return <Numbered text={prettyJson(text)} />;
    return <Numbered text={text} />;
  })();
  return (
    <div className="project-file-preview pfiles-open">
      <div className="project-compose-row">
        <span className="mono pfiles-open-path" title={path}>
          {rel}
        </span>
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
        {!readOnly && (
          <button type="button" className="btn ghost sm" onClick={onTogglePin}>
            {pinned ? "unpin" : "pin"}
          </button>
        )}
        {!readOnly && size !== null && size <= VIEW_MAX && (
          <button type="button" className="btn ghost sm" onClick={() => void startCopy()} title="Save a copy as one of the project's files. The copy doesn't follow later changes.">
            copy to project
          </button>
        )}
        <Link className="btn ghost sm" to={viewHref(via, path)}>
          open in viewer
        </Link>
        <DownloadButton agent={via} path={path} name={baseName(path)} onError={setErr} />
        {onClose && (
          <button type="button" className="btn ghost sm" onClick={onClose} aria-label="close the file">
            close
          </button>
        )}
      </div>
      {copy && (
        <form
          className="project-compose-row"
          onSubmit={(e) => {
            e.preventDefault();
            void doCopy();
          }}
        >
          <input className="input mono" value={copy.name} onChange={(e) => setCopy({ ...copy, name: e.target.value })} aria-label="name in the project's files" autoFocus />
          <button type="submit" className="btn primary sm" disabled={copying}>
            {copying ? "copying…" : copy.replaces && copy.name === baseName(path) ? "replace" : "copy"}
          </button>
          <button type="button" className="btn ghost sm" onClick={() => setCopy(null)}>
            cancel
          </button>
          {copy.replaces && copy.name === baseName(path) && <span className="mono-meta">The project has a file with this name. Its current version stays in its history.</span>}
        </form>
      )}
      {note && <div className="mono-meta">{note}</div>}
      {err && <div className="mono-meta error-text">{err}</div>}
      {why && <div className="dim">{why}</div>}
      {body && <div className="project-file-body view-body">{body}</div>}
    </div>
  );
}

/** Pin to project, from an agent's Files page or the viewer (E-4): the
 *  projects the agent is on; with one, it pins there, else you choose. */
export function PinToProject({ agent, path, onNote }: { agent: string; path: string; onNote: (s: string) => void }) {
  const { agents } = useAppData();
  const boards = useBoards();
  const [menu, setMenu] = useState(false);
  const mine = useMemo(
    () => boards.filter((b) => !b.query && projectStatus(b) !== "archived" && boardStatus(b, agents, new Set()).members.some((m) => m.name === agent)),
    [boards, agents, agent],
  );
  if (mine.length === 0) return null;
  const pin = async (b: Board) => {
    setMenu(false);
    try {
      await api.projectPinAdd(b.id, agent, path);
      onNote(`Pinned ${baseName(path)} to “${b.name}”. It's in the project's Files tab, under Pinned.`);
    } catch (e) {
      onNote(`pin: ${e instanceof Error ? e.message : String(e)}`);
    }
  };
  return (
    <span className="pfiles-pinto">
      <button type="button" className="btn ghost sm" onClick={() => (mine.length === 1 ? void pin(mine[0]) : setMenu(!menu))} title={mine.length === 1 ? `Pin to “${mine[0].name}”` : "Pin to one of this agent's projects"}>
        pin
      </button>
      {menu && (
        <span className="pfiles-pinto-menu">
          {mine.map((b) => (
            <button key={b.id} type="button" className="btn ghost sm" onClick={() => void pin(b)}>
              {b.name}
            </button>
          ))}
        </span>
      )}
    </span>
  );
}
