// The console moves from the organization's machine to the person's own when
// that one comes on (w-5371). The tab that holds the link decides, for every
// tab, since they share it. When the moment isn't right, it offers the move.
import { orgApi } from "./orgApi";
import { hosted } from "./profiles";
import { certBody, tunnel, type Still, type Tunnel } from "./tunnel";

const LOOK = 2_000;
/** On the relay this long before the console goes there. */
const SETTLED = 10_000;
/** Every tab quiet this long, and no change sent for as long. */
const QUIET = 4_000;
/** After a move by itself, the next is offered for this long: a laptop that
 *  sleeps and wakes doesn't pull the console back and forth. */
const APART = 600_000;
/** How long a hello counts, well within the 45 seconds after which a machine
 *  closes a link that says nothing. */
const FRESH = 20_000;
/** How soon to ask again for a project that wasn't there. */
const AGAIN = 10_000;
/** A machine without the open project gets this long to sync it. */
const SYNCS = 60_000;

/** The route, on a page with real paths and on one with them in the hash. */
export const routeNow = (): string => (hosted ? window.location.hash.slice(1) : window.location.pathname) || "/";

/** Pages that show what every machine of a person's has the same: they stay
 *  as they are when the console moves. Any other starts over. */
export const keepsPlace = (route: string): boolean => /^\/($|\?|(project|projects|boards|session|view|work|flow|org)(\/|\?|$))/.test(route);

/** Views where an administrator does what only the organization's machine
 *  lets them do. */
export const homeView = (route: string): boolean => /^\/(library|settings\/backup|mesh)(\/|\?|$)/.test(route);

export const projectOf = (route: string): string | null => {
  const m = /^\/project\/([^/?]+)/.exec(route);
  return m ? decodeURIComponent(m[1]) : null;
};

// ── how this tab is ─────────────────────────────────────────────────────

const written = new Set<HTMLElement>();
const TEXT = "textarea, input, [contenteditable]";

function typed(e: Event) {
  const el = e.target;
  if (!(el instanceof HTMLElement) || !el.matches(TEXT) || el.closest(".composer-box")) return;
  if (el instanceof HTMLInputElement && ["search", "checkbox", "radio", "range", "button", "submit"].includes(el.type)) return;
  written.add(el);
}

/** Text that someone wrote here and hasn't sent, outside a message box
 *  (which keeps its own). */
export function unsaved(): boolean {
  for (const el of written) {
    const text = el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement ? el.value : el.textContent;
    if (el.isConnected && text?.trim()) return true;
    written.delete(el);
  }
  return false;
}

/** `.talk` is there while someone speaks into the message box. */
const BUSY = "[role=dialog], [role=alertdialog], .modal, .talk";

/** Whether a dialog is open, or someone speaks into the message box. */
export const inDialog = (): boolean => !!document.querySelector(BUSY);

/** Notice what is written, for [`unsaved`] (main.tsx). */
export const watchWriting = () => document.addEventListener("input", typed, true);

let admin = false;

function tab(): Still {
  const route = routeNow();
  return { still: !inDialog() && !unsaved(), project: projectOf(route), needsHome: admin && homeView(route) };
}

/** Whether a move would lose what someone is writing: on a page that starts
 *  over with it. */
export const wouldLose = (): boolean => !keepsPlace(routeNow()) && unsaved();

// ── deciding ────────────────────────────────────────────────────────────

export interface Case {
  now: number;
  /** Someone attached to the organization's machine by name. */
  chosen: boolean;
  tabs: Still[];
  /** Since when every tab has been quiet, or 0. */
  quietSince: number;
  writes: number;
  wroteAt: number;
  /** When the console last moved by itself, or 0. */
  movedAt: number;
  /** The machine has every project that's open. */
  holds: boolean;
  /** Since when it's been on the relay. */
  since: number;
}

/** What to do about a machine of the person's that answers. `soon`: it goes
 *  by itself in a moment, so an offer now would be taken for them. */
