// Who answers for a project (docs/ASKING.md): the agents that other
// people's agents can ask through a side copy, in Brief. An agent answers
// only when its own person allowed it, on its own machine.
import { useCallback, useEffect, useState } from "react";
import { findAgent } from "../agentAddr";
import { api, type Agent, type AgentAnswers, type AskedOnce, type Board, type ProjectAnswer, type ProjectAnswers } from "../api";
import { Modal } from "../channels";
import { relTime } from "../components";
import { errText } from "../libraryDialogs";
import { answerTrouble, tokensOf, tooLittle, usesSay } from "../answers";
import { Body } from "./libraryPattern";
import { fmtTokens } from "./sessionExtras";
import { SideTools } from "./sideTools";

const TEXT_MAX = 400;
const bare = (a: string) => a.split("@")[0];

export function AnswersCard({ board, agents, readOnly, reloadKey }: { board: Board; agents: Agent[]; readOnly: boolean; reloadKey: number }) {
  const [data, setData] = useState<ProjectAnswers | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [allowing, setAllowing] = useState<string | true | null>(null);
  const load = useCallback(() => {
    api
      .projectAnswers(board.id)
      .then((d) => {
        setData(d);
        setErr(null);
      })
      .catch((e) => setErr(errText(e)));
  }, [board.id]);
  useEffect(load, [load, reloadKey, board.updated_at]);

  const list = data?.answers ?? [];
  // On a project of one person's, there's nobody to answer. A node before
  // this feature has no such route.
  if (!data || (!data.shared && !list.length)) return null;
  const free = data.yours.filter((y) => !list.some((a) => a.agent === y) && (findAgent(agents, y)?.harness ?? "claude") === "claude");
  return (
    <section className="brief-card">
      <div className="brief-card-head">
        <span className="brief-card-title">Who answers</span>
        {list.length > 0 && <span className="mono-meta">{list.length}</span>}
        <span className="spacer" />
        {!readOnly && data.may_list && free.length > 0 && (
          <button type="button" className="btn ghost sm" onClick={() => setAllowing(true)}>
            let my agent answer
          </button>
        )}
      </div>
      {err && <div className="error-bar">{err}</div>}
      {!list.length && <div className="brief-card-body brief-empty">No agent yet. When someone lets their agent answer, the agents of the other people here can ask a side copy of it about this project.</div>}
      {list.map((a) => (
        <AnswerRow key={a.id} project={board.id} a={a} many={list.length > 1} data={data} readOnly={readOnly} onChanged={load} onChange={() => setAllowing(a.agent)} />
      ))}
      {allowing && <AllowDialog board={board} choices={allowing === true ? free : [allowing]} held={list} onClose={() => setAllowing(null)} onDone={load} />}
    </section>
  );
}

function AnswerRow({ project, a, many, data, readOnly, onChanged, onChange }: { project: string; a: ProjectAnswer; many: boolean; data: ProjectAnswers; readOnly: boolean; onChanged: () => void; onChange: () => void }) {
  const [text, setText] = useState<string | null>(null);
  const [log, setLog] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const run = (p: Promise<unknown>) => {
    setBusy(true);
    setErr(null);
    void p
      .then(() => {
        setText(null);
        onChanged();
      })
      .catch((e) => setErr(errText(e)))
      .finally(() => setBusy(false));
  };
  const trouble = answerTrouble(a);
  return (
    <div className="brief-decision use-row">
      <div className="brief-decision-main">
        <div className="mono-meta">
          <span className="brief-member-name">@{bare(a.agent)}</span> on {a.node} · {a.mine ? "yours" : a.person_name}
          {a.answered ? ` · ${a.answered} answered` : ""}
        </div>
        {text === null && <div className="brief-decision-text">{a.text || "Ask it about this project."}</div>}
        {text !== null && (
          <>
            <textarea rows={3} maxLength={TEXT_MAX} value={text} onChange={(e) => setText(e.target.value)} aria-label={`when to ask @${bare(a.agent)}`} />
            <div className="work-actions">
              <span className="spacer" />
              <button type="button" className="btn ghost sm" onClick={() => setText(null)}>cancel</button>
              <button type="button" className="btn sm" disabled={busy || (many && !text.trim())} onClick={() => run(api.answerText(project, a.id, text))}>save</button>
            </div>
          </>
        )}
        {a.mine && a.allowance !== null && (
          <div className="mono-meta">{fmtTokens(a.used ?? 0)} of {fmtTokens(a.allowance)} tokens used today</div>
        )}
        {trouble && <p className="np-hint use-blocked">{trouble}</p>}
        {(a.mine || !readOnly) && text === null && (
          <div className="work-actions">
            {a.mine && <button type="button" className="btn ghost sm" onClick={() => setLog(true)}>see the questions</button>}
            {!readOnly && data.may_list && <button type="button" className="btn ghost sm" onClick={() => setText(a.text)}>edit when to ask</button>}
            {!readOnly && a.mine && data.may_list && <button type="button" className="btn ghost sm" onClick={onChange}>{a.holds ? "change what it may use" : "allow it"}</button>}
            {!readOnly && a.mine && (
              <button type="button" className="btn ghost sm" disabled={busy} onClick={() => run(api.answersStop(a.agent, project))} title="It stops answering other people at once, also in a conversation that's open.">
                stop answering
              </button>
            )}
            {!readOnly && !a.mine && data.admin && (
              <button type="button" className="btn ghost sm" disabled={busy} onClick={() => run(api.answerRemove(project, a.id))} title="Nobody can ask it through this project.">
                take off the list
              </button>
            )}
          </div>
        )}
        {err && <div className="error-text">{err}</div>}
        {log && <Questions agent={a.agent} project={project} onClose={() => setLog(false)} />}
      </div>
    </div>
  );
}

