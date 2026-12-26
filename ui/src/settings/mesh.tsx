// The settings that belong to you and to the mesh: your name, each
// machine's own, what agents start with, and who is in the mesh.
import { useCallback, useEffect, useState } from "react";
import { useSearchParams } from "react-router-dom";
import { api, type HarnessDefaultsView, type Settings } from "../api";
import { useAppData } from "../App";
import { isLibrary, projectStatus, useBoards } from "../boardStatus";
import { Modal } from "../channels";
import { CertificateRow, MeshPanel, OrgRows, useAutostart } from "../meshPanel";
import { NOTICE_KINDS } from "../notices";
import { primaryOrg } from "../whose";
import { LinksSection } from "../pages/Library";
import { differences, patchOf, type Difference } from "./copy";
import { Act, Block, Card, Chips, errText, Pick, Row, Switch, Text, useSearching, Which } from "./kit";
import { nodeArg, saveEverywhere, saveTo, useAllSettings, useMachines, whyNot, type Machine, type MachineSettings } from "./machines";
import { PerMachine } from "./perMachine";
import type { SettingId } from "./catalog";

export function You() {
  const { list } = useMachines();
  const { all, reload } = useAllSettings(list);
  const { node } = useAppData();
  const boards = useBoards()
    .filter((b) => !isLibrary(b) && projectStatus(b) === "active")
    .sort((a, b) => (a.rail?.order ?? Number.MAX_SAFE_INTEGER) - (b.rail?.order ?? Number.MAX_SAFE_INTEGER) || a.name.localeCompare(b.name));
  const mine = all?.find((x) => x.m.self)?.settings;
  const differs = (all ?? []).filter((x) => !x.m.self && x.settings && (x.settings.owner_name ?? "") !== (mine?.owner_name ?? ""));
  return (
    <Card>
      <Row
        id="name"
        help="What agents and other people on your projects see. It's saved on each of your machines."
        off={mine && differs.length > 0 ? `Another name on ${differs.map((x) => `${x.m.node} (${x.settings!.owner_name || "none"})`).join(", ")}. To use one name, enter it again.` : undefined}
      >
        <Text
          value={mine?.owner_name ?? ""}
          placeholder={node?.owner_name ?? ""}
          disabled={!mine}
          save={async (v) => {
            const said = await saveEverywhere(list, { owner_name: v || null }, true);
            await reload();
            return said;
          }}
        />
      </Row>
      <Row id="column-projects" wide help="The others stay on the Projects page, where you also set the order.">
        <Chips
          on={boards.filter((b) => b.rail?.shown !== false).map((b) => b.id)}
          options={boards.map((b) => ({ id: b.id, label: b.name }))}
          save={(on) =>
            Promise.all(boards.filter((b) => (b.rail?.shown !== false) !== on.includes(b.id)).map((b) => api.patchBoard(b.id, { rail: { ...(b.rail ?? {}), shown: on.includes(b.id) } }))).then(() => {})
          }
        />
      </Row>
    </Card>
  );
}

/** What a webhook hears of when no kinds are picked (notify.rs). */
const USUAL = ["question", "permission", "exited"];

