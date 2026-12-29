// Mesh → Agents (w-52f1): every agent on the mesh, and what each runs with.
// The model it's set to and the model it last answered with are separate
// columns, because they can differ. Pick some to change them all at once.
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { Link, useSearchParams } from "react-router-dom";
import "./meshAgents.css";
import { useAppData } from "../App";
import { addressOf } from "../agentAddr";
import { agentPath } from "../agentRoutes";
import { api, type Agent } from "../api";
import { projectsOf } from "../boardOps";
import { useBoards } from "../boardStatus";
import { Modal } from "../channels";
import { relTime } from "../components";
import { choices, differs, FACETS, FIRST, matches, modelName, modeWords, plainModel, ranWords, setWords, sortRows, STATES, tally, toAsk, type Facet, type Filter, type FleetRow, type SortBy } from "../fleet";
import { useHotkeys } from "../hotkeys";
import { HeadFilter } from "../pageHead";
import { runtimeName } from "../signIn";
import { EFFORTS } from "../startDialog";
import { normalizeModels, runtimeModels } from "./sessionExtras";

type What = "model" | "effort" | "mode";
const errText = (e: unknown) => (e instanceof Error ? e.message : String(e));
const agentsN = (n: number) => `${n} agent${n === 1 ? "" : "s"}`;

