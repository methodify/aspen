// Plugins → Skills (PROPOSALS-2026-11-F): the mesh's skill library. Each
// skill reaches the Claude agents it applies to as `aspen:<name>`, without
// a restart.
import { useEffect, useRef, useState } from "react";
import { api, type Board, type LibrarySkill, type SkillScope } from "../api";
import { useAppData } from "../App";
import { ErrorBar } from "../components";
import { Modal } from "../channels";

const NAME_RE = /^[a-z0-9][a-z0-9-]{0,63}$/;

/** The name and description from a SKILL.md's frontmatter, if it has one. */
function frontmatter(text: string): { name?: string; description?: string } {
  const m = /^---\r?\n([\s\S]*?)\r?\n---/.exec(text.trimStart());
  if (!m) return {};
  const get = (k: string) => new RegExp(`^${k}:\\s*(.+)$`, "m").exec(m[1]!)?.[1]?.trim().replace(/^["']|["']$/g, "");
  return { name: get("name"), description: get("description") };
}

function scopeText(s: SkillScope, boards: Board[]): string {
  switch (s.kind) {
    case "everywhere":
      return "every agent";
    case "node":
      return `agents on ${s.value}`;
    case "repo":
      return `agents in #${s.value}`;
    case "project":
      return `members of ${boards.find((b) => b.id === s.value)?.name ?? s.value}`;
    case "agent":
      return `@${s.value}`;
  }
}

/** The Skills tab. The page head carries the filter (`q`) and the New skill
 *  and Import SKILL.md actions, which this section watches as counts. */
export function SkillsSection({ q = "", newSkill = 0, importSkill = 0, onChanged }: { q?: string; newSkill?: number; importSkill?: number; onChanged?: () => void }) {
  const [skills, setSkills] = useState<LibrarySkill[]>([]);
  const [boards, setBoards] = useState<Board[]>([]);
  const [editing, setEditing] = useState<LibrarySkill | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [removeAsk, setRemoveAsk] = useState<string | null>(null);
  const file = useRef<HTMLInputElement | null>(null);
  const load = () =>
    Promise.all([api.librarySkills(), api.boards().catch(() => [] as Board[])])
      .then(([s, b]) => {
        setSkills(s);
        setBoards(b.filter((x) => !x.deleted && !x.query));
      })
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)));
  const changed = () => {
    void load();
    onChanged?.();
  };
  useEffect(() => {
    void load();
  }, []);
  // The head's actions: a press after this section mounted.
  const seen = useRef({ newSkill, importSkill });
  useEffect(() => {
    if (newSkill !== seen.current.newSkill) setEditing(blank());
    if (importSkill !== seen.current.importSkill) file.current?.click();
    seen.current = { newSkill, importSkill };
  }, [newSkill, importSkill]);
  const needle = q.trim().toLowerCase();
  const shown = needle ? skills.filter((s) => `${s.name} ${s.description ?? ""}`.toLowerCase().includes(needle)) : skills;
  const blank = (): LibrarySkill => ({ id: `s-${Date.now().toString(36)}`, name: "", description: "", body: "", scopes: [{ kind: "everywhere" }], updated_at: 0 });
  const importFile = async (f: File) => {
    const text = await f.text();
    const fm = frontmatter(text);
    setEditing({ ...blank(), name: fm.name ?? f.name.replace(/\.md$/i, "").toLowerCase().replace(/[^a-z0-9-]+/g, "-"), description: fm.description ?? "", body: text });
  };
  return (
    <>
      <p className="page-lede">
        Skills in this library reach every Claude agent they apply to, on every node, as <code>aspen:&lt;name&gt;</code>. A change reaches running
        agents without a restart. Codex agents don't take skills yet.
      </p>
      <ErrorBar error={err} />
      <div className="mk-list">
        {shown.map((s) => (
          <div className="mk-row" key={s.id}>
            <span className="mono mk-name">{s.name}</span>
            <span className="mono-meta">
              {s.description ? `${s.description.slice(0, 90)}${s.description.length > 90 ? "…" : ""} · ` : ""}
              {(s.scopes.length ? s.scopes : [{ kind: "everywhere" } as SkillScope]).map((x) => scopeText(x, boards)).join(", ")}
            </span>
            <span className="spacer" />
            <button className="btn sm" onClick={() => setEditing(s)}>edit</button>
            {removeAsk === s.id ? (
              <span className="inline-confirm">
                <span className="mono-meta">delete {s.name}? Running agents that have it reload without it right away.</span>
                <button className="btn sm" onClick={() => void api.deleteLibrarySkill(s.id).then(() => (setRemoveAsk(null), changed())).catch((e) => setErr(String(e)))}>delete</button>
                <button className="btn sm" onClick={() => setRemoveAsk(null)}>keep</button>
              </span>
            ) : (
              <button className="btn ghost sm" onClick={() => setRemoveAsk(s.id)}>delete…</button>
            )}
          </div>
        ))}
        {skills.length === 0 && <div className="dim mk-empty">No skills yet. To add one, use <b>New skill</b> or <b>Import SKILL.md</b>.</div>}
        {skills.length > 0 && shown.length === 0 && <div className="dim mk-empty">No skill matches.</div>}
      </div>
      <input
        ref={file}
        type="file"
        accept=".md,text/markdown,text/plain"
        hidden
        onChange={(e) => {
          const f = e.target.files?.[0];
          e.target.value = "";
          if (f) void importFile(f);
        }}
      />
      {editing && (
        <Modal guard title={editing.name && skills.some((x) => x.id === editing.id) ? `Edit ${editing.name}` : "New skill"} onClose={() => setEditing(null)}>
          <SkillEditor
            skill={editing}
            boards={boards}
            taken={skills.filter((x) => x.id !== editing.id).map((x) => x.name)}
            onClose={() => setEditing(null)}
            onSaved={async () => {
              setEditing(null);
              changed();
            }}
          />
        </Modal>
      )}
    </>
  );
}

