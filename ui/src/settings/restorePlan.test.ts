import { describe, expect, it } from "vitest";
import type { BackupProject, BackupStep } from "../api";
import { offered, stepWords, summary } from "./restorePlan";

const step = (why: BackupStep["why"], what = "item", name = "x"): BackupStep => ({ why, what, name });
const project = (p: Partial<BackupProject>): BackupProject => ({ id: "p", name: "P", library: false, state: "here", steps: [], lost: [], mark: "m", ...p });

describe("a backup's plan", () => {
  it("offers only what there's something to do about", () => {
    const added = project({ steps: [step("added")] });
    expect([offered(added, "fill"), offered(added, "back")]).toEqual([false, true]);
    expect(offered(project({}), "back")).toBe(false);
    expect(offered(project({ steps: [step("gone")] }), "fill")).toBe(true);
    for (const state of ["missing", "deleted", "elsewhere"] as const) expect(offered(project({ state }), "fill")).toBe(true);
  });

  it("says what goes away", () => {
    const p = project({ steps: [step("changed"), step("added"), step("added")] });
    expect(summary(p, "back")).toBe("1 changed, 2 made since, which go away");
    expect(summary(project({ state: "elsewhere", mesh: "acme" }), "back")).toContain("belongs to acme");
    expect(stepWords(step("added", "file", "a.md"))).toBe("File a.md goes away");
    expect(stepWords(step("changed", "brief", ""))).toBe("Brief goes back");
  });
});
