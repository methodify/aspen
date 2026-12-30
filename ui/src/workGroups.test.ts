import { describe, expect, it } from "vitest";
import type { FinishedWork, OpenWork } from "./api";
import { daysOf, groupsOf, matches, whyText } from "./workGroups";

const item = (id: string, x: Partial<OpenWork> = {}): OpenWork => ({ id, project: "p", title: `T ${id}`, body: "", kind: "task", priority: 2, status: "open", by: "operator", at: 1, edited: 1, turn: "waiting", why: "said", waits: [], frees: 0, ...x });
const name = { project: (id: string) => id.toUpperCase(), person: (k: string) => `@${k}` };

describe("work across projects", () => {
  it("puts your turn first, and within it the urgent and what frees most", () => {
    const l = [item("a"), item("b", { turn: "you" }), item("c", { turn: "you", frees: 3 }), item("d", { turn: "you", priority: 0 }), item("e", { turn: "going" })];
    expect(groupsOf(l, "turn", name).map((g) => [g.label, g.items.map((w) => w.id)])).toEqual([
      ["For you", ["d", "c", "b"]],
      ["Under way", ["e"]],
      ["Waiting", ["a"]],
    ]);
  });
  it("puts a note that names you before other waiting items", () => {
    const l = [item("a", { priority: 0 }), item("b", { asks_operator: true })];
    expect(groupsOf(l, "turn", name)[0].items.map((w) => w.id)).toEqual(["b", "a"]);
  });
  it("groups by who has it: you first, nobody last, one agent once", () => {
    const l = [item("a"), item("b", { assignee: "x@r@n" }), item("c", { assignee: "x@r" }), item("d", { assignee: "operator" })];
    expect(groupsOf(l, "person", name).map((g) => [g.key, g.items.length])).toEqual([["operator", 1], ["x@r", 2], ["", 1]]);
  });
  it("groups yours as one, and another owner's apart", () => {
    const l = [item("a", { assignee: "operator", yours: true }), item("b", { assignee: "person:p1", yours: true }), item("c", { assignee: "operator", yours: false }), item("d", { assignee: "person:p2", yours: false })];
    expect(groupsOf(l, "person", name).map((g) => [g.key, g.items.map((w) => w.id)])).toEqual([["operator", ["a", "b"]], ["owner", ["c"]], ["person:p2", ["d"]]]);
  });
  it("says why in words", () => {
    const t = (id: string) => (id === "w-1" ? "Ship it" : undefined);
    expect(whyText(item("a", { why: "items", waits: ["w-1", "w-2"] }), "", t)).toBe("Waits on w-1 Ship it, and 1 more");
    expect(whyText(item("a", { why: "assigned", turn: "next" }), "@x", t)).toBe("@x takes it when it's free");
    expect(whyText(item("a", { why: "assigned", turn: "you", status: "blocked" }), "you", t)).toContain("Handed to you");
  });
  it("finds by id, title, assignee, and label", () => {
    const w = item("w-1", { assignee: "x@r", labels: ["docs"] });
    expect(["W-1", "t w", "x@", "doc", ""].every((q) => matches(w, q))).toBe(true);
    expect(matches(w, "nope")).toBe(false);
  });
  it("puts finished items under their day", () => {
    const now = new Date(2026, 11, 24, 12).getTime() / 1000;
    const f = (id: string, t: number) => ({ ...item(id), closed_at: t }) as unknown as FinishedWork;
    expect(daysOf([f("a", now - 60), f("b", now - 3600), f("c", now - 86400)], now).map((d) => [d.label, d.items.length])).toEqual([["Today", 2], ["Yesterday", 1]]);
  });
});
