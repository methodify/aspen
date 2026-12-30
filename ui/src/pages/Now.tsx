// Now — the operator's home. Two bands, one question each:
//
//   NEEDS YOU   everything waiting on a decision, answerable in place:
//               permission gates, questions, operator mail, agents that
//               just finished an ask (your cue to give the next one),
//               agents blocked on a peer, and exits.
//   ACTIVITY    everything running beside a main turn anywhere in the
//               estate — subagents, background tasks, workflows,
//               monitors — one row each (PROPOSALS-B §2). Absent when
//               nothing runs.
//   THE FLEET   every live agent as a WORK card — what it was asked, what
//               it's doing right now and for how long, what it has changed,
//               how far through its context, what it cost. Presence is a
//               byte; this is the story. Long-idle and dead agents fold
//               into a strip at the bottom.
//
// This replaces Command, Sessions, and the rail's fleet list.

import { backgroundLabel } from "../background";
import { PausedChip } from "../usageLimit";
import { usePeople, whoLabel } from "../people";
import { useEffect, useMemo, useState } from "react";
import { scoped } from "../profiles";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import {
  api,
  serverNow,
  type Activity,
  type FleetActivityItem,
  type Agent,
  type BusMessage,
  type Needs,
  type Urgency,
} from "../api";
import { usePoll } from "../hooks";
import { useAppData } from "../App";
import { HeadFilter, PageHeader } from "../pageHead";
import { Icon } from "../icons";
import { useHotkeys } from "../hotkeys";
import { useLiveGate, useTrustedStart } from "../trust";
import { openNewSession } from "../sessionStart";
import { AdoptionCard, MemoryConflictCard, NodeChip, PermCard, QuestionCard } from "../needs";
import { SignInCard, TrustCard } from "../signIn";
import { RuntimeUpdateCard } from "./RuntimeTable";
import { UpdateCard } from "../servicing";
import {
  ClassSelect,
  Empty,
  ErrorBar,
  MessageRow,
  Meter,
  presenceOf,
  relTime,
} from "../components";
import "./command.css";
import "./now.css";
import { WatchLine } from "../watchMark";
import { fmtElapsed, fmtTokens, meterMax } from "./sessionExtras";
import { MentionField } from "../mentions";
import { FleetNotice, OpenTerms } from "../orgTerms";

const FINISHED_WINDOW_S = 30 * 60;
const LONG_IDLE_S = 2 * 60 * 60;

function fmtDur(s: number): string {
  if (s < 60) return `${Math.max(0, Math.round(s))}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
  return `${Math.floor(s / 86400)}d`;
}

function ctxPct(a: Agent): number | null {
  const s = a.summary;
  if (!s?.context_tokens) return null;
  // Against where the agent compacts when known (100% = it compacts
  // now), else the model's window.
  const { max } = meterMax(s);
  return Math.min(100, Math.round((s.context_tokens / max) * 100));
}

function ctxTitle(s: NonNullable<Agent["summary"]>): string {
  const { max, compacts } = meterMax(s);
  const used = `about ${fmtTokens(s.context_tokens ?? 0)} tokens in the last request`;
  return compacts
    ? `${used}; it compacts at ${fmtTokens(max)}${s.context_window ? ` (the model holds ${fmtTokens(s.context_window)})` : ""}`
    : `${used} of the model's ${fmtTokens(max)}`;
}

/** Derived cue: finished the last ask and went idle recently, with no
 *  newer ask since — the operator's moment to direct. */
function finishedRecently(a: Agent, now: number): boolean {
  const s = a.summary;
  if (!a.live || a.turn_state === "busy" || !s?.idle_since || !s.last_ask_at) return false;
  if (s.idle_since < s.last_ask_at) return false;
  return now - s.idle_since < FINISHED_WINDOW_S;
}

function GitChip({ a }: { a: Agent }) {
  const g = a.git;
  if (!g) return null;
  return (
    <span
      className="mono-meta"
      title={`git: ${g.branch ?? "detached"} · ${g.dirty} changed · +${g.ahead}/−${g.behind}`}
    >
      ⎇ {g.branch ?? "detached"}
      {g.dirty > 0 && <span style={{ color: "var(--sig-normal)" }}> · {g.dirty} changed</span>}
      {(g.ahead > 0 || g.behind > 0) && ` · +${g.ahead}/−${g.behind}`}
    </span>
  );
}

