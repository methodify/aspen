import { describe, expect, it } from "vitest";
import { endOf, untilWord } from "./machineNotices";

describe("when a machine notice ends", () => {
  const now = new Date(2026, 11, 24, 15, 0, 0);
  const s = now.getTime() / 1000;
  it("counts from now, or to the end of the day", () => {
    expect(endOf("4h", "", now)).toBe(s + 4 * 3600);
    expect(endOf("day", "", now)).toBe(new Date(2026, 11, 25).getTime() / 1000);
    expect(endOf("never", "", now)).toBeNull();
  });
  it("takes only a time still to come", () => {
    expect(endOf("at", "2026-12-24T16:30", now)).toBe(s + 5400);
    expect(endOf("at", "2026-12-24T14:00", now)).toBeUndefined();
    expect(endOf("at", "", now)).toBeUndefined();
  });
  it("names the day only when it isn't today", () => {
    expect(untilWord(null, now)).toBe("until you retract it");
    expect(untilWord(s + 3600, now)).not.toContain(",");
    expect(untilWord(s + 86400, now)).toContain(",");
  });
});
