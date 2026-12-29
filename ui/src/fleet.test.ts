import { describe, expect, it } from "vitest";
import type { Agent, AgentSetup } from "./api";
import { choices, differs, matches, modelName, sortRows, tally, toAsk, type FleetRow } from "./fleet";

const row = (name: string, setup: Partial<AgentSetup> | null, over: Partial<FleetRow> = {}): FleetRow => ({
  agent: { name, effort: null } as Agent, name, repo: "hub", node: "desk", projects: [], state: "idle", runtime: "Claude Code",
  ran: setup?.ran_model ?? null,
  setup: setup && { model: null, resolves: null, ran_model: null, mode: null, mode_label: null, posture: null, version: null, ...setup }, ...over,
});
const none = { text: "", differs: false, picks: {} };

describe("the list of agents", () => {
  it("names Claude's models, and leaves the others", () => {
    expect(modelName("claude-opus-5-6")).toBe("Opus 5.6");
    expect(modelName("claude-opus-5-6[1m]")).toBe("Opus 5.6 1M");
    expect(modelName("claude-haiku-4-5-20251001")).toBe("Haiku 4.5");
    expect(modelName("claude-fable-5")).toBe("Fable 5");
    expect(modelName("opus")).toBe("opus");
    expect(modelName("gpt-6-astra")).toBe("gpt-6-astra");
  });

  it("tells when an agent last answered with another model than it's set to", () => {
    expect(differs(row("a", { resolves: "claude-opus-5-6[1m]", ran_model: "claude-opus-5-6" }))).toBe(false);
    expect(differs(row("a", { model: "opus", resolves: "claude-opus-5-6", ran_model: "claude-opus-5-5" }))).toBe(true);
    // Stopped: a full name says what it means, an alias doesn't.
    expect(differs(row("a", { model: "claude-opus-5-6", ran_model: "claude-opus-5-5" }))).toBe(true);
    expect(differs(row("a", { model: "opus", ran_model: "claude-opus-5-5" }))).toBe(false);
    expect(differs(row("a", null))).toBe(false);
  });

  it("filters by several things at once, and counts what each choice would show", () => {
    const rows = [
      row("one", { ran_model: "claude-opus-5-5" }),
      row("two", { ran_model: "claude-opus-5-6" }, { node: "lap" }),
      row("three", { ran_model: "claude-opus-5-5" }, { state: "stopped", node: "lap" }),
    ];
    const f = { ...none, picks: { node: "lap" } };
    expect(rows.filter((r) => matches(r, f)).map((r) => r.name)).toEqual(["two", "three"]);
    expect(choices(rows, f, "ran")).toEqual([{ value: "Opus 5.5", n: 1 }, { value: "Opus 5.6", n: 1 }]);
    // Its own choice doesn't narrow a filter.
    expect(choices(rows, f, "node")).toEqual([{ value: "desk", n: 1 }, { value: "lap", n: 2 }]);
    expect(choices(rows, none, "state")).toEqual([{ value: "idle", n: 2 }, { value: "running", n: 2 }, { value: "stopped", n: 1 }]);
    expect(rows.filter((r) => matches(r, { ...none, text: "opus 5.5 lap" })).map((r) => r.name)).toEqual(["three"]);
  });

  it("counts the models, sorts, and asks each machine once", () => {
    const rows = [row("b", { ran_model: "claude-opus-5-5" }), row("a", null), row("c", { ran_model: "claude-opus-5-5" }, { state: "stopped", node: "lap" })];
    expect(tally(rows)).toEqual([{ model: "Opus 5.5", n: 2 }, { model: "not known", n: 1 }]);
    expect(sortRows(rows, "name", false).map((r) => r.name)).toEqual(["a", "b", "c"]);
    expect(sortRows(rows, "ran", true).map((r) => r.name)).toEqual(["c", "b", "a"]);
    expect(toAsk(rows).map((r) => r.name)).toEqual(["b"]);
  });
});
