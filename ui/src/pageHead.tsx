// One head for every page (PROPOSALS-2026-12-D, W6): the title, its tabs,
// a line of meta, and the page's actions on the right. `Tabs` and
// `Segmented` are the two choosers: tabs change what the page shows,
// a segmented control changes how.
import type { ReactNode } from "react";
import { Icon, type IconName } from "./icons";

export function PageHeader({ title, tabs, meta, actions, className }: { title: ReactNode; tabs?: ReactNode; meta?: ReactNode; actions?: ReactNode; className?: string }) {
  return (
    <header className={`page-head${className ? ` ${className}` : ""}`}>
      <h1 className="page-title">{title}</h1>
      {tabs}
      {meta != null && meta !== false && <span className="page-meta mono-meta">{meta}</span>}
      <span className="spacer" />
      {actions}
    </header>
  );
}

export interface TabItem<T extends string> {
  id: T;
  label: ReactNode;
  count?: number | null;
  title?: string;
}

export function Tabs<T extends string>({ items, value, onChange, label, className }: { items: TabItem<T>[]; value: T; onChange: (id: T) => void; label: string; className?: string }) {
  return (
    <span className={`tabs${className ? ` ${className}` : ""}`} role="tablist" aria-label={label}>
      {items.map((t) => (
        <button key={t.id} type="button" role="tab" aria-selected={value === t.id} className={value === t.id ? "on" : ""} onClick={() => onChange(t.id)} title={t.title}>
          {t.label}
          {t.count != null && <span className="tab-count mono">{t.count}</span>}
        </button>
      ))}
    </span>
  );
}

export interface SegItem<T extends string> {
  id: T;
  label?: ReactNode;
  icon?: IconName;
  title?: string;
}

export function Segmented<T extends string>({ items, value, onChange, label, className }: { items: SegItem<T>[]; value: T; onChange: (id: T) => void; label: string; className?: string }) {
  const icons = items.every((i) => i.icon && !i.label);
  return (
    <span className={`seg${icons ? " seg-icons" : ""}${className ? ` ${className}` : ""}`} role="group" aria-label={label}>
      {items.map((s) => (
        <button key={s.id} type="button" aria-pressed={value === s.id} className={value === s.id ? "on" : ""} onClick={() => onChange(s.id)} title={s.title} aria-label={icons ? s.title : undefined}>
          {s.icon && <Icon name={s.icon} size={16} />}
          {s.label}
        </button>
      ))}
    </span>
  );
}

/** The filter box a page head carries. */
export function HeadFilter({ value, onChange, placeholder, id }: { value: string; onChange: (v: string) => void; placeholder: string; id?: string }) {
  return (
    <label className="head-filter">
      <Icon name="search" size={15} />
      <input id={id} value={value} onChange={(e) => onChange(e.target.value)} placeholder={placeholder} spellCheck={false} aria-label={placeholder} />
    </label>
  );
}
