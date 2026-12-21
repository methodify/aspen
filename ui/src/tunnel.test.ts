import { describe, expect, it, vi } from "vitest";
import { certBody, fragmentFrame, Tunnel, wantsRenewal } from "./tunnel";

describe("fragmentFrame", () => {
  it("sends a small frame whole", () => {
    expect(fragmentFrame("{\"v\":1}", 16)).toEqual(["{\"v\":1}"]);
  });
  it("splits a big frame into pieces the node reassembles", () => {
    const frame = JSON.stringify({ v: 1, ciphertext: "A".repeat(1000) });
    const pieces = fragmentFrame(frame, 100);
    expect(pieces.length).toBe(Math.ceil(frame.length / 100));
    // The node's Reassembler keys on this prefix (federation.rs).
    for (const p of pieces) expect(p.startsWith("{\"frag\":")).toBe(true);
    const parts = pieces.map((p) => (JSON.parse(p) as { frag: { id: string; i: number; n: number; d: string } }).frag);
    expect(new Set(parts.map((f) => f.id)).size).toBe(1);
    expect(parts.every((f, i) => f.i === i && f.n === pieces.length)).toBe(true);
    expect(parts.map((f) => f.d).join("")).toBe(frame);
  });
});

describe("waiting for the link", () => {
  // The tunnel's private steps, as the socket handlers drive them.
  type Inner = { set(s: string): void; readyResolve: (() => void) | null; waitUp(): Promise<void>; stopped: boolean };
  const up = (t: Inner) => {
    t.set("up");
    t.readyResolve?.();
  };

  it("waits for the next link after a drop, instead of failing at once", async () => {
    vi.stubGlobal("window", globalThis);
    const t = new Tunnel() as unknown as Inner;
    t.set("connecting");
    up(t);
    await t.waitUp();
    t.set("down");
    let done = false;
    const p = t.waitUp().then(() => (done = true));
    await Promise.resolve();
    await Promise.resolve();
    expect(done).toBe(false);
    up(t);
    await p;
    expect(done).toBe(true);
    vi.unstubAllGlobals();
  });

  it("gives up after a while with the reason", async () => {
    vi.useFakeTimers();
    vi.stubGlobal("window", globalThis);
    const t = new Tunnel() as unknown as Inner;
    t.set("connecting");
    up(t);
    t.set("down");
    const p = t.waitUp();
    const check = expect(p).rejects.toThrow(/tunnel is not up/);
    await vi.advanceTimersByTimeAsync(21000);
    await check;
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });
});

describe("certificate renewal (Part 2 §5.4)", () => {
  const body = (nb: number, na: number) => ({
    v2: { payload: btoa(JSON.stringify({ kind: "console", not_before: nb, not_after: na, serial: "s1" })), issuer: "root:x", sig: "" },
  });
  const base = { mesh: "m", node: "console-a", ed_public: "", x_public: "", root_public: "", root_sig: "" };
  it("reads a version 2 body and leaves version 1 alone", () => {
    expect(certBody({ ...base, ...body(100, 200) })?.serial).toBe("s1");
    expect(certBody(base)).toBeNull();
  });
  it("asks at half life, and always for version 1", () => {
    const c = { ...base, ...body(1000, 2000) };
    expect(wantsRenewal(c, 1400)).toBe(false);
    expect(wantsRenewal(c, 1500)).toBe(true);
    expect(wantsRenewal(c, 5000)).toBe(true);
    expect(wantsRenewal(base, 0)).toBe(true);
    expect(wantsRenewal(null)).toBe(false);
  });
});
