// The organization as its administrators see it (w-fc7e): the types and
// calls of the controller's `/api/v1/org…`, and the words for what they
// answer. The views are pages/orgAdmin.tsx, orgRules.tsx, and orgRecord.tsx.
import { asPerson, controller } from "./orgConsole";
import { read, Refusal, send } from "./grove";
import { machineStatus } from "./orgApi";
import type { Acts, Standing, OrgMachine, OrgWorkspace, WorkgroupAnswer } from "./orgApi";

/** An answer whose acts can need a sign-in from the last minutes. */
export interface NewActs extends Acts {
  new_sign_in: string[];
}

/** One setting of the workspaces, in seconds: what an administrator set,
 *  what counts now, and what the controller was set up with. */
export interface Setting {
  set: number | null;
  in_force: number;
  own: number;
}

export interface OrgAnswer extends NewActs {
  org: { id: string; name: string };
  counts: { people: number; cannot_sign_in: number; machines: number; services: number; projects: number; ownerless: number; workspaces: { kept: number; running: number } | null };
  settings: { version: number; idle_secs: Setting; unattended_secs: Setting } | null;
  keys: { id: string; alg: string; uses: string[]; from: string; until: string; fingerprint: string; in_use: boolean }[];
  address: { proxy_hops: number | null; yours: string | null };
  signed_again?: { lists: number };
}

export interface OrgPerson {
  id: string;
  name: string;
  email: string;
  /** The directory still has them. */
  active: boolean;
  admin: boolean;
  since: string;
  checked: string;
  machines: number;
  projects: number;
  /** Their workspace's state. */
  workspace: string | null;
}

export interface FleetMachine extends Acts, Standing {
  name: string;
  kind: string;
  added: string;
  renewed: string | null;
  fingerprint: string;
  sign_in: OrgMachine["sign_in"];
  runs: (NonNullable<OrgMachine["runs"]> & { agents?: number | null; older_running?: boolean; started?: string | null }) | null;
  person: { id: string; name: string; email: string } | null;
  signs: boolean;
  quiet_days: number | null;
  accepted: boolean | null;
  standing: string | null;
  behind: { what: string; has: string | null; wants: string }[];
}

export interface FleetMachinesAnswer {
  machines: FleetMachine[];
  show: string;
  shows: string[];
  of: number;
  export: string;
  may: string[];
}

export interface PersonAnswer {
  person: OrgPerson;
  machines: FleetMachine[];
  projects: { id: string; name: string; role: string; via: string | null; archived: boolean; library: boolean }[];
  workspace: OrgWorkspace | null;
}

export interface TermsAnswer extends NewActs {
  version: number;
  terms: { serial: number; values: Record<string, string>; accept_by: string | null; required: boolean; refuses: boolean; note: string; issued: string; digest: string } | null;
  choices: Record<string, string[]>;
  limits: string[];
  machines: { of: number; accepted: number };
}

export interface VersionsAnswer extends NewActs {
  version: number;
  notice: { serial: number; aspen: string | null; runtimes: Record<string, string>; by: string | null; urgent: boolean; required: boolean; note: string; issued: string } | null;
  runtimes: string[];
  standing: Record<string, number>;
  sent?: number;
}

export interface OrgProjectRow {
  id: string;
  name: string;
  created: string;
  members: number;
  owners: string[];
  archived: boolean;
  library?: boolean;
  /** Null on a project that isn't a library. */
  collection?: boolean | null;
}

export interface OrgProjectAnswer extends NewActs {
  project: { id: string; name: string; archived: boolean; archived_on: string | null; library: boolean; /** Everyone in the organization reads its published patterns. */ collection?: boolean | null };
  members: { person: string; name: string; email: string; role: string; active: boolean; via: { id: string; name: string } | null }[];
  signed: { serial: number };
}

export interface WorkspacesAnswer extends NewActs {
  hosted: boolean;
  workspaces: (Acts & { person: { id: string; name: string; email: string; active: boolean }; workspace: OrgWorkspace & { image?: string | null }; another_image: boolean })[];
  limits: { idle_secs: number; unattended_secs: number; retention_secs: number } | null;
  image: { now: string; own: string; set: boolean } | null;
  version?: number;
  stopped?: number;
}

