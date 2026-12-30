// The console as a mesh peer (docs/RELAY.md §11, PROPOSALS-B §10).
//
// When the browser cannot reach any node's HTTP API directly, it can
// still reach a relay. This module makes the console a member: its own
// ed25519 + x25519 keypair (kept in localStorage), a root-signed cert
// minted by `aspen mesh certify` from the enroll blob it prints, and the
// federation protocol itself — challenge/register with the relay, hello +
// nonce proof with one node, then sealed envelopes carrying `api_req`
// (an `http` op the node dispatches into its own router) and `sub`/`ev`
// for a session's live events. The relay reads nothing; the node grants a
// console observe + control, never spawn or trust.
//
// Wire formats mirror aspen-wire exactly: base64 fields, the
// `aspen-env-v1` signing bytes, XChaCha20-Poly1305 over the raw x25519
// shared secret, the `aspen-relay-challenge-v1` context.

import { ed25519, x25519 } from "@noble/curves/ed25519";
import { xchacha20poly1305 } from "@noble/ciphers/chacha";
import { scoped } from "./profiles";
import { safeDecode } from "./util";
import { rootId, verifyIssued, revoked, type OrgTrust, type Signed } from "./grove";

export interface NodeCert {
  mesh: string;
  node: string;
  ed_public: string;
  x_public: string;
  root_public: string;
  root_sig: string;
  /** Version 2 (PROPOSALS-2026-12-I Part 2 §5.4): the root-signed body. */
  v2?: { payload: string; issuer: string; sig: string } | null;
  /** An organization's certificate carries the statement of the issuer
   *  key that signed it. */
  issuer_statement?: Signed | null;
}

/** The parts of a version 2 body the console reads. */
export interface CertBody {
  kind: string;
  not_before: number;
  not_after: number;
  serial: string;
  person?: { id: string; name: string } | null;
}

export interface ConsoleIdentity {
  node: string;
  ed_secret: string;
  ed_public: string;
  x_secret: string;
  x_public: string;
  cert?: NodeCert | null;
  /** Certs learned from bundles/hellos, by node name (sealing targets). */
  known?: Record<string, NodeCert>;
  /** The relay from the join bundle, if any. */
  relay?: string | null;
  /** Set when an organization's controller issued the certificate
   *  (grove.ts): the trust material from its last bundle. */
  org?: OrgTrust | null;
}

export interface TunnelConfig {
  enabled: boolean;
  relay: string;
  node: string;
  /** Pick the node: the person's own first (an organization's console). */
  auto?: boolean;
  /** Someone attached to this node by name, so a pick takes it whoever's
   *  it is, for as long as it's on the relay. */
  chosen?: boolean;
}

const ID_KEY = "aspen.console.identity";
const CFG_KEY = "aspen.console.tunnel";
const PREFER_RELAY_KEY = "aspen.console.preferRelay";

interface DirectEntry {
  urls: string[];
  url: string | null;
  token: string | null;
  expires: number;
  nextProbe: number;
}

// ── base64 / bytes ──────────────────────────────────────────────────────

export function b64e(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s);
}
export function b64d(s: string): Uint8Array {
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}
/** How long an organization's console waits for its node to come back to the
 *  relay before it links to another. A restart takes less. */
const AWAY_FOR = 20_000;
/** A linked node sends a roster every 10 seconds. One that sent nothing for
 *  this long has no link to this console any more, whatever the relay says:
 *  it closes one after 45 seconds of silence, and can't tell the console. */
const NODE_SILENT = 35_000;
/** How often the node must hear from this console, and after how long
 *  without a word it has closed the link (federation.rs, LINK_SILENCE_SECS). */
const NODE_PING = 20_000;
const NODE_GONE = 45_000;
const NONE_ON = "no node of the organization is on its relay right now; waiting";
/** A machine whose first mesh is another one answers no console of this
 *  mesh (federation.rs, the `http` op): the organization that certifies this
 *  console could read the person's own projects through it. */
const REFUSES = "primary mesh only";
/** The same in words, with where to go instead. */
export const ownFirst = (nodes: string[]) =>
  `${nodes.join(" and ")} ${nodes.length > 1 ? "have" : "has"} a mesh of ${nodes.length > 1 ? "their" : "its"} own first, and ${nodes.length > 1 ? "answer" : "answers"} only the consoles of that mesh. Open Aspen on that machine itself.`;
/** Whether that is what `error` says: nothing is broken then. */
export const isOwnFirst = (error: string | null) => !!error && /answers? only the consoles of that mesh/.test(error);
const NOT_ANSWERING = "the node is not answering requests through the relay";
const te = new TextEncoder();
const td = new TextDecoder();
function cat(...parts: Uint8Array[]): Uint8Array {
  const n = parts.reduce((a, p) => a + p.length, 0);
  const out = new Uint8Array(n);
  let o = 0;
  for (const p of parts) {
    out.set(p, o);
    o += p.length;
  }
  return out;
}
const Z = new Uint8Array([0]);

/** Largest frame sent whole (the node's `frag_bytes`): pieces stay well
 *  under a relay's 1 MiB per message once wrapped in `route`. */
export const FRAG_BYTES = 192 * 1024;

/** A frame over `max` as `{"frag":{id,i,n,d}}` pieces, the shape the
 *  node's `Reassembler` takes (federation.rs). Sealed frames are ASCII
 *  (JSON around base64), so slicing by length splits no character. */
export function fragmentFrame(frame: string, max = FRAG_BYTES): string[] {
  if (frame.length <= max) return [frame];
  const id = crypto.randomUUID();
  const n = Math.ceil(frame.length / max);
  const out: string[] = [];
  for (let i = 0; i < n; i++) out.push(JSON.stringify({ frag: { id, i, n, d: frame.slice(i * max, (i + 1) * max) } }));
  return out;
}

// ── identity ────────────────────────────────────────────────────────────

export function loadIdentity(): ConsoleIdentity | null {
  try {
    const raw = localStorage.getItem(scoped(ID_KEY));
    return raw ? (JSON.parse(raw) as ConsoleIdentity) : null;
  } catch {
    return null;
  }
}
/** After a sign-out: the next sign-in here makes new keys. */
export function forgetIdentity(): void {
  localStorage.removeItem(scoped(ID_KEY));
}
export function saveIdentity(id: ConsoleIdentity): void {
  // Never overwrite a certified identity for one mesh with one certified
  // for another: a save that would do that is a bug upstream, not a
  // change of mind (a new identity for a mesh starts uncertified).
  try {
    const cur = loadIdentity();
    if (cur?.cert && id.cert && cur.cert.mesh !== id.cert.mesh && cur.node !== id.node) {
      console.warn(`aspen: refusing to overwrite ${cur.node} (${cur.cert.mesh}) with ${id.node} (${id.cert.mesh})`);
      return;
    }
  } catch {
    /* fall through */
  }
  localStorage.setItem(scoped(ID_KEY), JSON.stringify(id));
}
/** A console name the mesh accepts: `console-` plus a slug. The prefix
 *  is what nodes key on (never dialed, observe + control only); the slug
 *  is the operator's ("bryons-phone"), else random. */
export function consoleNodeName(name?: string): string {
  const slug = (name ?? "")
    .toLowerCase()
    .replace(/^console-/, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40);
  if (slug) return `console-${slug}`;
  const suffix = b64e(crypto.getRandomValues(new Uint8Array(6))).replace(/[^a-zA-Z0-9]/g, "").slice(0, 8).toLowerCase();
  return `console-${suffix}`;
}
export function createIdentity(name?: string): ConsoleIdentity {
  const edSecret = ed25519.utils.randomPrivateKey();
  const xSecret = x25519.utils.randomPrivateKey();
  const id: ConsoleIdentity = {
    node: consoleNodeName(name),
    ed_secret: b64e(edSecret),
    ed_public: b64e(ed25519.getPublicKey(edSecret)),
    x_secret: b64e(xSecret),
    x_public: b64e(x25519.getPublicKey(xSecret)),
    cert: null,
    known: {},
    relay: null,
  };
  saveIdentity(id);
  return id;
}
export function enrollBlob(id: ConsoleIdentity): string {
  return `aspen:enroll:${btoa(JSON.stringify({ node: id.node, ed_public: id.ed_public, x_public: id.x_public }))}`;
}

function certSigningBytes(c: { mesh: string; node: string; ed_public: string; x_public: string }): Uint8Array {
  return cat(te.encode("aspen-cert-v1\0"), te.encode(c.mesh), Z, te.encode(c.node), Z, b64d(c.ed_public), b64d(c.x_public));
}
export function verifyCert(c: NodeCert, rootPublic: string): boolean {
  try {
    return ed25519.verify(b64d(c.root_sig), certSigningBytes(c), b64d(rootPublic));
  } catch {
    return false;
  }
}

