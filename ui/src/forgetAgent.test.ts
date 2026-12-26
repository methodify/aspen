import { describe, expect, it } from "vitest";
import { forgetLines } from "./forgetAgent";

const plan = { name: "a@hub", repo: "/r/hub", transcript: true, projects: [], work: [], waiting: 0, earlier: 0, blockers: [] };

describe("forgetLines", () => {
  it("says nothing when nothing else goes", () => {
    expect(forgetLines(plan)).toEqual([]);
  });
  it("names the projects and the work that lose the agent", () => {
    expect(forgetLines({ ...plan, projects: ["aspen", "grove"], work: ["w-1 Fix it"], waiting: 2, earlier: 1 })).toEqual([
      "It leaves “aspen” and “grove”.",
      "1 unfinished work item goes back to nobody: w-1 Fix it.",
      "2 messages waiting for it are dropped.",
      "Its list of 1 earlier point goes.",
    ]);
  });
});
