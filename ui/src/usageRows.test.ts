import { describe, expect, it } from "vitest";
import { withUsage, type UsageRow } from "./api";

describe("withUsage", () => {
  it("drops a row whose runtime reported no usage (a new Codex session)", () => {
    const row = (agent: string, usage: unknown) =>
      ({ agent, node: null, repo: "/r", channel: "c", title: null, session_id: "s", live: true, usage, window: { cost_usd: 0, turns: 0 } }) as unknown as UsageRow;
    const rows = [row("astra", null), row("kept", { cost_usd: 1.5, turns: 2 })];
    expect(withUsage(rows).map((r) => r.agent)).toEqual(["kept"]);
  });
});