export function decide(c: Case): "move" | "soon" | "offer" | "wait" {
  if (!c.holds && c.now - c.since < SYNCS) return "wait";
  const may = c.holds && !c.chosen && !c.tabs.some((t) => t.needsHome) && c.now - c.movedAt >= APART;
  if (!may || !c.quietSince) return "offer";
  return c.now - c.quietSince >= QUIET && c.writes === 0 && c.now - c.wroteAt >= QUIET ? "move" : "soon";
}

const read = (r: { status: number; body?: string }): unknown => (r.status === 200 && r.body ? (JSON.parse(r.body) as unknown) : null);

type Link = Pick<Tunnel, "leads" | "up" | "orgPerson" | "atHome" | "present" | "config" | "writes" | "wroteAt" | "waiting" | "moved" | "tabs" | "meet" | "http" | "askSide" | "takeSide" | "setOffer" | "refuses">;

export class Mover {
  /** Since when each name has been on the relay. */
  private since = new Map<string, number>();
  /** The person's own machines, and every name the controller was asked about. */
  private own = new Map<string, boolean>();
  private asked = new Set<string>();
  private quietSince = 0;
  private met: { node: string; projects: string; at: number; holds: boolean } | null = null;
  private busy = false;
  private readonly t: Link;
  private readonly machines: () => Promise<{ name: string; kind: string }[]>;

  constructor(t: Link, machines: () => Promise<{ name: string; kind: string }[]>) {
    this.t = t;
    this.machines = machines;
  }

  private on(now: number): string[] {
    const here = this.t.present.filter((n) => !n.startsWith("console-"));
    for (const n of [...this.since.keys()]) {
      if (here.includes(n)) continue;
      this.since.delete(n);
      // One that comes back may be another by then.
      this.asked.delete(n);
    }
    for (const n of here) if (!this.since.has(n)) this.since.set(n, now);
    return here.filter((n) => n !== this.t.config.node);
  }

  /** Whether `node` is the person's by its certificate, and has `projects`. */
  private async meet(node: string, projects: string[]): Promise<boolean | null> {
    const key = projects.join();
    const m = this.met;
    // What it has, it keeps. What it hasn't yet, it may get.
    if (m && m.node === node && m.projects === key && (m.holds || Date.now() - m.at < AGAIN)) return m.holds;
    this.met = null;
    if (certBody(await this.t.meet(node))?.person?.id !== this.t.orgPerson) return null;
    // Nor one that has the person's own mesh first: it answers no console of
    // the organization's.
    if (!(await this.t.askSide("/api/node"))) return null;
    const holds = !projects.length || (await this.asFar(projects));
    if (holds === null) return null;
    this.met = { node, projects: key, at: Date.now(), holds };
    return holds;
  }

  /** Whether the machine met has `projects` as far along as the
   *  organization's does. A machine makes a project's record from the role
   *  list at once, and its content comes after. */
  private async asFar(projects: string[]): Promise<boolean | null> {
    const both = async (path: string) => {
      const [here, there] = await Promise.all([this.t.http("GET", path), this.t.askSide(path)]);
      return there ? { here: read(here), there: read(there) } : null;
    };
    const boards = await both("/api/boards");
    if (!boards) return null;
    const at = (l: unknown, id: string) => (Array.isArray(l) ? (l as { id: string; updated_at: number }[]).find((b) => b.id === id)?.updated_at : undefined);
    for (const p of projects) {
      const [here, there] = [at(boards.here, p), at(boards.there, p)];
      // Not one of the organization's projects either: nothing to wait for.
      if (here === undefined) continue;
      if (there === undefined || there < here) return false;
      const work = await both(`/api/boards/${encodeURIComponent(p)}/work`);
      if (!work) return null;
      const count = (w: unknown) => ((w as { items?: unknown[] } | null)?.items ?? []).length;
      if (count(work.there) < count(work.here)) return false;
    }
    return true;
  }

