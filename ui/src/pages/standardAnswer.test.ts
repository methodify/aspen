import { describe, expect, it } from "vitest";
import { diffClass, untilOf } from "./standardAnswer";

describe("the answer about a new version", () => {
  it("takes a date only when it's still to come", () => {
    const now = Date.parse("2026-12-23T15:00:00Z");
    expect(untilOf("2027-01-15", now)).toBe(Date.parse("2027-01-15T00:00:00Z") / 1000);
    expect(untilOf("2026-12-23", now)).toBeNull();
    expect(untilOf("", now)).toBeNull();
    expect(untilOf("soon", now)).toBeNull();
  });
  it("tells a file's name from a changed line", () => {
    expect(["--- a.md", "+++ a.md", "-x", "+x", " x", "@@ -1 +1 @@"].map(diffClass)).toEqual(["diff-file", "diff-file", "diff-del", "diff-add", undefined, undefined]);
  });
});
