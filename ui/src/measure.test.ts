import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Sent } from "./measure";

type M = typeof import("./measure");
let m: M;
let sent: Sent[];
let answer: () => Promise<{ on: boolean }>;
const of = (name: string) => sent.filter((s) => s.name === name);

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance", "requestAnimationFrame"] });
  vi.stubGlobal("window", globalThis);
  vi.stubGlobal("document", { hidden: false });
  vi.stubGlobal("requestAnimationFrame", (f: () => void) => setTimeout(f, 16));
  vi.resetModules();
  m = await import("./measure");
  sent = [];
  answer = () => Promise.resolve({ on: true });
  m.sendWith((items) => answer().then((r) => (sent.push(...items), r)));
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const call = (method: string, path: string, ms: number, status = 200) =>
  m.timed(method, path, true, () => new Promise<{ via: "relay"; status: number; value: string }>((ok) => setTimeout(() => ok({ via: "relay", status, value: "x" }), ms)));

describe("page names", () => {
  it.each([
    ["/", "", "now"],
    ["/session/ana@repo", "", "session"],
    ["/project/p1/agent/ana%40repo", "", "session"],
    ["/project/p1/agent/ana/workflow/r1", "", "workflow"],
    ["/session/ana/agent/a1", "", "subagent"],
    ["/view/ana", "?path=secret", "view"],
    ["/project/p1", "", "project"],
    ["/board/p1", "", "project"],
    ["/mesh", "?view=health", "mesh_health"],
    ["/mesh", "?view=secret", "mesh"],
    ["/secret", "", "other"],
  ])("%s%s is %s", (path, search, page) => expect(m.pageOf(path, search)).toBe(page));
});

describe("a page's time", () => {
  it("ends with the last answer it waited for, over a redirect", async () => {
    m.opened("/", "", false, 0);
    await vi.advanceTimersByTimeAsync(5000);
    const at = performance.now();
    m.opened("/session/ana", "", false, at);
    void call("GET", "/api/boards", 200);
    await vi.advanceTimersByTimeAsync(210);
    m.opened("/project/p/agent/ana", "", true, performance.now());
    void call("GET", "/api/agents/ana/transcript?q=1", 700);
    await vi.advanceTimersByTimeAsync(5000);
    // A poll later isn't part of it.
    void call("GET", "/api/agents", 900);
    await vi.advanceTimersByTimeAsync(2000);
    await m.flush();
    const [first, later, ...rest] = of("page.time");
    expect(rest).toEqual([]);
    expect(first.labels).toEqual(["now", "first"]);
    expect(later.labels).toEqual(["session", "later"]);
    expect(later.value).toBeGreaterThanOrEqual(910);
    expect(later.value).toBeLessThan(960);
    expect(of("page.open").map((s) => s.labels[0])).toEqual(["now", "session"]);
    expect(of("console.time")[1].labels).toEqual(["GET /api/agents/ana/transcript", "relay"]);
  });

  it("isn't counted for a page left early, and is at most 30 seconds", async () => {
    m.opened("/usage", "", false, 0);
    void call("GET", "/api/usage", 60_000);
    await vi.advanceTimersByTimeAsync(500);
    m.opened("/search", "", false, performance.now());
    void call("GET", "/api/search", 60_000);
    await vi.advanceTimersByTimeAsync(31_000);
    await m.flush();
    expect(of("page.time")).toEqual([{ name: "page.time", labels: ["search", "later"], value: 30_001 }]);
    expect(of("page.open").map((s) => s.labels[0])).toEqual(["search"]);
  });
});

describe("errors and sending", () => {
  it("counts an action's error or missing answer, and not a read's", async () => {
    await Promise.all([call("POST", "/api/agents", 1, 409), call("GET", "/api/agents", 1, 500), vi.advanceTimersByTimeAsync(5)]);
    const lost = (method: string) => m.timed(method, "/api/repos", true, () => Promise.reject(new Error("gone"))).catch((e: Error) => e.message);
    expect(await lost("DELETE")).toBe("gone");
    expect(await lost("GET")).toBe("gone");
    await m.flush();
    expect(of("console.error").map((s) => s.labels)).toEqual([["POST /api/agents", "409"], ["DELETE /api/repos", "none"]]);
  });

  it("keeps what it couldn't send, and stops when the node doesn't want it", async () => {
    m.used("mention_work");
    answer = () => Promise.reject(Object.assign(new Error("no link"), { status: 0 }));
    await m.flush();
    answer = () => Promise.resolve({ on: true });
    await vi.advanceTimersByTimeAsync(60_000);
    expect(of("feature.used")).toHaveLength(1);
    m.used("mention_file");
    const asked = vi.fn(() => Promise.reject(Object.assign(new Error("not found"), { status: 404 })));
    answer = asked;
    await m.flush();
    m.used("mention_file");
    await m.flush();
    expect(asked).toHaveBeenCalledTimes(1);
  });
});
