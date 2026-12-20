// The runtime choices for a picker (claude, codex, agy). On this node, a
// runtime it can't run is greyed with the reason: not installed, or agy
// below the version Aspen needs. Other nodes' runtimes aren't known here,
// so their choices stay open and the node refuses at start if it must.

import { useAppData } from "./App";
import type { Harness } from "./api";

const RUNTIMES: Harness[] = ["claude", "codex", "agy"];

export function RuntimeOptions({ here = true }: { here?: boolean }) {
  const { node } = useAppData();
  const known = here ? node?.harnesses : undefined;
  return (
    <>
      {RUNTIMES.map((h) => {
        const info = known?.find((k) => k.name === h);
        const why = !known ? null : !info ? `${h} is not installed on this node` : (info.unusable ?? null);
        return (
          <option key={h} value={h} disabled={!!why} title={why ?? undefined}>
            {why ? `${h} (not available)` : h}
          </option>
        );
      })}
    </>
  );
}
