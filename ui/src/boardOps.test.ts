import { describe, expect, it } from "vitest";
import type { Board, BoardNode } from "./api";
import { addMember, benchPane, benchSwap, boardPatch, panesOf, isHomeFolder, projectsOf, repoHandle, stageBench, suggestHome, unbench, withoutMember } from "./boardOps";

const s = (id: string, agent: string): BoardNode => ({ kind: "session", id, agent });
const board = (layout: BoardNode, bench: Board["bench"] = []): Board => ({ id: "b", name: "t", layout, bench, updated_at: 0 });
const agentsOf = (b: Board) => panesOf(b.layout).map((p) => p.agent ?? p.kind);

describe("the bench", () => {
  const three: BoardNode = { kind: "split", id: "root", dir: "row", sizes: [50, 25, 25], children: [s("p1", "a"), s("p2", "b"), s("p3", "c")] };

  it("benches a pane and brings it back to its slot", () => {
    const benched = benchPane({ ...board(three), pairs: [["p2", "p3"]] }, "p2");
    expect(agentsOf(benched)).toEqual(["a", "c"]);
    expect(benched.bench!.map((e) => e.agent)).toEqual(["b"]);
    expect(benched.bench![0]!.slot).toMatchObject({ parent: "root", index: 1, size: 25 });
    expect(benched.pairs).toEqual([]);
    const back = unbench(benched, "b");
    expect(agentsOf(back)).toEqual(["a", "b", "c"]);
    expect(back.bench).toEqual([]);
    const root = back.layout as Extract<BoardNode, { kind: "split" }>;
    expect(Math.round(root.sizes.reduce((x, y) => x + y, 0))).toBe(100);
  });

  it("the last pane benched leaves an empty board, and comes back into it", () => {
    const one = benchPane(board(s("p1", "a")), "p1");
    expect(one.layout.kind).toBe("empty");
    expect(agentsOf(unbench(one, "a"))).toEqual(["a"]);
  });

  it("with its slot gone, a member splits the pane with the most room", () => {
    const b = board({ kind: "split", id: "r2", dir: "row", sizes: [70, 30], children: [s("p1", "a"), s("p2", "b")] }, [{ agent: "z", at: 0, slot: { parent: "gone", index: 0, size: 50 } }]);
    const back = unbench(b, "z");
    expect(agentsOf(back)).toEqual(["a", "z", "b"]);
  });

  it("a swap puts the benched member in the pane and benches whoever was there", () => {
    const b = board(three, [{ agent: "z", at: 0 }]);
    const swapped = benchSwap(b, "p1", "z");
    expect(agentsOf(swapped)).toEqual(["z", "b", "c"]);
    expect(swapped.bench!.map((e) => e.agent)).toEqual(["a"]);
  });

  it("shows no one on the bench who is also on the stage", () => {
    expect(stageBench(board(three, [{ agent: "a", at: 0 }, { agent: "z", at: 0 }, { agent: "z", at: 1 }])).map((e) => e.agent)).toEqual(["z"]);
  });

  it("adds a member without asking where: an empty pane first, else beside the roomiest", () => {
    const withEmpty = board({ kind: "split", id: "r", dir: "row", sizes: [50, 50], children: [s("p1", "a"), { kind: "empty", id: "e1" }] });
    expect(agentsOf(addMember(withEmpty, { kind: "session", id: "", agent: "n" }))).toEqual(["a", "n"]);
    const full = board({ kind: "split", id: "r", dir: "row", sizes: [70, 30], children: [s("p1", "a"), s("p2", "b")] });
    expect(agentsOf(addMember(full, { kind: "session", id: "", agent: "n" }))).toEqual(["a", "n", "b"]);
    // Already on the stage: nothing changes. On the bench: it comes back.
    expect(addMember(full, { kind: "session", id: "", agent: "a" })).toBe(full);
    const benched = benchPane(full, "p2");
    expect(agentsOf(addMember(benched, { kind: "session", id: "", agent: "b" }))).toContain("b");
  });
});

describe("boardPatch", () => {
  it("sends a settings change (it was dropped before v0.67.1)", () => {
    const base = { id: "p", name: "P", layout: { kind: "empty", id: "e" }, updated_at: 1 } as unknown as Board;
    const next = { ...base, settings: { work: true, memory: true } } as Board;
    expect(boardPatch(base, next)).toEqual({ settings: { work: true, memory: true } });
    expect(boardPatch(next, next)).toEqual({});
  });
});

describe("one project per agent", () => {
  const two: BoardNode = { kind: "split", id: "root", dir: "row", sizes: [50, 50], children: [s("p1", "me@r@n"), s("p2", "you@r@n")] };

  it("finds the projects an agent is on, stage or bench", () => {
    const a = { ...board(two), id: "a", name: "A" };
    const b = { ...board({ kind: "empty", id: "e" }, [{ agent: "me@r@n", at: 0, slot: null }]), id: "b", name: "B" };
    const c = { ...board(s("x", "other@r@n")), id: "c", name: "C" };
    const gone = { ...board(s("y", "me@r@n")), id: "d", name: "D", deleted: true };
    expect(projectsOf([a, b, c, gone], "me@r@n").map((x) => x.name)).toEqual(["A", "B"]);
  });

  it("takes an agent off a project: pane, bench, tab and pair", () => {
    const b: Board = { ...board(two, [{ agent: "me@r@n", at: 0, slot: null }]), tab_order: ["me@r@n", "you@r@n"], pairs: [["p1", "p2"]] };
    const out = withoutMember(b, "me@r@n");
    expect(agentsOf(out)).toEqual(["you@r@n"]);
    expect(out.bench).toEqual([]);
    expect(out.tab_order).toEqual(["you@r@n"]);
    expect(out.pairs).toEqual([]);
  });

  it("leaves an empty pane when it was the only member", () => {
    expect(withoutMember(board(s("p1", "me@r@n")), "me@r@n").layout.kind).toBe("empty");
  });
});

describe("a project to suggest", () => {
  const ag = (name: string, repo: string, node = "n") => ({ name, repo, node, address: `${name}@${node}` }) as unknown as import("./api").Agent;
  it("is the project of another agent in the same repo on the same node", () => {
    const a = { ...board(s("p1", "other@r@n")), id: "a", name: "A" };
    const agents = [ag("other@r", "/src/r"), ag("me@r", "/src/r"), ag("far@r", "/src/r", "m")];
    expect(suggestHome([a], agents, "/src/r", "n", "me@r")?.name).toBe("A");
    expect(suggestHome([a], agents, "/src/r", "m", "me@r")).toBeNull();
    expect(suggestHome([a], agents, "/src/q", "n", "me@r")).toBeNull();
  });
  it("is none for a home folder", () => {
    expect(isHomeFolder("/home/bryon")).toBe(true);
    expect(isHomeFolder("C:\\Users\\BryonWilliams")).toBe(true);
    expect(isHomeFolder("/home/bryon/src/hub")).toBe(false);
    expect(repoHandle("/home/bryon/src/hub/")).toBe("hub");
  });
});