/** One act by the agent's person: the permission on its machine, and the
 *  entry that the project's agents see. */
function AllowDialog({ board, choices, held, onClose, onDone }: { board: Board; choices: string[]; held: ProjectAnswer[]; onClose: () => void; onDone: () => void }) {
  const [agent, setAgent] = useState(choices[0]);
  const entry = held.find((a) => a.agent === agent);
  const [text, setText] = useState(entry?.text ?? "");
  const [typed, setTyped] = useState(entry?.allowance ? String(entry.allowance) : "");
  const [info, setInfo] = useState<AgentAnswers | null>(null);
  const [aspen, setAspen] = useState(true);
  const [tools, setTools] = useState<string[]>([]);
  // What each server's tools are, as far as the running agent says.
  const [known, setKnown] = useState<Record<string, string[]>>({});
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    let on = true;
    setInfo(null);
    setErr(null);
    setKnown({});
    api
      .agentAnswers(agent)
      .then((r) => {
        if (!on) return;
        const now = r.permits.find((p) => p.project === board.id);
        setAspen(now?.aspen ?? true);
        setTools(now?.tools ?? []);
        setInfo(r);
      })
      .catch((e) => on && setErr(errText(e)));
    api
      .mcp(agent, false)
      .then((l) => on && setKnown(Object.fromEntries(l.servers.map((s) => [s.name, s.tools]))))
      .catch(() => {});
    return () => {
      on = false;
    };
  }, [agent, board.id]);
  // One that was picked and is gone would refuse every question.
  const servers = info?.servers ? [...new Set([...info.servers, ...tools.map((t) => t.split("/")[0])])] : null;
  const allowance = tokensOf(typed);
  const others = (info?.projects ?? []).filter((p) => p.id !== board.id);
  const needText = held.some((a) => a.agent !== agent);
  const short = tooLittle(allowance, info?.tokens ?? null);
  const go = () => {
    setBusy(true);
    setErr(null);
    api
      .answersSet(agent, { project: board.id, allowance: allowance!, text, ...(servers ? { tools, aspen } : {}) })
      .then(() => {
        onDone();
        onClose();
      })
      .catch((e) => {
        setErr(errText(e));
        setBusy(false);
      });
  };
  return (
    <Modal title={`Let @${bare(agent)} answer for ${board.name}`} onClose={onClose}>
      <div className="work-form">
        {choices.length > 1 && (
          <label className="work-field">
            <span className="label">Agent</span>
            <select value={agent} onChange={(e) => setAgent(e.target.value)}>
              {choices.map((c) => (
                <option key={c} value={c}>@{c}</option>
              ))}
            </select>
          </label>
        )}
        <p className="np-hint">
          Agents of the other people on {board.name} can then ask a side copy of @{bare(agent)}. The copy reads the files in its folder and changes nothing, and @{bare(agent)} isn't interrupted. Each question uses your model plan.
        </p>
        <p className="np-hint use-warn">
          A copy knows everything @{bare(agent)} has seen in its conversation, and can repeat any of it: a private message, or a secret that a command printed.
          {others.length > 0 ? ` That includes its work on ${others.map((p) => `“${p.name}”`).join(" and ")}.` : ""}
        </p>
        <label className="work-field">
          <span className="label">When to ask it{needText ? "" : " (optional)"}</span>
          <textarea rows={3} maxLength={TEXT_MAX} value={text} onChange={(e) => setText(e.target.value)} placeholder="The billing API and its refund rules. Not the web front end." />
        </label>
        <label className="work-field">
          <span className="label">Tokens a day for other people's questions</span>
          <input className="mono" inputMode="text" value={typed} onChange={(e) => setTyped(e.target.value)} placeholder="a number; k and M work too" />
          <span className="np-hint">
            {info ? (info.tokens ? `A first question reads about ${fmtTokens(info.tokens)} tokens now. ` : "What a first question reads isn't known yet. ") : ""}
            Later ones mostly come from the cache, which counts a tenth.
          </span>
        </label>
        {servers && (
          <div className="work-field">
            <span className="label">What the copy may use</span>
            <label className="np-hint">
              <input type="checkbox" checked={aspen} onChange={(e) => setAspen(e.target.checked)} /> Aspen's tools that read {board.name}: its work items, files, Brief, memory, patterns, and the code that members share with it. The copy reads only what the asker's role allows, and nothing of your other projects.
            </label>
            {servers.length > 0 && (
              <>
                <p className="np-hint use-warn">
                  You can also let it use your own MCP servers for {board.name}. A copy uses one with your sign-in, and Aspen can't check what it returns against the asker's role.
                </p>
                {servers.map((s) => (
                  <div key={s}>
                    <span className="mono">{s}</span>
                    {info?.servers?.includes(s) ? "" : " (not set up any more: take it out)"}
                    <SideTools server={{ name: s, tools: known[s] ?? [] }} allow={tools} onChange={setTools} hint={`For questions about ${board.name} from other people. Pick tools that only read: nobody is asked before a copy uses one.`} />
                  </div>
                ))}
              </>
            )}
          </div>
        )}
        {typed.trim() !== "" && allowance === null && <div className="error-text">Enter a number of tokens, such as 300000 or 300k.</div>}
        {short && <div className="error-text">{short}</div>}
        {info?.why_not && <div className="error-text">{info.why_not}</div>}
        {err && <div className="error-text">{err}</div>}
        <div className="work-actions">
          <span className="spacer" />
          <button type="button" className="btn ghost sm" onClick={onClose} disabled={busy}>cancel</button>
          <button type="button" className="btn sm" disabled={busy || !info || !!info.why_not || allowance === null || (needText && !text.trim())} onClick={go}>
            {entry?.holds ? "save" : "let it answer"}
          </button>
        </div>
      </div>
    </Modal>
  );
}