export interface ResourcesAnswer {
  compares: boolean;
  findings: { kind: string; name: string; why: string; remove: string }[];
}

export interface AuditEvent {
  seq: number;
  at: string;
  kind: string;
  actor: { person?: string | null; device?: string | null; cert?: string | null } | null;
  fields: Record<string, unknown> | null;
}

export interface AuditAnswer {
  events: AuditEvent[];
  names: { id: string; name: string }[];
  older: number | null;
  kinds: string[];
  export: string;
  checkpoints: string;
  may: string[];
}

export interface AuditCheck {
  holds: boolean;
  problem: string | null;
  events?: number;
  checkpoints?: number;
  unverified?: number;
  covered?: number;
  outside?: boolean;
}

export interface AuditFilter {
  kind: string;
  person: string;
  project: string;
  from: string;
  to: string;
}

export interface DirectoryAnswer {
  asked: string;
  state: "found" | "not_asked" | "refused" | "failed" | string;
  groups: { id: string; name: string; mapped: boolean }[];
}

export interface NewSignIn {
  until: string | null;
  path: string;
}

const get = <T>(what: string) => asPerson((api) => read<T>(`${api}/api/v1/${what}`));
const act = <T>(what: string, body?: unknown) => asPerson((api, csrf) => send<T>(`${api}/api/v1/${what}`, csrf, body));
const at = encodeURIComponent;

export const auditQuery = (f: AuditFilter, before?: number | null): string => {
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries(f)) if (v.trim()) q.set(k, v.trim());
  if (before) q.set("before", String(before));
  const s = q.toString();
  return s ? `?${s}` : "";
};

export const orgAdmin = {
  overview: () => get<OrgAnswer>("org"),
  settings: (b: { version: number; idle_secs: number | null; unattended_secs: number | null }) => act<OrgAnswer>("org/settings", b),
  signAgain: () => act<OrgAnswer>("org/sign-again"),
  people: () => get<{ people: OrgPerson[] }>("org/people"),
  person: (id: string) => get<PersonAnswer>(`org/people/${at(id)}`),
  machines: (show: string) => get<FleetMachinesAnswer>(`org/machines?show=${at(show)}`),
  removeMachine: (name: string) => act<FleetMachinesAnswer>(`org/machines/${at(name)}/remove`),
  terms: () => get<TermsAnswer>("org/terms"),
  setTerms: (b: { version: number; values: Record<string, string>; accept_by: string | null; required: boolean; note: string }) => act<TermsAnswer>("org/terms", b),
  versions: () => get<VersionsAnswer>("org/fleet"),
  setVersions: (b: { version: number; aspen: string | null; runtimes: Record<string, string>; by: string | null; urgent: boolean; required: boolean; note: string }) => act<VersionsAnswer>("org/fleet", b),
  withdraw: (version: number) => act<VersionsAnswer>("org/fleet/withdraw", { version }),
  projects: () => get<{ projects: OrgProjectRow[] }>("org/projects"),
  project: (id: string) => get<OrgProjectAnswer>(`org/projects/${at(id)}`),
  giveOwner: (id: string, email: string) => act<OrgProjectAnswer>(`org/projects/${at(id)}/owner`, { email }),
  setArchived: (id: string, on: boolean) => act<OrgProjectAnswer>(`org/projects/${at(id)}/${on ? "archive" : "restore"}`),
  setCollection: (id: string, on: boolean) => act<OrgProjectAnswer>(`org/projects/${at(id)}/collection`, { on }),
  workspaces: () => get<WorkspacesAnswer>("org/workspaces"),
  setImage: (version: number, image: string | null) => act<WorkspacesAnswer>("org/workspaces/image", { version, image }),
  stopIdle: () => act<WorkspacesAnswer>("org/workspaces/stop-idle"),
  workspaceAct: (person: string, what: "stop" | "delete") => act<WorkspacesAnswer>(`org/workspaces/${at(person)}/${what}`),
  resources: () => get<ResourcesAnswer>("org/workspaces/resources"),
  audit: (f: AuditFilter, before?: number | null) => get<AuditAnswer>(`org/audit${auditQuery(f, before)}`),
  auditCheck: () => get<AuditCheck>("org/audit/check"),
  newSignIn: () => get<{ new_sign_in?: NewSignIn }>("session").then((s) => s.new_sign_in ?? null),
  directory: (q: string) => get<DirectoryAnswer>(`directory/groups?q=${at(q)}`),
  mapGroup: (group: string) => act<WorkgroupAnswer>("workgroups/map", { group }),
  syncGroup: (id: string) => act<WorkgroupAnswer & { read?: { joined: number; left: number } }>(`workgroups/${at(id)}/sync`),
};