function WorkCard({
  a,
  now,
  onOpen,
  onInterrupt,
  onStop,
  onBring,
}: {
  a: Agent;
  now: number;
  onOpen: () => void;
  onInterrupt: () => void;
  onStop: () => void;
  onBring: () => void;
}) {
  const p = presenceOf(a.live, a.turn_state);
  const s = a.summary;
  const pct = ctxPct(a);
  const busyFor = a.busy_since != null ? now - a.busy_since : null;
  const idleFor = s?.idle_since != null ? now - s.idle_since : null;
  const state =
    a.turn_state === "busy"
      ? `${a.last_tool ?? "thinking"}${busyFor != null ? ` · ${fmtDur(busyFor)}` : ""}`
      : idleFor != null
        ? `idle ${fmtDur(idleFor)}`
        : "idle";
  return (
    <div
      className={`work-card ${p}`}
      role="link"
      tabIndex={0}
      onClick={onOpen}
      onKeyDown={(e) => {
        if (e.key === "Enter") onOpen();
      }}
    >
      <div className="wc-head">
        <Meter presence={p} />
        <span className="wc-name mono">@{a.bare ?? a.name}</span>
        {a.title && <span className="wc-title">{a.title}</span>}
        <span className="mono-meta">#{a.channel}</span>
        {a.node && a.remote && <NodeChip node={a.node} />}
        {a.mesh && <span className="chip mono" title="reached through this mesh">{a.mesh}</span>}
        {a.harness && a.harness !== "claude" && (
          <span className="chip mono harness-chip" title={`runs on ${a.harness}`}>{a.harness}</span>
        )}
        <PausedChip limit={s?.limit} harness={a.harness} />
        {a.mcp && (a.mcp.failed > 0 || a.mcp.needs_auth > 0) && (
          <span className="chip mono gating" title={`${a.mcp.failed} MCP server(s) failed, ${a.mcp.needs_auth} need authentication — open the session's mcp menu`}>
            mcp {a.mcp.failed + a.mcp.needs_auth} down
          </span>
        )}
        <span style={{ flex: 1 }} />
        <span className={`wc-state ${p}`}>{state}</span>
        {(a.activities?.running ?? 0) > 0 && (
          <span className="chip mono activity-chip" title="background work beside the main turn">
            {backgroundLabel(a.activities)}
          </span>
        )}
        {a.pending > 0 && (
          <span className="chip mono" style={{ color: "var(--sig-gate)" }}>
            {a.pending} pending
          </span>
        )}
      </div>
      <GitChip a={a} />
      <div className="wc-story">
        {s?.watch && (
          <div className="wc-watch">
            <WatchLine name={a.name} harness={a.harness} watch={s.watch} compact />
          </div>
        )}
        {s?.last_ask ? (
          <div className="wc-ask">
            <span className="wc-k">asked</span> {s.last_ask}
          </div>
        ) : (
          <div className="wc-ask dim">nothing asked since it started</div>
        )}
        {s?.last_reply && a.turn_state !== "busy" && (
          <div className="wc-reply">
            <span className="wc-k">said</span> {s.last_reply}
          </div>
        )}
      </div>
      <div className="wc-stats">
        <span title="turns since it started">{s?.turns ?? 0} turns</span>
        {pct !== null && (
          <span title={s ? ctxTitle(s) : undefined}>
            <span className="ctx-bar" aria-hidden>
              <span style={{ width: `${pct}%` }} />
            </span>
            ctx {pct}%
          </span>
        )}
        {s?.cost_usd != null && <span>${s.cost_usd.toFixed(2)}</span>}
        {s && s.files_touched > 0 && (
          <span title={s.files.join("\n")} style={{ color: "var(--sig-normal)" }}>
            {s.files_touched} file{s.files_touched === 1 ? "" : "s"} touched
          </span>
        )}
        <span style={{ flex: 1 }} />
        {a.turn_state === "busy" && (
          <button
            className="btn ghost sm"
            onClick={(e) => {
              e.stopPropagation();
              onInterrupt();
            }}
          >
            interrupt
          </button>
        )}
        {a.remote && (
          <button
            className="btn ghost sm"
            onClick={(e) => {
              e.stopPropagation();
              onBring();
            }}
            title="move this agent to this console's node"
          >
            bring here
          </button>
        )}
        <button
          className="btn ghost sm"
          onClick={(e) => {
            e.stopPropagation();
            onStop();
          }}
        >
          stop
        </button>
      </div>
    </div>
  );
}

