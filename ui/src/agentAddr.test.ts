import { describe, expect, it } from "vitest";
import { findAgent, qualify, sameAgent, setSelfNode } from "./agentAddr";
import type { Agent } from "./api";

const ag = (name: string, node: string, remote: boolean, address?: string) =>
  ({ name, node, remote, address }) as unknown as Agent;

describe("agent addresses", () => {
  it("qualify a local name with this node, and leave a full one", () => {
    setSelfNode("a");
    expect(qualify("main@deck")).toBe("main@deck@a");
    expect(qualify("lane@deck@b")).toBe("lane@deck@b");
    expect(qualify("operator")).toBe("operator");
    expect(sameAgent("main@deck", "main@deck@a")).toBe(true);
    expect(sameAgent("main@deck", "main@deck@b")).toBe(false);
  });
  it("find an agent however a board wrote it", () => {
    setSelfNode("a");
    const fleet = [ag("main@deck", "a", false, "main@deck@a"), ag("lane@deck@b", "b", true, "lane@deck@b")];
    expect(findAgent(fleet, "main@deck@a")?.name).toBe("main@deck");
    expect(findAgent(fleet, "main@deck")?.name).toBe("main@deck");
    expect(findAgent(fleet, "lane@deck@b")?.name).toBe("lane@deck@b");
    // A local name written by a console attached to b, read from a.
    expect(findAgent(fleet, "lane@deck")?.name).toBe("lane@deck@b");
    // Another node's agent of the same name is not this node's.
    expect(findAgent([ag("main@deck", "a", false)], "main@deck@c")).toBeUndefined();
  });
});
