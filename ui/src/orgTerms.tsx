/** Terms of an organization that wait for a node's owner (docs/MESHES.md).
 *  They're accepted in a shell on the node, never here: an organization's
 *  controller can serve this console. So the card says what changes and
 *  which command to run. */
import type { OrgTerms } from "./api";

const day = (ts: number) => new Date(ts * 1000).toISOString().slice(0, 10);

export function OpenTerms({ org, node, open, refused }: { org: string; node: string; open: OrgTerms["open"]; refused?: string | null }) {
  return (
    <div className="org-terms">
      {open && open.words.length > 0 && (
        <ul>
          {open.words.map((w) => (
            <li key={w}>{w}</li>
          ))}
        </ul>
      )}
      {open?.note && <p>{org}'s administrators add: “{open.note}”</p>}
      {refused ? (
        <p>{org} doesn't renew {node}'s certificate until you accept. When the certificate ends, {node}'s links to the organization's nodes stop.</p>
      ) : open?.accept_by ? (
        <p>
          {open.required
            ? `Accept them by ${day(open.accept_by)}. After that, ${org} doesn't renew ${node}'s certificate until you do.`
            : `${org} asks you to accept them by ${day(open.accept_by)}.`}
        </p>
      ) : null}
      {open && open.unknown.length > 0 ? (
        <p>
          {node}'s release of Aspen doesn't know these terms: {open.unknown.join(", ")}. Update Aspen on {node} first.
        </p>
      ) : open ? (
        <p>
          To accept them, run <code>{open.command}</code> in a shell on {node}.
        </p>
      ) : (
        <p>
          To read them, run <code>aspen terms</code> in a shell on {node}.
        </p>
      )}
    </div>
  );
}