export default function Now() {
  const nav = useNavigate();
  const { agents, refreshAgents, refreshInbox, node } = useAppData();
  const activityPoll = usePoll<Activity>(api.activity, 3000, ["agents"]);
  const needsPoll = usePoll<Needs>(api.needs, 2000, ["needs"]);
  const fleetActs = usePoll<FleetActivityItem[]>(api.fleetActivities, 3000, ["agents"]);
  const trust = useTrustedStart();
  const liveGate = useLiveGate();
  const [params, setParams] = useSearchParams();
  // `/?new=<template>` (a template's *start…*): the new-session dialog.
  const newFrom = params.get("new");
  useEffect(() => {
    if (newFrom === null) return;
    openNewSession(newFrom ? { template: newFrom } : {});
    setParams({}, { replace: true });
  }, [newFrom, setParams]);
  const [query, setQuery] = useState("");
  const [err, setErr] = useState<string | null>(null);
  // The message being answered: one card's box opens, not every card from
  // the same sender (they all matched the sender before, and shared one
  // text). The draft is kept per recipient.
  const [replyMsg, setReplyMsg] = useState<string | null>(null);
  const [replyTo, setReplyToRaw] = useState<string | null>(null);
  const setReplyTo = (to: string | null, msg: string | null = null) => {
    setReplyToRaw(to);
    setReplyMsg(to ? msg : null);
  };
  const [replyText, setReplyTextRaw] = useState("");
  // Reply drafts survive leaving the view (PROPOSALS §1), per recipient.
  const setReplyText = (t: string) => {
    setReplyTextRaw(t);
    try {
      if (t) localStorage.setItem(scoped(`aspen.draft.now.${replyTo ?? ""}`), t);
      else localStorage.removeItem(scoped(`aspen.draft.now.${replyTo ?? ""}`));
    } catch {
      // storage unavailable
    }
  };
  useEffect(() => {
    if (!replyTo) return;
    try {
      setReplyTextRaw(localStorage.getItem(scoped(`aspen.draft.now.${replyTo}`)) ?? "");
    } catch {
      // storage unavailable
    }
  }, [replyTo]);
  const [replyClass, setReplyClass] = useState<Urgency>("normal");
  const [showFolded, setShowFolded] = useState(false);
  // The node's clock: busy_since, idle_since and the rest are its times.
  const now = serverNow();

  useHotkeys("now", [
    { key: "n", description: "start an agent", handler: () => openNewSession() },
    { key: "/", description: "filter agents", handler: () => document.getElementById("now-filter")?.focus() },
  ]);

  const prompts = needsPoll.data?.prompts ?? [];
  // A card dismissed (or answered) leaves at once; the node is told in the
  // background (PROPOSALS-2026-11-D §D-2: it took 3–5 s to register).
  const [gone, setGone] = useState<Set<string>>(new Set());
  const mailKey = (m: { node?: string | null; id: number }) => `${m.node ?? ""}:${m.id}`;
  const inbox = (needsPoll.data?.inbox ?? []).filter((m) => !gone.has(mailKey(m)));
  const markRead = (m: { node?: string | null; id: number }) => {
    setGone((g) => new Set(g).add(mailKey(m)));
    void api
      .markMail([{ node: m.node ?? null, id: m.id }], true)
      .then(() => Promise.all([needsPoll.refresh(), refreshInbox()]))
      .catch(() => setGone((g) => {
        const n = new Set(g);
        n.delete(mailKey(m));
        return n;
      }));
  };
  const meshLine = (() => {
    const ns = (needsPoll.data?.nodes ?? []).filter((n) => !n.self);
    if (ns.length === 0) return null;
    const silent = ns.filter((n) => n.age === null || n.linked === false);
    const oldest = Math.max(0, ...ns.filter((n) => n.age !== null).map((n) => n.age!));
    return `${ns.length + 1} nodes asked${oldest > 0 ? `, the oldest answer ${Math.round(oldest)} s old` : ""}${silent.length ? ` · no answer from ${silent.map((n) => n.node).join(", ")}` : ""}`;
  })();
  const adoptions = needsPoll.data?.adoptions ?? [];
  const waiting = activityPoll.data?.waiting ?? [];

  const q = query.trim().toLowerCase();
  const match = (a: Agent) =>
    q === "" ||
    a.name.toLowerCase().includes(q) ||
    a.channel.toLowerCase().includes(q) ||
    (a.title ?? "").toLowerCase().includes(q);

  const { active, folded } = useMemo(() => {
    const active: Agent[] = [];
    const folded: Agent[] = [];
    for (const a of agents.filter(match)) {
      const idleFor = a.summary?.idle_since != null ? now - a.summary.idle_since : null;
      // A paused agent (a usage limit) stays in view until it continues.
      if (!a.live || (idleFor != null && idleFor > LONG_IDLE_S && !a.summary?.limit)) folded.push(a);
      else active.push(a);
    }
    const rank = (a: Agent) => (a.turn_state === "busy" ? 0 : a.pending > 0 ? 1 : 2);
    active.sort((x, y) => rank(x) - rank(y) || x.name.localeCompare(y.name));
    return { active, folded };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agents, q]);

  const finished = active.filter((a) => finishedRecently(a, now));
  const exited = agents.filter(
    (a) => !a.live && a.last_exit_at != null && now - a.last_exit_at < FINISHED_WINDOW_S,
  );
  const updateNeed =
    node && ((node.update_available && !node.update_skipped) || (node.service_state && node.service_state !== "ready") || node.withdrawn)
      ? 1
      : 0;
  const memoryConflicts = needsPoll.data?.memory?.length ?? 0;
  const signins = needsPoll.data?.signin ?? [];
  const badDisks = needsPoll.data?.disk ?? [];
  const badUpdates = needsPoll.data?.runtimes ?? [];
  const orgSignIns = needsPoll.data?.org_sign_in ?? [];
  const orgTerms = needsPoll.data?.org_terms ?? [];
  const orgFleet = needsPoll.data?.org_fleet ?? [];
  const trustOps = needsPoll.data?.trust ?? [];
  const myWork = needsPoll.data?.work ?? [];
  const people = usePeople();
  const requests = needsPoll.data?.requests ?? [];
  const needsCount =
    prompts.length + inbox.length + adoptions.length + finished.length + waiting.length + exited.length + updateNeed + memoryConflicts + signins.length + badDisks.length + badUpdates.length + orgSignIns.length + orgTerms.length + orgFleet.length + (trustOps.length > 0 ? 1 : 0) + myWork.length + requests.length;

  async function sendReply(to: string, answered?: { node?: string | null; id: number }) {
    if (!replyText.trim()) return;
    setErr(null);
    try {
      await api.busSend({ to: `@${to}`, body: replyText.trim(), urgency: replyClass });
      setReplyTo(null);
      setReplyText("");
      // Answering a message is reading it (that one, not the sender's others).
      if (answered) markRead(answered);
      await refreshInbox();
    } catch (e) {
      setErr(e instanceof Error ? e.message : "send failed");
    }
  }

  async function act(label: string, f: () => Promise<unknown>) {
    setErr(null);
    try {
      await f();
      await refreshAgents();
    } catch (e) {
      setErr(`${label}: ${e instanceof Error ? e.message : "failed"}`);
    }
  }

  const busy = agents.filter((a) => a.live && a.turn_state === "busy").length;
  const idle = agents.filter((a) => a.live && a.turn_state !== "busy").length;

  return (
    <>
      <PageHeader
        title="Now"
        meta={
          <>
            {busy} busy · {idle} idle · {agents.length - busy - idle} down
            {needsCount > 0 && <span className="now-need-count"> · {needsCount} need you</span>}
          </>
        }
        actions={
          <>
            <HeadFilter id="now-filter" value={query} onChange={setQuery} placeholder="Filter @name, #repo, title" />
            <button className="btn primary sm btn-icon" onClick={() => openNewSession()} title="Start an agent">
              <Icon name="plus" size={15} /> New agent
            </button>
          </>
        }
      />
      <div className="stage-body now-page">
        {trust.dialog}
        {liveGate.dialog}
        <ErrorBar error={err} />
        <div className="now-cols">
        <div className="now-col">

        {/* ─────────────────────────── NEEDS YOU ─────────────────────────── */}
        <section className="now-band">
          <div className="now-band-head">
            <span className="label">Needs you</span>
            <span className="mono-meta">{needsCount === 0 ? "nothing" : `${needsCount}`}</span>
            <span style={{ flex: 1 }} />
            {meshLine && <span className="mono-meta" title="messages to you and prompts, collected from every node">{meshLine}</span>}
            <Link className="mono-meta" to="/flow?view=inbox" title="every message to you, read ones too">all mail →</Link>
          </div>
          <UpdateCard />
          <TrustCard list={trustOps} onDone={() => void needsPoll.refresh()} />
          {orgSignIns.map((o) =>
            o.stopped ? (
              <div key={`org:${o.node}:${o.mesh}`} className="need-card">
                <div className="mesh-row" style={{ flexWrap: "wrap" }}>
                  <span className="mono" style={{ color: "var(--text-hi)" }}>{orgOutTitle(o.stopped, o.node, o.name || o.mesh)}</span>
                  <span className="micro" style={{ flexBasis: "100%", color: "var(--text-dim)" }} title={o.message}>
                    {o.node} no longer renews its certificate in {o.name || o.mesh} or connects to its relay. Work on {o.node} continues.{" "}
                    {o.stopped === "person_inactive" ? `To use ${o.node} there again, ask an administrator of ${o.name || o.mesh}, then run ` : `To add ${o.node} again, run `}
                    <code>aspen login {o.url}</code> on {o.node}.
                  </span>
                </div>
              </div>
            ) : (
              <div key={`org:${o.node}:${o.mesh}`} className="need-card">
                <div className="mesh-row" style={{ flexWrap: "wrap" }}>
                  <span className="mono" style={{ color: "var(--text-hi)" }}>{o.node} needs a sign-in to {o.name || o.mesh}</span>
                  <span className="micro" style={{ flexBasis: "100%", color: "var(--text-dim)" }} title={o.message}>
                    To keep {o.node} in {o.name || o.mesh}, run <code>aspen login {o.url}</code> on {o.node}. Work on {o.node} continues meanwhile. If its certificate there ends first, its links to the organization's nodes stop until you do.
                  </span>
                </div>
              </div>
            ),
          )}
          {orgTerms.map((o) => (
            <div key={`terms:${o.node}:${o.mesh}`} className="need-card">
              <div className="mesh-row" style={{ flexWrap: "wrap" }}>
                <span className="mono" style={{ color: "var(--text-hi)" }}>
                  {o.terms?.accepted ? `${o.name} changes its terms for ${o.node}` : `${o.name} has terms for ${o.node}`}
                </span>
                <OpenTerms org={o.name} node={o.node} open={o.terms?.open ?? null} refused={o.refused} />
              </div>
            </div>
          ))}
          {orgFleet.map((o) => (
            <div key={`fleet:${o.node}:${o.mesh}`} className="need-card">
              <div className="mesh-row" style={{ flexWrap: "wrap" }}>
                <span className="mono" style={{ color: "var(--text-hi)" }}>{o.name} asks for newer versions on {o.node}</span>
                {o.notice?.urgent && <span className="chip mono" style={{ color: "var(--sig-gate)", borderColor: "var(--sig-gate)" }}>urgent</span>}
                <FleetNotice org={o.name} node={o.node} notice={o.notice} refused={o.refused} onDone={needsPoll.refresh} />
              </div>
            </div>
          ))}
          {signins.map((st) => (
            <SignInCard key={`signin:${st.node}:${st.harness}`} st={st} onDone={() => void needsPoll.refresh()} />
          ))}
          {badDisks.map((d) => (
            <div key={`disk:${d.node}`} className="need-card need-cue" style={{ flexWrap: "wrap" }}>
              <span className="chip mono" style={{ color: "var(--sig-error)" }}>disk</span>
              <div style={{ flex: 1, minWidth: 0 }} title={d.error}>
                {d.said} <span className="mono-meta">since {relTime(d.since)} ago</span>
              </div>
              <Link className="btn sm" to="/mesh?view=machines">open Machines</Link>
            </div>
          ))}
          {badUpdates.map((r) => (
            <RuntimeUpdateCard key={`runtime:${r.node}:${r.harness}`} run={r} onDone={() => void needsPoll.refresh()} />
          ))}
          {adoptions.map((a) => (
            <AdoptionCard key={`ad:${a.node ?? ""}:${a.id}`} a={a} onDone={() => void Promise.all([needsPoll.refresh(), refreshAgents()])} />
          ))}
          {(needsPoll.data?.memory ?? []).map((c) => (
            <MemoryConflictCard key={`mem:${c.node ?? ""}:${c.repo}:${c.copy}`} c={c} onDone={() => void needsPoll.refresh()} />
          ))}
          {prompts.map((p) =>
            p.is_question ? (
              <QuestionCard key={`${p.agent}:${p.request_id}`} prompt={p} onAnswered={() => void needsPoll.refresh()} />
            ) : (
              <PermCard key={`${p.agent}:${p.request_id}`} prompt={p} onAnswered={() => void needsPoll.refresh()} />
            ),
          )}
          {inbox.map((m: BusMessage & { node?: string | null }) => (
            <div key={m.id} className="need-card">
              <MessageRow
                urgency={m.urgency}
                sender={whoLabel(m.sender, people)}
                meta={<span className="mono-meta">{relTime(m.created_at)} ago</span>}
              >
                {m.body}
              </MessageRow>
              {replyMsg === `${m.node ?? ""}:${m.id}` ? (
                <div className="need-reply">
                  <ClassSelect value={replyClass} onChange={setReplyClass} />
                  <MentionField
                    agent={m.sender}
                    as="input"
                    value={replyText}
                    onChange={(e) => setReplyText(e.target.value)}
                    placeholder={`reply to @${m.sender}`}
                    autoFocus
                    onKeyDown={(e) => e.key === "Enter" && void sendReply(m.sender, m)}
                    style={{ flex: 1 }}
                  />
                  <button className="btn sm" onClick={() => void sendReply(m.sender, m)}>send</button>
                  <button className="btn ghost sm" onClick={() => setReplyTo(null)}>cancel</button>
                </div>
              ) : (
                <div className="need-actions">
                  <span style={{ flex: 1 }} />
                  <button className="btn sm" onClick={() => setReplyTo(m.sender, `${m.node ?? ""}:${m.id}`)}>reply</button>
                  <button className="btn ghost sm" onClick={() => nav(`/session/${encodeURIComponent(m.sender)}`)}>open</button>
                  <button className="btn ghost sm" title="mark as read and remove the card from this page; the message stays in the session and the message log" onClick={() => markRead(m)}>dismiss</button>
                </div>
              )}
            </div>
          ))}
          {myWork.map((w) => (
            <div key={`work:${w.id}`} className="need-card need-cue">
              <span className="chip mono">for you</span>
              <span className="wc-ask" style={{ flex: 1, minWidth: 0 }}>{w.title}</span>
              <span className="mono-meta">{w.project_name ?? w.project} · {w.id}</span>
              <button className="btn sm" onClick={() => nav(`/project/${encodeURIComponent(w.project)}?view=work&item=${encodeURIComponent(w.id)}`)}>open</button>
            </div>
          ))}
          {requests.map((w) => (
            <div key={`req:${w.id}`} className="need-card need-cue">
              <span className="chip mono">request</span>
              <span className="wc-ask" style={{ flex: 1, minWidth: 0 }}>{w.title}</span>
              <span className="mono-meta">to {w.project_name ?? w.project}{w.metadata?.request ? ` from @${w.metadata.request.from.split("@")[0]}${w.metadata.request.from_project_name ? ` on ${w.metadata.request.from_project_name}` : ""}` : ""}</span>
              <button className="btn sm" onClick={() => nav(`/project/${encodeURIComponent(w.project)}?view=work&item=${encodeURIComponent(w.id)}`)}>open</button>
            </div>
          ))}
          {waiting.map((w) => (
            <div key={`${w.agent}:${w.on}`} className="need-card need-cue">
              <span className="chip mono waiting">blocked</span>
              <span className="mono">@{w.agent}</span>
              <span className="dim">is likely waiting on</span>
              <span className="mono">@{w.on}</span>
              <span className="mono-meta">{relTime(w.since)} ago · “{w.snippet}”</span>
              <span style={{ flex: 1 }} />
              <button className="btn ghost sm" onClick={() => nav(`/session/${encodeURIComponent(w.on)}`)}>open @{w.on.split("@")[0]}</button>
            </div>
          ))}
          {finished.map((a) => (
            <div key={`fin:${a.name}`} className="need-card need-cue">
              <span className="chip mono busy">finished</span>
              <span className="mono">@{a.bare ?? a.name}</span>
              <span className="dim">done with</span>
              <span className="wc-ask" style={{ flex: 1, minWidth: 0 }}>{a.summary?.last_ask}</span>
              <span className="mono-meta">{relTime(a.summary!.idle_since!)} ago</span>
              <button className="btn sm" onClick={() => nav(`/session/${encodeURIComponent(a.name)}`)}>open</button>
            </div>
          ))}
          {exited.map((a) => (
            <div key={`exit:${a.name}`} className="need-card need-cue">
              <span className="chip mono gating">exited</span>
              <span className="mono">@{a.bare ?? a.name}</span>
              <span className="dim">
                {a.last_exit_code === 0 || a.last_exit_code == null ? "ended" : `code ${a.last_exit_code}`} ·{" "}
                {relTime(a.last_exit_at!)} ago
              </span>
              <span style={{ flex: 1 }} />
              <button className="btn sm" onClick={() => void act("start", () => liveGate.guard((c) => api.revive(a.name, c)))}>start again</button>
            </div>
          ))}
        </section>

        </div>
        <div className="now-col">
        {/* ─────────────────────────── ACTIVITY ─────────────────────────── */}
        {(fleetActs.data?.length ?? 0) > 0 && <ActivityBand items={fleetActs.data ?? []} />}

        {/* ─────────────────────────── THE FLEET ─────────────────────────── */}
        <section className="now-band">
          <div className="now-band-head">
            <span className="label">Agents</span>
            <span className="mono-meta">{active.length} active</span>
          </div>
          {agents.length === 0 ? (
            <Empty mark="◦">
              No agents in the mesh yet.{" "}
              <button className="btn ghost sm" onClick={() => openNewSession()}>+ new agent</button>
            </Empty>
          ) : active.length === 0 ? (
            <Empty mark="—">{q ? `Nothing active matches “${query}”.` : "Nothing active right now."}</Empty>
          ) : (
            <div className="work-grid">
              {active.map((a) => (
                <WorkCard
                  key={a.name}
                  a={a}
                  now={now}
                  onOpen={() => nav(`/session/${encodeURIComponent(a.name)}`)}
                  onInterrupt={() => void act("interrupt", () => api.interrupt(a.name))}
                  onStop={() => void act("stop", () => api.deleteAgent(a.name))}
                  onBring={() => nav(`/session/${encodeURIComponent(a.name)}?bring=1`)}
                />
              ))}
            </div>
          )}
          {folded.length > 0 && (
            <div className="now-folded">
              <button className="btn ghost sm" onClick={() => setShowFolded((v) => !v)}>
                {showFolded ? "▾" : "▸"} {folded.length} idle or stopped
              </button>
              {showFolded &&
                folded.map((a) => {
                  const p = presenceOf(a.live, a.turn_state);
                  return (
                    <div key={a.name} className="folded-row">
                      <Meter presence={p} />
                      <span className="mono">@{a.bare ?? a.name}</span>
                      <span className="mono-meta">#{a.channel}{a.node && a.remote ? ` · ${a.node}` : ""}</span>
                      <span className="mono-meta">
                        {a.live
                          ? `idle ${fmtDur(now - (a.summary?.idle_since ?? now))}`
                          : a.last_exit_at
                            ? `down ${relTime(a.last_exit_at)}`
                            : "down"}
                      </span>
                      <span style={{ flex: 1 }} />
                      <button className="btn ghost sm" onClick={() => nav(`/session/${encodeURIComponent(a.name)}`)}>open</button>
                      {!a.live && (
                        <button className="btn sm" onClick={() => void act("start", () => liveGate.guard((c) => api.revive(a.name, c)))}>start again</button>
                      )}
                    </div>
                  );
                })}
            </div>
          )}
        </section>
        </div>
        </div>
      </div>
    </>
  );
}

