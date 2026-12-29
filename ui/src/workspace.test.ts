import { afterEach, describe, expect, it, vi } from "vitest";
import { becomes, outcome } from "./addMachine";
import { decideMachine, machineCode } from "./grove";
import { workspaceLine } from "./workspace";

describe("the person's workspace", () => {
  const w = (state: "starting" | "running" | "stopping" | "stopped", why?: string) => ({ name: "ws-ana", state, why });
  it("says what it is doing", () => {
    expect(workspaceLine({ workspace: null, starting: false })).toContain("don't have a workspace yet");
    expect(workspaceLine({ workspace: null, starting: true })).toContain("Starting your workspace");
    expect(workspaceLine({ workspace: w("stopped", "No one used it."), starting: false })).toBe("ws-ana is stopped. No one used it.");
    expect(workspaceLine({ workspace: w("stopped", "Its person stopped it."), starting: false })).toBe("ws-ana is stopped. You stopped it.");
    expect(workspaceLine({ workspace: w("stopped", "One of its person's machines had a question for it."), starting: false })).toContain("One of your machines had");
    expect(workspaceLine({ workspace: w("starting"), starting: false })).toContain("Starting ws-ana");
    expect(workspaceLine({ workspace: w("stopping"), starting: true })).toContain("is stopping");
  });
});

describe("adding a machine", () => {
  afterEach(() => vi.unstubAllGlobals());
  it("reads a code however it was typed", () => {
    expect(machineCode("hbkq-tzrm")).toBe("HBKQ-TZRM");
    expect(machineCode(" HBKQ TZRM ")).toBe("HBKQ-TZRM");
    expect(machineCode("HBKQ-TZ")).toBe("");
  });
  it("says what the machine becomes and what was decided", () => {
    expect(becomes({ kind: "node" })).toContain("your machines");
    expect(becomes({ kind: "service", service: "project-home" })).toContain("project home");
    expect(outcome({ decided: "denied", name: "x" })).toContain("wasn't added");
    expect(outcome({ decided: "signed_in", name: "x" })).toContain("signed in again");
  });
  it("sends the decision with the session's token", async () => {
    const f = vi.fn(async (_u: string, _i: RequestInit) => new Response(JSON.stringify({ decided: "added", name: "x" })));
    vi.stubGlobal("fetch", f);
    await decideMachine("https://c.example", "tok", "HBKQ-TZRM", "approve");
    const [url, init] = f.mock.calls[0]!;
    expect(url).toBe("https://c.example/device/decide");
    expect((init.headers as Record<string, string>)["x-csrf"]).toBe("tok");
    expect(JSON.parse(init.body as string)).toEqual({ code: "HBKQ-TZRM", decision: "approve" });
  });
});
