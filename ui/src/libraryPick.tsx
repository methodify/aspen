// Patterns to start a project from, in the New project dialog
// (docs/LIBRARIES.md).
import { useEffect, useState } from "react";
import { api, type StandardVersion } from "./api";
import { missingFriends, titleOf, usableOf, useCollections, useLibraries, type PickedStandard } from "./libraries";
import { errText } from "./libraryDialogs";

/** `used`: the patterns a project has already, when it isn't a new one. */
export function PatternPick({ mesh, first, value, test, used, onChange }: { mesh?: string; first?: string; value: PickedStandard[]; test?: boolean; used?: PickedStandard[]; onChange: (v: PickedStandard[]) => void }) {
  const { libraries } = useLibraries();
  const collections = useCollections(libraries);
  const usable = [
    ...libraries.filter((l) => l.standards > 0 && (!mesh || !l.mesh || l.mesh === mesh)),
    ...collections.filter((c) => c.patterns.length > 0 && (!mesh || c.org === mesh)),
  ].sort((a, b) => Number(b.id === first) - Number(a.id === first) || a.name.localeCompare(b.name));
  const [open, setOpen] = useState<string | null>(first ?? null);
  const [read, setHeld] = useState<Record<string, StandardVersion[]>>({});
  const [err, setErr] = useState<string | null>(null);
  // A collection comes with its patterns.
  const held: Record<string, StandardVersion[]> = { ...Object.fromEntries(collections.map((c) => [c.id, c.patterns])), ...read };
  const wants = open && !held[open] && libraries.some((l) => l.id === open) ? open : null;
  useEffect(() => {
    if (!wants) return;
    let live = true;
    api
      .library(wants)
      .then((v) => {
        const latest = v.standards.flatMap((s) => usableOf(s.versions) ?? []).sort((a, b) => titleOf(a.title, a.name).localeCompare(titleOf(b.title, b.name)));
        if (live) setHeld((h) => ({ ...h, [wants]: latest }));
      })
      .catch((e) => live && setErr(errText(e)));
    return () => {
      live = false;
    };
  }, [wants]);
  if (!usable.length) return null;
  const has = (lib: string, name: string) => value.some((x) => x.library === lib && x.name === name);
  const pick = (lib: string, v: StandardVersion): PickedStandard => ({ library: lib, name: v.name, version: v.version });
  const isUsed = (lib: string, name: string) => !!used?.some((x) => x.library === lib && x.name === name);
  const friends = missingFriends(value, held).filter((f) => !isUsed(f.library, f.v.name));
  return (
    <div className="np-field">
      <span className="label">{used ? "Library" : "Start from"}</span>
      <div className="lib-files" role="group" aria-label="libraries">
        {usable.map((l) => {
          const n = value.filter((x) => x.library === l.id).length;
          return (
            <button key={l.id} type="button" className={`btn ghost sm${open === l.id ? " on" : ""}`} aria-expanded={open === l.id} onClick={() => setOpen(open === l.id ? null : l.id)}>
              {l.name}
              {n > 0 ? ` · ${n}` : ""}
            </button>
          );
        })}
      </div>
      {open && usable.some((l) => l.id === open) && (
        <div className="lib-pick">
          {!held[open] && !err && <span className="mono-meta">reading the library…</span>}
          {held[open]?.length === 0 && <span className="np-hint">No project can start from this library yet. An organization's library offers only the versions that its catalog lists.</span>}
          {(held[open] ?? []).map((v) => (
            <label key={v.name} className="lib-check">
              <input type="checkbox" checked={isUsed(open, v.name) || has(open, v.name)} disabled={isUsed(open, v.name)} onChange={() => onChange(has(open, v.name) ? value.filter((x) => !(x.library === open && x.name === v.name)) : [...value, pick(open, v)])} />
              <span>
                {titleOf(v.title, v.name)}
                {isUsed(open, v.name) && <span className="mono-meta"> in use</span>}
                <span className="np-hint">{v.description}</span>
              </span>
            </label>
          ))}
        </div>
      )}
      {friends.length > 0 && (
        <div className="lib-files">
          <span className="np-hint">What you picked goes with {friends.map((f) => titleOf(f.v.title, f.v.name)).join(", ")}.</span>
          <button type="button" className="btn sm" onClick={() => onChange([...value, ...friends.map((f) => pick(f.library, f.v))])}>
            Add {friends.length === 1 ? "it" : "them"}
          </button>
        </div>
      )}
      {err && <div className="error-text">{err}</div>}
      <span className="np-hint">
        {test
          ? "The agent builds the smallest project that shows whether the pattern works, and reports what was missing or wrong. It runs on your plan, and asks before it runs commands as any agent does."
          : used
            ? "The agents of this project hear of what you add, and can read it from then on."
            : "The first agent reads the patterns you pick, and asks you what they leave to the project. Leave them out for a project that starts from nothing."}
      </span>
    </div>
  );
}
