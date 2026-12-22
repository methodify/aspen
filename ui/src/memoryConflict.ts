import type { MemoryConflict } from "./api";

/** The words a memory conflict card uses. A copy a repo move kept beside
 *  its namesake is the same agent's on both sides, so the card names the
 *  two repos; a copy from sync or another node keeps "mine" and "theirs". */
export function conflictWords(c: MemoryConflict): { moved: boolean; mine: string; theirs: string; mineTitle: string; theirsTitle: string } {
  if (c.from_kind === "repo") {
    return {
      moved: true,
      mine: `keep #${c.handle}'s`,
      theirs: `use #${c.from}'s`,
      mineTitle: `Delete ${c.copy} and keep #${c.handle}'s ${c.rel}.`,
      theirsTitle: `Replace #${c.handle}'s ${c.rel} with ${c.copy}.`,
    };
  }
  return {
    moved: false,
    mine: "keep mine",
    theirs: "take theirs",
    mineTitle: "drop the incoming copy; keep this node's file",
    theirsTitle: "replace this node's file with the incoming copy",
  };
}
