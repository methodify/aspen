import { describe, expect, it } from "vitest";
import { ApiError, type Board, type BoardNode } from "./api";
import { panesOf } from "./boardOps";
import { saysSignIn } from "./transcript";
import { behindSays, can, isClosed, keepClosed, openBench, openDesk, refusal, refused, roleSays, whoseIs } from "./yours";

const pane = (id: string, agent: string): BoardNode => ({ kind: "session", id, agent });
const olga = "main@web@n1";
const cara = "me@web@n2";
const board = (layout: BoardNode, may: string[], bench: string[] = []): Board => ({
  id: "b", name: "Billing", layout, updated_at: 1, bench: bench.map((agent) => ({ agent, at: 1 })),
  yours: { role: "contributor", may, closed: may.includes("desk.read") ? [] : [olga], whose: { [olga]: "Olga" } },
});
const contributor = ["project.read", "agent.run.read", "consult.ask", "work.request"];

describe("what a person can use on a project", () => {
  it("leaves out agents they can't open, and keeps them on the team", () => {
    const two = board({ kind: "split", id: "s", dir: "row", sizes: [50, 50], children: [pane("p1", olga), pane("p2", cara)] }, contributor);
    expect(panesOf(openDesk(two)).map((p) => p.agent)).toEqual([cara]);
    const one = board(pane("p1", olga), contributor);
    expect(openDesk(one)).toEqual({ kind: "empty", id: "p1" });
    // Something put in that pane doesn't take Olga's agent off.
    const next = keepClosed(one, { ...one, layout: pane("p1", cara) });
    expect(next.bench?.map((e) => e.agent)).toEqual([olga]);
    expect(openBench(next)).toEqual([]);
    expect(keepClosed(two, two)).toBe(two);
  });

  it("says when nobody else's copy can be reached", () => {
    const b = board(pane("p1", olga), contributor);
    const at = () => "14:20";
    const apart = (who: string[], home: boolean, since: number | null) => behindSays({ yours: { ...b.yours!, apart: { who, home, since } } }, at);
    expect(behindSays(b, at)).toBeNull();
    expect(apart(["Olga"], false, 5)).toBe("Olga's machines are off or can't be reached. This copy is from 14:20, and may be behind.");
    expect(apart([], true, null)).toBe("The project home is off or can't be reached. This copy may be behind.");
    expect(apart(["Bo", "Olga"], true, null)).toContain("The project home, Bo's machines and Olga's machines are off");
  });

  it("knows whose an agent is", () => {
    const b = board(pane("p1", olga), [...contributor, "desk.read"]);
    expect(whoseIs(b, olga)).toBe("Olga");
    expect(whoseIs(b, cara)).toBeNull();
    expect(isClosed(b, olga)).toBe(false);
  });

  it("says the role, and nothing where one person has it all", () => {
    expect(roleSays(board(pane("p1", olga), contributor))).toBe(
      "You're a contributor on this project. You can read it and put your own agents on it. Your agents can ask it questions and request work.",
    );
    expect(roleSays({ yours: { role: "observer", may: ["project.read"], closed: [], whose: {} } })).toBe("You're an observer on this project. You can read it.");
    expect(roleSays({})).toBeNull();
    expect(can({}, "project.admin")).toBe(true);
  });

  it("tells a refusal from a node that didn't hear", () => {
    expect(refused(new ApiError(403, "forbidden: no"))).toBe(true);
    expect(refused(new ApiError(0, "tunnel error"))).toBe(false);
    expect(refusal(new ApiError(403, "forbidden: only an owner"))).toBe("Only an owner");
  });

  it("finds Claude's reply that asks for a sign-in", () => {
    expect(saysSignIn("Not logged in · Please run /login")).toBe(true);
    expect(saysSignIn("Invalid API key · Please run /login")).toBe(true);
    expect(saysSignIn("It said this:\nNot logged in · Please run /login")).toBe(false);
  });
});
