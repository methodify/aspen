// The mesh panel: membership, health, and the ceremony — shaped by where
// this node is in its life.
//
//   solo      no identity, no mesh: a mesh is optional; start one here
//             (become the root) or join one (enroll).
//   enrolled  identity, not yet certified: hand the enroll blob to the root
//             holder, paste the bundle that comes back.
//   root      in a mesh, root key here: add nodes (certify), remove them,
//             keep the root key safe.
//   member    in a mesh, no root key: see the mesh, know where certify
//             happens and get sent there, register peers by cert, leave.
//
// The API's authority stops at trust: the console SEES, INSPECTS, and
// AUTHORS changes into a proposal queue; a human runs `aspen mesh apply` in
// a shell on this node. Blobs are public material and travel between
// consoles as URL fragments (deep links).

import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import QRCode from "qrcode";
import { api, attachedIsLocal, downloadText, type AutostartInfo, type BlobInfo, type MeshInfo, type MeshPeer, type TlsStatus, type TrustOutcome } from "./api";
import { usePoll } from "./hooks";
import { useAppData } from "./App";
import { ErrorBar, relTime } from "./components";
import { safeDecode } from "./util";
import { FleetNotice, OpenTerms } from "./orgTerms";

type Stage = "solo" | "enrolled" | "root" | "member";

function stageOf(m: MeshInfo | null): Stage | null {
  if (!m) return null;
  if (m.in_mesh) return m.identity?.has_root ? "root" : "member";
  return m.identity ? "enrolled" : "solo";
}

export function Copy({ text, label = "copy", primary = false }: { text: string; label?: string; primary?: boolean }) {
  const [done, setDone] = useState(false);
  return (
    <button
      type="button"
      className={`btn ${primary ? "" : "ghost "}sm`}
      onClick={() => {
        void navigator.clipboard?.writeText(text).then(() => {
          setDone(true);
          window.setTimeout(() => setDone(false), 1200);
        });
      }}
    >
      {done ? "copied" : label}
    </button>
  );
}

/** A deep link that opens another console's panel prefilled. `base` is that
 *  console's address when known (a peer's dial URL tells us); otherwise the
 *  default console port, for the operator to adjust. The fragment never
 *  reaches any server. */
function deepLink(kind: "enroll" | "join" | "cert", blob: string, base?: string | null): string {
  return `${base ?? "http://127.0.0.1:7420"}/mesh#${kind}=${blob}`;
}

/** The install one-liner for the platform we're likely talking about. */
const INSTALL_SH = "curl -fsSL https://raw.githubusercontent.com/methodify/aspen/main/install.sh | sh";
const INSTALL_PS = "irm https://raw.githubusercontent.com/methodify/aspen/main/install.ps1 | iex";

function Step({ n, title, done, children }: { n: number; title: ReactNode; done?: boolean; children?: ReactNode }) {
  return (
    <div className="mesh-step">
      <span className={`mesh-step-n${done ? " done" : ""}`}>{done ? "✓" : n}</span>
      <div className="mesh-step-body">
        <div className="mesh-step-title">{title}</div>
        {children}
      </div>
    </div>
  );
}

