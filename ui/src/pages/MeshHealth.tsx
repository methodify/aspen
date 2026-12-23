// Mesh → Health: how Aspen itself behaved on each of your machines
// (docs/MEASUREMENTS.md, PROPOSALS-2026-12-N §3). It compares this week with
// last week, or the version a machine runs with the one before. It starts no
// notices: a person comes here to look.

import { useMemo, useState, type ReactNode } from "react";
import { api, type Figure, type MeasureEntry, type MeshMeasurements } from "../api";
import { ErrorBar } from "../components";
import { changes, changeText, ENOUGH, FEATURES, fmtP95, fmtSpan, fmtValue, groupBy, linked, mean, p95, PAGES, pairs, saidTwice, sumSpans, timedName, total, type Compare, type Pair, type Span } from "../health";
import { openFeedback } from "../feedback";
import { usePoll } from "../hooks";
import { Segmented, Tabs } from "../pageHead";
import { listed } from "../usageGroups";
import "./health.css";

/** Weeks to ask for: an update further back has nothing to compare. */
const WEEKS = 5;
const ALL = "";
const ROWS = 12;

export default function MeshHealth() {
  const [by, setBy] = useState<Compare>("week");
  const [machine, setMachine] = useState(ALL);
  const [waiting, setWaiting] = useState(false);
  const poll = usePoll(async () => {
    const d = await api.meshMeasurements(WEEKS);
    setWaiting(d.nodes.some((n) => n.linked && !n.answered && !n.older));
    return d;
  }, waiting ? 2000 : 60000);
  const data = poll.data;
  const entries = useMemo(() => new Map((data?.list ?? []).map((e) => [e.name, e])), [data]);
  const every = useMemo(() => (data ? pairs(data, by) : []), [data, by]);
  const ps = useMemo(() => every.filter((p) => machine === ALL || p.node === machine), [every, machine]);
  const now = useMemo(() => sumSpans(ps.map((p) => p.now)), [ps]);
  const then = useMemo(() => sumSpans(ps.map((p) => p.then)), [ps]);

  if (!data) {
    return <div className="stage-body health">{poll.error ? <ErrorBar error={poll.error} /> : <div className="mono-meta">reading the measurements…</div>}</div>;
  }
  return (
    <div className="stage-body health">
      <ErrorBar error={poll.error} />
      <p className="page-lede">
        How Aspen itself behaved on your machines. The figures stay on each machine and hold no names, paths, or message text. To turn them off, run <code>aspen config measure off</code> on the machine.
      </p>
      <div className="health-ctl">
        <span className="health-label">Compare</span>
        <Segmented<Compare>
          label="Compare"
          value={by}
          onChange={setBy}
          items={[
            { id: "week", label: "Weeks", title: "This week with last week. A week begins on Monday, in UTC" },
            { id: "update", label: "Before and after an update", title: "The version each machine runs with the one it ran before, over the last 5 weeks" },
          ]}
        />
        <label className="health-label" htmlFor="health-machine">Machine</label>
        <select id="health-machine" value={machine} onChange={(e) => setMachine(e.target.value)}>
          <option value={ALL}>All machines</option>
          {data.nodes.map((n) => <option key={n.node}>{n.node}</option>)}
        </select>
        <span className="spacer" />
        <button type="button" className="btn sm" onClick={() => openFeedback(machine || undefined)} title="These figures as a report to read, copy, or save, and a link to open an issue">Report or send feedback</button>
      </div>
      <Missing d={data} by={by} have={every} />
      {ps.length > 0 && (
        <>
          <Changed ps={ps} entries={entries} by={by} />
          <Machines ps={ps} by={by} />
          <Slowest now={now} then={then} entries={entries} />
          <Carried now={now} then={then} />
          <Refused now={now} />
          <Used now={now} then={then} />
        </>
      )}
    </div>
  );
}

/** Which machines the figures leave out, and why. */
function Missing({ d, by, have }: { d: MeshMeasurements; by: Compare; have: Pair[] }) {
  const is = (names: string[], one: string, many: string) => names.length > 0 && <li>{listed(names)} {names.length === 1 ? one : many}</li>;
  const of = (f: (n: MeshMeasurements["nodes"][number]) => boolean | undefined) => d.nodes.filter(f).map((n) => n.node);
  const old = of((n) => n.older);
  const late = of((n) => !n.self && !n.older && !n.answered && n.linked);
  const away = (has: boolean) => of((n) => !n.self && !n.older && !n.linked && n.weeks.length > 0 === has);
  const kept = away(true);
  const gone = away(false);
  const off = of((n) => n.on === false);
  const single = by === "update" ? of((n) => n.weeks.length > 0 && !have.some((p) => p.node === n.node)) : [];
  if (old.length + late.length + kept.length + gone.length + off.length + single.length === 0) return null;
  return (
    <ul className="health-missing" role="status">
      {is(late, "hasn't answered yet.", "haven't answered yet.")}
      {is(kept, "isn't linked. The figures it sent earlier are here.", "aren't linked. The figures they sent earlier are here.")}
      {is(gone, "isn't linked, so its figures aren't here.", "aren't linked, so their figures aren't here.")}
      {is(old, "runs a version of Aspen that doesn't measure.", "run a version of Aspen that doesn't measure.")}
      {is(off, "has measuring turned off.", "have measuring turned off.")}
      {is(single, "ran only one version in the last 5 weeks, so there's no update to compare.", "ran only one version each in the last 5 weeks, so there's no update to compare.")}
    </ul>
  );
}

