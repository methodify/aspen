/** What an organization asks of a node (docs/MESHES.md): its terms, and the
 *  versions its fleet notice names.
 *
 *  They're accepted in a shell on the node, never here: an organization's
 *  controller can serve this console. So the card says what changes and
 *  which command to run. */
import { useState } from "react";
import { api, type OrgFleet, type OrgTerms } from "./api";
import { ErrorBar } from "./components";
import { runtimeName } from "./signIn";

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

const programName = (what: string) => (what === "aspen" ? "Aspen" : runtimeName(what));

/** The newer versions an organization asks for. Under its `managed` terms
 *  the node updates by itself, so there's nothing to click. */
export function FleetNotice({ org, node, notice, refused, onDone }: { org: string; node: string; notice: OrgFleet | null; refused?: string | null; onDone: () => unknown }) {
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const update = async (what: string) => {
    setBusy(what);
    setError(null);
    try {
      if (what === "aspen") {
        // The release must be known before the node can drain toward it.
        await api.checkUpdate();
        await api.requestUpdate("quiet");
      } else await api.runtimeUpdate(node, what);
      await onDone();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  };
  const byHand = notice && !notice.managed && !notice.from_image;
  return (
    <div className="org-terms">
      {notice?.items.map((i) => (
        <p key={i.what} className="org-fleet-item">
          <span>
            {programName(i.what)} {i.installed}: {org} asks for {i.wants} or later.
          </span>
          {i.state ? (
            <span className="mono-meta">{i.state === "waiting" ? `updates when ${node} is quiet` : "updating"}</span>
          ) : (
            byHand && (
              <button className="btn sm" disabled={busy !== null} onClick={() => void update(i.what)} aria-label={`Update ${programName(i.what)} on ${node}`}>
                {busy === i.what ? "Starting…" : "Update"}
              </button>
            )
          )}
        </p>
      ))}
      {notice?.items.map((i) =>
        i.failed && !i.state ? (
          <p key={`${i.what} failed`} role="status">
            {i.failed.rolled_back ? `Aspen ${i.failed.to} didn't start, so ${node} went back to ${i.installed}.` : `The last update to Aspen ${i.failed.to} failed${i.failed.error ? `: ${i.failed.error}` : "."}`}
          </p>
        ) : null,
      )}
      {notice?.note && <p>{org}'s administrators add: “{notice.note}”</p>}
      {notice?.from_image ? (
        <p>{node} runs from an image, so a new image brings the update.</p>
      ) : notice?.managed ? (
        <p>{org} decides when {node} updates, by the terms you accepted. {node} does it by itself{notice.urgent ? " within minutes" : ""}.</p>
      ) : null}
      {refused ? (
        <p>{org} doesn't renew {node}'s certificate until then. When the certificate ends, {node}'s links to the organization's nodes stop.</p>
      ) : notice?.by ? (
        <p>
          {notice.required
            ? `Update by ${day(notice.by)}. After that, ${org} doesn't renew ${node}'s certificate until you do.`
            : `${org} asks for this by ${day(notice.by)}.`}
        </p>
      ) : null}
      <ErrorBar error={error} />
    </div>
  );
}
