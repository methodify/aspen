// A change to an organization's library, on its way to the signed catalog
// (docs/LIBRARIES.md). A node asks the controller for its own person. The
// organization's machines act for nobody, so there the console asks, with
// the session of the person signed in to the controller.

import type { CatalogAsk } from "./api";
import { askCatalog, Refusal, type CatalogRefusal } from "./grove";
import { asPerson, controller } from "./orgConsole";
import { certBody, loadIdentity, tunnel, type CertBody } from "./tunnel";

/** Why this console can't hand the request over, or null when it can.
 *  `node` is the certificate of the node that wrote the request, as this
 *  console verified it: another member's machine could name hashes of its
 *  own choice. */
export function cantAsk(ask: CatalogAsk, org: string | null, node: Pick<CertBody, "kind"> | null, name: string): string | null {
  const own = "To have it listed, open the library on your own node, or in the console that your organization's controller serves.";
  if (ask.asks === "nobody") return `${name} doesn't ask for you. ${own}`;
  if (!org || org !== ask.org) return `This console can't ask ${ask.org}'s controller. ${own}`;
  if (node?.kind !== "service") return `${name} isn't one of the organization's own machines. ${own}`;
  return null;
}

/** What the catalog didn't take, for a person; null when it's nothing they
 *  can do something about. A withdrawal of a version that it never listed
 *  is done already. */
export function notTaken(refused: CatalogRefusal[]): string | null {
  const l = refused.filter((r) => r.error !== "unknown_version");
  if (!l.length) return null;
  const said = l.slice(0, 3).map((r) =>
    r.error === "other_hash"
      ? `The catalog already lists another text as ${r.name} version ${r.version}. Publish yours as a new version.`
      : `The catalog didn't take ${r.name} version ${r.version} (${r.error}).`,
  );
  return [...said, ...(l.length > 3 ? [`And ${l.length - 3} more.`] : [])].join(" ");
}

/** Whether the organization keeps no catalogs, so nothing is checked. */
const none = (e: unknown) => e instanceof Refusal && (e.code === "catalog_off" || ((e.status === 404 || e.status === 405) && !e.code));

/** Send what a change needs to the controller, when it's this console that
 *  asks. Throws with the reason when the catalog won't have the change. */
export async function passOn(ask: CatalogAsk | null | undefined): Promise<void> {
  if (!ask || ask.asks === "node") return;
  const node = tunnel.nodeCert();
  const why = cantAsk(ask, controller?.org ?? null, certBody(node), node?.node ?? "The node");
  if (why) throw new Error(why);
  const me = certBody(loadIdentity()?.cert)?.person;
  const refused: CatalogRefusal[] = [];
  try {
    await asPerson(async (api, csrf, person) => {
      // Someone else signed in to the controller in this browser since.
      if (me && person.id !== me.id) throw new Error(`This browser is signed in as ${person.name}, and this console acts for ${me.name}. Sign in as ${me.name}, and ask again.`);
      for (const r of ask.requests ?? []) refused.push(...((await askCatalog(api, csrf, r)).refused ?? []));
    });
  } catch (e) {
    if (none(e)) return;
    throw e;
  }
  const said = notTaken(refused);
  if (said) throw new Error(said);
}
