// One pattern of a library: what a new version changes, the text, its files
// (a copied one as the difference from its source first), what was decided
// about it, and the word on it (docs/LIBRARIES.md).
import { useEffect, useState, type ReactNode } from "react";
import { api, type LibraryNote, type StandardChanges, type StandardFile, type StandardVersion, type StandardWhich } from "../api";
import { passOn } from "../catalogAsk";
import { RequiredList } from "./requiredList";
import { relTime } from "../components";
import { isExternal, kindOf, MarkdownBody, Numbered } from "../fileBody";
import { bodyOf, decisionsOn, originOf, stateWord, titleOf, toCheck, usableOf, type Pattern } from "../libraries";
import { errText, lookHint, lookWord } from "../libraryDialogs";
import { Segmented } from "../pageHead";
import { diffClass } from "./standardAnswer";

const MAIN = "SKILL.md";

/** Fetch again when `key` changes; the old answer goes with the old key. */
function useAsync<T>(key: string, get: () => Promise<T>): { data: T | null; error: string | null } {
  const [st, setSt] = useState<{ key: string; data: T | null; error: string | null }>({ key: "", data: null, error: null });
  useEffect(() => {
    let live = true;
    get()
      .then((data) => live && setSt({ key, data, error: null }))
      .catch((e) => live && setSt({ key, data: null, error: errText(e) }));
    return () => {
      live = false;
    };
    // `key` names what `get` fetches.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  return st.key === key ? st : { data: null, error: null };
}

export function Chip({ p }: { p: Pattern }) {
  const cls = p.state === "draft" ? "waiting" : p.state === "accepted" || p.state === "published" ? "busy" : "idle";
  return <span className={`chip ${cls}`}>{stateWord(p)}</span>;
}

function Diff({ text, label }: { text: string; label: string }) {
  return (
    <pre className="tool-diff std-diff" tabIndex={0} aria-label={label}>
      {text.trimEnd().split("\n").map((l, i) => (
        <span key={i} className={diffClass(l)}>{`${l}\n`}</span>
      ))}
    </pre>
  );
}

export function Body({ text }: { text: string }) {
  return (
    <MarkdownBody
      text={text}
      img={(src, alt) => <span className="mono-meta">{alt || src}</span>}
      link={(href, children) =>
        isExternal(href) && !href.startsWith("#") ? (
          <a href={href} target="_blank" rel="noreferrer">
            {children}
          </a>
        ) : (
          <code>{children}</code>
        )
      }
    />
  );
}

function Whole({ lib, which, file }: { lib: string; which: StandardWhich; file: StandardFile }) {
  const { data, error } = useAsync(`${file.sha}:${file.path}`, async () => {
    const t = await (await api.libraryFile(lib, which, file.path)).text();
    return { text: t.includes("\u0000") ? null : t };
  });
  if (error) return <div className="error-text">{error}</div>;
  if (!data) return <div className="mono-meta">reading {file.path}…</div>;
  if (data.text === null) return <p className="np-hint">This file isn't text ({file.size} bytes).</p>;
  if (kindOf("", file.path) === "markdown") return <Body text={data.text} />;
  return (
    <div className="lib-code">
      <Numbered text={data.text} />
    </div>
  );
}

function FromSource({ lib, draft, file }: { lib: string; draft: string; file: StandardFile }) {
  const { data, error } = useAsync(`${file.sha}:${file.from}`, () => api.libraryOrigin(lib, draft, file.path));
  if (error) return <div className="error-text">{error}</div>;
  if (!data) return <div className="mono-meta">reading the original…</div>;
  if (data.unreadable) return <p className="np-hint">The original can't be read, so there's no comparison: {data.unreadable}</p>;
  if (data.same) return <p className="np-hint">Nothing changed. It's the same as the original.</p>;
  if (data.diff == null) return <p className="np-hint">It changed, and it isn't text.</p>;
  return <Diff text={data.diff} label={`what changed in ${file.path} from its source`} />;
}

function Files({ lib, which, files, draft }: { lib: string; which: StandardWhich; files: StandardFile[]; draft?: string }) {
  const [path, setPath] = useState(files[0]?.path ?? "");
  const [how, setHow] = useState<"change" | "whole">("change");
  const f = files.find((x) => x.path === path) ?? files[0];
  if (!f) return null;
  const compare = !!draft && !!f.from;
  const o = f.from ? originOf(f.from) : null;
  return (
    <section>
      <h3>Files</h3>
      <div className="lib-files" role="group" aria-label="files">
        {files.map((x) => (
          <button key={x.path} type="button" className={`btn ghost sm mono${x === f ? " on" : ""}`} aria-pressed={x === f} onClick={() => setPath(x.path)}>
            {x.path}
          </button>
        ))}
      </div>
      <div className="lib-file-head">
        <span className="mono-meta">
          {o ? (
            <>
              copied from {o.path} in {o.repo} on {o.node}, commit {o.commit}
              {o.uncommitted ? ", with changes that weren't committed" : ""}
            </>
          ) : f.from ? (
            `copied from ${f.from}`
          ) : draft ? (
            "written for the library, not copied"
          ) : null}
        </span>
        {compare && (
          <Segmented
            label="how to show the file"
            value={how}
            onChange={setHow}
            items={[
              { id: "change" as const, label: "What changed" },
              { id: "whole" as const, label: "Whole file" },
            ]}
          />
        )}
      </div>
      {compare && how === "change" ? <FromSource lib={lib} draft={draft} file={f} /> : <Whole lib={lib} which={which} file={f} />}
    </section>
  );
}

function VersionChange({ lib, p }: { lib: string; p: Pattern }) {
  const draft = p.draft!;
  const { data, error } = useAsync<Pick<StandardChanges, "from" | "diff" | "cut">>(`${draft.id}:${draft.edited}`, () => api.libraryDraftChanges(lib, draft.id));
  return (
    <section>
      <h3>What changes from version {p.latest!.version}</h3>
      {error && <div className="error-text">{error}</div>}
      {!data && !error && <div className="mono-meta">comparing…</div>}
      {data && (data.diff.trim() ? <Diff text={data.diff} label="what the draft changes" /> : <p className="np-hint">Nothing. The draft is the same as that version.</p>)}
      {data?.cut && <p className="np-hint">Some files were too long to show here.</p>}
    </section>
  );
}

/** A small form that opens under a button. */
export function Ask({ label, hint, action, danger, onSend, need = false }: { label: string; hint: string; action: string; danger?: boolean; need?: boolean; onSend: (text: string) => Promise<unknown> }) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  if (!open)
    return (
      <button type="button" className="btn ghost sm" onClick={() => setOpen(true)}>
        {label}
      </button>
    );
  return (
    <form
      className="lib-ask"
      onSubmit={(e) => {
        e.preventDefault();
        setBusy(true);
        setErr(null);
        onSend(text.trim())
          .then(() => {
            setOpen(false);
            setText("");
          })
          .catch((x) => setErr(errText(x)))
          .finally(() => setBusy(false));
      }}
    >
      <input value={text} onChange={(e) => setText(e.target.value)} placeholder={hint} aria-label={hint} autoFocus />
      <button type="submit" className={`btn sm${danger ? "" : " primary"}`} disabled={busy || (need && !text.trim())}>
        {action}
      </button>
      <button type="button" className="btn ghost sm" onClick={() => setOpen(false)}>
        Cancel
      </button>
      {err && <div className="error-text">{err}</div>}
    </form>
  );
}

/** What an organization's catalog says, when agents don't get the version. */
const CATALOG: Partial<Record<NonNullable<StandardVersion["catalog"]>, string>> = {
  missing: "The organization's catalog doesn't list it yet, so agents don't get it.",
  other_hash: "The organization's catalog lists another text for this version, so agents don't get this one. To publish yours, publish it as a new version.",
  withdrawn: "The organization withdrew it, so agents don't get it.",
};

function AskCatalog({ lib, label }: { lib: string; label: string }) {
  const [said, setSaid] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <>
      <button
        type="button"
        className="btn ghost sm"
        disabled={busy}
        onClick={() => {
          setBusy(true);
          api
            .libraryAskCatalog(lib)
            .then((r) => passOn(r.catalog))
            .then(() => setSaid("Asked. This page shows it when the organization's catalog arrives."))
            .catch((e) => setSaid(errText(e)))
            .finally(() => setBusy(false));
        }}
      >
        {label}
      </button>
      {said && <span className="np-hint">{said}</span>}
    </>
  );
}