/** Whether this identity trusts `c`: signed by an issuer of its
 *  organization and not revoked, or (a personal mesh) by the root its own
 *  certificate names. */
export function trusts(id: ConsoleIdentity, c: NodeCert): boolean {
  if (id.org) return c.mesh === id.org.id && verifyIssued(c, id.org.root_public, id.org.issuers) && !revoked(c, id.org);
  return !!id.cert && verifyCert(c, id.cert.root_public);
}

/** The version 2 body of a certificate, unverified (the node verifies
 *  every certificate it is shown); null for version 1. */
export function certBody(c: NodeCert | null | undefined): CertBody | null {
  if (!c?.v2) return null;
  try {
    return JSON.parse(new TextDecoder().decode(b64d(c.v2.payload))) as CertBody;
  } catch {
    return null;
  }
}

/** The node a console takes when none is the person's own: one of the
 *  organization's machines before another person's, else the first that
 *  answered. */
export function betterFallback(held: Fallback | null, node: string, cert: NodeCert): Fallback {
  const org = certBody(cert)?.kind === "service";
  return held && (held.org || !org) ? held : { node, org };
}
interface Fallback {
  node: string;
  org: boolean;
}

/** Whether to ask for a new certificate in the next hello: a version 1
 *  certificate (it renews to version 2 once the mesh is upgraded; until
 *  then the node links as usual), or a version 2 one with half its
 *  lifetime or less left. */
export function wantsRenewal(c: NodeCert | null | undefined, nowSecs = Date.now() / 1000): boolean {
  if (!c) return false;
  const b = certBody(c);
  if (!b) return true;
  return nowSecs >= b.not_before + (b.not_after - b.not_before) / 2;
}

/** A renewal request: proves possession with the console's own key and
 *  names its record (mesh, name, keys), so an expired certificate renews
 *  too. A version 1 certificate rides along for the root's first record. */
export function renewRequest(id: ConsoleIdentity, nowSecs = Math.floor(Date.now() / 1000), forMesh?: string) {
  const mesh = forMesh ?? id.cert?.mesh ?? id.org?.id ?? "";
  const at = new Uint8Array(8);
  new DataView(at.buffer).setBigUint64(0, BigInt(nowSecs));
  const bytes = cat(te.encode("aspen-renew-v1\0"), te.encode(mesh), Z, te.encode(id.node), Z, b64d(id.ed_public), b64d(id.x_public), at);
  return {
    mesh,
    name: id.node,
    ed_public: id.ed_public,
    x_public: id.x_public,
    at: nowSecs,
    ...(id.cert && !id.cert.v2 ? { v1: id.cert } : {}),
    sig: b64e(ed25519.sign(bytes, b64d(id.ed_secret))),
  };
}

/** A call to an organization's controller, signed for its route and its
 *  address (aspen-wire `Call`, w-c092). It goes beside the renewal request,
 *  which any route would take. */
export function signedCall(id: ConsoleIdentity, org: string, to: string, route: string, fields: Record<string, unknown> = {}, nowSecs = Math.floor(Date.now() / 1000), nonce?: string): Signed {
  const call = {
    v: 1,
    org,
    name: id.node,
    ed_public: id.ed_public,
    x_public: id.x_public,
    to: to.replace(/\/+$/, ""),
    route,
    at: nowSecs,
    nonce: nonce ?? Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, "0")).join(""),
    fields,
  };
  const payload = te.encode(JSON.stringify(call));
  return {
    payload: b64e(payload),
    issuer: rootId(id.ed_public),
    sig: b64e(ed25519.sign(cat(te.encode("aspen-call-v1\0"), payload), b64d(id.ed_secret))),
  };
}

/** What to say where a machine's name goes, while there is none: a console
 *  that nothing answers isn't connecting. */
export const noNodeWord = (t: Pick<Tunnel, "enabled" | "state" | "error">) =>
  !t.enabled || !t.error || t.state === "connecting" || t.state === "linking" ? "connecting…" : t.error === NONE_ON ? "no machine is on" : "not connected";

/** Install `aspen:bundle:…` (preferred: carries the certifier's cert and
 *  the relay) or `aspen:cert:…` for this identity. */
export function installBlob(id: ConsoleIdentity, blob: string): ConsoleIdentity {
  const t = blob.trim();
  const parse = (tag: string) => {
    const rest = t.startsWith(`aspen:${tag}:`) ? t.slice(`aspen:${tag}:`.length) : null;
    return rest ? (JSON.parse(atob(rest)) as Record<string, unknown>) : null;
  };
  const bundle = parse("bundle");
  const cert = (bundle ? bundle["cert"] : parse("cert")) as NodeCert | null;
  if (!cert) throw new Error("expected an aspen:bundle:… or aspen:cert:… blob");
  if (cert.node !== id.node) throw new Error(`that cert names ${cert.node}; this console is ${id.node}`);
  if (cert.ed_public !== id.ed_public || cert.x_public !== id.x_public) throw new Error("that cert covers different keys than this console holds");
  if (!verifyCert(cert, cert.root_public)) throw new Error("cert signature does not verify");
  const next: ConsoleIdentity = { ...id, cert, known: { ...(id.known ?? {}) } };
  if (bundle) {
    const certifier = bundle["certifier"] as NodeCert | undefined;
    if (certifier && verifyCert(certifier, cert.root_public)) next.known![certifier.node] = certifier;
    const relay = bundle["relay"];
    if (typeof relay === "string" && relay) next.relay = relay;
  }
  saveIdentity(next);
  return next;
}

export function loadConfig(): TunnelConfig {
  try {
    const raw = localStorage.getItem(scoped(CFG_KEY));
    if (raw) return JSON.parse(raw) as TunnelConfig;
  } catch {
    // fall through
  }
  return { enabled: false, relay: "", node: "" };
}
export function saveConfig(c: TunnelConfig): void {
  localStorage.setItem(scoped(CFG_KEY), JSON.stringify(c));
}
/** Save a choice of relay and node. The tab that holds the link reads it
 *  when the choosing tab starts its tunnel (`Tunnel.choiceMoved`). */
export function chooseNode(relay: string, node: string): void {
  const { auto } = loadConfig();
  saveConfig({ enabled: true, relay, node, ...(auto ? { auto } : {}), chosen: true });
}
const place = (c: TunnelConfig) => JSON.stringify([c.relay, c.node]);

// ── sealed envelopes ────────────────────────────────────────────────────

interface Envelope {
  v: number;
  from: string;
  to: string;
  nonce: string;
  ciphertext: string;
  sig: string;
}

function envSigningBytes(e: Envelope): Uint8Array {
  return cat(te.encode("aspen-env-v1\0"), new Uint8Array([e.v]), te.encode(e.from), Z, te.encode(e.to), Z, b64d(e.nonce), b64d(e.ciphertext));
}

function seal(id: ConsoleIdentity, their: NodeCert, payload: string): string {
  const shared = x25519.getSharedSecret(b64d(id.x_secret), b64d(their.x_public));
  const nonce = crypto.getRandomValues(new Uint8Array(24));
  const ct = xchacha20poly1305(shared, nonce).encrypt(te.encode(payload));
  const env: Envelope = { v: 1, from: id.node, to: their.node, nonce: b64e(nonce), ciphertext: b64e(ct), sig: "" };
  env.sig = b64e(ed25519.sign(envSigningBytes(env), b64d(id.ed_secret)));
  return JSON.stringify(env);
}

function open(id: ConsoleIdentity, their: NodeCert, frame: string): string {
  const env = JSON.parse(frame) as Envelope;
  if (env.from !== their.node) throw new Error(`envelope from ${env.from}, expected ${their.node}`);
  if (!ed25519.verify(b64d(env.sig), envSigningBytes(env), b64d(their.ed_public))) throw new Error("envelope signature invalid");
  const shared = x25519.getSharedSecret(b64d(id.x_secret), b64d(their.x_public));
  const pt = xchacha20poly1305(shared, b64d(env.nonce)).decrypt(b64d(env.ciphertext));
  return td.decode(pt);
}

// ── the tunnel ──────────────────────────────────────────────────────────

export type TunnelState = "off" | "connecting" | "registered" | "linking" | "up" | "down";

interface HttpResult {
  status: number;
  content_type?: string;
  body?: string;
  body_b64?: string;
  /** Set when the node answered without the relay. */
  direct?: boolean;
}

/** Another node that the console asks something over the relay socket it
 *  has, beside the link to its own (ownMachine.ts). One at a time. */
