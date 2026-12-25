// Usage (docs/USAGE.md, PROPOSALS-B §4): what every session consumed and
// cost, across the estate. Tokens come from each transcript (subagents
// folded in); money is the harness's own figure: the session's total, and
// what each turn Aspen recorded in the chosen range added to it. Grouped by
// session, node, repo, model, or project (usageGroups.ts).

import { useEffect, useMemo, useState } from "react";
import { Link } from "react-router-dom";
import { api, type MeshAnswer, type UsageRow } from "../api";
import { useBoards } from "../boardStatus";
import { usePoll } from "../hooks";
import { useHotkeys } from "../hotkeys";
import { ErrorBar } from "../components";
import { useAppData } from "../App";
import { PageHeader, Segmented } from "../pageHead";
import { aggregate, listed, NO_PROJECT, oldNodes, rangeFrom, type Group } from "../usageGroups";
import { fmtTokens } from "./sessionExtras";
import "./usage.css";

type Range = "today" | "week" | "all";
const GROUP_HEAD: Record<Group, string> = { session: "Session", node: "Node", repo: "Repo", model: "Model", project: "Project" };

export function fmtUsd(n: number | null | undefined): string {
  if (n === null || n === undefined) return "—";
  return n >= 100 ? `$${n.toFixed(0)}` : n >= 1 ? `$${n.toFixed(2)}` : `$${n.toFixed(3)}`;
}

export default function Usage() {
  const [range, setRange] = useState<Range>("today");
  // Which runtime a session runs on (H-9): from the fleet the console knows.
  const { agents } = useAppData();
  const harnessOf = (name: string) => agents.find((a) => a.name === name)?.harness ?? null;
  const [group, setGroup] = useState<Group>("session");
  const from = rangeFrom(range);
  const boards = useBoards();
  // A node still reading long transcripts answers a little later: look
  // again soon until each has.
  const [waiting, setWaiting] = useState(false);
  const poll = usePoll<{ from: number; rows: UsageRow[]; nodes: MeshAnswer[] }>(async () => {
    const r = await api.usage(from);
    setWaiting(r.nodes.some((n) => n.linked && !n.answered));
    return { from, ...r };
  }, waiting ? 2000 : 10000);
  // Costs from another range never show under this one's name.
  const inRange = poll.data?.from === from || (range === "week" && (poll.data?.from ?? 0) > 0 && Math.abs(poll.data!.from - from) <= 300);
  const { refresh } = poll;
  useEffect(() => {
    void refresh();
  }, [range, refresh]);
  const rows = useMemo(() => poll.data?.rows ?? [], [poll.data]);
  const late = (poll.data?.nodes ?? []).filter((n) => n.linked && !n.answered).map((n) => n.node);
  const old = oldNodes(rows);
  const aggs = useMemo(() => aggregate(rows, group, boards), [rows, group, boards]);
  const shared = group === "project" && aggs.some((a) => a.shared > 0);
  const totals = useMemo(() => aggregate(rows, "node").reduce(
    (t, a) => ({ cost: t.cost + a.cost, window: t.window + a.windowCost, output: t.output + a.output, input: t.input + a.input + a.cacheRead + a.cacheCreate }),
    { cost: 0, window: 0, output: 0, input: 0 },
  ), [rows]);

  useHotkeys("usage", [
    { key: "1", description: "by session", handler: () => setGroup("session") },
    { key: "2", description: "by node", handler: () => setGroup("node") },
    { key: "3", description: "by repo", handler: () => setGroup("repo") },
    { key: "4", description: "by model", handler: () => setGroup("model") },
    { key: "5", description: "by project", handler: () => setGroup("project") },
    { key: "t", description: "today / week / all", handler: () => setRange((r) => (r === "today" ? "week" : r === "week" ? "all" : "today")) },
  ]);

  return (
    <>
      <PageHeader
        className="usage-head"
        title="Usage"
        meta={
          <>
            {rows.length} sessions · {fmtUsd(totals.cost)} lifetime · {inRange ? fmtUsd(totals.window) : "—"} {range === "all" ? "observed" : range === "today" ? "today" : "this week"} · {fmtTokens(totals.input)} in · {fmtTokens(totals.output)} out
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
                  { id: "project", label: "Project", title: "By project (5)" },
                ]}
              />
            </span>
          </>
        }
      />
      <div className="stage-body usage-page">
        <ErrorBar error={poll.error} />
        <p className="page-lede usage-note">
          Lifetime figures come from the runtime: tokens from each transcript (subagents included) and the session cost the runtime reports. A fork's lifetime includes its parent's, up to the fork. The last column is what the turns in the chosen range cost, as Aspen recorded them.
          {shared && " A session on more than one project counts in full on each, and once in the total at the top."}
        </p>
        {late.length > 0 && <p className="page-lede usage-note" role="status">Waiting for {listed(late)}. {late.length === 1 ? "Its" : "Their"} sessions appear here when {late.length === 1 ? "it answers" : "they answer"}.</p>}
        {old.length > 0 && (
          <p className="page-lede usage-note">
            {listed(old)} {old.length === 1 ? "runs" : "run"} a version before 0.76.0, which counts a session's whole cost again after a restart, and counts tokens more than once. To correct {old.length === 1 ? "its" : "their"} figures, update {old.length === 1 ? "it" : "them"} on the <Link to="/mesh">Mesh page</Link>.
          </p>
        )}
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
                    ) : group === "project" ? (
                      <>
                        {a.key === NO_PROJECT ? <span className="dim">{a.label}</span> : <Link to={`/project/${encodeURIComponent(a.key)}`}>{a.label}</Link>}
                        {a.shared > 0 && <span className="dim usage-title"> {a.shared} also on another project</span>}
                      </>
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
                      {a.sideAsked > 0 && <span className="dim" title="Questions that other agents asked a side copy of this one. Each reads its context again."> · {a.sideAsked} consult{a.sideAsked === 1 ? "" : "s"}</span>}
                    </td>
                  )}
                  <td className="num mono cost">{a.costKnown ? fmtUsd(a.cost) : "—"}</td>
                  <td className="num mono cost">{group === "model" ? "" : inRange && a.windowKnown ? fmtUsd(a.windowCost) : "—"}</td>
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
