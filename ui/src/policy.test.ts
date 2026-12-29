import { describe, expect, it } from "vitest";
import { POLICY } from "../policy";

const rule = (name: string) => POLICY.split("; ").find((r) => r.startsWith(`${name} `));

describe("the page's policy", () => {
  it("runs script only from the console's own files", () => {
    expect(rule("script-src")).toBe("script-src 'self'");
    expect(rule("default-src")).toBe("default-src 'none'");
    expect(rule("base-uri")).toBe("base-uri 'none'");
    expect(rule("object-src")).toBeUndefined();
  });
});
