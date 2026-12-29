// What an organization asks of its machines, for an administrator (w-fc7e):
// the terms a machine's person accepts, and the versions it wants them to
// run. Each is one document that's set as a whole.
import { useState } from "react";
import { asksFor, firstValues, many, mustAccept, orgAdmin, runtimeName, standingWord, termAsk, termOrder, termValue, type TermsAnswer, type VersionsAnswer } from "../orgAdmin";
import { LOOK, useOrgAnswer } from "../orgApi";
import { ChangeError, Moved, OpenChange, useAct } from "../orgNew";
import { Confirm } from "../orgParts";

const often = () => LOOK;
const Wait = ({ error }: { error: string | null }) => (error ? <div className="error-bar" role="alert">{error}</div> : <p className="org-quiet">Asking the organization…</p>);

interface TermsDraft {
  version: number;
  values: Record<string, string>;
  by: string;
  required: boolean;
  note: string;
}
const termsDraft = (a: TermsAnswer): TermsDraft => ({
  version: a.version,
  values: { ...firstValues(a.choices), ...a.terms?.values },
  by: a.terms?.accept_by ?? "",
  required: a.terms?.required ?? false,
  note: a.terms?.note ?? "",
});

export function Terms({ org }: { org: string }) {
  const { data, error, act, refresh } = useOrgAnswer(orgAdmin.terms, often);
  const { busy, error: err, run, clear } = useAct();
  const [form, setForm] = useState<TermsDraft | null>(null);
  if (!data) return <section className="set-card org-card org-people"><h3>Terms for people's machines</h3><Wait error={error} /></section>;
  const t = data.terms;
  const now = { ...firstValues(data.choices), ...t?.values };
  const moved = form !== null && form.version !== data.version;
  const asks = form ? (t ? mustAccept(now, form.values, data.limits) : Object.keys(form.values)) : [];
  const waits = data.machines.of - data.machines.accepted;
  const save = () =>
    void run(() => act(() => orgAdmin.setTerms({ version: form!.version, values: form!.values, accept_by: form!.by || null, required: form!.required, note: form!.note.trim() }))).then((ok) => (ok ? setForm(null) : void refresh()));
  return (
    <section className="set-card org-card org-people" aria-label="Terms for people's machines">
      <h3>Terms for people's machines</h3>
      {error && <div className="error-bar" role="alert">{error}</div>}
      <p className="org-quiet">
        {t ? `Published ${t.issued}, version ${t.serial}. ${data.machines.accepted} of ${many(data.machines.of, "machine has", "machines have")} accepted.` : `${org} has stated no terms. These values count until you publish some.`}
      </p>
      <dl className="org-pairs">
        {termOrder(data.choices).map((k) => (
          <div key={k}><dt>{termAsk(k)}</dt><dd>{termValue(k, now[k])}</dd></div>
        ))}
        {t?.accept_by && (
          <div><dt>Accept by</dt><dd>{t.accept_by}{t.required ? (t.refuses ? `. The controller stopped renewing machines whose person hasn't accepted${waits ? `: ${many(waits, "machine", "machines")} now` : ""}` : ". After that, the controller doesn't renew a machine whose person hasn't accepted") : ""}</dd></div>
        )}
        {t?.note && <div><dt>Reason people read</dt><dd>{t.note}</dd></div>}
      </dl>
      {data.why_not.set && <p className="org-must">{data.why_not.set}</p>}
      {!form && data.may.includes("set") && <div className="org-foot"><OpenChange act="set" needs={data.new_sign_in} onClick={() => { clear(); setForm(termsDraft(data)); }}>{t ? "Change the terms" : "State terms"}</OpenChange></div>}
      <ChangeError error={err} />
      {form && moved && <Moved what="the terms" onKeep={() => setForm({ ...form, version: data.version })} onReset={() => setForm(termsDraft(data))} />}
      {form && (
        <form className="org-form" onSubmit={(e) => { e.preventDefault(); save(); }}>
          {termOrder(data.choices).map((k) => (
            <label key={k}>
              <span>{termAsk(k)}</span>
              <select value={form.values[k]} onChange={(e) => setForm({ ...form, values: { ...form.values, [k]: e.target.value } })}>
                {data.choices[k].map((v) => <option key={v} value={v}>{termValue(k, v)}</option>)}
              </select>
              {k === "code_reads" && form.values[k] === "off" && now[k] !== "off" && <span className="org-must">Update every machine to Aspen 0.89.0 first. An earlier version can't read terms that say this, and takes no terms from the organization until it's updated.</span>}
              {data.limits.includes(k) && <span className="org-quiet">Applies as soon as a machine has the terms. Nobody has to accept it.</span>}
            </label>
          ))}
          <label>
            <span>Accept by (optional)</span>
            <input type="date" value={form.by} onChange={(e) => setForm({ ...form, by: e.target.value, required: e.target.value ? form.required : false })} />
          </label>
          <label className="org-tick">
            <input type="checkbox" checked={form.required} disabled={!form.by} onChange={(e) => setForm({ ...form, required: e.target.checked })} />
            <span>After that day, don't renew a machine whose person hasn't accepted. It drops out of the organization until they do.</span>
          </label>
          <label>
            <span>Reason, for people to read (optional)</span>
            <input maxLength={280} value={form.note} onChange={(e) => setForm({ ...form, note: e.target.value })} />
          </label>
          <p className="org-quiet">
            {asks.length
              ? `This asks the people of ${many(data.machines.of, "machine", "machines")} to accept${t ? " again" : ""}. ${t ? "Until they do, each machine keeps to what its person accepted before." : "Until they do, their machines go on as they are."} The organization's own machines take the terms at once.`
              : "Nobody has to accept again: only a date, a reason, or something that applies by itself changes."}
          </p>
          <div className="org-foot">
            <button className="btn primary sm" disabled={busy || moved}>Publish the terms</button>
            <button type="button" className="btn ghost sm" onClick={() => setForm(null)}>Cancel</button>
          </div>
        </form>
      )}
    </section>
  );
}

