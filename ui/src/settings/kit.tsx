// What a settings section is made of: cards of rows, and controls that
// save as soon as they change. A control that can't save goes back to what
// it was and says why.
import { createContext, useContext, useEffect, useId, useRef, useState, type ReactNode } from "react";
import { useNavigate } from "react-router-dom";
import { Segmented } from "../pageHead";
import { CATALOG, labelOf, matches, settingPath, type SettingId } from "./catalog";
import "./settings.css";

export const errText = (e: unknown): string => (e instanceof Error ? e.message : String(e));

/** What the page looks for, and the row its address names. */
export const Find = createContext<{ q: string; at: string | null }>({ q: "", at: null });

const RowName = createContext("");

export function Card({ title, children }: { title?: string; children: ReactNode }) {
  return (
    <section className="set-card">
      {title && <h3>{title}</h3>}
      {children}
    </section>
  );
}

/** One setting: its name, what it does, and its control. `off` says why it
 *  can't be changed here. */
export function Row({ id, help, off, wide, children }: { id: SettingId; help?: ReactNode; off?: ReactNode; wide?: boolean; children?: ReactNode }) {
  const { q, at } = useContext(Find);
  const ref = useRef<HTMLDivElement>(null);
  const here = at === id && !q;
  useEffect(() => {
    if (here) ref.current?.scrollIntoView({ block: "center" });
  }, [here]);
  if (q && !matches(id, q)) return null;
  return (
    <div ref={ref} className={`set-row${wide ? " wide" : ""}${here ? " here" : ""}`} data-setting={id}>
      <div className="set-what">
        <span className="set-name">{labelOf(id)}</span>
        {help && <p>{help}</p>}
        {off && <p className="set-why">{off}</p>}
      </div>
      <div className="set-ctl">
        <RowName.Provider value={labelOf(id)}>{children}</RowName.Provider>
      </div>
    </div>
  );
}

/** A part of a section that is more than one control. Search shows a way
 *  to it in its place. */
export function Block({ id, children }: { id: SettingId; children: ReactNode }) {
  const { q, at } = useContext(Find);
  const nav = useNavigate();
  const ref = useRef<HTMLDivElement>(null);
  const here = at === id && !q;
  useEffect(() => {
    if (here) ref.current?.scrollIntoView({ block: "start" });
  }, [here]);
  if (q)
    return matches(id, q) ? (
      <Card>
        <Row id={id}>
          <button type="button" className="btn" onClick={() => nav(settingPath(id))}>Show</button>
        </Row>
      </Card>
    ) : null;
  return (
    <div ref={ref} className="set-block" data-setting={id}>
      {children}
    </div>
  );
}

/** Whether search is on, for what isn't a setting (a lead, a picker). */
export const useSearching = (): boolean => useContext(Find).q !== "";

type Save<T> = (v: T) => unknown;

/** The value on show, and what came of saving it. `save` may answer with
 *  words to show in place of "Saved". */
