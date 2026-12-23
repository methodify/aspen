// Loose matching for a list that filters as you type: the typed characters
// in order, with anything between them, so `sopafi` finds
// `some/path/to/a/file.md`. The node's file search scores the same way
// (`in_order` in artifacts.rs).

/** How well `typed` matches `text`, or null when it doesn't. A character
 *  counts for more at the start of a word or right after the one before it,
 *  so the words you had in mind win over letters scattered around. */
export function inOrder(typed: string, text: string): number | null {
  const q = [...typed.toLowerCase()];
  const chars = [...text];
  const low = chars.map((c) => c.toLowerCase());
  let at = 0;
  for (const c of low) if (at < q.length && c === q[at]) at++;
  if (!q.length || at < q.length) return null;
  const none = -Infinity;
  // best[j]: the best score with the last typed character on low[j].
  let best: number[] = [];
  q.forEach((t, i) => {
    let before = i === 0 ? 0 : none;
    best = low.map((c, j) => {
      const beside = i > 0 && j > 0 ? best[j - 1]! : none;
      const starts = j === 0 || !/[\p{L}\p{N}]/u.test(chars[j - 1]!) || (/\p{Lu}/u.test(chars[j]!) && /\p{Ll}/u.test(chars[j - 1]!));
      const here = c === t ? Math.max(before, beside + 9) + 1 + (starts ? 8 : 0) : none;
      before = Math.max(before, beside);
      return here;
    });
  });
  return best.reduce((a, b) => Math.max(a, b), none);
}
