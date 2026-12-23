import { expect, it } from "vitest";
import { backgroundLabel, inActivityRange } from "./background";

it("names what is running", () => {
  const none = { running: 0, agents: 0, tasks: 0, workflows: 0, monitors: 0 };
  expect(backgroundLabel({ ...none, running: 1, tasks: 1 })).toBe("1 command running");
  expect(backgroundLabel({ ...none, running: 3, agents: 2, workflows: 1 })).toBe("2 subagents, 1 workflow running");
  expect(backgroundLabel(none)).toBe("");
  expect(backgroundLabel(null)).toBe("");
});

it("keeps what runs, and what ended in the range", () => {
  const now = Date.parse("2026-12-23T12:00:00Z");
  const act = (status: string, started_at: string | null, ended_at: string | null, detail = {}) => ({ status, started_at, ended_at, detail });
  const old = "2026-12-20T12:00:00Z";
  expect(inActivityRange(act("running", old, null), "8h", now)).toBe(true);
  // A long one that ended lately counts by its end.
  expect(inActivityRange(act("completed", old, "2026-12-23T11:00:00Z"), "8h", now)).toBe(true);
  expect(inActivityRange(act("completed", old, "2026-12-23T03:00:00Z"), "8h", now)).toBe(false);
  expect(inActivityRange(act("completed", old, "2026-12-23T03:00:00Z"), "24h", now)).toBe(true);
  // No end known: by its start, or when it was last resumed.
  expect(inActivityRange(act("ended", old, null), "24h", now)).toBe(false);
  expect(inActivityRange(act("ended", old, null, { resumed_at: "2026-12-23T11:00:00Z" }), "8h", now)).toBe(true);
  expect(inActivityRange(act("ended", old, null), "7d", now)).toBe(true);
  expect(inActivityRange(act("completed", "2020-01-01T00:00:00Z", null), "all", now)).toBe(true);
  expect(inActivityRange(act("unknown", null, null), "8h", now)).toBe(true);
});
