import { describe, expect, it } from "vitest";
import { ignoredFolder, isDotfile, notInGit } from "./notInGit";

const e = (name: string, hidden = false) => ({ name, hidden });

describe("files outside git", () => {
  it("tells a dotfile from an ignored one", () => {
    expect([e(".env", true), e("out", true), e("src")].map((x) => [isDotfile(x), notInGit(x)])).toEqual([[true, false], [false, true], [false, false]]);
  });
  it("says once that a whole folder is ignored", () => {
    expect(ignoredFolder([e("a.wav", true), e(".cache", true)])).toBe(true);
    expect(ignoredFolder([e("out", true), e("src")])).toBe(false);
    expect(ignoredFolder([e(".git", true)])).toBe(false);
    expect(ignoredFolder(undefined)).toBe(false);
  });
});
