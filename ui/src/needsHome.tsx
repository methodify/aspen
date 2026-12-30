// For an administrator whose console is on their own machine: what this view
// can't show there, and the way to the organization's machine (w-5371).
import { useEffect, useState } from "react";
import { api } from "./api";
import { usePoll } from "./hooks";
import { isAdmin, wouldLose } from "./ownMachine";
import { tunnel } from "./tunnel";

function Note({ what }: { what: string }) {
  const mesh = usePoll(api.mesh, 60000);
  const [stop, setStop] = useState(false);
  const home = mesh.data?.peers?.find((p) => p.whose === "service" && tunnel.present.includes(p.node))?.node;
  if (!home) return null;
  return (
    <p className="needs-home" role="note">
      {what} only on a machine of the organization's.{" "}
      <button type="button" className="btn sm" onClick={() => (wouldLose() ? setStop(true) : tunnel.switchTo(home))}>
        Switch to {home}
      </button>
      {stop && <span> First save or clear what you're writing on this page.</span>}
    </p>
  );
}

/** `what`: the start of the sentence, for example "You set up its backups". */
export function NeedsHome({ what }: { what: string }) {
  const [admin, setAdmin] = useState(false);
  const [, setTick] = useState(0);
  useEffect(() => tunnel.onChange(() => setTick((n) => n + 1)), []);
  const org = !!tunnel.orgPerson;
  useEffect(() => {
    let live = true;
    if (org) void isAdmin().then((is) => live && setAdmin(is));
    return () => {
      live = false;
    };
  }, [org]);
  return org && admin && tunnel.up && !tunnel.atHome ? <Note what={what} /> : null;
}
