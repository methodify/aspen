import { afterEach, describe, expect, it, vi } from "vitest";
import { halfLife, lookAgainIn, session, standsWith } from "./grove";

// As the controller signs one: `not_before` is set back 300 seconds.
const cert = (at: number, life: number) => ({ not_before: at - 300, not_after: at + life });

describe("when an open console renews its certificate", () => {
  it("leaves the clock slack out of the life", () => {
    expect(halfLife(cert(1000, 60))).toBe(1030);
    expect(halfLife(cert(1000, 86400))).toBe(1000 + 43200);
  });
  it("looks before a short one ends, and every 10 minutes for a long one", () => {
    expect(lookAgainIn(cert(1000, 60), 1000)).toBe(30);
    expect(lookAgainIn(cert(1000, 480), 1000)).toBe(240);
    expect(lookAgainIn(cert(1000, 86400), 1000)).toBe(600);
    expect(lookAgainIn(cert(1000, 60), 5000)).toBe(30);
  });
  it("waits for the end of one that a renewal can't make longer", () => {
    expect(lookAgainIn(cert(1000, 400), 1250, true)).toBe(150);
    expect(lookAgainIn(cert(1000, 400), 1400, true)).toBe(5);
  });
});

describe("a console and who is signed in", () => {
  const ana = { id: "p-ana" };
  const as = (id: string) => ({ person: { id, name: id } });
  it("acts only for the person who is signed in", () => {
    expect(standsWith(ana, as("p-ana"))).toBe("keep");
    expect(standsWith(ana, as("p-bo"))).toBe("change");
    expect(standsWith(ana, null)).toBe("sign_in");
  });
  it("goes on while the controller doesn't say", () => {
    expect(standsWith(ana, undefined)).toBe("keep");
    expect(standsWith(null, as("p-bo"))).toBe("keep");
  });
});

describe("a controller that asks to slow down", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });
  it("is asked again after the time it gives", async () => {
    vi.useFakeTimers();
    const slow = () => new Response(JSON.stringify({ error: "slow_down", message: "", retry_after: 7 }), { status: 429 });
    const f = vi.fn().mockImplementationOnce(async () => slow()).mockImplementation(async () => new Response("", { status: 401 }));
    vi.stubGlobal("fetch", f);
    const got = session("https://controller.example");
    await vi.advanceTimersByTimeAsync(6900);
    expect(f).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(200);
    expect(await got).toBe(null);
    expect(f).toHaveBeenCalledTimes(2);
  });
  it("isn't asked again for another refusal", async () => {
    const f = vi.fn(async () => new Response(JSON.stringify({ error: "too_many", message: "no" }), { status: 429 }));
    vi.stubGlobal("fetch", f);
    await expect(session("https://controller.example")).rejects.toThrow("no");
    expect(f).toHaveBeenCalledTimes(1);
  });
});
