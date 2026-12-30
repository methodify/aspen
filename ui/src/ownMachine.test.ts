import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { decide, homeView, keepsPlace, Mover, projectOf, type Case } from "./ownMachine";
import type { Still } from "./tunnel";

const quiet: Still = { still: true, project: null, needsHome: false };
const NOW = 1_000_000;
const at = (c: Partial<Case>): Case => ({ now: NOW, chosen: false, tabs: [quiet], quietSince: NOW - 5_000, writes: 0, wroteAt: 0, movedAt: 0, holds: true, since: NOW - 20_000, ...c });

describe("what to do about the person's own machine", () => {
  it("moves at a quiet moment", () => expect(decide(at({}))).toBe("move"));
  it("offers when someone is busy", () => expect(decide(at({ quietSince: 0 }))).toBe("offer"));
  it("says nothing when it goes by itself in a moment", () => {
    expect(decide(at({ quietSince: NOW - 1_000 }))).toBe("soon");
    expect(decide(at({ writes: 1 }))).toBe("soon");
    expect(decide(at({ wroteAt: NOW - 1_000 }))).toBe("soon");
    // It won't go by itself, so it's offered at once.
    expect(decide(at({ quietSince: NOW - 1_000, chosen: true }))).toBe("offer");
  });
  it("offers when the organization's machine was chosen, or a view needs it", () => {
    expect(decide(at({ chosen: true }))).toBe("offer");
    expect(decide(at({ tabs: [quiet, { ...quiet, needsHome: true }] }))).toBe("offer");
  });
  it("moves by itself once in ten minutes", () => {
    expect(decide(at({ movedAt: NOW - 300_000 }))).toBe("offer");
    expect(decide(at({ movedAt: NOW - 601_000 }))).toBe("move");
  });
  it("waits a while for the open project, then only offers", () => {
    expect(decide(at({ holds: false }))).toBe("wait");
    expect(decide(at({ holds: false, since: NOW - 70_000 }))).toBe("offer");
  });
});

it("knows which pages stay, and which need the organization's machine", () => {
  for (const r of ["/", "/project/p1?view=brief", "/project/p1/agent/a@r@n", "/work", "/org?tab=people"]) expect(keepsPlace(r), r).toBe(true);
  for (const r of ["/settings/backup", "/mesh?view=machines", "/library/x", "/plugins", "/projectile"]) expect(keepsPlace(r), r).toBe(false);
  for (const r of ["/library", "/library/x", "/settings/backup", "/mesh?view=machines"]) expect(homeView(r), r).toBe(true);
  for (const r of ["/", "/settings", "/project/library"]) expect(homeView(r), r).toBe(false);
  expect(projectOf("/project/a%20b/agent/x")).toBe("a b");
  expect(projectOf("/work")).toBeNull();
});

