import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { Refusal } from "./grove";
import { asksFor, auditQuery, checkSays, eventBy, eventFields, eventWord, firstValues, fleetRuns, fleetSays, freshFor, inUnit, mustAccept, refusedFor, showWord, signInAgainUrl, standingWord, TERM, termOrder, termValue, type AuditAnswer, type AuditCheck, type FleetMachinesAnswer, type NewSignIn, type OrgAnswer, type TermsAnswer, type VersionsAnswer } from "./orgAdmin";
import { orgTabs } from "./pages/Organization";

// The controller's own examples, held to what it says by a test there.
const example = <T>(name: string) => JSON.parse(readFileSync(new URL(`./testdata/org-v1/${name}.json`, import.meta.url), "utf8")) as T;

describe("an administrator's views", () => {
  it("offers a tab only for what the controller answered", () => {
    const org = example<OrgAnswer>("org");
    expect(orgTabs(false, null).map((t) => t.id)).toEqual(["you"]);
    expect(orgTabs(true, null).map((t) => t.id)).toEqual(["you", "workgroups"]);
    expect(orgTabs(true, org).map((t) => t.id)).toEqual(["you", "workgroups", "people", "machines", "projects", "workspaces", "rules", "record"]);
    expect(orgTabs(true, { ...org, counts: { ...org.counts, workspaces: null } }).map((t) => t.id)).not.toContain("workspaces");
  });
  it("knows how long a new sign-in counts, and the way to another", () => {
    const s = example<{ new_sign_in: NewSignIn }>("session").new_sign_in;
    const end = Date.parse(s.until!);
    expect(freshFor(s, end - 60_000)).toBe(60_000);
    expect(freshFor(s, end + 1)).toBe(0);
    expect(freshFor({ ...s, until: null })).toBe(0);
    expect(freshFor(null)).toBe(0);
    expect(signInAgainUrl("https://g.test", s.path, "/console/#/org?view=rules")).toBe("https://g.test/sign-in?fresh=1&next=%2Fconsole%2F%23%2Forg%3Fview%3Drules");
    const no = example<Record<string, { error: string; message: string; status: number }>>("refusals-org").sign_in_again;
    expect(refusedFor(new Refusal(no.status, no.error, no.message), "sign_in_again")).toBe(true);
    expect(refusedFor(new Error("offline"), "sign_in_again")).toBe(false);
  });
  it("says what a machine runs and what's wrong with it", () => {
    const a = example<FleetMachinesAnswer>("org-machines");
    const [m] = a.machines;
    expect(fleetRuns(m)).toBe("Aspen 0.89.0 · Claude Code 2.1.358");
    expect(fleetSays(m)).toEqual(["Behind: Aspen 0.89.0, and you ask for 0.90.0. Waiting for its person.", "Its person hasn't accepted the terms."]);
    expect(fleetSays({ ...m, behind: [], accepted: null, standing: null, quiet_days: 31 })).toEqual(["Not seen for 31 days."]);
    expect(fleetRuns({ ...m, runs: null })).toBe("It sent no report.");
    for (const s of a.shows) expect(showWord(s)).not.toBe(s);
  });
  it("has words for every term and value, and knows what people must accept", () => {
    const a = example<TermsAnswer>("org-terms");
    for (const [k, values] of Object.entries(a.choices)) for (const v of values) expect(TERM[k]?.values[v], `${k}=${v}`).toBeTruthy();
    expect(termValue("later", "x")).toBe("x");
    expect(termOrder({ later: ["x"], ...a.choices })).toEqual(["updates", "report", "code_reads", "later"]);
    const first = firstValues(a.choices);
    expect(first).toEqual({ code_reads: "allowed", report: "versions", updates: "ask" });
    expect(mustAccept(first, { ...first, code_reads: "off" }, a.limits)).toEqual([]);
    expect(mustAccept(first, a.terms!.values, a.limits)).toEqual(["updates"]);
  });
  it("says which versions it asks for", () => {
    const a = example<VersionsAnswer>("org-fleet");
    expect(asksFor(a.notice!)).toBe("Aspen 0.90.0, Claude Code 2.1.358 or newer, by 2027-01-28");
    for (const s of Object.keys(a.standing)) expect(standingWord(s)).not.toBe(s);
  });
  it("reads the audit record", () => {
    const a = example<AuditAnswer>("org-audit");
    const names = new Map(a.names.map((n) => [n.id, n.name]));
    const [e] = a.events;
    expect(`${eventBy(e, names)} ${eventWord(e.kind)}`).toBe("Admin published the terms");
    expect(eventFields(e, names)).toEqual([["accept by", "2027-01-28"], ["note", "After the December fix"], ["required", "yes"], ["serial", "1"], ["terms", "report versions, updates managed"]]);
    expect(eventBy({ ...e, actor: null }, names)).toBe("The controller");
    for (const k of a.kinds) expect(eventWord(k), k).not.toBe(k);
    expect(auditQuery({ kind: "cert.issued", person: "", project: "", from: "2026-12-01", to: "" }, 40)).toBe("?kind=cert.issued&from=2026-12-01&before=40");
    expect(auditQuery({ kind: "", person: "", project: "", from: "", to: "" })).toBe("");
  });
  it("says what the check found", () => {
    expect(checkSays(example<AuditCheck>("org-audit-check"))).toContain("All 29 events");
    expect(checkSays({ holds: false, problem: "event 4 names another" })).toBe("The record doesn't verify: event 4 names another");
    expect(checkSays({ holds: true, problem: null, events: 30, checkpoints: 1, covered: 20, unverified: 0, outside: true })).toBe("All 30 events link to the one before. 1 signed checkpoint covers the first 20. They match the copy kept outside the database.");
  });
  it("shows a time in the unit that holds it", () => {
    expect([1800, 28800, 604800, 5400].map(inUnit)).toEqual([{ n: "30", unit: 60 }, { n: "8", unit: 3600 }, { n: "7", unit: 86400 }, { n: "90", unit: 60 }]);
  });
});
