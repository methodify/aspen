// The organization's audit record and its keys, for an administrator
// (w-fc7e). The record names who did what; the check reads all of it, so it
// runs only when someone asks.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { auditQuery, checkSays, eventBy, eventFields, eventWord, many, orgAdmin, type AuditAnswer, type AuditCheck, type AuditFilter, type OrgAnswer, type OrgPerson, type OrgProjectRow } from "../orgAdmin";
import { said, useOrgAnswer } from "../orgApi";
import { ChangeError, FileLink, OpenChange, useAct, When } from "../orgNew";
import { Confirm } from "../orgParts";

const NONE: AuditFilter = { kind: "", person: "", project: "", from: "", to: "" };

export function Audit() {
  const [f, setF] = useState(NONE);
  const [data, setData] = useState<AuditAnswer | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [who, setWho] = useState<OrgPerson[]>([]);
  const [projects, setProjects] = useState<OrgProjectRow[]>([]);
  const turn = useRef(0);
  const load = useCallback(async (filter: AuditFilter, after: AuditAnswer | null) => {
    const mine = ++turn.current;
    setBusy(true);
    try {
      const a = await orgAdmin.audit(filter, after?.older);
      if (mine !== turn.current) return;
      const names = new Map([...(after?.names ?? []), ...a.names].map((n) => [n.id, n]));
      setData(after ? { ...a, events: [...after.events, ...a.events], names: [...names.values()] } : a);
      setError(null);
    } catch (e) {
      if (mine === turn.current) setError(said(e));
    } finally {
      if (mine === turn.current) setBusy(false);
    }
  }, []);
  useEffect(() => void load(f, null), [load, f]);
  useEffect(() => {
    void orgAdmin.people().then((a) => setWho(a.people)).catch(() => {});
    void orgAdmin.projects().then((a) => setProjects(a.projects)).catch(() => {});
  }, []);
  const names = useMemo(() => new Map((data?.names ?? []).map((n) => [n.id, n.name])), [data]);
  const set = (k: keyof AuditFilter) => (e: { target: { value: string } }) => setF({ ...f, [k]: e.target.value });
  const filtered = Object.values(f).some(Boolean);
  return (
    <section className="set-card org-card org-people" aria-label="Audit record">
      <div className="org-head">
        <h3>Audit record</h3>
        {data?.may.includes("export") && (
          <span className="org-acts">
            <FileLink path={`${data.export}${auditQuery(f)}`}>Export{filtered ? " these" : ""}</FileLink>
            <FileLink path={data.checkpoints}>Checkpoints</FileLink>
          </span>
        )}
      </div>
      <p className="org-quiet">Who did what in the organization. The controller holds no project's content, so none is here.</p>
      <div className="org-line org-filters">
        <select aria-label="what happened" value={f.kind} onChange={set("kind")}>
          <option value="">Everything</option>
          {data?.kinds.map((k) => <option key={k} value={k}>{eventWord(k)}</option>)}
        </select>
        <select aria-label="person" value={f.person} onChange={set("person")}>
          <option value="">Anyone</option>
          {who.map((p) => <option key={p.id} value={p.id}>{p.name} ({p.email})</option>)}
        </select>
        <select aria-label="project" value={f.project} onChange={set("project")}>
          <option value="">Any project</option>
          {projects.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
        </select>
        <label>from <input type="date" value={f.from} onChange={set("from")} /></label>
        <label>to <input type="date" value={f.to} onChange={set("to")} /></label>
        {filtered && <button type="button" className="btn ghost sm" onClick={() => setF(NONE)}>Clear</button>}
      </div>
      {error && <div className="error-bar" role="alert">{error}</div>}
      {!data && !error && <p className="org-quiet">Asking the organization…</p>}
      {data?.events.length === 0 && <p className="org-quiet">Nothing matches.</p>}
      <ol className="org-events" aria-busy={busy}>
        {data?.events.map((e) => {
          const more = eventFields(e, names);
          return (
            <li key={e.seq}>
              <p><b>{eventBy(e, names)}</b> {eventWord(e.kind)} <span className="org-quiet"><When at={e.at} /></span></p>
              {more.length > 0 && (
                <details>
                  <summary className="org-quiet">{more.slice(0, 3).map(([k, v]) => `${k}: ${v}`).join(" · ")}</summary>
                  <dl>{more.map(([k, v]) => <div key={k}><dt>{k}</dt><dd>{v}</dd></div>)}<div><dt>event</dt><dd>{e.seq}, {e.kind}, {new Date(e.at).toLocaleString()}</dd></div></dl>
                </details>
              )}
            </li>
          );
        })}
      </ol>
      {data?.older && <div className="org-foot"><button className="btn sm" disabled={busy} onClick={() => void load(f, data)}>{busy ? "Reading…" : "Show older events"}</button></div>}
      {data?.may.includes("check") && <Check />}
    </section>
  );
}

function Check() {
  const { busy, error, run } = useAct();
  const [c, setC] = useState<AuditCheck | null>(null);
  return (
    <div className="org-check-part">
      <p className="org-quiet">Each event links to the one before it, so a change to an old one shows. The check reads the whole record.</p>
      <div className="org-foot"><button className="btn sm" disabled={busy} onClick={() => void run(async () => setC(await orgAdmin.auditCheck()))}>{busy ? "Checking…" : "Check the record"}</button></div>
      <ChangeError error={error} />
      {c && <p className={c.holds ? undefined : "error-bar"} role="status">{checkSays(c)}</p>}
    </div>
  );
}

export function Keys({ org }: { org: ReturnType<typeof useOrgAnswer<OrgAnswer | null>> }) {
  const { data, act } = org;
  const [ask, setAsk] = useState(false);
  const [done, setDone] = useState<string | null>(null);
  if (!data) return null;
  const { proxy_hops: hops, yours } = data.address;
  return (
    <>
      <section className="set-card org-card org-people" aria-label="Keys the controller signs with">
        <h3>Keys the controller signs with</h3>
        <p className="org-quiet">The organization's root key vouches for each, until the day it names.</p>
        {data.keys.map((k) => (
          <div className="org-person" key={k.id}>
            <div className="org-what">
              <div className="org-name"><b className="org-print">{k.id}</b>{k.in_use && <span className="chip busy">in use</span>}</div>
              <p>Until {k.until} · {k.alg}</p>
              <p className="org-quiet">Signs: {k.uses.join(", ")}</p>
              <p className="org-quiet org-print">{k.fingerprint}</p>
            </div>
          </div>
        ))}
        <p className="org-sub">After you restore the controller's database</p>
        <p className="org-quiet">Machines ignore a signed list with a lower number than the one they hold, and a restored database starts from its old numbers. Signing everything again gives each list a number above any that was used, and machines take what the controller holds now.</p>
        {done && <p role="status">{done}</p>}
        {data.may.includes("sign_again") && <div className="org-foot"><OpenChange act="sign_again" needs={data.new_sign_in} onClick={() => setAsk(true)}>Sign everything again</OpenChange></div>}
      </section>
      <section className="set-card org-card org-people" aria-label="Limits by address">
        <h3>Limits by address</h3>
        <p>
          {hops === null
            ? "The controller doesn't know a caller's address, so it limits nothing by it. To turn the limits on, set GROVE_PROXY_HOPS to the number of proxies in front of it."
            : yours
              ? `The controller counts ${many(hops, "proxy", "proxies")} in front of it, and sees you at ${yours}. Check that this is your own address on the internet. If it's a proxy's, GROVE_PROXY_HOPS is wrong, and the limits count many people as one.`
              : `The controller counts ${many(hops, "proxy", "proxies")} in front of it, and couldn't work out your address. Check GROVE_PROXY_HOPS.`}
        </p>
      </section>
      {ask && (
        <Confirm title="Sign everything again?" verb="Sign everything" onClose={() => setAsk(false)} run={() => act(() => orgAdmin.signAgain().then((a) => { setDone(`Signed ${many(a.signed_again?.lists ?? 0, "project's role list", "projects' role lists")}, and the organization's other documents.`); return a; }))}>
          <p>Every machine takes new copies of the role lists, the terms, and the other signed documents. Nobody's role changes.</p>
        </Confirm>
      )}
    </>
  );
}
