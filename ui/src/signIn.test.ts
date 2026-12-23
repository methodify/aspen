import { expect, it } from "vitest";
import type { SignInStatus } from "./api";
import { accountWords } from "./signIn";

it("says which account a node is signed in to, as far as it's told", () => {
  const st: SignInStatus = { harness: "claude", signed_in: true, checked_at: 0 };
  expect(accountWords({ ...st, account: "ana@acme.test", org_name: "Acme" })).toBe("ana@acme.test · Acme");
  expect(accountWords({ ...st, account: "ana@x.test", org_name: "ana@x.test's Organization" })).toBe("ana@x.test");
  expect(accountWords({ ...st, org_name: "Acme" })).toBe("Acme");
  expect(accountWords(st)).toBe("");
  expect(accountWords({ ...st, signed_in: false, org_name: "Acme" })).toBe("");
});