interface Side {
  node: string;
  nonce: string;
  cert: NodeCert | null;
  /** When it proved its certificate, else 0. */
  up: number;
  done: (ok: boolean) => void;
  pending: Map<string, (r: HttpResult | null) => void>;
}

/** How one tab is, for whoever may move the link (ownMachine.ts). */
export interface Still {
  still: boolean;
  /** The project that's open there. */
  project: string | null;
  /** An administrator's view that only an organization's machine answers. */
  needsHome: boolean;
}

type Sub = { onEvent: (ev: unknown) => void; onEnd: () => void };

/** The `sub` name of the node's change feed: no agent has it, so an older
 *  node ends the subscription. */
export const CHANGES = "*changes";

export class Tunnel {
  state: TunnelState = "off";
  error: string | null = null;
  present: string[] = [];
  config: TunnelConfig = loadConfig();
  private id: ConsoleIdentity | null = null;
  private ws: WebSocket | null = null;
  private target: NodeCert | null = null;
  private pending = new Map<string, { resolve: (v: unknown) => void; reject: (e: Error) => void }>();
  private subs = new Map<string, Sub>();
  private listeners = new Set<() => void>();
  private ready: Promise<void> | null = null;
  private readyResolve: (() => void) | null = null;
  /** The last frame from the relay (any), for the check on coming back. */
  private lastRx = 0;
  private resumeTimer = 0;
  private resumeArmed = false;
  /** When the node was last heard, and last sent something. */
  private nodeRx = 0;
  private nodeTx = 0;
  private myNonce = "";
  private pingTimer = 0;
  private retryTimer = 0;
  private stopped = true;
  /** Asking the controller for a new certificate: the close that follows
   *  a rejection doesn't redial. */
  private stoppedForOrg = false;
  // One relay connection per identity across a browser profile's tabs
  // (RELAY.md §8, C-1): the relay keeps one socket per console name, so
  // tabs elect a leader with the Web Locks API — the lock's holder dials
  // the relay, every other tab multiplexes its requests and subscriptions
  // through it over a BroadcastChannel, and when the leader's tab closes
  // the lock passes to a waiting tab, which dials. Without Web Locks
  // (old browsers) a tab just dials, as before.
  private role: "none" | "leader" | "follower" = "none";
  // Direct paths (TLS.md §8, T-5): per node, its advertised https URLs,
  // the one that answered last, and a console token minted over the
  // sealed link. Requests for a node with a live direct path go straight
  // to it over https; the relay registration stays up for presence, mail
  // and the fallback.
  private direct = new Map<string, DirectEntry>();
  private probeTimer = 0;
  private probing = false;
  private bc: BroadcastChannel | null = null;
  /** The relay and node in storage when this tab last read or wrote them. */
  private stored = "";
  /** The node the link last came up to. */
  linked = "";
  private readonly tabId = crypto.randomUUID();
  private lockRelease: (() => void) | null = null;
  private followerPending = new Map<string, { resolve: (v: unknown) => void; reject: (e: Error) => void; timer: number }>();
  private followerSubs = new Map<string, Sub>();
  private servedSubs = new Map<string, { from: string; unsub: () => void }>();

  /** Whether learned certs are written back to the identity in storage.
   *  Only the console's main tunnel may: a peek tunnel (peek.ts) runs
   *  with *another* profile's identity, and `saveIdentity` writes to the
   *  active profile's slot — persisting from there overwrote one mesh's
   *  identity with another's (v0.33.1). */
  persist = true;

  get enabled(): boolean {
    return this.config.enabled && !!this.config.relay && (!!this.config.node || !!this.config.auto);
  }
  /** Asks the organization's controller for a new certificate (set by
   *  orgConsole.ts): the identity holding it, or null if none came. */
  orgRenew: (() => Promise<ConsoleIdentity | null>) | null = null;
  /** Asked the controller since the last link came up. */
  private orgAsked = false;
  /** Picking a node: the ones tried, the best that isn't the person's
   *  own (used when none is), and whether the pick is made. */
  private pick: { tried: string[]; fallback: Fallback | null; settled: boolean; timer: number } | null = null;
  /** Its node left the relay: the timer that ends the wait for it, or 0. */
  private away = 0;
  private side: Side | null = null;
  /** Machines on the relay that answer no console of this mesh. */
  readonly refuses = new Set<string>();
  /** Changes on their way to the node from every tab, and when the last one
   *  was answered. */
  writes = 0;
  wroteAt = 0;
  /** How this tab is (set by ownMachine.ts). */
  tab: (() => Still) | null = null;
  private asked: { id: string; got: Still[] } | null = null;
  /** The person's own machine that the console offers to go to. */
  offer: { node: string; workspace: boolean } | null = null;
  /** Where the console last went without starting over, and when. */
  moved: { node: string; at: number; byItself: boolean } | null = null;
  /** What the tab with the link does when another tab asks it to go to a
   *  node (set by ownMachine.ts). */
  onSwitch: ((node: string) => void) | null = null;
  private frags = new Map<string, { n: number; pieces: (string | null)[]; at: number }>();
  /** Put a fragmented frame back together; null until every piece is in. */
  private reassemble(data: string): string | null {
    let f: { id: string; i: number; n: number; d: string };
    try {
      f = (JSON.parse(data) as { frag: { id: string; i: number; n: number; d: string } }).frag;
    } catch {
      return null;
    }
    // `n` comes off the wire and sizes an array: bounded like the node's
    // reassembler (federation.rs), and few frames in assembly at once (the
    // 2026-10 quality pass).
    if (!f || !Number.isInteger(f.n) || !Number.isInteger(f.i) || f.i < 0 || f.n < 1 || f.i >= f.n || f.n > 8192 || typeof f.d !== "string") return null;
    const now = Date.now();
    for (const [k, v] of this.frags) if (now - v.at > 120000) this.frags.delete(k);
    let e = this.frags.get(f.id);
    if (e && e.n !== f.n) return null;
    if (!e && this.frags.size >= 64) return null;
    if (!e) {
      e = { n: f.n, pieces: new Array<string | null>(f.n).fill(null), at: now };
      this.frags.set(f.id, e);
    }
    e.pieces[f.i] = f.d;
    if (e.pieces.some((p) => p === null)) return null;
    this.frags.delete(f.id);
    return e.pieces.join("");
  }
  onChange(f: () => void): () => void {
    this.listeners.add(f);
    return () => this.listeners.delete(f);
  }

  /** Nodes reached directly right now (for the bar and the Meshes page). */
  /** Whom this console acts for in organization `org`, by the identity it
   *  runs with. Another tab may have stored a newer one. */
  actsFor(org: string): { id: string; name: string } | null {
    return this.id?.org?.id === org ? (certBody(this.id.cert)?.person ?? null) : null;
  }
  /** The certificate of the node this console works through, when it's one
   *  this console trusts. Another tab can hold the link, so it falls back
   *  to the certificate kept from it. */
  nodeCert(): NodeCert | null {
    const id = loadIdentity();
    const c = this.target ?? id?.known?.[this.config.node] ?? null;
    return id && c && trusts(id, c) ? c : null;
  }
  get directNodes(): string[] {
    const out: string[] = [];
    for (const [n, e] of this.direct) if (e.url && e.token) out.push(n);
    return out.sort();
  }
  /** Is the attached node reached directly? */
  get directNode(): string | null {
    const e = this.direct.get(this.config.node);
    return e?.url && e.token ? this.config.node : null;
  }
  /** The operator asked to stay on the relay (Attach page). */
  static preferRelay(): boolean {
    try {
      return localStorage.getItem(PREFER_RELAY_KEY) === "1";
    } catch {
      return false;
    }
  }
  static setPreferRelay(v: boolean): void {
    try {
      if (v) localStorage.setItem(PREFER_RELAY_KEY, "1");
      else localStorage.removeItem(PREFER_RELAY_KEY);
    } catch {
      // storage blocked
    }
    void tunnel.probeDirect(true);
  }

  /** The node a request is for: `bare@repo@node` in an agent path, else
   *  the attached node. */
  private nodeOfPath(path: string): string {
    const m = /^\/api\/agents\/([^/?]+)/.exec(path);
    if (m) {
      const name = safeDecode(m[1]);
      const parts = name.split("@");
      if (parts.length === 3 && parts[2]) return parts[2];
    }
    return this.config.node;
  }