function Card({ title, note, tools, children }: { title: string; note?: ReactNode; tools?: ReactNode; children: ReactNode }) {
  return (
    <section className="health-card">
      <div className="health-head">
        <h2>{title}</h2>
        {tools}
      </div>
      {note && <p className="health-note">{note}</p>}
      {children}
    </section>
  );
}

function Changed({ ps, entries, by }: { ps: Pair[]; entries: Map<string, MeasureEntry>; by: Compare }) {
  const [all, setAll] = useState(false);
  const list = useMemo(() => changes(ps), [ps]);
  const some = ps.some((p) => p.now.secs > 0 && p.then.secs > 0);
  return (
    <Card title="What changed" note={by === "week" ? "This week so far, and last week." : "Since each machine's last update, and before it."}>
      {list.length === 0 ? (
        <p className="health-empty">
          {some ? "Nothing changed much, or there are too few figures to say." : by === "week" ? "There's nothing from last week to compare with yet." : "No machine has figures from before its update."}
        </p>
      ) : (
        <ul className="health-changes">
          {list.slice(0, all ? undefined : 8).map((c) => {
            const t = changeText(c, entries);
            const bad = c.kind === "slower" || c.kind === "more";
            return (
              <li key={`${c.node} ${c.name} ${c.what}`}>
                <span className={`health-mark ${bad ? "bad" : "good"}`}>{bad ? "worse" : "better"}</span>
                <span>
                  <span className="mono health-node">{c.node}</span>: {t.subject}{t.code && <code>{t.code}</code>}{t.rest}
                </span>
              </li>
            );
          })}
        </ul>
      )}
      {list.length > 8 && (
        <button type="button" className="btn ghost sm" onClick={() => setAll(!all)}>{all ? "show fewer" : `show all ${list.length}`}</button>
      )}
    </Card>
  );
}

/** A figure, and what it was. */
function Cell({ now, was }: { now: ReactNode; was?: string | null }) {
  return (
    <td>
      <span className="health-now">{now}</span>
      {was && was !== "—" && <span className="health-was">was {was}</span>}
    </td>
  );
}

const share = (s: Span): string => {
  const l = linked(s);
  return l ? `${Math.round((1 - l.none) * 100)}%` : "—";
};
const starts = (s: Span): string => {
  const n = total(s, "node.start").n;
  const bad = total(s, "node.start", 0, "unclean").n;
  return n === 0 ? "—" : bad > 0 ? `${n}, ${bad} after a crash` : `${n}`;
};
const updates = (s: Span): string => {
  const n = total(s, "update.ended").n;
  const bad = ["failed", "timed_out", "interrupted", "rolled_back"].reduce((a, how) => a + total(s, "update.ended", 1, how).n, 0);
  return n === 0 ? "—" : bad > 0 ? `${n}, ${bad} failed` : `${n}`;
};
const size = (s: Span, name: string): string => {
  const f = total(s, name);
  return f.n > 0 ? fmtValue("bytes", mean(f)) : "—";
};
const drops = (s: Span): string => (s.secs > 0 ? `${total(s, "link.down").n}` : "—");
const waits = (s: Span): string => {
  const f = total(s, "bus.delivered");
  return f.n > 0 ? fmtValue("seconds", mean(f)) : "—";
};

const COLUMNS: [string, string, (s: Span) => string][] = [
  ["Linked", "The share of the time that this machine was linked to the others. A computer that is asleep counts as not linked", share],
  ["Drops", "Times a link to another machine dropped", drops],
  ["Messages wait", "On average, from sent to delivered to an agent on this machine", waits],
  ["Starts", "Times the node started. After a crash: it hadn't stopped normally, which a power cut causes too", starts],
  ["Updates", "Updates of Aspen and the runtimes that ended", updates],
  ["Memory", "What the node itself uses, on average", (s) => size(s, "node.memory")],
  ["Database", "The size of the node's database, on average", (s) => size(s, "store.size")],
];