function OneMachine({ m, list, onPick }: { m: Machine; list: Machine[]; onPick: (node: string) => void }) {
  const searching = useSearching();
  const { node } = useAppData();
  const [s, setS] = useState<Settings | null>(null);
  const [why, setWhy] = useState<string | null>(null);
  const [copying, setCopying] = useState(false);
  const auto = useAutostart(m.node, m.self, m.up);
  const arg = nodeArg(m);
  const load = useCallback(async () => {
    try {
      setS(await api.settings(arg));
      setWhy(null);
    } catch (e) {
      setWhy(whyNot(m, errText(e)));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [arg, m.up]);
  useEffect(() => {
    if (m.up) void load();
  }, [load, m.up]);
  const others = list.filter((x) => x.node !== m.node);
  const pick = !searching && (
    <Which label="Machine" value={m.node} options={list.map((x) => [x.node, x.up ? x.node : `${x.node} (off)`])} onPick={onPick}>
      {others.length > 0 && s && m.up && <button type="button" className="btn" onClick={() => setCopying(true)}>Copy to other machines…</button>}
    </Which>
  );
  if (!m.up)
    return searching ? null : (
      <>
        {pick}
        <p className="set-note">
          {m.node} is off or can't be reached. Its settings are on {m.node} itself, so you see and change them once it's back.
        </p>
      </>
    );
  const save = async (patch: Settings) => {
    await saveTo(m, patch);
    await load();
  };
  const kinds = s?.notify?.kinds;
  const all = NOTICE_KINDS.map((k) => k.kind as string);
  const days = String(s?.replication?.keep_days ?? 30);
  const dayChoices = [...new Set(["7", "30", "90", "365", days])].sort((a, b) => Number(a) - Number(b));
  const to = s?.replication?.to ?? "";
  const info = auto.info;
  const listen = s?.daemon?.listen ?? (m.self ? node?.listen : null) ?? "127.0.0.1, only for programs on that machine";
  return (
    <>
      {pick}
      <Card title={`Running on ${m.node}`}>
        <Row
          id="autostart"
          help={auto.supervised && info && !info.enabled ? `Turning it on restarts Aspen on ${m.node}. Its agents start again.` : undefined}
          off={info && !info.supported ? `${m.node} has no way to start programs when you sign in. On WSL, turn on systemd in /etc/wsl.conf.` : undefined}
        >
          <Switch
            on={!!info?.enabled}
            disabled={!info?.supported}
            save={async (v) => {
              await api.setAutostart(v, arg);
              return v && auto.supervised ? `Saved. Aspen restarts on ${m.node}.` : undefined;
            }}
          />
        </Row>
        {s && (
          <>
            <Row id="updates" help="It always waits until agents are idle. To update now, use Mesh, Machines.">
              <Pick<"notify" | "auto"> value={s.update?.mode === "auto" ? "auto" : "notify"} options={[["notify", "Tell me only"], ["auto", "Install when agents are idle"]]} save={(v) => save({ update: { mode: v } })} />
            </Row>
            <Row id="update-window" help="In that machine's own time, for example 02:00-06:00. Empty: any time." off={s.update?.mode === "auto" ? undefined : "This applies once updates install without you."}>
              <Text mono value={s.update?.window ?? ""} placeholder="any time" save={(v) => save({ update: { window: v || null } })} />
            </Row>
            <Row id="update-soak" help="How old a release must be, for example 24h or 3d. Empty: no wait." off={s.update?.mode === "auto" ? undefined : "This applies once updates install without you."}>
              <Text mono value={s.update?.soak ?? ""} placeholder="no wait" save={(v) => save({ update: { soak: v || null } })} />
            </Row>
            <Row id="update-check" help="Off, it learns of a new version only when you ask.">
              <Switch on={s.update?.check !== false} save={(v) => save({ update: { check: v ? null : false } })} />
            </Row>
            <Row id="update-skip" help={s.update?.skip ? `v${s.update.skip} isn't offered.` : undefined}>
              {s.update?.skip ? <Act label="Offer it again" run={() => save({ update: { skip: null } })} /> : <span>None</span>}
            </Row>
          </>
        )}
      </Card>
      {why && !searching && <p className="set-note">{why}</p>}
      {s && (
        <>
          <Card title="Copies">
            <Row id="replicate" help={`So you can read them while ${m.node} is off.`} off={others.length === 0 ? "You have no other machine in this mesh." : undefined}>
              <Pick<string>
                value={to}
                disabled={others.length === 0}
                options={[["", "No machine"], ...[...new Set([...others.map((x) => x.node), ...(to ? [to] : [])])].map((n): [string, string] => [n, n])]}
                save={(v) => save({ replication: { to: v || null } })}
              />
            </Row>
            <Row id="accept" help={`Whether other machines may copy their conversations to ${m.node}.`}>
              <Switch on={s.replication?.accept !== false} save={(v) => save({ replication: { accept: v ? null : false } })} />
            </Row>
            <Row id="keep-days" help="Counted from the last change to the conversation.">
              <Pick<string> value={days} options={dayChoices.map((d) => [d, `${d} days`])} save={(v) => save({ replication: { keep_days: Number(v) } })} />
            </Row>
            <Row id="memory-sync" help="What Claude remembers about a repository, shared with your machines that have the same repository and also have this on.">
              <Switch on={!!s.memory?.sync} save={(v) => save({ memory: { sync: v } })} />
            </Row>
          </Card>
          <Card title="Reporting">
            <Row id="hook" wide help="Each notice is sent to this web address as JSON.">
              <Text mono value={s.notify?.webhook ?? ""} placeholder="https://…" save={(v) => save({ notify: { webhook: v || null } })} />
            </Row>
            <Row id="hook-command" wide help="It reads the notice as JSON from its input." off={m.self ? undefined : `A command runs on ${m.node}, so you change it in the console ${m.node} serves.`}>
              <Text mono value={s.notify?.command ?? ""} placeholder="none" disabled={!m.self} save={(v) => save({ notify: { command: v || null } })} />
            </Row>
            <Row id="hook-kinds" wide off={s.notify?.webhook || s.notify?.command ? undefined : "These apply once you set an address or a command."}>
              <Chips
                on={kinds?.includes("*") ? all : kinds?.length ? kinds : USUAL}
                options={NOTICE_KINDS.map((k) => ({ id: k.kind, label: k.label, hint: k.hint }))}
                save={(on) => {
                  if (on.length === 0) throw new Error("pick at least one, or clear the address");
                  return save({ notify: { kinds: on.length === all.length ? ["*"] : on } });
                }}
              />
            </Row>
            <Row id="measure" help={`Counts and times, kept on ${m.node}. Mesh, Health shows them.`}>
              <Switch on={s.measure !== false} save={(v) => save({ measure: v })} />
            </Row>
          </Card>
          <Card title="Network">
            <Row id="listen" help={<>This decides who can reach {m.node}, so you change it there: <code>aspen config listen &lt;address&gt;</code></>}>
              <span className="mono">{listen}</span>
            </Row>
          </Card>
        </>
      )}
      {copying && s && <CopyDialog from={m} settings={s} others={others} onClose={() => setCopying(false)} />}
    </>
  );
}

function CopyDialog({ from, settings, others, onClose }: { from: Machine; settings: Settings; others: Machine[]; onClose: () => void }) {
  const { all, reload } = useAllSettings(others);
  const [picked, setPicked] = useState<SettingId[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<string | null>(null);
  const have = (all ?? []).filter((x): x is MachineSettings & { settings: Settings } => x.settings !== null);
  const missing = (all ?? []).filter((x) => !x.settings);
  const diffs: Difference[] = differences(settings, have.map((x) => ({ node: x.m.node, settings: x.settings })));
  const on = picked ?? diffs.map((d) => d.id);
  const go = async () => {
    setBusy(true);
    const got = await Promise.all(
      have.map(async (x) => {
        const ids = diffs.filter((d) => on.includes(d.id) && d.on.some((o) => o.node === x.m.node)).map((d) => d.id);
        if (ids.length === 0) return null;
        try {
          await saveTo(x.m, patchOf(settings, ids));
          return { ok: x.m.node };
        } catch (e) {
          return { bad: `${x.m.node}: ${errText(e)}` };
        }
      }),
    );
    const ok = got.flatMap((g) => (g?.ok ? [g.ok] : []));
    const bad = got.flatMap((g) => (g?.bad ? [g.bad] : []));
    setDone([ok.length ? `Changed on ${ok.join(", ")}.` : "", bad.length ? `Not changed on ${bad.join("; ")}` : ""].filter(Boolean).join(" "));
    setPicked(null);
    await reload();
    setBusy(false);
  };
  return (
    <Modal title={`Copy ${from.node}'s settings`} onClose={onClose}>
      <div className="set-copy">
        {!all ? (
          <p className="set-note">Reading the other machines' settings…</p>
        ) : diffs.length === 0 ? (
          <p className="set-note">{have.length > 0 ? `${have.map((x) => x.m.node).join(", ")} already ${have.length === 1 ? "has" : "have"} the same settings.` : "No other machine can be reached."}</p>
        ) : (
          <>
            <p className="set-note">These differ. The ones you pick change on the machines named under each.</p>
            {diffs.map((d) => (
              <label key={d.id}>
                <input type="checkbox" checked={on.includes(d.id)} onChange={(e) => setPicked(e.target.checked ? [...on, d.id] : on.filter((x) => x !== d.id))} />
                <span>
                  {d.label}: {d.to}
                </span>
                <small>{d.on.map((o) => `${o.node}, now ${o.now}`).join("; ")}</small>
              </label>
            ))}
          </>
        )}
        {missing.map((x) => (
          <p key={x.m.node} className="set-note">{x.why}</p>
        ))}
        <p className="set-note">Starting at sign-in, where conversations are copied, a notice command, and where a machine listens stay each machine's own.</p>
        {done && <p className="set-note" role="status">{done}</p>}
        <div className="set-acts">
          <button type="button" className="btn ghost" onClick={onClose}>{done ? "Close" : "Cancel"}</button>
          {diffs.length > 0 && (
            <button type="button" className="btn primary" disabled={busy || on.length === 0} onClick={() => void go()}>
              {busy ? "Copying…" : "Copy"}
            </button>
          )}
        </div>
      </div>
    </Modal>
  );
}

export function Machines() {
  const { list } = useMachines();
  const [params, setParams] = useSearchParams();
  const m = list.find((x) => x.node === params.get("node")) ?? list[0];
  if (!m) return null;
  return <OneMachine key={m.node} m={m} list={list} onPick={(node) => setParams({ node }, { replace: true })} />;
}

export function AgentDefaults() {
  const { list } = useMachines();
  const { all, reload } = useAllSettings(list);
  const [view, setView] = useState<HarnessDefaultsView | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const load = useCallback(() => api.harnessDefaults().then(setView).catch((e) => setErr(errText(e))), []);
  useEffect(() => {
    void load();
  }, [load]);
  const row = (h: string) => view?.rows.find((r) => r.scope === "mesh" && r.harness === h);
  const put = async (h: string, args: string, compact: number | null) => {
    if (!args && !compact) {
      if (row(h)) await api.deleteHarnessDefault("mesh", h);
    } else await api.putHarnessDefault("mesh", h, args, compact);
    await load();
  };
  const at = row("claude")?.compact_window ?? null;
  const points = [...new Set([200000, 400000, 900000, ...(at ? [at] : [])])].sort((a, b) => a - b);
  const seen = (all ?? []).filter((x) => x.settings);
  const each = [...new Set(seen.map((x) => (x.settings!.topology === "closed" ? "closed" : "open")))];
  const topo = each.length === 1 ? each[0] : "mixed";
  return (
    <>
      {err && <p className="set-note">{err}</p>}
      <Card>
        {view && (
          <>
            <Row id="compact" help="When it gets this long, Claude sums it up and goes on. An agent uses the new length the next time it starts.">
              <Pick<string>
                value={at ? String(at) : ""}
                options={[["", "Each machine's Claude settings"], ...points.map((p): [string, string] => [String(p), `${p.toLocaleString("en-US")} tokens`])]}
                save={(v) => put("claude", row("claude")?.args ?? "", v ? Number(v) : null)}
              />
            </Row>
            {(["claude", "codex", "agy"] as const).map((h) => (
              <Row key={h} id={`args-${h}`} help={h === "claude" ? "Added to the command each agent starts with. An agent's own arguments come after them." : undefined}>
                <Text mono value={row(h)?.args ?? ""} placeholder="none" save={(v) => put(h, v, h === "claude" ? at : null)} />
              </Row>
            ))}
          </>
        )}
        {seen.length > 0 && (
          <Row
            id="topology"
            help="Links are the ones you draw in Mesh, Map."
            off={topo === "mixed" ? `Only along links on ${seen.filter((x) => x.settings!.topology === "closed").map((x) => x.m.node).join(", ")}.` : undefined}
          >
            <Pick<string>
              value={topo!}
              options={[...(topo === "mixed" ? ([["mixed", "It differs by machine"]] as [string, string][]) : []), ["open", "Any agent"], ["closed", "Only along links"]]}
              save={async (v) => {
                const said = await saveEverywhere(list, { topology: v === "closed" ? "closed" : null });
                await reload();
                return said;
              }}
            />
          </Row>
        )}
      </Card>
      {view && (
        <Block id="per-machine">
          <PerMachine view={view} onChanged={load} />
        </Block>
      )}
    </>
  );
}

export function Members() {
  const { poll } = useMachines();
  return (
    <>
      <Block id="members">
        <MeshPanel />
      </Block>
      {poll.data?.in_mesh && (
        <Block id="certificate">
          <div className="strip mesh-panel">
            <CertificateRow org={primaryOrg(poll.data)?.name} />
          </div>
        </Block>
      )}
      <Block id="links">
        <LinksSection />
      </Block>
    </>
  );
}

export function Organization() {
  const { poll } = useMachines();
  const mesh = poll.data;
  if (!mesh) return null;
  return (
    <Block id="organization">
      {(mesh.meshes ?? []).some((m) => m.controller) ? (
        <div className="strip mesh-panel">
          <OrgRows mesh={mesh} node={mesh.node} onDone={poll.refresh} />
        </div>
      ) : (
        <p className="set-note">{mesh.node} belongs to no organization.</p>
      )}
    </Block>
  );
}
