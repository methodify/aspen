import { describe, expect, it } from "vitest";
import { RATE, Resampler } from "./resample";

function tone(hz: number, rate: number, seconds = 1): Float32Array {
  return Float32Array.from({ length: rate * seconds }, (_, i) => 0.5 * Math.sin((2 * Math.PI * hz * i) / rate));
}
function run(from: number, sound: Float32Array, piece: number): number[] {
  const r = new Resampler(from);
  const out: number[] = [];
  for (let i = 0; i < sound.length; i += piece) out.push(...r.push(sound.slice(i, i + piece)));
  out.push(...r.end());
  return out;
}
const loud = (v: number[]) => Math.sqrt(v.reduce((a, b) => a + (b / 32767) ** 2, 0) / v.length);

describe("Resampler", () => {
  for (const from of [48_000, 44_100, 16_000, 8_000]) {
    it(`keeps a voice's tone as it is, from ${from}`, () => {
      const out = run(from, tone(440, from), 2048);
      expect(Math.abs(out.length - RATE)).toBeLessThan(4);
      const want = tone(440, RATE);
      const mid = out.slice(1000, 15_000);
      const off = mid.map((v, i) => v - want[i + 1000]! * 32767);
      expect(loud(off)).toBeLessThan(0.004);
    });
  }
  it("leaves out what the model can't hear, which would sound like something else", () => {
    // 11 kHz would come out as 5 kHz.
    expect(loud(run(48_000, tone(11_000, 48_000), 2048))).toBeLessThan(0.002);
  });
  it("gives the same whatever the size of the pieces", () => {
    const s = tone(1000, 44_100, 0.5);
    expect(run(44_100, s, 128)).toEqual(run(44_100, s, 5000));
  });
});