/** A path on the controller, such as a file's. */
export const onController = (path: string) => `${controller?.api ?? ""}${path}`;

/** Where to sign in again, and come back to `next`. */
export function signInAgainUrl(api: string, path: string, next: string): string {
  return `${api}${path}${path.includes("?") ? "&" : "?"}next=${encodeURIComponent(next)}`;
}

/** Milliseconds that a new sign-in still counts for; 0 when there's none. */
export const freshFor = (s: NewSignIn | null, now = Date.now()): number => {
  const end = s?.until ? Date.parse(s.until) : NaN;
  return Number.isNaN(end) ? 0 : Math.max(0, end - now);
};

export const refusedFor = (e: unknown, code: string) => e instanceof Refusal && e.code === code;

// ── words ───────────────────────────────────────────────────────────────

export const many = (n: number, one: string, more: string) => `${n.toLocaleString()} ${n === 1 ? one : more}`;

const RUNTIME: Record<string, string> = { aspen: "Aspen", claude: "Claude Code", codex: "Codex", agy: "Antigravity" };
export const runtimeName = (r: string) => RUNTIME[r] ?? r;

const SHOW: Record<string, string> = { all: "All", behind: "Behind", quiet: "Not seen for 30 days", people: "People's machines", services: "Service machines", workspaces: "Workspaces" };
export const showWord = (s: string) => SHOW[s] ?? s;

const FLEET_KIND: Record<string, string> = { node: "machine", console: "browser", workspace: "workspace", service: "service machine" };
export const fleetKind = (k: string) => FLEET_KIND[k] ?? k;

const STANDING: Record<string, string> = {
  no_report: "sent no report",
  from_image: "updates with a new image",
  up_to_date: "up to date",
  updating: "updating",
  waiting: "waiting for a quiet moment",
  failed: "the update failed",
  not_seen: "not seen since you asked",
  will_update: "updates by itself",
  person: "waiting for its person",
};
export const standingWord = (s: string) => STANDING[s] ?? s;

/** What a machine reported, a line. */
export function fleetRuns(m: FleetMachine): string {
  if (m.kind === "console") return "";
  if (!m.runs) return "It sent no report.";
  const has = m.runs.runtimes.filter((r) => r.installed).map((r) => `${runtimeName(r.name)}${r.version ? ` ${r.version}` : ""}`);
  return [m.runs.aspen ? `Aspen ${m.runs.aspen}` : "", ...has, typeof m.runs.agents === "number" ? many(m.runs.agents, "agent running", "agents running") : ""].filter(Boolean).join(" · ");
}

/** "3 running", of the machines whose state is known: browsers aren't
 *  counted. */
export function runningCount(l: Standing[]): string {
  const known = l.filter((m) => m.kind !== "console").map(machineStatus).filter((s) => s !== null);
  return known.length ? `${known.filter((s) => s.tone === "on").length} running` : "";
}

