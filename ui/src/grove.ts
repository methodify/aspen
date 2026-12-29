// The console served by an organization's controller (w-2bb3; the
// controller's docs/SIGN_IN.md, "Consoles"). The page finds the controller
// by asking for `.well-known/aspen-grove` one level above its own directory.
// A node's console and GitHub Pages answer 404 there, and nothing here runs.
// Signed in at the controller, the console takes a certificate from
// `POST /cert/console` and reaches the organization's nodes through its
// relay. Trust comes only from that bundle: the root, the issuer
// statements, and the newest revocation notice.

import { ed25519 } from "@noble/curves/ed25519";
import { p256 } from "@noble/curves/p256";
import { sha256 } from "@noble/hashes/sha2";
import { hosted } from "./profiles";

/** A signed document (aspen-wire `Signed`): the signature covers the
 *  context string followed by the payload. */
export interface Signed {
  payload: string;
  issuer: string;
  sig: string;
}

/** The well-known document, as `aspen login` reads it (grove.rs
 *  `WellKnown`), plus `sign_in`. */
export interface WellKnown {
  org: string;
  name?: string;
  api: string;
  sign_in?: string;
  /** The version of the API for the console's own views of the
   *  organization (orgApi.ts); absent, it has pages of its own only. */
  console_api?: number;
  /** What the controller itself runs. */
  controller?: { version?: string; commit?: string; core?: string };
}

/** What the console keeps from a controller: where it is, and the trust
 *  material from its last bundle. */
export interface OrgTrust {
  id: string;
  name: string;
  api: string;
  sign_in: string;
  root_public: string;
  issuers: Signed[];
  relays: string[];
  revocations?: Signed | null;
}

export interface Session {
  person: { id: string; name: string; email?: string };
  csrf: string;
  org: { id: string; name: string };
  sign_in: string;
}

/** A controller's refusal: `{"error": code, "message": text}`. */
export class Refusal extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
  ) {
    super(message || `the controller refused (${status}): ${code}`);
  }
}

const te = new TextEncoder();
export const CERT_V2_CTX = "aspen-cert-v2\0";
const ISSUER_CTX = "aspen-issuer-v1\0";
const CLOCK_SLACK = 300;

