// The artifact viewer (PROPOSALS-2026-09 §3): a file an agent pointed at,
// served from the agent's home node — locally or over the mesh — and
// rendered by type: images inline, markdown rendered with a source
// toggle, text and code with line numbers, PDF in a frame, JSON pretty,
// anything else as a download.

import { useEffect, useMemo, useState } from "react";
import { Link, Navigate, useParams, useSearchParams } from "react-router-dom";
import { AgentTrail, folderPath, useAgentBase, viewPath } from "../agentRoutes";
import { api, ApiError, type FileStat } from "../api";
import { ErrorBar, relTime } from "../components";
import { linkifyPaths } from "../pathLinks";
import { useAppData } from "../App";
import { ServeFolder } from "../serveFolder";
import { canShareFiles, copyFile, prepareFile, qualifiedAgent, shareFile, TapAgain, type AspenFileRef } from "../fileActions";
import "./view.css";
import { fmtBytes } from "./sessionExtras";
import { hasModes, isMedia, kindOf, MarkdownBody, Numbered, prettyJson } from "../fileBody";
import { DownloadButton, TEXT_MAX, tooLarge, VIEW_MAX } from "../fileDownload";
import { AgentPlayer } from "../mediaPlayer";
import { PinToProject } from "./projectRepos";

type Mode = "rendered" | "source";