/** What an administrator has to know about a machine, a line each. */
export function fleetSays(m: FleetMachine): string[] {
  const out: string[] = [];
  if (m.behind.length) out.push(`Behind: ${m.behind.map((b) => `${b.what} ${b.has ?? "unknown"}, and you ask for ${b.wants}`).join("; ")}.${m.standing ? ` ${cap(standingWord(m.standing))}.` : ""}`);
  else if (m.standing === "failed" || m.standing === "not_seen") out.push(`${cap(standingWord(m.standing))}.`);
  if (m.kind === "node" && m.accepted === false) out.push("Its person hasn't accepted the terms.");
  if (m.kind !== "console" && m.connected !== true && (m.quiet_days ?? 0) >= 30) out.push(`Not seen for ${many(m.quiet_days!, "day", "days")}.`);
  if (m.runs?.older_running) out.push("An agent there still runs an older version.");
  return out;
}

export const cap = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** A term, as a question, and what each value means. A term this console
 *  doesn't know shows as it's named. */
export const TERM: Record<string, { ask: string; values: Record<string, string> }> = {
  updates: { ask: "Who decides when a person's machine updates", values: { ask: "The machine's person", managed: "The organization" } },
  report: { ask: "What administrators see of a machine", values: { versions: "Versions", activity: "Versions, when Aspen started, and how many agents run" } },
  code_reads: { ask: "Whether people can share folders of code with a project", values: { allowed: "Yes, each folder that its person chooses", off: "No" } },
};
export const termAsk = (k: string) => TERM[k]?.ask ?? k;
export const termValue = (k: string, v: string) => TERM[k]?.values[v] ?? v;

/** The terms whose change people have to accept: the values that differ,
 *  without the limits, which apply by themselves. */
export const mustAccept = (now: Record<string, string>, then: Record<string, string>, limits: string[]) =>
  Object.keys(then).filter((k) => !limits.includes(k) && then[k] !== now[k]);

/** The terms in the order to show them: those this console knows, then
 *  any others. */
export const termOrder = (choices: Record<string, string[]>) => {
  const known = Object.keys(TERM);
  const place = (k: string) => (known.includes(k) ? known.indexOf(k) : known.length);
  return Object.keys(choices).sort((a, b) => place(a) - place(b));
};

/** The first value of each term, which counts while nothing is stated. */
export const firstValues = (choices: Record<string, string[]>) => Object.fromEntries(Object.entries(choices).map(([k, v]) => [k, v[0]]));

/** What the organization asks its machines to run, a sentence. */
export function asksFor(n: NonNullable<VersionsAnswer["notice"]>): string {
  const wants = [...(n.aspen ? [`Aspen ${n.aspen}`] : []), ...Object.entries(n.runtimes).map(([k, v]) => `${runtimeName(k)} ${v}`)];
  return `${wants.join(", ")} or newer${n.by ? `, by ${n.by}` : ""}${n.urgent ? ", marked urgent" : ""}`;
}

