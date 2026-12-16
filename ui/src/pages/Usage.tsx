import { fmtTokens } from "./sessionExtras";
// Usage (docs/USAGE.md, PROPOSALS-B §4): what every session consumed and
// cost, across the estate. Tokens come from each transcript (subagents
// folded in); money is the harness's own figure — the session total it
// wrote to the transcript, and the per-turn deltas Aspen observed in the
// chosen window. Group by node, repo, or model.

import { useMemo, useState } from "react";
import { Link } from "react-router-dom";
import { api, type UsageRow } from "../api";
import { usePoll } from "../hooks";
import { useHotkeys } from "../hotkeys";
import { ErrorBar } from "../components";
import { useAppData } from "../App";
import { PageHeader, Segmented } from "../pageHead";
import "./usage.css";

type Range = "today" | "week" | "all";
type Group = "session" | "node" | "repo" | "model";
const GROUP_HEAD: Record<Group, string> = { session: "Session", node: "Node", repo: "Repo", model: "Model" };

function rangeFrom(r: Range): number {
  const now = Date.now() / 1000;
  if (r === "today") {
    const d = new Date();
    d.setHours(0, 0, 0, 0);
    return d.getTime() / 1000;
  }
  if (r === "week") return now - 7 * 86400;
  return 0;
}

export function fmtUsd(n: number | null | undefined): string {
  if (n === null || n === undefined) return "—";
  return n >= 100 ? `$${n.toFixed(0)}` : n >= 1 ? `$${n.toFixed(2)}` : `$${n.toFixed(3)}`;
}

interface Agg {
  key: string;
  rows: UsageRow[];
  input: number;
  output: number;
  cacheRead: number;
  cacheCreate: number;
  calls: number;
  turns: number;
  cost: number;
  costKnown: boolean;
  windowCost: number;
  windowTurns: number;
  subagents: number;
  models: Set<string>;
}

function aggregate(rows: UsageRow[], group: Group): Agg[] {
  const m = new Map<string, Agg>();
  const bump = (key: string, r: UsageRow, mu: { input: number; output: number; cache_read: number; cache_create: number; calls: number; cost_usd: number | null }, whole: boolean) => {
    const a =
      m.get(key) ??
      ({ key, rows: [], input: 0, output: 0, cacheRead: 0, cacheCreate: 0, calls: 0, turns: 0, cost: 0, costKnown: false, windowCost: 0, windowTurns: 0, subagents: 0, models: new Set() } as Agg);
    a.rows.push(r);
    a.input += mu.input;
    a.output += mu.output;
    a.cacheRead += mu.cache_read;
    a.cacheCreate += mu.cache_create;
    a.calls += mu.calls;
    if (whole) {
      a.turns += r.usage.turns;
      a.subagents += r.usage.subagents;
      a.windowCost += r.window.cost_usd;
      a.windowTurns += r.window.turns;
      if (r.usage.cost_usd !== null) {
        a.cost += r.usage.cost_usd;
        a.costKnown = true;
      }
      for (const [k, mu] of Object.entries(r.usage.models)) if (!k.startsWith("<") || mu.output > 0) a.models.add(k);
    } else if (mu.cost_usd !== null) {
      a.cost += mu.cost_usd;
      a.costKnown = true;
    }
    m.set(key, a);
  };
  for (const r of rows) {
    if (group === "model") {
      for (const [model, mu] of Object.entries(r.usage.models)) if (!model.startsWith("<") || mu.output > 0) bump(model, r, mu, false);
    } else {
      const key = group === "session" ? r.agent : group === "node" ? (r.node ?? "local") : `${r.channel}`;
      bump(key, r, r.usage.total, true);
    }
  }
  return [...m.values()].sort((a, b) => b.cost - a.cost || b.output - a.output);
}

