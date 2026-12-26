import { expect, it } from "vitest";
import { keyText, newKey, parseKey, publicHalf } from "./recoveryKey";

// The same key as in aspen-wire/src/recovery.rs.
const secret = Uint8Array.from({ length: 32 }, (_, i) => i + 1);

it("writes and reads a key as a node does", () => {
  expect(keyText(secret)).toBe("0410-6105-0R3G-G28A-1C60-T3GF-208H-44RM-2MB1-E60S-38DH-R78Y-3WG6-B8GJ");
  expect(publicHalf(secret)).toBe("B6N8vBQgk8i3VdwbEOhstCY3StFqqFPtC9/AsrhtHHw=");
  expect(parseKey(keyText(secret).toLowerCase().replaceAll("-", " "))).toEqual(secret);
  const k = newKey();
  expect(parseKey(keyText(k))).toEqual(k);
});

it("says what's wrong with one", () => {
  const t = keyText(secret);
  expect(() => parseKey(t.slice(0, -1))).toThrow("55");
  expect(() => parseKey(t.replace(/^./, (c) => (c === "4" ? "5" : "4")))).toThrow("wrong");
  expect(() => parseKey(`U${t.slice(1)}`)).toThrow("U");
});