  /** Learn every node's https URLs (from /api/mesh over the relay) and
   *  probe them; called at attach and on a timer. */
  async probeDirect(force = false): Promise<void> {
    if (this.role !== "leader" || this.state !== "up" || this.probing) return;
    if (Tunnel.preferRelay()) {
      if (this.direct.size) {
        this.direct.clear();
        this.emit();
      }
      return;
    }
    this.probing = true;
    try {
      const r = await this.http("GET", "/api/mesh");
      if (r.status !== 200 || !r.body) return;
      const m = JSON.parse(r.body) as { node?: string; identity?: { advertised?: { https_urls?: string[] } }; peers?: { node: string; advertised?: { https_urls?: string[] } | null }[] };
      const cands = new Map<string, string[]>();
      if (m.node) cands.set(m.node, m.identity?.advertised?.https_urls ?? []);
      for (const p of m.peers ?? []) cands.set(p.node, p.advertised?.https_urls ?? []);
      const now = Date.now();
      for (const [node, urls] of cands) {
        const e = this.direct.get(node) ?? { urls: [], url: null, token: null, expires: 0, nextProbe: 0 };
        e.urls = urls;
        this.direct.set(node, e);
        if (!urls.length) {
          e.url = null;
          continue;
        }
        if (!force && now < e.nextProbe) continue;
        const ordered = e.url ? [e.url, ...urls.filter((u) => u !== e.url)] : urls;
        let ok: string | null = null;
        for (const u of ordered) {
          if (await this.ping(u)) {
            ok = u;
            break;
          }
        }
        if (ok) {
          if (!e.token || e.expires < now / 1000 + 600) {
            try {
              const path = node === this.config.node ? "/api/console/token" : `/api/mesh/${encodeURIComponent(node)}/console-token`;
              const t = await this.ask("POST", path, "{}", { "content-type": "application/json" });
              if (t.status === 200 && t.body) {
                const v = JSON.parse(t.body) as { token: string; expires: number };
                e.token = v.token;
                e.expires = v.expires;
              } else {
                e.token = null;
              }
            } catch {
              e.token = null;
            }
          }
          e.url = ok;
          e.nextProbe = now + 5 * 60_000;
        } else {
          e.url = null;
          e.nextProbe = now + 60_000;
        }
      }
      for (const n of [...this.direct.keys()]) if (!cands.has(n)) this.direct.delete(n);
      this.emit();
    } catch {
      // the relay side answers again later
    } finally {
      this.probing = false;
    }
  }

  /** Does this browser reach `base` over https with a trusted certificate?
   *  The CA download is token-free, so a 200 means: reachable and trusted. */
  private async ping(base: string): Promise<boolean> {
    try {
      const ctl = new AbortController();
      const t = window.setTimeout(() => ctl.abort(), 1500);
      const r = await fetch(`${base}/api/tls/root.crt`, { cache: "no-store", signal: ctl.signal });
      window.clearTimeout(t);
      return r.ok;
    } catch {
      return false;
    }
  }

  /** A direct call failed on the network: drop the path, re-probe soon. */
  private directDown(node: string): void {
    const e = this.direct.get(node);
    if (e && e.url) {
      e.url = null;
      e.nextProbe = Date.now() + 30_000;
      this.emit();
    }
  }

  private startProbing(): void {
    window.clearInterval(this.probeTimer);
    void this.probeDirect(true);
    this.probeTimer = window.setInterval(() => void this.probeDirect(), 60_000);
  }
  private stopProbing(): void {
    window.clearInterval(this.probeTimer);
    this.probeTimer = 0;
    if (this.direct.size) this.direct.clear();
  }
  private emit() {
    for (const f of this.listeners) f();
  }
  private set(state: TunnelState, error: string | null = null) {
    if (state !== "up") this.unready();
    this.state = state;
    this.error = error;
    if (state === "up") this.linked = this.config.node;
    this.emit();
    if (this.role === "leader") this.postState();
  }
  /** Tell the other tabs how the link is, and which node it goes to. */
  private postState() {
    this.post({ t: "state", state: this.state, error: this.error, present: this.present, relay: this.config.relay, node: this.config.node, offer: this.offer, moved: this.moved });
  }
  /** Take the relay and node in storage when another tab chose others
   *  since this one last looked. True when it did. */
  private choiceMoved(): boolean {
    if (!this.persist || loadIdentity()?.node !== this.id?.node) return false;
    const c = loadConfig();
    if (!c.enabled || !c.relay || !(c.node || c.auto) || place(c) === this.stored) return false;
    this.stored = place(c);
    this.config = c;
    return true;
  }

  /** Not up: what asks from now on waits for the next "up". Before, the
   *  promise of the first link stayed resolved, so after a drop every
   *  request failed at once with "tunnel is not up" (2026-12-18). */
  private unready() {
    if (this.state !== "up" && this.ready) return;
    this.ready = new Promise<void>((res) => {
      this.readyResolve = res;
    });
  }

  /** Coming back to the app (a phone resumes it after minutes away): its
   *  socket may have died while it was suspended, without a close. Redial
   *  what is down now, and test what says it is up: no frame back within
   *  a few seconds means the socket is dead, so redial. */
  private armResume() {
    if (this.resumeArmed || typeof document === "undefined") return;
    this.resumeArmed = true;
    const back = () => {
      if (this.stopped || document.visibilityState !== "visible") return;
      if (this.role === "follower") return;
      const ws = this.ws;
      if (!ws || ws.readyState === WebSocket.CLOSED || ws.readyState === WebSocket.CLOSING) {
        this.reconnect();
        return;
      }
      if (ws.readyState !== WebSocket.OPEN || this.checkNode()) return;
      const sent = Date.now();
      try {
        ws.send("ping");
      } catch {
        this.reconnect();
        return;
      }
      window.clearTimeout(this.resumeTimer);
      this.resumeTimer = window.setTimeout(() => {
        if (this.stopped || this.ws !== ws) return;
        if (this.lastRx < sent) this.reconnect();
        else this.checkNode();
      }, 4000);
    };
    document.addEventListener("visibilitychange", back);
    window.addEventListener("pageshow", back);
    window.addEventListener("online", back);
  }

  private post(msg: Record<string, unknown>) {
    try {
      this.bc?.postMessage({ ...msg, leader: this.tabId });
    } catch {
      // channel closed
    }
  }

  private lockName(): string {
    return `aspen:tunnel:${this.id?.node ?? "?"}`;
  }

  /** Start (or restart) with the saved config — or, for a peek tunnel
   *  into another profile's mesh (peek.ts), with the config and identity
   *  given. Resolves when linked. */
  start(config?: TunnelConfig, id?: ConsoleIdentity | null): Promise<void> {
    this.stop();
    this.config = config ?? loadConfig();
    this.stored = place(this.config);
    const was = this.id?.node;
    this.id = id !== undefined ? id : loadIdentity();
    if (this.id?.node !== was) this.linked = "";
    if (!this.enabled) return Promise.resolve();
    if (!this.id?.cert) {
      this.set("down", "this console has no cert yet — see /attach");
      return Promise.reject(new Error(this.error ?? ""));
    }
    this.stopped = false;
    this.ready = new Promise<void>((res) => {
      this.readyResolve = res;
    });
    this.armResume();
    const locks = typeof navigator !== "undefined" ? navigator.locks : undefined;
    if (!locks || typeof BroadcastChannel === "undefined") {
      this.role = "leader";
      this.connect();
      return this.ready;
    }
    // Follow until the lock is ours: mirror whoever holds it, and ask.
    this.role = "follower";
    this.bc = new BroadcastChannel(this.lockName());
    this.bc.onmessage = (ev: MessageEvent) => this.onShared(ev.data as Record<string, unknown>);
    this.set("connecting");
    this.post({ t: "who" });
    const leave = () => this.post({ t: "bye", from: this.tabId });
    window.addEventListener("pagehide", leave, { once: true });
    void locks.request(this.lockName(), async () => {
      if (this.stopped) return;
      this.becomeLeader();
      await new Promise<void>((res) => {
        this.lockRelease = res;
      });
    });
    return this.ready;
  }

  /** Whether this tab holds the link. */
  get leads(): boolean {
    return this.role === "leader";
  }
  get up(): boolean {
    return this.state === "up";
  }
  /** The person an organization's console acts for, or null. */
  get orgPerson(): string | null {
    return this.id?.org ? (certBody(this.id.cert)?.person?.id ?? null) : null;
  }
  /** Whether the link goes to a machine of the organization's. */
  get atHome(): boolean {
    return certBody(this.nodeCert())?.kind === "service";
  }

  /** How every tab is: this one, and those that answer soon. One that the
   *  browser suspended doesn't, and loses nothing. */
  async tabs(wait = 300): Promise<Still[]> {
    const got = this.tab ? [this.tab()] : [];
    if (!this.bc) return got;
    const id = crypto.randomUUID();
    this.asked = { id, got };
    this.post({ t: "still?", id });
    await new Promise((ok) => window.setTimeout(ok, wait));
    return got;
  }

