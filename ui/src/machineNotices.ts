// When a machine notice ends, as you pick it and as the console says it
// (docs/SERVICING.md §8f).

export type Ends = "1h" | "4h" | "day" | "24h" | "7d" | "at" | "never";

export const ENDS: { id: Ends; label: string }[] = [
  { id: "1h", label: "in 1 hour" },
  { id: "4h", label: "in 4 hours" },
  { id: "day", label: "at the end of today" },
  { id: "24h", label: "in 24 hours" },
  { id: "7d", label: "in 7 days" },
  { id: "at", label: "at a time you pick" },
  { id: "never", label: "when you retract it" },
];

/** The end in epoch seconds; null for none, undefined when `at` isn't a
 *  time still to come. */
export function endOf(ends: Ends, at: string, now: Date): number | null | undefined {
  const s = now.getTime() / 1000;
  if (ends === "never") return null;
  if (ends === "day") return new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1).getTime() / 1000;
  if (ends === "at") {
    const t = new Date(at).getTime() / 1000;
    return t > s ? t : undefined;
  }
  return s + { "1h": 3600, "4h": 4 * 3600, "24h": 86400, "7d": 7 * 86400 }[ends];
}

/** "until 17:00" today, else with the date. */
export function untilWord(expires: number | null, now: Date): string {
  if (expires === null) return "until you retract it";
  const d = new Date(expires * 1000);
  const time = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === now.toDateString() ? `until ${time}` : `until ${d.toLocaleDateString([], { month: "short", day: "numeric" })}, ${time}`;
}
