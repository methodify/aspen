// Mesh → Machines: what the machine under each node is doing (CPU, load,
// memory, the busiest programs), from the samples every node sends its
// peers with its roster (hoststats.rs). For "why is that node slow?"
// without going to it. Each node's model sign-ins sit under its name
// (signIn.tsx; PROPOSALS-2026-12-I §I2).

import { api, type HostDisk, type HostSample, type MeshHostNode } from "../api";
import { Fragment, useEffect, useState } from "react";
import { useSearchParams } from "react-router-dom";
import { SignInDialog, SignInRows, signInLevel } from "../signIn";
import { relTime } from "../components";
import { usePoll } from "../hooks";
import { MachineNoticeRows } from "../machineNoticesCard";
import { NeedsHome } from "../needsHome";
import { ReplicasSection } from "./Library";
import { ServicingPanel } from "../servicing";
import { RuntimeTable } from "./RuntimeTable";
import { moving } from "../runtimeCell";
import { fmtBytes } from "./sessionExtras";

/** The release that first sends machine stats. */
const FIRST = [0, 63, 0];

function older(v: string | null): boolean {
  if (!v) return false;
  const p = v.split(/[.-]/).map((x) => parseInt(x, 10) || 0);
  for (let i = 0; i < 3; i++) {
    if ((p[i] ?? 0) !== FIRST[i]) return (p[i] ?? 0) < FIRST[i]!;
  }
  return false;
}

/** busy ≥ 85%, warm ≥ 60%, else calm. */
function level(pct: number): "busy" | "warm" | "calm" {
  return pct >= 85 ? "busy" : pct >= 60 ? "warm" : "calm";
}

/** A disk is low below 10% free or 10 GB free, whichever is larger:
 *  busy then, warm below 20%. */
const GB = 1024 ** 3;
function diskLevel(d: HostDisk): "busy" | "warm" | "calm" {
  const freePct = d.total ? (100 * d.free) / d.total : 100;
  if (freePct < 10 || d.free < 10 * GB) return "busy";
  return freePct < 20 ? "warm" : "calm";
}

function uptime(s: number): string {
  if (s >= 86400) return `${Math.floor(s / 86400)}d ${Math.floor((s % 86400) / 3600)}h`;
  if (s >= 3600) return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
  return `${Math.floor(s / 60)}m`;
}

/** CPU (filled) and memory (line) over the window, 0–100 on the y axis. */
function Trend({ samples }: { samples: HostSample[] }) {
  const W = 300;
  const H = 56;
  if (samples.length < 2) return <div className="mach-trend mach-trend-empty mono-meta">the trend fills in over the next minutes</div>;
  const end = samples[samples.length - 1]!.at;
  // The readings held, up to 15 minutes (a node that just started, or
  // just linked, has fewer): drawn across the whole width.
  const span = Math.max(60, end - samples[0]!.at);
  const x = (at: number) => W - ((end - at) / span) * W;
  const y = (pct: number) => H - (Math.min(100, Math.max(0, pct)) / 100) * H;
  const cpu = samples.map((s) => `${x(s.at).toFixed(1)},${y(s.cpu).toFixed(1)}`);
  const area = `M${x(samples[0]!.at).toFixed(1)},${H} L${cpu.join(" L")} L${W},${H} Z`;
  const mem = samples.map((s) => `${x(s.at).toFixed(1)},${y(s.mem_total ? (100 * s.mem_used) / s.mem_total : 0).toFixed(1)}`).join(" ");
  return (
    <div className="mach-trend-box">
      <svg className="mach-trend" viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" role="img" aria-label={`CPU and memory over the last ${Math.round(span / 60)} minutes`}>
        <line className="mach-mid" x1="0" x2={W} y1={y(50)} y2={y(50)} />
        <path className="mach-cpu" d={area} />
        <polyline className="mach-mem" points={mem} />
      </svg>
      <span className="mono-meta mach-span">last {Math.round(span / 60)} min</span>
    </div>
  );
}

/** The groups of calls a node answers, in the console's words. */
const GROUP_WORD: Record<string, string> = {
  sessions: "transcripts",
  agents: "agents",
  mail: "mail",
  repos: "repos",
  projects: "projects",
  blobs: "files",
  search: "search",
  plugins: "plugins",
  host: "machine",
  trust: "certificates",
};