export default function MeshAgents({ away }: { away: string[] }) {
  const { agents, node, refreshAgents } = useAppData();
  const boards = useBoards();
  const [params, setParams] = useSearchParams();
  const [text, setText] = useState("");
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [ask, setAsk] = useState<What | null>(null);
  // On a phone, the filters open with a button.
  const [more, setMore] = useState(false);
  useHotkeys("mesh-agents", [{ key: "/", description: "filter agents", handler: () => document.getElementById("fleet-filter")?.focus() }]);

  const rows = useMemo(
    () =>
      agents.filter((a) => !a.moved_to).map((a): FleetRow => {
        const [name = a.name, repo = "", at] = addressOf(a).split("@");
        const on = a.node || at || node?.node || "";
        return {
          agent: a, name, repo, node: on, runtime: runtimeName(a.harness ?? "claude"), setup: a.setup ?? null,
          // An older node names only the model in the summary.
          ran: a.setup ? a.setup.ran_model : (a.summary?.model ?? null),
          projects: projectsOf(boards, addressOf(a)).map((b) => b.name).sort(),
          state: a.live ? (a.turn_state === "busy" ? "busy" : "idle") : a.remote && away.includes(on) ? "away" : "stopped",
        };
      }),
    [agents, boards, away, node?.node],
  );

  const filter: Filter = {
    text,
    differs: params.get("differs") === "1",
    picks: Object.fromEntries(FACETS.flatMap((x) => (params.get(x.id) ? [[x.id, params.get(x.id)!]] : []))),
  };
  const put = (k: string, v: string) =>
    setParams((p) => {
      const n = new URLSearchParams(p);
      if (v) n.set(k, v);
      else n.delete(k);
      return n;
    }, { replace: true });
  const by = (params.get("sort") as SortBy | null) ?? "name";
  const down = params.get("down") === "1";
  const sort = (k: SortBy) =>
    setParams((p) => {
      const n = new URLSearchParams(p);
      n.set("sort", k);
      if (by === k && !down) n.set("down", "1");
      else n.delete("down");
      return n;
    }, { replace: true });

  const shown = sortRows(rows.filter((r) => matches(r, filter)), by, down);
  // Only what you can see is changed: a filter takes an agent out.
  const picked = shown.filter((r) => sel.has(r.agent.name));
  const all = shown.length > 0 && picked.length === shown.length;
  const nDiffer = rows.filter(differs).length;
  const filtered = !!text || filter.differs || Object.keys(filter.picks).length > 0;
  const clear = () => {
    setText("");
    setParams((p) => {
      const n = new URLSearchParams(p);
      for (const x of FACETS) n.delete(x.id);
      n.delete("differs");
      return n;
    }, { replace: true });
  };
  const toggle = (name: string) => setSel((s) => {
    const n = new Set(s);
    if (!n.delete(name)) n.add(name);
    return n;
  });
  const old = [...new Set(rows.filter((r) => !r.setup && r.state !== "away").map((r) => r.node))];
  const Head = ({ k, children }: { k: SortBy; children: ReactNode }) => (
    <th aria-sort={by === k ? (down ? "descending" : "ascending") : undefined}>
      <button type="button" onClick={() => sort(k)}>{children}{by === k && <span aria-hidden="true"> {down ? "↓" : "↑"}</span>}</button>
    </th>
  );

  return (
    <div className="stage-body fleet">
      <div className="fleet-bar">
        <HeadFilter id="fleet-filter" value={text} onChange={setText} placeholder="filter: name, model, node…" />
        <button type="button" className="btn sm fleet-more" aria-expanded={more} onClick={() => setMore(!more)}>Filters{Object.keys(filter.picks).length > 0 && ` (${Object.keys(filter.picks).length})`}</button>
        {FACETS.map((x) => (
          <select key={x.id} aria-label={x.label} className={`${filter.picks[x.id] ? "on" : ""}${more ? " open" : ""}`} value={filter.picks[x.id] ?? ""} onChange={(e) => put(x.id, e.target.value)}>
            <option value="">{x.any}</option>
            {choices(rows, filter, x.id as Facet).map((c) => <option key={c.value} value={c.value}>{c.value} ({c.n})</option>)}
          </select>
        ))}
        {filtered && <button type="button" className="btn ghost sm" onClick={clear}>Clear filters</button>}
      </div>
      <div className="fleet-tally" aria-label="Models that agents report">
        {tally(rows).map((t) => (
          <button key={t.model} type="button" className="chip" aria-pressed={filter.picks.ran === t.model} title={`Show the agents that last answered with ${t.model === "not known" ? "a model that isn't known" : t.model}`} onClick={() => put("ran", filter.picks.ran === t.model ? "" : t.model)}>
            {t.model} <span className="mono">{t.n}</span>
          </button>
        ))}
        {nDiffer > 0 && (
          <button type="button" className="chip waiting" aria-pressed={filter.differs} title="Their last reply came from another model than the one they're set to" onClick={() => put("differs", filter.differs ? "" : "1")}>
            set and reported differ <span className="mono">{nDiffer}</span>
          </button>
        )}
      </div>
      {picked.length > 0 && (
        <div className="fleet-picked" role="region" aria-label="Change the picked agents">
          <b>{agentsN(picked.length)} picked</b>
          <button type="button" className="btn primary sm" onClick={() => setAsk("model")}>Set the model</button>
          <button type="button" className="btn sm" onClick={() => setAsk("effort")}>Set the effort</button>
          <button type="button" className="btn sm" onClick={() => setAsk("mode")}>Set the mode</button>
          <span className="spacer" />
          <button type="button" className="btn ghost sm" onClick={() => setSel(new Set())}>Pick none</button>
        </div>
      )}
      <div className="fleet-card">
        <table className="fleet-table">
          <thead>
            <tr>
              <th className="fleet-check"><input type="checkbox" aria-label="Pick every agent shown" checked={all} ref={(e) => { if (e) e.indeterminate = picked.length > 0 && !all; }} onChange={() => setSel(all ? new Set() : new Set(shown.map((r) => r.agent.name)))} /></th>
              <Head k="name">Agent</Head>
              <Head k="runtime">Runtime</Head>
              <Head k="set">Model set</Head>
              <Head k="ran">Model it reports</Head>
              <Head k="effort">Effort</Head>
              <Head k="mode">Mode</Head>
              <Head k="active">Last active</Head>
            </tr>
          </thead>
          <tbody>
            {shown.map((r) => <Row key={r.agent.name} r={r} on={sel.has(r.agent.name)} onToggle={() => toggle(r.agent.name)} />)}
          </tbody>
        </table>
        {shown.length === 0 && <p className="fleet-none">{rows.length ? "No agent matches these filters." : "No agents yet."}</p>}
      </div>
      <p className="fleet-note">
        {filtered ? `${shown.length} of ${agentsN(rows.length)}. ` : `${agentsN(rows.length)}. `}
        An agent reports its model with each reply, so a change shows there after its next one.
        {old.length > 0 && ` ${old.join(", ")} ${old.length === 1 ? "doesn't" : "don't"} say what agents are set to: that needs Aspen ${FIRST}.`}
      </p>
      {ask && <SetDialog what={ask} rows={picked} onClose={() => setAsk(null)} onDone={() => refreshAgents()} />}
    </div>
  );
}

