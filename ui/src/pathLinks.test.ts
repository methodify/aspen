import { describe, expect, it } from "vitest";
import { codePathTarget, linkifyPaths, resolveIn } from "./pathLinks";

describe("codePathTarget", () => {
  it("links code spans that are whole paths", () => {
    expect(codePathTarget("docs/report.md")).toBe("docs/report.md");
    expect(codePathTarget("report.md")).toBe("report.md");
    expect(codePathTarget("/tmp/out.csv")).toBe("/tmp/out.csv");
    expect(codePathTarget("~/notes/plan.md")).toBe("~/notes/plan.md");
    expect(codePathTarget("C:\\work\\a.txt")).toBe("C:\\work\\a.txt");
    expect(codePathTarget("file:///home/u/x.pdf")).toBe("/home/u/x.pdf");
  });
  it("leaves code that is not a path alone", () => {
    for (const s of ["cargo build", "foo.bar()", "x = 1", "npm run build", "README", "a/b", "/", "--flag", "v0.49.5"]) {
      expect(codePathTarget(s), s).toBeNull();
    }
  });
});

describe("resolveIn (repo moves)", () => {
  it("puts a relative path under the folder the message was written in", () => {
    expect(resolveIn("notes/plan.md", "/home/a/repo1")).toBe("/home/a/repo1/notes/plan.md");
    expect(resolveIn("./notes/plan.md", "/home/a/repo1/")).toBe("/home/a/repo1/notes/plan.md");
    expect(resolveIn("notes\\plan.md", "C:\\src\\repo1")).toBe("C:\\src\\repo1\\notes\\plan.md");
  });
  it("leaves absolute paths and a missing base alone", () => {
    expect(resolveIn("/etc/hosts", "/home/a/repo1")).toBe("/etc/hosts");
    expect(resolveIn("~/x.md", "/home/a/repo1")).toBe("~/x.md");
    expect(resolveIn("notes/plan.md", null)).toBe("notes/plan.md");
  });
  it("links a relative path in prose against the base", () => {
    expect(linkifyPaths("see notes/plan.md", "a@r", "/r1")).toContain("path=%2Fr1%2Fnotes%2Fplan.md");
  });
});
