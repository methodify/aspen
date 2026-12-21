// Ranked results of every kind from the index (PROPOSALS-2026-12-I §I1):
// transcript items, project files, Briefs, decisions, notes, work items
// and messages, best first, with a filter by kind. The Search page and a
// project's search both show them.

import { useState } from "react";
import { Link } from "react-router-dom";
import type { IndexHit, IndexKind, SearchResult } from "./api";
import { relTime } from "./components";
import "./pages/search.css";

const KIND_LABEL: Record<IndexKind, string> = {
  transcript: "transcripts",
  file: "files",
  brief: "brief",
  decision: "decisions",
  memory: "notes",
  work: "work",
  message: "messages",
};
const KIND_CHIP: Record<IndexKind, string> = {
  transcript: "transcript",
  file: "file",
  brief: "brief",
  decision: "decision",
  memory: "note",
  work: "work",
  message: "message",
};
const ORDER: IndexKind[] = ["transcript", "decision", "work", "file", "memory", "brief", "message"];

const enc = encodeURIComponent;
const bare = (a: string) => a.split("@")[0];

/** Where a result opens. */
export function hitTarget(h: IndexHit, self: string): string | null {
  const proj = h.project ? `/project/${enc(h.project)}` : null;
  switch (h.kind) {
    case "transcript": {
      if (!h.agent) return null;
      const name = h.node === self || h.agent.split("@").length >= 3 ? h.agent : `${h.agent}@${h.node}`;
      return `/session/${enc(name)}${h.place ? `?at=${enc(h.place)}` : ""}`;
    }
    case "file":
      return proj ? `${proj}?view=files&file=${enc(h.extra?.path ?? h.title)}` : null;
    case "work":
      return proj ? `${proj}?view=work&item=${enc(h.place)}` : null;
    case "brief":
    case "decision":
    case "memory":
      return proj ? `${proj}?view=brief` : null;
    case "message":
      return proj ? `${proj}?view=brief` : "/flow";
  }
}

/** Where a result is, in a few words: a work item's id, a file and line,
 *  an agent's transcript, a note's key. */
function whereOf(h: IndexHit): string {
  switch (h.kind) {
    case "transcript":
      return h.agent ? `@${bare(h.agent)}${h.extra?.title ? ` · ${h.extra.title}` : ""}` : h.extra?.title ?? h.extra?.session_id?.slice(0, 8) ?? "a transcript";
    case "file":
      return `${h.extra?.path ?? h.title}${h.place && h.place !== "1" ? `:${h.place}` : ""}`;
    case "work":
      return `${h.title}${h.extra?.status ? ` · ${h.extra.status.replace("_", " ")}` : ""}`;
    case "memory":
      return `note ${h.place}`;
    default:
      return h.title;
  }
}

export function IndexResults({ results, self, showProject = true }: { results: IndexHit[]; self: string; showProject?: boolean }) {
  const [kind, setKind] = useState<IndexKind | "all">("all");
  const counts = new Map<IndexKind, number>();
  for (const r of results) counts.set(r.kind, (counts.get(r.kind) ?? 0) + 1);
  const kinds = ORDER.filter((k) => counts.has(k));
  const shown = kind === "all" ? results : results.filter((r) => r.kind === kind);
  return (
    <div className="index-results">
      {kinds.length > 1 && (
        <div className="seg index-kinds" role="tablist" aria-label="kind">
          <button type="button" role="tab" aria-selected={kind === "all"} className={kind === "all" ? "on" : ""} onClick={() => setKind("all")}>
            all {results.length}
          </button>
          {kinds.map((k) => (
            <button key={k} type="button" role="tab" aria-selected={kind === k} className={kind === k ? "on" : ""} onClick={() => setKind(k)}>
              {KIND_LABEL[k]} {counts.get(k)}
            </button>
          ))}
        </div>
      )}
      <div className="search-session">
        {shown.map((h, i) => {
          const to = hitTarget(h, self);
          const when = h.extra?.timestamp ? Date.parse(h.extra.timestamp) / 1000 : h.at;
          const body = (
            <>
              <span className={`chip mono index-kind k-${h.kind}`}>{KIND_CHIP[h.kind]}</span>
              <span className="index-hit-main">
                <span className="index-where mono-meta">
                  {whereOf(h)}
                  {showProject && h.project_name ? ` · ${h.project_name}` : ""}
                  {h.kind !== "transcript" && h.kind !== "message" && h.agent ? ` · @${bare(h.agent)}` : ""}
                  {h.node !== self ? ` · ${h.node}` : ""}
                  {h.extra?.replica ? ` · replica of ${h.extra.home}` : ""}
                </span>
                <span className="search-snippet">
                  {h.snippet.before}
                  <mark>{h.snippet.match}</mark>
                  {h.snippet.after}
                </span>
              </span>
              {when > 0 && <span className="mono-meta search-when" title={new Date(when * 1000).toLocaleString()}>{relTime(when)} ago</span>}
            </>
          );
          return to ? (
            <Link key={i} to={to} className="search-hit index-hit" title="open it there">
              {body}
            </Link>
          ) : (
            <div key={i} className="search-hit index-hit">
              {body}
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** While a streamed search still waits on nodes: which ones, and a way to
 *  stop waiting and keep what has come. */
export function SearchWaiting({ res, onStop }: { res: SearchResult | null; onStop: () => void }) {
  const pending = res && !res.done ? (res.pending ?? []) : [];
  if (pending.length === 0) return null;
  const answered = res!.nodes.length;
  return (
    <div className="search-waiting mono-meta" role="status">
      <span>
        Waiting on {pending.join(", ")}
        {answered > 0 && ` · ${answered} node${answered === 1 ? "" : "s"} answered`}
      </span>
      <button type="button" className="btn ghost sm" onClick={onStop}>
        stop waiting
      </button>
    </div>
  );
}