/** What other nodes ask this one for (Proposal 2026-12-L §5). */
function Answers({ n }: { n: MeshHostNode }) {
  if (!n.serves) {
    if (!n.version || n.link_up === false) return null;
    return (
      <p className="mach-answers mono-meta">
        {n.node} runs v{n.version}, which doesn't say what it answers. Other nodes ask it for everything, and stop asking for what it can't give.
      </p>
    );
  }
  const words = n.serves.map((g) => GROUP_WORD[g] ?? g);
  return (
    <p className="mach-answers mono-meta" title="What other nodes ask this one for. A node that doesn't answer something isn't asked for it.">
      <span className="mach-answers-label">Answers</span> {words.join(" · ")}
      {!runsAgents(n) && ". Runs no agents."}
      {runsAgents(n) && !n.serves.includes("search") && ` · ${n.node} doesn't answer search.`}
    </p>
  );
}

/** Whether agents can run there: not on an organization's project home. A
 *  node from before v0.68 doesn't say, and runs them. */
const runsAgents = (n: MeshHostNode) => !n.serves || n.serves.includes("agents");

function Machine({ n, every, onSignIn }: { n: MeshHostNode; every: number; onSignIn: (harness: string) => void }) {
  const last = n.samples[n.samples.length - 1];
  const disks = last?.disks ?? [];
  const low = disks.filter((d) => diskLevel(d) === "busy");
  const stale = last ? Date.now() / 1000 - last.at > every * 4 : false;
  const name = (
    <div className="mach-head">
      <span className="mach-name mono">{n.node}</span>
      {n.self && <span className="chip">this node</span>}
      {n.link_up === false && <span className="chip chip-error" title="No link to this node now">no link</span>}
      {last?.trouble && (
        <span className="chip chip-error" title={`${last.trouble.said}\nfor ${relTime(last.trouble.since)}`}>
          can't save
        </span>
      )}
      {last?.database?.tight && (
        <span className="chip chip-error" title={`The database is ${fmtBytes(last.database.size)}, and its disk has ${fmtBytes(last.database.free)} free. A backup makes a copy of it there.`}>
          no room for a backup
        </span>
      )}
      {low.length > 0 && (
        <span className="chip chip-error" title={low.map((d) => `${d.mount}: ${fmtBytes(d.free)} free`).join("\n")}>
          disk low
        </span>
      )}
      <span className="spacer" />
      {last && <span className="mono-meta" title="when this reading was taken">{stale ? `last reading ${relTime(last.at)} ago` : `${relTime(last.at)} ago`}</span>}
    </div>
  );
  const signin = runsAgents(n) && n.signin?.length ? (
    <div className="mach-signin">
      <SignInRows node={n.node} self={n.self} list={n.signin} onSignIn={onSignIn} />
    </div>
  ) : null;
  const notices = n.link_up !== false && runsAgents(n) ? <MachineNoticeRows node={n.node} /> : null;
  if (!last) {
    return (
      <section className="mach mach-none">
        {name}
        {signin}
        {notices}
        <Answers n={n} />
        <p className="mach-note">
          {older(n.version)
            ? `This node runs v${n.version}. Nodes send machine stats from v0.63.0; to see this one, update it.`
            : n.link_up === false
              ? "No readings: there is no link to this node."
              : "No readings yet. The first arrives within about 20 seconds."}
        </p>
      </section>
    );
  }
  const memPct = last.mem_total ? (100 * last.mem_used) / last.mem_total : 0;
  const swapPct = last.swap_total ? (100 * last.swap_used) / last.swap_total : 0;
  const lv = level(last.cpu);
  return (
    <section className={`mach mach-${lv}${stale ? " mach-stale" : ""}`}>
      {name}
      {signin}
      {notices}
      <Answers n={n} />
      <div className="mach-body">
        <div className="mach-cpu-now" title={`CPU across ${last.cores} cores`}>
          <span className="mach-big">{Math.round(last.cpu)}%</span>
          <span className="mono-meta">CPU · {last.cores} cores</span>
        </div>
        <Trend samples={n.samples} />
      </div>
      <dl className="mach-facts">
        <dt>Memory</dt>
        <dd>
          <span className="mach-bar" aria-hidden>
            <i className={`lv-${level(memPct)}`} style={{ width: `${memPct}%` }} />
          </span>
          {fmtBytes(last.mem_used)} of {fmtBytes(last.mem_total)}
        </dd>
        {last.swap_total > 0 && (
          <>
            <dt>Swap</dt>
            <dd>
              <span className="mach-bar" aria-hidden>
                <i className={`lv-${level(swapPct)}`} style={{ width: `${swapPct}%` }} />
              </span>
              {fmtBytes(last.swap_used)} of {fmtBytes(last.swap_total)}
            </dd>
          </>
        )}
        {last.load && (
          <>
            <dt>Load</dt>
            <dd title="1, 5 and 15 minute averages; above the core count, work is waiting for a core">
              <span>
                <span className={last.load[0] > last.cores ? "mach-over" : undefined}>{last.load[0].toFixed(2)}</span> · {last.load[1].toFixed(2)} · {last.load[2].toFixed(2)}
              </span>
            </dd>
          </>
        )}
        {disks.map((d) => {
          const usedPct = d.total ? (100 * (d.total - d.free)) / d.total : 0;
          return (
            <Fragment key={d.mount}>
              <dt title={`holds ${d.holds.join(", ")}`}>
                Disk <span className="mono">{d.mount}</span>
              </dt>
              <dd title={`holds ${d.holds.join(", ")}`}>
                <span className="mach-bar" aria-hidden>
                  <i className={`lv-${diskLevel(d)}`} style={{ width: `${usedPct}%` }} />
                </span>
                <span className={diskLevel(d) === "busy" ? "mach-over" : undefined}>{fmtBytes(d.free)} free</span>
                <span className="mono-meta"> of {fmtBytes(d.total)}</span>
              </dd>
            </Fragment>
          );
        })}
        {last.database && (
          <>
            <dt title="Aspen's own database on this machine">Database</dt>
            <dd title="A backup makes a copy of the database on the same disk.">
              {fmtBytes(last.database.size)} · <span className={last.database.tight ? "mach-over" : undefined}>{fmtBytes(last.database.free)} free on its disk</span>
            </dd>
          </>
        )}
        <dt>Busiest</dt>
        <dd className="mach-top">
          {last.top.length === 0
            ? <span className="mono-meta">nothing above 1%</span>
            : last.top.map((p) => (
                <span key={p.name} className="mach-prog" title={`${p.count} process${p.count === 1 ? "" : "es"} · ${fmtBytes(p.mem)} memory`}>
                  <span className="mono">{p.name}</span>
                  {p.count > 1 && <span className="mono-meta"> ×{p.count}</span>}
                  <span className="mach-prog-pct"> {Math.round(p.cpu)}%</span>
                </span>
              ))}
        </dd>
        <dt>Up</dt>
        <dd className="mono-meta">{uptime(last.uptime)}</dd>
      </dl>
    </section>
  );
}

