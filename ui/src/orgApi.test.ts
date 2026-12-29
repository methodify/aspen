import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { busyWords, FOLLOW, kindWord, LOOK, paceOf, signInWords, span, stateWord, type MachinesAnswer, type WorkspaceAnswer } from "./orgApi";
import { workspaceSays } from "./pages/Organization";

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
