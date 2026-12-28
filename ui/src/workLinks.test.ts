import { describe, expect, it } from "vitest";
import type { WorkItem } from "./api";
import { dateTime, dateValue, linksOf, notesOf, rowsOf, span, treeOf } from "./workLinks";

const item = (id: string, x: Partial<WorkItem> = {}): WorkItem => ({ id, project: "p", title: `T ${id}`, body: "", kind: "task", priority: 2, status: "open", by: "operator", at: 1, edited: 1, ...x });
const all = [item("lone"), item("s1"), item("a", { parent: "s1", status: "done" }), item("b", { parent: "s1" }), item("b1", { parent: "b", blocks: ["a"], found_from: "a" }), item("orphan", { parent: "gone" })];
const show = (l: ReturnType<typeof treeOf<WorkItem>>) => rowsOf(l, () => true).map((n) => `${"-".repeat(n.depth)}${n.w.id}${n.context ? "?" : ""}`);

describe("how work items fit together", () => {
  it("puts parts under their heading, and headings first", () => {
    expect(show(treeOf(all, () => true))).toEqual(["s1", "-a", "-b", "--b1", "lone", "orphan"]);
    expect(rowsOf(treeOf(all, () => true), () => false).map((n) => n.w.id)).toEqual(["s1", "lone", "orphan"]);
  });
  it("brings along what a match is part of", () => {
    expect(show(treeOf(all, (w) => w.id === "b1"))).toEqual(["s1?", "-b?", "--b1"]);
  });
  it("shows items that are part of each other once each", () => {
    const l = treeOf([item("x", { parent: "y" }), item("y", { parent: "x" })], () => true);
    expect(rowsOf(l, () => true).map((n) => n.w.id).sort()).toEqual(["x", "y"]);
  });
  it("links both ways", () => {
    const ids = (id: string) => Object.fromEntries(Object.entries(linksOf(all.find((w) => w.id === id)!, all)).map(([k, v]) => [k, v.map((x) => x.id).join()]));
    expect(ids("b1")).toEqual({ part_of: "s1,b", parts: "", waits_on: "a", holds_up: "", came_from: "a", led_to: "" });
    expect(ids("a")).toEqual({ part_of: "s1", parts: "", waits_on: "", holds_up: "b1", came_from: "", led_to: "b1" });
  });
  it("tells the notes from the text", () => {
    const { text, notes } = notesOf("Do it.\n\nWell.\n\n— @x@r (2026-12-23 10:20 UTC): First.\n\nMore.\n\n— @operator (2026-12-24 10:20 UTC): Second");
    expect(text).toBe("Do it.\n\nWell.");
    expect(notes.map((n) => [n.by, n.text])).toEqual([["x@r", "First.\n\nMore."], ["operator", "Second"]]);
    expect(notes[0].at).toBe(Date.UTC(2026, 11, 23, 10, 20) / 1000);
    expect(notesOf("— @x@r (2026-12-23 10:20 UTC): Alone").notes).toHaveLength(1);
    expect(notesOf("No — @x (soon): notes").notes).toHaveLength(0);
  });
  it("says times and dates", () => {
    expect([span(20), span(2700), span(3 * 3600), span(3 * 86400)]).toEqual(["1m", "45m", "3h", "3d"]);
    expect(dateValue(dateTime("2026-12-30"))).toBe("2026-12-30");
    expect([dateTime(""), dateValue(null)]).toEqual([0, ""]);
  });
});
