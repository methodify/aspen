// The console as an organization's (w-2bb3): when a controller serves the
// page, take a certificate from it, keep it renewed, and bring the tunnel
// up through the organization's relay. See grove.ts for the controller's
// calls and the checks on what it sends.

import { certConsole, discover, Refusal, relayFor, session, signInUrl, verifyIssued, type OrgTrust, type WellKnown } from "./grove";
import { setProfileMesh } from "./profiles";
import { certBody, createIdentity, loadConfig, loadIdentity, renewRequest, signedCall, saveConfig, saveIdentity, tunnel, wantsRenewal, type ConsoleIdentity, type NodeCert } from "./tunnel";

/** The controller serving this page, once `start` found one. */
export let controller: WellKnown | null = null;

/** Off to the controller's sign-in page: what waits on this never ends. */
function toSignIn(w: WellKnown): Promise<never> {
  location.assign(signInUrl(w));
  return new Promise<never>(() => {});
}

/** A certificate from the controller for this browser's console identity
 *  (a new identity when it has none for this organization, or when the
 *  controller says the name is taken). Sends the browser to sign in when
 *  the person isn't signed in. */
export async function renewAtController(w: WellKnown): Promise<ConsoleIdentity> {
  const s = await session(w.api);
  if (!s) return toSignIn(w);
  let id = loadIdentity();
  if (!id || (id.org && id.org.id !== w.org) || (!id.org && id.cert)) id = createIdentity();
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

/** Find the controller; when there is one, make sure this console holds a
 *  current certificate from it, point the tunnel at its relay, and keep
 *  the certificate renewed. False when no controller serves the page. */
export async function start(): Promise<boolean> {
  const w = await discover();
  if (!w) return false;
  controller = w;
  setProfileMesh(w.org);
  let id = loadIdentity();
  if (!id?.org || id.org.id !== w.org || !id.cert || expired(id.cert) || wantsRenewal(id.cert)) id = await renewAtController(w);
  const relay = id.org?.relays[0];
  if (!relay) throw new Error(`${w.name || w.org}'s controller names no relay`);
  const cfg = loadConfig();
  saveConfig({ enabled: true, relay: relayFor(relay), node: cfg.node || "", auto: cfg.auto ?? true });
  tunnel.orgRenew = () => renewAtController(w);
  // Past half its life, renew and link again with the new certificate.
  window.setInterval(() => {
    const cur = loadIdentity();
    if (!cur?.cert || !wantsRenewal(cur.cert)) return;
    void renewAtController(w)
      .then(() => tunnel.start())
      .catch(() => {});
  }, 10 * 60_000);
  return true;
}
