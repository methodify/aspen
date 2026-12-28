// What an open work item shows beside its text (docs/WORK.md): how it stands
// to other items, the choices that rely on it, and its notes.
import { useState, type ReactNode } from "react";
import type { ProjectDecision, WorkItem, WorkLink, WorkLinks } from "../api";
import { relTime } from "../components";
import { MarkdownBody } from "../fileBody";
import { usePeople, whoLabel } from "../people";
import { notesOf } from "../workLinks";

/** How many links or notes show before you ask for the rest. */
const FOLD = 8;
const NOTES = 2;

const bare = (n: string) => (n === "operator" ? "you" : n === "aspen" ? "Aspen" : `@${n.split("@")[0]}`);
export const WORD: Record<string, string> = { open: "open", in_progress: "in progress", blocked: "blocked", deferred: "deferred", done: "done" };

export function WorkText({ text }: { text: string }) {
  return (
    <MarkdownBody
      text={text}
      img={(_src, alt) => <span className="dim">[{alt || "image"}]</span>}
      link={(href, children) => (
        <a href={href} target="_blank" rel="noreferrer">
          {children}
        </a>
      )}
    />
  );
}

/** What it's part of, as steps you can select. */
export function PartOf({ links, onJump }: { links: WorkLinks; onJump: (id: string) => void }) {
  if (!links.part_of.length) return null;
  return (
    <nav className="work-path" aria-label="part of">
      <span className="label">Part of</span>
      {links.part_of.map((x, i) => (
        <span key={x.id}>
          {i > 0 && <span aria-hidden>› </span>}
          <button type="button" className="link" onClick={() => onJump(x.id)} title={x.id}>
            {x.title}
          </button>
        </span>
      ))}
    </nav>
  );
}

function Links({ label, items, meta, extra, onJump }: { label: string; items: WorkLink[]; meta?: string; extra?: ReactNode; onJump: (id: string) => void }) {
  const [all, setAll] = useState(false);
  const people = usePeople();
  if (!items.length && !extra) return null;
  return (
    <section className="work-links" aria-label={label}>
      <h4>
        {label} {meta && <span className="mono-meta">{meta}</span>}
        {extra}
      </h4>
      {(all ? items : items.slice(0, FOLD)).map((x) => (
        <button key={x.id} type="button" className={`work-link ${x.status}`} onClick={() => onJump(x.id)}>
          <span className={`work-mark ${x.status}`} aria-hidden />
          <span className="work-link-title">{x.title}</span>
          <span className="mono-meta">
            {x.id} · {WORD[x.status] ?? x.status}
            {x.assignee && x.status !== "done" ? ` · ${whoLabel(bare(x.assignee), people)}` : ""}
          </span>
        </button>
      ))}
      {items.length > FOLD && !all && (
        <button type="button" className="link work-more" onClick={() => setAll(true)}>
          show all {items.length}
        </button>
      )}
    </section>
  );
}

/** Every link of an item, both ways. `choices`: what agents decided that
 *  relies on it. */
export function WorkRelations({ links, choices, onAddPart, onJump }: { links: WorkLinks; choices: ProjectDecision[]; onAddPart?: () => void; onJump: (id: string) => void }) {
  const people = usePeople();
  const done = links.parts.filter((x) => x.status === "done").length;
  // What isn't done is what you look for.
  const parts = [...links.parts].sort((a, b) => Number(a.status === "done") - Number(b.status === "done"));
  const add = onAddPart && (
    <button type="button" className="btn ghost sm" onClick={onAddPart}>
      add a part
    </button>
  );
  return (
    <div className="work-relations">
      <Links label="Parts" items={parts} meta={parts.length ? `${done} of ${parts.length} done` : undefined} extra={add} onJump={onJump} />
      <Links label="Waits on" items={links.waits_on} onJump={onJump} />
      <Links label="Holds up" items={links.holds_up} onJump={onJump} />
      <Links label="Came out of" items={links.came_from} onJump={onJump} />
      <Links label="Led to" items={links.led_to} onJump={onJump} />
      {choices.length > 0 && (
        <section className="work-links" aria-label="choices that rely on it">
          <h4>Choices that rely on it</h4>
          {choices.map((d) => (
            <div key={d.id} className="work-choice">
              {d.text.replace(/`/g, "")}
              <span className="mono-meta">
                {whoLabel(bare(d.by), people)} · {relTime(d.at)} ago{d.for_now ? " · for now, until you look at it on the Brief" : ""}
              </span>
            </div>
          ))}
        </section>
      )}
    </div>
  );
}

/** The item's text, then its notes, the newest first. */
export function WorkBody({ w }: { w: WorkItem }) {
  const [all, setAll] = useState(false);
  const people = usePeople();
  const { text, notes } = notesOf(w.body);
  const shown = [...notes].reverse().slice(0, all ? undefined : NOTES);
  return (
    <>
      {text.trim() ? <WorkText text={text} /> : <div className="work-empty-body">No details.</div>}
      {notes.length > 0 && (
        <section className="work-notes" aria-label="notes">
          <h4>
            Notes <span className="mono-meta">{notes.length > NOTES ? `${notes.length}, the newest first` : ""}</span>
          </h4>
          {shown.map((n, i) => (
            <article key={`${n.when}${notes.length - i}`}>
              <div className="mono-meta" title={n.when}>
                {whoLabel(bare(n.by), people)}
                {n.at ? ` · ${relTime(n.at)} ago` : ` · ${n.when}`}
              </div>
              <WorkText text={n.text} />
            </article>
          ))}
          {notes.length > NOTES && (
            <button type="button" className="link work-more" onClick={() => setAll(!all)}>
              {all ? "show only the newest" : `show all ${notes.length} notes`}
            </button>
          )}
        </section>
      )}
    </>
  );
}