export default function MeshMachines() {
  // While an update runs somewhere, its cell follows it.
  const [fast, setFast] = useState(false);
  const poll = usePoll(api.meshHosts, fast ? 2000 : 10000);
  const data = poll.data;
  const busy = data ? moving(data) : false;
  useEffect(() => setFast(busy), [busy]);
  const [params, setParams] = useSearchParams();
  const [dialog, setDialog] = useState<{ node: string; self: boolean; harness: string } | null>(null);
  // A notice's link (`?signin=<node>`) opens the sign-in for that node.
  const asked = params.get("signin");
  useEffect(() => {
    const n = asked ? data?.nodes.find((x) => x.node === asked) : undefined;
    if (!n || !runsAgents(n)) return;
    const st = n.signin?.find((s) => signInLevel(s) !== "ok") ?? n.signin?.[0];
    setDialog({ node: n.node, self: n.self, harness: st?.harness ?? "claude" });
    const next = new URLSearchParams(params);
    next.delete("signin");
    setParams(next, { replace: true });
  }, [asked, data, params, setParams]);
  if (!data) {
    return <div className="stage-body mach-wrap">{poll.error ? <div className="error-inline">machines: {String(poll.error)}</div> : <div className="mono-meta">reading the machines…</div>}</div>;
  }
  const nodes = [...data.nodes].sort((a, b) => (a.self === b.self ? a.node.localeCompare(b.node) : a.self ? -1 : 1));
  return (
    <div className="stage-body mach-wrap">
      <NeedsHome what="An administrator updates the organization's machines" />
      <ServicingPanel />
      <p className="page-lede">
        What the machine under each node is doing, from a reading every {data.every_secs} seconds. The trend covers up to the last 15 minutes: CPU is the fill, memory the line.
      </p>
      <div className="mach-grid">
        {nodes.map((n) => (
          <Machine key={n.node} n={n} every={data.every_secs} onSignIn={(harness) => setDialog({ node: n.node, self: n.self, harness })} />
        ))}
      </div>
      {data.runtimes && <RuntimeTable nodes={nodes} o={data.runtimes} onChange={poll.refresh} />}
      <ReplicasSection />
      {dialog && <SignInDialog node={dialog.node} self={dialog.self} harness={dialog.harness} onClose={() => { setDialog(null); void poll.refresh(); }} />}
    </div>
  );
}
