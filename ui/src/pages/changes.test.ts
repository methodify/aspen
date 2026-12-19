import { describe, expect, it } from "vitest";
import { parseDiff, quoteOf } from "./Changes";

const DIFF = `diff --git a/a.txt b/a.txt
index 1..2 100644
--- a/a.txt
+++ b/a.txt
@@ -1,2 +1,3 @@
 one
-two
+TWO
+three
`;

describe("Changes diffs", () => {
  it("numbers lines from the hunk header", () => {
    const l = parseDiff(DIFF);
    const body = l;
    expect(body.map((x) => [x.kind, x.n])).toEqual([
      ["hunk", null],
      ["ctx", 1],
      ["del", 2],
      ["add", 2],
      ["add", 3],
    ]);
  });
  it("quotes selected lines with the file and range", () => {
    const l = parseDiff(DIFF).filter((x) => x.kind === "add");
    expect(quoteOf("a.txt", "uncommitted", l)).toBe("`a.txt` lines 2–3 (uncommitted):\n```diff\n+TWO\n+three\n```\n");
  });
});