export default function View(props: { agent?: string; path?: string; embedded?: boolean } = {}) {
  const { name: routeName = "" } = useParams<{ name: string }>();
  const [params] = useSearchParams();
  const name = props.agent ?? routeName;
  const base = useAgentBase(name);
  const path = props.path ?? params.get("path") ?? "";
  const embedded = !!props.embedded;
  const { agents } = useAppData();
  const shareable = useMemo(canShareFiles, []);
  const [copied, setCopied] = useState<string | null>(null);
  const fileRef = (): AspenFileRef => ({
    agent: qualifiedAgent(name, agents.find((a) => a.name === name)?.node),
    path: stat?.path ?? path,
    name: stat?.name ?? path.split(/[\\/]/).pop() ?? path,
    media: stat?.media_type ?? "application/octet-stream",
  });
  async function copyThis() {
    try {
      const what = await copyFile(fileRef(), stat?.size ?? null, name);
      setCopied(`copied ${what}; paste into an Aspen composer to attach the file`);
    } catch (e) {
      if (e instanceof TapAgain) setCopied(e.message);
      else setErr(`copy: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  async function shareThis() {
    setCopied(null);
    try {
      await shareFile(fileRef(), name);
    } catch (e) {
      if (e instanceof Error && e.name === "AbortError") return;
      if (e instanceof TapAgain) setCopied(e.message);
      else setErr(`share: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  const [stat, setStat] = useState<FileStat | null>(null);
  // The file in hand before any tap, so copy and share run inside it (a
  // browser like Safari refuses them after a fetch); up to the size a
  // copy carries.
  useEffect(() => {
    if (!stat?.exists || stat.is_dir || (stat.size ?? 0) > 8 * 1024 * 1024) return;
    void prepareFile(fileRef(), stat.size ?? null, name).catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stat?.path, stat?.mtime]);
  const [text, setText] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  // A refused file can be served from here (PROPOSALS-2026-11-C §C-3).
  const [retry, setRetry] = useState(0);
  const [mode, setMode] = useState<Mode>("rendered");
  const [loading, setLoading] = useState(true);

  // `bare@repo@node` names a node; a local `bare@repo` does not (its last
  // part is the repo: the header said "on sqlworks").
  const node = name.split("@").length === 3 ? name.split("@")[2] : null;
  const kind = stat && stat.exists ? kindOf(stat.media_type ?? "", stat.name ?? "") : null;
  // Through a relay there is no URL a browser can open for the file: the
  // bytes come over the tunnel and a blob URL stands in for raw/download
  // and for the images a rendered document refers to.
  const viaTunnel = api.filesViaTunnel();
  const [blobUrl, setBlobUrl] = useState<string | null>(null);
  // A blob URL carries the console's origin: an HTML or SVG file an agent
  // wrote, opened from it as a page, would run script here and could read
  // the node token. "raw ↗" opens those as text instead (the image view
  // keeps the real type; an <img> runs no script). Direct, the node sends
  // a sandbox policy for them (the 2026-10 quality pass).
  const [rawBlobUrl, setRawBlobUrl] = useState<string | null>(null);
  const asText = kind === "markdown" || kind === "text" || kind === "json";
  const tooBig = (stat?.size ?? 0) > (asText ? TEXT_MAX : VIEW_MAX);
  // The bytes are fetched only for a file there's a view of: a phone
  // shouldn't pull 30 MB to say a file is binary.
  const wanted = viaTunnel && !!stat?.exists && !stat.is_dir && !tooBig && kind !== "binary" && !isMedia(kind);
  useEffect(() => {
    setBlobUrl(null);
    setRawBlobUrl(null);
    if (!wanted) return;
    const urls: string[] = [];
    let cancelled = false;
    api
      .fileWhole(name, path, () => !cancelled)
      .then((b) => {
        if (cancelled) return;
        const url = URL.createObjectURL(b);
        urls.push(url);
        setBlobUrl(url);
        if (/^(text\/html|application\/xhtml|image\/svg|text\/xml|application\/xml)/i.test(b.type)) {
          const safe = URL.createObjectURL(new Blob([b], { type: "text/plain" }));
          urls.push(safe);
          setRawBlobUrl(safe);
        } else {
          setRawBlobUrl(url);
        }
      })
      .catch((e) => {
        if (!cancelled) setErr(e instanceof Error ? e.message : String(e));
      });
    return () => {
      cancelled = true;
      for (const u of urls) URL.revokeObjectURL(u);
    };
  }, [name, path, wanted, stat?.mtime]);
  const raw = viaTunnel ? (blobUrl ?? "") : api.fileUrl(name, path);
  const rawLink = viaTunnel ? (rawBlobUrl ?? "") : raw;

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setErr(null);
    setStat(null);
    setText(null);
    (async () => {
      try {
        const st = await api.fileStat(name, path);
        if (cancelled) return;
        setStat(st);
        if (!st.exists) {
          setErr(`no such file on ${node ?? "this node"}: ${path}`);
          return;
        }
        // A folder has nothing to read here: Files opens it (below).
        if (st.is_dir) return;
        const k = kindOf(st.media_type ?? "", st.name ?? "");
        if ((k === "markdown" || k === "text" || k === "json") && (st.size ?? 0) <= TEXT_MAX) {
          const t = await api.fileText(name, path);
          if (!cancelled) setText(t);
        }
      } catch (e) {
        if (!cancelled) setErr(e instanceof ApiError ? e.message : e instanceof Error ? e.message : "failed");
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [name, path, node, retry]);

  // The document's directory, for relative references inside it.
  const dir = path.replace(/[\\/][^\\/]*$/, "");
  const joinRel = (rel: string) => (rel.startsWith("/") || /^[A-Za-z]:/.test(rel) ? rel : `${dir}/${rel.replace(/^\.\//, "")}`);
  const resolveRel = (src: string) =>
    /^(https?:|data:|blob:)/.test(src) ? src : api.fileUrl(name, joinRel(src));

  const pretty = useMemo(() => (kind !== "json" || text === null ? null : prettyJson(text)), [kind, text]);

  const body = (() => {
    if (loading) return <div className="dim">loading from {node ?? "this node"}…</div>;
    if (err) return null;
    if (!stat || !stat.exists) return null;
    if (stat.is_dir)
      return (
        <div className="dim">
          This is a folder. <Link to={folderPath(base, stat.path)}>Open it in Files</Link>
        </div>
      );
    if (isMedia(kind)) return <AgentPlayer agent={name} path={path} kind={kind} size={stat.size ?? 0} />;
    if (tooBig) return <div className="dim">{tooLarge(stat.size ?? 0)}</div>;
    if (viaTunnel && !blobUrl && (kind === "image" || kind === "pdf")) return <div className="dim">loading from {node ?? "this node"}…</div>;
    switch (kind) {
      case "image":
        return (
          <div className="view-image">
            <img src={raw} alt={stat.name ?? path} />
          </div>
        );
      case "pdf":
        return <iframe className="view-frame" src={raw} title={stat.name ?? path} />;
      case "markdown":
        return mode === "rendered" ? (
          <MarkdownBody
            text={linkifyPaths(text ?? "", name)}
            // Relative images and links inside the document resolve
            // against the document's directory, through the viewer.
            img={(src, alt) => <img src={resolveRel(src)} alt={alt} />}
            link={(h, children) => {
              if (/^(https?:|mailto:|#)/.test(h) || h.startsWith("/view/")) {
                return h.startsWith("/view/") ? <Link to={h}>{children}</Link> : <a href={h} target="_blank" rel="noreferrer">{children}</a>;
              }
              return <Link to={viewPath(base, name, joinRel(h))}>{children}</Link>;
            }}
          />
        ) : (
          <Numbered text={text ?? ""} />
        );
      case "json":
        return <Numbered text={mode === "rendered" ? (pretty ?? "") : (text ?? "")} />;
      case "text":
        return <Numbered text={text ?? ""} />;
      default:
        return (
          <div className="dim">
            There's no view for this kind of file ({stat.media_type ?? "binary"}). To open it, download it.
          </div>
        );
    }
  })();

  // An agent often names a folder, and its link can't tell: go to Files, in
  // place of this page, so Back returns to the conversation. A pane on a
  // desk stays, with a link.
  if (stat?.is_dir && !embedded) return <Navigate to={folderPath(base, stat.path)} replace />;

  return (
    <div className={embedded ? "view-page view-embedded" : "view-page"}>
      <div className="view-head">
        {!embedded && (
          <AgentTrail name={name} page="file" />
        )}
        <span className="mono view-path" title={path}>
          {path}
        </span>
        {stat?.exists && (
          <span className="mono-meta">
            {node ? `on ${node} · ` : ""}
            {stat.is_dir ? "folder" : `${stat.media_type} · ${fmtBytes(stat.size ?? 0)}`}
            {stat.mtime ? ` · ${relTime(stat.mtime)} ago` : ""}
          </span>
        )}
        <span style={{ flex: 1 }} />
        {hasModes(kind) && !stat?.is_dir && (
          <span className="seg">
            <button className={mode === "rendered" ? "on" : ""} onClick={() => setMode("rendered")}>
              {kind === "json" ? "pretty" : "rendered"}
            </button>
            <button className={mode === "source" ? "on" : ""} onClick={() => setMode("source")}>
              source
            </button>
          </span>
        )}
        {stat?.exists && !stat.is_dir && (
          <>
            {rawLink && !tooBig && (
              <a className="btn sm" href={rawLink} target="_blank" rel="noreferrer" title={viaTunnel ? "opens the copy this console fetched through the relay" : undefined}>
                raw ↗
              </a>
            )}
            <DownloadButton agent={name} path={path} name={stat.name ?? "file"} className="btn sm" onError={setErr} />
            <button className="btn sm" onClick={() => void copyThis()} title="copy the image, text, or path; paste into an Aspen composer to attach the file">
              copy
            </button>
            {shareable && (
              <button className="btn sm" onClick={() => void shareThis()} title="send the file to another app">
                share
              </button>
            )}
            {stat.project && (
              <Link
                className="btn sm"
                to={`/project/${encodeURIComponent(stat.project.id)}?view=files&file=${encodeURIComponent(stat.project.path)}`}
                title="This is one of the project's files. Its page there has its history."
              >
                in project files
              </Link>
            )}
            {!stat.project && <PinToProject agent={name} path={path} onNote={setCopied} />}
            {!embedded && (
              <Link className="btn ghost sm" to={`${base}/files${/[\\/]/.test(path) ? `?dir=${encodeURIComponent(path.replace(/[\\/][^\\/]*$/, ""))}` : ""}`} title="this file's folder in Files">
                folder
              </Link>
            )}
          </>
        )}
      </div>
      {copied && <div className="mono-meta" style={{ padding: "2px 0" }}>{copied}</div>}
      <ErrorBar error={err} />
      {err?.includes("not served") && (
        <ServeFolder
          name={name}
          agent={agents.find((a) => a.name === name)}
          folder={(() => {
            const m = /not served: (.*?) is outside/.exec(err);
            const full = m?.[1] ?? path;
            return full.replace(/[\\/][^\\/]*$/, "") || full;
          })()}
          onDone={() => setRetry((n) => n + 1)}
        />
      )}
      <div className="view-body">{body}</div>
    </div>
  );
}
