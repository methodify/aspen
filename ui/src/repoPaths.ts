// Paths in an agent's repo, as a console reads them: either separator,
// a Windows drive compared without case (PROPOSALS-2026-12-E).

/** `/`-separated, no trailing separator, without Windows' verbatim
 *  prefix (`\\?\C:\…` names the same folder as `C:\…`): for comparing. */
export function normPath(p: string): string {
  const plain = p.startsWith("\\\\?\\UNC\\") ? `\\\\${p.slice(8)}` : p.startsWith("\\\\?\\") ? p.slice(4) : p;
  return plain.replace(/\\/g, "/").replace(/\/+$/, "");
}

export function sepOf(p: string): string {
  return p.includes("\\") && !p.includes("/") ? "\\" : "/";
}

export function joinPath(dir: string, name: string): string {
  const sep = sepOf(dir);
  return dir.endsWith(sep) ? `${dir}${name}` : `${dir}${sep}${name}`;
}

/** `abs` under `root`, `/`-separated; null when outside. */
export function relOf(root: string, abs: string): string | null {
  const r = normPath(root);
  const a = normPath(abs);
  const fold = (s: string) => (/^[A-Za-z]:/.test(r) ? s.toLowerCase() : s);
  if (fold(a) === fold(r)) return "";
  return fold(a).startsWith(`${fold(r)}/`) ? a.slice(r.length + 1) : null;
}

/** A link inside a file, resolved against the file's folder. */
export function resolveRel(fileAbs: string, href: string): string {
  const sep = sepOf(fileAbs);
  const parts = normPath(fileAbs).split("/");
  parts.pop();
  for (const seg of decodeURI(href.split("#")[0].split("?")[0]).split("/")) {
    if (seg === "" || seg === ".") continue;
    if (seg === "..") {
      if (parts.length > 1) parts.pop();
    } else parts.push(seg);
  }
  const out = parts.join("/");
  return sep === "\\" ? out.replace(/\//g, "\\") : out;
}

export function baseName(p: string): string {
  return normPath(p).split("/").pop() || p;
}
