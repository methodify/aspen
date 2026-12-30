import { describe, expect, it } from "vitest";
import type { Board } from "./api";
import { projectsOf } from "./boardOps";
import { approveHref, bringsWords, cameFrom, itemWords, joinOf, sinceWords, type JoinCheck, type JoinItem } from "./joins";

const board = (id: string, state?: string, to = "c1"): Board =>
  ({ id, name: id, updated_at: 0, layout: { kind: "session", id: "p", agent: "ana@web@desk" }, joins: state ? [{ id: "out", state, to, org: "Contoso", mesh: "contoso", node: "desk", at: 1 }] : null }) as unknown as Board;

describe("a project that joined an organization", () => {
  it("leaves its agents on the copy only", () => {
    const all = [board("a", "joined"), board("c1")];
    expect(projectsOf(all, "ana@web@desk").map((b) => b.id)).toEqual(["c1"]);
    expect(cameFrom(all, "c1")?.id).toBe("a");
  });
  it("is itself again after an undo, and while it's still joining", () => {
    expect(joinOf(board("a", "undone"))).toBeNull();
    expect(cameFrom([board("a", "undone")], "c1")).toBeNull();
    expect(projectsOf([board("a", "undone")], "ana@web@desk")).toHaveLength(1);
    expect(projectsOf([board("a", "undone"), { ...board("c1"), status: "archived" }], "ana@web@desk").map((b) => b.id)).toEqual(["a"]);
    expect(projectsOf([board("a", "joining")], "ana@web@desk")).toHaveLength(1);
  });
});

describe("the words", () => {
  const check = { items: 2, files: 1, decisions: 0, memory: 1, versions: 0 } as JoinCheck;
  it("say what comes along", () => {
    expect(bringsWords(check)).toBe("2 work items, 1 file, and 1 memory");
    expect(bringsWords({ ...check, items: 0, files: 0, memory: 0 })).toBe("Its Brief and settings");
  });
  it("say what an undo leaves", () => {
    expect(sinceWords({ items: 1, files: 0, decisions: 0, memory: 0 })).toContain("1 work item changed or came");
    expect(sinceWords({ items: 0, files: 0, decisions: 0, memory: 0 })).toContain("Nothing changed");
  });
  it("say what a step waits for", () => {
    const i = { state: "joining", step: "home", why: "home1 to hold the copy" } as JoinItem;
    expect(itemWords(i, "Contoso")).toBe("Waiting for home1 to hold the copy.");
    expect(itemWords({ ...i, why: "" }, "Contoso")).toBe("Waiting until Contoso holds the copy.");
  });
  it("open only a controller's page", () => {
    expect(approveHref("https://grove.example/join?permit=1")).toBe("https://grove.example/join?permit=1");
    expect(approveHref("http://127.0.0.1:7630/join")).toBe("http://127.0.0.1:7630/join");
    expect(approveHref("http://grove.example/join")).toBeNull();
    expect(approveHref("javascript:alert(1)")).toBeNull();
  });
});
