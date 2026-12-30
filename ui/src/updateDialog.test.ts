import { describe, expect, it, vi } from "vitest";
vi.stubGlobal("document", { addEventListener: () => {} });
vi.mock("./pwa", () => ({ pwa: {} }));
vi.mock("./channels", () => ({ Modal: () => null }));
vi.mock("./ownMachine", () => ({ inDialog: () => false, unsaved: () => false }));
const { opens } = await import("./updateDialog");

describe("the dialog for a new version", () => {
  const now = 100_000;
  const at = { ready: true, putOff: false, inDialog: false, typedAt: 0, now };
  it("opens when a version is ready, until it's put off", () => {
    expect(opens(at)).toBe(true);
    expect(opens({ ...at, ready: false })).toBe(false);
    expect(opens({ ...at, putOff: true })).toBe(false);
  });
  it("waits for another dialog, and for someone who types", () => {
    expect(opens({ ...at, inDialog: true })).toBe(false);
    expect(opens({ ...at, typedAt: now - 1_000 })).toBe(false);
    expect(opens({ ...at, typedAt: now - 3_000 })).toBe(true);
  });
});
