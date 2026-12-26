// How a backup's plan reads (docs/BACKUP.md).
import type { BackupProject, BackupStep } from "../api";

export type Mode = "fill" | "back";

/** It's another mesh's now, so it can't go back in its place. */
export const copyOnly = (p: BackupProject): boolean => p.state === "elsewhere";

/** Whether there's anything to do about it. */
export const offered = (p: BackupProject, mode: Mode): boolean =>
  copyOnly(p) || p.state !== "here" || (mode === "back" ? p.steps.length > 0 : p.steps.some((s) => s.why === "gone"));

const n = (list: BackupStep[], why: BackupStep["why"]) => list.filter((s) => s.why === why).length;

export function summary(p: BackupProject, mode: Mode): string {
  const kind = p.library ? "library" : "project";
  if (p.state === "elsewhere") return `This ${kind} belongs to ${p.mesh} now, so only a copy can come back.`;
  if (p.state === "deleted") return `This ${kind} was deleted since.`;
  if (p.state === "missing") return `This ${kind} isn't here any more.`;
  const [gone, changed, added] = [n(p.steps, "gone"), n(p.steps, "changed"), n(p.steps, "added")];
  if (mode === "fill") return `${gone} missing`;
  return [changed && `${changed} changed`, gone && `${gone} gone`, added && `${added} made since, which ${added === 1 ? "goes" : "go"} away`].filter(Boolean).join(", ");
}

const WHAT: Record<string, string> = {
  project: "Project",
  name: "Name",
  brief: "Brief",
  notes: "Notes",
  status: "Status",
  settings: "Settings",
  query: "Query",
  agent: "Agent",
  decision: "Decision",
  memory: "Memory",
  pin: "Pin",
  item: "Work item",
  file: "File",
  version: "Published version",
  draft: "Draft",
  pattern: "Pattern in use",
  source: "Source",
  note: "Note",
  origin: "Origin",
  answer: "Answer",
  order: "Order of the library",
};
const WHY: Record<BackupStep["why"], string> = { gone: "comes back", changed: "goes back", added: "goes away" };

export const stepWords = (s: BackupStep): string => `${WHAT[s.what] ?? s.what}${s.name ? ` ${s.name}` : ""} ${WHY[s.why]}`;