function Row({ r, on, onToggle }: { r: FleetRow; on: boolean; onToggle: () => void }) {
  const { agent: a, setup: s } = r;
  const off = differs(r);
  return (
    <tr className={`${on ? "on " : ""}${r.state === "stopped" || r.state === "away" ? "off" : ""}`}>
      <td className="fleet-check"><input type="checkbox" aria-label={`Pick ${r.name} in ${r.repo} on ${r.node}`} checked={on} onChange={onToggle} /></td>
      <td className="fleet-who">
        <Link to={agentPath(a.name)}>@{r.name}</Link> <span className={`chip ${r.state === "busy" ? "busy" : "off"}`}>{STATES[r.state]}</span>
        <span className="fleet-sub mono">{r.repo} · {r.node}</span>
        {r.projects.length > 0 && <span className="fleet-sub">{r.projects.join(", ")}</span>}
      </td>
      <td data-label="Runtime">{r.runtime}{s?.version && <span className="fleet-sub mono">{s.version}</span>}</td>
      <td data-label="Model set" title={s?.model ?? undefined}>
        {setWords(s)}
        {s && s.resolves && plainModel(s.resolves) !== plainModel(s.model ?? "") && <span className="fleet-sub" title={s.resolves}>{modelName(s.resolves)}</span>}
      </td>
      <td data-label="Model it reports" title={r.ran ?? undefined}>
        <span className={off ? "fleet-differs" : undefined}>{ranWords(r)}</span>
        {off && <span className="fleet-sub">not the one set</span>}
      </td>
      <td data-label="Effort">{a.effort ?? "default"}</td>
      <td data-label="Mode" title={s?.mode ?? undefined}>{modeWords(r)}</td>
      <td data-label="Last active" className="mono">{a.last_active ? `${relTime(a.last_active)} ago` : ""}</td>
    </tr>
  );
}

interface Choice { id: string; label: string; hint?: string; on: Set<string>; auto?: boolean }

