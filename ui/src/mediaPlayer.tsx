/* Playing an audio or video file, wherever the console shows one. With a
 * direct URL the browser streams it, and asks for the parts it needs.
 * Through a relay there's no URL: the console fetches the whole file first,
 * so there it waits for a tap, which says how large the file is. */
import { useEffect, useRef, useState } from "react";
import { mediaType, type MediaKind } from "./fileBody";
import { api, type ProjectFile } from "./api";
import { fmtBytes } from "./pages/sessionExtras";

/** The largest file that's fetched whole to play: it stays in the
 *  browser's memory. */
export const PLAY_MAX = 512 * 1024 * 1024;

type Whole = (onProgress: (got: number, size: number) => boolean) => Promise<Blob>;

/** An agent's file. */
export function AgentPlayer({ agent, path, kind, size }: { agent: string; path: string; kind: MediaKind; size: number }) {
  return <Player id={`${agent}\n${path}`} name={path} kind={kind} size={size} url={api.filesViaTunnel() ? null : api.fileUrl(agent, path)} whole={(p) => api.fileWhole(agent, path, p)} />;
}

/** One version of a project's own file. */
export function ProjectPlayer({ project, path, version, kind }: { project: string; path: string; version: Pick<ProjectFile, "sha" | "size">; kind: MediaKind }) {
  return <Player id={`${project}\n${path}\n${version.sha}`} name={path} kind={kind} size={version.size} url={null} whole={(p) => api.projectFileWhole(project, path, version, p)} />;
}

function Player({ id, name, kind, size, url, whole }: { id: string; name: string; kind: MediaKind; size: number; url: string | null; whole: Whole }) {
  const [got, setGot] = useState<string | null>(null);
  const [blobUrl, setBlobUrl] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  // Only the file shown now: a fetch that ends after another was opened
  // must not play here.
  const now = useRef("");
  const made = useRef<string | null>(null);
  useEffect(() => {
    now.current = id;
    setGot(null);
    setBlobUrl(null);
    setErr(null);
    return () => {
      now.current = "";
      if (made.current) URL.revokeObjectURL(made.current);
      made.current = null;
    };
  }, [id]);
  const fetchIt = async () => {
    setErr(null);
    setGot("");
    try {
      const b = await whole((n, of) => {
        if (now.current === id) setGot(`${fmtBytes(n)} of ${fmtBytes(of)}`);
        return now.current === id;
      });
      if (now.current !== id) return;
      made.current = URL.createObjectURL(new Blob([b], { type: mediaType(name) ?? b.type }));
      setBlobUrl(made.current);
    } catch (e) {
      if (now.current === id) setErr(e instanceof Error ? e.message : String(e));
    } finally {
      if (now.current === id) setGot(null);
    }
  };
  if (err)
    return (
      <div className="dim" role="status">
        {err}
      </div>
    );
  const src = url ?? blobUrl;
  if (src) {
    const props = {
      src,
      controls: true,
      preload: "metadata",
      autoPlay: url === null,
      onError: () => setErr("This browser can't play this file. To open it, download it."),
      "aria-label": name.split(/[\\/]/).pop(),
    } as const;
    return kind === "audio" ? <audio className="view-audio" {...props} /> : <video className="view-video" playsInline {...props} />;
  }
  if (size > PLAY_MAX) return <div className="dim">This file is {fmtBytes(size)}, too large to play over this connection. To open it, download it.</div>;
  return (
    <button type="button" className="btn primary" disabled={got !== null} onClick={() => void fetchIt()}>
      {got === null ? `Play (${fmtBytes(size)})` : got || "loading…"}
    </button>
  );
}
