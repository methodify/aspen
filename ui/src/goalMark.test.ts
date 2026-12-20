import { describe, expect, it } from "vitest";
import { goalHint } from "./goalMark";

describe("goalHint", () => {
  it("gives the goal's text, the checks, and the last reason", () => {
    const h = goalHint({ condition: "ship it", active: true, checks: 3, last_reason: "Not met: tests fail." });
    expect(h.split("\n")[0]).toBe("Goal: “ship it”");
    expect(h).toContain("3 checks");
    expect(h).toContain("Last check: Not met: tests fail.");
    expect(h).toContain("/goal clear");
  });
  it("says 1 check, and leaves out a reason it doesn't have", () => {
    const h = goalHint({ condition: "x", active: true, checks: 1 });
    expect(h).toContain("1 check");
    expect(h).not.toContain("Last check");
  });
});
