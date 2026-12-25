import { describe, expect, test } from "vitest";
import type { MeshInfo, Settings } from "../api";
import { CATALOG, found, SECTIONS, settingPath, type SettingId } from "./catalog";
import { differences, patchOf } from "./copy";
import { machinesOf, whyNot } from "./machines";

describe("the settings catalog", () => {
  test("every setting is in a section, and every section has one", () => {
    const ids = SECTIONS.map((s) => s.id);
    for (const e of Object.values(CATALOG)) expect(ids).toContain(e.section);
    for (const id of ids) expect(Object.values(CATALOG).some((e) => e.section === id)).toBe(true);
  });
  test("the names settings had before still find them", () => {
    const old: [string, SettingId][] = [
      ["toasts", "toasts"], ["render", "show"], ["replicate to", "replicate"], ["memory sync", "memory-sync"], ["compact at", "compact"],
      ["topology", "topology"], ["owner-name", "name"], ["outbound hook", "hook"], ["stay on the relay", "direct"], ["skip permissions", "skip"],
      ["autostart", "autostart"], ["watchdog", "quiet"], ["nudge", "nudge"], ["dark", "theme"], ["UPDATE policy", "updates"],
    ];
    for (const [typed, id] of old) expect(found(typed), typed).toContain(id);
    expect(found("no such thing")).toEqual([]);
  });
  test("a setting's address names its section and itself", () => expect(settingPath("keep-days")).toBe("/settings/machines?at=keep-days"));
});

describe("copying one machine's settings to the others", () => {
  const from: Settings = { update: { mode: "auto", window: "02:00-06:00" }, notify: { webhook: "https://a.test" }, measure: false, replication: { to: "b", keep_days: 90 } };
  test("lists what differs, and what each has now", () => {
    const d = differences(from, [{ node: "b", settings: { update: { mode: "auto" }, replication: { keep_days: 90 } } }, { node: "c", settings: from }]);
    expect(d.map((x) => x.id)).toEqual(["update-window", "hook", "measure"]);
    expect(d[0]!.on).toEqual([{ node: "b", now: "any time" }]);
  });
  test("absent and the default are the same", () => expect(differences({}, [{ node: "b", settings: { update: { mode: "notify", check: true }, measure: true, replication: { keep_days: 30, accept: true } } }])).toEqual([]));
  test("sends the picked ones only, never where copies go or a command", () => {
    const all = patchOf({ ...from, notify: { webhook: "w", command: "rm" } }, ["update-window", "hook", "hook-kinds", "keep-days", "measure"]);
    expect(all).toEqual({ update: { window: "02:00-06:00" }, replication: { keep_days: 90 }, notify: { webhook: "w", kinds: null }, measure: false });
  });
});

test("consoles aren't machines", () => {
  const mesh = { in_mesh: true, node: "a", peers: [{ node: "b", link_up: false }, { node: "console-x", link_up: true }] } as unknown as MeshInfo;
  expect(machinesOf(mesh)).toEqual([{ node: "a", self: true, up: true }, { node: "b", self: false, up: false }]);
});

test("why a machine's settings can't be read", () => {
  const m = { node: "b", self: false, up: true };
  expect(whyNot(m, "unknown remote op: node_settings")).toMatch(/Update Aspen there/);
  expect(whyNot(m, "forbidden: that's the owner's")).toMatch(/Only b's owner/);
});
