import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { betterFallback, chooseNode, loadConfig, saveConfig, certBody, fragmentFrame, noNodeWord, Tunnel, wantsRenewal, isOwnFirst, ownFirst } from "./tunnel";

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

describe("tabs that share a link", () => {
  type Inner = {
    config: { relay: string; node: string; chosen?: boolean };
    id: { node: string };
    role: string;
    state: string;
    stored: string;
    stopped: boolean;
    linked: string;
    post(m: Record<string, unknown>): void;
    set(s: string): void;
    connect(): void;
    waitUp(): Promise<void>;
    subscribe: Tunnel["subscribe"];
    becomeLeader(): void;
    onShared(m: Record<string, unknown>): void;
  };
  const kept = new Map<string, string>();
  const tab = () => {
    const t = new Tunnel() as unknown as Inner;
    const said: Record<string, unknown>[] = [];
    t.config = loadConfig();
    t.stored = JSON.stringify([t.config.relay, t.config.node]);
    t.id = { node: "console-a" };
    t.stopped = false;
    t.post = (m) => void said.push(m);
    const connect = vi.fn(() => t.set("connecting"));
    t.connect = connect;
    return { t, said, connect };
  };
  beforeEach(() => {
    kept.clear();
    vi.stubGlobal("window", globalThis);
    vi.stubGlobal("localStorage", { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v), removeItem: (k: string) => void kept.delete(k) });
    kept.set("aspen.console.identity", JSON.stringify({ node: "console-a" }));
    saveConfig({ enabled: true, relay: "wss://r/relay", node: "one", auto: true });
  });
  afterEach(() => void vi.unstubAllGlobals());

  it("names the node of the tab that holds the link", () => {
    const { t } = tab();
    t.role = "follower";
    t.config = { ...t.config, node: "two" };
    t.onShared({ t: "state", state: "up", error: null, present: [], relay: "wss://r/relay", node: "one" });
    expect(t.config.node).toBe("one");
    expect(t.linked).toBe("one");
    // A tab on an earlier console doesn't name it.
    t.onShared({ t: "state", state: "up", error: null, present: [] });
    expect(t.config.node).toBe("one");
  });

  it("goes to the node another tab attached to, and tells the tabs", () => {
    const { t, said, connect } = tab();
    t.role = "leader";
    t.state = "up";
    t.onShared({ t: "who" });
    expect(connect).not.toHaveBeenCalled();
    expect(said.at(-1)).toMatchObject({ t: "state", state: "up", node: "one" });
    chooseNode("wss://r/relay", "two");
    expect(loadConfig()).toMatchObject({ auto: true, chosen: true });
    t.onShared({ t: "who" });
    t.onShared({ t: "who" });
    expect(connect).toHaveBeenCalledTimes(1);
    expect(said.at(-1)).toMatchObject({ t: "state", state: "connecting", node: "two" });
  });

  it("starts from the stored choice when the link passes to it", () => {
    const { t, connect } = tab();
    t.role = "follower";
    chooseNode("wss://r/relay", "two");
    t.becomeLeader();
    expect(t.config.node).toBe("two");
    expect(connect).toHaveBeenCalledTimes(1);
  });

  it("doesn't say it's connecting when nothing answers", () => {
    const says = (state: "registered" | "linking" | "up" | "down", error: string | null, enabled = true) => noNodeWord({ enabled, state, error });
    expect(says("registered", null)).toBe("connecting…");
    expect(says("registered", "no node of the organization is on its relay right now; waiting")).toBe("no machine is on");
    expect(says("registered", "relay cannot reach one")).toBe("not connected");
    expect(says("up", "the node is not answering requests through the relay")).toBe("not connected");
    expect(says("down", "x")).toBe("not connected");
    expect(says("linking", "certificate renewed; connecting again")).toBe("connecting…");
    expect(says("down", "x", false)).toBe("connecting…");
  });

  it("links again when the node went silent on a link that says it's up", () => {
    const { t, connect } = tab();
    const l = t as unknown as { role: string; nodeRx: number; nodeTx: number; checkNode(s?: number): boolean; error: string | null; pending: Map<string, { resolve(v: unknown): void; reject(e: Error): void }>; onFrame(p: Record<string, unknown>): void };
    l.role = "leader";
    t.set("up");
    // A roster came a moment ago: a slow request alone changes nothing.
    l.nodeRx = Date.now() - 12_000;
    l.nodeTx = Date.now() - 12_000;
    expect(l.checkNode(20_000)).toBe(false);
    expect(connect).not.toHaveBeenCalled();
    // An answer takes the complaint about none away.
    l.error = "the node is not answering requests through the relay";
    l.pending.set("a", { resolve: () => {}, reject: () => {} });
    l.onFrame({ t: "api_res", id: "a", ok: true, body: {} });
    expect(l.error).toBeNull();

    const reject = vi.fn();
    l.pending.set("b", { resolve: () => {}, reject });
    l.nodeRx = Date.now() - 40_000;
    expect(l.checkNode()).toBe(true);
    expect(connect).toHaveBeenCalledTimes(1);
    expect(reject).toHaveBeenCalledTimes(1);
    // Not while it's linking.
    expect(l.checkNode()).toBe(false);
    // A suspended tab gets the frames that waited for it, and the node has
    // closed the link all the same.
    t.set("up");
    l.nodeRx = Date.now();
    l.nodeTx = Date.now() - 50_000;
    expect(l.checkNode()).toBe(true);
    expect(connect).toHaveBeenCalledTimes(2);
  });

  it("takes another node when one answers only its own mesh's consoles", () => {
    const { t, connect } = tab();
    const l = t as unknown as { role: string; present: string[]; error: string | null; pending: Map<string, unknown>; onFrame(p: Record<string, unknown>): void; startPick(): void; sendHello(): void };
    l.role = "leader";
    l.sendHello = vi.fn();
    t.set("up");
    const reject = vi.fn();
    l.pending.set("a", { resolve: () => {}, reject });
    l.onFrame({ t: "api_res", id: "a", ok: false, error: "forbidden: the http op serves consoles of this node's primary mesh only" });
    expect(connect).toHaveBeenCalledTimes(1);
    expect(String(reject.mock.calls[0][0])).toContain("Open Aspen on that machine itself");
    l.present = ["one", "home-1", "console-b"];
    l.startPick();
    expect(t.config.node).toBe("home-1");
    // Nobody else is on: it says why, and doesn't try that one again.
    l.present = ["one"];
    l.startPick();
    expect(l.sendHello).toHaveBeenCalledTimes(1);
    expect(l.error).toContain("one has a mesh of its own first");
    expect(isOwnFirst(l.error)).toBe(true);
    expect(isOwnFirst(ownFirst(["a", "b"]))).toBe(true);
    expect(isOwnFirst("no node of the organization is on its relay right now; waiting")).toBe(false);
  });

  it("ends a subscription it began before the link became its own", async () => {
    const { t, said } = tab();
    t.role = "follower";
    let up = () => {};
    t.waitUp = () => new Promise<void>((ok) => (up = ok));
    const end = vi.fn();
    t.subscribe("*changes", () => {}, end);
    t.role = "leader";
    up();
    await new Promise((r) => setTimeout(r));
    // Nobody else would answer it: the caller asks again.
    expect(end).toHaveBeenCalledTimes(1);
    expect(said.filter((m) => m.t === "sub")).toEqual([]);
  });

  it("leaves another identity's choice alone", () => {
    const { t } = tab();
    t.role = "leader";
    chooseNode("wss://r/relay", "two");
    kept.set("aspen.console.identity", JSON.stringify({ node: "console-b" }));
    t.onShared({ t: "who" });
    expect(t.config.node).toBe("one");
  });
});

describe("the node taken when none is the person's own", () => {
  const cert = (kind: string) => ({ v2: { payload: btoa(JSON.stringify({ v: 2, kind })) } }) as unknown as Parameters<typeof betterFallback>[2];
  it("is the organization's before another person's, whoever answers first", () => {
    const pick = (l: [string, string][]) => l.reduce<ReturnType<typeof betterFallback> | null>((f, [n, k]) => betterFallback(f, n, cert(k)), null)?.node;
    expect(pick([["sana", "node"], ["home-1", "service"], ["bo", "node"]])).toBe("home-1");
    expect(pick([["home-1", "service"], ["home-2", "service"], ["sana", "node"]])).toBe("home-1");
    expect(pick([["sana", "node"], ["bo", "node"]])).toBe("sana");
  });
});
