// What a listing says of files outside git. A node marks dotfiles and the
// ones git ignores with one flag, `hidden`; only a dotfile is hidden at
// first, because a project's output is often ignored and still what you
// came to see.
import type { FileEntry } from "./api";

export const IGNORED_WHY = "The repository's .gitignore leaves it out.";

export const isDotfile = (e: Pick<FileEntry, "name">): boolean => e.name.startsWith(".");

export const notInGit = (e: Pick<FileEntry, "name" | "hidden">): boolean => e.hidden && !isDotfile(e);

/** The folder itself is ignored, so everything in it is: said once. */
export function ignoredFolder(entries: Pick<FileEntry, "name" | "hidden">[] | undefined): boolean {
  const named = (entries ?? []).filter((e) => !isDotfile(e));
  return named.length > 0 && named.every(notInGit);
}
