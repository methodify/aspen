import { expect, test } from "vitest";
import type { GoalView } from "./api";
import { goalSays, heldSays, newGoal, wakeResult } from "./goalWords";

const g = { ...newGoal(["product@planner@n1"]), text: "It runs." };
const view = (move: GoalView["move"]): GoalView => ({ goal: g, move, stages: [], work: true, wakes_a_day: 24, lead_may_close: false });

test("a project with one member is led by it", () => {
  expect(g.lead).toBe("product@planner@n1");
  expect(newGoal(["a@r", "b@r"]).lead).toBeUndefined();
});

test("the card says whose move it is", () => {
  expect(goalSays(view({ state: "waiting_for_you", items: ["w-1", "w-2"] }), g).text).toContain("2 things that only you can do");
  expect(goalSays(view({ state: "needs_lead", why: "stuck", items: ["w-1"] }), g)).toEqual({ title: "Needs @product", text: "An item stays where it is until something changes." });
  expect(goalSays(view({ state: "under_way" }), { ...g, life: "paused" }).title).toBe("Paused");
  expect(goalSays({ ...view(null), work: false }, g).text).toBe("Work items are off for this project.");
});

test("what holds the lead back is said only when it matters", () => {
  expect(heldSays({ log: [], today: 0, held: null }, 24, g)).toBeNull();
  expect(heldSays({ log: [], today: 24, held: "limit" }, 24, g)).toContain("24 times in 24 hours");
  expect(goalSays(view({ state: "said_met" }), g).title).toBe("@product says it's met");
  expect([wakeResult(), wakeResult("nothing")]).toEqual(["at work on it", "nothing changed"]);
});
