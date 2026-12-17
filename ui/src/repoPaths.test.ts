import { describe, expect, it } from "vitest";
import { baseName, joinPath, relOf, resolveRel } from "./repoPaths";

describe("repo paths", () => {
  it("relates a path to its repo", () => {
    expect(relOf("/r", "/r/docs/a.md")).toBe("docs/a.md");
    expect(relOf("/r/", "/r")).toBe("");
    expect(relOf("/r", "/rx/a")).toBeNull();
    expect(relOf("C:\\Repo", "c:\\repo\\docs\\x.md")).toBe("docs/x.md");
    // Windows' verbatim form names the same folder.
    expect(relOf("\\\\?\\C:\\p\\sqlworks", "C:\\p\\sqlworks\\docs\\a.md")).toBe("docs/a.md");
    expect(relOf("C:\\p", "\\\\?\\C:\\p")).toBe("");
  });
  it("resolves a link against the file's folder", () => {
    expect(resolveRel("/r/docs/a.md", "b.md")).toBe("/r/docs/b.md");
    expect(resolveRel("/r/docs/a.md", "../README.md#top")).toBe("/r/README.md");
    expect(resolveRel("/r/docs/a.md", "./img/x%20y.png")).toBe("/r/docs/img/x y.png");
    expect(resolveRel("C:\\r\\docs\\a.md", "../b.md")).toBe("C:\\r\\b.md");
  });
  it("joins and names", () => {
    expect(joinPath("/r", "a")).toBe("/r/a");
    expect(joinPath("C:\\r", "a")).toBe("C:\\r\\a");
    expect(baseName("/r/docs/a.md")).toBe("a.md");
  });
});
