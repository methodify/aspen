// The runtime choices for a picker (claude, codex, agy). On this node, a
// runtime it can't run is greyed with the reason: not installed, or agy
// below the version Aspen needs. Other nodes' runtimes aren't known here,
// so their choices stay open and the node refuses at start if it must.

import { useAppData } from "./App";
import type { Harness } from "./api";

const RUNTIMES: Harness[] = ["claude", "codex", "agy"];

/** Each runtime, how to say it, and why it can't be used, if so. */
export function useRuntimes(here = true): { id: Harness; label: string; why: string | null }[] {
  const { node } = useAppData();
  const known = here ? node?.harnesses : undefined;
  return RUNTIMES.map((h) => {
    const info = known?.find((k) => k.name === h);
    const why = !known ? null : !info ? `${h} is not installed on ${node?.node}` : (info.unusable ?? null);
    return { id: h, label: why ? `${h} (not available)` : h, why };
  });
}

export function RuntimeOptions({ here = true }: { here?: boolean }) {
  return (
    <>
      {useRuntimes(here).map((r) => (
        <option key={r.id} value={r.id} disabled={!!r.why} title={r.why ?? undefined}>
          {r.label}
        </option>
      ))}
    </>
  );
}
