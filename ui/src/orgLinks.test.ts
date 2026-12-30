import { describe, expect, it } from "vitest";
import type { OrgController } from "./api";
import { orgHint, orgLinks } from "./orgLinks";

const ctl = (name: string, url: string) => ({ name, url }) as OrgController;

describe("orgLinks", () => {
  it("says where each entry leads", () => {
    expect(orgHint({ views: true })).toContain("your workspace");
    expect(orgHint({ views: false })).toContain("home page");
  });

  it("offers nothing without an organization", () => {
    expect(orgLinks([], [{ mesh: "home", controller: null }])).toEqual([]);
  });
  it("names each organization once, the one that serves the console first and in this tab", () => {
    const got = orgLinks(
      [{ mesh: "contoso", name: "Contoso", url: "https://grove.contoso.test" }],
      [
        { mesh: "home", controller: null },
        { mesh: "contoso", controller: ctl("Contoso", "https://grove.contoso.test/") },
        { mesh: "acme", controller: ctl("", "https://acme.test//") },
      ],
    );
    expect(got).toEqual([
      { mesh: "contoso", name: "Contoso", url: "https://grove.contoso.test/", here: true, views: false },
      { mesh: "acme", name: "acme", url: "https://acme.test/", here: false, views: false },
    ]);
  });
  it("leaves out an address that isn't a web page's", () => {
    expect(orgLinks([], [{ mesh: "x", controller: ctl("X", "javascript:alert(1)") }])).toEqual([]);
  });
});