function b64d(s: string): Uint8Array {
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

function hex(b: Uint8Array): string {
  return Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
}

/** The id a document names when the root signs it: `root:` and the start
 *  of the key's SHA-256. */
export function rootId(rootPublic: string): string {
  return `root:${hex(sha256(b64d(rootPublic))).slice(0, 16)}`;
}

/** The issuer key algorithms this console verifies (aspen-wire
 *  `ISSUER_ALGS`): `p256` for a key a key vault holds (w-9c76). */
export const ISSUER_ALGS = ["ed25519", "p256"];

/** Check `s` over the context and payload with `publicKey`, a key of
 *  `alg`. A P-256 key is a compressed point (33 bytes) and its signature
 *  ECDSA over SHA-256, 64 bytes `r || s` with a low `s`, as Rust checks. */
function check(s: Signed, ctx: string, publicKey: Uint8Array, alg = "ed25519"): boolean {
  try {
    const p = b64d(s.payload);
    const c = te.encode(ctx);
    const msg = new Uint8Array(c.length + p.length);
    msg.set(c);
    msg.set(p, c.length);
    if (alg === "ed25519") return ed25519.verify(b64d(s.sig), msg, publicKey);
    if (alg === "p256") {
      if (publicKey.length !== 33) return false;
      return p256.verify(b64d(s.sig), sha256(msg), publicKey, { lowS: true, prehash: false, format: "compact" });
    }
    return false;
  } catch {
    return false;
  }
}

function parse<T>(s: Signed): T | null {
  try {
    return JSON.parse(new TextDecoder().decode(b64d(s.payload))) as T;
  } catch {
    return null;
  }
}

interface IssuerStatement {
  id: string;
  public: string;
  alg: string;
  uses: string[];
  not_before: number;
  not_after: number;
}

/** What an issuer key may sign, by context (aspen-wire `use_for`). */
function useFor(ctx: string): string | null {
  if (ctx === CERT_V2_CTX) return "cert";
  if (ctx === "aspen-roles-v1\0") return "roles";
  if (ctx === "aspen-revoke-v1\0") return "notice";
  return null;
}

/** Verify and parse a document signed by the root, or by an issuer key a
 *  root-signed statement vouches for, for this use, at `now`
 *  (aspen-wire `Signed::open_with`). Null when it doesn't verify. */
export function openWith<T>(s: Signed, ctx: string, rootPublic: string, issuers: Signed[], now: number): T | null {
  const root = b64d(rootPublic);
  if (s.issuer === rootId(rootPublic)) return check(s, ctx, root) ? parse<T>(s) : null;
  const want = useFor(ctx);
  if (!want) return null;
  const st = issuers
    .filter((i) => i.issuer === rootId(rootPublic) && check(i, ISSUER_CTX, root))
    .map((i) => parse<IssuerStatement>(i))
    .filter((i): i is IssuerStatement => !!i && i.id === s.issuer)
    .sort((a, b) => b.not_after - a.not_after)[0];
  if (!st) return null;
  if (now + CLOCK_SLACK < st.not_before || now > st.not_after) return null;
  if (!st.uses.includes(want) || !ISSUER_ALGS.includes(st.alg)) return null;
  return check(s, ctx, b64d(st.public), st.alg) ? parse<T>(s) : null;
}

/** The certificate fields this check reads (tunnel.ts `NodeCert`). */
interface CertLike {
  mesh: string;
  node: string;
  ed_public: string;
  x_public: string;
  v2?: Signed | null;
  issuer_statement?: Signed | null;
}

interface Body {
  v: number;
  org: string;
  kind: string;
  name: string;
  ed_public: string;
  x_public: string;
  person?: { id: string; name: string } | null;
  not_before: number;
  not_after: number;
  serial: string;
  issuer: string;
}

/** A version 2 certificate signed by an issuer the root vouches for
 *  (aspen-wire `NodeCert::verify_with`): the body matches the
 *  certificate, names its issuer, is of a kind with a person (or a
 *  service without one), and stands now. */
export function verifyIssued(c: CertLike, rootPublic: string, issuers: Signed[], now = Math.floor(Date.now() / 1000)): boolean {
  if (!c.v2) return false;
  const known = c.issuer_statement ? [...issuers, c.issuer_statement] : issuers;
  const b = openWith<Body>(c.v2, CERT_V2_CTX, rootPublic, known, now);
  if (!b) return false;
  if (b.v !== 2 || b.org !== c.mesh || b.name !== c.node || b.ed_public !== c.ed_public || b.x_public !== c.x_public) return false;
  if (b.issuer !== c.v2.issuer) return false;
  const kindOk = ["node", "console", "workspace"].includes(b.kind) ? !!b.person : b.kind === "service" && !b.person;
  if (!kindOk) return false;
  return now + CLOCK_SLACK >= b.not_before && now <= b.not_after;
}

/** Whether a revocation notice names this certificate's serial or key. */
export function revoked(c: CertLike, trust: OrgTrust, now = Math.floor(Date.now() / 1000)): boolean {
  if (!trust.revocations) return false;
  const n = openWith<{ mesh: string; revoked: string[] }>(trust.revocations, "aspen-revoke-v1\0", trust.root_public, trust.issuers, now);
  if (!n || n.mesh !== trust.id) return false;
  const serial = c.v2 ? parse<Body>(c.v2)?.serial : undefined;
  const fp = hex(sha256(b64d(c.ed_public)));
  return n.revoked.some((r) => r === serial || r === fp);
}

// ── the controller over http ────────────────────────────────────────────

/** The controller serving this page, or null (a node's console, GitHub
 *  Pages, or a build that isn't hosted). */
export async function discover(): Promise<WellKnown | null> {
  if (!hosted || typeof location === "undefined") return null;
  try {
    const r = await fetch(new URL("../.well-known/aspen-grove", location.href).toString(), { cache: "no-store", credentials: "same-origin" });
    if (!r.ok) return null;
    const w = (await r.json()) as WellKnown;
    return typeof w?.org === "string" && typeof w?.api === "string" ? w : null;
  } catch {
    return null;
  }
}

async function refusal(r: Response): Promise<Refusal> {
  let code = "";
  let message = "";
  try {
    const v = (await r.json()) as { error?: string; message?: string };
    code = v.error ?? "";
    message = v.message ?? "";
  } catch {
    // no body
  }
  return new Refusal(r.status, code, message);
}

/** Fetch from the controller; when it asks this address to slow down
 *  (429 `slow_down`), wait as long as it says and ask again, twice. */
async function ask(url: string, init: RequestInit): Promise<Response> {
  for (let tries = 0; ; tries++) {
    const r = await fetch(url, init);
    if (r.status !== 429 || tries === 2) return r;
    const v = (await r.clone().json().catch(() => ({}))) as { error?: string; retry_after?: number };
    if (v.error !== "slow_down") return r;
    await new Promise((ok) => setTimeout(ok, Math.min(Math.max(v.retry_after ?? 5, 1), 30) * 1000));
  }
}

/** When a certificate from the controller is half gone. Its life leaves out
 *  the slack `not_before` is set back by, which is longer than the whole
 *  life of a short one. */
export function halfLife(b: { not_before: number; not_after: number }): number {
  const from = Math.min(b.not_before + CLOCK_SLACK, b.not_after);
  return from + (b.not_after - from) / 2;
}

/** Seconds until an open console looks at its certificate again: at half its
 *  life, at least 30 seconds and at most 10 minutes from now. One that ends
 *  with the person's session (`ends`) can't be made longer, so the console
 *  waits for its end. */
export function lookAgainIn(b: { not_before: number; not_after: number }, now: number, ends = false): number {
  if (ends) return Math.min(Math.max(b.not_after - now, 5), 600);
  return Math.min(Math.max(halfLife(b) - now, 30), 600);
}

/** The person signed in at the controller, or null when signed out. */
export async function session(api: string): Promise<Session | null> {
  const r = await ask(`${api}/session`, { credentials: "include", cache: "no-store" });
  if (r.status === 401) return null;
  if (!r.ok) throw await refusal(r);
  return (await r.json()) as Session;
}

/** What a console does about who is signed in at the controller. It acts for
 *  `acts`, by its certificate. `now` is the session: null when signed out,
 *  undefined when the controller didn't say, which stops nothing. */
export function standsWith(acts: { id: string } | null, now: Pick<Session, "person"> | null | undefined): "keep" | "sign_in" | "change" {
  if (!acts || now === undefined) return "keep";
  if (now === null) return "sign_in";
  return now.person.id === acts.id ? "keep" : "change";
}

/** Calls to the controller as one person, for as long as the page is open.
 *  The session is asked for once, and its token goes with every change. The
 *  token belongs to that session, so when someone else signs in from
 *  another tab the controller refuses it, and nothing is done in their
 *  name: `change` is called instead. The same person's new session is used
 *  from there on. */
export function asOne(
  ask: () => Promise<Session | null>,
  on: { signIn: () => Promise<never>; change: () => Promise<never> },
): <T>(f: (s: Session) => Promise<T>) => Promise<T> {
  let kept: Session | null = null;
  return async (f) => {
    for (let again = false; ; again = true) {
      const s: Session | null = kept ?? (await ask());
      if (!s) return on.signIn();
      kept = s;
      try {
        return await f(s);
      } catch (e) {
        if (!(e instanceof Refusal)) throw e;
        if (e.code === "signed_out") {
          kept = null;
          return on.signIn();
        }
        if (e.code !== "bad_form" || again) throw e;
        const now = await ask();
        if (now && now.person.id !== s.person.id) return on.change();
        kept = now;
      }
    }
  };
}

/** The bundle `POST /cert/console` answers with. */
export interface ConsoleBundle {
  cert: CertLike & { root_public: string; root_sig: string };
  issuers?: Signed[];
  revocations?: Signed | null;
  org: { id: string; name?: string; root_public: string };
  relays?: string[];
  renew_every?: number;
}

export async function certConsole(api: string, csrf: string, request: unknown, call: Signed): Promise<ConsoleBundle> {
  const r = await ask(`${api}/cert/console`, {
    method: "POST",
    credentials: "include",
    headers: { "content-type": "application/json", "x-csrf": csrf },
    body: JSON.stringify({ request, call }),
  });
  if (!r.ok) throw await refusal(r);
  return (await r.json()) as ConsoleBundle;
}

/** The person's workspace: a node the controller hosts for them. */
export interface Workspace {
  /** Its node's name on the relay. */
  name: string;
  state: "starting" | "running" | "stopping" | "stopped";
  /** Why it is in that state, for a person. */
  why?: string | null;
}

/** Whether the organization hosts workspaces, and the person's, if any. */
export interface Hosting {
  hosted: boolean;
  workspace: Workspace | null;
}

/** A machine that waits for approval, by the code its terminal shows. */
export interface WaitingMachine {
  code: string;
  name: string;
  kind: "node" | "service";
  service?: string | null;
  /** Its key, as its terminal prints it. */
  fingerprint: string;
  /** False when only an administrator may approve it. */
  may_approve: boolean;
}

export type Decided = { decided: "added" | "added_service" | "signed_in" | "denied"; name: string };

export async function read<T>(url: string): Promise<T> {
  const r = await ask(url, { credentials: "include", cache: "no-store" });
  if (!r.ok) throw await refusal(r);
  return (await r.json()) as T;
}

export async function send<T>(url: string, csrf: string, body: unknown = {}): Promise<T> {
  const r = await ask(url, {
    method: "POST",
    credentials: "include",
    headers: { "content-type": "application/json", "x-csrf": csrf },
    body: JSON.stringify(body),
  });
  if (!r.ok) throw await refusal(r);
  return (await r.json()) as T;
}

/** An entry that the organization's catalog didn't take. */
export interface CatalogRefusal {
  name: string;
  version: number;
  error: string;
}
/** Ask for changes in a library's catalog, as the signed-in person. */
export const askCatalog = (api: string, csrf: string, body: unknown) => send<{ refused?: CatalogRefusal[] }>(`${api}/catalog/console`, csrf, body);
export const hosting = (api: string) => read<Hosting>(`${api}/workspace`);
export const startWorkspace = (api: string, csrf: string) => send<Hosting>(`${api}/workspace/start`, csrf);
export const waitingMachine = (api: string, code: string) => read<WaitingMachine>(`${api}/device/pending?code=${encodeURIComponent(code)}`);
export const decideMachine = (api: string, csrf: string, code: string, decision: "approve" | "deny") =>
  send<Decided>(`${api}/device/decide`, csrf, { code, decision });

/** A code as the terminal prints it (`HBKQ-TZRM`), from however it was
 *  typed; "" until all 8 letters are there. */
export function machineCode(typed: string): string {
  const c = typed.toUpperCase().replace(/[^A-Z0-9]/g, "");
  return c.length === 8 ? `${c.slice(0, 4)}-${c.slice(4)}` : "";
}

/** Where to sign in: the controller's page, sent back to `here` after,
 *  which is this page unless said. */
export function signInUrl(w: { api: string; sign_in?: string }, here = location.pathname + location.search + location.hash): string {
  const path = w.sign_in || "/sign-in";
  const base = /^https?:/.test(path) ? path : `${w.api}${path}`;
  return `${base}${base.includes("?") ? "&" : "?"}next=${encodeURIComponent(here)}`;
}

/** A relay address for this page: `ws:` moves to `wss:` on an https page. */
export function relayFor(url: string): string {
  if (typeof location !== "undefined" && location.protocol === "https:" && url.startsWith("ws:")) return `wss:${url.slice(3)}`;
  return url;
}