  async look(): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    try {
      await this.turn();
    } catch {
      // looked at again in a moment
    } finally {
      this.busy = false;
    }
  }

  private async turn(): Promise<void> {
    const t = this.t;
    if (!t.leads) return;
    const here = this.on(Date.now());
    if (!t.up || !t.orgPerson || !t.atHome) {
      this.quietSince = 0;
      this.met = null;
      return t.setOffer(null);
    }
    if (here.some((n) => !this.asked.has(n))) {
      const l = await this.machines();
      this.own = new Map(l.filter((m) => m.kind !== "console").map((m) => [m.name, m.kind === "workspace"]));
      for (const n of here) this.asked.add(n);
    }
    const ready = here.filter((n) => this.own.has(n) && !t.refuses.has(n) && Date.now() - this.since.get(n)! >= SETTLED);
    if (!ready.length) return t.setOffer(null);
    const tabs = await t.tabs();
    if (tabs.every((x) => x.still)) this.quietSince ||= Date.now();
    else this.quietSince = 0;
    const projects = [...new Set(tabs.flatMap((x) => (x.project ? [x.project] : [])))].sort();
    let best: { node: string; holds: boolean } | null = null;
    // The one met last comes first, so that two don't take turns.
    ready.sort((a, b) => Number(b === this.met?.node) - Number(a === this.met?.node));
    for (const node of ready) {
      const holds = await this.meet(node, projects);
      if (holds === null) continue;
      best ??= { node, holds };
      if (!holds) continue;
      best = { node, holds };
      break;
    }
    if (!best) return t.setOffer(null);
    const does = decide({
      now: Date.now(),
      chosen: !!t.config.chosen,
      tabs,
      quietSince: this.quietSince,
      writes: t.writes,
      wroteAt: t.wroteAt,
      movedAt: t.moved?.byItself ? t.moved.at : 0,
      holds: best.holds,
      since: this.since.get(best.node) ?? Date.now(),
    });
    // An offer that's there already stays until the console goes.
    if (does === "soon") return;
    if (does === "move" && (await this.go(best.node, { chosen: false, byItself: true }))) return;
    t.setOffer(does === "wait" ? null : { node: best.node, workspace: !!this.own.get(best.node) });
  }

  /** Go to `node`, once what is asked for has its answer. */
  private async go(node: string, o: { chosen: boolean; byItself: boolean }): Promise<boolean> {
    const t = this.t;
    if ((this.met?.node !== node || Date.now() - this.met.at > FRESH) && !(await t.meet(node))) return false;
    const until = Date.now() + (o.byItself ? 3_000 : 10_000);
    while (Date.now() < until && (t.writes > 0 || t.waiting)) await new Promise((ok) => setTimeout(ok, 50));
    // A change that began in the meantime isn't cut off for a move nobody asked for.
    if (o.byItself && (t.writes > 0 || (await t.tabs(150)).some((x) => !x.still) || t.writes > 0)) return false;
    this.met = null;
    this.quietSince = 0;
    return t.takeSide(o);
  }

  /** Someone selected it. */
  async pick(node: string): Promise<void> {
    while (this.busy) await new Promise((ok) => setTimeout(ok, 50));
    this.busy = true;
    try {
      // Theirs is where the console goes by itself. Another is their choice.
      await this.go(node, { chosen: !this.own.has(node), byItself: false });
    } finally {
      this.busy = false;
    }
  }
}

let me: Promise<boolean> | null = null;
/** Whether the person is an administrator of the organization. */
export const isAdmin = (): Promise<boolean> =>
  (me ??= orgApi
    .me()
    .then((m) => m.admin)
    .catch(() => {
      me = null;
      return false;
    }));

/** Follow the relay for an organization's console (main.tsx). */
export function start(): void {
  tunnel.tab = tab;
  const m = new Mover(tunnel, async () => (await orgApi.machines()).machines);
  tunnel.onSwitch = (node) => void m.pick(node);
  void isAdmin().then((is) => (admin = is));
  window.setInterval(() => void m.look(), LOOK);
}
