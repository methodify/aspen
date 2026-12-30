// An organization's collections, for someone who isn't on the library
// (docs/LIBRARIES.md): the patterns it published, and nothing else of it.
import { useCallback } from "react";
import { Link, useSearchParams } from "react-router-dom";
import { api, type Collection, type StandardVersion } from "../api";
import { Empty } from "../components";
import { usePoll } from "../hooks";
import { awayWords, bodyOf, titleOf } from "../libraries";
import { openNewProject } from "../newProject";
import { PageHeader } from "../pageHead";
import { Body } from "./libraryPattern";

const count = (n: number) => `${n} ${n === 1 ? "pattern" : "patterns"}`;

export function CollectionCards({ collections }: { collections: Collection[] }) {
  return collections.map((c) => (
    <Link key={c.id} className="lib-card" to={`/library/${encodeURIComponent(c.id)}`}>
      <span className="lib-card-name">{c.name}</span>
      <span className="lib-chips">
        <span className="chip idle" title={`Everyone in ${c.org_name} reads the patterns it published.`}>
          {c.org_name}'s collection
        </span>
      </span>
      {c.away && <span className="lib-card-about">{awayWords(c)}</span>}
      {(!c.away || c.patterns.length > 0) && <span className="mono-meta">{count(c.patterns.length)}</span>}
    </Link>
  ));
}

export function CollectionPage({ c }: { c: Collection }) {
  const [params, setParams] = useSearchParams();
  const name = params.get("pattern");
  const open = c.patterns.find((p) => p.name === name);
  const start = (v?: StandardVersion) => openNewProject({ library: c.id, mesh: c.org, standards: v && [{ library: c.id, name: v.name, version: v.version }] });
  const rows = [...c.patterns].sort((a, b) => titleOf(a.title, a.name).localeCompare(titleOf(b.title, b.name)));
  return (
    <div className="lib-page">
      <PageHeader
        title={
          <>
            <Link to="/library" className="lib-up">
              Library
            </Link>{" "}
            › {c.name}
          </>
        }
        meta={`${c.org_name}'s collection`}
        actions={
          c.patterns.length > 0 && (
            <button type="button" className="btn" onClick={() => start()}>
              Start a project
            </button>
          )
        }
      />
      <div className="lib-work list">
        <section className="lib-list" aria-label="patterns">
          {c.away && <p className="np-hint">{awayWords(c)}</p>}
          {open ? (
            <Pattern key={`${open.name} ${open.version}`} c={c} v={open} onBack={() => setParams({})} onStart={() => start(open)} />
          ) : (
            <>
              {!c.away && !rows.length && (
                <Empty>
                  <p>It has published no pattern yet.</p>
                </Empty>
              )}
              {rows.length > 0 && (
                <ul className="lib-rows">
                  {rows.map((v) => (
                    <li key={v.name}>
                      <button type="button" className="lib-row" onClick={() => setParams({ pattern: v.name })}>
                        <span className="lib-row-title">{titleOf(v.title, v.name)}</span>
                        <span className="lib-row-about">{v.description}</span>
                      </button>
                      <span className="lib-row-end">
                        <span className="chip idle">version {v.version}</span>
                      </span>
                    </li>
                  ))}
                </ul>
              )}
              {rows.length > 0 && <p className="np-hint">Everyone in {c.org_name} reads these. The people on the library write them.</p>}
            </>
          )}
        </section>
      </div>
    </div>
  );
}

function Pattern({ c, v, onBack, onStart }: { c: Collection; v: StandardVersion; onBack: () => void; onStart: () => void }) {
  // A version never changes, so once is enough.
  const { data, error } = usePoll(
    useCallback(() => api.collectionPattern(c.id, v.name, v.version), [c.id, v.name, v.version]),
    3_600_000,
  );
  const files = v.files.filter((f) => f.path !== "SKILL.md");
  return (
    <div className="lib-pattern">
      <button type="button" className="btn ghost sm lib-back" onClick={onBack}>
        ‹ All patterns
      </button>
      <header>
        <h2>{titleOf(v.title, v.name)}</h2>
        <p>{v.description}</p>
        <div className="lib-chips">
          <span className="chip idle">version {v.version}</span>
          <span className="mono-meta">{v.name}</span>
        </div>
      </header>
      <section>
        {error && <div className="error-text">{error}</div>}
        {data?.text ? <Body text={bodyOf(data.text)} /> : !error && <div className="mono-meta">reading it…</div>}
      </section>
      {files.length > 0 && <p className="np-hint">A project that uses it also gets {files.map((f) => f.path).join(", ")}.</p>}
      {!!v.goes_with?.length && <p className="np-hint">Goes with: {v.goes_with.map((g) => titleOf(undefined, g)).join(", ")}.</p>}
      <div className="lib-acts">
        <button type="button" className="btn primary" onClick={onStart}>
          Start a project from it
        </button>
      </div>
      <p className="np-hint">To add it to a project you have, open the project's Brief and select “add a pattern”.</p>
    </div>
  );
}
