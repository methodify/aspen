import { describe, expect, it } from "vitest";
import type { Agent, Board, LibraryNote, LibraryUse, LibraryView, ProjectUse, StandardDraft, StandardVersion } from "./api";
import { askable, awayWords, bodyOf, decisionsOn, firstPick, harvestable, inFilter, missingFriends, openFaults, openQuestions, originOf, othersCollections, patternsOf, publishPlan, reviewWord, sortPatterns, starterFor, stateWord, testBuildPrompt, titleOf, toCheck, usableOf, usersOf } from "./libraries";

const by = { person: "p", name: "Ana", node: "n" };
const version = (name: string, v: number, extra: Partial<StandardVersion> = {}): StandardVersion => ({ name, version: v, title: "", description: "", files: [], at: v, by, ...extra });
const draft = (id: string, name: string, state: StandardDraft["state"], extra: Partial<StandardDraft> = {}): StandardDraft => ({ id, name, title: "", description: "", state, files: [], at: 1, edited: 1, by, edited_by: by, ...extra });
const view = (standards: LibraryView["standards"], drafts: StandardDraft[]) => patternsOf({ standards, drafts });

describe("a library's patterns", () => {
  const v1 = version("sign-in", 1, { title: "Sign-in" });
  it("shows a standard and its draft as one row, what waits for you first", () => {
    const l = view(
      [
        { name: "sign-in", latest: v1, versions: [v1] },
        { name: "jobs", latest: version("jobs", 2), versions: [version("jobs", 2)] },
      ],
      [draft("a", "zeta", "found"), draft("b", "sign-in", "draft"), draft("c", "old", "skipped")],
    );
    expect(l.map((p) => [p.key, stateWord(p)])).toEqual([
      ["b", "change to review"],
      ["a", "found"],
      ["jobs", "version 2"],
      ["c", "not wanted"],
    ]);
    expect(l[0].title).toBe("Sign-in");
    expect(l.filter((p) => inFilter(p, "all")).map((p) => p.key)).toEqual(["b", "a", "jobs"]);
  });
  it("sorts by the librarian's order, with what has no place last", () => {
    const order = ["roles", "gone", "sign-in", "old", "zeta"];
    const l = patternsOf({
      standards: [{ name: "sign-in", latest: v1, versions: [v1] }],
      drafts: [draft("a", "zeta", "draft"), draft("b", "roles", "found"), draft("c", "old", "skipped"), draft("d", "alpha", "found")],
      order,
    });
    expect(sortPatterns(l, "place").map((p) => [p.name, p.place])).toEqual([["roles", 1], ["sign-in", 2], ["zeta", 3], ["alpha", undefined], ["old", undefined]]);
    expect(sortPatterns(l, "name").map((p) => p.name)).toEqual(["zeta", "alpha", "roles", "sign-in", "old"]);
  });
  it("says when every version is withdrawn", () => {
    const w = version("x", 1, { withdrawn: { at: 2, by } });
    expect(view([{ name: "x", latest: null, versions: [w] }], [])[0].state).toBe("withdrawn");
  });
  it("names a pattern from its name when it has no title", () => {
    expect([titleOf("", "app-port"), titleOf(" App ", "x")]).toEqual(["App port", "App"]);
  });
});

describe("publishing", () => {
  const use = (project: string, name: string): LibraryUse => ({ project, project_name: project.toUpperCase(), name, version: 1 });
  it("counts from the newest version, also a withdrawn one, and names who is told", () => {
    const vs = [version("sign-in", 2, { withdrawn: { at: 3, by } }), version("sign-in", 1)];
    const l = view([{ name: "sign-in", latest: vs[1], versions: vs }], [draft("a", "sign-in", "accepted"), draft("b", "new-one", "accepted"), draft("c", "jobs", "draft")]);
    const p = publishPlan(l, [use("app", "sign-in"), use("web", "jobs"), use("app", "new-one")]);
    expect(p.items.map((i) => [i.pattern.name, i.from])).toEqual([
      ["new-one", 0],
      ["sign-in", 2],
    ]);
    expect(p.told).toEqual(["APP"]);
  });
  it("lists each project once, with all it uses", () => {
    expect(usersOf([use("web", "a"), use("app", "a"), use("web", "b")]).map((u) => [u.name, u.uses.length])).toEqual([
      ["APP", 1],
      ["WEB", 2],
    ]);
  });
});

describe("a library's notes", () => {
  const note = (id: string, what: LibraryNote["what"], extra: Partial<LibraryNote> = {}): LibraryNote => ({ id, what, text: id, at: 1, by, ...extra });
  const answer = { text: "yes", at: 2, by };
  it("keeps an answered question as a decision", () => {
    const l = [note("q1", "question", { touches: ["a"] }), note("q2", "question", { touches: ["a"], answer }), note("d", "decision", { touches: ["b"] })];
    expect(openQuestions(l).map((n) => n.id)).toEqual(["q1"]);
    expect(decisionsOn(l, "a").map((n) => n.id)).toEqual(["q2"]);
    expect(toCheck(l, "a").map((n) => n.id)).toEqual(["q2"]);
    expect(toCheck(l.map((n) => ({ ...n, looked: ["a"] })), "a")).toEqual([]);
  });
  it("leaves out a fault that was sent", () => {
    expect(openFaults([note("f1", "fault", { sent: "w-1" }), note("f2", "fault")]).map((n) => n.id)).toEqual(["f2"]);
  });
});

