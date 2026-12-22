import { describe, expect, it } from "vitest";
import { openWith, relayFor, rootId, verifyIssued, type Signed } from "./grove";
import fixture from "./grove.fixture.json";
import p256fx from "./grove.p256.fixture.json";
import vault from "./grove.vault.fixture.json";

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

// Made in Rust (aspen-wire), through the drafts a controller uses for a
// P-256 key in a key vault: the vault's signature had a high s, which
// finish turned low. Only public keys and signatures.
describe("documents from a P-256 issuer key in a key vault", () => {
  const body = JSON.parse(atob(p256fx.cert.v2.payload)) as { not_before: number };
  const at = body.not_before + 3600;
  const notice = p256fx.notice as Signed;

  it("verify: a certificate, through the statement it carries", () => {
    expect(verifyIssued(p256fx.cert, p256fx.root_public, [], at)).toBe(true);
  });

  it("verify: a notice, through the root's statement", () => {
    expect(openWith(notice, "aspen-revoke-v1\0", p256fx.root_public, p256fx.issuers as Signed[], at)).not.toBeNull();
  });

  it("are refused with a signature changed by one byte", () => {
    const sig = atob(notice.sig);
    const bad = btoa(String.fromCharCode(sig.charCodeAt(0) ^ 1) + sig.slice(1));
    expect(openWith({ ...notice, sig: bad }, "aspen-revoke-v1\0", p256fx.root_public, p256fx.issuers as Signed[], at)).toBeNull();
  });

  it("are refused under another document's context", () => {
    expect(openWith(notice, "aspen-roles-v1\0", p256fx.root_public, p256fx.issuers as Signed[], at)).toBeNull();
  });
});

// g2's certificate from the rig controller (aspen-grove 967ba8a), signed by
// a P-256 key in a real Azure key vault through Core's drafts.
describe("a certificate signed in a real key vault", () => {
  const body = JSON.parse(atob(vault.cert.v2.payload)) as { not_before: number; issuer: string };
  it("verifies against the organization's root", () => {
    expect(body.issuer).toBe("iss:58efc854e9dd0cd6");
    expect(verifyIssued(vault.cert, vault.root_public, [], body.not_before + 3600)).toBe(true);
  });
});

describe("relayFor", () => {
  it("keeps a relay address on an http page", () => {
    expect(relayFor("ws://127.0.0.1:7900/relay")).toBe("ws://127.0.0.1:7900/relay");
  });
});