/** The Activity band: every running item across the estate, grouped by
 *  agent; an agent with a transcript opens the subagent view, anything
 *  else opens the session. */
/** A running workflow's agents at work now, one line each: phase / label
 *  and how long it has run. Phases with none at work show nothing. */
function WorkflowSteps({ detail }: { detail: Record<string, unknown> }) {
  const running = Array.isArray(detail["running"]) ? (detail["running"] as Record<string, unknown>[]) : [];
  if (!running.length) return null;
  return (
    <ul className="act-steps">
      {running.map((r, i) => {
        const at = typeof r["started_at"] === "number" ? new Date(r["started_at"]).toISOString() : null;
        const phase = typeof r["phase"] === "string" ? r["phase"] : "";
        const label = typeof r["label"] === "string" ? r["label"] : "agent";
        const tool = typeof r["last_tool"] === "string" ? r["last_tool"] : "";
        return (
          <li key={typeof r["agent_id"] === "string" ? r["agent_id"] : i} className="mono-meta" title={tool ? `last tool: ${tool}` : undefined}>
            {phase ? <span className="act-step-phase">{phase} / </span> : null}
            <span className="act-step-label">{label}</span>
            {at ? <span className="act-step-time"> · {fmtElapsed(at)}</span> : null}
          </li>
        );
      })}
    </ul>
  );
}

