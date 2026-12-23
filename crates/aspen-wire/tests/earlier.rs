//! Keys, certificates, and sealed messages made by an earlier release still
//! work, and this one makes the same bytes, so an earlier release reads what
//! it makes. `earlier.json` was written by v0.76.1's cryptography crates
//! (ed25519-dalek 2, x25519-dalek 2, p256 0.13). Its keys exist only here.

use aspen_wire::envelope::SealedEnvelope;
use aspen_wire::identity::*;
use p256::ecdsa::{signature::hazmat::PrehashSigner, Signature, SigningKey};
use serde::{Deserialize, Serialize};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/earlier.json");
const LONG: u64 = 100 * 365 * 86400;
const TO: &str = "https://controller.example/api";

#[derive(Serialize, Deserialize)]
struct Earlier {
    root: MeshRoot,
    a: NodeIdentity,
    b: NodeIdentity,
    /// A P-256 issuer the root vouches for, and a certificate it signed.
    vault_secret: Vec<u8>,
    statement: Signed,
    issued: NodeCert,
    a_v2: NodeCert,
    renew: RenewRequest,
    call: Signed,
    relay_sig: Vec<u8>,
    /// From `a` to `b`.
    envelope: SealedEnvelope,
}

fn vault_sign(secret: &[u8], digest: &[u8; 32]) -> Vec<u8> {
    let s: Signature = SigningKey::from_slice(secret)
        .unwrap()
        .sign_prehash(digest)
        .unwrap();
    s.to_bytes().to_vec()
}

/// Writes `earlier.json`. Run it before a change of cryptography crates, and
/// not after: `cargo test -p aspen-wire --test earlier -- --ignored`.
#[test]
#[ignore]
fn write_earlier() {
    let root = MeshRoot::create("acme");
    let (mut a, mut b) = (NodeIdentity::create("a"), NodeIdentity::create("b"));
    a.install_cert(root.certify(&a.join_request()).unwrap())
        .unwrap();
    b.install_cert(root.certify(&b.join_request()).unwrap())
        .unwrap();
    let vault_secret = vec![7u8; 32];
    let key = SigningKey::from_slice(&vault_secret).unwrap();
    let point = key.verifying_key().to_sec1_point(true);
    let st = IssuerStatement::p256(point.as_bytes(), ISSUER_USES, 1, LONG).unwrap();
    let statement = root.vouch(&st).unwrap();
    let iss = Issuer::remote("acme", &root.root_public, statement.clone()).unwrap();
    let d = iss
        .cert_draft(&b.join_request(), "service", None, None, LONG)
        .unwrap();
    let sig = vault_sign(&vault_secret, &d.digest());
    let ana = Person {
        id: "0".repeat(32),
        name: "Ana".into(),
    };
    let e = Earlier {
        issued: d.finish(&sig).unwrap(),
        a_v2: root
            .certify_v2(&a.join_request(), "node", ana.clone(), &ana.id)
            .unwrap(),
        renew: a.renew_request("acme", None).unwrap(),
        call: a
            .sign_call("acme", TO, "/roles", serde_json::json!({ "n": 1 }))
            .unwrap(),
        relay_sig: a.sign_relay_challenge("acme", b"nonce").unwrap(),
        envelope: SealedEnvelope::seal(&a, b.cert.as_ref().unwrap(), b"from before").unwrap(),
        root,
        a,
        b,
        vault_secret,
        statement,
    };
    std::fs::write(FILE, serde_json::to_string_pretty(&e).unwrap() + "\n").unwrap();
}

fn earlier() -> Earlier {
    serde_json::from_slice(&std::fs::read(FILE).unwrap()).unwrap()
}

#[test]
fn what_an_earlier_release_signed_and_sealed_still_opens() {
    let e = earlier();
    let root = e.root.root_public.as_slice();
    for c in [e.a.cert.as_ref().unwrap(), &e.a_v2, &e.issued] {
        c.verify_against(root).unwrap();
    }
    e.statement
        .open::<IssuerStatement>(ISSUER_CTX, root)
        .unwrap();
    e.renew.verify().unwrap();
    Call::open(&e.call, TO, "/roles").unwrap();
    let mut bad = e.issued.clone();
    bad.v2.as_mut().unwrap().sig[40] ^= 1;
    assert!(bad.verify_against(root).is_err());
    let from = e.a.cert.as_ref().unwrap();
    assert_eq!(e.envelope.open(&e.b, from).unwrap(), b"from before");
}

/// Both algorithms sign the same bytes the same way every time, so equal
/// signatures mean an earlier release takes this one's.
#[test]
fn an_earlier_release_would_take_what_this_one_signs() {
    let e = earlier();
    let c = e.root.certify(&e.a.join_request()).unwrap();
    assert_eq!(c.root_sig, e.a.cert.as_ref().unwrap().root_sig);
    assert_eq!(
        e.a.sign_relay_challenge("acme", b"nonce").unwrap(),
        e.relay_sig
    );
    let st: IssuerStatement = e.statement.open(ISSUER_CTX, &e.root.root_public).unwrap();
    assert_eq!(e.root.vouch(&st).unwrap().sig, e.statement.sig);

    // The issuer's key and signature, as a key vault gives them.
    let key = SigningKey::from_slice(&e.vault_secret).unwrap();
    assert_eq!(
        key.verifying_key().to_sec1_point(true).as_bytes(),
        st.public
    );
    let v2 = e.issued.v2.as_ref().unwrap();
    let mut m = CERT_V2_CTX.to_vec();
    m.extend_from_slice(&v2.payload);
    use sha2::Digest as _;
    let sig = vault_sign(&e.vault_secret, &sha2::Sha256::digest(&m).into());
    let sig = Signature::from_slice(&sig).unwrap();
    let low = sig.normalize_s();
    assert_eq!(low.to_bytes().to_vec(), v2.sig);
}