function SkillEditor({ skill, boards, taken, onClose, onSaved }: { skill: LibrarySkill; boards: Board[]; taken: string[]; onClose: () => void; onSaved: () => void | Promise<void> }) {
  const { agents } = useAppData();
  const [name, setName] = useState(skill.name);
  const [description, setDescription] = useState(skill.description ?? "");
  const [body, setBody] = useState(skill.body ?? "");
  const [scopes, setScopes] = useState<SkillScope[]>(skill.scopes.length ? skill.scopes : [{ kind: "everywhere" }]);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const nodes = [...new Set(agents.map((a) => a.node).filter(Boolean))].sort();
  const repos = [...new Set(agents.map((a) => a.channel).filter(Boolean))].sort();
  const everywhere = scopes.some((s) => s.kind === "everywhere");
  const save = async () => {
    const n = name.trim();
    if (!NAME_RE.test(n)) return setErr("A skill name uses lowercase letters, digits and hyphens, for example house-writing-style.");
    if (taken.includes(n)) return setErr(`A skill named ${n} already exists.`);
    if (!body.trim()) return setErr("Add the skill's text (its SKILL.md).");
    setBusy(true);
    setErr(null);
    try {
      await api.putLibrarySkill(skill.id, { name: n, description: description.trim(), body, scopes: everywhere ? [] : scopes });
      await onSaved();
    } catch (e) {
      setErr(e instanceof Error ? e.message : "save failed");
    } finally {
      setBusy(false);
    }
  };
  const setScope = (i: number, s: SkillScope) => setScopes((xs) => xs.map((x, j) => (j === i ? s : x)));
  return (
    <form
      className="tpl-editor"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <ErrorBar error={err} />
      <div className="grid cols">
        <label className="pl-field">
          <span className="label">Name</span>
          <input className="mono" value={name} onChange={(e) => setName(e.target.value)} placeholder="house-writing-style" spellCheck={false} />
        </label>
        <label className="pl-field">
          <span className="label">Description (when an agent uses it)</span>
          <input value={description} onChange={(e) => setDescription(e.target.value)} placeholder="Use when writing anything the operator reads." />
        </label>
      </div>
      <div className="pl-field">
        <span className="label">Applies to</span>
        {scopes.map((s, i) => (
          <div key={i} className="sk-scope">
            <select value={s.kind} onChange={(e) => setScope(i, { kind: e.target.value as SkillScope["kind"] })}>
              <option value="everywhere">every agent</option>
              <option value="node">agents on a node</option>
              <option value="repo">agents in a repo</option>
              <option value="project">members of a project</option>
              <option value="agent">one agent</option>
            </select>
            {s.kind === "node" && (
              <select value={s.value ?? ""} onChange={(e) => setScope(i, { ...s, value: e.target.value })}>
                <option value="">choose a node…</option>
                {nodes.map((n) => <option key={n} value={n}>{n}</option>)}
              </select>
            )}
            {s.kind === "repo" && (
              <select value={s.value ?? ""} onChange={(e) => setScope(i, { ...s, value: e.target.value })}>
                <option value="">choose a repo…</option>
                {repos.map((r) => <option key={r} value={r}>#{r}</option>)}
              </select>
            )}
            {s.kind === "project" && (
              <select value={s.value ?? ""} onChange={(e) => setScope(i, { ...s, value: e.target.value })}>
                <option value="">choose a project…</option>
                {boards.map((b) => <option key={b.id} value={b.id}>{b.name}</option>)}
              </select>
            )}
            {s.kind === "agent" && (
              <select value={s.value ?? ""} onChange={(e) => setScope(i, { ...s, value: e.target.value })}>
                <option value="">choose an agent…</option>
                {agents.map((a) => <option key={a.name} value={a.address ?? a.name}>@{a.address ?? a.name}</option>)}
              </select>
            )}
            {scopes.length > 1 && (
              <button type="button" className="btn ghost sm" onClick={() => setScopes((xs) => xs.filter((_, j) => j !== i))} aria-label="remove this scope">×</button>
            )}
          </div>
        ))}
        {!everywhere && (
          <button type="button" className="btn ghost sm sk-more" onClick={() => setScopes((xs) => [...xs, { kind: "repo" }])}>
            + another place
          </button>
        )}
      </div>
      <label className="pl-field">
        <span className="label">SKILL.md</span>
        <textarea className="mono" rows={16} value={body} onChange={(e) => setBody(e.target.value)} placeholder={"# House style\n\nWrite like a knowledgeable colleague…"} />
        <span className="mono-meta">Without frontmatter, Aspen adds one from the name and description.</span>
      </label>
      <div className="pl-dialog-actions">
        <button type="button" className="btn ghost" onClick={onClose} disabled={busy}>Cancel</button>
        <button type="submit" className="btn primary" disabled={busy}>{busy ? "Saving…" : "Save skill"}</button>
      </div>
    </form>
  );
}
