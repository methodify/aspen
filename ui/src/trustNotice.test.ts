import { describe, expect, it } from "vitest";
import { removeCommands, trustConsole, trustDetail, trustRepoLink } from "./trustNotice";

const now = {
  title: "@work-laptop added the repo stitch on macbook",
  body: "/Users/ana/src/stitch\nAna did this from @work-laptop. If it wasn't you, run `aspen consoles remove work-laptop` on the machine that holds the mesh's root key.",
  link: "/mesh?node=macbook&repo=%2FUsers%2Fana%2Fsrc%2Fstitch",
};
const older = {
  title: "@work-laptop added a repo on macbook",
  body: "Ana did this from @work-laptop. If it wasn't you, remove that console with `aspen mesh consoles remove`.",
  link: "/mesh",
};

describe("console-action notices", () => {
  it("shows the path and opens the repo", () => {
    expect(trustDetail(now)).toEqual(["/Users/ana/src/stitch"]);
    expect(trustRepoLink(now)).toBe(now.link);
  });
  it("reads a notice from an older node as before", () => {
    expect(trustDetail(older)).toEqual([]);
    expect(trustDetail({ body: null })).toEqual([]);
    expect(trustRepoLink(older)).toBeNull();
    expect(removeCommands([older])).toEqual(["aspen consoles remove work-laptop"]);
  });
  it("names each console once, and none for an account change", () => {
    const account = { title: "macbook is signed in to b@x.test now, not a@x.test" };
    expect(trustConsole(account)).toBeNull();
    expect(removeCommands([now, older, account, { title: "@phone made the folder x on macbook" }])).toEqual([
      "aspen consoles remove work-laptop",
      "aspen consoles remove phone",
    ]);
    expect(removeCommands([account])).toEqual([]);
  });
});
