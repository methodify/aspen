import { describe, expect, it } from "vitest";
import type { Figure, MeasuredWeek, MeasureEntry, MeshMeasurements } from "./api";
import { changes, changeText, fmtP95, fmtSpan, fmtValue, linked, p95, pairs, total, versionsOf } from "./health";

const DAY = 86_400;
const time: MeasureEntry = { name: "api.time", unit: "milliseconds", ranges: [10, 100, 1000], labels: ["route"], asks: "?" };
const entries = new Map([[time.name, time]]);
const f = (ranges: number[], sum: number): Figure => ({ n: ranges.reduce((a, b) => a + b, 0), sum, ranges });
const part = (since: number, until: number, figures: Record<string, Record<string, Figure>>) => ({ since: since * DAY, until: until * DAY, figures });

const mesh = (weeks: MeasuredWeek[]): MeshMeasurements => ({
  this_week: "2026-W52",
  last_week: "2026-W51",
  list: [time],
  nodes: [
    { node: "mac", self: true, age: 0, on: true, weeks },
    { node: "old", self: false, age: null, older: true, on: null, weeks: [] },
  ],
});

const slow = { "api.time": { "GET /usage": f([0, 0, 30, 0], 15_000) } };
const quick = { "api.time": { "GET /usage": f([30, 0, 0, 0], 150) } };

describe("health", () => {
  it("compares this week with last week, over versions", () => {
    const [p, ...rest] = pairs(mesh([
      { week: "2026-W52", by_version: { "1.1.0": part(8, 9, slow), "1.0.0": part(7, 8, slow) } },
      { week: "2026-W51", by_version: { "1.0.0": part(0, 7, quick) } },
      { week: "2026-W50", by_version: { "1.0.0": part(-7, 0, slow) } },
    ]), "week");
    expect(rest).toEqual([]);
    expect(total(p.now, "api.time").n).toBe(60);
    expect(total(p.then, "api.time").n).toBe(30);
    expect([p.now.secs, p.then.secs]).toEqual([2 * DAY, 7 * DAY]);
  });

  it("compares the version a machine runs with the one before, over weeks", () => {
    const weeks: MeasuredWeek[] = [
      { week: "2026-W52", by_version: { "0.9.0": part(9, 10, slow), "1.0.0": part(7, 9, quick) } },
      { week: "2026-W51", by_version: { "1.0.0": part(0, 7, quick) } },
    ];
    // It went back to 0.9.0, so that's the version it runs.
    expect(versionsOf(weeks)).toEqual(["0.9.0", "1.0.0"]);
    const [p] = pairs(mesh(weeks), "update");
    expect(p.versions).toEqual(["0.9.0", "1.0.0"]);
    expect(total(p.then, "api.time").n).toBe(60);
    expect(pairs(mesh(weeks.slice(1)), "update")).toEqual([]);
  });

  it("says a page and an action without an answer in words, and an error only once", () => {
    const span = (figures: Record<string, Record<string, Figure>>) => ({ figures, secs: 7 * DAY });
    const errors = { "console.error": { "POST /agents|none": { n: 9 }, "POST /agents|409": { n: 9 } } };
    const page = (v: number[], sum: number) => ({ "page.time": { "session|first": f(v, sum) } });
    const list = changes([{ node: "mac", versions: null, now: span({ ...errors, ...page([0, 0, 30, 0], 15_000) }), then: span(page([30, 0, 0, 0], 150)) }]);
    const all = new Map([...entries, ["page.time", { ...time, name: "page.time" }]]);
    const said = list.map((c) => changeText(c, all)).map((t) => t.subject + t.code + t.rest);
    expect(said).toHaveLength(2);
    expect(said).toContain("The page “An agent” got slower as the first page of the console: 95% under 1 s. Before: under 10 ms.");
    expect(said).toContain("The console got no answer to POST /agents 9 times in 7 days. Before: never in 7 days.");
  });

  it("says what got slower", () => {
    const [p] = pairs(mesh([
      { week: "2026-W52", by_version: { "1.1.0": part(7, 9, slow) } },
      { week: "2026-W51", by_version: { "1.0.0": part(0, 7, quick) } },
    ]), "update");
    const [c, ...rest] = changes([p]);
    expect(rest).toEqual([]);
    expect(c.kind).toBe("slower");
    const t = changeText(c, entries);
    expect(t.subject + t.code + t.rest).toBe("Answers to GET /usage got slower: 95% under 1 s. Before: under 10 ms.");
  });

  it("leaves out a value near the edge of a range, and too few values", () => {
    const at = (figure: Figure, before: Figure) =>
      changes([{ node: "mac", versions: null, now: { secs: DAY, figures: { "api.time": { x: figure } } }, then: { secs: DAY, figures: { "api.time": { x: before } } } }]);
    expect(at(f([0, 94, 6, 0], 9_600), f([0, 95, 5, 0], 9_500))).toEqual([]);
    expect(at(f([0, 0, 19, 0], 9_500), f([30, 0, 0, 0], 150))).toEqual([]);
  });

  it("compares counts for each day, and only with a day on both sides", () => {
    const span = (n: number, days: number) => ({ secs: days * DAY, figures: { "link.down": { "direct|silent": { n } } } });
    const of = (now: [number, number], then: [number, number]) => changes([{ node: "mac", versions: null, now: span(...now), then: span(...then) }]);
    const [c] = of([14, 3], [2, 7]);
    expect(changeText(c, entries).subject).toBe("Links dropped 14 times in 3 days. Before: 2 times in 7 days.");
    expect(of([6, 3], [14, 7])).toEqual([]);
    // Twice as often, and still only a few.
    expect(of([6, 3], [6, 7])).toEqual([]);
    expect(of([14, 0.5], [2, 7])).toEqual([]);
    expect(of([0, 7], [14, 7])[0].kind).toBe("fewer");
  });

  it("puts what got worse first", () => {
    const s = (a: number, b: number) => ({ secs: 7 * DAY, figures: { "tool.refused": { "bus_send|not_found": { n: a }, "work_add|bad_argument": { n: b } } } });
    expect(changes([{ node: "mac", versions: null, now: s(0, 10), then: s(200, 2) }]).map((c) => c.kind)).toEqual(["more", "fewer"]);
  });

  it("reads figures for people", () => {
    expect(p95(undefined)).toBe(-1);
    expect(fmtP95(time, f([1, 0, 0, 9], 9))).toBe("over 1 s");
    expect(fmtP95(time, undefined)).toBe("—");
    expect(fmtValue("bytes", 1_500_000)).toBe("1.5 MB");
    expect(fmtValue("seconds", 5400)).toBe("1.5 h");
    expect(fmtSpan(30)).toBe("1 minute");
    expect(fmtSpan(2 * DAY)).toBe("2 days");
    expect(linked({ secs: 1, figures: { "link.minutes": { direct: { n: 3 }, none: { n: 1 } } } })).toEqual({ direct: 0.75, relay: 0, none: 0.25 });
    expect(linked({ secs: 1, figures: {} })).toBeNull();
  });
});
