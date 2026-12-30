import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type F = typeof import("./feed");
let f: F;
let on: { frame: (x: unknown) => void; end: () => void } | null;
let opened: number;
let doc: { hidden: boolean; on: Set<() => void>; addEventListener: (n: string, g: () => void) => void; removeEventListener: (n: string, g: () => void) => void };

beforeEach(async () => {
  vi.useFakeTimers();
  vi.stubGlobal("window", Object.assign(globalThis, { addEventListener: () => {}, removeEventListener: () => {} }));
  doc = {
    hidden: false,
    on: new Set(),
    addEventListener: (_n, g) => void doc.on.add(g),
    removeEventListener: (_n, g) => void doc.on.delete(g),
  };
  vi.stubGlobal("document", doc);
  vi.resetModules();
  f = await import("./feed");
  opened = 0;
  on = null;
  f.feedOpens((h) => {
    opened++;
    on = h;
    return () => {};
  });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const run = (ms: number) => vi.advanceTimersByTimeAsync(ms);
const show = (hidden: boolean) => {
  doc.hidden = hidden;
  for (const g of [...doc.on]) g();
};

describe("every", () => {
  it("asks as before when the node has no feed, and seldom tries for one", async () => {
    let n = 0;
    f.every(() => n++, 3000, ["needs"]);
    on!.end();
    await run(30_000);
    expect(n).toBe(11);
    expect(opened).toBeLessThanOrEqual(4);
  });

  it("asks on a change and once a minute while the feed is up", async () => {
    let n = 0;
    f.every(() => n++, 3000, ["needs"]);
    await run(0);
    on!.frame({ covered: ["needs"], changed: [] });
    await run(3000);
    // Once more when the feed came up, for what changed before it did.
    expect(n).toBe(2);
    await run(20_000);
    expect(n).toBe(2);
    on!.frame({ covered: ["needs"], changed: ["mail"] });
    await run(0);
    expect(n).toBe(2);
    on!.frame({ covered: ["needs"], changed: ["needs"] });
    await run(0);
    expect(n).toBe(3);
    for (let i = 0; i < 4; i++) {
      await run(20_000);
      on!.frame({ covered: ["needs"], changed: [] });
    }
    expect(n).toBe(4);
  });

  it("asks for a few changes in a row at once", async () => {
    let n = 0;
    f.every(() => n++, 15_000, ["boards"]);
    on!.frame({ covered: ["boards"], changed: [] });
    await run(1000);
    expect(n).toBe(2);
    on!.frame({ covered: ["boards"], changed: ["boards"] });
    await run(1000);
    expect(n).toBe(3);
  });

  it("over time asks no more often than its own interval", async () => {
    let n = 0;
    f.every(() => n++, 2000, ["agents"]);
    on!.frame({ covered: ["agents"], changed: [] });
    for (let i = 0; i < 600; i++) {
      on!.frame({ covered: ["agents"], changed: ["agents"] });
      await run(100);
    }
    expect(n).toBeLessThanOrEqual(35);
    expect(n).toBeGreaterThanOrEqual(30);
  });

  it("never waits longer than its own interval, whatever came before", async () => {
    let at = 0;
    f.every(() => (at = Date.now()), 10_000, ["boards"]);
    on!.frame({ covered: ["boards"], changed: [] });
    for (let i = 0; i < 40; i++) {
      await run(700);
      on!.frame({ covered: ["boards"], changed: ["boards"] });
      const said = Date.now();
      await run(10_000);
      expect(at).toBeGreaterThanOrEqual(said);
      await run((i * 1700) % 9000);
    }
  });

  it("asks again for a change that came while it was asking", async () => {
    const answers: (() => void)[] = [];
    f.every(() => new Promise<void>((ok) => answers.push(ok)), 1000, ["work"]);
    await run(0);
    on!.frame({ covered: ["work"], changed: ["work"] });
    await run(5000);
    expect(answers.length).toBe(1);
    answers[0]();
    await run(0);
    expect(answers.length).toBe(2);
  });

  it("goes back to asking when the feed ends or falls silent", async () => {
    let n = 0;
    f.every(() => n++, 5000, ["boards"]);
    on!.frame({ covered: ["boards"], changed: [] });
    await run(3000);
    const up = n;
    on!.end();
    await run(500);
    expect(n).toBe(up);
    await run(500);
    expect(opened).toBe(2);
    await run(20_000);
    expect(n).toBeGreaterThanOrEqual(up + 4);
    on!.frame({ covered: ["boards"], changed: [] });
    await run(6000);
    const again = n;
    await run(50_000);
    expect(n).toBe(again);
    await run(20_000);
    expect(opened).toBe(3);
  });

  it("asks for a topic the node can't vouch for as before", async () => {
    let n = 0;
    f.every(() => n++, 3000, ["needs"]);
    on!.frame({ covered: ["agents"], changed: [] });
    await run(9000);
    expect(n).toBe(4);
  });

  it("waits with a hidden page's views, but not with what notifies", async () => {
    let quiet = 0;
    let loud = 0;
    f.every(() => quiet++, 2000, ["agents"]);
    f.every(() => loud++, 3000, ["mail"], { hidden: true });
    on!.frame({ covered: ["agents", "mail"], changed: [] });
    await run(4000);
    show(true);
    const [q, l] = [quiet, loud];
    on!.frame({ covered: ["agents", "mail"], changed: ["agents", "mail"] });
    await run(5000);
    expect([quiet, loud]).toEqual([q, l + 1]);
    show(false);
    await run(0);
    expect(quiet).toBe(q + 1);
  });

  it("stops", async () => {
    let n = 0;
    const stop = f.every(() => n++, 1000, ["agents"]);
    await run(0);
    stop();
    await run(5000);
    expect(n).toBe(1);
  });
});