function ActivityBand({ items }: { items: FleetActivityItem[] }) {
  const [, setTick] = useState(0);
  useEffect(() => {
    const t = window.setInterval(() => setTick((n) => n + 1), 1000);
    return () => window.clearInterval(t);
  }, []);
  const groups = useMemo(() => {
    const m = new Map<string, FleetActivityItem[]>();
    for (const it of items) {
      const arr = m.get(it.agent) ?? [];
      arr.push(it);
      m.set(it.agent, arr);
    }
    return [...m.entries()].sort((a, b) => a[0].localeCompare(b[0]));
  }, [items]);
  const counts = items.reduce(
    (c, it) => {
      c[it.kind] = (c[it.kind] ?? 0) + 1;
      return c;
    },
    {} as Record<string, number>,
  );
  const summary = ["agent", "task", "workflow", "monitor"]
    .filter((k) => counts[k])
    .map((k) => `${counts[k]} ${k}${counts[k] === 1 ? "" : "s"}`)
    .join(" · ");
  return (
    <section className="now-band">
      <div className="now-band-head">
        <span className="label">Activity</span>
        <span className="mono-meta">{summary}</span>
      </div>
      <div className="activity-band">
        {groups.map(([agent, acts]) => (
          <div className="activity-group" key={agent}>
            <Link className="activity-agent mono" to={`/session/${encodeURIComponent(agent)}`}>
              @{agent}
            </Link>
            {acts.map((a) => (
              <div className="row act-row act-running" key={`${a.kind}:${a.id}:${a.tool_use_id}`}>
                <span className={`chip mono act-kind act-${a.kind}`}>{a.kind}</span>
                <span className="act-body">
                  <span className="act-label">
                    {a.kind === "agent" && a.has_transcript ? (
                      <Link to={`/session/${encodeURIComponent(agent)}/agent/${encodeURIComponent(a.id)}`} title="open this agent's transcript">
                        {a.label}
                      </Link>
                    ) : a.kind === "workflow" && typeof a.detail["run_id"] === "string" ? (
                      <Link to={`/session/${encodeURIComponent(agent)}/workflow/${encodeURIComponent(String(a.detail["run_id"]))}`} title="open this workflow: its phases, agents and results">
                        {a.label}
                      </Link>
                    ) : (
                      a.label
                    )}
                  </span>
                  <span className="mono-meta act-detail">
                    {a.kind === "task" && typeof a.detail["command"] === "string" ? `$ ${String(a.detail["command"]).slice(0, 140)}` : ""}
                    {a.kind === "agent" && typeof a.detail["resumes"] === "number" ? `resumed${Number(a.detail["resumes"]) > 1 ? ` ×${a.detail["resumes"]}` : ""} · ` : ""}
                    {a.kind === "agent" && typeof a.detail["agent_type"] === "string" ? `${a.detail["agent_type"]} · ` : ""}
                    {a.kind === "agent" && typeof a.detail["prompt"] === "string" ? String(a.detail["prompt"]).slice(0, 140) : ""}
                    {a.kind === "monitor" && typeof a.detail["delay_seconds"] === "number" ? `in ${a.detail["delay_seconds"]}s` : ""}
                  </span>
                  {a.kind === "workflow" ? <WorkflowSteps detail={a.detail} /> : null}
                </span>
                <span className="mono-meta act-status live">running {fmtElapsed(typeof a.detail["resumed_at"] === "string" ? a.detail["resumed_at"] : a.started_at)}</span>
              </div>
            ))}
          </div>
        ))}
      </div>
    </section>
  );
}

/** The heading for a membership its organization says this node is out of. */
function orgOutTitle(code: string, node: string, org: string): string {
  if (code === "removed") return `${node} was removed from ${org}`;
  if (code === "unknown_machine") return `${org} has no record of ${node}`;
  return `${node}'s person can no longer use Aspen in ${org}`;
}
