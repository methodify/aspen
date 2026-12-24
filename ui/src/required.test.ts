import { expect, it } from "vitest";
import { byStand, standing, standWord } from "./required";

it("counts the covered projects, and says which it can't see", () => {
  expect(standing({ count: { uses: 6, not: 1, open: 2 }, away: 3 }, "home")).toEqual(["6 of 9 on home use it", "1 said why not", "2 haven't answered", "home doesn't hold 3 more"]);
  expect(standing({ count: { uses: 1, not: 0, open: 0 }, away: 0 }, "home")).toEqual(["1 of 1 on home uses it"]);
  expect(standing({ count: { uses: 0, not: 0, open: 0 }, away: 2 }, "home")).toEqual(["home holds none of the projects it's required of", "home doesn't hold 2 more"]);
});

it("puts the projects without an answer first", () => {
  const p = (name: string, stand: "uses" | "not" | "open") => ({ id: name, name, stand });
  expect(byStand({ projects: [p("a", "uses"), p("b", "not"), p("d", "open"), p("c", "open")] }).map((x) => x.name)).toEqual(["c", "d", "b", "a"]);
});

it("says how one project stands", () => {
  const p = { id: "p", name: "P" };
  expect(standWord({ ...p, stand: "open" })).toBe("no answer yet");
  expect(standWord({ ...p, stand: "open", version: 2 })).toMatch(/version 2, which agents don't get/);
  expect(standWord({ ...p, stand: "uses", version: 3, reviewed: { version: 3, word: "taken" } })).toBe("uses version 3");
  expect(standWord({ ...p, stand: "uses", version: 3, reviewed: { version: 4, word: "differs" } })).toBe("uses version 3, differs from version 4");
});
