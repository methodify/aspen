// What a console-action notice (`trust_op`) says, for its card in Now →
// Needs you.

import type { Notice } from "./api";

/** The paths a console action was about: the lines of the body above its
 * last one. A notice from an older node has one line, and no detail. */
export function trustDetail(n: Pick<Notice, "body">): string[] {
  return (n.body ?? "").split("\n").slice(0, -1).filter((l) => l !== "");
}

/** The console that did it. The title starts with its name:
 * "@work-laptop added the repo stitch on macbook". */
export function trustConsole(n: Pick<Notice, "title">): string | null {
  return /^@([A-Za-z0-9._-]+) /.exec(n.title)?.[1] ?? null;
}

/** The commands that remove the consoles in `list`, ready to run. */
export function removeCommands(list: Pick<Notice, "title">[]): string[] {
  const names = new Set(list.map(trustConsole).filter((c): c is string => c !== null));
  return [...names].map((c) => `aspen consoles remove ${c}`);
}

/** Where the repo it was about opens, when the notice names one. */
export function trustRepoLink(n: Pick<Notice, "link">): string | null {
  return n.link?.startsWith("/mesh?node=") ? n.link : null;
}
