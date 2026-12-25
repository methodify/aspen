/* Downloading an agent's file, from anywhere the console shows one. With a
 * direct URL the browser does it. Through a relay there's no URL, so the
 * console fetches the file in pieces, says how far it is, and saves it. On
 * an iPhone or iPad, a page can only hand a file over within a tap, so
 * there the file is fetched first and a second tap opens the share sheet,
 * which has Save to Files. */
import { useEffect, useRef, useState } from "react";
import { api, type ProjectFile } from "./api";
import { fmtBytes } from "./pages/sessionExtras";
import { saveBlob } from "./util";

/** The largest file the node serves for viewing (artifacts.rs VIEW_CAP). */
export const VIEW_MAX = 32 * 1024 * 1024;
/** The largest file shown as text. */
export const TEXT_MAX = 4 * 1024 * 1024;

/** Why a file isn't shown, in place of its contents. */
export function tooLarge(size: number): string {
  return `This file is ${fmtBytes(size)}, too large to show here. To open it, download it.`;
}

function isIos(): boolean {
  return /iPhone|iPad|iPod/.test(navigator.userAgent) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
}

function canShare(file: File): boolean {
  try {
    return typeof navigator.share === "function" && !!navigator.canShare?.({ files: [file] });
  } catch {
    return false;
  }
}

type Whole = (onProgress: (got: number, size: number) => boolean) => Promise<Blob>;

/** An agent's file. */
export function DownloadButton({ agent, path, ...rest }: { agent: string; path: string; name: string; className?: string; onError: (s: string | null) => void }) {
  return <Download {...rest} id={`${agent}\n${path}`} url={api.filesViaTunnel() ? null : api.fileUrl(agent, path, { download: true })} whole={(p) => api.fileWhole(agent, path, p)} />;
}

/** One of a project's own files. */
export function ProjectDownloadButton({ project, file, onError }: { project: string; file: ProjectFile; onError: (s: string | null) => void }) {
  return <Download id={`${project}\n${file.path}\n${file.sha}`} name={file.path.split("/").pop() ?? "file"} url={null} whole={(p) => api.projectFileWhole(project, file.path, file, p)} onError={onError} />;
}

/** `url`: where the browser can get it by itself; null when it can't. */
function Download({ id: key, url, whole, name, className = "btn ghost sm", onError }: { id: string; url: string | null; whole: Whole; name: string; className?: string; onError: (s: string | null) => void }) {
  const [got, setGot] = useState<string | null>(null);
  const [ready, setReady] = useState<File | null>(null);
  // Only the file this button names now: a fetch that ends after the
  // person opened another file must not save the first one.
  const now = useRef("");
  useEffect(() => {
    now.current = key;
    setGot(null);
    setReady(null);
    return () => {
      now.current = "";
    };
  }, [key]);
  if (url !== null)
    return (
      <a className={className} href={url} download={name}>
        download
      </a>
    );
  const fetchIt = async () => {
    onError(null);
    setGot("starting…");
    try {
      const blob = await whole((n, size) => {
        if (now.current === key) setGot(`${fmtBytes(n)} of ${fmtBytes(size)}`);
        return now.current === key;
      });
      if (now.current !== key) return;
      const file = new File([blob], name, { type: blob.type });
      if (isIos() && canShare(file)) setReady(file);
      else saveBlob(file, name);
    } catch (e) {
      if (now.current === key) onError(`download: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      if (now.current === key) setGot(null);
    }
  };
  if (ready)
    return (
      <button
        type="button"
        className={className.replace("ghost", "primary")}
        title="Open the share sheet, then choose Save to Files or an app"
        onClick={() =>
          void navigator.share({ files: [ready] }).catch((e: unknown) => {
            if (!(e instanceof Error && e.name === "AbortError")) onError(`save: ${e instanceof Error ? e.message : String(e)}`);
          })
        }
      >
        save file…
      </button>
    );
  return (
    <button type="button" className={className} disabled={got !== null} onClick={() => void fetchIt()}>
      {got ?? "download"}
    </button>
  );
}
