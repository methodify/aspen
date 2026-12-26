import { describe, expect, it } from "vitest";
import { primaryOrg, yours } from "../whose";
import type { MeshInfo } from "../api";
import { madeTimes, partWhy } from "./backup";

describe("backups in a list", () => {
  it("shows seconds only where two were made in the same minute", () => {
    const at = 1_798_200_000;
    const t = madeTimes([{ id: "a", at }, { id: "b", at: at + 7 }, { id: "c", at: at + 3600 }, { id: "d" }]);
    expect(t.get("a")).not.toBe(t.get("b"));
    expect(t.get("a")!.length).toBeGreaterThan(t.get("c")!.length);
    expect(t.get("d")).toBe("d");
  });

  it("says who sets up the backups of a machine that refuses", () => {
    const p = { node: "home", self: false, up: true, error: "forbidden: not yours" };
    expect(partWhy({ ...p, whose: "service" })).toContain("An administrator sets up its backups");
    expect(partWhy({ ...p, whose: "other" })).toContain("belongs to someone else");
    expect(partWhy(p)).toContain("belongs to someone else");
  });
});

describe("machines in an organization", () => {
  it("offers what only a machine's person may do on your own", () => {
    expect([{ whose: "you" }, { whose: "other" }, { whose: "service" }, { whose: null }, {}].map((p) => yours(p as { whose?: "you" }))).toEqual([true, false, false, true, true]);
  });

  it("counts only the first mesh's controller", () => {
    const org = { url: "https://o", name: "Acme" };
    const info = (first: boolean) => ({ meshes: [{ primary: first, controller: org }, { primary: !first }] }) as unknown as MeshInfo;
    expect(primaryOrg(info(true))?.name).toBe("Acme");
    expect(primaryOrg(info(false))).toBeNull();
    expect(primaryOrg(null)).toBeNull();
  });
});