function useSaving<T>(value: T, save: Save<T>) {
  const [draft, setDraft] = useState<{ v: T } | null>(null);
  const [said, setSaid] = useState<{ text: string; bad?: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  const key = JSON.stringify(value) ?? "";
  useEffect(() => setDraft(null), [key]);
  useEffect(() => {
    if (said?.text !== "Saved") return;
    const t = window.setTimeout(() => setSaid(null), 2500);
    return () => window.clearTimeout(t);
  }, [said]);
  const set = async (v: T) => {
    setDraft({ v });
    setSaid(null);
    setBusy(true);
    try {
      const r = await save(v);
      setSaid({ text: typeof r === "string" ? r : "Saved" });
    } catch (e) {
      setDraft(null);
      setSaid({ text: `Not saved: ${errText(e)}`, bad: true });
    } finally {
      setBusy(false);
    }
  };
  return { shown: draft ? draft.v : value, set, busy, said };
}

function Said({ said }: { said: { text: string; bad?: boolean } | null }) {
  return (
    <span role="status" className={`set-said${said?.bad ? " bad" : ""}`}>
      {said?.text}
    </span>
  );
}

export function Switch({ on, save, disabled }: { on: boolean; save: Save<boolean>; disabled?: boolean }) {
  const label = useContext(RowName);
  const s = useSaving(on, save);
  return (
    <>
      <Said said={s.said} />
      <label className="mesh-switch set-switch">
        <input type="checkbox" role="switch" aria-label={label} checked={s.shown} disabled={disabled || s.busy} onChange={(e) => void s.set(e.target.checked)} />
      </label>
    </>
  );
}

export function Pick<T extends string>({ value, options, save, disabled }: { value: T; options: [T, string, boolean?][]; save: Save<T>; disabled?: boolean }) {
  const label = useContext(RowName);
  const s = useSaving(value, save);
  return (
    <>
      <Said said={s.said} />
      <select aria-label={label} value={s.shown} disabled={disabled || s.busy} onChange={(e) => void s.set(e.target.value as T)}>
        {options.map(([v, name, off]) => (
          <option key={v} value={v} disabled={off}>{name}</option>
        ))}
      </select>
    </>
  );
}

export function Choose<T extends string>({ value, options, save }: { value: T; options: [T, string][]; save: Save<T> }) {
  const label = useContext(RowName);
  const s = useSaving(value, save);
  return (
    <>
      <Said said={s.said} />
      <Segmented<T> label={label} value={s.shown} onChange={(v) => void s.set(v)} items={options.map(([id, l]) => ({ id, label: l }))} />
    </>
  );
}

/** Saved when you leave the field or press Enter. */
export function Text({ value, save, placeholder, mono, disabled }: { value: string; save: Save<string>; placeholder?: string; mono?: boolean; disabled?: boolean }) {
  const label = useContext(RowName);
  const s = useSaving(value, save);
  const [typed, setTyped] = useState<string | null>(null);
  const done = () => {
    if (typed === null) return;
    const v = typed.trim();
    setTyped(null);
    if (v !== s.shown) void s.set(v);
  };
  return (
    <>
      <input
        className={mono ? "mono" : undefined}
        aria-label={label}
        value={typed ?? s.shown}
        placeholder={placeholder}
        disabled={disabled}
        spellCheck={false}
        onChange={(e) => setTyped(e.target.value)}
        onBlur={done}
        onKeyDown={(e) => {
          if (e.key === "Enter") done();
          if (e.key === "Escape" && typed !== null) {
            e.stopPropagation();
            setTyped(null);
          }
        }}
      />
      <Said said={s.said} />
    </>
  );
}

/** Several of a set. */
export function Chips({ on, options, save, disabled }: { on: string[]; options: { id: string; label: string; hint?: string }[]; save: Save<string[]>; disabled?: boolean }) {
  const label = useContext(RowName);
  const s = useSaving(on, save);
  const id = useId();
  return (
    <div className="set-chips" role="group" aria-label={label}>
      {options.map((o) => {
        const sel = s.shown.includes(o.id);
        return (
          <label key={o.id} className={`chip kind-toggle${sel ? "" : " off"}`} title={o.hint} htmlFor={`${id}-${o.id}`}>
            <input
              id={`${id}-${o.id}`}
              type="checkbox"
              checked={sel}
              disabled={disabled || s.busy}
              onChange={(e) => void s.set(e.target.checked ? [...s.shown, o.id] : s.shown.filter((x) => x !== o.id))}
            />
            {o.label}
          </label>
        );
      })}
      <Said said={s.said} />
    </div>
  );
}

/** Something to do, as a button that says how it went. */
export function Act({ label, run, disabled }: { label: string; run: () => Promise<unknown>; disabled?: boolean }) {
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState<{ text: string; bad?: boolean } | null>(null);
  return (
    <>
      <Said said={said} />
      <button
        type="button"
        className="btn"
        disabled={busy || disabled}
        onClick={async () => {
          setBusy(true);
          setSaid(null);
          try {
            const r = await run();
            if (typeof r === "string") setSaid({ text: r });
          } catch (e) {
            setSaid({ text: errText(e), bad: true });
          } finally {
            setBusy(false);
          }
        }}
      >
        {label}
      </button>
    </>
  );
}

/** The one of several that the section below is about. */
export function Which({ label, value, options, onPick, children }: { label: string; value: string; options: [string, string][]; onPick: (v: string) => void; children?: ReactNode }) {
  return (
    <div className="set-which">
      <label>
        {label}
        <select value={value} onChange={(e) => onPick(e.target.value)}>
          {options.map(([v, name]) => (
            <option key={v} value={v}>{name}</option>
          ))}
        </select>
      </label>
      {children}
    </div>
  );
}

/** Whether search has anything in a section. */
export const sectionHas = (section: string, q: string): boolean => (Object.keys(CATALOG) as SettingId[]).some((id) => CATALOG[id].section === section && matches(id, q));