export default function Usage() {
  const [range, setRange] = useState<Range>("today");
  // Which runtime a session runs on (H-9): from the fleet the console knows.
  const { agents } = useAppData();
  const harnessOf = (name: string) => agents.find((a) => a.name === name)?.harness ?? null;
  const [group, setGroup] = useState<Group>("session");
  const from = rangeFrom(range);
  const poll = usePoll<UsageRow[]>(() => api.usage(from), 10000);
  const rows = poll.data ?? [];
  const aggs = useMemo(() => aggregate(rows, group), [rows, group]);
  const totals = useMemo(() => aggregate(rows, "node").reduce(
    (t, a) => ({ cost: t.cost + a.cost, window: t.window + a.windowCost, output: t.output + a.output, input: t.input + a.input + a.cacheRead + a.cacheCreate }),
    { cost: 0, window: 0, output: 0, input: 0 },
  ), [rows]);

  useHotkeys("usage", [
    { key: "1", description: "by session", handler: () => setGroup("session") },
    { key: "2", description: "by node", handler: () => setGroup("node") },
    { key: "3", description: "by repo", handler: () => setGroup("repo") },
    { key: "4", description: "by model", handler: () => setGroup("model") },
    { key: "t", description: "today / week / all", handler: () => setRange((r) => (r === "today" ? "week" : r === "week" ? "all" : "today")) },
  ]);

  return (
    <>
      <PageHeader
        className="usage-head"
        title="Usage"
        meta={
          <>
            {rows.length} sessions · {fmtUsd(totals.cost)} lifetime · {fmtUsd(totals.window)} {range === "all" ? "observed" : range === "today" ? "today" : "this week"} · {fmtTokens(totals.input)} in · {fmtTokens(totals.output)} out
          </>
        }
        actions={
          <>
            <span className="usage-ctl">
              <span className="usage-ctl-label">Range</span>
              <Segmented<Range>
                label="Range"
                value={range}
                onChange={setRange}
                items={[
                  { id: "today", label: "Today", title: "Today (t cycles)" },
                  { id: "week", label: "Week", title: "The last 7 days (t cycles)" },
                  { id: "all", label: "All", title: "Everything recorded (t cycles)" },
                ]}
              />
            </span>
            <span className="usage-ctl">
              <span className="usage-ctl-label">Group by</span>
              <Segmented<Group>
                label="Group by"
                value={group}
                onChange={setGroup}
                items={[
                  { id: "session", label: "Session", title: "By session (1)" },
                  { id: "node", label: "Node", title: "By node (2)" },
                  { id: "repo", label: "Repo", title: "By repo (3)" },
                  { id: "model", label: "Model", title: "By model (4)" },
                ]}
              />
            </span>
          </>
        }
      />
      <div className="stage-body usage-page">
        <ErrorBar error={poll.error} />
        <p className="page-lede usage-note">
          Lifetime figures come from the runtime: tokens from each transcript (subagents included) and the session cost the runtime reports. The last column is the cost Aspen recorded turn by turn in the chosen range, on every node that was running.
        </p>
        <div className="usage-table-wrap usage-card">
          <table className="usage-table">
            <thead>
              <tr>
                <th>{GROUP_HEAD[group]}</th>
                {group !== "model" && <th className="num">Sessions</th>}
                <th className="num">Turns</th>
                <th className="num">Calls</th>
                <th className="num">In</th>
                <th className="num">Cache read</th>
                <th className="num">Cache write</th>
                <th className="num">Out</th>
                {group !== "model" && <th>Models</th>}
                <th className="num">Lifetime</th>
                <th className="num">{range === "all" ? "Observed" : range === "today" ? "Today" : "Week"}</th>
              </tr>
            </thead>
            <tbody>
              {aggs.map((a) => (
                <tr key={a.key}>
                  <td className="mono key-cell">
                    {group === "session" ? (
                      <Link to={`/session/${encodeURIComponent(a.key)}`}>
                        @{a.key}
                        {a.rows[0]?.live && <span className="live-dot" title="live" />}
                      </Link>
                    ) : group === "repo" ? (
                      `#${a.key}`
                    ) : (
                      a.key
                    )}
                    {group === "session" && harnessOf(a.key) && harnessOf(a.key) !== "claude" && (
                      <span className="chip mono harness-chip" title={`a ${harnessOf(a.key)} session`}> {harnessOf(a.key)}</span>
                    )}
                    {group === "session" && a.rows[0]?.title && <span className="dim usage-title"> {a.rows[0].title}</span>}
                  </td>
                  {group !== "model" && <td className="num mono">{a.rows.length}</td>}
                  <td className="num mono">{a.turns || "—"}</td>
                  <td className="num mono">{a.calls}</td>
                  <td className="num mono">{fmtTokens(a.input)}</td>
                  <td className="num mono">{fmtTokens(a.cacheRead)}</td>
                  <td className="num mono">{fmtTokens(a.cacheCreate)}</td>
                  <td className="num mono">{fmtTokens(a.output)}</td>
                  {group !== "model" && (
                    <td className="mono-meta models-cell">
                      {[...a.models]
                        .map((m) => m.replace(/^claude-/, ""))
                        .join(", ")}
                      {a.subagents > 0 && <span className="dim"> · {a.subagents} subagent{a.subagents === 1 ? "" : "s"}</span>}
                    </td>
                  )}
                  <td className="num mono cost">{a.costKnown ? fmtUsd(a.cost) : "—"}</td>
                  <td className="num mono cost">{group === "model" ? "" : fmtUsd(a.windowCost)}</td>
                </tr>
              ))}
              {aggs.length === 0 && (
                <tr>
                  <td colSpan={12} className="dim">
                    {poll.data === null ? "Loading…" : "No sessions with transcripts."}
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>
      </div>
    </>
  );
}
