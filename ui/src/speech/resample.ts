// The microphone's samples as the speech model hears them: 16,000 a second,
// 16 bits each. A browser gives 44,100 or 48,000 (Firefox refuses to give
// another rate), so what is above the model's range is filtered out first.

export const RATE = 16_000;
/** Zero crossings of the filter on each side. */
const SIDE = 16;
/** Places in the filter's table for each sample in. */
const FINE = 512;

export class Resampler {
  private step: number;
  /** One side of the filter. */
  private filter: Float32Array;
  private reach: number;
  /** Samples not used up, and where in them the next one out is centered. */
  private held: Float32Array;
  private at: number;

  constructor(from: number) {
    this.step = from / RATE;
    // A little below half of the lower rate, so the filter's slope ends there.
    const cut = Math.min(1, RATE / from) * 0.92;
    this.reach = Math.ceil(SIDE / cut);
    this.filter = Float32Array.from({ length: this.reach * FINE + 2 }, (_, i) => {
      const x = i / FINE;
      if (x >= this.reach) return 0;
      const t = Math.PI * x * cut;
      return cut * (0.5 + 0.5 * Math.cos((Math.PI * x) / this.reach)) * (t === 0 ? 1 : Math.sin(t) / t);
    });
    this.held = new Float32Array(this.reach);
    this.at = this.reach;
  }

  /** The samples that are ready after these. */
  push(more: Float32Array): Int16Array {
    const all = new Float32Array(this.held.length + more.length);
    all.set(this.held);
    all.set(more, this.held.length);
    const out: number[] = [];
    while (this.at + this.reach < all.length) {
      const first = Math.max(0, Math.floor(this.at) - this.reach + 1);
      const last = Math.floor(this.at) + this.reach;
      let v = 0;
      for (let i = first; i <= last; i++) {
        const place = Math.abs(i - this.at) * FINE;
        const j = Math.floor(place);
        const w = this.filter[j]!;
        v += all[i]! * (w + (this.filter[j + 1]! - w) * (place - j));
      }
      out.push(Math.round(Math.max(-1, Math.min(1, v)) * 32767));
      this.at += this.step;
    }
    const drop = Math.max(0, Math.floor(this.at) - this.reach);
    this.held = all.slice(drop);
    this.at -= drop;
    return Int16Array.from(out);
  }

  /** What the filter still holds back at the end. */
  end(): Int16Array {
    return this.push(new Float32Array(this.reach + 1));
  }
}
