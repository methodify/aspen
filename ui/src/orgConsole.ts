// The console as an organization's (w-2bb3): when a controller serves the
// page, take a certificate from it, keep it renewed, and bring the tunnel
// up through the organization's relay. See grove.ts for the controller's
// calls and the checks on what it sends.

import { asOne, certConsole, discover, halfLife, lookAgainIn, Refusal, relayFor, send, session, signInUrl, standsWith, verifyIssued, type OrgTrust, type Session, type WellKnown } from "./grove";
import { setProfileMesh } from "./profiles";
import { certBody, createIdentity, forgetIdentity, loadConfig, loadIdentity, renewRequest, signedCall, saveConfig, saveIdentity, tunnel, type ConsoleIdentity, type NodeCert } from "./tunnel";

/** The controller serving this page, once `start` found one. */
export let controller: WellKnown | null = null;

/** Set once the person has signed out here, on the way to the sign-in page. */
let leaving = false;

/** Off to the controller's sign-in page: what waits on this never ends. */
function toSignIn(w: WellKnown): Promise<never> {
  if (!leaving) location.assign(signInUrl(w));
  return new Promise<never>(() => {});
}

const asOnePerson = asOne(() => session(controller!.api), { signIn: () => toSignIn(controller!), change: () => startOver() });

/** Call the controller as the signed-in person: `f` gets its address and
 *  the token a change needs. Sends the browser to sign in when they are
 *  signed out, and starts over when someone else has signed in. */
export async function asPerson<T>(f: (api: string, csrf: string, person: Session["person"]) => Promise<T>): Promise<T> {
  const w = controller;
  if (!w) throw new Error("no controller serves this console");
  return asOnePerson((s) => {
    // This console's certificate is one person's: it never asks as another.
    if (standsWith(tunnel.actsFor(w.org), s) === "change") return startOver();
    return f(w.api, s.csrf, s.person);
  });
}

/** Sign out: the controller ends the session and revokes this browser's
 *  certificate. Then this page closes its link, forgets its keys, and goes
 *  to sign in. Other tabs see the keys go, and follow (`watchPerson`). */
export async function signOut(): Promise<never> {
  const w = controller!;
  const a = await asPerson((api, csrf) => send<{ sign_in?: string }>(`${api}/api/v1/sign-out`, csrf));
  leaving = true;
  tunnel.stop();
  forgetIdentity();
  // Back to the console's start: whoever signs in next may be someone else.
  location.replace(signInUrl({ api: w.api, sign_in: a.sign_in || w.sign_in }, location.pathname));
  return new Promise<never>(() => {});
}

/** A certificate from the controller for this browser's console identity
 *  (a new identity when it has none for this organization, when its own is
 *  another person's, or when the controller says the name is taken). Sends the browser to sign in when
 *  the person isn't signed in. */
export async function renewAtController(w: WellKnown): Promise<ConsoleIdentity> {
  const s = await session(w.api);
  if (!s) return toSignIn(w);
  let id = loadIdentity();
  if (!id || (id.org && id.org.id !== w.org) || (!id.org && id.cert)) id = createIdentity();
  // A key that acted for someone else never acts for this person.
  if (standsWith(certBody(id.cert)?.person ?? null, s) === "change") id = createIdentity();
  for (let attempt = 0; ; attempt++) {
    try {
      const b = await certConsole(w.api, s.csrf, renewRequest(id, undefined, w.org), signedCall(id, w.org, w.api, "/cert/console"));
      const c = b.cert as NodeCert;
      if (b.org.id !== w.org || c.mesh !== w.org) throw new Error(`the controller sent a certificate for ${c.mesh}, not ${w.org}`);
      if (c.node !== id.node || c.ed_public !== id.ed_public || c.x_public !== id.x_public) throw new Error("the controller sent a certificate for other keys");
      const issuers = b.issuers ?? [];
      if (!verifyIssued(c, b.org.root_public, issuers)) throw new Error("the controller's certificate doesn't verify against its root");
      const org: OrgTrust = {
        id: w.org,
        name: b.org.name || w.name || w.org,
        api: w.api,
        sign_in: w.sign_in || "/sign-in",
        root_public: b.org.root_public,
        issuers,
        relays: b.relays ?? [],
        revocations: b.revocations ?? null,
      };
      id = { ...id, cert: c, org, relay: org.relays[0] ?? null, known: id.known ?? {} };
      saveIdentity(id);
      return id;
    } catch (e) {
      if (e instanceof Refusal) {
        if (e.code === "signed_out") return toSignIn(w);
        if (attempt === 0 && (e.code === "name_taken" || e.code === "bad_name")) {
          id = createIdentity();
          continue;
        }
      }
      throw e;
    }
  }
}