const EVENT: Record<string, string> = {
  "catalog.added": "added a pattern to a catalog",
  "catalog.refused": "refused a pattern for a catalog",
  "catalog.signed": "signed a catalog",
  "catalog.withdrawn": "withdrew a pattern from a catalog",
  "certificates.revoked": "revoked certificates",
  "console.added": "added a browser",
  "controller.start_failed": "couldn't start",
  "controller.started": "started",
  "controller.signed_again": "signed everything again",
  "cert.issued": "got a certificate",
  "device.added": "added a machine",
  "device.denied": "turned a machine away",
  "device.removed": "removed a machine",
  "device.signed_in": "signed in on a machine",
  "fleet.exported": "exported the list of machines",
  "fleet.published": "asked for versions",
  "fleet.withdrawn": "stopped asking for versions",
  "member.added": "added a person to a project",
  "member.removed": "removed a person from a project",
  "member.role_changed": "changed a person's role",
  "library.collection": "made a library a collection",
  "library.not_collection": "stopped a library being a collection",
  "notice.issued": "signed a list of removed machines",
  "person.deactivated": "can't use Aspen any more",
  "person.reactivated": "can use Aspen again",
  "person.signed_in": "signed in",
  "person.signed_out": "signed out",
  "project.archived": "archived a project",
  "project.created": "created a project",
  "project.restored": "restored a project",
  "renewal.refused": "was refused a renewal",
  "required.signed": "signed the list of required patterns",
  "roles.issued": "signed a project's roles",
  "session.ended": "had a sign-in ended",
  "settings.changed": "changed the settings",
  "standard.required": "required a pattern",
  "standard.not_required": "stopped requiring a pattern",
  "terms.accepted": "accepted the terms",
  "terms.published": "published the terms",
  "workgroup.created": "created a workgroup",
  "workgroup.deleted": "deleted a workgroup",
  "workgroup.member_added": "added a person to a workgroup",
  "workgroup.member_removed": "removed a person from a workgroup",
  "workgroup.owner_changed": "changed a workgroup's owners",
  "workgroup.renamed": "renamed a workgroup",
  "workgroup.role_given": "gave a workgroup a role",
  "workgroup.role_removed": "took a workgroup's role away",
  "workspace.container_removed": "removed a workspace's container",
  "workspace.deleted": "deleted a workspace",
  "workspace.others_may_start": "chose who can start a workspace",
  "workspace.started": "started a workspace",
  "workspace.stopped": "stopped a workspace",
  "workspace.volume_deleted": "deleted a workspace's files",
  "workspaces.stopped_for_image": "stopped idle workspaces for a new image",
};
export const eventWord = (kind: string) => EVENT[kind] ?? kind;

/** Who did it: a person, a machine, or the controller by itself. */
export function eventBy(e: AuditEvent, names: Map<string, string>): string {
  const id = e.actor?.person ?? e.actor?.device;
  return id ? (names.get(id) ?? id) : "The controller";
}

/** What an event carries, a pair each, with names for ids and days for
 *  times. */
export function eventFields(e: AuditEvent, names: Map<string, string>): [string, string][] {
  const say = (key: string, v: unknown): string => {
    if (v === null || v === undefined || v === "") return "";
    if (typeof v === "boolean") return v ? "yes" : "no";
    if (typeof v === "number") return /(_by|_at|^by|until|after|before)$/.test(key) && v > 1e9 && v < 1e11 ? new Date(v * 1000).toISOString().slice(0, 10) : String(v);
    if (typeof v === "string") return names.get(v) ?? v;
    if (Array.isArray(v)) return v.map((x) => say(key, x)).filter(Boolean).join(", ");
    return Object.entries(v as object)
      .map(([k, x]) => [k, say(k, x)])
      .filter(([, x]) => x)
      .map(([k, x]) => `${k} ${x}`)
      .join(", ");
  };
  return Object.entries(e.fields ?? {})
    .map(([k, v]): [string, string] => [k.replace(/_/g, " "), say(k, v)])
    .filter(([, v]) => v);
}

/** What the check of the record found. */
export function checkSays(c: AuditCheck): string {
  if (!c.holds) return `The record doesn't verify: ${c.problem ?? "the controller didn't say why"}`;
  const parts = [`All ${many(c.events ?? 0, "event", "events")} link to the one before.`];
  if (!c.checkpoints) parts.push("There's no signed checkpoint yet, so nothing outside the database confirms it.");
  else {
    parts.push(`${many(c.checkpoints, "signed checkpoint covers", "signed checkpoints cover")} the first ${(c.covered ?? 0).toLocaleString()}.`);
    if (c.unverified) parts.push(`${many(c.unverified, "checkpoint was", "checkpoints were")} signed with a key that the controller can't verify now.`);
    parts.push(c.outside ? "They match the copy kept outside the database." : "No copy of them is kept outside the database.");
  }
  return parts.join(" ");
}

const UNITS: [string, number][] = [["days", 86400], ["hours", 3600], ["minutes", 60]];
/** Seconds as a number and the largest unit that holds it whole. */
export function inUnit(secs: number): { n: string; unit: number } {
  const [, u] = UNITS.find(([, s]) => secs >= s && secs % s === 0) ?? UNITS[2];
  return { n: String(Math.max(1, Math.round(secs / u))), unit: u };
}
export const units = UNITS;
