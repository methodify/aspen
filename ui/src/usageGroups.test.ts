import { describe, expect, it } from "vitest";
import type { Board, UsageRow } from "./api";
import { aggregate, listed, NO_PROJECT, oldNodes, rangeFrom } from "./usageGroups";

const row = (agent: string, cost: number | null, window: { cost_usd: number; turns: number; priced?: number }, node = "a"): UsageRow => {
  const total = { input: 1, output: 2, cache_read: 3, cache_create: 4, calls: 5, cost_usd: cost };
  return {
    agent, node, repo: "/r", channel: "r", title: null, session_id: agent, live: false,
    usage: { session_id: agent, models: { m: total }, total, turns: 1, cost_usd: cost, subagents: 0, subagent_tokens: 0, first_ts: null, last_ts: null, lines_added: null, lines_removed: null },
    window,
  };
};
const board = (id: string, agents: string[], bench: string[] = []): Board =>
  ({
    id, name: `Project ${id}`,
    layout: { kind: "split", id: "s", dir: "row", sizes: [], children: agents.map((agent) => ({ kind: "session", id: agent, agent })) },
    bench: bench.map((agent) => ({ agent })),
  }) as unknown as Board;

describe("aggregate by project", () => {
  const rows = [row("x@r@a", 10, { cost_usd: 2, turns: 1, priced: 1 }), row("y@r@a", 5, { cost_usd: 1, turns: 1, priced: 1 }), row("z@r@a", 1, { cost_usd: 1, turns: 1, priced: 1 })];
  const boards = [board("p", ["x@r@a", "y@r@a"]), board("q", [], ["y@r@a"])];

  it("counts a shared agent in full on each project, and marks it", () => {
    const by = new Map(aggregate(rows, "project", boards).map((a) => [a.key, a]));
    expect([by.get("p")!.cost, by.get("p")!.windowCost, by.get("p")!.shared]).toEqual([15, 3, 1]);
    expect([by.get("q")!.cost, by.get("q")!.shared, by.get("q")!.label]).toEqual([5, 1, "Project q"]);
    expect([by.get(NO_PROJECT)!.cost, by.get(NO_PROJECT)!.label]).toEqual([1, "Not on a project"]);
  });
  it("keeps the page's total free of the double count", () => {
    expect(aggregate(rows, "node", boards).reduce((t, a) => t + a.cost, 0)).toBe(16);
  });
});

describe("range costs", () => {
  it("are unknown without a priced turn, and known at zero", () => {
    const [none] = aggregate([row("c", null, { cost_usd: 0, turns: 4, priced: 0 })], "session");
    expect([none!.windowKnown, none!.costKnown]).toEqual([false, false]);
    expect(aggregate([row("c", 0, { cost_usd: 0, turns: 1, priced: 1 })], "session")[0]!.windowKnown).toBe(true);
  });
  it("name the nodes that may count too much", () => {
    expect(oldNodes([row("x", 1, { cost_usd: 1, turns: 1 }, "b"), row("y", 1, { cost_usd: 1, turns: 1, priced: 1 }, "a")])).toEqual(["b"]);
  });
  it("start a week at the same moment for five minutes", () => {
    expect(rangeFrom("week", 1_797_987_600_000)).toBe(rangeFrom("week", 1_797_987_899_000));
  });
});

it("lists names", () => {
  expect([listed(["a"]), listed(["a", "b"]), listed(["a", "b", "c"])]).toEqual(["a", "a and b", "a, b, and c"]);
});