describe("reading a pattern", () => {
  it("leaves out the header and the title, which the page shows", () => {
    expect(bodyOf("---\nname: a\n---\n\n# A\n\n## How\n\nSo.\n\n---\nmore")).toBe("## How\n\nSo.\n\n---\nmore");
    expect(bodyOf("no header")).toBe("no header");
  });
  it("reads where a file came from", () => {
    expect(originOf("repo@j3@acbc4823b420+:deploy/app.yml")).toEqual({ repo: "repo", node: "j3", commit: "acbc482", path: "deploy/app.yml", uncommitted: true });
    expect(originOf("by hand")).toBeNull();
  });
});

describe("what can be harvested", () => {
  const b = (id: string, extra: Partial<Board> = {}): Board => ({ id, name: id, updated_at: 0, layout: { kind: "session", id: "p", agent: `a@${id}@far` } as unknown as Board["layout"], ...extra });
  it("offers this mesh's projects and no library, and finds their machines", () => {
    const agents = [{ name: "a@app@far", remote: true, node: "far" }] as unknown as Agent[];
    const l = harvestable([b("old", { status: "archived" }), b("app", { mesh: "m" }), b("lib", { settings: { kind: "library" } }), b("other", { mesh: "x" })], agents, "m", "here");
    expect(l.map((p) => [p.id, p.nodes])).toEqual([
      ["app", ["far"]],
      ["old", ["far"]],
    ]);
  });
  it("finds the agents a side copy can answer for, the largest first", () => {
    const a = (name: string, extra = {}) => ({ name, remote: true, node: "far", ...extra });
    const agents = [a("a@app@far"), a("b@app@far", { summary: { context_tokens: 9 } }), a("c@app@far", { harness: "codex" })] as unknown as Agent[];
    const bench = ["a@app@far", "b@app@far", "c@app@far", "gone@app@far"].map((agent) => ({ agent }));
    expect(askable(b("app", { bench } as unknown as Partial<Board>), agents).map((x) => x.name)).toEqual(["b@app@far", "a@app@far"]);
    expect(askable(undefined, agents)).toEqual([]);
    expect(firstPick(undefined, agents)).toEqual([]);
    expect(firstPick(undefined, agents.slice(0, 1))).toEqual(["a@app@far"]);
    expect(firstPick(["gone@app@far"], agents)).toEqual(["gone@app@far"]);
  });
});

describe("starting a project", () => {
  it("offers the newest version that isn't withdrawn and that a catalog, if there is one, lists", () => {
    const w = { by, at: 1 } as StandardVersion["withdrawn"];
    const n = (...l: StandardVersion[]) => usableOf(l)?.version;
    expect(n(version("a", 2, { withdrawn: w }), version("a", 1))).toBe(1);
    expect(n(version("a", 3, { catalog: "missing" }), version("a", 2, { catalog: "other_hash" }), version("a", 1, { catalog: "listed" }))).toBe(1);
    expect(n(version("a", 1, { catalog: "missing" }))).toBeUndefined();
  });
  const held = { l: [version("a", 1, { goes_with: ["b", "gone"] }), version("b", 2, { goes_with: ["c", "a"] }), version("c", 1), version("d", 1)] };
  it("names what goes with the picked patterns, also through another", () => {
    expect(missingFriends([{ library: "l", name: "a", version: 1 }], held).map((f) => f.v.name)).toEqual(["b", "c"]);
    expect(missingFriends([{ library: "l", name: "d", version: 1 }], held)).toEqual([]);
  });
  it("keeps your own words first, and asks nothing without patterns", () => {
    expect(starterFor("Hello", [])).toBe("Hello");
    expect(starterFor(undefined, [])).toBeUndefined();
    expect(starterFor(" Hello ", [{ library: "l", name: "a", version: 1 }])).toMatch(/^Hello\n\nThis project starts from standards/);
  });
  it("sends a test build's report to the librarian when there is one", () => {
    expect(testBuildPrompt("Sign-in", "sign-in", 3, "Apps", "librarian@apps@j3")).toContain("@librarian@apps@j3 with bus_send");
    expect(testBuildPrompt("Sign-in", "sign-in", 3, "Apps", null)).not.toContain("bus_send");
  });
});

describe("a pattern that a project uses", () => {
  const use = (extra: Partial<ProjectUse>): ProjectUse => ({ library: "l", library_name: "L", name: "a", version: 1, title: "", description: "", newer: { version: 3, at: 1, by }, ...extra });
  it("says what was decided about the newer version, not about an earlier one", () => {
    expect(reviewWord(use({ to_review: true }))).toBeNull();
    expect(reviewWord(use({ reviewed: { version: 2, word: "differs" } }))).toBeNull();
    expect(reviewWord(use({ reviewed: { version: 3, word: "differs" } }))).toBe("and this project goes another way");
    expect(reviewWord(use({ reviewed: { version: 3, word: "later", until: Date.UTC(2027, 0, 5) / 1000 } }))).toBe("put off until 2027-01-05");
  });
});

describe("an organization's collections", () => {
  const c = (id: string, extra = {}) => ({ id, org: "contoso", org_name: "Contoso", name: id, patterns: [version("a", 1)], ...extra });
  it("shows those whose library you can't open", () => {
    const mine = [{ id: "one" }] as Parameters<typeof othersCollections>[1];
    expect(othersCollections([c("one"), c("two")], mine).map((x) => x.id)).toEqual(["two"]);
  });
  it("says why the patterns are missing", () => {
    expect(awayWords(c("x", { patterns: [], away: "the machine is off." }))).toBe("Its patterns can't be read now: the machine is off.");
    expect(awayWords(c("x", { away: "not all here" }))).toBe("Some of its patterns can't be read now: not all here.");
  });
});
