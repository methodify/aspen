import { describe, expect, it } from "vitest";
import type { ProjectAnswer } from "./api";
import { answerTrouble, tokensOf, tooLittle, usesSay } from "./answers";

const a: ProjectAnswer = { id: "a@r@mac", agent: "a@r@mac", node: "mac", person_name: "Ana", text: "", mine: false, up: true, holds: true, answered: 0, allowance: null, used: null };

describe("answerTrouble", () => {
  it("says why an entry can't answer, and nothing when it can", () => {
    expect(answerTrouble(a)).toBeNull();
    expect(answerTrouble({ ...a, up: false, holds: null })).toContain("mac is off");
    expect(answerTrouble({ ...a, up: false, holds: null, starts: true })).toContain("A question may start it");
    expect(answerTrouble({ ...a, holds: null })).toContain("didn't say");
    expect(answerTrouble({ ...a, holds: false })).toContain("Ana hasn't allowed it");
    expect(answerTrouble({ ...a, holds: false, mine: true })).toContain("you haven't allowed it");
  });
});

describe("the allowance", () => {
  it("reads a number as people write it", () => {
    expect(["200000", "200,000", "200k", " 1.5M "].map(tokensOf)).toEqual([200000, 200000, 200000, 1500000]);
    expect(["", "0", "-5", "lots", "5 GB"].map(tokensOf)).toEqual([null, null, null, null, null]);
  });
  it("says when it doesn't cover one question", () => {
    expect(tooLittle(10_000, 48_000)).toContain("48.0k");
    expect(tooLittle(48_000, 48_000)).toBeNull();
    expect(tooLittle(1, null)).toBeNull();
  });
});

describe("the tools of an answer", () => {
  it("counts them, and the refused ones", () => {
    expect(usesSay([{}])).toBe("1 tool call");
    expect(usesSay([{}, { refused: "no" }, {}])).toBe("3 tool calls, 1 refused");
  });
});
