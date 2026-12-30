import { describe, expect, it } from "vitest";
import { assignable, peopleIn, whoLabel } from "./people";

const org = { id: "y", people: [{ id: "p1", name: "Ana" }, { id: "p2", name: "Bo" }], operator: null as "you" | "owner" | null };
const cy = { id: "o2", name: "Cy", handle: "cy", owner: false };

describe("who an item can be for", () => {
  it("is the project's own people on an organization's project", () => {
    const people = peopleIn({ upgraded: true, people: [cy], projects: [org] });
    expect(assignable(people, "y")).toEqual(["person:p1", "person:p2"]);
    expect(assignable(people, "own")).toEqual(["operator", "person:o2"]);
    expect(whoLabel("person:p2", people)).toBe("Bo");
    expect(whoLabel("@person:o2", people)).toBe("Cy");
  });
  it("is the owner too on a project of a mesh that has one", () => {
    const people = peopleIn({ upgraded: false, people: [], projects: [{ ...org, operator: "owner" }] });
    expect(whoLabel("you", people, "y")).toBe("the mesh's owner");
    expect(whoLabel("you", people, "own")).toBe("you");
    expect(whoLabel("@web", people, "y")).toBe("@web");
    expect(assignable(people, "y")).toEqual(["operator", "person:p1", "person:p2"]);
  });
  it("is you on a mesh with one person, also with an older node", () => {
    expect(assignable(peopleIn({ upgraded: false, people: [] }), "own")).toEqual(["operator"]);
    expect(assignable(peopleIn({ upgraded: false, people: [], projects: [org] }), "own")).toEqual(["operator"]);
  });
});
