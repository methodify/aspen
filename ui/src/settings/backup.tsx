// Backups of your machines (docs/BACKUP.md): the recovery key, how each
// machine's own part went, and where and when it's made.
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useSearchParams } from "react-router-dom";
import { api, type BackupState, type BackupWork, type MeshBackup } from "../api";
import { Modal } from "../channels";
import { relTime } from "../components";
import { usePoll } from "../hooks";
import { fmtBytes } from "../pages/sessionExtras";
import { NeedsHome } from "../needsHome";
import { PathPicker } from "../pathPicker";
import { keyText, newKey, publicHalf } from "../recoveryKey";
import { Act, Block, Card, errText, Pick, Row, Switch, useSearching, Which } from "./kit";
import { whyNot } from "./machines";
import { PlaceDialog, placeKind, placeWords } from "./backupPlace";
import { RestoreDialog, restoredLine, type RestoreAt } from "./restore";

type Part = MeshBackup["nodes"][number];

const arg = (p: Part) => (p.self ? undefined : p.node);
export const day = (at: number) => new Date(at * 1000).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });
/** With seconds, for two backups made in the same minute. */
export const daySecond = (at: number) => new Date(at * 1000).toLocaleString(undefined, { year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit" });
/** When each backup was made: the seconds only where a minute has two. */
export function madeTimes(list: { id: string; at?: number | null }[]): Map<string, string> {
  const minutes = new Map<string, number>();
  for (const b of list) if (b.at) minutes.set(dayTime(b.at), (minutes.get(dayTime(b.at)) ?? 0) + 1);
  return new Map(list.map((b) => [b.id, !b.at ? b.id : minutes.get(dayTime(b.at))! > 1 ? daySecond(b.at) : dayTime(b.at)]));
}
export const dayTime = (at: number) => new Date(at * 1000).toLocaleString(undefined, { year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
export const count = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** Someone else's machine, or one that can't say. */
export function partWhy(p: Part): string | null {
  if (!p.up) return `${p.node} is off or can't be reached.`;
  if (p.error === undefined) return null;
  const refused = /forbidden: (?!unknown)/i.test(p.error);
  if (refused && p.whose === "service")
    return `${p.node} is an organization's project home. An administrator sets up its backups, with the console attached to ${p.node}.`;
  if (refused) return `${p.node} belongs to someone else, who sets up its backups.`;
  return whyNot({ node: p.node, self: p.self, up: p.up }, p.error);
}

export const onlyHere = (w: BackupWork): string =>
  [w.uncommitted > 0 && count(w.uncommitted, "uncommitted file"), w.unpushed > 0 && count(w.unpushed, "unpushed commit")].filter(Boolean).join(", ");

/** One line on how a machine's backups are. */
export function partLine(s: BackupState): { text: string; bad?: boolean } {
  if (s.running) return { text: `Backing up: ${fmtBytes(s.running.bytes)} so far` };
  if (!s.key) return { text: "It doesn't have your recovery key yet.", bad: true };
  if (!s.dir) return { text: "Pick a place for its backups.", bad: true };
  if (!s.last) return { text: "No backup yet." };
  const good = s.good ? `The last good one is from ${relTime(s.good)} ago.` : "None has worked yet.";
  if (s.last.error) return { text: `The last backup didn't work: ${s.last.error}. ${good}`, bad: true };
  return { text: `Backed up ${relTime(s.last.at)} ago: ${fmtBytes(s.last.bytes)} in all, ${fmtBytes(s.last.written)} new.` };
}

function KeyDialog({ parts, home, had, onClose, onDone }: { parts: Part[]; home: boolean; had: boolean; onClose: () => void; onDone: () => void }) {
  const [secret] = useState(newKey);
  const text = useMemo(() => keyText(secret), [secret]);
  const groups = text.split("-");
  const [step, setStep] = useState<"show" | "check">("show");
  const [typed, setTyped] = useState<Record<number, string>>({});
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const ASK = [3, 11];
  const right = ASK.every((n) => (typed[n] ?? "").trim().toUpperCase() === groups[n - 1]);
  const use = async () => {
    setBusy(true);
    setErr(null);
    const key = publicHalf(secret);
    const got = await Promise.all(parts.map((p) => api.saveBackup({ key }, arg(p)).then(() => null, (e) => `${p.node}: ${errText(e)}`)));
    const bad = got.filter((x): x is string => x !== null);
    setBusy(false);
    if (bad.length === parts.length) return setErr(`No machine took the key. ${bad.join(" ")}`);
    onDone();
  };
  return (
    <Modal title={had ? "Make a new recovery key" : "Make a recovery key"} onClose={onClose} guard>
      <div className="bk-key">
        {step === "show" ? (
          <>
            <p>
              Only this key opens your backups. Save it in your password manager or on paper, not only on a machine it backs up. Aspen doesn't keep it. If you lose it, nobody can open the backups.
            </p>
            {home && <p>This key is your organization's. Give a copy to another administrator too.</p>}
            {had && <p>Backups made so far still need the key they were made with, so keep that one too.</p>}
            <output className="mono bk-secret" aria-label="Recovery key">{groups.map((g, i) => <span key={i}>{g}</span>)}</output>
            <div className="set-acts">
              <button type="button" className="btn" onClick={() => void navigator.clipboard.writeText(text).then(() => setCopied(true), () => setErr("The browser didn't allow copying. Select the key and copy it."))}>{copied ? "Copied" : "Copy"}</button>
              <button type="button" className="btn primary" onClick={() => setStep("check")}>I saved it</button>
            </div>
          </>
        ) : (
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (right) void use();
            }}
          >
            <p>To check your copy, type these two of its 14 groups.</p>
            {ASK.map((n) => (
              <label key={n}>
                Group {n}
                <input className="mono" maxLength={4} autoComplete="off" spellCheck={false} value={typed[n] ?? ""} onChange={(e) => setTyped({ ...typed, [n]: e.target.value })} />
              </label>
            ))}
            <div className="set-acts">
              <button type="button" className="btn" onClick={() => setStep("show")}>Show the key again</button>
              <button type="submit" className="btn primary" disabled={!right || busy}>Use this key</button>
            </div>
          </form>
        )}
        {err && <p className="set-said bad" role="alert">{err}</p>}
      </div>
    </Modal>
  );
}

function WorkDialog({ p, s, onClose, onDone }: { p: Part; s: BackupState; onClose: () => void; onDone: () => void }) {
  const [repos, setRepos] = useState<BackupWork[] | null>(null);
  const [on, setOn] = useState<Set<string>>(new Set(s.work));
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    api.backupWork(arg(p)).then((r) => setRepos(r.repos), (e) => setErr(errText(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const sorted = [...(repos ?? [])].sort((a, b) => Number(b.uncommitted + b.unpushed > 0) - Number(a.uncommitted + a.unpushed > 0) || a.path.localeCompare(b.path));
  return (
    <Modal title={`Repositories on ${p.node}`} onClose={onClose}>
      <div className="set-copy">
        <p className="set-note">A backup of a repository you check has its uncommitted files and unpushed commits. That can bring in files with passwords, such as <code>.env</code>, unless git ignores them.</p>
        {!repos && !err && <p className="set-note">Asking git…</p>}
        {sorted.map((r) => (
          <label key={r.path}>
            <input
              type="checkbox"
              checked={on.has(r.path)}
              onChange={(e) => {
                const n = new Set(on);
                if (e.target.checked) n.add(r.path);
                else n.delete(r.path);
                setOn(n);
              }}
            />
            <span className="mono">{r.path}</span>
            <small>{onlyHere(r) || "nothing that's only here"}</small>
          </label>
        ))}
        {err && <p className="set-said bad" role="alert">{err}</p>}
        <div className="set-acts">
          <button type="button" className="btn" onClick={onClose}>Cancel</button>
          <button
            type="button"
            className="btn primary"
            disabled={!repos || busy}
            onClick={async () => {
              setBusy(true);
              try {
                await api.saveBackup({ work: sorted.filter((r) => on.has(r.path)).map((r) => r.path) }, arg(p));
                onDone();
              } catch (e) {
                setErr(errText(e));
                setBusy(false);
              }
            }}
          >
            Save
          </button>
        </div>
      </div>
    </Modal>
  );
}

function PartRow({ p, children }: { p: Part; children?: ReactNode }) {
  const s = p.said;
  const why = partWhy(p);
  const line = s ? partLine(s) : null;
  const left = s?.last?.error ? [] : (s?.last?.work ?? []).filter((w) => !w.included);
  const theirs = s?.last?.error ? [] : (s?.last?.theirs ?? []);
  const missing = s?.last?.error ? [] : (s?.last?.missing ?? []);
  return (
    <div className="set-row bk-part">
      <div className="set-what">
        <span className="set-name">{p.node}</span>
        {why && (
          <p>
            {why}
            {p.known && ` ${p.known.good ? `Its last backup is from ${dayTime(p.known.good)}.` : "It has no backup."}`}
          </p>
        )}
        {why && p.whose === "service" && <NeedsHome what="An administrator sets up these backups" />}
        {line && <p className={line.bad ? "bk-bad" : undefined}>{line.text}</p>}
        {s?.dir && s.same_disk && s.there && <p className="bk-bad">The folder is on the same disk as Aspen, so it doesn't help if that disk fails.</p>}
        {s?.dir && s.there === false && !s.last?.error && <p className="bk-bad">{s.place_error ?? `The folder isn't there now: ${s.dir}`}</p>}
        {left.length > 0 && (
          <details>
            <summary>{count(left.length, "repository has", "repositories have")} work that's only on {p.node}, and not in the backup</summary>
            <ul>{left.map((w) => <li key={w.path}><span className="mono">{w.path}</span>: {onlyHere(w)}</li>)}</ul>
          </details>
        )}
        {theirs.length > 0 && (
          <details>
            <summary>{count(theirs.length, "project belongs", "projects belong")} to an organization, and {theirs.length === 1 ? "isn't" : "aren't"} in the backup</summary>
            <p>The organization's project home backs up its projects.</p>
            <ul>{theirs.map(([name, mesh], i) => <li key={i}>{name} ({mesh})</li>)}</ul>
          </details>
        )}
        {missing.length > 0 && (
          <details>
            <summary>{count(missing.length, "thing isn't", "things aren't")} in the backup</summary>
            <ul>{missing.map(([what, why]) => <li key={what}><span className="mono">{what}</span>: {why}</li>)}</ul>
          </details>
        )}
      </div>
      <div className="set-ctl">{children}</div>
    </div>
  );
}

function OnePart({ p, peers, reload }: { p: Part; peers: string[]; reload: () => Promise<unknown> }) {
  const searching = useSearching();
  const s = p.said!;
  const [browsing, setBrowsing] = useState(false);
  const [placing, setPlacing] = useState(false);
  const [work, setWork] = useState(false);
  const [restore, setRestore] = useState<RestoreAt | null>(null);
  const last = s.restored;
  const line = last ? restoredLine(last) : null;
  const [err, setErr] = useState<string | null>(null);
  const save = async (patch: Parameters<typeof api.saveBackup>[0]) => {
    await api.saveBackup(patch, arg(p));
    await reload();
  };
  const keep = `${s.days} ${s.weeks}`;
  const keeps: [string, string][] = [["7 1", "a week"], ["7 4", "a month"], ["14 12", "3 months"], ["14 52", "a year"]];
  const [showAll, setShowAll] = useState(false);
  const times = madeTimes(s.history);
  const shown = showAll ? s.history : s.history.slice(0, 5);
  return (
    <>
      <Card title={`On ${p.node}`}>
        <Row id="backup-dir" help={s.dir ? <span className="mono">{placeWords(s.dir)}</span> : "A folder, another of your machines, or cloud storage. Each machine gets its own folder there."} off={err}>
          <button type="button" className="btn" onClick={() => setPlacing(true)}>{s.dir ? "Change" : "Pick a place"}</button>
        </Row>
        <Row id="backup-nightly" help={`At 03:00 in ${p.node}'s own time, or once it's on again.`} off={s.dir && s.key ? undefined : "This starts once the machine has a place for them and your key."}>
          <Switch on={s.nightly} save={(v) => save({ nightly: v })} />
        </Row>
        <Row id="backup-keep" help={`The last backup of each of ${s.days} days, and of each of ${s.weeks} weeks. What hasn't changed is stored once.`}>
          <Pick<string>
            value={keep}
            options={keeps.some(([k]) => k === keep) ? keeps : [...keeps, [keep, `${s.days} days, ${s.weeks} weeks`]]}
            save={(v) => {
              const [days, weeks] = v.split(" ").map(Number);
              return save({ days, weeks });
            }}
          />
        </Row>
        {!s.home && <Row id="backup-work" help={s.work.length > 0 ? `From ${count(s.work.length, "repository", "repositories")}.` : "Repositories aren't in a backup, only where they come from. You can add what isn't pushed."}>
          <button type="button" className="btn" onClick={() => setWork(true)}>Pick repositories</button>
        </Row>}
        <Row
          id="backup-restore"
          help={s.restoring ? `Working on it: ${s.restoring.step}` : "Fill in a project, an agent, or a conversation that's gone, or go back to how a project was. You see what changes first."}
          off={s.history.length + s.others.length === 0 ? "This needs a backup first." : undefined}
        >
          <button type="button" className="btn" disabled={!!s.restoring || s.history.length + s.others.length === 0} onClick={() => setRestore({})}>Open a backup</button>
        </Row>
        {last && line && !searching && (
          <div className="set-row">
            <div className="set-what">
              <p className={line.bad ? "bk-bad" : undefined}>{dayTime(last.at)}: {line.text}</p>
            </div>
            <div className="set-ctl">
              {last.safety && s.history.some((b) => b.id === last.safety) && <button type="button" className="btn" disabled={!!s.restoring} onClick={() => setRestore({ id: last.safety!, mode: "back" })}>Undo</button>}
            </div>
          </div>
        )}
      </Card>
      <Block id="backup-history">
        <Card title={s.size ? `Backups made · ${fmtBytes(s.size)} stored` : "Backups made"}>
          <div className="set-row wide">
            {s.history.length === 0 ? (
              <p className="set-note">{s.dir && s.there === false ? "The folder isn't there, so its backups can't be listed." : "None yet."}</p>
            ) : (
              <ul className="bk-list">
                {shown.map((b) => (
                  <li key={b.id}>
                    <span>{times.get(b.id)}</span>
                    <small>{[b.why, b.bytes != null && `${fmtBytes(b.bytes)} in all`, b.written != null && `${fmtBytes(b.written)} new`, !!b.missing && `${b.missing} missing`].filter(Boolean).join(" · ")}</small>
                  </li>
                ))}
              </ul>
            )}
            {s.history.length > shown.length && <button type="button" className="btn ghost sm" onClick={() => setShowAll(true)}>Show all {s.history.length}</button>}
          </div>
        </Card>
      </Block>
      {placing && <PlaceDialog node={arg(p)} name={p.node} s={s} peers={peers} onBrowse={() => { setPlacing(false); setBrowsing(true); }} onClose={() => setPlacing(false)} onDone={() => { setPlacing(false); void reload(); }} />}
      {browsing && (
        <PathPicker
          node={arg(p)}
          mode="dir"
          start={(placeKind(s.dir) === "dir" && s.dir) || undefined}
          title="Where backups go"
          onClose={() => setBrowsing(false)}
          onPick={async (dir) => {
            setBrowsing(false);
            setErr(null);
            try {
              await save({ dir });
            } catch (e) {
              setErr(`Not saved: ${errText(e)}`);
            }
          }}
        />
      )}
      {restore && <RestoreDialog node={arg(p)} name={p.node} s={s} at={restore} onClose={() => { setRestore(null); void reload(); }} onDone={reload} />}
      {work && <WorkDialog p={p} s={s} onClose={() => setWork(false)} onDone={() => { setWork(false); void reload(); }} />}
    </>
  );
}

export function Backup() {
  const searching = useSearching();
  const [params, setParams] = useSearchParams();
  const poll = usePoll(api.meshBackup, 10000);
  const running = poll.data?.nodes.some((n) => n.said?.running || n.said?.restoring) ?? false;
  const { refresh } = poll;
  useEffect(() => {
    if (!running) return;
    const t = window.setInterval(() => void refresh(), 2000);
    return () => window.clearInterval(t);
  }, [running, refresh]);
  const [making, setMaking] = useState(false);
  const all = poll.data?.nodes ?? [];
  const mine = all.filter((p) => p.said);
  const at = params.get("machine");
  const cur = mine.find((p) => p.node === at) ?? mine[0];
  // An organization has a key of its own, so its project home never shares
  // one with a person's machines.
  const home = cur?.said!.home ?? false;
  const group = mine.filter((p) => p.said!.home === home);
  const main = group.find((p) => p.said!.key)?.said;
  const without = group.filter((p) => p.said!.key !== main?.key);
  const pick = (node: string) =>
    setParams((q) => {
      q.set("machine", node);
      return q;
    }, { replace: true });
  if (!poll.data) return <p className="set-note">{poll.error ? `The backups can't be read: ${errText(poll.error)}` : "Asking your machines…"}</p>;
  return (
    <>
      <Card>
        <Row
          id="backup-key"
          help={main ? <>Made {main.key_at ? day(main.key_at) : "earlier"}, <span className="mono" title={main.key!}>{main.key!.slice(0, 8)}</span>. {home ? cur!.node : "Your machines"} {home ? "has" : "have"} only the half that seals a backup.</> : home ? "Make it first. It opens your organization's backups, so more than one administrator needs a copy. It's shown once." : "Make it first. It's shown once, for you to keep, and only it opens a backup."}
          off={main && without.length > 0 ? `${without.map((p) => p.node).join(", ")} ${without.length === 1 ? "has" : "have"} ${without.every((p) => !p.said!.key) ? "no key" : "another key"}.` : undefined}
        >
          {main && without.length > 0 && (
            <Act
              label="Give them this key"
              run={async () => {
                await Promise.all(without.map((p) => api.saveBackup({ key: main.public }, arg(p))));
                await refresh();
              }}
            />
          )}
          <button type="button" className={main ? "btn" : "btn primary"} disabled={mine.length === 0} onClick={() => setMaking(true)}>{main ? "Make a new one" : "Make a recovery key"}</button>
        </Row>
      </Card>
      <Block id="backup-machines">
        <Card title="Your machines">
          {all.map((p) => (
            <PartRow key={p.node} p={p}>
              {p.said && !p.said.dir && mine.length > 1 && (
                <button type="button" className="btn" onClick={() => { pick(p.node); document.querySelector("[data-setting=backup-dir]")?.scrollIntoView({ block: "center" }); }}>Set up</button>
              )}
              {p.said?.key && p.said.dir && (
                <Act
                  label="Back up now"
                  disabled={!!p.said.running}
                  run={async () => {
                    await api.backUp(arg(p));
                    await refresh();
                  }}
                />
              )}
            </PartRow>
          ))}
          {mine.filter((p) => p.said!.key && p.said!.dir).length > 1 && (
            <div className="set-row wide">
              <Act
                label="Back up every machine"
                run={async () => {
                  await Promise.all(mine.filter((p) => p.said!.key && p.said!.dir).map((p) => api.backUp(arg(p))));
                  await refresh();
                  const off = all.filter((p) => !p.up).map((p) => p.node);
                  return off.length > 0 ? `Started. ${off.join(", ")} can't be reached now.` : "Started";
                }}
              />
            </div>
          )}
        </Card>
      </Block>
      {!searching && mine.length > 1 && cur && (
        <Which
          label="Machine"
          value={cur.node}
          options={mine.map((p) => [p.node, p.node])}
          onPick={pick}
        />
      )}
      {cur && <OnePart key={cur.node} p={cur} peers={mine.filter((x) => x.node !== cur.node && !x.said!.home && x.said!.dir && placeKind(x.said!.dir) === "dir").map((x) => x.node)} reload={refresh} />}
      {making && <KeyDialog parts={group} home={home} had={!!main} onClose={() => setMaking(false)} onDone={() => { setMaking(false); void refresh(); }} />}
    </>
  );
}