  setOffer(o: { node: string; workspace: boolean } | null) {
    if (o?.node === this.offer?.node && o?.workspace === this.offer?.workspace) return;
    this.offer = o;
    this.emit();
    if (this.role === "leader") this.postState();
  }

  /** Go to `node`, from any tab. */
  switchTo(node: string) {
    if (this.role === "follower") this.post({ t: "switch", node });
    else this.onSwitch?.(node);
  }

  /** Say hello to another node on the relay. True once it has proved a
   *  certificate that this console trusts. */
  async meet(node: string, wait = 6000): Promise<NodeCert | null> {
    if (this.role !== "leader" || !this.up || !this.ws || !this.id?.cert || node === this.config.node) return null;
    this.leaveSide();
    const nonce = b64e(crypto.getRandomValues(new Uint8Array(32)));
    let timer = 0;
    const ok = await new Promise<boolean>((done) => {
      this.side = { node, nonce, cert: null, up: 0, done, pending: new Map() };
      timer = window.setTimeout(() => done(false), wait);
      this.ws!.send(JSON.stringify({ t: "route", to: node, data: JSON.stringify({ hello: this.id!.cert, nonce, proto: 1, certs: [] }) }));
    });
    window.clearTimeout(timer);
    if (this.side?.nonce !== nonce) return null;
    if (ok) return this.side.cert;
    this.leaveSide();
    return null;
  }

  private leaveSide() {
    const s = this.side;
    this.side = null;
    s?.done(false);
    for (const [, f] of s?.pending ?? []) f(null);
  }

  /** Ask the node this console met. Null when it doesn't answer. */
  askSide(path: string, wait = 8000): Promise<HttpResult | null> {
    const s = this.side;
    if (!s?.up) return Promise.resolve(null);
    return new Promise((ok) => {
      const id = crypto.randomUUID();
      const end = (r: HttpResult | null) => {
        window.clearTimeout(timer);
        s.pending.delete(id);
        ok(r);
      };
      const timer = window.setTimeout(() => end(null), wait);
      s.pending.set(id, end);
      this.toSide(s, { t: "api_req", id, op: "http", agent: "", body: { method: "GET", path, body: null, headers: {} } });
    });
  }

  private toSide(s: Side, payload: unknown) {
    if (!this.ws || !this.id || !s.cert) return;
    for (const piece of fragmentFrame(seal(this.id, s.cert, JSON.stringify(payload)))) this.ws.send(JSON.stringify({ t: "route", to: s.node, data: piece }));
  }

  private fromSide(s: Side, data: string) {
    const id = this.id;
    if (!id?.cert) return;
    if (!s.cert) {
      const h = JSON.parse(data) as { hello?: NodeCert; nonce?: string; certs?: NodeCert[] };
      if (!h.hello || !h.nonce) return;
      const cert = [h.hello, ...(h.certs ?? [])].find((c) => c.mesh === id.cert!.mesh && c.node === s.node && trusts(id, c));
      if (!cert) return s.done(false);
      s.cert = cert;
      this.toSide(s, { t: "auth", nonce: h.nonce });
      return;
    }
    const p = JSON.parse(open(id, s.cert, data)) as Record<string, unknown>;
    if (!s.up) {
      const ok = p["t"] === "auth" && p["nonce"] === s.nonce;
      if (ok) s.up = Date.now();
      s.done(ok);
    } else if (p["t"] === "api_res") {
      if (p["ok"] !== true && String(p["error"]).includes(REFUSES)) this.refuses.add(s.node);
      s.pending.get(String(p["id"]))?.(p["ok"] === true ? (p["body"] as HttpResult) : null);
    }
  }

  /** Move the link to the node this console met, over the same socket. The
   *  page stays as it is (main.tsx). `chosen`: someone named it, so a later
   *  pick takes it whoever's it is. False when there's no such node. */
  takeSide(o: { chosen: boolean; byItself: boolean }): boolean {
    const s = this.side;
    if (!s?.up || !s.cert || !this.up || !this.id || this.role !== "leader") return false;
    // The node it leaves would go on sending what this console follows.
    for (const id of this.subs.keys()) this.sendSealed({ t: "unsub", id });
    this.side = null;
    for (const [, f] of s.pending) f(null);
    const { chosen: _, ...c } = this.config;
    this.config = { ...c, node: s.node, ...(o.chosen ? { chosen: true } : {}) };
    this.id.known = { ...(this.id.known ?? {}), [s.node]: s.cert };
    if (this.persist) {
      saveIdentity(this.id);
      saveConfig(this.config);
      this.stored = place(this.config);
    }
    this.moved = { node: s.node, at: Date.now(), byItself: o.byItself };
    this.offer = null;
    this.stopProbing();
    this.set("linking");
    this.dropLink();
    this.target = s.cert;
    this.myNonce = s.nonce;
    this.nodeRx = this.nodeTx = Date.now();
    this.set("up");
    this.readyResolve?.();
    this.startProbing();
    return true;
  }

  private becomeLeader() {
    this.role = "leader";
    // Whatever a previous leader told us is stale now.
    this.present = [];
    this.choiceMoved();
    this.connect();
  }

  /** A message on the identity's channel, from a follower (to the leader)
   *  or from the leader (to followers). */
  private onShared(m: Record<string, unknown>) {
    if (!m || typeof m !== "object") return;
    const t = m["t"];
    if (this.role === "leader") {
      switch (t) {
        case "who":
          // A tab that starts may have attached to another node: every tab
          // of this console goes there, since they share one link.
          if (this.choiceMoved()) this.reattach();
          else this.postState();
          return;
        case "req": {
          const id = String(m["id"]);
          const from = String(m["from"]);
          const b = (m["body"] ?? {}) as { method: string; path: string; body?: string; headers?: Record<string, string> };
          this.http(b.method, b.path, b.body, b.headers)
            .then((r) => this.post({ t: "res", id, to: from, ok: true, result: r }))
            .catch((e: unknown) => this.post({ t: "res", id, to: from, ok: false, error: e instanceof Error ? e.message : String(e) }));
          return;
        }
        case "still":
          if (this.asked && m["id"] === this.asked.id) this.asked.got.push(m["is"] as Still);
          return;
        case "switch":
          this.onSwitch?.(String(m["node"]));
          return;
        case "sub": {
          const id = String(m["id"]);
          const from = String(m["from"]);
          const unsub = this.subscribe(
            String(m["agent"]),
            (ev) => this.post({ t: "ev", id, to: from, ev }),
            () => {
              this.servedSubs.delete(id);
              this.post({ t: "sub_end", id, to: from });
            },
          );
          this.servedSubs.set(id, { from, unsub });
          return;
        }
        case "unsub": {
          const id = String(m["id"]);
          this.servedSubs.get(id)?.unsub();
          this.servedSubs.delete(id);
          return;
        }
        case "bye": {
          const from = String(m["from"]);
          for (const [id, s] of this.servedSubs) {
            if (s.from === from) {
              s.unsub();
              this.servedSubs.delete(id);
            }
          }
          return;
        }
        default:
          return;
      }
    }
    if (this.role !== "follower") return;
    switch (t) {
      case "state": {
        const st = m["state"] as TunnelState;
        this.present = Array.isArray(m["present"]) ? (m["present"] as string[]) : this.present;
        // The link is the leader's, so its node is the one to name.
        if (typeof m["relay"] === "string" && typeof m["node"] === "string") this.config = { ...this.config, relay: m["relay"], node: m["node"] };
        this.offer = (m["offer"] as Tunnel["offer"] | undefined) ?? null;
        this.moved = (m["moved"] as Tunnel["moved"] | undefined) ?? null;
        if (st !== "up") this.unready();
        this.state = st;
        if (st === "up") this.linked = this.config.node;
        this.error = (m["error"] as string | null) ?? null;
        this.emit();
        if (st === "up") this.readyResolve?.();
        return;
      }
      case "still?":
        if (this.tab) this.post({ t: "still", id: m["id"], is: this.tab() });
        return;
      case "res": {
        if (m["to"] !== this.tabId) return;
        const w = this.followerPending.get(String(m["id"]));
        if (!w) return;
        this.followerPending.delete(String(m["id"]));
        window.clearTimeout(w.timer);
        if (m["ok"] === true) w.resolve(m["result"]);
        else w.reject(new Error(String(m["error"] ?? "remote error")));
        return;
      }
      case "ev":
      case "sub_end": {
        if (m["to"] !== this.tabId) return;
        const id = String(m["id"]);
        const sub = this.followerSubs.get(id);
        if (!sub) return;
        if (t === "ev") sub.onEvent(m["ev"]);
        else {
          this.followerSubs.delete(id);
          sub.onEnd();
        }
        return;
      }
      case "leader_gone": {
        // The lock is passing; whoever gets it dials. Until then nothing
        // answers: fail what is in flight so callers retry.
        this.unready();
        this.state = "connecting";
        this.error = null;
        this.emit();
        for (const [, w] of this.followerPending) {
          window.clearTimeout(w.timer);
          w.reject(new Error("link dropped"));
        }
        this.followerPending.clear();
        for (const [, sub] of this.followerSubs) sub.onEnd();
        this.followerSubs.clear();
        return;
      }
      default:
        return;
    }
  }