/** Sets one thing for every picked agent, and says how each went. */
function SetDialog({ what, rows, onClose, onDone }: { what: What; rows: FleetRow[]; onClose: () => void; onDone: () => void }) {
  // The agents picked when it opened: the list goes on changing under it.
  const [mine] = useState(rows);
  const kinds = [...new Set(mine.map((r) => r.runtime))];
  const [kind, setKind] = useState(kinds[0] ?? "");
  const ofKind = what === "effort" ? mine : mine.filter((r) => r.runtime === kind);
  const can = ofKind.filter((r) => r.state !== "away" && (r.state !== "stopped" || (what !== "mode" && (what === "effort" || r.setup))));
  const asked = useMemo(() => toAsk(ofKind), [kind]); // eslint-disable-line react-hooks/exhaustive-deps
  const [offered, setOffered] = useState<Choice[] | null>(null);
  const [value, setValue] = useState("");
  const [other, setOther] = useState("");
  const [went, setWent] = useState<Map<string, string | null> | null>(null);
  const [busy, setBusy] = useState(false);

  // Which models and modes there are, from one running agent per machine.
  useEffect(() => {
    if (what === "effort") return;
    let gone = false;
    setOffered(null);
    setValue("");
    void Promise.all(asked.map((r) => api.runtime(r.agent.name).then((rt) => ({ node: r.node, rt }), () => null))).then((got) => {
      if (gone) return;
      const m = new Map<string, Choice>();
      for (const g of got) {
        if (!g) continue;
        const list = what === "model" ? normalizeModels(runtimeModels(g.rt)).map((o) => ({ id: o.id, label: o.label, hint: o.description, auto: false })) : (g.rt.modes ?? []).map((o) => ({ id: o.id, label: o.label, hint: o.hint, auto: o.posture === "auto" }));
        for (const o of list) {
          const c = m.get(o.id) ?? { ...o, on: new Set<string>() };
          c.on.add(g.node);
          m.set(o.id, c);
        }
      }
      if (what === "model" && !m.has("default")) m.set("default", { id: "default", label: "Default", hint: "the runtime's own choice", on: new Set(ofKind.map((r) => r.node)) });
      setOffered([...m.values()]);
    });
    return () => { gone = true; };
  }, [asked, what]); // eslint-disable-line react-hooks/exhaustive-deps

  const list: Choice[] | null = what === "effort" ? ["default", ...EFFORTS].map((e) => ({ id: e, label: e, on: new Set<string>() })) : offered;
  const nodes = new Set(asked.map((r) => r.node));
  const pick = value === "other" ? other.trim() : value;
  const chosen = list?.find((c) => c.id === value);
  const without = chosen && what !== "effort" ? [...nodes].filter((n) => !chosen.on.has(n)) : [];
  const forgets = what === "model" ? [...new Set(can.filter((r) => !r.setup).map((r) => r.node))] : [];
  const set = (a: Agent) => (what === "model" ? api.setModel(a.name, pick === "default" ? null : pick) : what === "effort" ? api.setEffort(a.name, pick === "default" ? null : pick) : api.setMode(a.name, pick));

  async function run() {
    setBusy(true);
    const out = new Map<string, string | null>();
    const todo = [...can];
    const one = async () => {
      for (let r = todo.shift(); r; r = todo.shift()) {
        const at = r.agent.name;
        out.set(at, await set(r.agent).then(() => null, errText));
        setWent(new Map(out));
      }
    };
    // A few at a time: each is a call to the agent's own machine.
    await Promise.all([one(), one(), one(), one()]);
    setBusy(false);
    onDone();
  }

  const failed = went ? can.filter((r) => went.get(r.agent.name)) : [];
  const skipped = ofKind.filter((r) => !can.includes(r));
  return (
    <Modal title={`Set the ${what === "mode" ? "permission mode" : what}`} onClose={onClose}>
      <div className="fleet-set">
        {went ? (
          <>
            <p role="status">{busy ? `${went.size} of ${can.length}…` : `${what[0]!.toUpperCase()}${what.slice(1)} set to ${chosen?.label ?? pick} for ${agentsN(can.length - failed.length)}.`}</p>
            {failed.length > 0 && (
              <ul className="fleet-failed">
                {failed.map((r) => <li key={r.agent.name}><b>@{r.name}</b> <span className="mono">{r.repo} · {r.node}</span>: {went.get(r.agent.name)}</li>)}
              </ul>
            )}
            {!busy && <div className="fleet-acts"><button type="button" className="btn primary" onClick={onClose}>Done</button></div>}
          </>
        ) : (
          <form onSubmit={(e) => { e.preventDefault(); void run(); }}>
            {what !== "effort" && kinds.length > 1 && (
              <label>Runtime
                <select value={kind} onChange={(e) => setKind(e.target.value)}>
                  {kinds.map((k) => <option key={k} value={k}>{k} ({mine.filter((r) => r.runtime === k).length})</option>)}
                </select>
              </label>
            )}
            <label>{what === "model" ? "Model" : what === "effort" ? "Effort" : "Mode"}
              <select value={value} onChange={(e) => setValue(e.target.value)} disabled={!list}>
                <option value="">{list ? "pick one" : "asking the runtime…"}</option>
                {list?.map((c) => <option key={c.id} value={c.id}>{c.label}{what === "model" && c.id !== c.label ? ` (${c.id})` : ""}</option>)}
                {what === "model" && <option value="other">another model, by its name</option>}
              </select>
            </label>
            {value === "other" && <label>Model name<input className="mono" value={other} onChange={(e) => setOther(e.target.value)} placeholder="claude-opus-5-6" spellCheck={false} autoCapitalize="none" /></label>}
            {chosen?.hint && <p className="fleet-hint">{chosen.hint}</p>}
            {what !== "effort" && list && nodes.size === 0 && <p className="fleet-hint">None of these agents is running, so there's no list to choose from.</p>}
            {without.length > 0 && <p className="fleet-warn">{chosen!.label} isn't in the list on {without.join(", ")}. Agents there may not be able to use it.</p>}
            {what === "mode" && chosen?.auto && <p className="fleet-warn">These agents then act without asking you. An agent that wasn't started that way starts again first, with its conversation.</p>}
            <p className="fleet-hint">{what === "mode" ? "A running agent changes at once. It goes back to its repository's default when it starts again." : "A running agent uses it from its next turn, and a stopped one when it starts."}</p>
            {forgets.length > 0 && <p className="fleet-warn">On {forgets.join(", ")}, an agent keeps the model only until it starts again. Aspen {FIRST} keeps it.</p>}
            {skipped.length > 0 && <p className="fleet-hint">Left out: {skipped.map((r) => `@${r.name}`).join(", ")}. {what === "mode" ? "Only a running agent's mode can be changed." : "Their machines can't be reached, or need an update to change a stopped agent."}</p>}
            <div className="fleet-acts">
              <button type="button" className="btn ghost" onClick={onClose}>Cancel</button>
              <button type="submit" className="btn primary" disabled={!pick || !can.length || busy}>Set it for {agentsN(can.length)}</button>
            </div>
          </form>
        )}
      </div>
    </Modal>
  );
}
