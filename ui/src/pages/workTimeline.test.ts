import { describe, expect, it } from "vitest";
import type { WorkItem } from "../api";
import { layoutTimeline, NOBODY, TL, timeScale } from "./workTimeline";

const H = 3600;
const T0 = Date.UTC(2026, 11, 20, 9) / 1000;

function item(id: string, p: Partial<WorkItem>): WorkItem {
  return {
    id,
    project: "p",
    title: id,
    body: "",
    kind: "task",
    priority: 2,
    status: "open",
    by: "operator",
    at: T0,
    edited: T0,
    blocks: [],
    ...p,
  } as WorkItem;
}

describe("timeScale", () => {
  it("keeps real time in an active stretch and collapses quiet ones", () => {
    const sc = timeScale([[T0, T0 + H], [T0 + 10 * H, T0 + 11 * H]], T0 + 11 * H);
    expect(sc.segs).toHaveLength(2);
    expect(sc.breaks).toHaveLength(1);
    // Both hours get the same width; the nine quiet hours get one break.
    const a = sc.at(T0 + H) - sc.at(T0);
    const b = sc.at(T0 + 11 * H) - sc.at(T0 + 10 * H);
    expect(a).toBeCloseTo(b);
    expect(sc.at(T0 + 10 * H) - sc.at(T0 + H)).toBeCloseTo(TL.breakWidth);
    expect(sc.at(T0 + 5 * H)).toBeCloseTo(sc.at(T0 + 10 * H));
  });
});

describe("layoutTimeline", () => {
  const now = T0 + 6 * H;
  // A chain: j1 → j2 → j3 (in progress) → j4 (open) → j5 (open).
  const j1 = item("j1", { status: "done", assignee: "main@hub", claimed_at: T0, edited: T0 + H });
  const j2 = item("j2", { status: "done", assignee: "main@hub", claimed_at: T0 + H, edited: T0 + 3 * H, blocks: ["j1"] });
  const j3 = item("j3", { status: "in_progress", assignee: "main@hub", claimed_at: T0 + 4 * H, blocks: ["j2"] });
  const j4 = item("j4", { blocks: ["j3"] });
  const j5 = item("j5", { blocks: ["j4"] });
  const q = item("q", { status: "done", edited: T0 + 2 * H, assignee: "operator" });
  const all = [j1, j2, j3, j4, j5, q];
  const L = layoutTimeline(all, all, now);
  const bar = (id: string) => L.bars.find((b) => b.item.id === id)!;

  it("draws done and running items in real time", () => {
    expect(bar("j1").kind).toBe("span");
    expect(bar("j2").x0).toBeCloseTo(bar("j1").x1);
    expect(bar("j2").x1 - bar("j2").x0).toBeCloseTo(2 * (bar("j1").x1 - bar("j1").x0));
    expect(bar("j3").kind).toBe("running");
    expect(bar("j3").x1).toBeCloseTo(L.nowX);
    expect(bar("q").kind).toBe("point");
  });

  it("places open items after what they wait on, without length in time", () => {
    expect(bar("j4").kind).toBe("next");
    expect(bar("j4").x0).toBeGreaterThan(L.nowX);
    expect(bar("j5").x0 - bar("j4").x0).toBe(TL.colWidth);
    expect(bar("j4").blocked).toBe(true);
    expect(bar("j1").blocked).toBe(false);
  });

  it("gives each assignee a lane, you first and nobody last", () => {
    expect(L.lanes.map((l) => l.key)).toEqual(["operator", "main@hub", NOBODY]);
    expect(bar("j1").lane).toBe(1);
    expect(bar("j4").lane).toBe(2);
  });

  it("links what waits on what, among the items shown", () => {
    expect(L.links).toContainEqual({ from: "j1", to: "j2" });
    expect(L.links).toContainEqual({ from: "j4", to: "j5" });
    const part = layoutTimeline([j4, j5], all, now);
    expect(part.links).toEqual([{ from: "j4", to: "j5" }]);
    // j4 still sits after j3, which the filter hides.
    expect(part.bars[0].x0).toBe(part.nowX + TL.pad * 2);
  });

  it("puts overlapping bars in one lane on separate rows", () => {
    const a = item("a", { status: "done", assignee: "x@r", claimed_at: T0, edited: T0 + 2 * H });
    const b = item("b", { status: "done", assignee: "x@r", claimed_at: T0 + H, edited: T0 + 3 * H });
    const l = layoutTimeline([a, b], [a, b], T0 + 3 * H);
    expect(new Set(l.bars.map((x) => x.row)).size).toBe(2);
    expect(l.lanes[0].height).toBe(2 * TL.rowHeight + 2 * TL.lanePad);
  });
});
