import { describe, expect, it, vi } from "vitest";

vi.mock("./channels", () => ({ Modal: () => null }));
vi.mock("./meshPanel", () => ({ Copy: () => null }));
import { issueUrl } from "./feedback";

describe("a new issue", () => {
  it("fills in the version and nothing else about the person", () => {
    const u = new URL(issueUrl("0.78.0"));
    expect(u.origin + u.pathname).toBe("https://github.com/methodify/aspen/issues/new");
    expect([...u.searchParams.keys()]).toEqual(["body"]);
    expect(u.searchParams.get("body")!.replace(/\s+/g, " ").trim()).toBe("**What happened, or what would help?** **What did you expect?** Aspen 0.78.0");
  });
});
