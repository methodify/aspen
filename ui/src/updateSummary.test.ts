import { describe, expect, it } from "vitest";
import { checkSummary, currentSummary, newerSummary } from "./updateSummary";

describe("the Nodes panel's line", () => {
  it("never says up to date while a node is behind", () => {
    expect(newerSummary("0.75.0", 5, 5)).toBe("v0.75.0 available · 5 of 5 nodes behind");
    expect(currentSummary("0.75.0", 2, 5)).toBe("v0.75.0 · 2 of 5 nodes behind");
    expect(currentSummary("0.75.0", 0, 5)).toBe("up to date (v0.75.0)");
  });
  it("follows the nodes after a check", () => {
    expect(checkSummary(5, 5, [])).toBeNull();
    expect(checkSummary(0, 5, [])).toBe("all 5 nodes up to date");
    expect(checkSummary(0, 5, [["b", "offline"]])).toBe("could not check b (offline)");
  });
});
