import { expect, it } from "vitest";
import { backgroundLabel } from "./background";

it("names what is running", () => {
  const none = { running: 0, agents: 0, tasks: 0, workflows: 0, monitors: 0 };
  expect(backgroundLabel({ ...none, running: 1, tasks: 1 })).toBe("1 command running");
  expect(backgroundLabel({ ...none, running: 3, agents: 2, workflows: 1 })).toBe("2 subagents, 1 workflow running");
  expect(backgroundLabel(none)).toBe("");
  expect(backgroundLabel(null)).toBe("");
});
