import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { busyWords, FOLLOW, kindWord, LOOK, paceOf, projectWords, roleHint, signInWords, span, stateWord, viaWords, type CatalogAnswer, type MachinesAnswer, type ProjectAnswer, type ProjectsAnswer, type WorkgroupAnswer, type WorkgroupsAnswer, type WorkspaceAnswer } from "./orgApi";
import { listed } from "./pages/orgProject";
import { workspaceSays } from "./orgPage";

// The controller's own examples: real answers with invented names, held to
// what it says by a test there.
const example = <T>(name: string) => JSON.parse(readFileSync(new URL(`./testdata/org-v1/${name}.json`, import.meta.url), "utf8")) as T;
const ws = (name: string) => example<WorkspaceAnswer>(`workspace-${name}`);

describe("the organization's answers", () => {
  it("follows a workspace only while it's on its way", () => {
    for (const n of ["starting", "stopping"]) expect(paceOf(ws(n))).toBe(FOLLOW);
    for (const n of ["running", "stopped", "deleted", "none", "no-role", "not-hosted"]) expect(paceOf(ws(n))).toBe(LOOK);
  });
  it("has words for every state", () => {
    for (const n of ["starting", "running", "stopping", "stopped", "deleted"]) {
      const a = ws(n);
      expect(stateWord(a.workspace!.state)).not.toBe(a.workspace!.state);
      expect(workspaceSays(a).join(" ")).not.toMatch(/undefined|null|NaN|Its person/);
    }
  });
  it("says what the workspace does, and why", () => {
    expect(workspaceSays(ws("running"))).toEqual([
      "You started it. In use: an agent is working.",
      "It stops by itself after 30 minutes with nothing to do, and after 8 hours with no console open.",
    ]);
    expect(workspaceSays(ws("no-role"))).toEqual([ws("no-role").why_not["start"]]);
    expect(workspaceSays(ws("deleted")).at(-1)).toBe(ws("deleted").why_not["start"]);
    expect(busyWords("something new")).toBe("it's in use");
    expect(busyWords(null)).toBeNull();
  });
  it("tells the machines apart", () => {
    const { machines } = example<MachinesAnswer>("machines");
    expect(machines.map((m) => kindWord(m.kind))).toEqual(["Your machine", "Your machine", "A browser", "Your workspace"]);
    expect(machines.map((m) => signInWords(m.sign_in, (d) => d))).toEqual([
      "Signed in until 2027-01-28",
      "Needs you to sign in. Run aspen login on it.",
      "Works while you're signed in there",
      "Works while you can use Aspen here",
    ]);
  });
  it("says a length of time", () => {
    expect([1800, 3600, 28800, 2592000, 60, 5400].map(span)).toEqual(["30 minutes", "1 hour", "8 hours", "30 days", "1 minute", "90 minutes"]);
  });
});

describe("projects, catalogs, and workgroups", () => {
  it("says how someone is on a project", () => {
    const { members } = example<ProjectAnswer>("project");
    expect(members.map((m) => viaWords(m.via))).toEqual(["through Field team (observer)", "", "through Field team (observer)"]);
    expect(members.filter((m) => !m.direct).map((m) => m.name)).toEqual(["Cam"]);
  });
  it("offers a member who isn't an owner nothing but leaving", () => {
    const a = example<ProjectAnswer>("project-as-member");
    expect(a.may).toEqual([]);
    expect(a.members.flatMap((m) => m.may.map((w) => `${m.name} ${w}`))).toEqual(["Ben remove"]);
  });
  it("knows every role that can be given", () => {
    for (const r of example<ProjectAnswer>("project").roles) expect(roleHint(r)).not.toBe("");
    expect(roleHint("king")).toBe("");
  });
  it("lists each pattern once, at its newest version that isn't withdrawn", () => {
    const c = example<CatalogAnswer>("catalog");
    expect(listed(c)).toEqual([{ name: "easy-auth", version: 1, by: "Ana", on: "2026-12-29" }]);
    const s = c.standards[0]!;
    const more = { ...c, standards: [s, { ...s, version: 2 }, { ...s, version: 3, withdrawn_on: "2026-12-30" }, { ...s, name: "a", withdrawn_on: "2026-12-30" }] };
    expect(listed(more).map((x) => [x.name, x.version])).toEqual([["a", null], ["easy-auth", 2]]);
  });
  it("lists the projects someone is on, and how", () => {
    const { projects, may, kinds } = example<ProjectsAnswer>("projects");
    expect(may).toContain("create");
    expect(kinds).toEqual(["project", "library"]);
    expect(projects.map(projectWords)).toEqual(["You're an owner · 3 people", "You're an owner · 1 person"]);
    expect(projectWords({ ...projects[0]!, role: "reviewer", via: "group:Field team" })).toBe("You're a reviewer, through Field team · 3 people");
  });
  it("reads the workgroups", () => {
    const { workgroups, may } = example<WorkgroupsAnswer>("workgroups");
    expect(may).toContain("create");
    expect(example<WorkgroupAnswer>("workgroup").workgroup.id).toBe(workgroups[0]!.id);
    expect(example<WorkgroupAnswer>("workgroup-as-member").may).toEqual([]);
  });
});
