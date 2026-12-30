import { describe, expect, it } from "vitest";
import { Dictation, putIn, Refused, type SayAnswer, type SayBody } from "./dictation";

const HOW = { live: true, language: "en", verbatim: false };
const bytes = (b: SayBody) => atob(b.sound ?? "").length;

/** A node that keeps what it hears, and may lose a call or its answer. */
function node(answer: (heard: number, b: SayBody) => SayAnswer, lose: (call: number) => "call" | "answer" | null = () => null) {
  let heard = 0;
  let calls = 0;
  const seen: SayBody[] = [];
  return {
    seen,
    post: async (b: SayBody): Promise<SayAnswer> => {
      const lost = lose(++calls);
      if (lost === "call") throw new Error("no answer");
      seen.push(b);
      expect(b.cancel || b.at! <= heard, "no gap").toBe(true);
      if (!b.cancel) heard = Math.max(heard, b.at! + bytes(b));
      if (lost === "answer") throw new Error("no answer");
      return answer(heard, b);
    },
  };
}

describe("Dictation", () => {
  it("sends each sample once, shows the text so far, and gives all of it at the end", async () => {
    const n = node((heard, b) => (b.end ? { text: `all ${heard}` } : { settled: `${heard}`, guess: "?" }));
    const shown: string[] = [];
    const d = new Dictation(HOW, n.post, (h) => shown.push(h.settled), 5);
    d.hear(new Int16Array(100));
    await new Promise((r) => setTimeout(r, 30));
    d.hear(new Int16Array(50));
    d.end();
    expect(await d.text).toBe("all 300");
    expect(n.seen.reduce((a, b) => a + bytes(b), 0)).toBe(300);
    expect(shown).toContain("200");
  });

  it("asks at once, before there is sound, so the model starts to load", () => {
    const n = node(() => ({ starting: true }));
    new Dictation(HOW, n.post, () => {}, 5).cancel();
    expect(n.seen[0]).toMatchObject({ at: 0, sound: "", end: false });
  });

  it("sends a lost piece again", async () => {
    for (const what of ["call", "answer"] as const) {
      const n = node((heard, b) => (b.end ? { text: `${heard}` } : {}), (c) => (c === 2 ? what : null));
      const d = new Dictation(HOW, n.post, () => {}, 1);
      d.hear(new Int16Array(10));
      d.end();
      expect(await d.text).toBe("20");
    }
  });

  it("asks again while the text isn't done", async () => {
    let asked = 0;
    const n = node((_, b) => (b.end && ++asked === 3 ? { text: "done" } : { starting: true }));
    const d = new Dictation(HOW, n.post, () => {}, 1);
    d.end();
    expect(await d.text).toBe("done");
  });

  it("stops at a no, and at a cancel", async () => {
    let calls = 0;
    const no = new Dictation(HOW, async () => (calls++, Promise.reject(new Refused("it's off"))), () => {}, 1);
    await expect(no.text).rejects.toThrow("it's off");
    expect(calls).toBe(1);
    const n = node(() => ({}));
    const d = new Dictation(HOW, n.post, () => {}, 1);
    d.cancel();
    await expect(d.text).rejects.toThrow("canceled");
    expect(n.seen.at(-1)).toMatchObject({ cancel: true });
  });

  it("sends a long wait's sound in parts", async () => {
    let first = true;
    const n = node((heard, b) => (b.end ? { text: `${heard}` } : {}), () => (first ? ((first = false), "call") : null));
    const d = new Dictation(HOW, n.post, () => {}, 1);
    d.hear(new Int16Array(500_000));
    d.end();
    expect(await d.text).toBe("1000000");
    expect(Math.max(...n.seen.map(bytes))).toBeLessThanOrEqual(640_000);
  });
});

describe("putIn", () => {
  it("adds a space only where one is missing", () => {
    expect(putIn("", 0, 0, " Hello there.")).toEqual({ draft: "Hello there.", at: 12 });
    expect(putIn("Look at", 7, 7, "this")).toEqual({ draft: "Look at this", at: 12 });
    expect(putIn("Look at ", 8, 8, "this")).toEqual({ draft: "Look at this", at: 12 });
    expect(putIn("ab", 1, 1, "x")).toEqual({ draft: "a x b", at: 3 });
    expect(putIn("Is it (), or not", 7, 7, "red")).toEqual({ draft: "Is it (red), or not", at: 10 });
  });
  it("replaces what was selected, and leaves the draft alone when nothing was said", () => {
    expect(putIn("one two three", 4, 7, "2")).toEqual({ draft: "one 2 three", at: 5 });
    expect(putIn("one two", 3, 7, "  ")).toEqual({ draft: "one two", at: 7 });
  });
});
