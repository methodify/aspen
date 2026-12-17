/* Go to file (PROPOSALS-2026-12-E §E-3): type part of a name or path in
 * an agent's repo and pick from the matches, instead of going down the
 * folders. Used by the agent's Files page and a project's repo view. */
import { useEffect, useRef, useState } from "react";
import { api, type FoundFile } from "./api";

export function GoToFile({ agent, root, onPick, placeholder = "go to file…" }: { agent: string; root?: string; onPick: (f: FoundFile) => void; placeholder?: string }) {
  const [q, setQ] = useState("");
  const [hits, setHits] = useState<FoundFile[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [sel, setSel] = useState(0);
  const [open, setOpen] = useState(false);
  const seq = useRef(0);
  const box = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const needle = q.trim();
    if (needle.length < 2) {
      setHits(null);
      setErr(null);
      return;
    }
    const n = ++seq.current;
    const t = window.setTimeout(() => {
      api
        .filesFind(agent, needle, root, 40)
        .then((r) => {
          if (n !== seq.current) return;
          setHits(r.files);
          setErr(null);
          setSel(0);
        })
        .catch((e) => n === seq.current && setErr(e instanceof Error ? e.message : String(e)));
    }, 180);
    return () => window.clearTimeout(t);
  }, [q, agent, root]);

  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => {
      if (box.current && !box.current.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", close);
    return () => document.removeEventListener("mousedown", close);
  }, [open]);

  const pick = (f: FoundFile) => {
    onPick(f);
    setQ("");
    setHits(null);
    setOpen(false);
  };

  return (
    <div className="gtf" ref={box}>
      <input
        className="fl-filter gtf-input mono"
        type="search"
        value={q}
        placeholder={placeholder}
        aria-label="go to file"
        spellCheck={false}
        onFocus={() => setOpen(true)}
        onChange={(e) => {
          setQ(e.target.value);
          setOpen(true);
        }}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            setQ("");
            setOpen(false);
          } else if (e.key === "ArrowDown" && hits?.length) {
            e.preventDefault();
            setSel((i) => Math.min(hits.length - 1, i + 1));
          } else if (e.key === "ArrowUp" && hits?.length) {
            e.preventDefault();
            setSel((i) => Math.max(0, i - 1));
          } else if (e.key === "Enter" && hits?.[sel]) {
            e.preventDefault();
            pick(hits[sel]);
          }
        }}
      />
      {open && (hits || err) && (
        <div className="gtf-list" role="listbox">
          {err && <div className="mono-meta error-text gtf-empty">{err}</div>}
          {hits && hits.length === 0 && !err && <div className="mono-meta gtf-empty">no file matches “{q.trim()}”</div>}
          {hits?.map((f, i) => {
            const cut = f.rel.lastIndexOf("/");
            return (
              <button
                key={f.rel}
                type="button"
                role="option"
                aria-selected={i === sel}
                className={`gtf-hit${i === sel ? " on" : ""}`}
                onMouseEnter={() => setSel(i)}
                onClick={() => pick(f)}
                title={f.path}
              >
                <span className="mono gtf-name">{f.rel.slice(cut + 1)}</span>
                {cut > 0 && <span className="mono-meta gtf-dir">{f.rel.slice(0, cut)}</span>}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
