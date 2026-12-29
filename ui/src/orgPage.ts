// What the organization page says and offers, apart from the page itself
// (pages/Organization.tsx).
import { serverNow } from "./api";
import type { OrgAnswer } from "./orgAdmin";
import { busyWords, span, type WorkspaceAnswer } from "./orgApi";
import type { TabItem } from "./pageHead";
import { whyLine } from "./workspace";

/** Well past the half minute a start takes. */
const late = (since: string) => serverNow() - Date.parse(since) / 1000 > 180;

/** What to say under a workspace's name, a sentence or two to a line. */
export function workspaceSays(a: WorkspaceAnswer): string[] {
  const w = a.workspace;
  const lines: string[] = [];
  if (w) {
    const busy = busyWords(w.busy_why);
    lines.push([w.why ? whyLine(w.why) : "", busy ? `In use: ${busy}.` : ""].filter(Boolean).join(" "));
    if (w.state === "starting") lines.push(late(w.since) ? "It's taking longer than usual." : "Starting can take half a minute.");
    if (w.state === "deleted" && w.files_gone) lines.push("Its files are deleted too.");
    if (w.state === "deleted" && !w.files_gone && a.limits && a.may.includes("start")) lines.push(`Its files are kept for ${span(a.limits.retention_secs)} after that. A workspace you start in that time has them.`);
  } else if (a.may.includes("start")) lines.push("You don't have one yet. The organization runs it for you, and starting it makes it.");
  if (a.why_not.start) lines.push(a.why_not.start);
  if (a.limits && (w ? ["starting", "running"].includes(w.state) : a.may.includes("start")))
    lines.push(`It stops by itself after ${span(a.limits.idle_secs)} with nothing to do, and after ${span(a.limits.unattended_secs)} with no console open.`);
  return lines.filter(Boolean);
}

export type TabId = "you" | "workgroups" | "people" | "machines" | "projects" | "workspaces" | "rules" | "record";

/** The page's tabs: yours, and an administrator's when the controller
 *  answered them. */
export function orgTabs(groups: boolean, org: OrgAnswer | null): TabItem<TabId>[] {
  const c = org?.counts;
  return [
    { id: "you", label: "You", title: "Your workspace, and your machines and browsers" },
    ...(groups ? [{ id: "workgroups" as const, label: "Workgroups", title: "Groups of people that a project can give a role to" }] : []),
    ...(c
      ? [
          { id: "people" as const, label: "People", count: c.people, title: "Everyone who has signed in" },
          { id: "machines" as const, label: "Machines", count: c.machines, title: "Every machine, whose it is, and what it runs" },
          { id: "projects" as const, label: "Projects", count: c.projects, title: c.ownerless ? `Every project; ${c.ownerless} without an owner` : "Every project and who is on it" },
          ...(c.workspaces ? [{ id: "workspaces" as const, label: "Workspaces", count: c.workspaces.kept, title: `${c.workspaces.running} running` }] : []),
          { id: "rules" as const, label: "Terms", title: "What you ask of people's machines" },
          { id: "record" as const, label: "Audit", title: "Who did what, and the controller's keys" },
        ]
      : []),
  ];
}
