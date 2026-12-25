// "Copy to all machines": which settings can be copied, what each machine
// has now, and the change that makes it the same.
import type { Settings } from "../api";
import { labelOf, type SettingId } from "./catalog";

interface Copied {
  id: SettingId;
  read: (s: Settings) => unknown;
  patch: (s: Settings) => Settings;
  say: (s: Settings) => string;
}

const yes = (v: boolean) => (v ? "on" : "off");

export const COPIED: Copied[] = [
  { id: "updates", read: (s) => s.update?.mode ?? "notify", patch: (s) => ({ update: { mode: s.update?.mode ?? null } }), say: (s) => (s.update?.mode === "auto" ? "install when agents are idle" : "tell me only") },
  { id: "update-window", read: (s) => s.update?.window ?? null, patch: (s) => ({ update: { window: s.update?.window ?? null } }), say: (s) => s.update?.window ?? "any time" },
  { id: "update-soak", read: (s) => s.update?.soak ?? null, patch: (s) => ({ update: { soak: s.update?.soak ?? null } }), say: (s) => s.update?.soak ?? "no wait" },
  { id: "update-check", read: (s) => s.update?.check !== false, patch: (s) => ({ update: { check: s.update?.check ?? null } }), say: (s) => yes(s.update?.check !== false) },
  { id: "accept", read: (s) => s.replication?.accept !== false, patch: (s) => ({ replication: { accept: s.replication?.accept ?? null } }), say: (s) => yes(s.replication?.accept !== false) },
  { id: "keep-days", read: (s) => s.replication?.keep_days ?? 30, patch: (s) => ({ replication: { keep_days: s.replication?.keep_days ?? null } }), say: (s) => `${s.replication?.keep_days ?? 30} days` },
  { id: "memory-sync", read: (s) => !!s.memory?.sync, patch: (s) => ({ memory: { sync: !!s.memory?.sync } }), say: (s) => yes(!!s.memory?.sync) },
  { id: "hook", read: (s) => s.notify?.webhook || null, patch: (s) => ({ notify: { webhook: s.notify?.webhook || null } }), say: (s) => s.notify?.webhook || "none" },
  { id: "hook-kinds", read: (s) => [...(s.notify?.kinds ?? [])].sort(), patch: (s) => ({ notify: { kinds: s.notify?.kinds ?? null } }), say: (s) => s.notify?.kinds?.join(", ").replaceAll("_", " ") || "the usual ones" },
  { id: "measure", read: (s) => s.measure !== false, patch: (s) => ({ measure: s.measure ?? null }), say: (s) => yes(s.measure !== false) },
];

export interface Difference {
  id: SettingId;
  label: string;
  /** What they'd have. */
  to: string;
  /** Each machine that has something else, and what it has. */
  on: { node: string; now: string }[];
}

/** What copying `from` to the others would change. */
export function differences(from: Settings, others: { node: string; settings: Settings }[]): Difference[] {
  return COPIED.map((c) => ({
    id: c.id,
    label: labelOf(c.id),
    to: c.say(from),
    on: others.filter((o) => JSON.stringify(c.read(o.settings)) !== JSON.stringify(c.read(from))).map((o) => ({ node: o.node, now: c.say(o.settings) })),
  })).filter((d) => d.on.length > 0);
}

/** One change that carries the picked settings. */
export function patchOf(from: Settings, ids: SettingId[]): Settings {
  const out: Record<string, unknown> = {};
  for (const c of COPIED.filter((c) => ids.includes(c.id)))
    for (const [k, v] of Object.entries(c.patch(from))) out[k] = v && typeof v === "object" ? { ...(out[k] as object | undefined), ...v } : v;
  return out as Settings;
}
