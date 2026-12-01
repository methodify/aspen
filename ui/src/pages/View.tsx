// The artifact viewer (PROPOSALS-2026-09 §3): a file an agent pointed at,
// served from the agent's home node — locally or over the mesh — and
// rendered by type: images inline, markdown rendered with a source
// toggle, text and code with line numbers, PDF in a frame, JSON pretty,
// anything else as a download.

import { useEffect, useMemo, useState } from "react";
import { Link, useParams, useSearchParams } from "react-router-dom";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { api, ApiError, type FileStat } from "../api";
import { ErrorBar, relTime } from "../components";
import { linkifyPaths } from "../pathLinks";
import { useAppData } from "../App";
import { ServeFolder } from "../serveFolder";
import { canShareFiles, copyFile, prepareFile, qualifiedAgent, shareFile, TapAgain, type AspenFileRef } from "../fileActions";
import "./view.css";
import { fmtBytes } from "./sessionExtras";

type Mode = "rendered" | "source";

function kindOf(media: string, name: string): "image" | "markdown" | "pdf" | "json" | "text" | "binary" {
  if (media.startsWith("image/")) return "image";
  if (media === "application/pdf") return "pdf";
  if (media === "text/markdown" || /\.(md|markdown)$/i.test(name)) return "markdown";
  if (media === "application/json" || /\.json$/i.test(name)) return "json";
  if (media.startsWith("text/") || media === "application/x-ndjson" || media === "application/toml" || media === "application/x-yaml" || media === "application/javascript" || media === "application/xml")
    return "text";
  return "binary";
}

export default function View(props: { agent?: string; path?: string; embedded?: boolean } = {}) {
  const { name: routeName = "" } = useParams<{ name: string }>();
  const [params] = useSearchParams();
  const name = props.agent ?? routeName;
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
    if (!stat?.exists || (stat.size ?? 0) > 8 * 1024 * 1024) return;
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
  useEffect(() => {
    if (!viaTunnel) return;
    const urls: string[] = [];
    let cancelled = false;
    api
      .fileBlob(name, path)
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
      .catch(() => {
        setBlobUrl(null);
        setRawBlobUrl(null);
      });
    return () => {
      cancelled = true;
      for (const u of urls) URL.revokeObjectURL(u);
    };
  }, [name, path, viaTunnel]);
  const raw = viaTunnel ? (blobUrl ?? "") : api.fileUrl(name, path);
  const rawLink = viaTunnel ? (rawBlobUrl ?? "") : raw;
  const downloadUrl = viaTunnel ? (blobUrl ?? "") : api.fileUrl(name, path, { download: true });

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
        const k = kindOf(st.media_type ?? "", st.name ?? "");
        if (k === "markdown" || k === "text" || k === "json") {
          if ((st.size ?? 0) > 4 * 1024 * 1024) {
            setErr("over 4 MB, too large to show as text. To see it, download it.");
            return;
          }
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

  const pretty = useMemo(() => {
    if (kind !== "json" || text === null) return null;
    try {
      return JSON.stringify(JSON.parse(text), null, 2);
    } catch {
      return text;
    }
  }, [kind, text]);

  const body = (() => {
    if (loading) return <div className="dim">loading from {node ?? "this node"}…</div>;
    if (err) return null;
    if (!stat || !stat.exists) return null;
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
          <div className="md view-md">
            <ReactMarkdown
              remarkPlugins={[remarkGfm]}
              components={{
                // Relative images and links inside the document resolve
                // against the document's directory, through the viewer.
                img: ({ src, alt }) => <img src={resolveRel(String(src ?? ""))} alt={alt ?? ""} />,
                a: ({ href, children }) => {
                  const h = String(href ?? "");
                  if (/^(https?:|mailto:|#)/.test(h) || h.startsWith("/view/")) {
                    return h.startsWith("/view/") ? <Link to={h}>{children}</Link> : <a href={h} target="_blank" rel="noreferrer">{children}</a>;
                  }
                  return <Link to={`/view/${encodeURIComponent(name)}?path=${encodeURIComponent(joinRel(h))}`}>{children}</Link>;
                },
              }}
            >
              {linkifyPaths(text ?? "", name)}
            </ReactMarkdown>
          </div>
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
            {stat.media_type ?? "binary"} — no inline view.{" "}
            <a href={downloadUrl} download={stat.name ?? undefined}>download {stat.name}</a>
          </div>
        );
    }
  })();

  return (
    <div className={embedded ? "view-page view-embedded" : "view-page"}>
      <div className="view-head">
        {!embedded && (
          <Link className="mono-meta" to={`/session/${encodeURIComponent(name)}`}>
            ← @{name}
          </Link>
        )}
        <span className="mono view-path" title={path}>
          {path}
        </span>
        {stat?.exists && (
          <span className="mono-meta">
            {node ? `on ${node} · ` : ""}
            {stat.media_type} · {fmtBytes(stat.size ?? 0)}
            {stat.mtime ? ` · ${relTime(stat.mtime)} ago` : ""}
          </span>
        )}
        <span style={{ flex: 1 }} />
        {(kind === "markdown" || kind === "json") && (
          <span className="seg">
            <button className={mode === "rendered" ? "on" : ""} onClick={() => setMode("rendered")}>
              {kind === "json" ? "pretty" : "rendered"}
            </button>
            <button className={mode === "source" ? "on" : ""} onClick={() => setMode("source")}>
              source
            </button>
          </span>
        )}
        {stat?.exists && (
          <>
            <a className="btn sm" href={rawLink} target="_blank" rel="noreferrer" title={viaTunnel ? "opens the copy this console fetched through the relay" : undefined}>
              raw ↗
            </a>
            <a className="btn sm" href={downloadUrl} download={viaTunnel ? (stat.name ?? undefined) : undefined}>
              download
            </a>
            <button className="btn sm" onClick={() => void copyThis()} title="copy the image, text, or path; paste into an Aspen composer to attach the file">
              copy
            </button>
            {shareable && (
              <button className="btn sm" onClick={() => void shareThis()} title="send the file to another app">
                share
              </button>
            )}
            {!embedded && (
              <Link className="btn ghost sm" to={`/session/${encodeURIComponent(name)}/files${/[\\/]/.test(path) ? `?dir=${encodeURIComponent(path.replace(/[\\/][^\\/]*$/, ""))}` : ""}`} title="this file's folder in Files">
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

function Numbered({ text }: { text: string }) {
  const lines = text.split("\n");
  return (
    <pre className="view-code">
      {lines.map((l, i) => (
        <span key={i} className="view-line">
          <span className="view-ln">{i + 1}</span>
          {l}
          {"\n"}
        </span>
      ))}
    </pre>
  );
}
