/** decodeURIComponent that never throws: a malformed `%` sequence in a
 *  URL (a pasted or truncated link) comes back as written instead of
 *  crashing the console (the 2026-10 quality pass). */
export function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** Save something the console holds as a file. */
export function saveBlob(blob: Blob, name: string) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
}