function expired(c: NodeCert | null | undefined): boolean {
  const b = certBody(c);
  return !b || Date.now() / 1000 > b.not_after;
}

/** Whether to replace a certificate now: half its life or more is gone. */
function due(c: NodeCert): boolean {
  const b = certBody(c);
  return !b || Date.now() / 1000 >= halfLife(b);
}

/** The session at the controller; undefined when it didn't say. */
const whoIsThere = (w: WellKnown) => session(w.api).catch(() => undefined);

/** This page shows, and acts for, someone who isn't signed in any more:
 *  close the link, and start over. `start` takes it from there. */
function startOver(): Promise<never> {
  tunnel.stop();
  location.reload();
  return new Promise<never>(() => {});
}

/** Renew for an open page, which goes on only for the same person. */
async function renewOpen(w: WellKnown): Promise<ConsoleIdentity> {
  const before = tunnel.actsFor(w.org);
  const id = await renewAtController(w);
  const now = certBody(id.cert)?.person;
  return before && now && now.id !== before.id ? startOver() : id;
}

/** Someone else can sign in, in another tab or window, while this one is
 *  open. Look when the person comes back to it, when another tab stores
 *  another identity, and every 5 minutes. */
function watchPerson(w: WellKnown): void {
  let at = 0;
  let busy = false;
  const look = async (least: number) => {
    if (busy || Date.now() - at < least || !tunnel.actsFor(w.org)) return;
    busy = true;
    const now = await whoIsThere(w);
    at = Date.now();
    busy = false;
    const does = standsWith(tunnel.actsFor(w.org), now);
    if (does === "change") void startOver();
    if (does === "sign_in") {
      tunnel.stop();
      void toSignIn(w);
    }
  };
  const back = () => {
    if (document.visibilityState === "visible") void look(2_000);
  };
  document.addEventListener("visibilitychange", back);
  window.addEventListener("focus", back);
  window.addEventListener("pageshow", back);
  window.addEventListener("storage", (e) => {
    if (e.key?.endsWith("console.identity")) void look(0);
  });
  window.setInterval(() => void look(60_000), 300_000);
}

/** Keep an open console's certificate current. A certificate ends with the
 *  person's session when that is sooner than its usual life, so it can be
 *  short: look when it is half gone, not at a fixed interval. */
function keepRenewed(w: WellKnown): void {
  // The end of a certificate that a renewal didn't make longer.
  let ends = 0;
  const look = async () => {
    const cur = loadIdentity()?.cert;
    const b = certBody(cur);
    const now = Date.now() / 1000;
    if (cur && b && due(cur) && (b.not_after !== ends || now >= ends)) {
      try {
        const next = certBody((await renewOpen(w)).cert);
        // Link again only for a certificate that lasts longer.
        if (next && next.not_after > b.not_after) void tunnel.start();
        else ends = next?.not_after ?? 0;
      } catch {
        // asked again at the next look
      }
    }
    again();
  };
  const again = () => {
    const b = certBody(loadIdentity()?.cert);
    const wait = b ? lookAgainIn(b, Date.now() / 1000, b.not_after === ends) : 30;
    window.setTimeout(() => void look(), wait * 1000);
  };
  again();
}

/** Find the controller; when there is one, make sure this console holds a
 *  current certificate from it, point the tunnel at its relay, and keep
 *  the certificate renewed. False when no controller serves the page. */
export async function start(): Promise<boolean> {
  const w = await discover();
  if (!w) return false;
  controller = w;
  setProfileMesh(w.org);
  let id = loadIdentity();
  if (!id?.org || id.org.id !== w.org || !id.cert || expired(id.cert) || due(id.cert)) id = await renewAtController(w);
  else {
    const does = standsWith(certBody(id.cert)?.person ?? null, await whoIsThere(w));
    if (does === "sign_in") return toSignIn(w);
    if (does === "change") id = await renewAtController(w);
  }
  const relay = id.org?.relays[0];
  if (!relay) throw new Error(`${w.name || w.org}'s controller names no relay`);
  const cfg = loadConfig();
  saveConfig({ enabled: true, relay: relayFor(relay), node: cfg.node || "", auto: cfg.auto ?? true, ...(cfg.chosen ? { chosen: true } : {}) });
  tunnel.orgRenew = () => renewOpen(w);
  keepRenewed(w);
  watchPerson(w);
  return true;
}
