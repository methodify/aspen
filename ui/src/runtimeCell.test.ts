import { describe, expect, it } from "vitest";
import type { MeshHostNode, RuntimeRun, RuntimeStatus } from "./api";
import { againLine, behindOn, cellOf, endingOf, moving, newer, published, staleLine } from "./runtimeCell";

const st = (over: Partial<RuntimeStatus> = {}): RuntimeStatus => ({
  harness: "claude", installed: true, version: "2.1.355", needs_restart: false, from_image: false, checked_at: 0, running: [], run: null, again: null, ...over,
});
const node = (runtimes: RuntimeStatus[] | null, over: Partial<MeshHostNode> = {}): MeshHostNode => ({
  node: "mac", self: false, link_up: true, version: "0.75.0", samples: [], runtimes, ...over,
});
const run = (over: Partial<RuntimeRun> = {}): RuntimeRun => ({
  id: "r", harness: "claude", state: "running", from: "2.1.355", to: null, output: [], started_at: 100, finished_at: null, by: "o", seen: false, ...over,
});

describe("a runtime's cell", () => {
  it("offers the update only when something newer is known", () => {
    expect(cellOf(node([st()]), "claude", "2.1.356", true)).toMatchObject({ level: "behind", canUpdate: true });
    expect(cellOf(node([st()]), "claude", "2.1.355", true)).toMatchObject({ level: "current", canUpdate: false });
    const agy = node([st({ harness: "agy", version: "1.6.1" })]);
    expect(cellOf(agy, "agy", "1.6.1", true)).toMatchObject({ level: "current", canUpdate: false });
    // When nothing says what the newest agy is, its updater can always be asked.
    expect(cellOf(agy, "agy", "1.6.1", false)).toMatchObject({ level: "plain", canUpdate: true });
  });
  it("knows agy's newest only when the node says so", () => {
    expect(published({}, "agy")).toBe(false);
    expect(published({}, "claude")).toBe(true);
    expect(published({ published: ["claude", "codex", "agy"] }, "agy")).toBe(true);
  });
  it("says why there is no version", () => {
    expect(cellOf(node(null, { version: "0.74.0" }), "claude", null, true).note).toBe("needs Aspen 0.75.0");
    expect(cellOf(node(null, { link_up: false }), "claude", null, true).note).toBe("no link");
    expect(cellOf(node([], { serves: ["projects"] }), "claude", null, true).note).toBe("runs no agents");
    expect(cellOf(node([st({ installed: false, version: null })]), "claude", "2.1.356", true)).toMatchObject({ note: "not installed", canUpdate: false });
    expect(cellOf(node([st({ version: null })]), "claude", "2.1.356", true)).toMatchObject({ level: "broken", canUpdate: true });
  });
  it("has no buttons for a workspace, a machine without a link, or a running update", () => {
    const old = [{ version: "2.1.336", agents: 8 }];
    for (const n of [node([st({ from_image: true, running: old })]), node([st({ running: old })], { link_up: false }), node([st({ running: old, run: run() })])]) {
      expect(cellOf(n, "claude", "2.1.356", true)).toMatchObject({ canUpdate: false, canStartAgain: false });
    }
  });
  it("counts the agents on another version", () => {
    expect(staleLine(st({ running: [{ version: "2.1.355", agents: 1 }] }))).toBeNull();
    expect(staleLine(st({ running: [{ version: "2.1.336", agents: 8 }, { version: "2.1.355", agents: 1 }] }))?.text).toBe("8 agents still on 2.1.336");
    expect(staleLine(st({ running: [{ version: "2.1.336", agents: 1 }, { version: "2.1.340", agents: 1 }, { version: null, agents: 1 }] }))?.text).toBe("2 agents on other versions, 1 agent on an unknown version");
    // An unknown version may be the installed one: no offer for it alone.
    expect(cellOf(node([st({ running: [{ version: null, agents: 2 }] })]), "claude", "2.1.355", true).canStartAgain).toBe(false);
  });
});

describe("how an update ended", () => {
  it("keeps a bad ending until the version changes", () => {
    const r = run({ state: "failed", to: "2.1.355", finished_at: 100, output: ["EACCES"] });
    expect(endingOf(st({ run: r }), 1e9)).toMatchObject({ bad: true, output: ["EACCES"] });
    expect(endingOf(st({ run: r, version: "2.1.356" }), 1e9)).toBeNull();
  });
  it("shows a good ending for a day", () => {
    const s = st({ version: "2.1.356", run: run({ state: "updated", to: "2.1.356", finished_at: 100 }) });
    expect(endingOf(s, 200)?.text).toBe("2.1.355 → 2.1.356");
    expect(endingOf(s, 100 + 86401)).toBeNull();
  });
  it("says which agents were left", () => {
    const a = { started_at: 1, finished_at: 2, done: ["x"], left: [{ agent: "y", why: "it is working" }] };
    expect(againLine(st({ again: a }), 3)?.text).toBe("started 1 agent again; left 1 as it was");
  });
});

it("follows a run closely, and lists what update all would take", () => {
  expect(moving({ nodes: [node([st({ run: run() })])] })).toBe(true);
  expect(moving({ nodes: [node([st()])] })).toBe(false);
  expect(behindOn([node([st()]), node([st({ version: "2.1.356" })], { node: "b" })], "claude", "2.1.356", true)).toEqual(["mac"]);
  expect(newer("0.179.0", "0.99.9")).toBe(true);
});
