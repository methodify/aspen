import { describe, expect, it } from "vitest";
import { asOne, Refusal, type Session } from "./grove";

const as = (id: string, csrf: string): Session => ({ person: { id, name: id }, csrf, org: { id: "o", name: "O" }, sign_in: "/sign-in" });

/** A controller with someone signed in, which refuses any other token. */
function rig(first: Session | null) {
  const r = { now: first, asks: 0, went: [] as string[], did: [] as string[] };
  const stop = (where: string) => () => {
    r.went.push(where);
    return Promise.reject(new Error(where));
  };
  const call = asOne(async () => (r.asks++, r.now), { signIn: stop("sign in"), change: stop("change") });
  const act = () =>
    call(async (s) => {
      if (!r.now) throw new Refusal(401, "signed_out", "");
      if (s.csrf !== r.now.csrf) throw new Refusal(403, "bad_form", "");
      r.did.push(r.now.person.id);
    });
  return { r, act };
}

describe("asOne", () => {
  it("asks who is signed in once", async () => {
    const { r, act } = rig(as("ana", "1"));
    await act();
    await act();
    expect(r).toMatchObject({ asks: 1, did: ["ana", "ana"] });
  });
  it("never acts for someone who signed in from another tab", async () => {
    const { r, act } = rig(as("ana", "1"));
    await act();
    r.now = as("bo", "2");
    await expect(act()).rejects.toThrow("change");
    expect(r).toMatchObject({ did: ["ana"], went: ["change"] });
  });
  it("goes on with the same person's new session", async () => {
    const { r, act } = rig(as("ana", "1"));
    await act();
    r.now = as("ana", "2");
    await act();
    await act();
    expect(r).toMatchObject({ asks: 2, did: ["ana", "ana", "ana"], went: [] });
  });
  it("sends a signed-out person to sign in", async () => {
    const { r, act } = rig(as("ana", "1"));
    await act();
    r.now = null;
    await expect(act()).rejects.toThrow("sign in");
    expect(r.went).toEqual(["sign in"]);
  });
  it("passes any other refusal on, and doesn't try for ever", async () => {
    const call = asOne(async () => as("ana", "1"), { signIn: () => Promise.reject(), change: () => Promise.reject() });
    let n = 0;
    await expect(call(async () => { n++; throw new Refusal(403, "bad_form", "No."); })).rejects.toThrow("No.");
    expect(n).toBe(2);
    await expect(call(async () => { throw new Refusal(409, "in_use", "It's in use."); })).rejects.toThrow("It's in use.");
  });
});
