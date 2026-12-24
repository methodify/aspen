import { expect, it } from "vitest";
import { cantAsk, notTaken } from "./catalogAsk";

const ask = { asks: "console" as const, org: "contoso", requests: [] };

it("hands over only what one of the organization's machines gave it", () => {
  expect(cantAsk(ask, "contoso", { kind: "service" }, "home")).toBeNull();
  expect(cantAsk(ask, "contoso", { kind: "node" }, "bo-laptop")).toMatch(/^bo-laptop isn't/);
  expect(cantAsk(ask, "contoso", null, "The node")).not.toBeNull();
  expect(cantAsk(ask, "fabrikam", { kind: "service" }, "home")).toMatch(/can't ask contoso's/);
  expect(cantAsk(ask, null, { kind: "service" }, "home")).not.toBeNull();
  expect(cantAsk({ ...ask, asks: "nobody" }, "contoso", { kind: "service" }, "home")).toMatch(/^home doesn't ask/);
});

it("says what the person can do about a version that wasn't taken", () => {
  expect(notTaken([])).toBeNull();
  expect(notTaken([{ name: "a", version: 1, error: "unknown_version" }])).toBeNull();
  expect(notTaken([{ name: "a", version: 2, error: "other_hash" }])).toMatch(/a version 2\. Publish yours/);
  const many = [1, 2, 3, 4, 5].map((version) => ({ name: "a", version, error: "bad_entry" }));
  expect(notTaken(many)).toMatch(/And 2 more\.$/);
});
