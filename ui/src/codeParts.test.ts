import { describe, expect, it } from "vitest";
import type { CodePlace } from "./api";
import { lookSays, pathsOf, placeSays, readable, readSays } from "./codeParts";

const at: CodePlace = { id: "c-1@mac", node: "mac", person_name: "Ana", mine: false, up: true, starts: false, holds: true, path: null, leave_out: null };
const part = (...places: CodePlace[]) => ({ id: "c-1", name: "erp", what: "", kept: "", places });

describe("a project's code", () => {
  it("says where a part can be read, and why not", () => {
    expect(placeSays(at)).toBe("mac · Ana");
    expect(placeSays({ ...at, mine: true })).toBe("mac · yours");
    expect(placeSays({ ...at, holds: false })).toContain("doesn't let");
    expect(placeSays({ ...at, up: false, holds: null })).toContain("off or can't be reached");
    expect(placeSays({ ...at, up: false, holds: null, starts: true })).toContain("a read can start");
    expect([part(), part(at), part({ ...at, up: false }), part({ ...at, holds: false }), part({ ...at, up: false, starts: true })].map(readable)).toEqual([false, true, false, false, true]);
  });
  it("says what was read", () => {
    const r = { ts: 1, part: "erp", person_name: "Bo", role: "builder", by: "x@pc", what: "read", path: "a/b.cs", refused: null };
    expect(["about", "search", "log", "read"].map((what) => readSays({ ...r, what }))).toEqual(["looked at what's there", "searched it", "read the history of a/b.cs", "read a/b.cs"]);
  });
  it("says what a folder would show", () => {
    const l = { git: true, origin: null, count: 1, secrets: 2, left_out: 0, files: [], check: [] };
    expect(lookSays(l)).toBe("They can read 1 file. Not 2 files of a kind that usually holds secrets. Files that Git ignores aren't shown.");
    expect(lookSays({ ...l, git: false, count: 1200, secrets: 0, left_out: 3 })).toMatch(/^They can read 1.200 files\. Not 3 files that you left out\.$/);
    expect(pathsOf(" web.config\n\nold/ \n")).toEqual(["web.config", "old/"]);
  });
});
