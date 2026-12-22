import { describe, expect, it } from "vitest";
import { relayFor, rootId, verifyIssued } from "./grove";
import fixture from "./grove.fixture.json";

// A node certificate the rig's controller issued (aspen-grove 4f46e48):
// version 2, signed by an issuer key, with that key's statement inside.
// Only public keys and signatures.
const { root_public, cert } = fixture;
const during = 1797910161 + 3600;

describe("version 2 certificates from an organization's controller", () => {
  it("verify against the root through the issuer statement they carry", () => {
    expect(verifyIssued(cert, root_public, [], during)).toBe(true);
  });

  it("are refused against another root", () => {
    const other = "Yv1kcPWY3ete1ynhVyw/ARLNhEyC+Ix47V8KBwr4fGk=";
    expect(verifyIssued(cert, other, [], during)).toBe(false);
  });

  it("are refused when the certificate and its body disagree", () => {
    expect(verifyIssued({ ...cert, node: "g9" }, root_public, [], during)).toBe(false);
    expect(verifyIssued({ ...cert, x_public: cert.ed_public }, root_public, [], during)).toBe(false);
  });

  it("are refused without the issuer statement, or once expired", () => {
    expect(verifyIssued({ ...cert, issuer_statement: null }, root_public, [], during)).toBe(false);
    expect(verifyIssued(cert, root_public, [], 1798515261 + 1)).toBe(false);
  });

  it("are refused when the body is altered", () => {
    const v2 = { ...cert.v2!, payload: cert.v2!.payload.slice(0, -4) + "AAAA" };
    expect(verifyIssued({ ...cert, v2 }, root_public, [], during)).toBe(false);
  });

  it("name the root by the start of its key's SHA-256", () => {
    expect(rootId(root_public)).toMatch(/^root:[0-9a-f]{16}$/);
    expect(cert.issuer_statement!.issuer).toBe(rootId(root_public));
  });
});

describe("relayFor", () => {
  it("keeps a relay address on an http page", () => {
    expect(relayFor("ws://127.0.0.1:7900/relay")).toBe("ws://127.0.0.1:7900/relay");
  });
});