  stop(): void {
    this.stopped = true;
    this.stoppedForOrg = false;
    if (this.pick) window.clearTimeout(this.pick.timer);
    this.pick = null;
    window.clearTimeout(this.away);
    this.away = 0;
    this.stopProbing();
    if (this.role === "leader") this.post({ t: "leader_gone" });
    else if (this.role === "follower") this.post({ t: "bye", from: this.tabId });
    for (const [, s] of this.servedSubs) s.unsub();
    this.servedSubs.clear();
    for (const [, w] of this.followerPending) {
      window.clearTimeout(w.timer);
      w.reject(new Error("tunnel closed"));
    }
    this.followerPending.clear();
    for (const [, sub] of this.followerSubs) sub.onEnd();
    this.followerSubs.clear();
    this.lockRelease?.();
    this.lockRelease = null;
    this.bc?.close();
    this.bc = null;
    this.role = "none";
    window.clearTimeout(this.retryTimer);
    window.clearTimeout(this.resumeTimer);
    window.clearInterval(this.pingTimer);
    if (this.ws) {
      this.ws.onclose = null;
      this.ws.close();
      this.ws = null;
    }
    for (const [, p] of this.pending) p.reject(new Error("tunnel closed"));
    this.pending.clear();
    for (const [, s] of this.subs) s.onEnd();
    this.subs.clear();
    this.target = null;
    if (this.state !== "off") this.set("off");
  }

  private connect() {
    if (this.stopped || !this.id?.cert) return;
    const id = this.id;
    const cert = id.cert!;
    this.set("connecting");
    let ws: WebSocket;
    try {
      ws = new WebSocket(this.config.relay);
    } catch (e) {
      this.set("down", e instanceof Error ? e.message : "bad relay URL");
      this.scheduleRetry();
      return;
    }
    this.ws = ws;
    let phase: "challenge" | "welcome" | "hello" | "auth" | "up" = "challenge";
    ws.onmessage = (m: MessageEvent) => {
      // A socket this tunnel has moved on from says nothing.
      if (this.ws !== ws) return;
      this.lastRx = Date.now();
      const text = String(m.data);
      if (text === "ping") {
        ws.send("pong");
        return;
      }
      if (text === "pong") return;
      let f: Record<string, unknown>;
      try {
        f = JSON.parse(text) as Record<string, unknown>;
      } catch {
        return;
      }
      try {
        if (phase === "challenge") {
          const nonce = b64d(String(f["nonce"] ?? ""));
          const ctx = cat(te.encode("aspen-relay-challenge-v1\0"), te.encode(cert.mesh), Z, te.encode(id.node), Z, nonce);
          const sig = ed25519.sign(ctx, b64d(id.ed_secret));
          ws.send(JSON.stringify({ mesh: cert.mesh, node: id.node, cert, challenge_sig: b64e(sig) }));
          phase = "welcome";
          return;
        }
        const t = f["t"];
        if (t === "rejected") {
          const code = typeof f["code"] === "string" ? f["code"] : "";
          this.set("down", `relay rejected: ${String(f["reason"] ?? "")}`);
          // An organization's console asks its controller once: a removed
          // or expired certificate is replaced while the person is
          // signed in, and otherwise the controller sends them to sign in.
          if (id.org && this.orgRenew && !this.orgAsked && (code === "removed" || code === "cert_expired")) {
            this.orgAsked = true;
            this.stoppedForOrg = true;
            ws.close();
            void this.orgRenew()
              .then((next) => {
                this.stoppedForOrg = false;
                if (!next || this.stopped) return;
                this.id = next;
                this.connect();
              })
              .catch((e: unknown) => {
                this.stoppedForOrg = false;
                this.set("down", e instanceof Error ? e.message : String(e));
              });
            return;
          }
          ws.close();
          return;
        }
        if (t === "welcome") {
          this.present = (f["peers"] as string[]) ?? [];
          for (const n of this.refuses) if (!this.present.includes(n)) this.refuses.delete(n);
          this.set("registered");
          if (this.config.auto) {
            phase = "hello";
            this.startPick();
            return;
          }
          if (!this.present.includes(this.config.node)) {
            this.set("registered", `${this.config.node} is not on this relay right now (present: ${this.present.join(", ") || "nobody"}); waiting`);
            phase = "hello";
            return;
          }
          this.sendHello();
          phase = "hello";
          return;
        }
        if (t === "presence") {
          const node = String(f["node"]);
          if (f["online"]) {
            if (!this.present.includes(node)) this.present.push(node);
            if (this.config.auto && phase === "hello" && !this.target && !this.pick) {
              // Its own node left a moment ago: wait for that one, and take
              // another only when it stays away (the timer below).
              if (!this.away || node === this.config.node) this.startPick();
            }
            else if (node === this.config.node && phase === "hello" && !this.target && !this.pick) this.sendHello();
          } else {
            this.present = this.present.filter((p) => p !== node);
            // It may come back with another mesh first.
            this.refuses.delete(node);
            // Gone mid-handshake counts too: a link left in "auth" kept its
            // target, so the next "online" never sent a hello and the
            // console stayed "linking" (the 2026-10 quality pass).
            if (node === this.config.node && (phase === "auth" || phase === "up" || this.target)) {
              window.clearInterval(this.pingTimer);
              this.set("down", `${node} left the relay`);
              this.dropLink();
              phase = "hello";
              // The pick is over with the link. Kept, it stopped the next
              // "online" from linking again (w-3bf4).
              if (this.pick) window.clearTimeout(this.pick.timer);
              this.pick = null;
              if (this.config.auto) {
                window.clearTimeout(this.away);
                this.away = window.setTimeout(() => {
                  this.away = 0;
                  if (this.ws === ws && phase === "hello" && !this.target && !this.pick) this.startPick();
                }, AWAY_FOR);
              }
            }
          }
          this.emit();
          return;
        }
        if (t === "undeliverable") {
          const to = String(f["to"]);
          if (this.side?.node === to) return this.leaveSide();
          // One it has left since says nothing about the link it has.
          if (to !== this.config.node) return;
          this.set("registered", `relay cannot reach ${String(f["to"])}`);
          return;
        }
        if (t === "route") {
          const from = String(f["from"] ?? "");
          let data = String(f["data"] ?? "");
          const side = from !== this.config.node && this.side?.node === from ? this.side : null;
          if (from !== this.config.node && !side) return;
          // A piece of a bigger frame (RELAY.md §12): a transcript sealed
          // and base64'd is more than a relay passes in one message.
          if (data.startsWith('{"frag":')) {
            const whole = this.reassemble(data);
            if (whole === null) return;
            data = whole;
          }
          if (side) {
            try {
              this.fromSide(side, data);
            } catch {
              // It isn't this console's node: only the question fails.
              this.leaveSide();
            }
            return;
          }
          if (phase === "hello") {
            const h = JSON.parse(data) as { hello: NodeCert; nonce: string; certs?: NodeCert[] };
            const offered = [h.hello, ...(h.certs ?? [])];
            const theirs = offered.find((c) => c.mesh === cert.mesh && trusts(id, c));
            if (!theirs) {
              if (this.pick && !this.pick.settled) {
                this.nextPick();
                return;
              }
              this.set("down", `${from} presented no cert for mesh ${cert.mesh}`);
              return;
            }
            // Picking: the node someone attached to, then the person's own,
            // the organization's, and else the first that answered.
            if (this.pick && !this.pick.settled) {
              const mine = certBody(cert)?.person?.id;
              if (!this.config.chosen && (!mine || certBody(theirs)?.person?.id !== mine)) {
                this.pick.fallback = betterFallback(this.pick.fallback, from, theirs);
                this.nextPick();
                return;
              }
              this.settlePick();
            }
            this.target = theirs;
            id.known = { ...(id.known ?? {}), [theirs.node]: theirs };
            if (this.persist) saveIdentity(id);
            ws.send(JSON.stringify({ t: "route", to: from, data: seal(id, theirs, JSON.stringify({ t: "auth", nonce: h.nonce })) }));
            phase = "auth";
            this.set("linking");
            return;
          }
          // A renewal answer (Part 2 §5.4), in the clear: the node closes
          // the link after it, and the console links again.
          if (phase === "auth" && data.startsWith('{"t":"renew')) {
            const m = JSON.parse(data) as { t: string; cert?: NodeCert; reason?: string };
            if (m.t === "renewed" && m.cert) {
              const c = m.cert;
              if (c.node === id.node && c.ed_public === id.ed_public && c.x_public === id.x_public && trusts(id, c)) {
                id.cert = c;
                this.id = id;
                saveIdentity(id);
                this.set("linking", "certificate renewed; connecting again");
                // The node closes its side; say hello again with the new one.
                phase = "hello";
                this.target = null;
                window.setTimeout(() => {
                  if (this.ws === ws && phase === "hello" && !this.target) this.sendHello();
                }, 1500);
              } else {
                this.set("down", "the node sent a certificate for someone else; not installed");
              }
            } else {
              this.set("down", `the node refused to renew this console's certificate: ${m.reason ?? "no reason given"}`);
            }
            return;
          }
          if (!this.target) return;
          let payload: Record<string, unknown>;
          try {
            payload = JSON.parse(open(id, this.target, data)) as Record<string, unknown>;
          } catch (e) {
            this.set("down", `bad frame from ${from}: ${e instanceof Error ? e.message : String(e)}`);
            return;
          }
          if (phase === "auth") {
            if (payload["t"] === "auth" && payload["nonce"] === this.myNonce) {
              phase = "up";
              this.orgAsked = false;
              this.set("up");
              this.nodeRx = this.nodeTx = Date.now();
              this.readyResolve?.();
              // Direct paths (T-5): learn and probe once linked.
              this.startProbing();
              // Two keepalives: the socket-level "ping" the relay answers
              // itself (so a dead relay is noticed), and a sealed link-level
              // ping routed to the node — the node closes any link silent
              // for 45s, and only frames that reach it count (an idle tab,
              // a peek reader polling every 60s, would otherwise flap).
              window.clearInterval(this.pingTimer);
              this.pingTimer = window.setInterval(() => {
                if (ws.readyState !== WebSocket.OPEN) return;
                ws.send("ping");
                if (!this.checkNode()) this.pingNode();
              }, NODE_PING);
            } else {
              this.set("down", `${from} failed the nonce proof`);
            }
            return;
          }
          this.nodeRx = Date.now();
          // A browser runs a hidden tab's timers about once a minute, and
          // the node waits 45 seconds. Its own frames still arrive on time.
          if (this.nodeRx - this.nodeTx >= NODE_PING) {
            if (this.checkNode()) return;
            this.pingNode();
          }
          this.onFrame(payload);
        }
      } catch (e) {
        this.set("down", e instanceof Error ? e.message : String(e));
      }
    };
    ws.onclose = (ev) => {
      // An old socket's close (a phone delivers it late, after resuming
      // and dialing anew) must not take down the new link: it did, and
      // the redial made the relay close the new socket as "replaced".
      if (this.ws !== ws) return;
      window.clearInterval(this.pingTimer);
      this.dropLink();
      if (this.stopped || this.stoppedForOrg) return;
      // The relay keeps one socket per console name: a newer registration
      // of this identity — another tab, the installed app beside a tab,
      // a second device sharing the profile — closes this one as
      // "replaced". Reconnecting at once would evict *that* one, and the
      // two would take turns forever (connecting, closed, connecting…).
      // Stand down until this tab is looked at again; then it takes over.
      if (ev.reason === "replaced") {
        this.set("down", "another tab or device is using this console's connection — this one reconnects when you come back to it");
        this.retryWhenVisible();
        return;
      }
      this.set("down", this.error ?? (ev.reason ? `relay connection closed (${ev.code} ${ev.reason})` : `relay connection closed (${ev.code})`));
      this.scheduleRetry();
    };
    ws.onerror = () => {
      // onclose follows
    };
  }