function Versions({ lib, p, admin }: { lib: string; p: Pattern; admin: boolean }) {
  if (!p.versions.length) return null;
  return (
    <section>
      <h3>Versions</h3>
      <ul className="lib-versions">
        {p.versions.map((v: StandardVersion) => (
          <li key={v.version}>
            <div>
              <b>Version {v.version}</b> <span className="mono-meta">{relTime(v.at)} ago, by {v.by.name || v.by.node}</span> {v.withdrawn && <span className="chip chip-error">withdrawn</span>}
              {v.built && <span className="chip busy">a project was built from it</span>}
            </div>
            {v.note && <p>{v.note}</p>}
            {v.built?.note && <p className="np-hint">Built: {v.built.note}</p>}
            {v.withdrawn?.note && <p className="np-hint">Withdrawn: {v.withdrawn.note}</p>}
            {v.catalog && CATALOG[v.catalog] && <p className="np-hint">{CATALOG[v.catalog]}</p>}
            {v.withdrawn && v.catalog === "listed" && <p className="np-hint">The organization's catalog still lists it, so agents in projects that use it still get it.</p>}
            {admin && v.catalog === "missing" && !v.withdrawn && <AskCatalog lib={lib} label="Ask to list it" />}
            {admin && v.catalog === "listed" && v.withdrawn && <AskCatalog lib={lib} label="Ask to withdraw it" />}
            {admin && !v.withdrawn && !v.built && <Ask label="It was built" hint="Which project, if it helps" action="Save" onSend={(note) => api.libraryMark(lib, { name: v.name, version: v.version, what: "built", note })} />}
            {admin && !v.withdrawn && (
              <Ask
                label="Withdraw"
                hint={v.catalog ? "Why? No project starts from it after this, and agents stop getting it." : "Why? No project starts from it after this, and one that has it keeps it."}
                action="Withdraw it"
                danger
                onSend={(note) => api.libraryMark(lib, { name: v.name, version: v.version, what: "withdrawn", note }).then((r) => passOn(r.catalog))}
              />
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

export function PatternView({ lib, p, notes, admin, onBack, onDiscuss, onBuild, back = "All patterns" }: { lib: string; p: Pattern; notes: LibraryNote[]; admin: boolean; onBack: () => void; onDiscuss?: () => void; onBuild?: () => void; back?: string }) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const d = p.draft;
  const written = d ? d.files.length > 0 : p.versions.length > 0;
  const shownVersion = p.latest ?? p.versions[0];
  const which: StandardWhich = d ? { draft: d.id } : { name: p.name, version: shownVersion?.version ?? 1 };
  const files = d ? d.files : (shownVersion?.files ?? []);
  const text = useAsync(written ? `${files.find((f) => f.path === MAIN)?.sha ?? p.key}` : "none", async () => (written ? ((await api.libraryText(lib, which)).text ?? "") : ""));
  const decided = decisionsOn(notes, p.name);
  const checks = toCheck(notes, p.name);
  const check = d?.check;
  const set = (state: "found" | "wanted" | "draft" | "accepted" | "skipped", then?: () => void) => {
    setBusy(true);
    setErr(null);
    api
      .libraryDraft(lib, d!.id, { state })
      .then(then)
      .catch((e) => setErr(errText(e)))
      .finally(() => setBusy(false));
  };
  const others = files.filter((f) => f.path !== MAIN);
  const goes = d ? [] : (shownVersion?.goes_with ?? []);
  let acts: ReactNode = null;
  if (d && admin) {
    const discuss = onDiscuss && (
      <button type="button" className="btn" onClick={onDiscuss}>
        {p.state === "found" ? "Ask about it" : "Ask for a change"}
      </button>
    );
    const skip = (
      <button type="button" className="btn ghost" disabled={busy} onClick={() => set("skipped", onBack)}>
        Not this
      </button>
    );
    acts = {
      found: (
        <>
          <button type="button" className="btn primary" disabled={busy} onClick={() => set("wanted")}>
            Write it up
          </button>
          {discuss}
          {skip}
        </>
      ),
      wanted: (
        <>
          {discuss}
          {skip}
        </>
      ),
      draft: (
        <>
          <button type="button" className="btn primary" disabled={busy || !check?.ok} onClick={() => set("accepted", onBack)} title={check?.ok ? "It's published when you publish the library's accepted patterns." : "Something keeps it from being published. The reasons are above."}>
            Accept
          </button>
          {discuss}
          {skip}
        </>
      ),
      accepted: (
        <>
          <button type="button" className="btn" disabled={busy} onClick={() => set("draft")}>
            Take the acceptance back
          </button>
          {discuss}
        </>
      ),
      skipped: (
        <button type="button" className="btn" disabled={busy} onClick={() => set(written ? "draft" : "found")}>
          Put it back in the list
        </button>
      ),
    }[d.state];
  } else {
    const build = onBuild && usableOf(p.versions) && (
      <button type="button" className="btn" onClick={onBuild} title="An agent builds a small project from it in a new folder, and reports what didn't work.">
        Build a test project
      </button>
    );
    const discuss = onDiscuss && (
      <button type="button" className="btn" onClick={onDiscuss}>
        Ask for a change
      </button>
    );
    if (build || discuss)
      acts = (
        <>
          {build}
          {discuss}
        </>
      );
  }
  return (
    <div className="lib-pattern">
      <button type="button" className="btn ghost sm lib-back" onClick={onBack}>
        ‹ {back}
      </button>
      <header>
        <h2>{p.title}</h2>
        <p>{p.description}</p>
        <div className="lib-chips">
          <Chip p={p} />
          {p.look && (
            <span className="chip idle" title={lookHint}>
              {lookWord}
            </span>
          )}
          {written && !d && <span className="chip idle">{shownVersion?.built ? "a project was built from it" : "no project built from it yet"}</span>}
          <span className="mono-meta">{p.name}</span>
        </div>
      </header>
      {written && checks.length > 0 && (
        <section className="lib-check">
          <p className="np-hint">
            The librarian still has to check the text against what you decided:
          </p>
          <ul>
            {checks.map((n) => (
              <li key={n.id} title={n.text}>
                {n.answer?.text ?? n.text}
              </li>
            ))}
          </ul>
          <p className="np-hint">
            {p.state === "accepted" ? "If the text has to change, your acceptance no longer counts, and the draft waits for you again." : d ? "If the text has to change, the draft here changes." : "If the text has to change, you get a new draft to review."}
          </p>
        </section>
      )}
      {!written && (
        <p className="np-hint">
          {p.state === "wanted" ? "The librarian has it on its list to write." : p.state === "skipped" ? "You said that the library doesn't want it, so the librarian doesn't suggest it again." : "The librarian saw this in a project, and hasn't written it up."}
        </p>
      )}
      {check && !check.ok && (
        <section className="lib-stop">
          <h3>{check.arriving ? "Its files are still on their way" : "What keeps it from being published"}</h3>
          <ul>
            {(check.reasons ?? []).map((r) => (
              <li key={r}>{r}</li>
            ))}
          </ul>
        </section>
      )}
      {check?.ok && !!check.notes?.length && <p className="np-hint">Worth a look: {check.notes.join("; ")}.</p>}
      {d && written && p.latest && <VersionChange lib={lib} p={p} />}
      {written && (
        <section>
          {text.error && <div className="error-text">{text.error}</div>}
          {text.data === null && !text.error ? <div className="mono-meta">reading it…</div> : text.data ? <Body text={bodyOf(text.data)} /> : null}
        </section>
      )}
      {others.length > 0 && <Files key={p.key} lib={lib} which={which} files={others} draft={admin ? d?.id : undefined} />}
      {goes.length > 0 && <p className="np-hint">Goes with: {goes.map((g) => titleOf(undefined, g)).join(", ")}.</p>}
      {admin && (
        <section>
          <h3>What you decided</h3>
          {decided.length > 0 && (
            <ul className="lib-versions">
              {decided.map((n) => (
                <li key={n.id}>
                  {n.what === "question" ? (
                    <>
                      <p className="np-hint">{n.text}</p>
                      <p>{n.answer?.text}</p>
                    </>
                  ) : (
                    <p>{n.text}</p>
                  )}
                  <span className="mono-meta">{relTime(n.answer?.at ?? n.at)} ago{(n.answer ? n.answer.agent : n.agent) ? ", written down by the librarian" : ""}</span>
                </li>
              ))}
            </ul>
          )}
          <Ask label="Decide something about it" hint="for example, use a managed identity, never a stored secret" action="Save" need onSend={(t) => api.libraryNoteAdd(lib, { what: "decision", text: t, touches: [p.name] })} />
        </section>
      )}
      {!d && <RequiredList only={{ library: lib, name: p.name }} />}
      <Versions lib={lib} p={p} admin={admin} />
      {err && <div className="error-text">{err}</div>}
      {acts && <div className="lib-acts">{acts}</div>}
    </div>
  );
}
