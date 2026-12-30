import { expect, test } from "vitest";
import type { OrgController } from "./api";
import { orgPage, placesToMake } from "./orgMakes";

test("an organization's mesh isn't a place where a node makes a project", () => {
  const ctl = (name: string) => ({ name, url: "https://grove.example.com" }) as OrgController;
  expect(placesToMake([{ mesh: "home", controller: null }, { mesh: "contoso", controller: ctl("Contoso") }, { mesh: "fab", controller: ctl("") }])).toEqual({
    here: ["home"],
    orgs: [
      { mesh: "contoso", name: "Contoso", url: "https://grove.example.com" },
      { mesh: "fab", name: "fab", url: "https://grove.example.com" },
    ],
  });
});

test("an organization's console opens on its page", () => {
  expect(orgPage({ url: "https://grove.example.com/" })).toBe("https://grove.example.com/console/#/org");
});