  private sendHello() {
    if (!this.ws || !this.id?.cert) return;
    const nonce = crypto.getRandomValues(new Uint8Array(32));
    this.myNonce = b64e(nonce);
    const hello = {
      hello: this.id.cert,
      nonce: this.myNonce,
      proto: 1,
      certs: [],
      // An organization's console renews at its controller: a node knows
      // only its own mesh's root.
      ...(!this.id.org && wantsRenewal(this.id.cert) ? { renew: renewRequest(this.id) } : {}),
    };
    this.ws.send(JSON.stringify({ t: "route", to: this.config.node, data: JSON.stringify(hello) }));
    this.set("linking");
  }

  /** Pick a node (an organization's console): the last one first, then
   *  each present node in turn until one is the person's own. */
  private startPick() {
    window.clearTimeout(this.away);
    this.away = 0;
    if (this.pick) window.clearTimeout(this.pick.timer);
    this.pick = { tried: [], fallback: null, settled: false, timer: 0 };
    this.nextPick();
  }
  private nextPick() {
    const p = this.pick;
    if (!p) return;
    window.clearTimeout(p.timer);
    const nodes = this.present.filter((n) => !n.startsWith("console-") && !p.tried.includes(n) && !this.refuses.has(n));
    nodes.sort((a, b) => Number(b === this.config.node) - Number(a === this.config.node));
    const next = nodes[0];
    if (next) {
      p.tried.push(next);
      this.config = { ...this.config, node: next, chosen: this.config.chosen && next === this.config.node };
      this.sendHello();
      // A node that doesn't answer doesn't hold the pick up.
      p.timer = window.setTimeout(() => {
        if (this.pick === p && !p.settled && !this.target) this.nextPick();
      }, 6000);
      return;
    }
    if (p.fallback) {
      this.config = { ...this.config, node: p.fallback.node };
      this.settlePick();
      this.sendHello();
      return;
    }
    this.pick = null;
    this.set("registered", this.refuses.size ? ownFirst([...this.refuses].sort()) : NONE_ON);
  }
  private settlePick() {
    if (!this.pick) return;
    window.clearTimeout(this.pick.timer);
    this.pick.settled = true;
    if (this.persist) {
      saveConfig(this.config);
      this.stored = place(this.config);
    }
    this.emit();
  }

  /** The node answers no console of this mesh: an organization's console
   *  takes another. */
  private turnedAway() {
    this.refuses.add(this.config.node);
    if (this.config.auto) this.reattach();
  }

  /** Leave this node for the one the config names now. */
  private reattach() {
    if (this.pick) window.clearTimeout(this.pick.timer);
    this.pick = null;
    window.clearTimeout(this.away);
    this.away = 0;
    window.clearInterval(this.pingTimer);
    this.dropLink();
    this.reconnect();
  }

  private pingNode() {
    try {
      this.sendSealed({ t: "ping" });
    } catch {
      // not up yet, or torn down: the socket ping still goes
    }
  }

  /** Link again when the node has gone silent on a link that says it's up,
   *  or must have closed it because this console was (w-18ea): a hidden or
   *  suspended tab. True when it does. */
  private checkNode(silent = NODE_SILENT): boolean {
    const now = Date.now();
    if (this.state !== "up" || (now - this.nodeRx < silent && now - this.nodeTx < NODE_GONE)) return false;
    window.clearInterval(this.pingTimer);
    this.dropLink();
    this.reconnect();
    return true;
  }

  private dropLink() {
    this.leaveSide();
    this.target = null;
    for (const [, p] of this.pending) p.reject(new Error("link dropped"));
    this.pending.clear();
    for (const [, s] of this.subs) s.onEnd();
    this.subs.clear();
  }

  private scheduleRetry() {
    window.clearTimeout(this.retryTimer);
    this.retryTimer = window.setTimeout(() => this.connect(), 4000);
  }

  /** After a "replaced" close: reconnect only once this tab is visible and
   *  focused again (or the operator asks), so two views of one identity
   *  never fight over the relay's single socket. */
  private retryWhenVisible() {
    window.clearTimeout(this.retryTimer);
    // Looked at: visible and focused, or touched (an installed app on a
    // phone that is already in front gets no focus event, and stayed
    // down until reloaded).
    const arm = (ev?: Event) => {
      if (this.stopped) return done();
      if (document.visibilityState === "visible" && (document.hasFocus() || ev?.type === "pointerdown" || ev?.type === "keydown")) {
        done();
        if (this.ws === null || this.ws.readyState !== WebSocket.OPEN) this.connect();
      }
    };
    const done = () => {
      window.removeEventListener("focus", arm);
      document.removeEventListener("visibilitychange", arm);
      window.removeEventListener("pointerdown", arm, true);
      window.removeEventListener("keydown", arm, true);
    };
    window.addEventListener("focus", arm);
    document.addEventListener("visibilitychange", arm);
    window.addEventListener("pointerdown", arm, true);
    window.addEventListener("keydown", arm, true);
  }

