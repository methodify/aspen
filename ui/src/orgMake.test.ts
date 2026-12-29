import { expect, test, vi } from "vitest";
import { arrives } from "./orgMake";

vi.stubGlobal("window", new EventTarget());

test("waits for the machine to have a project the controller made", async () => {
  let asked = 0;
  await arrives("p1", "Billing", async () => {
    asked++;
    if (asked === 1) throw new Error("not linked yet");
    return asked < 4 ? [{ id: "other" }] : [{ id: "other" }, { id: "p1" }];
  }, 1, 1000);
  expect(asked).toBe(4);
});

test("says it's made when the machine doesn't get it in time", async () => {
  await expect(arrives("p1", " Billing ", async () => [], 5, 20)).rejects.toThrow("Billing is made, but the machine you're connected through doesn't have it yet.");
});