describe("the tab with the link", () => {
  const person = (id: string) => ({ v2: { payload: btoa(JSON.stringify({ v: 2, kind: "node", person: { id, name: id } })) } });
  const link = () => {
    const t = {
      leads: true,
      up: true,
      orgPerson: "ana",
      atHome: true,
      present: ["home-1", "console-x"],
      config: { enabled: true, relay: "wss://r", node: "home-1" } as { enabled: boolean; relay: string; node: string; chosen?: boolean },
      writes: 0,
      wroteAt: 0,
      waiting: false,
      moved: null as { node: string; at: number; byItself: boolean } | null,
      offer: null as { node: string } | null,
      state: { ...quiet, project: "p" } as Still,
      cert: person("ana"),
      theirs: { boards: [{ id: "p", updated_at: 5 }], work: 2 },
      took: [] as { chosen: boolean; byItself: boolean }[],
      tabs: async () => [t.state],
      http: async (_: string, path: string) => ({ status: 200, body: JSON.stringify(path === "/api/boards" ? [{ id: "p", updated_at: 5 }] : { items: [1, 2] }) }),
      meet: vi.fn(async () => t.cert as never),
      askSide: async (path: string) => ({ status: 200, body: JSON.stringify(path === "/api/boards" ? t.theirs.boards : { items: Array(t.theirs.work).fill(1) }) }),
      takeSide: (o: { chosen: boolean; byItself: boolean }) => {
        t.took.push(o);
        t.moved = { node: "ws-ana", at: Date.now(), byItself: o.byItself };
        t.atHome = false;
        return true;
      },
      setOffer: (o: { node: string } | null) => void (t.offer = o),
      refuses: new Set<string>(),
    };
    return t;
  };
  const machines = vi.fn(async () => [{ name: "ws-ana", kind: "workspace" }, { name: "console-x", kind: "console" }]);
  const run = async (m: Mover, secs: number) => {
    for (let i = 0; i < secs; i += 2) {
      const l = m.look();
      await vi.advanceTimersByTimeAsync(2_000);
      await l;
    }
  };
  beforeEach(() => {
    vi.useFakeTimers();
    machines.mockClear();
  });
  afterEach(() => void vi.useRealTimers());

  it("goes there once it has been on for a while", async () => {
    const t = link();
    const m = new Mover(t, machines);
    await run(m, 20);
    expect(t.took).toEqual([]);
    t.present.push("ws-ana");
    await run(m, 8);
    expect(t.took).toEqual([]);
    const offers = vi.spyOn(t, "setOffer");
    await run(m, 14);
    expect(t.took).toEqual([{ chosen: false, byItself: true }]);
    expect(offers.mock.calls.filter(([o]) => o)).toEqual([]);
    expect(machines).toHaveBeenCalledTimes(1);
  });

  it("offers it while someone writes, and goes when they're done", async () => {
    const t = link();
    t.present.push("ws-ana");
    t.state = { ...t.state, still: false };
    const m = new Mover(t, machines);
    await run(m, 60);
    expect(t.took).toEqual([]);
    expect(t.offer).toEqual({ node: "ws-ana", workspace: true });
    t.state = { ...t.state, still: true };
    await run(m, 10);
    expect(t.took.length).toBe(1);
  });

  it("waits until the machine has the project's work", async () => {
    const t = link();
    t.present.push("ws-ana");
    t.theirs.work = 0;
    const m = new Mover(t, machines);
    await run(m, 30);
    expect([t.took.length, t.offer]).toEqual([0, null]);
    t.theirs.work = 2;
    await run(m, 20);
    expect(t.took.length).toBe(1);
  });

  it("leaves another person's machine alone, whatever the list says", async () => {
    const t = link();
    t.present.push("ws-ana");
    t.cert = person("bo");
    const m = new Mover(t, machines);
    await run(m, 100);
    expect([t.took.length, t.offer]).toEqual([0, null]);
  });

  it("doesn't go to a machine that refuses the organization's console", async () => {
    const t = link();
    t.state = { ...quiet };
    t.askSide = async () => (t.refuses.add("ws-ana"), null) as never;
    t.present.push("ws-ana");
    await run(new Mover(t, machines), 60);
    expect(t.took).toEqual([]);
    expect(t.offer).toBeNull();
    expect(t.meet).toHaveBeenCalledTimes(1);
  });

  it("moves once when a machine comes and goes", async () => {
    const t = link();
    const m = new Mover(t, machines);
    for (let i = 0; i < 2; i++) {
      t.present = ["home-1", "ws-ana"];
      t.atHome = true;
      await run(m, 30);
      t.present = ["home-1"];
      await run(m, 6);
    }
    expect(t.took.length).toBe(1);
    expect(t.offer).toBeNull();
  });

  it("goes where someone says, while they write too", async () => {
    const t = link();
    t.present.push("ws-ana");
    t.state = { ...t.state, still: false };
    const m = new Mover(t, machines);
    await run(m, 20);
    const p = m.pick("ws-ana");
    await vi.advanceTimersByTimeAsync(1_000);
    await p;
    expect(t.took).toEqual([{ chosen: false, byItself: false }]);
  });
});
