/* Changes (PROPOSALS-2026-12-F §F4): an agent's repo changes as git sees
 * them, read-only. Uncommitted (against HEAD, new files included), or the
 * branch against its base. "This session" narrows to files the agent
 * edited since it started. A diff loads when its file is opened. Select
 * lines (tap a line, then shift-tap or tap another to extend) and quote
 * them into the agent's composer. */
import { useEffect, useMemo, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router-dom";
import { api, type ChangeDiff, type ChangeList, type ChangeSource, type ChangedFile } from "../api";
import { ErrorBar } from "../components";
import { scoped } from "../profiles";
import "./changes.css";

interface DiffLine {
  kind: "add" | "del" | "ctx" | "hunk" | "meta";
  text: string;
  /** Line number on the new side (old side for a deleted line). */
  n: number | null;
}

/** Unified diff text → lines with their numbers. */
export function parseDiff(diff: string): DiffLine[] {
  const out: DiffLine[] = [];
  let oldN = 0;
  let newN = 0;
  let inHunk = false;
  for (const raw of diff.split("\n")) {
    const m = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(raw);
    if (m) {
      oldN = parseInt(m[1]!, 10);
      newN = parseInt(m[2]!, 10);
      inHunk = true;
      out.push({ kind: "hunk", text: raw, n: null });
      continue;
    }
    if (!inHunk) {
      // git's header (diff --git, index, ---, +++) says nothing the row
      // doesn't; keep only what it says about binary files.
      if (raw.startsWith("Binary files")) out.push({ kind: "meta", text: raw, n: null });
      continue;
    }
    if (raw.startsWith("+")) out.push({ kind: "add", text: raw, n: newN++ });
    else if (raw.startsWith("-")) out.push({ kind: "del", text: raw, n: oldN++ });
    else if (raw.startsWith("\\")) out.push({ kind: "meta", text: raw, n: null });
    else if (raw !== "" || out.length) {
      out.push({ kind: "ctx", text: raw, n: newN });
      oldN++;
      newN++;
    }
  }
  while (out.length && out[out.length - 1]!.kind === "ctx" && out[out.length - 1]!.text === "") out.pop();
  return out;
}

/** The quote put in the composer: file, lines, and a fenced diff. */
export function quoteOf(path: string, source: ChangeSource, lines: DiffLine[]): string {
  const nums = lines.map((l) => l.n).filter((n): n is number => n !== null);
  const range = nums.length ? (Math.min(...nums) === Math.max(...nums) ? `line ${nums[0]}` : `lines ${Math.min(...nums)}–${Math.max(...nums)}`) : "";
  const body = lines.map((l) => l.text).join("\n");
  return `\`${path}\`${range ? ` ${range}` : ""} (${source === "branch" ? "on the branch" : "uncommitted"}):\n\`\`\`diff\n${body}\n\`\`\`\n`;
}

const STATUS_WORD: Record<string, string> = { M: "changed", A: "added", D: "deleted", R: "renamed", C: "copied", "?": "new" };

function FileDiff({ name, source, f, onQuote }: { name: string; source: ChangeSource; f: ChangedFile; onQuote: (text: string) => void }) {
  const [d, setD] = useState<ChangeDiff | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [sel, setSel] = useState<[number, number] | null>(null);
  useEffect(() => {
    let off = false;
    api
      .changesDiff(name, source, f.path)
      .then((r) => !off && setD(r))
      .catch((e) => !off && setErr(String(e)));
    return () => {
      off = true;
    };
  }, [name, source, f.path]);
  const lines = useMemo(() => (d ? parseDiff(d.diff) : []), [d]);
  if (err) return <div className="error-text mono-meta">{err}</div>;
  if (!d) return <div className="mono-meta chg-loading">reading the diff…</div>;
  if (f.binary) return <div className="mono-meta chg-loading">a binary file: no text diff</div>;
  const pick = (i: number, extend: boolean) => {
    if (lines[i]!.kind === "hunk" || lines[i]!.kind === "meta") return;
    if (sel && (extend || (sel[0] === sel[1] && i !== sel[0]))) setSel([Math.min(sel[0], i), Math.max(sel[1], i)]);
    else if (sel && sel[0] === i && sel[1] === i) setSel(null);
    else setSel([i, i]);
  };
  const chosen = sel ? lines.slice(sel[0], sel[1] + 1).filter((l) => l.kind !== "hunk" && l.kind !== "meta") : [];
  return (
    <div className="chg-diff">
      {sel && (
        <div className="chg-selbar">
          <span className="mono-meta">{chosen.length} line{chosen.length === 1 ? "" : "s"} selected</span>
          <button className="btn sm" onClick={() => onQuote(quoteOf(f.path, source, chosen))}>quote in the composer</button>
          <button className="btn ghost sm" onClick={() => setSel(null)}>clear</button>
        </div>
      )}
      <div className="chg-lines mono" role="list">
        {lines.map((l, i) => (
          <div
            key={i}
            role="listitem"
            className={`chg-line ${l.kind}${sel && i >= sel[0] && i <= sel[1] && l.kind !== "hunk" && l.kind !== "meta" ? " sel" : ""}`}
            onClick={(e) => pick(i, e.shiftKey)}
          >
            <span className="chg-n">{l.n ?? ""}</span>
            <span className="chg-t">{l.text || " "}</span>
          </div>
        ))}
      </div>
      {d.truncated && <div className="mono-meta chg-loading">The diff is {Math.round(d.size / 1024)} KB; the first 512 KB are shown.</div>}
    </div>
  );
}

export default function Changes() {
  const { name = "" } = useParams();
  const nav = useNavigate();
  const [params, setParams] = useSearchParams();
  const source: ChangeSource = params.get("source") === "branch" ? "branch" : "uncommitted";
  const mine = params.get("mine") === "1";
  const [data, setData] = useState<ChangeList | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [open, setOpen] = useState<Set<string>>(new Set());
  const [tick, setTick] = useState(0);
  useEffect(() => {
    let off = false;
    setData(null);
    setErr(null);
    api
      .changes(name, source)
      .then((r) => !off && setData(r))
      .catch((e) => !off && setErr(String(e)));
    return () => {
      off = true;
    };
  }, [name, source, tick]);
  const set = (k: string, v: string | null) => {
    const p = new URLSearchParams(params);
    if (v === null) p.delete(k);
    else p.set(k, v);
    setParams(p, { replace: true });
  };
  const touched = useMemo(() => new Set(data?.touched ?? []), [data]);
  const files = (data?.files ?? []).filter((f) => !mine || touched.has(f.path));
  const quote = (text: string) => {
    const key = scoped(`aspen.draft.${name}`);
    try {
      const cur = localStorage.getItem(key) ?? "";
      const next = cur ? `${cur.replace(/\s+$/, "")}\n\n${text}` : text;
      localStorage.setItem(key, next);
      window.dispatchEvent(new CustomEvent("aspen:draft", { detail: { key, draft: next } }));
    } catch {
      /* storage unavailable */
    }
    nav(`/session/${encodeURIComponent(name)}`);
  };
  const totals = files.reduce((t, f) => ({ a: t.a + f.added, d: t.d + f.deleted }), { a: 0, d: 0 });
  return (
    <div className="page changes-page">
      <div className="view-head">
        <Link className="mono-meta" to={`/session/${encodeURIComponent(name)}`}>
          ← @{name.split("@")[0]}
        </Link>
        <span className="mono">changes</span>
        {data?.branch && <span className="mono-meta">on {data.branch}{source === "branch" && data.base ? ` · against ${data.base}` : ""}</span>}
        <span style={{ flex: 1 }} />
        <span className="seg" role="tablist">
          {(["uncommitted", "branch"] as ChangeSource[]).map((s) => (
            <button key={s} className={source === s ? "on" : ""} onClick={() => set("source", s === "uncommitted" ? null : s)}>
              {s}
            </button>
          ))}
        </span>
        <button
          className={`btn ghost sm${mine ? " on" : ""}`}
          aria-pressed={mine}
          disabled={!data?.live}
          onClick={() => set("mine", mine ? null : "1")}
          title={data?.live ? "Only files this agent edited since it started" : "The agent isn't running: there is no session to narrow to"}
        >
          this session
        </button>
        <button className="btn ghost sm" onClick={() => setTick((n) => n + 1)} title="Read the changes again">refresh</button>
      </div>
      <ErrorBar error={err} />
      {!data && !err && <div className="mono-meta chg-empty">reading git…</div>}
      {data && (
        <div className="chg-sum mono-meta">
          {files.length} file{files.length === 1 ? "" : "s"}
          {totals.a || totals.d ? ` · +${totals.a} −${totals.d}` : ""}
          {data.total > data.files.length ? ` · the first ${data.files.length} of ${data.total}` : ""}
          {mine ? " · edited this session" : ""}
        </div>
      )}
      {data && files.length === 0 && (
        <div className="chg-empty mono-meta">
          {mine ? "No changed file was edited by this session." : source === "branch" ? "The branch has no commits beyond its base." : "Nothing uncommitted."}
        </div>
      )}
      <div className="chg-files">
        {files.map((f) => {
          const isOpen = open.has(f.path);
          return (
            <div key={f.path} className={`chg-file${isOpen ? " open" : ""}`}>
              <button
                className="chg-row"
                onClick={() =>
                  setOpen((s) => {
                    const n = new Set(s);
                    if (n.has(f.path)) n.delete(f.path);
                    else n.add(f.path);
                    return n;
                  })
                }
                aria-expanded={isOpen}
              >
                <span className={`chg-st st-${f.status === "?" ? "new" : f.status}`} title={STATUS_WORD[f.status] ?? f.status}>{f.status === "?" ? "+" : f.status}</span>
                <span className="chg-path mono" title={f.old_path ? `${f.old_path} → ${f.path}` : f.path}>
                  {f.old_path ? `${f.old_path} → ` : ""}
                  {f.path}
                </span>
                {touched.has(f.path) && <span className="chip chg-mine" title="edited this session">session</span>}
                <span className="chg-counts mono-meta">
                  {f.binary ? "binary" : (
                    <>
                      <span className="chg-add">+{f.added}</span> <span className="chg-del">−{f.deleted}</span>
                    </>
                  )}
                </span>
              </button>
              {isOpen && <FileDiff name={name} source={source} f={f} onQuote={quote} />}
            </div>
          );
        })}
      </div>
    </div>
  );
}
