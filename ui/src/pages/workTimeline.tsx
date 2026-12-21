// The Work view's timeline: the ledger as a Gantt chart. A bar shows real
// time only: claimed to closed for done items, claimed to now for items in
// progress. Open items have no length; they sit to the right of now, one
// column after the items they wait on. Arrows draw "waits on".
// Times are epoch seconds, as the ledger keeps them.
import { useEffect, useMemo, useRef } from "react";
import type { WorkItem } from "../api";

/** One bar (or mark) on the chart. */
export interface TimelineBar {
  item: WorkItem;
  lane: number;
  row: number;
  x0: number;
  x1: number;
  /** span: claimed to closed. point: closed, never claimed. running: claimed
   * to now. next: not started, placed by order, no length. */
  kind: "span" | "point" | "running" | "next";
  blocked: boolean;
}

export interface TimelineLayout {
  lanes: { key: string; top: number; height: number }[];
  bars: TimelineBar[];
  links: { from: string; to: string }[];
  ticks: { x: number; label: string; day: boolean }[];
  breaks: number[];
  nowX: number;
  width: number;
  height: number;
}

export const TL = {
  /** Width of the real-time part of the chart. */
  timeWidth: 760,
  /** A typical bar gets at least this wide, so its label fits; the chart
   * scrolls when that needs more than timeWidth. */
  typicalBar: 110,
  /** The real-time part never grows past this. */
  maxTimeWidth: 9000,
  /** Width of a collapsed quiet stretch. */
  breakWidth: 18,
  /** Quiet stretches longer than this (seconds) collapse to a break mark. */
  gap: 2 * 3600,
  /** Width of one order-only column right of now. */
  colWidth: 150,
  rowHeight: 26,
  lanePad: 6,
  /** Room a bar's label needs when it sits outside the bar. */
  labelWidth: 120,
  minBar: 4,
  pad: 12,
};

/** Unassigned items share one lane. */
export const NOBODY = "-";

const laneKey = (w: WorkItem) => (w.assignee ? w.assignee.split("@").slice(0, 2).join("@") : NOBODY);

/** Whether it waits on something not done, or is marked blocked. */
function isBlocked(w: WorkItem, byId: Map<string, WorkItem>): boolean {
  if (w.status === "done") return false;
  if (w.status === "blocked") return true;
  return (w.blocks ?? []).some((b) => {
    const x = byId.get(b);
    return !!x && x.status !== "done";
  });
}

/** The real time an item covers, if any. */
function span(w: WorkItem, now: number): [number, number] | null {
  if (w.status === "done") return w.claimed_at && w.claimed_at <= w.edited ? [w.claimed_at, w.edited] : [w.edited, w.edited];
  if (w.status === "in_progress") return [w.claimed_at ?? w.edited, now];
  return null;
}

/** A time scale that keeps real time inside active stretches and collapses
 * the quiet stretches between them. */
export function timeScale(intervals: [number, number][], now: number) {
  const iv = [...intervals, [now, now] as [number, number]].sort((a, b) => a[0] - b[0]);
  const segs: [number, number][] = [];
  for (const [a, b] of iv) {
    const last = segs[segs.length - 1];
    if (last && a - last[1] <= TL.gap) last[1] = Math.max(last[1], b);
    else segs.push([a, b]);
  }
  const active = segs.reduce((n, [a, b]) => n + (b - a), 0);
  const room = Math.max(TL.timeWidth - (segs.length - 1) * TL.breakWidth, 200);
  const lens = intervals.map(([a, b]) => b - a).filter((d) => d > 0).sort((a, b) => a - b);
  const median = lens.length ? lens[Math.floor(lens.length / 2)] : 0;
  let px = active > 0 ? room / active : 0;
  if (median > 0) px = Math.max(px, Math.min(TL.typicalBar / median, TL.maxTimeWidth / active));
  const starts: number[] = [];
  let x = 0;
  for (const [a, b] of segs) {
    starts.push(x);
    x += (b - a) * px + TL.breakWidth;
  }
  const width = x - TL.breakWidth;
  const at = (t: number) => {
    let i = 0;
    while (i + 1 < segs.length && t > segs[i][1]) i++;
    if (t > segs[i][1] && i + 1 < segs.length) return starts[i + 1];
    return starts[i] + Math.max(0, Math.min(t, segs[i][1]) - segs[i][0]) * px;
  };
  const breaks = segs.slice(1).map((_, i) => starts[i + 1] - TL.breakWidth / 2);
  return { at, segs, starts, px, width, breaks };
}

