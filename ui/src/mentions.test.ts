import { describe, expect, it } from "vitest";
import { filterMentions, mentionAt, mentionCandidates } from "./mentionsLib";
import type { Agent, Board } from "./api";

const agent = (name: string, node: string, live = true, extra: Partial<Agent> = {}): Agent =>
  ({ name, node, live, channel: name.split("@")[1], address: name.split("@").length >= 3 ? name : `${name}@${node}`, ...extra }) as unknown as Agent;

describe("mentionAt", () => {
  it("finds a token at the caret", () => {
    expect(mentionAt("hi @as", 6)).toEqual({ start: 3, sigil: "@", query: "as" });
    expect(mentionAt("@", 1)).toEqual({ start: 0, sigil: "@", query: "" });
    expect(mentionAt("see #hu", 7)).toEqual({ start: 4, sigil: "#", query: "hu" });
    expect(mentionAt("(@aspen-main@hub", 16)).toEqual({ start: 1, sigil: "@", query: "aspen-main@hub" });
  });
  it("ignores a sigil inside a word and text after the caret", () => {
    expect(mentionAt("mail bob@example.com", 20)).toBeNull();
    expect(mentionAt("a#b", 3)).toBeNull();
    expect(mentionAt("@as and more", 12)).toBeNull();
    expect(mentionAt("@as and more", 3)).toEqual({ start: 0, sigil: "@", query: "as" });
  });
});

describe("mentionCandidates", () => {
  const agents = [
    agent("aspen-main@hub", "anindor"),
    agent("aspen-mac@aspen@macbook", "macbook", false, { remote: true }),
    agent("worker@hub", "anindor"),
    agent("worker@hub@j3", "j3", true, { remote: true }),
    agent("old@hub", "anindor", false, { moved_to: "old@grove@anindor" }),
  ];
  const boards = [{ id: "p1", name: "aspen", layout: { kind: "session", id: "x", agent: "aspen-mac@aspen@macbook" }, bench: [] }] as unknown as Board[];
  const all = mentionCandidates(agents, boards, "p1");

  it("uses the shortest address the bus resolves", () => {
    const addrs = all.filter((c) => c.kind === "agent").map((c) => c.address);
    expect(addrs).toContain("aspen-main@hub");
    expect(addrs).toContain("aspen-mac@aspen");
    // Two nodes with worker@hub: each needs its node.
    expect(addrs).toContain("worker@hub@anindor");
    expect(addrs).toContain("worker@hub@j3");
    expect(addrs.some((a) => a.startsWith("old@"))).toBe(false);
  });
  it("lists the mesh's other people as @person:<handle>", () => {
    const people = [
      { id: "p-b", name: "Bryon Williams", handle: "bryon", owner: true },
      { id: "p-a", name: "Ana Ruiz", handle: "ana", owner: false },
    ];
    const withPeople = mentionCandidates(agents, boards, "p1", people);
    const persons = withPeople.filter((c) => c.kind === "person").map((c) => c.address);
    expect(persons).toEqual(["operator", "person:ana"]);
    const m = filterMentions(withPeople, { start: 0, sigil: "@", query: "person:a" });
    expect(m[0]?.address).toBe("person:ana");
  });
  it("lists the project's members first, then operator and channels", () => {
    const m = filterMentions(all, { start: 0, sigil: "@", query: "as" });
    expect(m.map((c) => c.address)).toEqual(["aspen-mac@aspen", "aspen-main@hub"]);
    expect(filterMentions(all, { start: 0, sigil: "@", query: "op" })[0]?.address).toBe("operator");
    expect(filterMentions(all, { start: 0, sigil: "#", query: "" }).map((c) => c.address)).toEqual(["aspen", "hub"]);
  });
});