interface VersionsDraft {
  version: number;
  aspen: string;
  runtimes: Record<string, string>;
  by: string;
  urgent: boolean;
  required: boolean;
  note: string;
}
const versionsDraft = (a: VersionsAnswer): VersionsDraft => ({
  version: a.version,
  aspen: a.notice?.aspen ?? "",
  runtimes: Object.fromEntries(a.runtimes.map((r) => [r, a.notice?.runtimes[r] ?? ""])),
  by: a.notice?.by ?? "",
  urgent: a.notice?.urgent ?? false,
  required: a.notice?.required ?? false,
  note: a.notice?.note ?? "",
});

export function Versions({ org, onBehind }: { org: string; onBehind: () => void }) {
  const { data, error, act, refresh } = useOrgAnswer(orgAdmin.versions, often);
  const { busy, error: err, run, clear } = useAct();
  const [form, setForm] = useState<VersionsDraft | null>(null);
  const [ask, setAsk] = useState(false);
  const [sent, setSent] = useState<number | null>(null);
  if (!data) return <section className="set-card org-card org-people"><h3>Versions you ask for</h3><Wait error={error} /></section>;
  const n = data.notice;
  const moved = form !== null && form.version !== data.version;
  const standing = Object.entries(data.standing).filter(([, c]) => c > 0);
  const start = () => { clear(); setSent(null); setForm(versionsDraft(data)); };
  const save = () => {
    const f = form!;
    const runtimes = Object.fromEntries(Object.entries(f.runtimes).map(([k, v]) => [k, v.trim()]).filter(([, v]) => v));
    void run(() => act(() => orgAdmin.setVersions({ version: f.version, aspen: f.aspen.trim() || null, runtimes, by: f.by || null, urgent: f.urgent, required: f.required, note: f.note.trim() }).then((a) => { setSent(a.sent ?? null); return a; }))).then((ok) => (ok ? setForm(null) : void refresh()));
  };
  const field = (label: string, value: string, set: (v: string) => void) => (
    <label key={label}><span>{label}</span><input inputMode="decimal" maxLength={40} value={value} placeholder="any version" onChange={(e) => set(e.target.value)} /></label>
  );
  return (
    <section className="set-card org-card org-people" aria-label="Versions you ask for">
      <h3>Versions you ask for</h3>
      {error && <div className="error-bar" role="alert">{error}</div>}
      <p>{n ? `${org} asks for ${asksFor(n)}.` : `${org} asks for no versions.`}</p>
      {n?.by && n.required && <p className="org-quiet">After {n.by}, the controller doesn't renew a machine whose report is still below.</p>}
      {n?.note && <p className="org-quiet">Reason people read: {n.note}</p>}
      {n && standing.length > 0 && <p className="org-quiet">{standing.map(([k, c]) => `${c} ${standingWord(k)}`).join(" · ")}</p>}
      {sent !== null && <p className="org-quiet" role="status">{many(sent, "connected machine", "connected machines")} got it at once. The others get it when they connect.</p>}
      {data.why_not.set && <p className="org-must">{data.why_not.set}</p>}
      {!form && (
        <div className="org-foot">
          {data.may.includes("set") && <OpenChange act="set" needs={data.new_sign_in} onClick={start}>{n ? "Change it" : "Ask for versions"}</OpenChange>}
          {n && <button className="btn ghost sm" onClick={onBehind}>See the machines that are behind</button>}
          {data.may.includes("withdraw") && <OpenChange act="withdraw" needs={data.new_sign_in} only className="btn ghost sm" onClick={() => setAsk(true)}>Stop asking</OpenChange>}
        </div>
      )}
      <ChangeError error={err} />
      {form && moved && <Moved what="the versions" onKeep={() => setForm({ ...form, version: data.version })} onReset={start} />}
      {form && (
        <form className="org-form" onSubmit={(e) => { e.preventDefault(); save(); }}>
          <p className="org-quiet">Give the lowest version you want, as three numbers. Leave one empty to ask for nothing there.</p>
          <div className="org-fields">
            {field("Aspen", form.aspen, (aspen) => setForm({ ...form, aspen }))}
            {data.runtimes.map((r) => field(runtimeName(r), form.runtimes[r] ?? "", (v) => setForm({ ...form, runtimes: { ...form.runtimes, [r]: v } })))}
          </div>
          <label>
            <span>Update by (optional)</span>
            <input type="date" value={form.by} onChange={(e) => setForm({ ...form, by: e.target.value, required: e.target.value ? form.required : false })} />
          </label>
          <label className="org-tick">
            <input type="checkbox" checked={form.required} disabled={!form.by} onChange={(e) => setForm({ ...form, required: e.target.checked })} />
            <span>After that day, don't renew a machine that's still below. It drops out of the organization until it's updated.</span>
          </label>
          <label className="org-tick">
            <input type="checkbox" checked={form.urgent} onChange={(e) => setForm({ ...form, urgent: e.target.checked })} />
            <span>Urgent: a machine that the organization updates starts within 5 minutes, and can interrupt its agents.</span>
          </label>
          <label>
            <span>Reason, for people to read (optional)</span>
            <input maxLength={280} value={form.note} onChange={(e) => setForm({ ...form, note: e.target.value })} />
          </label>
          <p className="org-quiet">A machine whose person accepted that the organization decides updates by itself. On the others, the person's own setting decides, or they see a card with a button.</p>
          <div className="org-foot">
            <button className="btn primary sm" disabled={busy || moved || !(form.aspen.trim() || Object.values(form.runtimes).some((v) => v.trim()))}>Ask for these versions</button>
            <button type="button" className="btn ghost sm" onClick={() => setForm(null)}>Cancel</button>
          </div>
        </form>
      )}
      {ask && (
        <Confirm title="Stop asking for versions?" verb="Stop asking" onClose={() => setAsk(false)} run={async () => { await act(() => orgAdmin.withdraw(data.version)); setSent(null); }}>
          <p>Machines that haven't updated yet no longer have to. Those that did stay as they are.</p>
        </Confirm>
      )}
    </section>
  );
}
