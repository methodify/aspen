// One time someone speaks: their sound goes to the node in small pieces,
// and its answers carry the text so far. One call at a time; one that
// failed is sent again, and the node keeps only what it hadn't heard.

export interface How {
  live: boolean;
  language: string | null;
  verbatim: boolean;
}
export interface SayBody {
  id: string;
  how?: How;
  /** Where the sound starts, in bytes. */
  at?: number;
  sound?: string;
  end?: boolean;
  cancel?: boolean;
}
export interface SayAnswer {
  settled?: string;
  guess?: string;
  /** The model is still loading. */
  starting?: boolean;
  /** All of it, once it's done. */
  text?: string;
}
export interface Heard {
  settled: string;
  guess: string;
  starting: boolean;
}

/** Between two calls while someone speaks. */
const EVERY = 250;
/** The most sound in one call: 20 seconds. */
const MOST = 640_000;
const TRIES = 5;

export class Dictation {
  readonly id = crypto.randomUUID();
  private sound: Uint8Array[] = [];
  private have = 0;
  private sent = 0;
  private ended = false;
  private gone = false;
  private wake: (() => void) | null = null;
  /** The text, once `end` was called. It fails if there is none. */
  readonly text: Promise<string>;

  constructor(
    private how: How,
    private post: (b: SayBody) => Promise<SayAnswer>,
    private on: (h: Heard) => void,
    private every = EVERY,
  ) {
    this.text = this.run();
    // Whoever wants it asks; a canceled one has nobody.
    this.text.catch(() => {});
  }

  hear(samples: Int16Array): void {
    if (this.ended || samples.length === 0) return;
    const b = new Uint8Array(samples.length * 2);
    const v = new DataView(b.buffer);
    samples.forEach((s, i) => v.setInt16(i * 2, s, true));
    this.sound.push(b);
    this.have += b.length;
  }

  end(): void {
    this.ended = true;
    this.wake?.();
  }

  cancel(): void {
    if (this.gone) return;
    this.gone = true;
    this.wake?.();
    void this.post({ id: this.id, cancel: true }).catch(() => {});
  }

  private rest(ms: number): Promise<void> {
    return new Promise((done) => {
      const t = setTimeout(done, ms);
      this.wake = () => {
        clearTimeout(t);
        done();
      };
    });
  }

  private piece(): Uint8Array {
    const all = new Uint8Array(this.have);
    let at = 0;
    for (const p of this.sound) {
      all.set(p, at);
      at += p.length;
    }
    this.sound = [all];
    return all.subarray(this.sent, this.sent + MOST);
  }

  private async run(): Promise<string> {
    let failed = 0;
    for (;;) {
      if (this.gone) throw new Error("canceled");
      const piece = this.piece();
      const end = this.ended && this.sent + piece.length === this.have;
      let r: SayAnswer;
      try {
        r = await this.post({ id: this.id, how: this.how, at: this.sent, sound: b64(piece), end });
      } catch (e) {
        // The node said no: again would be the same.
        if (e instanceof Refused || ++failed === TRIES) throw e;
        await this.rest(300 * 2 ** failed);
        continue;
      }
      failed = 0;
      this.sent += piece.length;
      if (this.gone) throw new Error("canceled");
      if (r.text !== undefined) return r.text;
      this.on({ settled: r.settled ?? "", guess: r.guess ?? "", starting: !!r.starting });
      if (!this.ended) await this.rest(this.every);
    }
  }
}

/** An answer that is a no, and not a lost call. */
export class Refused extends Error {}

export function b64(bytes: Uint8Array): string {
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

/** What was said, put where the cursor was, with a space where one is
 *  missing. The text, and where the cursor goes. */
export function putIn(draft: string, from: number, to: number, said: string): { draft: string; at: number } {
  const before = draft.slice(0, from);
  const after = draft.slice(to);
  const words = said.trim();
  if (!words) return { draft, at: to };
  const a = before && !/[\s([{"'“‘/]$/.test(before) ? " " : "";
  const b = after && !/^[\s.,;:!?)\]}"'”’]/.test(after) ? " " : "";
  return { draft: before + a + words + b + after, at: (before + a + words).length };
}
