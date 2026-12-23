// The Nodes panel's line on releases (docs/SERVICING.md), from what the
// nodes run now: a check's own answer goes stale once a node updates.

const count = (behind: number, of: number) => `${behind} of ${of} node${of === 1 ? "" : "s"} behind`;

/** With no newer release for the node the console talks to: up to date, or
 *  how many other nodes aren't. */
export function currentSummary(version: string, behind: number, of: number): string {
  return behind > 0 ? `v${version} · ${count(behind, of)}` : `up to date (v${version})`;
}

/** With a newer release than that node runs. */
export function newerSummary(newest: string, behind: number, of: number): string {
  return `v${newest} available · ${count(behind, of)}`;
}

/** What a check adds to the line: that every node is up to date, and the
 *  nodes it couldn't check. Null when the line says it all. */
export function checkSummary(behind: number, checked: number, failed: [string, string | undefined][]): string | null {
  const parts = [
    behind === 0 && failed.length === 0 && checked > 1 ? `all ${checked} nodes up to date` : null,
    failed.length > 0 ? `could not check ${failed.map(([n, why]) => (why ? `${n} (${why})` : n)).join(", ")}` : null,
  ].filter(Boolean);
  return parts.length > 0 ? parts.join(" · ") : null;
}
