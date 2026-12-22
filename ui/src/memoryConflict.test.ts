import { describe, expect, it } from "vitest";
import { conflictWords } from "./memoryConflict";
import type { MemoryConflict } from "./api";

const base: MemoryConflict = { node: null, repo: "/r/aspen-grove", handle: "aspen-grove", rel: "MEMORY.md", from: "hub", copy: "MEMORY.from-hub.md", at: 0 };

describe("conflictWords", () => {
  it("names the two repos for a copy a repo move kept beside", () => {
    const w = conflictWords({ ...base, from_kind: "repo" });
    expect(w).toMatchObject({ moved: true, mine: "keep #aspen-grove's", theirs: "use #hub's" });
  });
  it("keeps mine and theirs for a copy from another node, or an older node that doesn't say", () => {
    expect(conflictWords({ ...base, from: "j2", from_kind: "node" })).toMatchObject({ moved: false, mine: "keep mine", theirs: "take theirs" });
    expect(conflictWords(base).moved).toBe(false);
  });
});