const STEPS = [5, 15, 30, 60, 180, 360, 720, 1440].map((m) => m * 60);

function tickLabel(t: number, day: boolean): string {
  const d = new Date(t * 1000);
  const hm = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return day ? `${d.toLocaleDateString([], { month: "short", day: "numeric" })} ${hm}` : hm;
}

/** Lays out the given items. `all` is the whole ledger, for blockers that the
 * filter hides. */
export function layoutTimeline(items: WorkItem[], all: WorkItem[], now: number): TimelineLayout {
  const byId = new Map(all.map((w) => [w.id, w]));
  const shown = new Set(items.map((w) => w.id));
  const timed = items.map((w) => [w, span(w, now)] as const);
  const sc = timeScale(timed.flatMap(([, s]) => (s ? [s] : [])), now);
  const nowX = sc.at(now);

  // Order-only columns for items not started: one after what they wait on.
  const depth = new Map<string, number>();
  const col = (w: WorkItem, seen: Set<string>): number => {
    const d = depth.get(w.id);
    if (d !== undefined) return d;
    if (seen.has(w.id)) return 0;
    seen.add(w.id);
    let c = 0;
    for (const b of w.blocks ?? []) {
      const x = byId.get(b);
      if (x && x.status !== "done" && x.status !== "in_progress") c = Math.max(c, col(x, seen) + 1);
    }
    depth.set(w.id, c);
    return c;
  };
  const nextX = nowX + TL.pad * 2;

  const raw = timed.map(([w, s]) => {
    let x0: number, x1: number, kind: TimelineBar["kind"];
    if (s) {
      x0 = sc.at(s[0]);
      x1 = Math.max(sc.at(s[1]), x0 + TL.minBar);
      kind = w.status === "in_progress" ? "running" : w.claimed_at && w.claimed_at <= w.edited ? "span" : "point";
      if (kind === "point") x1 = x0;
    } else {
      x0 = nextX + col(w, new Set()) * TL.colWidth;
      x1 = x0 + TL.colWidth - 24;
      kind = "next";
    }
    return { item: w, x0, x1, kind, blocked: isBlocked(w, byId), lane: 0, row: 0 };
  });

  // Lanes: one per assignee, nobody last; rows packed so bars don't overlap.
  const keys = [...new Set(raw.map((b) => laneKey(b.item)))].sort((a, b) =>
    a === NOBODY ? 1 : b === NOBODY ? -1 : a === "operator" ? -1 : b === "operator" ? 1 : a.localeCompare(b),
  );
  const lanes: TimelineLayout["lanes"] = [];
  let top = 0;
  keys.forEach((key, li) => {
    const mine = raw.filter((b) => laneKey(b.item) === key).sort((a, b) => a.x0 - b.x0 || a.item.id.localeCompare(b.item.id));
    const ends: number[] = [];
    for (const b of mine) {
      const reach = b.kind === "next" || b.x1 - b.x0 >= TL.labelWidth ? b.x1 : b.x1 + TL.labelWidth;
      let r = ends.findIndex((e) => e + 6 <= b.x0);
      if (r < 0) {
        r = ends.length;
        ends.push(0);
      }
      ends[r] = reach;
      b.lane = li;
      b.row = r;
    }
    const height = Math.max(1, ends.length) * TL.rowHeight + TL.lanePad * 2;
    lanes.push({ key, top, height });
    top += height;
  });

  const links: TimelineLayout["links"] = [];
  for (const w of items) for (const b of w.blocks ?? []) if (shown.has(b)) links.push({ from: b, to: w.id });

  // Ticks inside each active stretch, far enough apart to read.
  const ticks: TimelineLayout["ticks"] = [];
  let lastDay = "";
  let prev = -Infinity;
  sc.segs.forEach(([a, b], i) => {
    const step = STEPS.find((s) => s * sc.px >= 90) ?? STEPS[STEPS.length - 1];
    const first = Math.ceil(a / step) * step;
    const marks = [a, ...Array.from({ length: Math.max(0, Math.floor((b - first) / step) + 1) }, (_, k) => first + k * step)];
    for (const t of marks) {
      if (t > b) break;
      const x = sc.starts[i] + (t - a) * sc.px;
      if (x - prev < 70) continue;
      const dayKey = new Date(t * 1000).toDateString();
      const day = dayKey !== lastDay;
      lastDay = dayKey;
      ticks.push({ x, label: tickLabel(t, day), day });
      prev = x;
    }
  });

  const nextLabel = raw.some((b) => b.kind === "next") ? nextX + 180 : nowX + 30;
  const maxX = Math.max(nextLabel, ...raw.map((b) => (b.kind === "next" ? b.x1 : b.x1 + TL.labelWidth)));
  return { lanes, bars: raw, links, ticks, breaks: sc.breaks, nowX, width: maxX + TL.pad, height: top };
}

