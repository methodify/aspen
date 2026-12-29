// How a file reads in the console, wherever it is opened: the artifact
// viewer (an agent's file) and a project's Files tab share this, so a
// markdown file renders the same in both, with the same source toggle.

import type { ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";

export type MediaKind = "audio" | "video";
export type FileKind = "image" | "markdown" | "pdf" | "json" | "text" | "binary" | MediaKind;

/** What a browser might play, by extension: a node's guess says that a
 *  TypeScript file (.ts) is a video. */
const MEDIA: Record<string, string> = {
  mp3: "audio/mpeg",
  wav: "audio/wav",
  m4a: "audio/mp4",
  aac: "audio/aac",
  ogg: "audio/ogg",
  oga: "audio/ogg",
  opus: "audio/ogg",
  flac: "audio/flac",
  weba: "audio/webm",
  mp4: "video/mp4",
  m4v: "video/mp4",
  mov: "video/mp4",
  webm: "video/webm",
  ogv: "video/ogg",
  mkv: "video/x-matroska",
};

export function mediaType(name: string): string | null {
  const ext = /\.([^./\\]+)$/.exec(name)?.[1].toLowerCase() ?? "";
  return Object.hasOwn(MEDIA, ext) ? MEDIA[ext] : null;
}

export function isMedia(kind: FileKind | null): kind is MediaKind {
  return kind === "audio" || kind === "video";
}

export function kindOf(media: string, name: string): FileKind {
  if (media.startsWith("image/")) return "image";
  const plays = mediaType(name);
  if (plays) return plays.startsWith("audio/") ? "audio" : "video";
  if (media === "application/pdf" || /\.pdf$/i.test(name)) return "pdf";
  if (media === "text/markdown" || /\.(md|markdown)$/i.test(name)) return "markdown";
  if (media === "application/json" || /\.json$/i.test(name)) return "json";
  if (
    media.startsWith("text/") ||
    media === "application/x-ndjson" ||
    media === "application/toml" ||
    media === "application/x-yaml" ||
    media === "application/javascript" ||
    media === "application/xml" ||
    /\.(txt|log|csv|tsv|ya?ml|toml|ini|sh|py|rs|ts|tsx|js|jsx|go|java|sql|html?|css|xml)$/i.test(name)
  )
    return "text";
  return "binary";
}

/** A file's bytes with a type that's safe to open as a page or in a frame.
 *  A blob URL carries the console's origin, and the type is what the file's
 *  node says it is: HTML or SVG would run script here. A PDF and a picture
 *  made of pixels keep a type of their own; anything else is text. */
export function pageBlob(b: Blob, kind: FileKind | null): Blob {
  const type = kind === "pdf" ? "application/pdf" : /^image\/(png|jpeg|gif|webp|avif|bmp)$/i.test(b.type) ? b.type : "text/plain";
  return b.type === type ? b : b.slice(0, b.size, type);
}

/** Whether a kind has a second way to read it (markdown: source; JSON: as
 *  written). */
export function hasModes(kind: FileKind | null): boolean {
  return kind === "markdown" || kind === "json";
}

/** Text with line numbers. */
export function Numbered({ text }: { text: string }) {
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

/** A markdown document, rendered. `img` and `link` decide what a reference
 *  inside it opens (relative ones resolve against the document). Raw HTML
 *  in the document is shown as text, never run. */
export function MarkdownBody({
  text,
  img,
  link,
}: {
  text: string;
  img: (src: string, alt: string) => ReactNode;
  link: (href: string, children: ReactNode) => ReactNode;
}) {
  return (
    <div className="md view-md">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        components={{
          img: ({ src, alt }) => <>{img(String(src ?? ""), alt ?? "")}</>,
          a: ({ href, children }) => <>{link(String(href ?? ""), children)}</>,
        }}
      >
        {text}
      </ReactMarkdown>
    </div>
  );
}

/** JSON indented, or as written when it does not parse. */
export function prettyJson(text: string): string {
  try {
    return JSON.stringify(JSON.parse(text), null, 2);
  } catch {
    return text;
  }
}

/** Is this reference outside the document's own files? */
export function isExternal(href: string): boolean {
  return /^(https?:|mailto:|data:|blob:|#)/.test(href);
}
