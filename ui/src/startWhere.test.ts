import { describe, expect, it } from "vitest";
import { folderSlug, suggestFolder } from "./startWhere";

describe("a new folder for a project's first agent", () => {
  it("is named from the project", () => {
    expect(folderSlug("aura")).toBe("aura");
    expect(folderSlug("  Aura: the Next Idea! ")).toBe("aura-the-next-idea");
    expect(folderSlug("···")).toBe("");
  });

  it("goes beside most of the node's repos", () => {
    const repos = [{ path: "/home/b/src/hub" }, { path: "/home/b/src/grove" }, { path: "/home/b" }, { path: "/tmp/x/scratch" }];
    expect(suggestFolder(repos, "aura")).toBe("/home/b/src/aura");
  });

  it("uses Windows separators on a Windows node", () => {
    expect(suggestFolder([{ path: "C:\\Users\\b\\src\\hub" }, { path: "C:\\Users\\b\\src\\web" }], "Aura")).toBe("C:\\Users\\b\\src\\aura");
  });

  it("doesn't name a folder that is already a repo", () => {
    expect(suggestFolder([{ path: "/src/aura" }, { path: "/src/hub" }], "aura")).toBe("/src/aura-2");
  });

  it("offers nothing without repos to go by or a name", () => {
    expect(suggestFolder([], "aura")).toBe("");
    expect(suggestFolder([{ path: "/src/hub" }], "!!")).toBe("");
  });
});