function Machines({ ps, by }: { ps: Pair[]; by: Compare }) {
  return (
    <Card title="Machines">
      <div className="health-scroll">
        <table className="health-table">
          <thead>
            <tr>
              <th>Machine</th>
              <th title="How long the figures cover, from the first to the last">{by === "update" ? "Version" : "Covers"}</th>
              {COLUMNS.map(([name, title]) => <th key={name} title={title}>{name}</th>)}
            </tr>
          </thead>
          <tbody>
            {ps.map((p) => (
              <tr key={p.node}>
                <th scope="row" className="mono">{p.node}</th>
                {p.versions ? (
                  <Cell now={`${p.versions[0]}, ${fmtSpan(p.now.secs)}`} was={`${p.versions[1]}, ${fmtSpan(p.then.secs)}`} />
                ) : (
                  <Cell now={p.now.secs > 0 ? fmtSpan(p.now.secs) : "—"} was={p.then.secs > 0 ? fmtSpan(p.then.secs) : null} />
                )}
                {COLUMNS.map(([name, , f]) => <Cell key={name} now={f(p.now)} was={f(p.then)} />)}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </Card>
  );
}

type Timed = "page.time" | "console.time" | "api.time" | "call.time" | "tool.time";
/** `few`: how many it takes to be listed; people open a page less often than a console calls. */
const TIMED: Record<Timed, { head: string; note: string; by?: number[]; few?: number; of?: string }> = {
  "page.time": { head: "Page", note: "From opening a page until it showed everything it asked for.", by: [0, 1], few: 5, of: "visits" },
  "console.time": { head: "Route", note: "What the console waited for, with the time on the network.", by: [0, 1] },
  "api.time": { head: "Route", note: "The node's part of what the console waited for." },
  "call.time": { head: "Operation", note: "What one machine asked another for, with the time on the network." },
  "tool.time": { head: "Tool", note: "Aspen's own tools, as agents called them." },
};

function Slowest({ now, then, entries }: { now: Span; then: Span; entries: Map<string, MeasureEntry> }) {
  const [name, setName] = useState<Timed>("page.time");
  const { head, note, by = [0], few = ENOUGH, of = "calls" } = TIMED[name];
  const e = entries.get(name);
  const before = groupBy(then, name, by);
  const sizes = groupBy(now, "api.size", [0]);
  const rows = [...groupBy(now, name, by)]
    .filter(([, f]) => f.n >= few)
    .sort((a, b) => p95(b[1]) - p95(a[1]) || mean(b[1]) - mean(a[1]))
    .slice(0, ROWS);
  const avg = (f: Figure | undefined) => (f && f.n > 0 && e ? fmtValue(e.unit, mean(f)) : "—");
  return (
    <Card
      title="Slowest"
      note={`${note} Sorted by the time that 95% of ${of} stayed under. Anything with fewer than ${few} ${of} isn't listed.`}
      tools={
        <Tabs<Timed>
          label="What is timed"
          value={name}
          onChange={setName}
          items={[
            { id: "page.time", label: "Pages" },
            { id: "console.time", label: "Calls from the console" },
            { id: "api.time", label: "Answers to the console" },
            { id: "call.time", label: "Between machines" },
            { id: "tool.time", label: "Aspen's tools" },
          ]}
        />
      }
    >
      {rows.length === 0 ? (
        <p className="health-empty">Nothing has {few} {of} yet.</p>
      ) : (
        <div className="health-scroll">
          <table className="health-table">
            <thead>
              <tr>
                <th>{head}</th>
                <th>95% of {of}</th>
                <th>Average</th>
                <th>{of === "calls" ? "Calls" : "Visits"}</th>
                {name === "api.time" && <th>Average size</th>}
              </tr>
            </thead>
            <tbody>
              {rows.map(([k, f]) => {
                const b = before.get(k);
                const sz = sizes.get(k);
                return (
                  <tr key={k}>
                    <th scope="row" className={name === "page.time" ? undefined : "mono"}>{timedName(name, k)}</th>
                    <Cell now={fmtP95(e, f)} was={fmtP95(e, b)} />
                    <Cell now={avg(f)} was={avg(b)} />
                    <Cell now={f.n.toLocaleString()} />
                    {name === "api.time" && <Cell now={sz ? fmtValue("bytes", mean(sz)) : "—"} />}
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </Card>
  );
}

function Carried({ now, then }: { now: Span; then: Span }) {
  const via = (s: Span) => ({ relay: total(s, "link.sent", 1, "relay"), all: total(s, "link.sent") });
  const a = via(now);
  const b = via(then);
  const part = (x: ReturnType<typeof via>) => (x.all.sum ? `${Math.round(((x.relay.sum ?? 0) / x.all.sum) * 100)}%` : "—");
  const relayed = groupBy(now, "link.sent", [0, 1]);
  const rows = [...groupBy(now, "link.sent", [0])]
    .map(([k, f]) => ({ k, f, relay: relayed.get(`${k}|relay`) }))
    .sort((x, y) => (y.relay?.sum ?? 0) - (x.relay?.sum ?? 0) || (y.f.sum ?? 0) - (x.f.sum ?? 0))
    .slice(0, ROWS);
  const bytes = (f: Figure | undefined) => (f ? fmtValue("bytes", f.sum ?? 0) : "—");
  return (
    <Card
      title="What the network carried"
      note={a.all.n === 0 ? undefined : (
        <>
          These machines sent {bytes(a.all)} to each other and to consoles, {part(a)} of it through a relay{b.all.n > 0 ? ` (before: ${part(b)})` : ""}.
        </>
      )}
    >
      {rows.length === 0 ? (
        <p className="health-empty">Nothing yet.</p>
      ) : (
        <div className="health-scroll">
          <table className="health-table">
            <thead>
              <tr>
                <th>Message</th>
                <th>Through a relay</th>
                <th>Directly</th>
                <th>Messages</th>
                <th>Average size</th>
              </tr>
            </thead>
            <tbody>
              {rows.map(({ k, f, relay }) => (
                <tr key={k}>
                  <th scope="row" className="mono">{k}</th>
                  <Cell now={bytes(relay)} />
                  <Cell now={bytes(relayed.get(`${k}|direct`))} />
                  <Cell now={f.n.toLocaleString()} />
                  <Cell now={fmtValue("bytes", mean(f))} />
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Card>
  );
}

const FAILS: [string, string][] = [
  ["api.error", "Answer to the console"],
  ["call.failed", "Call between machines"],
  ["tool.refused", "Aspen's tool"],
  ["console.error", "Action in the console"],
];

function Refused({ now }: { now: Span }) {
  const rows = FAILS.flatMap(([name, kind]) =>
    [...groupBy(now, name, [0, 1])].filter(([k]) => !saidTwice(name, k)).map(([k, f]) => {
      const [what, why] = k.split("|");
      return { kind, what, why: name === "api.error" ? `error ${why}` : name === "console.error" ? "no answer" : why.replace(/_/g, " "), n: f.n };
    }),
  )
    .sort((a, b) => b.n - a.n)
    .slice(0, ROWS);
  if (rows.length === 0) return null;
  return (
    <Card title="What failed or was refused" note="The most frequent. A 404 or a refusal can be the right answer; many of one kind are worth a look.">
      <div className="health-scroll">
        <table className="health-table">
          <thead>
            <tr>
              <th>What</th>
              <th>Kind</th>
              <th>Why</th>
              <th>Times</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => (
              <tr key={`${r.kind} ${r.what} ${r.why}`}>
                <th scope="row" className="mono">{r.what}</th>
                <Cell now={r.kind} />
                <Cell now={r.why} />
                <Cell now={r.n.toLocaleString()} />
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </Card>
  );
}

/** What people and agents use, and what has no use recorded. */
function Used({ now, then }: { now: Span; then: Span }) {
  const [what, setWhat] = useState<"feature.used" | "page.open">("feature.used");
  const pages = what === "page.open";
  const names = pages ? PAGES : FEATURES;
  const all = groupBy(now, what, [0]);
  const before = groupBy(then, what, [0]);
  const by = groupBy(now, what, [0, 1]);
  const rows = [...all].sort((a, b) => b[1].n - a[1].n);
  const none = Object.keys(names).filter((k) => !all.has(k)).map((k) => names[k]);
  return (
    <Card
      title="What is used"
      note={pages ? "How often someone opened each page of the console." : "How often each feature worked for a person, or for an agent with Aspen's tools."}
      tools={
        <Tabs<typeof what>
          label="What is counted"
          value={what}
          onChange={setWhat}
          items={[
            { id: "feature.used", label: "Features" },
            { id: "page.open", label: "Pages" },
          ]}
        />
      }
    >
      {rows.length === 0 ? (
        <p className="health-empty">Nothing yet.</p>
      ) : (
        <>
          <div className="health-scroll">
            <table className="health-table">
              <thead>
                <tr>
                  <th>{pages ? "Page" : "Feature"}</th>
                  <th>Times</th>
                  {!pages && <th>By people</th>}
                  {!pages && <th>By agents</th>}
                </tr>
              </thead>
              <tbody>
                {rows.map(([k, f]) => (
                  <tr key={k}>
                    <th scope="row">{names[k] ?? k}</th>
                    <Cell now={f.n.toLocaleString()} was={before.get(k)?.n.toLocaleString()} />
                    {!pages && <Cell now={(by.get(`${k}|person`)?.n ?? 0).toLocaleString()} />}
                    {!pages && <Cell now={(by.get(`${k}|agent`)?.n ?? 0).toLocaleString()} />}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          {none.length > 0 && <p className="health-note">No use recorded: {none.join(", ")}.</p>}
        </>
      )}
    </Card>
  );
}