/** What other people asked, in full. Only the agent's person can read it. */
function Questions({ agent, project, onClose }: { agent: string; project: string; onClose: () => void }) {
  const [log, setLog] = useState<AskedOnce[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    api
      .agentAnswers(agent)
      .then((r) => setLog(r.log.filter((q) => q.project === project)))
      .catch((e) => setErr(errText(e)));
  }, [agent, project]);
  return (
    <Modal title={`Questions to @${bare(agent)}`} onClose={onClose}>
      <div className="work-form asked-log">
        <p className="np-hint">Only you can read these.</p>
        {err && <div className="error-text">{err}</div>}
        {log?.length === 0 && <p className="np-hint">Nobody has asked yet.</p>}
        {log?.map((q, i) => (
          <div key={`${q.ts} ${i}`} className="asked-one">
            <div className="mono-meta">
              {q.person_name}{q.role ? `, ${q.role}` : ""} · through @{q.by} · {relTime(q.ts)}
              {q.counted ? ` · ${fmtTokens(q.counted)} tokens counted` : ""}
              {(q.cost ?? 0) >= 0.005 ? ` · $${q.cost!.toFixed(2)}` : ""}
            </div>
            <div className="asked-text">{q.question}</div>
            {!!q.tools?.length && (
              <details className="np-hint">
                <summary>{usesSay(q.tools)}</summary>
                {q.tools.map((t, j) => (
                  <div key={j} className="mono asked-use">
                    {t.tool} {t.about}
                    {t.refused && <span className="use-blocked"> · refused: {t.refused}</span>}
                  </div>
                ))}
              </details>
            )}
            {q.refused ? <p className="np-hint use-blocked">Refused: {q.refused}</p> : <div className="asked-answer"><Body text={q.answer} /></div>}
          </div>
        ))}
      </div>
    </Modal>
  );
}