const LANE_W = 130;
const AXIS_H = 26;

function clip(s: string, px: number): string {
  const n = Math.floor(px / 6.6);
  return s.length <= n ? s : n <= 1 ? "" : `${s.slice(0, n - 1)}…`;
}

export function WorkTimeline({
  items,
  all,
  laneLabel,
  onOpen,
  now = Date.now() / 1000,
}: {
  items: WorkItem[];
  all: WorkItem[];
  laneLabel: (key: string) => string;
  onOpen: (id: string) => void;
  now?: number;
}) {
  const L = useMemo(() => layoutTimeline(items, all, now), [items, all, now]);
  // Open on now, with a little of the past in view.
  const box = useRef<HTMLDivElement>(null);
  const placed = useRef(false);
  useEffect(() => {
    const el = box.current;
    if (!el || placed.current) return;
    placed.current = true;
    el.scrollLeft = Math.max(0, LANE_W + L.nowX - el.clientWidth * 0.6);
  }, [L.nowX]);
  const pos = new Map(L.bars.map((b) => [b.item.id, b]));
  const y = (b: TimelineBar) => AXIS_H + L.lanes[b.lane].top + TL.lanePad + b.row * TL.rowHeight + TL.rowHeight / 2;
  const W = L.width;
  const H = AXIS_H + L.height + 4;
  const bands = L.lanes.map((l, i) =>
    i % 2 === 1 ? <rect key={l.key} x={0} y={AXIS_H + l.top} width="100%" height={l.height} className="work-tl-band" /> : null,
  );
  return (
    <div ref={box} className="work-tl" role="figure" aria-label="work items on a timeline">
      <svg className="work-tl-lanes" width={LANE_W} height={H}>
        {bands}
        {L.lanes.map((l) => (
          <text key={l.key} x={8} y={AXIS_H + l.top + TL.lanePad + TL.rowHeight / 2} className="work-tl-lane" dominantBaseline="middle">
            {clip(laneLabel(l.key), LANE_W - 12)}
          </text>
        ))}
      </svg>
      <svg width={W} height={H} viewBox={`0 0 ${W} ${H}`}>
        <defs>
          <marker id="work-tl-arrow" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
            <path d="M0,0 L8,4 L0,8 z" className="work-tl-arrowhead" />
          </marker>
        </defs>
        {bands}
        <g>
          {L.ticks.map((t, i) => (
            <g key={i}>
              <line x1={t.x} x2={t.x} y1={AXIS_H - 4} y2={H} className={t.day ? "work-tl-grid day" : "work-tl-grid"} />
              <text x={t.x + 3} y={AXIS_H - 9} className="work-tl-tick">{t.label}</text>
            </g>
          ))}
          {L.breaks.map((x, i) => (
            <g key={i} className="work-tl-break">
              <title>A quiet stretch, shortened</title>
              <line x1={x - 3} x2={x - 3} y1={AXIS_H} y2={H} />
              <line x1={x + 3} x2={x + 3} y1={AXIS_H} y2={H} />
            </g>
          ))}
          <line x1={L.nowX} x2={L.nowX} y1={4} y2={H} className="work-tl-now" />
          <text x={L.nowX + 3} y={12} className="work-tl-tick now">now</text>
          {L.bars.some((b) => b.kind === "next") && (
            <text x={L.nowX + TL.pad * 2} y={AXIS_H - 9} className="work-tl-tick">next, in order (no times)</text>
          )}
          {L.links.map((k) => {
            const a = pos.get(k.from);
            const b = pos.get(k.to);
            if (!a || !b) return null;
            const x1 = a.x1 + (a.kind === "point" ? 5 : 0);
            const x2 = b.x0 - (b.kind === "point" ? 6 : 2);
            const y1 = y(a);
            const y2 = y(b);
            const dx = Math.max(24, Math.abs(x2 - x1) / 2);
            return (
              <path
                key={`${k.from}>${k.to}`}
                d={`M${x1},${y1} C${x1 + dx},${y1} ${x2 - dx},${y2} ${x2},${y2}`}
                className="work-tl-link"
                markerEnd="url(#work-tl-arrow)"
              />
            );
          })}
          {L.bars.map((b) => {
            const cy = y(b);
            const w = b.item;
            const label = `${w.id} ${w.title}`;
            const inside = b.kind === "next" || b.x1 - b.x0 >= TL.labelWidth;
            const cls = `work-tl-bar ${b.kind}${b.blocked ? " blocked" : ""}`;
            const tip = `${w.id}: ${w.title}\n${w.status.replace("_", " ")}${b.blocked ? ", waiting" : ""}${
              w.claimed_at ? `\nclaimed ${new Date(w.claimed_at * 1000).toLocaleString()}` : ""
            }${w.status === "done" ? `\nclosed ${new Date(w.edited * 1000).toLocaleString()}` : ""}${
              b.kind === "next" ? "\nnot started; placed after what it waits on" : ""
            }`;
            return (
              <g
                key={w.id}
                className={cls}
                role="button"
                tabIndex={0}
                aria-label={`${w.id} ${w.title}, ${w.status.replace("_", " ")}`}
                onClick={() => onOpen(w.id)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    onOpen(w.id);
                  }
                }}
              >
                <title>{tip}</title>
                {b.kind === "point" ? (
                  <path d={`M${b.x0},${cy - 6} L${b.x0 + 6},${cy} L${b.x0},${cy + 6} L${b.x0 - 6},${cy} z`} />
                ) : (
                  <rect x={b.x0} y={cy - 9} width={b.x1 - b.x0} height={18} rx={4} />
                )}
                <text
                  x={inside ? b.x0 + 6 : b.x1 + (b.kind === "point" ? 9 : 5)}
                  y={cy}
                  dominantBaseline="middle"
                  className={inside ? "in" : "out"}
                >
                  {b.blocked ? "⏸ " : ""}
                  {clip(label, (inside ? b.x1 - b.x0 - 10 : TL.labelWidth - 8) - (b.blocked ? 14 : 0))}
                </text>
              </g>
            );
          })}
        </g>
      </svg>
    </div>
  );
}