  /** The operator's own "reconnect now" (the tab holding the connection;
   *  a follower has nothing of its own to redial). */
  reconnect(): void {
    if (this.stopped || this.role === "follower") return;
    window.clearTimeout(this.retryTimer);
    if (this.ws) {
      this.ws.onclose = null;
      this.ws.close();
      this.ws = null;
    }
    this.connect();
  }

  private onFrame(p: Record<string, unknown>) {
    const t = p["t"];
    if (t === "api_res") {
      const id = String(p["id"]);
      const w = this.pending.get(id);
      if (!w) return;
      this.pending.delete(id);
      if (this.error === NOT_ANSWERING) {
        this.error = null;
        this.emit();
      }
      if (p["ok"] === true) w.resolve(p["body"]);
      else if (String(p["error"]).includes(REFUSES)) {
        w.reject(new Error(ownFirst([this.config.node])));
        this.turnedAway();
      } else w.reject(new Error(String(p["error"] ?? "remote error")));
      return;
    }
    if (t === "ev" || t === "sub_end") {
      const id = String(p["id"]);
      const s = this.subs.get(id);
      if (!s) {
        // One from before the link was made again: the node would go on.
        if (t === "ev") this.sendSealed({ t: "unsub", id });
        return;
      }
      if (t === "ev") s.onEvent(p["ev"]);
      else {
        this.subs.delete(id);
        s.onEnd();
      }
      return;
    }
    // rosters and the like: nothing to do in a console
  }

  private sendSealed(payload: unknown) {
    if (!this.ws || !this.id || !this.target || this.state !== "up") throw new Error("tunnel is not up");
    this.nodeTx = Date.now();
    // A big request (a pasted screenshot) goes in pieces, as the node
    // sends big answers: a relay caps one WebSocket message (Cloudflare:
    // 1 MiB), and the node's link reassembles (RELAY.md §12).
    for (const piece of fragmentFrame(seal(this.id, this.target, JSON.stringify(payload)))) {
      this.ws.send(JSON.stringify({ t: "route", to: this.target.node, data: piece }));
    }
  }

  /** Wait for the link, up to a while: a request made while it redials
   *  is answered once it is back, not failed. */
  private async waitUp(): Promise<void> {
    if (this.state === "up") return;
    if (!this.ready) throw new Error("tunnel not started");
    let timer = 0;
    try {
      await Promise.race([
        this.ready,
        new Promise<void>((_, reject) => {
          timer = window.setTimeout(() => reject(new Error(`tunnel is not up${this.error ? ` (${this.error})` : ""}; it keeps trying`)), 20000);
        }),
      ]);
    } finally {
      window.clearTimeout(timer);
    }
  }

  /** One request through the node's own router. */
  async http(method: string, path: string, body?: string, headers?: Record<string, string>): Promise<HttpResult> {
    // The tab with the link sends every tab's changes, so it counts them.
    if (this.role !== "leader" || method === "GET" || method === "HEAD") return this.ask(method, path, body, headers);
    this.writes++;
    try {
      return await this.ask(method, path, body, headers);
    } finally {
      this.writes--;
      this.wroteAt = Date.now();
    }
  }

  /** Whether an answer from the node is on its way. */
  get waiting(): boolean {
    return this.pending.size > 0;
  }

  private async ask(method: string, path: string, body?: string, headers?: Record<string, string>): Promise<HttpResult> {
    // A direct path answers without the relay; anything else waits for it.
    const viaDirect = this.role === "leader" && !!this.direct.get(this.nodeOfPath(path))?.token;
    if (!viaDirect) await this.waitUp();
    if (this.role === "follower") {
      const id = crypto.randomUUID();
      const p = new Promise<unknown>((resolve, reject) => {
        const timer = window.setTimeout(() => {
          if (this.followerPending.delete(id)) reject(new Error("request timed out: the connection's tab did not answer"));
        }, 25000);
        this.followerPending.set(id, { resolve, reject, timer });
      });
      this.post({ t: "req", id, from: this.tabId, body: { method, path, body, headers } });
      return (await p) as HttpResult;
    }
    const node = this.nodeOfPath(path);
    const d = this.direct.get(node);
    if (d?.url && d.token) {
      try {
        const h = new Headers(headers ?? {});
        h.set("x-aspen-token", d.token);
        if (body !== undefined && !h.has("content-type")) h.set("content-type", "application/json");
        const r = await fetch(`${d.url}${path}`, { method, headers: h, body });
        if (r.status === 401) {
          // The node no longer knows this token (it restarted): drop it,
          // answer this request over the relay, and let the next probe
          // mint a fresh one. Before, the dead token was kept and every
          // direct call failed until it expired, up to a day (the 2026-10
          // quality pass).
          d.token = null;
          this.directDown(node);
        } else {
          const ct = r.headers.get("content-type") ?? undefined;
          const texty = !ct || ct.startsWith("application/json") || ct.startsWith("text/");
          // A piece of a file (206) can cut a character in two: keep its bytes.
          if (texty && r.status !== 206) return { status: r.status, content_type: ct, body: await r.text(), direct: true };
          const buf = new Uint8Array(await r.arrayBuffer());
          return { status: r.status, content_type: ct, body_b64: b64e(buf), direct: true };
        }
      } catch {
        // A network failure, not an HTTP status: the path is gone; the
        // relay answers this one and the probe tries again in 30 s.
        this.directDown(node);
      }
    }
    // The direct path failed or there was none: the relay answers, once up.
    if (this.checkNode() || viaDirect) await this.waitUp();
    const id = crypto.randomUUID();
    const p = new Promise<unknown>((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      window.setTimeout(() => {
        if (this.pending.delete(id)) {
          // Say so where the operator looks: the link is up but the node
          // does not answer through it.
          // One that also sent nothing else since has dropped the link.
          if (!this.checkNode(20_000)) {
            this.error = NOT_ANSWERING;
            this.emit();
          }
          reject(new Error("request timed out: the node did not answer through the relay"));
        }
      }, 20000);
    });
    try {
      this.sendSealed({ t: "api_req", id, op: "http", agent: "", body: { method, path, body: body ?? null, headers: headers ?? {} } });
    } catch (e) {
      this.pending.delete(id);
      throw e;
    }
    return (await p) as HttpResult;
  }

  /** Subscribe to a session's live events (the node's `sub` frame), or to
   *  what changes (`CHANGES`). */
  subscribe(agent: string, onEvent: (ev: unknown) => void, onEnd: () => void): () => void {
    const id = crypto.randomUUID();
    if (this.role === "follower") {
      this.followerSubs.set(id, { onEvent, onEnd });
      void this.waitUp()
        .then(() => {
          if (this.role === "follower") return this.post({ t: "sub", id, from: this.tabId, agent });
          // This tab holds the link now: no other tab would answer.
          if (this.followerSubs.delete(id)) onEnd();
        })
        .catch(() => {
          this.followerSubs.delete(id);
          onEnd();
        });
      return () => {
        if (this.followerSubs.delete(id)) this.post({ t: "unsub", id, from: this.tabId });
      };
    }
    const path = agent === CHANGES ? "/api/changes" : `/api/agents/${encodeURIComponent(agent)}/events`;
    const dn = this.direct.get(this.nodeOfPath(path));
    if (dn?.url && dn.token) {
      // Straight to the node's events socket over wss (TLS.md §8).
      const url = `${dn.url.replace(/^http/, "ws")}${path}?token=${encodeURIComponent(dn.token)}`;
      let ws: WebSocket | null = null;
      let ended = false;
      try {
        ws = new WebSocket(url);
        ws.onmessage = (e: MessageEvent) => {
          try {
            onEvent(JSON.parse(String(e.data)));
          } catch {
            onEvent(String(e.data));
          }
        };
        ws.onclose = () => {
          if (!ended) {
            ended = true;
            onEnd();
          }
        };
        ws.onerror = () => ws?.close();
        return () => {
          ended = true;
          ws?.close();
        };
      } catch {
        // fall through to the relay
      }
    }
    this.subs.set(id, { onEvent, onEnd });
    void this.waitUp()
      .then(() => this.sendSealed({ t: "sub", id, agent }))
      .catch(() => {
        this.subs.delete(id);
        onEnd();
      });
    return () => {
      if (this.subs.delete(id)) {
        try {
          this.sendSealed({ t: "unsub", id });
        } catch {
          // link already gone
        }
      }
    };
  }
}

export const tunnel = new Tunnel();