function Orientation() {
  const [open, setOpen] = useState(false);
  return (
    <div className="mesh-section" style={{ borderTop: "none", paddingTop: 0 }}>
      <button className="btn ghost sm" style={{ alignSelf: "flex-start" }} onClick={() => setOpen((v) => !v)} aria-expanded={open}>
        how a mesh works {open ? "▴" : "▾"}
      </button>
      {open && (
        <div className="mesh-inspect" style={{ gap: 8 }}>
          <div><b>A mesh</b> is the set of machines one console can see and drive. One machine works on its own; you need a mesh only when you have two or more.</div>
          <div><b>The root key</b> is one file (<code>root.key</code>) on the machine where you created the mesh. It signs every node into the mesh. Back it up, and never copy it to a machine that does not certify nodes.</div>
          <div><b>A node identity</b> is a keypair each machine makes for itself. Its <b>enroll blob</b> is the public half — safe to paste anywhere.</div>
          <div><b>Certify</b> happens where the root key lives: an enroll blob goes in, a <b>join bundle</b> comes out (the new node's cert, plus how to reach the certifier). To finish, paste the bundle on the new node.</div>
          <div><b>The shell rule:</b> every step that touches keys runs from a shell on that machine (<code>aspen mesh apply</code>). The console queues the step, shows you what it will do, and hands blobs between consoles as links.</div>
        </div>
      )}
    </div>
  );
}


/** Tooltip for a peer's reach: every URL we may dial, best first, with
 *  what we know about each — proven, never tried, or failing and how
 *  long until it is tried again. */
function pathsTitle(p: MeshPeer): string {
  const lines: string[] = [];
  if (p.url) lines.push(`configured: ${p.url}`);
  const cs = p.candidates ?? [];
  if (cs.length === 0) {
    if (p.advertised?.dial_urls?.length) lines.push(`advertises: ${p.advertised.dial_urls.join(", ")}`);
    if (lines.length === 0) lines.push("no dial URL (relay or inbound only)");
    return lines.join("\n");
  }
  lines.push("paths, best first:");
  for (const c of cs) {
    const host = c.url.split("://")[1]?.split("/")[0] ?? c.url;
    if (c.last_ok && c.fails === 0) lines.push(`  ✓ ${host} — worked ${relTime(c.last_ok)} ago`);
    else if (c.fails === 0) lines.push(`  · ${host} — not tried yet`);
    else lines.push(`  ✗ ${host} — ${c.last_error ?? "failed"} (×${c.fails}${c.retry_in_secs > 0 ? `, retry in ${Math.round(c.retry_in_secs)}s` : ""})`);
  }
  return lines.join("\n");
}

/** "evacuate…": move every live session off `node` to a chosen peer
 *  (SERVICING.md). Two steps; the readout comes back through the roster. */
function EvacuateButton({ node, targets, agents }: { node: string; targets: string[]; agents: number }) {
  const [ask, setAsk] = useState(false);
  const [to, setTo] = useState(targets[0] ?? "");
  const [note, setNote] = useState<string | null>(null);
  if (targets.length === 0) return null;
  if (!ask) {
    return (
      <>
        {note && <span className="mono-meta">{note}</span>}
        <button className="btn ghost sm" onClick={() => setAsk(true)} title="move every running agent on this node to another node so you can service it; this node refuses new agents until then" disabled={agents === 0}>
          evacuate…
        </button>
      </>
    );
  }
  return (
    <>
      <span className="mono-meta">move {node}'s agents to</span>
      <select value={to} onChange={(e) => setTo(e.target.value)}>
        {targets.map((t) => (
          <option key={t} value={t}>{t}</option>
        ))}
      </select>
      <button
        className="btn danger sm"
        onClick={() => {
          setAsk(false);
          api.evacuate(node, to).then(() => setNote(`evacuating to ${to}`)).catch((e) => setNote(e instanceof Error ? e.message : "failed"));
        }}
      >
        evacuate
      </button>
      <button className="btn ghost sm" onClick={() => setAsk(false)}>cancel</button>
    </>
  );
}

/** Auto-start at login (PROPOSALS-2026-09-C.md §3), per node: a chip and
 *  a toggle. Enabling on a node with a supervisor restarts its daemon
 *  under it, so the chip says so before the click. */
/** Whether a node starts when its person signs in, and the switch. */
export function useAutostart(node: string, self: boolean, enabled = true) {
  const [info, setInfo] = useState<AutostartInfo | null>(null);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const load = () => api.autostart(self ? undefined : node).then(setInfo).catch(() => setInfo(null));
  useEffect(() => {
    if (!enabled) return setInfo(null);
    void load();
    const t = window.setInterval(load, 15000);
    return () => window.clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [node, self, enabled]);
  const supervised = info?.kind === "systemd" || info?.kind === "launchd";
  const toggle = async () => {
    if (!info) return;
    setBusy(true);
    setNote(null);
    try {
      await api.setAutostart(!info.enabled, self ? undefined : node);
      setNote(info.enabled ? "removing…" : supervised ? "installing; the daemon restarts under it…" : "installing…");
      window.setTimeout(() => void load().then(() => setNote(null)), 4000);
    } catch (e) {
      setNote(e instanceof Error ? e.message : "failed");
    } finally {
      setBusy(false);
    }
  };
  return { info, busy, note, supervised, toggle };
}

export function AutostartChip({ node, self }: { node: string; self: boolean }) {
  const { info, busy, note, supervised, toggle } = useAutostart(node, self);
  if (!info) return null;
  if (!info.supported) return <span className="mono-meta" title="no user-level auto-start mechanism on that platform (on WSL: enable systemd in /etc/wsl.conf)">no autostart</span>;
  const how = info.kind === "systemd" ? "systemd --user unit" : info.kind === "launchd" ? "LaunchAgent" : info.kind === "schtasks" ? "Scheduled Task at logon" : "installed";
  return (
    <span className="mesh-autostart" style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
      <span
        className="chip mono"
        style={info.enabled ? { color: "var(--sig-normal)", borderColor: "var(--sig-normal)" } : undefined}
        title={
          info.enabled
            ? `starts at login as the user — ${how}${info.unit ? ` ${info.unit}` : ""}${info.path ? ` (${info.path})` : ""}${info.supervised ? "; the running daemon is under it" : supervised ? "; the running daemon was started by hand (to run it under the unit, run aspen restart)" : ""}`
            : `not started at login; enable installs a ${how} for the user (never a system service)${supervised ? " and restarts the daemon under it; its agents start again" : ""}`
        }
      >
        autostart {info.enabled ? "on" : "off"}
      </span>
      <button className="btn ghost sm" disabled={busy} onClick={() => void toggle()} title={info.enabled ? "remove the unit; nothing running stops" : supervised ? "install the unit and restart the daemon under it; agents start again" : "install the logon task"}>
        {busy ? "…" : info.enabled ? "disable" : "enable"}
      </button>
      {note && <span className="mono-meta">{note}</span>}
    </span>
  );
}

/** The mesh certificate authority (TLS.md): what the root minted, what
 *  this node serves, and whether the computer this console is on trusts
 *  it — with the trust action when that computer is the node's own. */
/** Whether a report holds what only accepted terms add to it. */
const reportsActivity = (r: unknown) => typeof r === "object" && r !== null && "started_at" in r;

/** Organizations this node joined with `aspen login` (proposals 2026-12-K):
 * when its certificate there ends, and whether the controller asks for a
 * sign-in. */
function OrgRows({ mesh, node, onDone }: { mesh: MeshInfo; node: string; onDone: () => unknown }) {
  const orgs = (mesh.meshes ?? []).filter((m) => m.controller);
  if (orgs.length === 0) return null;
  const day = (ts: number | null | undefined) => (ts ? new Date(ts * 1000).toISOString().slice(0, 10) : "?");
  const gate = { color: "var(--sig-gate)", borderColor: "var(--sig-gate)" };
  return (
    <>
      {orgs.map((m) => {
        const c = m.controller!;
        return (
          <div key={m.mesh} className="mesh-row" style={{ flexWrap: "wrap" }}>
            <span className="mono" style={{ color: "var(--text-hi)" }}>{c.name || m.mesh}</span>
            <span className="chip mono" title={`${node} joined with aspen login. Its peers there may do what their roles allow.`}>organization</span>
            {c.dev && <span className="chip mono" style={gate} title="A development controller: it signs certificates with a development key. Use it only for testing.">development</span>}
            {c.needs_sign_in ? (
              <span className="chip mono" style={gate} title={c.needs_sign_in}>needs sign-in</span>
            ) : c.stopped ? (
              <span className="chip mono" style={gate} title={c.stopped}>
                {c.stopped_code === "removed" ? "removed" : c.stopped_code === "unknown_machine" ? "not in organization" : "person inactive"}
              </span>
            ) : (
              <span className="mono-meta">
                certificate until {day(c.until)}
                {c.renewed_at ? `, renewed ${relTime(c.renewed_at)} ago` : ""}
              </span>
            )}
            {c.stopped && !c.needs_sign_in && (
              <span className="micro" style={{ flexBasis: "100%", color: "var(--text-dim)" }}>
                {c.stopped} Until then, {node} doesn't renew its certificate there or connect to {c.name || m.mesh}'s relay.
              </span>
            )}
            {c.needs_sign_in && (
              <span className="micro" style={{ flexBasis: "100%", color: "var(--text-dim)" }}>
                To sign in again, run <code>aspen login {c.url}</code> on {node}. Work on {node} continues meanwhile.
              </span>
            )}
            {(m.terms?.open || c.terms_refused) && !c.stopped && (
              <>
                <span className="chip mono" style={gate}>terms to accept</span>
                <OpenTerms org={c.name || m.mesh} node={node} open={m.terms?.open ?? null} refused={c.terms_refused} />
              </>
            )}
            {(m.fleet || c.behind_refused) && !c.stopped && (
              <>
                <span className="chip mono" style={c.behind_refused || m.fleet?.urgent ? gate : undefined}>newer versions asked for</span>
                <FleetNotice org={c.name || m.mesh} node={node} notice={m.fleet ?? null} refused={c.behind_refused} onDone={onDone} />
              </>
            )}
            {m.terms?.accepted && (
              <details className="org-report">
                <summary>the terms you accepted {relTime(m.terms.accepted.at)} ago</summary>
                <ul>
                  {m.terms.accepted.words.map((w) => (
                    <li key={w}>{w}</li>
                  ))}
                </ul>
              </details>
            )}
            {m.report && (
              <details className="org-report">
                <summary>what {c.name || m.mesh}'s administrators can see</summary>
                <p>
                  {node} tells the organization which versions of Aspen and the agent runtimes it has, its operating system, and how its updates ended.{reportsActivity(m.report.report) ? " By the terms you accepted, also when Aspen started and how many agents run." : ""} This is the last report, exactly as sent {relTime(m.report.at)} ago:
                </p>
                <pre>{JSON.stringify(m.report.report, null, 2)}</pre>
              </details>
            )}
          </div>
        );
      })}
    </>
  );
}

function CertificateRow() {
  const [t, setT] = useState<TlsStatus | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [results, setResults] = useState<TrustOutcome[] | null>(null);
  const [open, setOpen] = useState(false);
  const [device, setDevice] = useState<Device>(() => guessDevice());
  const [qr, setQr] = useState<string | null>(null);
  const [check, setCheck] = useState<string | null>(null);
  const local = attachedIsLocal();
  const load = () => api.tls().then((v) => { setT(v); setErr(null); }).catch((e) => setErr(e instanceof Error ? e.message : String(e)));
  useEffect(() => {
    void load();
    const id = setInterval(() => void load(), 30_000);
    return () => clearInterval(id);
  }, []);
  const qrText = t?.ca?.urls ? (device === "ios" || device === "mac" ? t.ca.urls.mobileconfig : t.ca.urls.crt) : null;
  useEffect(() => {
    if (!qrText || !open) {
      setQr(null);
      return;
    }
    QRCode.toDataURL(qrText, { margin: 1, width: 168 }).then(setQr).catch(() => setQr(null));
  }, [qrText, open]);
  if (!t && !err) return null;
  const day = (ts: number | null | undefined) => (ts ? new Date(ts * 1000).toISOString().slice(0, 10) : "?");
  const ca = t?.ca ?? null;
  // Proof from this browser: the CA download is token-free, so a 200 over
  // https means reachable and trusted here — the same test the tunnel's
  // direct switch uses.
  async function verify() {
    const base = t?.ca?.urls?.crt;
    const port = t?.https_port;
    if (!base || !port) {
      setCheck("no https address advertised by this node");
      return;
    }
    const u = new URL(base);
    const url = `https://${u.hostname}:${port}/api/tls/root.crt`;
    setCheck("checking…");
    try {
      const ctl = new AbortController();
      const timer = window.setTimeout(() => ctl.abort(), 3000);
      const r = await fetch(url, { cache: "no-store", signal: ctl.signal });
      window.clearTimeout(timer);
      setCheck(r.ok ? "✓ this browser trusts the mesh certificate for this node" : `answered ${r.status}`);
    } catch {
      setCheck("✗ not reachable over https from here — the certificate is not trusted yet, or the name does not resolve on this network");
    }
  }
  const stores = t?.stores ?? [];
  const todo = stores.filter((s) => s.writable && !s.needs_terminal && s.installed !== true);
  const allIn = stores.length > 0 && stores.filter((s) => !s.needs_terminal).every((s) => s.installed === true);
  async function trust() {
    setBusy(true);
    setResults(null);
    try {
      const r = await api.tlsTrust();
      setResults(r.results);
      setT((prev) => (prev ? { ...prev, stores: r.stores } : prev));
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="mesh-row" style={{ flexWrap: "wrap", rowGap: 6 }}>
      <span className="mono" style={{ color: "var(--text-hi)" }}>certificate</span>
      {err && <span className="mono-meta" style={{ color: "var(--sig-gate)" }}>{err}</span>}
      {!ca && t && (
        <span className="mono-meta" title="the mesh root mints a certificate authority the first time a member asks for a certificate, or with `aspen tls ca` on the root">
          {t.root_here ? "none yet — minted on the first request, or `aspen tls ca` here" : "none known yet — arrives from the root's roster"}
        </span>
      )}
      {ca && (
        <>
          <span className="mono-meta" title={`sha256 ${ca.fingerprint}\nvalid until ${day(ca.not_after)}${ca.root_sig_ok === false ? "\nNOT signed by this mesh's root" : ""}`}>
            mesh CA ⌘ {ca.fingerprint.replace(/:/g, "").slice(0, 8).toLowerCase()} · until {day(ca.not_after)}
          </span>
          {t?.https_port ? (
            <span className="mono-meta" title={t.leaf ? `this node's certificate covers: ${t.leaf.names.join(", ")}\nvalid ${day(t.leaf.not_before)} → ${day(t.leaf.not_after)}${t.leaf.covers_current_names ? "" : "\n(renewal due: names changed)"}` : t?.last_error ?? "no certificate yet"}>
              {t.leaf?.serving ? `https on ${t.https_port}${t.separate_port ? "" : " (same port)"}` : `https on ${t.https_port}: no certificate yet`}
            </span>
          ) : (
            <span className="mono-meta" title="this node listens on loopback only; nothing to certify (aspen config listen 0.0.0.0:<port>)">https off (loopback only)</span>
          )}
          {local ? (
            <>
              {stores.map((s) => (
                <span key={s.id} className="chip mono" title={`${s.detail}${s.command ? `\n${s.command}` : ""}`} style={{ color: s.installed === true ? "var(--sig-idle)" : undefined }}>
                  {s.installed === true ? "✓" : s.installed === false ? "–" : "?"} {s.label.split(":")[0].split(" (")[0]}
                </span>
              ))}
              {todo.length > 0 && (
                <button className="btn sm" disabled={busy} onClick={() => void trust()} title={`put the mesh CA into this computer's trust stores, behind each platform's own prompt:\n${todo.map((s) => `• ${s.label}`).join("\n")}`}>
                  {busy ? "…" : "trust on this computer"}
                </button>
              )}
              {allIn && <span className="mono-meta">trusted on this computer</span>}
            </>
          ) : (
            <span className="mono-meta" title="this console is attached from another computer (or through a relay): trust the mesh CA on the computer whose browser this is — `aspen tls trust` where a node runs, or download it and install it by hand">
              trust it on this computer with `aspen tls trust`, or download ↓
            </span>
          )}
          <button className="btn ghost sm" onClick={() => downloadText(`aspen-mesh-${ca.mesh}.crt`, ca.pem)} title="the mesh CA as a .crt file — for a phone, or a store handled by hand">download CA</button>
          <Copy text={ca.pem} label="copy PEM" />
          <button className="btn ghost sm" onClick={() => setOpen((o) => !o)} title="trust it on a phone or a computer with no node: a profile, a QR, the steps">{open ? "hide" : "on this device / a phone"}</button>
          <button className="btn ghost sm" onClick={() => void verify()} title="fetch the CA over https from this browser: works only once this browser trusts it">check</button>
          {check && <span className="mono-meta" style={{ flexBasis: "100%" }}>{check}</span>}
        </>
      )}
      {results && (
        <span className="mono-meta" style={{ flexBasis: "100%" }}>
          {results.map((r) => `${r.ok ? "✓" : "✗"} ${r.id}: ${r.detail}`).join(" · ")}
        </span>
      )}
      {open && ca && (
        <div className="mesh-row" style={{ flexBasis: "100%", alignItems: "flex-start", gap: 14 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 6, flex: 1, minWidth: 260 }}>
            <div className="mesh-row">
              <span className="mono-meta">device</span>
              {(["ios", "android", "mac", "windows", "linux"] as Device[]).map((d) => (
                <button key={d} className={`btn sm ${device === d ? "" : "ghost"}`} onClick={() => setDevice(d)}>{DEVICE_LABEL[d]}</button>
              ))}
            </div>
            <div className="mesh-row">
              {(device === "ios" || device === "mac") && ca.urls && (
                <a className="btn sm" href={ca.urls.mobileconfig} title="an Apple configuration profile carrying the CA: opens into Settings (iPhone) or System Settings → Profiles (Mac)">install profile</a>
              )}
              <button className="btn ghost sm" onClick={() => downloadText(`aspen-mesh-${ca.mesh}.crt`, ca.pem)}>download .crt</button>
              {ca.urls && <Copy text={device === "ios" || device === "mac" ? ca.urls.mobileconfig : ca.urls.crt} label="copy link" />}
            </div>
            <span className="micro" style={{ color: "var(--text-dim)", lineHeight: 1.6 }}>{DEVICE_STEPS[device](ca.mesh)}</span>
            {device !== "ios" && device !== "android" && (
              <code className="micro" style={{ whiteSpace: "pre-wrap", lineHeight: 1.6 }}>{DEVICE_CMD[device](ca.mesh)}</code>
            )}
          </div>
          {qr && (
            <div style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 4 }}>
              <img src={qr} alt="QR: the mesh CA download" width={168} height={168} style={{ background: "#fff", padding: 4 }} />
              <span className="micro" style={{ color: "var(--text-dim)" }}>scan on the phone (plain http, same network)</span>
            </div>
          )}
          {!ca.urls && <span className="micro" style={{ color: "var(--text-dim)" }}>no QR: this node advertises no address (loopback only).</span>}
        </div>
      )}
      {open && ca && stores.some((s) => s.needs_terminal && s.installed !== true) && (
        <div className="micro" style={{ flexBasis: "100%", color: "var(--text-dim)", display: "flex", flexDirection: "column", gap: 6, lineHeight: 1.6 }}>
          <span><b>On this node's computer, by hand:</b></span>
          {stores.filter((s) => s.needs_terminal && s.installed !== true).map((s) => (
            <span key={s.id}><b>{s.label}:</b> {s.detail}{s.command ? <> <code>{s.command}</code></> : null}</span>
          ))}
        </div>
      )}
    </div>
  );
}

type Device = "ios" | "android" | "mac" | "windows" | "linux";
const DEVICE_LABEL: Record<Device, string> = { ios: "iPhone / iPad", android: "Android", mac: "Mac", windows: "Windows", linux: "Linux" };
function guessDevice(): Device {
  const ua = navigator.userAgent;
  if (/iPhone|iPad|iPod/.test(ua)) return "ios";
  if (/Android/.test(ua)) return "android";
  if (/Mac OS X/.test(ua)) return "mac";
  if (/Windows/.test(ua)) return "windows";
  return "linux";
}
const DEVICE_STEPS: Record<Device, (mesh: string) => string> = {
  ios: (m) => `Open the profile in Safari → Settings shows "Profile Downloaded" → Install. Then Settings → General → About → Certificate Trust Settings → enable full trust for "Aspen mesh ${m} CA". The full-trust switch cannot be skipped without MDM.`,
  android: () => "Download the .crt → Settings → Security → Encryption & credentials → Install a certificate → CA certificate → pick the file. Chrome honors it.",
  mac: (m) => `Either install the profile (System Settings → Privacy & Security → Profiles) and set trust in Keychain Access, or run the command below; a Mac that runs a node can do 'aspen tls trust' instead. "Aspen mesh ${m}" then shows under login keychain → Certificates.`,
  windows: () => "Double-click the .crt → Install Certificate → Current User → place it in Trusted Root Certification Authorities, or run the command below. A machine that runs a node can do 'aspen tls trust' instead.",
  linux: () => "Chrome reads the NSS database, Firefox its profile; run the commands below (libnss3-tools / nss-tools). A machine that runs a node can do 'aspen tls trust' instead.",
};
const DEVICE_CMD: Record<Device, (mesh: string) => string> = {
  ios: () => "",
  android: () => "",
  mac: (m) => `security add-trusted-cert -r trustRoot -k ~/Library/Keychains/login.keychain-db aspen-mesh-${m}.crt`,
  windows: (m) => `certutil -addstore -user Root aspen-mesh-${m}.crt`,
  linux: (m) => `certutil -d sql:$HOME/.pki/nssdb -A -t "C,," -n "Aspen mesh ${m}" -i aspen-mesh-${m}.crt
sudo cp aspen-mesh-${m}.crt /usr/local/share/ca-certificates/ && sudo update-ca-certificates`,
};

/** Agents still running on a node this one has no link to: they run under
 *  their hosts (PROPOSALS-2026-12-A §H-3), as of that node's last roster. */
function NoNodeChip({ names }: { names: string[] }) {
  const n = names.length;
  const list = names.map((a) => `@${a.split("@").slice(0, 2).join("@")}`).join(", ");
  return (
    <span
      className="chip mono"
      style={{ color: "var(--sig-normal)" }}
      title={`As of the last word from that node, ${n === 1 ? "this agent was" : "these agents were"} running under ${n === 1 ? "its host" : "their hosts"}: ${list}. ${n === 1 ? "It keeps" : "They keep"} working until ${n === 1 ? "it needs" : "they need"} the node (a permission prompt, an aspen tool, or a bus message), then ${n === 1 ? "waits" : "wait"}. When the node starts again, it takes them back.`}
    >
      {n} running without a node
    </span>
  );
}

function PeerRow({ p, selfVersion, onRemove, evacuateTargets }: { p: MeshPeer; selfVersion?: string; onRemove?: () => void; evacuateTargets?: string[] }) {
  const h = p.health;
  const skew = h?.version && selfVersion && h.version !== selfVersion;
  const [confirm, setConfirm] = useState(false);
  return (
    <div className="mesh-peer">
      <span className={`dot ${p.link_up ? "dot-idle" : "dot-down"}`} aria-hidden />
      <span className="mono" style={{ color: "var(--text-hi)", minWidth: 120 }}>{p.node}</span>
      {p.has_root && <span className="chip mono" title="this node holds the mesh's root key; certify new nodes there">root key</span>}
      <span className="mono-meta">
        {p.link_up
          ? `linked${h?.last_up ? ` ${relTime(h.last_up)}` : ""}`
          : h?.last_down
            ? `down since ${relTime(h.last_down)} ago`
            : "not linked"}
      </span>
      <span className="mono-meta" title={pathsTitle(p)}>
        {p.link_up
          ? p.link_kind === "direct"
            ? "direct"
            : p.link_kind?.startsWith("relay:")
              ? `via relay ${p.link_kind.slice(6).split("://")[1]?.split("/")[0] ?? ""}`
              : "linked"
          : p.url || p.advertised?.dial_urls?.length
            ? "not linked"
            : "no dial URL (relay or inbound only)"}
      </span>
      {(p.candidates?.length ?? 0) > 1 && (
        <span className="mono-meta" title={pathsTitle(p)}>
          {p.candidates!.length} paths{p.candidates!.some((c) => c.retry_in_secs > 0) ? ` · ${p.candidates!.filter((c) => c.retry_in_secs > 0).length} waiting to retry` : ""}
        </span>
      )}
      <span className="mono-meta">{p.agents} agent{p.agents === 1 ? "" : "s"}</span>
      {!p.link_up && (p.no_node?.length ?? 0) > 0 && <NoNodeChip names={p.no_node!} />}
      {p.fingerprint && <span className="mono-meta" title="cert key fingerprint">⌘ {p.fingerprint}</span>}
      {h?.version && (
        <span className="mono-meta" style={{ color: skew ? "var(--sig-normal)" : undefined }} title={h.sha ?? undefined}>
          v{h.version}{skew ? " (skew)" : ""}
        </span>
      )}
      {p.console_url && (
        <a className="mono-meta" href={p.console_url} target="_blank" rel="noreferrer" title="that node's console (a guess from its dial URL)">
          console ↗
        </a>
      )}
      {(p.advertised?.https_urls?.length ?? 0) > 0 && (
        <a className="chip mono" href={p.advertised!.https_urls![0]} target="_blank" rel="noreferrer" title={`serves https with a certificate from the mesh root (TLS.md); a browser that trusts the mesh CA can open it directly:\n${p.advertised!.https_urls!.join("\n")}`}>
          https ↗
        </a>
      )}
      {h?.service_state && h.service_state !== "ready" && (
        <span className="chip mono" title={h.service_detail ?? undefined} style={{ color: "var(--sig-normal)" }}>
          {h.service_state}{h.service_detail ? ` · ${h.service_detail}` : ""}
        </span>
      )}
      <span style={{ flex: 1 }} />
      {p.link_up && <AutostartChip node={p.node} self={false} />}
      {p.link_up && evacuateTargets && <EvacuateButton node={p.node} targets={evacuateTargets.filter((t) => t !== p.node)} agents={p.agents} />}
      {h?.last_error && !p.link_up && (
        <span className="mono-meta" style={{ color: "var(--sig-gate)" }} title={h.last_error}>
          {h.last_error.length > 90 ? `${h.last_error.slice(0, 90)}…` : h.last_error}
          {h.last_error_at ? ` · ${relTime(h.last_error_at)} ago` : ""}
        </span>
      )}
      {onRemove &&
        (confirm ? (
          <>
            <span className="mono-meta">remove {p.node} from this node's peers?</span>
            <button className="btn danger sm" onClick={() => { setConfirm(false); onRemove(); }}>queue remove</button>
            <button className="btn ghost sm" onClick={() => setConfirm(false)}>cancel</button>
          </>
        ) : (
          <button className="btn ghost sm" onClick={() => setConfirm(true)} title="stop connecting to this node from here. Its cert stays valid; to cut it off everywhere, remove it on every node that lists it.">
            remove…
          </button>
        ))}
    </div>
  );
}

/** "replicate to": this node's transcripts stream to the chosen peer
 *  (REPLICATION.md); off by default. */
function ReplicatePicker({ peers }: { peers: MeshPeer[] }) {
  const [to, setTo] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  useEffect(() => {
    api.settings().then((s) => setTo(s.replication?.to ?? "")).catch(() => setTo(""));
  }, []);
  if (to === null) return null;
  return (
    <label className="mono-meta" title="stream this node's session transcripts to a peer as they grow, so they stay readable (and movable) when this node is down. Off by default." style={{ display: "inline-flex", gap: 6, alignItems: "center" }}>
      replicate to
      <select
        value={to}
        onChange={(e) => {
          const v = e.target.value;
          setTo(v);
          api
            .saveSettings({ replication: { to: v || null } })
            .then(() => setNote(v ? `streaming to ${v}` : "off"))
            .catch((e) => setNote(e instanceof Error ? e.message : String(e)));
        }}
      >
        <option value="">off</option>
        {peers.map((p) => (
          <option key={p.node} value={p.node}>
            {p.node}
          </option>
        ))}
      </select>
      {note && <span className="mono-meta">{note}</span>}
    </label>
  );
}

/** "memory sync": converge project memory with peers that also have it on
 *  (MEMORY.md); off by default. */
function MemorySyncToggle() {
  const [on, setOn] = useState<boolean | null>(null);
  useEffect(() => {
    api.settings().then((s) => setOn(s.memory?.sync ?? false)).catch(() => setOn(false));
  }, []);
  if (on === null) return null;
  return (
    <label className="mono-meta" title="keep this node's project memory (per repo) in sync with peers that have the same repo and also have this on; conflicts show in Now" style={{ display: "inline-flex", gap: 4, alignItems: "center" }}>
      <input
        type="checkbox"
        checked={on}
        onChange={(e) => {
          const v = e.target.checked;
          setOn(v);
          api.saveSettings({ memory: { sync: v } }).catch(() => setOn(!v));
        }}
      />
      memory sync
    </label>
  );
}

export function MeshPanel() {
  const poll = usePoll<MeshInfo>(api.mesh, 5000);
  const mesh = poll.data;
  const stage = stageOf(mesh);
  const location = useLocation();
  const nav = useNavigate();
  const [open, setOpen] = useState<boolean | null>(null);
  const [blob, setBlob] = useState("");
  const [info, setInfo] = useState<BlobInfo | null>(null);
  const [inspectErr, setInspectErr] = useState<string | null>(null);
  const { node: nodeInfo } = useAppData();
  // The dial URL other machines use for THIS node: its hostname (never
  // "localhost" — that is only where the browser is), on the port it
  // listens on. The operator swaps in a LAN IP or tailnet name if needed.
  const [url, setUrl] = useState("");
  const [urlTouched, setUrlTouched] = useState(false);
  useEffect(() => {
    if (urlTouched || !nodeInfo) return;
    const port = nodeInfo.listen?.split(":").pop() || window.location.port || "7420";
    const browserHost = window.location.hostname;
    const host =
      browserHost && browserHost !== "localhost" && browserHost !== "127.0.0.1" && browserHost !== "[::1]"
        ? browserHost
        : nodeInfo.hostname || browserHost || "this-host";
    setUrl(`ws://${host}:${port}/api/federation/ws`);
  }, [nodeInfo, urlTouched]);
  const setUrlByHand = (u: string) => {
    setUrlTouched(true);
    setUrl(u);
  };
  const reachability = nodeInfo?.loopback_only ? (
    <span className="mono-meta" style={{ color: "var(--sig-gate)" }}>
      ⚠ this node listens on {nodeInfo.listen ?? "127.0.0.1"} — loopback only, so no other machine can dial it. Before certifying, on this
      machine: <code>aspen config listen 0.0.0.0:{nodeInfo.listen?.split(":").pop() || "7420"}</code> then <code>aspen restart</code> (allow it
      through the firewall; the console URL then carries a token — <code>aspen status</code> prints it). Or leave the dial URL empty and have
      this node dial the new one instead.
    </span>
  ) : null;
  const [nodeName, setNodeName] = useState("");
  const [meshName, setMeshName] = useState("");
  const [relayUrl, setRelayUrl] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [advanced, setAdvanced] = useState(false);
  const [confirmLeave, setConfirmLeave] = useState(false);

  // First-timers (no mesh yet) see the guide open; established nodes see
  // a one-line summary until they ask.
  // The onboarding prose stays behind its disclosure (PROPOSALS-2026-09-L.md
  // §3): a node that is alone shows one line and "set up ▾", not three
  // columns of instructions, until asked.
  const isOpen = open ?? stage === "enrolled";

  // Deep link: #enroll=… / #join=… / #cert=… opens the panel prefilled.
  useEffect(() => {
    const m = /^#(enroll|join|cert)=(.+)$/.exec(location.hash);
    if (!m) return;
    setBlob(safeDecode(m[2]));
    setOpen(true);
    nav({ pathname: location.pathname, search: location.search, hash: "" }, { replace: true });
  }, [location.hash, location.pathname, location.search, nav]);

  // Inspect whatever is pasted.
  useEffect(() => {
    const b = blob.trim();
    if (!b) {
      setInfo(null);
      setInspectErr(null);
      return;
    }
    let live = true;
    api
      .meshInspect(b)
      .then((i) => live && (setInfo(i), setInspectErr(null)))
      .catch((e) => live && (setInfo(null), setInspectErr(e instanceof Error ? e.message : "not a recognized blob")));
    return () => {
      live = false;
    };
  }, [blob]);

  const pending = mesh?.pending;
  const proposals = pending?.proposals ?? [];
  const outcomes = useMemo(() => [...(pending?.outcomes ?? [])].reverse(), [pending]);
  const queued = (kind: string) => proposals.some((p) => p.kind === kind);

  async function propose(kind: string, args: Record<string, unknown>) {
    setErr(null);
    try {
      await api.meshPropose(kind, args);
      setBlob("");
      setInfo(null);
      await poll.refresh();
    } catch (e) {
      setErr(e instanceof Error ? e.message : "could not queue");
    }
  }

  const me = mesh?.identity;
  const peers = mesh?.peers ?? [];
  const rootPeer = peers.find((p) => p.has_root);
  const linked = peers.filter((p) => p.link_up).length;
  const summary = mesh
    ? stage === "root" || stage === "member"
      ? `mesh ${mesh.mesh} · node ${mesh.node} · ${linked}/${peers.length} peer${peers.length === 1 ? "" : "s"} linked${mesh.relay?.url ? ` · relay ${mesh.relay.connected_at ? "connected" : "down"}` : ""}${stage === "root" ? " · root key here" : rootPeer ? ` · root key on ${rootPeer.node}` : ""}`
      : stage === "enrolled"
        ? `not in a mesh yet — identity '${me?.node}' enrolled, waiting for its join bundle`
        : "not in a mesh — this machine on its own"
    : "…";
  const applyHint = <span className="mono-meta">then, in a shell on this machine: <code>aspen mesh apply</code></span>;
  const lastCertify = outcomes.find((o) => o.kind === "certify" && o.ok && o.artifact);
  const lastCertified = lastCertify && /certified '([^']+)'/.exec(lastCertify.message)?.[1];

  return (
    <div className="strip mesh-panel">
      <div className="mesh-head">
        <span className="label">Mesh</span>
        <span className="mono">{summary}</span>
        {stage && <span className="chip mono" title="this node's role in the mesh">{stage === "solo" ? "solo" : stage === "enrolled" ? "enrolled" : stage === "root" ? "root node" : "member"}</span>}
        {proposals.length > 0 && (
          <span className="chip mono" style={{ color: "var(--sig-normal)" }}>
            {proposals.length} queued — run <code>aspen mesh apply</code>
          </span>
        )}
        <span style={{ flex: 1 }} />
        <button className="btn ghost sm" onClick={() => setOpen(!isOpen)} aria-expanded={isOpen}>
          {isOpen ? "less ▴" : stage === "root" || stage === "member" ? "members & add a node ▾" : "set up ▾"}
        </button>
      </div>

      {isOpen && mesh && (
        <div className="mesh-body">
          <ErrorBar error={err} />
          <Orientation />

          {/* ── solo: three ways forward ─────────────────────────────── */}
          {stage === "solo" && (
            <div className="mesh-choices">
              <div className="mesh-choice">
                <span className="label">Only this machine</span>
                <span className="micro" style={{ color: "var(--text-mid)" }}>
                  Nothing to set up. Every feature works on one machine, including agents, repos, messages, and history. To add a second machine, come back here.
                </span>
              </div>
              <div className="mesh-choice">
                <span className="label">Start a mesh here</span>
                <span className="micro" style={{ color: "var(--text-mid)" }}>
                  This machine becomes the <b>root</b>: the root key is created here, and every other machine gets certified from this console. Pick the machine you'll keep.
                </span>
                <input className="mono" value={meshName} onChange={(e) => setMeshName(e.target.value)} placeholder="mesh name, e.g. home" spellCheck={false} aria-label="mesh name" />
                <input className="mono" value={nodeName} onChange={(e) => setNodeName(e.target.value)} placeholder={`this node's name, e.g. ${mesh.node}`} spellCheck={false} aria-label="node name" />
                <div className="mesh-row">
                  <button className="btn primary sm" disabled={!meshName.trim() || queued("init")} onClick={() => void propose("init", { mesh: meshName.trim(), node: nodeName.trim() || mesh.node })}>
                    {queued("init") ? "queued" : "queue: start mesh"}
                  </button>
                  {queued("init") && applyHint}
                </div>
              </div>
              <div className="mesh-choice">
                <span className="label">Join an existing mesh</span>
                <span className="micro" style={{ color: "var(--text-mid)" }}>
                  Another machine already holds a root key. This one enrolls: it makes its identity and hands you an enroll blob to take to that machine's console.
                </span>
                <input className="mono" value={nodeName} onChange={(e) => setNodeName(e.target.value)} placeholder={`this node's name, e.g. ${mesh.node}`} spellCheck={false} aria-label="node name" />
                <span className="micro" style={{ color: "var(--text-dim)" }}>give each machine a different name. A Windows machine and its WSL share a hostname.</span>
                <div className="mesh-row">
                  <button className="btn primary sm" disabled={!nodeName.trim() || queued("enroll")} onClick={() => void propose("enroll", { node: nodeName.trim() })}>
                    {queued("enroll") ? "queued" : "queue: enroll"}
                  </button>
                  {queued("enroll") && applyHint}
                </div>
              </div>
            </div>
          )}

          {/* ── enrolled: the hand-off ───────────────────────────────── */}
          {stage === "enrolled" && me && (
            <div className="mesh-section">
              <Step n={1} title={<>identity <span className="mono">{me.node}</span> created (⌘ {me.fingerprint})</>} done />
              <Step n={2} title="give the enroll blob to the machine that holds the root key">
                <div className="mesh-row">
                  {me.enroll_blob && (
                    <>
                      <Copy text={me.enroll_blob} label="copy enroll blob" primary />
                      <Copy text={deepLink("enroll", me.enroll_blob)} label="copy link for its console" />
                      <Copy text={`aspen mesh certify ${me.enroll_blob}${url ? ` --url ${url}` : ""}`} label="copy certify command" />
                    </>
                  )}
                </div>
                <span className="micro" style={{ color: "var(--text-dim)" }}>
                  On that machine: open the link (or paste the blob into its Mesh panel), queue <b>certify</b>, run <code>aspen mesh apply</code> there. It answers with a <b>join bundle</b>.
                  The certify step asks how this node will dial that one — make sure that node listens beyond loopback (<code>aspen config listen 0.0.0.0:7420</code> there).
                </span>
              </Step>
              <Step n={3} title="paste the join bundle here">
                <textarea className="mono" value={blob} onChange={(e) => setBlob(e.target.value)} placeholder="aspen:bundle:…" rows={2} style={{ width: "100%" }} spellCheck={false} />
                {inspectErr && blob.trim() && <span className="mono-meta" style={{ color: "var(--sig-gate)" }}>{inspectErr}</span>}
                {info?.kind === "bundle" && (
                  <div className="mesh-row">
                    <span className="mono-meta">
                      bundle for <span className="mono">{info.node}</span> · mesh {info.mesh} · certified by {info.certifier}
                      {info.certifier_url ? ` · will dial ${info.certifier_url}` : " · no dial URL (that node must dial this one)"}
                    </span>
                    {info.warnings.map((w) => (
                      <span key={w} className="mono-meta" style={{ color: "var(--sig-gate)" }}>⚠ {w}</span>
                    ))}
                    <button className="btn primary sm" disabled={queued("join")} onClick={() => void propose("join", { blob: blob.trim() })}>
                      {queued("join") ? "queued" : "queue: join"}
                    </button>
                    {queued("join") && applyHint}
                  </div>
                )}
                {info && info.kind !== "bundle" && (
                  <span className="mono-meta" style={{ color: "var(--sig-normal)" }}>that's a {info.kind} blob — this step wants the join bundle the root node produced.</span>
                )}
              </Step>
              <div className="mesh-row" style={{ marginTop: 6 }}>
                <span className="micro" style={{ color: "var(--text-dim)" }}>To make this machine the root instead, name the mesh:</span>
                <input className="mono" value={meshName} onChange={(e) => setMeshName(e.target.value)} placeholder="mesh name" style={{ width: 160 }} spellCheck={false} />
                <button className="btn ghost sm" disabled={!meshName.trim() || queued("init")} onClick={() => void propose("init", { mesh: meshName.trim(), node: me.node })}>
                  {queued("init") ? "queued" : `start mesh here as ${me.node}`}
                </button>
              </div>
            </div>
          )}

          {/* ── in a mesh: members ───────────────────────────────────── */}
          {(stage === "root" || stage === "member") && me && (
            <div className="mesh-section">
              <div className="mesh-row">
                <span className="mono" style={{ color: "var(--text-hi)" }}>this node · {me.node}</span>
                <span className="mono-meta" title="identity key fingerprint">⌘ {me.fingerprint}</span>
                {me.version && <span className="mono-meta">v{me.version} {me.sha}</span>}
                {me.has_root && <span className="chip mono" title="the mesh root key lives here">root key</span>}
                {me.advertised && me.advertised.dial_urls.length > 0 ? (
                  <span className="mono-meta" title={`peers may dial this node at: ${me.advertised.dial_urls.join(", ")}`}>
                    reachable at {me.advertised.dial_urls[0].split("://")[1]?.split("/")[0]}{me.advertised.dial_urls.length > 1 ? ` +${me.advertised.dial_urls.length - 1}` : ""}
                  </span>
                ) : (
                  <span className="mono-meta" title="this node listens on loopback only: peers reach it through a relay or when it dials them. aspen config listen 0.0.0.0:<port> to be dialable; aspen config advertise <url> for a tailnet name">
                    not dialable (loopback only)
                  </span>
                )}
                {(me.advertised?.https_urls?.length ?? 0) > 0 && (
                  <span className="chip mono" title={`this node serves https with a certificate from the mesh root:\n${me.advertised!.https_urls!.join("\n")}`}>https</span>
                )}
                {me.advertised?.hint === "wsl-nat" && (
                  <span className="chip mono" title="this node runs on WSL: its addresses are NAT-internal, so other machines (and the Windows side of this one) reach it only through a relay, a forwarded port, or `aspen config advertise <url>`">
                    wsl: relay or forwarded port only
                  </span>
                )}
                {me.advertised?.hint === "win-firewall-block" && (
                  <span className="chip mono" style={{ color: "var(--sig-gate)", borderColor: "var(--sig-gate)" }} title={`Windows Firewall has a Block rule for this program on the Public profile (the "allow this app" prompt writes one); the WSL adapter and most Wi-Fi are Public, so a WSL node or a LAN peer dialing this node times out. Fix in an elevated PowerShell: New-NetFirewallRule -DisplayName "Aspen node" -Direction Inbound -Protocol TCP -LocalPort <port> -Action Allow -Profile Any`}>
                    firewall blocks inbound (Public)
                  </span>
                )}
                <ReplicatePicker peers={peers} />
                <MemorySyncToggle />
                <AutostartChip node={me.node} self />
                <EvacuateButton node={me.node} targets={peers.filter((x) => x.link_up).map((x) => x.node)} agents={1} />
                <span style={{ flex: 1 }} />
                {me.cert_blob && <Copy text={me.cert_blob} label="copy my cert blob" />}
                {mesh.root_public && <Copy text={mesh.root_public} label="copy root public key" />}
              </div>
              <CertificateRow />
              <OrgRows mesh={mesh} node={me.node} onDone={poll.refresh} />
              {(mesh.meshes ?? []).length > 1
                ? (mesh.meshes ?? []).map((m) => (
                    <div key={m.mesh} className="mesh-group">
                      <div className="mesh-row mesh-group-head">
                        <span className="mono" style={{ color: "var(--text-hi)" }}>mesh {m.mesh}</span>
                        {m.primary && <span className="chip mono" title="the first mesh: boards, plugins, templates and memory sync live here">primary</span>}
                        <span className="chip mono" title="what peers of this mesh may do on this node: full = everything; observe = read only (aspen mesh policy)">{m.policy}</span>
                        {m.root_here && <span className="chip mono">root key</span>}
                        <span className="mono-meta">{m.peers.length} peer{m.peers.length === 1 ? "" : "s"}</span>
                      </div>
                      {peers.filter((p) => (p.mesh ?? mesh.mesh) === m.mesh).map((p) => (
                        <PeerRow key={p.node} p={p} selfVersion={me.version} onRemove={() => void propose("peers_remove", { node: p.node })} evacuateTargets={[me.node, ...peers.filter((x) => x.link_up).map((x) => x.node)]} />
                      ))}
                    </div>
                  ))
                : peers.map((p) => (
                    <PeerRow key={p.node} p={p} selfVersion={me.version} onRemove={() => void propose("peers_remove", { node: p.node })} evacuateTargets={[me.node, ...peers.filter((x) => x.link_up).map((x) => x.node)]} />
                  ))}
              {peers.length === 0 && <span className="mono-meta">no other nodes yet — add one below.</span>}
              {stage === "root" && me.root_key_path && (
                <span className="micro" style={{ color: "var(--text-dim)" }}>
                  root key: <code>{me.root_key_path}</code>. Back it up. If this file is lost, no new node can be certified in this mesh.
                </span>
              )}
            </div>
          )}

          {/* ── root: add a node, guided ─────────────────────────────── */}
          {stage === "root" && (
            <div className="mesh-section">
              <span className="label">Add a node</span>
              <Step n={1} title="on the new machine: install aspen and enroll it">
                <div className="mesh-row">
                  <Copy text={INSTALL_SH} label="copy install (linux/mac)" />
                  <Copy text={INSTALL_PS} label="copy install (windows)" />
                  <Copy text={`aspen mesh enroll --node <name>`} label="copy enroll command" />
                </div>
                <span className="micro" style={{ color: "var(--text-dim)" }}>
                  or open its console → Mesh → <i>Join an existing mesh</i>. Either way it hands you an <b>enroll blob</b> (or a link that opens this panel).
                </span>
              </Step>
              <Step n={2} title="paste its enroll blob here and certify">
                <textarea className="mono" value={blob} onChange={(e) => setBlob(e.target.value)} placeholder="aspen:enroll:…  (a cert blob also works here: it registers a peer without certifying)" rows={2} style={{ width: "100%" }} spellCheck={false} />
                {inspectErr && blob.trim() && <span className="mono-meta" style={{ color: "var(--sig-gate)" }}>{inspectErr}</span>}
                {reachability}
                {info && <InspectResult info={info} blob={blob} url={url} setUrl={setUrlByHand} stage={stage} queued={queued} propose={propose} applyHint={applyHint} />}
              </Step>
              <Step n={3} title="send the join bundle back to the new machine" done={!!lastCertify}>
                {lastCertify ? (
                  <div className="mesh-row">
                    <span className="mono-meta">bundle for <span className="mono">{lastCertified ?? "the new node"}</span> · {relTime(lastCertify.applied_at)} ago</span>
                    <Copy text={deepLink("join", lastCertify.artifact!)} label="copy link for its console" primary />
                    <Copy text={lastCertify.artifact!} label="copy bundle" />
                    <Copy text={`aspen mesh join ${lastCertify.artifact}`} label="copy join command" />
                  </div>
                ) : (
                  <span className="micro" style={{ color: "var(--text-dim)" }}>appears here once <code>aspen mesh apply</code> has run the certify.</span>
                )}
              </Step>
            </div>
          )}

          {/* ── member: where things happen ──────────────────────────── */}
          {stage === "member" && (
            <div className="mesh-section">
              <span className="label">Add a node</span>
              <span className="micro" style={{ color: "var(--text-mid)" }}>
                Certifying needs the root key, which is{" "}
                {rootPeer ? (
                  <>
                    on <span className="mono">{rootPeer.node}</span>
                    {rootPeer.console_url ? (
                      <>
                        {" "}— <a href={rootPeer.console_url + "/mesh"} target="_blank" rel="noreferrer">open its console ↗</a>
                      </>
                    ) : null}
                  </>
                ) : (
                  "on a node that isn't linked right now"
                )}
                . Enroll the new machine, then take its blob there. This node can still <i>register</i> a certified peer by its cert blob:
              </span>
              <textarea className="mono" value={blob} onChange={(e) => setBlob(e.target.value)} placeholder="aspen:cert:…  (or an enroll blob: it becomes a link to the root node's console)" rows={2} style={{ width: "100%" }} spellCheck={false} />
              {inspectErr && blob.trim() && <span className="mono-meta" style={{ color: "var(--sig-gate)" }}>{inspectErr}</span>}
              {info?.kind === "enroll" && (
                <div className="mesh-row">
                  <span className="mono-meta">an enroll blob for <span className="mono">{info.node}</span> — certify it on the root node:</span>
                  <Copy text={deepLink("enroll", blob.trim(), rootPeer?.console_url)} label={`copy link for ${rootPeer?.node ?? "the root node"}'s console`} primary />
                  {rootPeer?.console_url && (
                    <a className="btn sm" href={deepLink("enroll", blob.trim(), rootPeer.console_url)} target="_blank" rel="noreferrer">open there ↗</a>
                  )}
                </div>
              )}
              {info && info.kind !== "enroll" && <InspectResult info={info} blob={blob} url={url} setUrl={setUrlByHand} stage={stage} queued={queued} propose={propose} applyHint={applyHint} />}
            </div>
          )}

          {/* ── relays + advanced ────────────────────────────────────── */}
          {(stage === "root" || stage === "member") && (
            <div className="mesh-section">
              <div className="mesh-row">
                <span className="label" title="nodes with no direct connection reach each other through a relay, and messages for an offline node wait in one. Every node hosts one at /api/federation/relay">Relays</span>
                <span className="mono-meta">
                  {mesh.relay?.hosted_present?.length
                    ? `this node relays for ${mesh.relay.hosted_present.join(", ")}`
                    : "this node hosts a relay at /api/federation/relay"}
                  {mesh.relay?.hosted_waiting && Object.keys(mesh.relay.hosted_waiting).length > 0
                    ? ` · messages waiting for ${Object.entries(mesh.relay.hosted_waiting).map(([n, c]) => `${n} (${c})`).join(", ")}`
                    : ""}
                  {mesh.relay?.mailed ? ` · ${mesh.relay.mailed} message${mesh.relay.mailed === 1 ? "" : "s"} left at a relay for an offline node, not yet confirmed` : ""}
                </span>
                <span style={{ flex: 1 }} />
                <button className="btn ghost sm" onClick={() => setAdvanced((v) => !v)} aria-expanded={advanced}>advanced {advanced ? "▴" : "▾"}</button>
              </div>
              {(mesh.relay?.relays ?? []).map((r, i) => (
                <div key={r.url} className="mesh-peer">
                  <span className={`dot ${r.connected_at ? "dot-idle" : "dot-down"}`} aria-hidden />
                  <span className="mono" style={{ color: "var(--text-hi)" }}>{r.url}</span>
                  {i === 0 && (mesh.relay?.relays ?? []).length > 1 && (
                    <span className="chip mono" title="first in the list: a peer present on several relays is linked through this one, and messages for an offline node wait here (aspen mesh relay <url> --first)">preferred</span>
                  )}
                  <span className="mono-meta">{r.connected_at ? `connected ${relTime(r.connected_at)}` : "not connected"}</span>
                  {r.connected_at && (
                    <span className="mono-meta" title="other nodes registered at this relay right now">
                      {r.present && r.present.length > 0 ? `also here: ${r.present.join(", ")}` : "no other nodes here"}
                      {r.host ? ` · hosted by ${r.host}` : ""}
                    </span>
                  )}
                  {r.last_error && !r.connected_at && (
                    <span className="mono-meta" style={{ color: "var(--sig-gate)" }} title={r.last_error}>
                      {r.last_error.length > 80 ? `${r.last_error.slice(0, 80)}…` : r.last_error}
                    </span>
                  )}
                  <span style={{ flex: 1 }} />
                  {i > 0 && (
                    <button className="btn ghost sm" onClick={() => void propose("relay", { url: r.url, first: true })} title="make this the preferred relay (first in the list); applied by aspen mesh apply">queue prefer</button>
                  )}
                  <button className="btn ghost sm" onClick={() => void propose("relay", { url: r.url, remove: true })}>queue remove</button>
                </div>
              ))}
              {(mesh.relay?.discovered ?? []).map((r) => (
                <div key={`d:${r.url}`} className="mesh-peer">
                  <span className={`dot ${r.connected_at ? "dot-idle" : "dot-down"}`} aria-hidden />
                  <span className="mono" style={{ color: "var(--text-mid)" }}>{r.url}</span>
                  <span className="chip mono" title={`advertised by ${r.from}; used as a fallback path, not configured here`}>discovered from {r.from}</span>
                  <span className="mono-meta">{r.connected_at ? `connected ${relTime(r.connected_at)}` : "not connected"}</span>
                </div>
              ))}
              {(mesh.relay?.relays ?? []).length === 0 && stage === "member" && rootPeer?.url && (
                <span className="mono-meta" style={{ color: "var(--sig-normal)" }}>
                  no relay set. Nodes that only dial out can't reach each other, and no relay holds messages for this node while it is off. To fix it, add the root's relay: {rootPeer.url.replace("/api/federation/ws", "/api/federation/relay")}
                </span>
              )}
              <div className="mesh-row">
                <input
                  className="mono"
                  value={relayUrl}
                  onChange={(e) => setRelayUrl(e.target.value)}
                  placeholder={rootPeer?.url ? rootPeer.url.replace("/api/federation/ws", "/api/federation/relay") : "ws://<a reachable node>:7420/api/federation/relay, or wss://…/relay?mesh=NAME"}
                  style={{ width: 420 }}
                  spellCheck={false}
                  aria-label="relay URL to add"
                />
                <button className="btn ghost sm" disabled={!relayUrl.trim()} onClick={() => { void propose("relay", { url: relayUrl.trim() }); setRelayUrl(""); }}>
                  queue add
                </button>
                {rootPeer?.url && !(mesh.relay?.relays ?? []).some((r) => r.url === rootPeer.url!.replace("/api/federation/ws", "/api/federation/relay")) && (
                  <button className="btn ghost sm" onClick={() => void propose("relay", { url: rootPeer.url!.replace("/api/federation/ws", "/api/federation/relay") })}>
                    queue add {rootPeer.node}'s relay
                  </button>
                )}
              </div>
              {advanced && (
                <div className="mesh-inspect">
                  {stage === "root" && (
                    <div className="mesh-row">
                      <span className="mono-meta">register a certified peer by its cert blob (without certifying): paste it in the box above.</span>
                    </div>
                  )}
                  <div className="mesh-row">
                    <span className="mono-meta">
                      {stage === "root"
                        ? "leave the mesh: this node holds the root key, so leaving ends the mesh and discards the key. No node can be certified into it again."
                        : "leave the mesh: drops membership and this node's cert; the keypair stays for a future enroll."}
                    </span>
                    <span style={{ flex: 1 }} />
                    {confirmLeave ? (
                      <>
                        <button className="btn danger sm" disabled={queued("leave")} onClick={() => { setConfirmLeave(false); void propose("leave", stage === "root" ? { discard_root: true } : {}); }}>
                          queue: leave{stage === "root" ? " and discard root key" : ""}
                        </button>
                        <button className="btn ghost sm" onClick={() => setConfirmLeave(false)}>cancel</button>
                      </>
                    ) : (
                      <button className="btn ghost sm" disabled={queued("leave")} onClick={() => setConfirmLeave(true)}>{queued("leave") ? "leave queued" : "leave…"}</button>
                    )}
                  </div>
                </div>
              )}
            </div>
          )}

          {/* ── queue + outcomes ─────────────────────────────────────── */}
          {proposals.length > 0 && (
            <div className="mesh-queue">
              <span className="label">Queued — run <code>aspen mesh apply</code> in a shell on this machine</span>
              {proposals.map((p) => (
                <div key={p.id} className="mesh-row">
                  <span className="chip mono">{p.kind}</span>
                  <span className="mono-meta">{describeProposal(p.kind, p.args)}</span>
                  <span className="mono-meta">{relTime(p.created_at)} ago</span>
                  <span style={{ flex: 1 }} />
                  <button className="btn ghost sm" onClick={() => void api.meshWithdraw(p.id).then(poll.refresh)}>withdraw</button>
                </div>
              ))}
            </div>
          )}
          {outcomes.length > 0 && (
            <div className="mesh-queue">
              <div className="mesh-row">
                <span className="label">Applied</span>
                <span style={{ flex: 1 }} />
                <button className="btn ghost sm" onClick={() => void api.meshClearOutcomes().then(poll.refresh)}>clear</button>
              </div>
              {outcomes.map((o) => (
                <div key={o.id} className="mesh-outcome">
                  <div className="mesh-row">
                    <span className="chip mono" style={{ color: o.ok ? "var(--live)" : "var(--sig-gate)" }}>{o.ok ? "✓" : "✗"} {o.kind}</span>
                    <span className="mono-meta" style={{ flex: 1, minWidth: 0 }}>{o.message}</span>
                    <span className="mono-meta">{relTime(o.applied_at)} ago</span>
                  </div>
                  {o.artifact && (
                    <div className="mesh-row">
                      <span className="mono-meta">
                        {o.kind === "enroll" ? "enroll blob → give to the root node:" : o.kind === "certify" ? "join bundle → give to the new node:" : o.kind === "init" ? "this node's cert blob:" : "artifact:"}
                      </span>
                      <Copy text={o.artifact} label="copy blob" />
                      {o.kind === "enroll" && <Copy text={deepLink("enroll", o.artifact, rootPeer?.console_url)} label="copy link for the root node's console" />}
                      {o.kind === "enroll" && <Copy text={`aspen mesh certify ${o.artifact}`} label="copy certify command" />}
                      {o.kind === "certify" && <Copy text={deepLink("join", o.artifact)} label="copy link for the new node's console" />}
                      {o.kind === "certify" && <Copy text={`aspen mesh join ${o.artifact}`} label="copy join command" />}
                    </div>
                  )}
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function describeProposal(kind: string, args: Record<string, unknown>): string {
  const s = (k: string) => String(args[k] ?? "");
  switch (kind) {
    case "init":
      return `create mesh '${s("mesh")}' here as node '${s("node")}' — mints the root key on this machine`;
    case "enroll":
      return `enroll this node as '${s("node")}'`;
    case "certify":
      return `certify ${s("blob").slice(0, 28)}…${args["url"] ? ` · it will dial ${s("url")}` : " · it must dial this node"}`;
    case "join":
      return `join with bundle ${s("blob").slice(0, 28)}…`;
    case "peers_add":
      return `register peer${args["url"] ? ` · dial ${s("url")}` : ""}`;
    case "peers_remove":
      return `forget peer '${s("node")}'`;
    case "relay":
      return args["url"] ? `${args["remove"] ? "remove" : args["first"] ? "prefer" : "add"} relay ${s("url")}` : "clear all relays";
    case "leave":
      return args["discard_root"] ? "LEAVE the mesh and discard the root key (ends the mesh)" : "leave the mesh";
    default:
      return kind;
  }
}

/** What a pasted blob is and the action it affords at this stage. */
function InspectResult({
  info,
  blob,
  url,
  setUrl,
  stage,
  queued,
  propose,
  applyHint,
}: {
  info: BlobInfo;
  blob: string;
  url: string;
  setUrl: (u: string) => void;
  stage: Stage;
  queued: (k: string) => boolean;
  propose: (kind: string, args: Record<string, unknown>) => Promise<void>;
  applyHint: ReactNode;
}) {
  return (
    <div className="mesh-inspect">
      <div className="mesh-row">
        <span className="chip mono">{info.kind}</span>
        <span className="mono" style={{ color: "var(--text-hi)" }}>{info.node}</span>
        <span className="mono-meta">⌘ {info.fingerprint}</span>
        {info.mesh && <span className="mono-meta">mesh {info.mesh}</span>}
        {info.certifier && (
          <span className="mono-meta">
            certified by {info.certifier} (⌘ {info.certifier_fingerprint}){info.certifier_url ? ` · dial ${info.certifier_url}` : " · no dial URL"}
            {info.relay ? ` · relay ${info.relay}` : ""}
          </span>
        )}
      </div>
      {info.warnings.map((w) => (
        <div key={w} className="mono-meta" style={{ color: "var(--sig-gate)" }}>⚠ {w}</div>
      ))}
      <div className="mesh-row">
        <span className="mono-meta">{info.next}</span>
        <span style={{ flex: 1 }} />
        {info.kind === "enroll" && stage === "root" && (
          <>
            <span className="mono-meta" title="an address the new machine can reach this one at: hostname, LAN IP, or tailnet name">{info.node} dials this node at</span>
            <input className="mono" value={url} onChange={(e) => setUrl(e.target.value)} style={{ width: 320 }} placeholder="empty: this node will dial it instead" title="how the new node will dial THIS node — never localhost; empty if this node will dial it instead" spellCheck={false} />
            <button className="btn primary sm" disabled={info.warnings.length > 0 || queued("certify")} onClick={() => void propose("certify", { blob: blob.trim(), url: url.trim() || null })}>
              {queued("certify") ? "queued" : "queue: certify"}
            </button>
          </>
        )}
        {info.kind === "bundle" && (stage === "root" || stage === "member") && (
          <span className="mono-meta" style={{ color: "var(--sig-normal)" }}>a join bundle is for the node that enrolled — paste it on that machine.</span>
        )}
        {info.kind === "cert" && (
          <>
            <input className="mono" value={url} onChange={(e) => setUrl(e.target.value)} style={{ width: 300 }} title="dial URL for this peer (leave empty if it dials this node)" spellCheck={false} />
            <button className="btn primary sm" disabled={info.warnings.length > 0 || queued("peers_add")} onClick={() => void propose("peers_add", { blob: blob.trim(), url: url.trim() || null })}>
              {queued("peers_add") ? "queued" : "queue: register peer"}
            </button>
          </>
        )}
      </div>
      {(queued("certify") || queued("peers_add")) && <div className="mesh-row">{applyHint}</div>}
    </div>
  );
}
