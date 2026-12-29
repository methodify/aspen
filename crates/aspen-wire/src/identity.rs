//! Mesh root, node identity, certificates, and the enroll/certify/join
//! handshake blobs.
//!
//! The flow (all blobs are paste-able base64 JSON, offline-friendly):
//! 1. `mesh init` — first node creates the root and self-certifies.
//! 2. `mesh enroll` — a new node generates keys and prints a JoinRequest.
//! 3. `mesh certify <blob>` — run where the root key lives; verifies and
//!    prints a NodeCert bundle.
//! 4. `mesh join <blob>` — the new node installs its cert + the root's
//!    public key. From here every peer can verify it with no root contact.

use anyhow::{anyhow, bail, Context, Result};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::b64;

/// What a signature over a cert covers — versioned, order-fixed.
fn cert_signing_bytes(mesh: &str, node: &str, ed_pub: &[u8], x_pub: &[u8]) -> Vec<u8> {
    let mut v = b"aspen-cert-v1\0".to_vec();
    v.extend_from_slice(mesh.as_bytes());
    v.push(0);
    v.extend_from_slice(node.as_bytes());
    v.push(0);
    v.extend_from_slice(ed_pub);
    v.extend_from_slice(x_pub);
    v
}

// ------------------------------------------------- certificate version 2
//
// PROPOSALS-2026-12-I Part 2 §5.4 and 2026-12-I-formats-certificates-and-
// role-lists.md. A version 2 certificate is the version 1 fields plus a
// signed document: the exact bytes, the issuer, and the signature, with a
// context string in front of the bytes so one kind of document can never
// be taken for another. Parse only after verifying. The root still signs
// the version 1 bytes too, so a node without Part 2 keeps accepting it.

/// Context strings for the documents the root signs.
pub const CERT_V2_CTX: &[u8] = b"aspen-cert-v2\0";
pub const NOTICE_CTX: &[u8] = b"aspen-revoke-v1\0";
pub const DIRECTORY_CTX: &[u8] = b"aspen-directory-v1\0";
pub const RENEW_CTX: &[u8] = b"aspen-renew-v1\0";
pub const CALL_CTX: &[u8] = b"aspen-call-v1\0";
pub const ROLES_CTX: &[u8] = b"aspen-roles-v1\0";
/// An organization's terms and its fleet notice ([`crate::fleet`]).
pub const TERMS_CTX: &[u8] = b"aspen-terms-v1\0";
pub const FLEET_CTX: &[u8] = b"aspen-fleet-v1\0";
/// The versions an organization's library published ([`crate::catalog`]).
pub const CATALOG_CTX: &[u8] = b"aspen-catalog-v1\0";
/// The patterns an organization requires of its projects
/// ([`crate::required`]).
pub const REQUIRED_CTX: &[u8] = b"aspen-required-v1\0";
/// An issuer statement: the root vouching for a key that signs for it.
pub const ISSUER_CTX: &[u8] = b"aspen-issuer-v1\0";

/// What an issuer key may sign: the `uses` an issuer statement lists, by
/// the context of the document. `None`: only the root signs that kind
/// (directories, issuer statements, renewals).
pub fn use_for(ctx: &[u8]) -> Option<&'static str> {
    match ctx {
        CERT_V2_CTX => Some("cert"),
        ROLES_CTX => Some("roles"),
        NOTICE_CTX => Some("notice"),
        TERMS_CTX | FLEET_CTX => Some("fleet"),
        CATALOG_CTX | REQUIRED_CTX => Some("catalog"),
        _ => None,
    }
}

/// The uses an issuer statement may list.
pub const ISSUER_USES: &[&str] = &["cert", "roles", "notice", "fleet", "catalog"];

/// The algorithms of issuer keys this release verifies. A node on an older
/// release refuses a document from an issuer of another one, naming it.
pub const ISSUER_ALGS: &[&str] = &["ed25519", "p256"];

/// Check a P-256 key: a compressed SEC1 point (33 bytes), the one form, so
/// a key has one fingerprint and one issuer id.
fn p256_key(public: &[u8]) -> Result<p256::ecdsa::VerifyingKey> {
    if public.len() != 33 {
        bail!(
            "a p256 issuer key is a compressed point of 33 bytes, not {} bytes",
            public.len()
        );
    }
    p256::ecdsa::VerifyingKey::from_sec1_bytes(public).map_err(|_| anyhow!("not a p256 point"))
}

/// Verify ECDSA P-256 over SHA-256 of `msg`: `sig` is the 64-byte `r || s`
/// a key vault's ES256 returns, with `s` in its low half (a high one is
/// refused, so each signature has one form; [`Draft::finish`] makes it so).
fn p256_verify(public: &[u8], msg: &[u8], sig: &[u8]) -> Result<()> {
    use p256::ecdsa::signature::hazmat::PrehashVerifier;
    use sha2::Digest as _;
    let key = p256_key(public)?;
    let sig =
        p256::ecdsa::Signature::from_slice(sig).map_err(|_| anyhow!("malformed p256 signature"))?;
    if sig.normalize_s() != sig {
        bail!("a p256 signature with a high s");
    }
    let digest = sha2::Sha256::digest(msg);
    key.verify_prehash(&digest, &sig)
        .map_err(|_| anyhow!("p256 signature does not verify"))
}

/// How far `not_before` is set back, for clocks that differ.
pub const CLOCK_SLACK: u64 = 300;

/// Lifetimes on a personal mesh (§5.4), in seconds.
pub const CONSOLE_LIFETIME: u64 = 14 * 86400;
/// The longest a console's certificate with the administrator's mark lasts
/// (w-19a1).
pub const ADMIN_LIFETIME: u64 = 86400;
pub const NODE_LIFETIME: u64 = 30 * 86400;

/// The full SHA-256 of a public key, hex: what a revocation notice names.
pub fn key_fingerprint(key: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(key)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The id of a signing key, as a document's `issuer` names it.
pub fn issuer_id(public: &[u8]) -> String {
    format!("root:{}", &key_fingerprint(public)[..16])
}

/// A random id: certificate serials, person ids.
pub fn random_id() -> String {
    crate::random::<16>()
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Signed bytes: `{payload, issuer, sig}`. The signature covers the
/// context string followed by the payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Signed {
    #[serde(with = "b64")]
    pub payload: Vec<u8>,
    pub issuer: String,
    #[serde(with = "b64")]
    pub sig: Vec<u8>,
}

impl Signed {
    fn make<T: Serialize>(key: &SigningKey, ctx: &[u8], doc: &T) -> Result<Self> {
        Self::make_as(key, &issuer_id(&key.verifying_key().to_bytes()), ctx, doc)
    }

    /// Sign as `issuer`: an issuer key signs under its statement's id.
    fn make_as<T: Serialize>(key: &SigningKey, issuer: &str, ctx: &[u8], doc: &T) -> Result<Self> {
        let payload = serde_json::to_vec(doc)?;
        let mut msg = ctx.to_vec();
        msg.extend_from_slice(&payload);
        Ok(Self {
            issuer: issuer.to_owned(),
            sig: key.sign(&msg).to_bytes().to_vec(),
            payload,
        })
    }

    /// Check the signature over the context and payload with `public`, a
    /// key of algorithm `alg`: `ed25519`, or `p256` (an issuer key a key
    /// vault holds, w-9c76).
    fn check_alg(&self, ctx: &[u8], alg: &str, public: &[u8], whose: &str) -> Result<()> {
        match alg {
            "ed25519" => self.check(ctx, public, whose),
            "p256" => {
                let mut msg = ctx.to_vec();
                msg.extend_from_slice(&self.payload);
                p256_verify(public, &msg, &self.sig)
                    .map_err(|e| anyhow!("signature invalid for {whose}: {e}"))
            }
            other => bail!("{whose} uses {other}, which this node can't verify"),
        }
    }

    /// Check the signature over the context and payload with `public`.
    fn check(&self, ctx: &[u8], public: &[u8], whose: &str) -> Result<()> {
        let key_bytes: [u8; 32] = public
            .try_into()
            .map_err(|_| anyhow!("malformed public key for {whose}"))?;
        let key = VerifyingKey::from_bytes(&key_bytes).with_context(|| format!("{whose} key"))?;
        let sig: [u8; 64] = self
            .sig
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("malformed signature"))?;
        let mut msg = ctx.to_vec();
        msg.extend_from_slice(&self.payload);
        key.verify(&msg, &Signature::from_bytes(&sig))
            .map_err(|_| anyhow!("signature invalid for {whose}"))
    }

    /// Verify against the trusted root and parse. Only the root itself:
    /// a personal mesh, or a document only the root signs.
    pub fn open<T: for<'de> Deserialize<'de>>(&self, ctx: &[u8], root_public: &[u8]) -> Result<T> {
        if self.issuer != issuer_id(root_public) {
            bail!("signed by {}, not this mesh's root", self.issuer);
        }
        self.check(ctx, root_public, "this mesh root")?;
        Ok(serde_json::from_slice(&self.payload)?)
    }

    /// Verify and parse a document signed by the root, as [`open`](Self::open),
    /// or by an issuer key the root vouches for: one of `issuers` (signed
    /// issuer statements) names the document's issuer, verifies against
    /// the root, stands at `now`, and lists the use that matches `ctx`. A
    /// certificate issuer can't sign a role list, and the reverse.
    pub fn open_with<T: for<'de> Deserialize<'de>>(
        &self,
        ctx: &[u8],
        root_public: &[u8],
        issuers: &[Signed],
        now: u64,
    ) -> Result<T> {
        if self.issuer == issuer_id(root_public) {
            return self.open(ctx, root_public);
        }
        let Some(want) = use_for(ctx) else {
            bail!(
                "signed by {}; only this mesh's root signs this kind of document",
                self.issuer
            );
        };
        let st = IssuerStatement::find(issuers, &self.issuer, root_public).ok_or_else(|| {
            anyhow!(
                "signed by {}, which this mesh's root doesn't vouch for",
                self.issuer
            )
        })?;
        st.stands(now)?;
        if !st.uses.iter().any(|u| u == want) {
            bail!(
                "issuer {} may sign {}, not a {want}",
                st.id,
                st.uses.join(", ")
            );
        }
        if !ISSUER_ALGS.contains(&st.alg.as_str()) {
            bail!(
                "issuer {} uses {}, which this node can't verify",
                st.id,
                st.alg
            );
        }
        self.check_alg(ctx, &st.alg, &st.public, &format!("issuer {}", st.id))?;
        Ok(serde_json::from_slice(&self.payload)?)
    }

    /// Whether checking this document waits on an issuer statement: an
    /// issuer key signed it, and `issuers` holds no statement for that key
    /// that stands at `now`.
    pub fn wants_statement(&self, root_public: &[u8], issuers: &[Signed], now: u64) -> bool {
        self.issuer != issuer_id(root_public)
            && IssuerStatement::find(issuers, &self.issuer, root_public)
                .is_none_or(|st| st.stands(now).is_err())
    }

    /// Parse without verifying: only for a document already verified
    /// when it was taken in.
    pub fn peek<T: for<'de> Deserialize<'de>>(&self) -> Option<T> {
        serde_json::from_slice(&self.payload).ok()
    }
}

/// Who a certificate belongs to. `id` is stable and opaque; `name` is for
/// display only, and nothing is decided by it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Person {
    pub id: String,
    pub name: String,
}

// --------------------------------------------------------------- issuers
//
// 2026-12-I-formats-certificates-and-role-lists.md, "The chain". An
// organization keeps its root offline and signs day to day with issuer
// keys. The root vouches for each in an issuer statement that names what
// it may sign; nodes pin only the root. On a personal mesh there is no
// statement: the root signs directly.

/// The root vouching for an issuer key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssuerStatement {
    /// What documents signed by the key name as their `issuer`.
    pub id: String,
    #[serde(with = "b64")]
    pub public: Vec<u8>,
    /// `ed25519`. The field leaves room for `p256` (a key vault may hold
    /// only NIST-curve keys) without a format change.
    pub alg: String,
    /// Any of `cert`, `roles`, `notice`, and `fleet`.
    pub uses: Vec<String>,
    pub not_before: u64,
    pub not_after: u64,
}

impl IssuerStatement {
    /// A statement for an ed25519 key: `id` is `iss:` and the start of the
    /// key's fingerprint.
    /// A statement for a P-256 key a key vault holds (w-9c76): `public`
    /// is the compressed point (33 bytes); `id` is `iss:` and the start of
    /// its fingerprint, as for an ed25519 key.
    pub fn p256(public: &[u8], uses: &[&str], not_before: u64, not_after: u64) -> Result<Self> {
        p256_key(public)?;
        let mut st = Self::ed25519(public, uses, not_before, not_after)?;
        st.alg = "p256".into();
        Ok(st)
    }

    pub fn ed25519(public: &[u8], uses: &[&str], not_before: u64, not_after: u64) -> Result<Self> {
        for u in uses {
            if !ISSUER_USES.contains(u) {
                bail!("an issuer may sign cert, roles, notice, fleet, or catalog, not {u:?}");
            }
        }
        if uses.is_empty() {
            bail!("an issuer statement lists at least one use");
        }
        Ok(Self {
            id: format!("iss:{}", &key_fingerprint(public)[..16]),
            public: public.to_vec(),
            alg: "ed25519".into(),
            uses: uses.iter().map(|u| u.to_string()).collect(),
            not_before,
            not_after,
        })
    }

    /// Whether the statement stands at `now` (with the clock slack).
    pub fn stands(&self, now: u64) -> Result<()> {
        if now + CLOCK_SLACK < self.not_before {
            bail!("issuer {} isn't valid yet", self.id);
        }
        if now > self.not_after {
            bail!("issuer {} expired", self.id);
        }
        Ok(())
    }

    /// The statement in `issuers` for `id` that verifies against the root.
    pub fn find(issuers: &[Signed], id: &str, root_public: &[u8]) -> Option<Self> {
        issuers
            .iter()
            .filter_map(|s| s.open::<IssuerStatement>(ISSUER_CTX, root_public).ok())
            .filter(|st| st.id == id)
            .max_by_key(|st| st.not_after)
    }
}

/// A document for an issuer key this process doesn't hold (w-9c76): the
/// key vault signs [`Draft::digest`] (ES256 takes the SHA-256), and
/// [`Draft::finish`] turns its signature into the document. Plain data, so
/// it can wait across the vault's call.
pub struct Draft<T> {
    ctx: &'static [u8],
    payload: Vec<u8>,
    issuer: String,
    alg: String,
    public: Vec<u8>,
    into: Box<dyn FnOnce(Signed) -> T + Send>,
}

impl<T> Draft<T> {
    /// The exact bytes the signature covers: the context, then the payload.
    pub fn message(&self) -> Vec<u8> {
        let mut m = self.ctx.to_vec();
        m.extend_from_slice(&self.payload);
        m
    }

    /// SHA-256 of [`Draft::message`]: what a key vault's ES256 sign takes.
    pub fn digest(&self) -> [u8; 32] {
        use sha2::Digest as _;
        sha2::Sha256::digest(self.message()).into()
    }

    /// The document, from the key's signature over the message. A P-256
    /// signature is the 64-byte `r || s` a vault returns; a high `s` is
    /// turned into its low form. The signature is checked against the
    /// issuer statement's key, so a wrong key or a garbled answer fails
    /// here, not on every node.
    pub fn finish(self, sig: &[u8]) -> Result<T> {
        let sig = if self.alg == "p256" {
            let s = p256::ecdsa::Signature::from_slice(sig)
                .map_err(|_| anyhow!("malformed p256 signature: want 64 bytes r || s"))?;
            s.normalize_s().to_bytes().to_vec()
        } else {
            sig.to_vec()
        };
        let signed = Signed {
            payload: self.payload,
            issuer: self.issuer,
            sig,
        };
        signed.check_alg(
            self.ctx,
            &self.alg,
            &self.public,
            &format!("issuer {}", signed.issuer),
        )?;
        Ok((self.into)(signed))
    }
}

/// An issuer key and the id of its statement: signs certificates, role
/// lists, and notices for the root, as [`MeshRoot`] does on a personal
/// mesh. The controller of an organization signs with this.
pub struct Issuer {
    /// None for a key this process doesn't hold (a key vault's): it makes
    /// [`Draft`]s, and the vault signs them.
    key: Option<SigningKey>,
    /// The statement's id, which documents name as their issuer.
    pub id: String,
    /// The mesh (organization) it signs for.
    pub org: String,
    /// The root's public key, carried in certificates as a convenience.
    pub root_public: Vec<u8>,
    /// The statement itself, when known: carried in the certificates it
    /// signs, so a node or relay that holds only the root can check them.
    pub statement: Option<Signed>,
}

impl Issuer {
    /// An issuer from its 32-byte ed25519 secret and its statement's id.
    pub fn new(secret: &[u8], id: &str, org: &str, root_public: &[u8]) -> Result<Self> {
        let bytes: [u8; 32] = secret
            .try_into()
            .map_err(|_| anyhow!("malformed issuer secret"))?;
        Ok(Self {
            key: Some(SigningKey::from_bytes(&bytes)),
            id: id.to_owned(),
            org: org.to_owned(),
            root_public: root_public.to_vec(),
            statement: None,
        })
    }

    /// An issuer whose key this process doesn't hold (w-9c76): a key
    /// vault's. `statement` is the root's statement for that key, which
    /// names its id and algorithm and is carried in its certificates. It
    /// makes drafts ([`Issuer::cert_draft`], [`Issuer::roles_draft`],
    /// [`Issuer::notice_draft`]); the key-holding calls fail.
    pub fn remote(org: &str, root_public: &[u8], statement: Signed) -> Result<Self> {
        let st: IssuerStatement = statement
            .open(ISSUER_CTX, root_public)
            .context("the issuer statement doesn't verify against the root")?;
        if !ISSUER_ALGS.contains(&st.alg.as_str()) {
            bail!(
                "issuer {} uses {}, which this release can't verify",
                st.id,
                st.alg
            );
        }
        Ok(Self {
            key: None,
            id: st.id,
            org: org.to_owned(),
            root_public: root_public.to_vec(),
            statement: Some(statement),
        })
    }

    fn key(&self) -> Result<&SigningKey> {
        self.key.as_ref().ok_or_else(|| {
            anyhow!(
                "issuer {} signs in its key vault: make a draft and finish it",
                self.id
            )
        })
    }

    /// Carry `statement` in the certificates this issuer signs.
    pub fn with_statement(mut self, statement: Signed) -> Self {
        self.statement = Some(statement);
        self
    }

    /// Mint a version 2 certificate: `node`, `console`, `workspace`
    /// (someone's), or `service` (no person). It carries no version 1
    /// signature, since only the root makes those: an organization never
    /// issues or accepts version 1.
    pub fn certify_v2(
        &self,
        req: &JoinRequest,
        kind: &str,
        person: Option<Person>,
        owner: Option<&str>,
        lifetime: u64,
    ) -> Result<NodeCert> {
        let (body, shell) = self.cert_parts(req, kind, person, owner, lifetime)?;
        self.sign_cert(body, shell)
    }

    /// The certificate of an administrator's console (w-19a1): of kind
    /// `console`, with the mark that lets it update the organization's own
    /// machines. It lasts [`ADMIN_LIFETIME`] at most. When the person stops
    /// being an administrator, revoke it by its serial.
    pub fn certify_admin_console(
        &self,
        req: &JoinRequest,
        person: Person,
        owner: Option<&str>,
        lifetime: u64,
    ) -> Result<NodeCert> {
        let (body, shell) = self.admin_parts(req, person, owner, lifetime)?;
        self.sign_cert(body, shell)
    }

    fn sign_cert(&self, body: CertBody, shell: NodeCert) -> Result<NodeCert> {
        Ok(NodeCert {
            v2: Some(Signed::make_as(self.key()?, &self.id, CERT_V2_CTX, &body)?),
            ..shell
        })
    }

    fn admin_parts(
        &self,
        req: &JoinRequest,
        person: Person,
        owner: Option<&str>,
        lifetime: u64,
    ) -> Result<(CertBody, NodeCert)> {
        if lifetime > ADMIN_LIFETIME {
            bail!("the certificate of an administrator's console lasts 24 hours at most");
        }
        let (mut body, shell) = self.cert_parts(req, "console", Some(person), owner, lifetime)?;
        body.admin = true;
        Ok((body, shell))
    }

    /// [`Issuer::certify_v2`] for a key in a key vault: the vault signs
    /// the draft's digest, and [`Draft::finish`] makes the certificate.
    pub fn cert_draft(
        &self,
        req: &JoinRequest,
        kind: &str,
        person: Option<Person>,
        owner: Option<&str>,
        lifetime: u64,
    ) -> Result<Draft<NodeCert>> {
        let (body, shell) = self.cert_parts(req, kind, person, owner, lifetime)?;
        self.draft(CERT_V2_CTX, &body, move |s| NodeCert {
            v2: Some(s),
            ..shell
        })
    }

    /// [`Issuer::certify_admin_console`] for a key in a key vault.
    pub fn admin_console_draft(
        &self,
        req: &JoinRequest,
        person: Person,
        owner: Option<&str>,
        lifetime: u64,
    ) -> Result<Draft<NodeCert>> {
        let (body, shell) = self.admin_parts(req, person, owner, lifetime)?;
        self.draft(CERT_V2_CTX, &body, move |s| NodeCert {
            v2: Some(s),
            ..shell
        })
    }

    /// A role list for a key in a key vault, as [`Issuer::sign_roles`].
    pub fn roles_draft(&self, r: &RoleList) -> Result<Draft<Signed>> {
        self.draft(ROLES_CTX, r, |s| s)
    }

    /// A revocation notice for a key in a key vault, as
    /// [`Issuer::sign_notice`].
    pub fn notice_draft(&self, n: &Notice) -> Result<Draft<Signed>> {
        self.draft(NOTICE_CTX, n, |s| s)
    }

    /// An organization's terms for a key in a key vault, as
    /// [`Issuer::sign_terms`].
    pub fn terms_draft(&self, t: &crate::fleet::Terms) -> Result<Draft<Signed>> {
        self.draft(TERMS_CTX, t, |s| s)
    }

    /// A fleet notice for a key in a key vault, as [`Issuer::sign_fleet`].
    pub fn fleet_draft(&self, n: &crate::fleet::FleetNotice) -> Result<Draft<Signed>> {
        self.draft(FLEET_CTX, n, |s| s)
    }

    /// A library's catalog for a key in a key vault, as
    /// [`Issuer::sign_catalog`].
    pub fn catalog_draft(&self, c: &crate::catalog::Catalog) -> Result<Draft<Signed>> {
        self.draft(CATALOG_CTX, c, |s| s)
    }

    /// The required patterns for a key in a key vault, as
    /// [`Issuer::sign_required`].
    pub fn required_draft(&self, r: &crate::required::Required) -> Result<Draft<Signed>> {
        self.draft(REQUIRED_CTX, r, |s| s)
    }

    fn draft<T, D: Serialize>(
        &self,
        ctx: &'static [u8],
        doc: &D,
        into: impl FnOnce(Signed) -> T + Send + 'static,
    ) -> Result<Draft<T>> {
        let st: IssuerStatement = self
            .statement
            .as_ref()
            .ok_or_else(|| {
                anyhow!(
                    "issuer {} has no statement to check a signature with",
                    self.id
                )
            })?
            .open(ISSUER_CTX, &self.root_public)?;
        Ok(Draft {
            ctx,
            payload: serde_json::to_vec(doc)?,
            issuer: self.id.clone(),
            alg: st.alg,
            public: st.public,
            into: Box::new(into),
        })
    }

    /// The body and the rest of a version 2 certificate, unsigned.
    fn cert_parts(
        &self,
        req: &JoinRequest,
        kind: &str,
        person: Option<Person>,
        owner: Option<&str>,
        lifetime: u64,
    ) -> Result<(CertBody, NodeCert)> {
        check_name(&req.node)?;
        check_kind(kind, person.is_some())?;
        let now = now_secs();
        let body = CertBody {
            v: 2,
            org: self.org.clone(),
            kind: kind.to_owned(),
            name: req.node.clone(),
            ed_public: req.ed_public.clone(),
            x_public: req.x_public.clone(),
            person,
            owner: owner.map(str::to_owned),
            not_before: now.saturating_sub(CLOCK_SLACK),
            not_after: now + lifetime,
            serial: random_id(),
            issuer: self.id.clone(),
            admin: false,
        };
        let shell = NodeCert {
            mesh: self.org.clone(),
            node: req.node.clone(),
            ed_public: req.ed_public.clone(),
            x_public: req.x_public.clone(),
            root_public: self.root_public.clone(),
            root_sig: Vec::new(),
            v2: None,
            issuer_statement: self.statement.clone(),
        };
        Ok((body, shell))
    }

    /// Sign a project's role list.
    pub fn sign_roles(&self, r: &RoleList) -> Result<Signed> {
        Signed::make_as(self.key()?, &self.id, ROLES_CTX, r)
    }

    /// Sign a revocation notice.
    pub fn sign_notice(&self, n: &Notice) -> Result<Signed> {
        Signed::make_as(self.key()?, &self.id, NOTICE_CTX, n)
    }

    /// Sign an organization's terms.
    pub fn sign_terms(&self, t: &crate::fleet::Terms) -> Result<Signed> {
        Signed::make_as(self.key()?, &self.id, TERMS_CTX, t)
    }

    /// Sign a fleet notice.
    pub fn sign_fleet(&self, n: &crate::fleet::FleetNotice) -> Result<Signed> {
        Signed::make_as(self.key()?, &self.id, FLEET_CTX, n)
    }

    /// Sign a library's catalog.
    pub fn sign_catalog(&self, c: &crate::catalog::Catalog) -> Result<Signed> {
        Signed::make_as(self.key()?, &self.id, CATALOG_CTX, c)
    }

    /// Sign the organization's list of required patterns.
    pub fn sign_required(&self, r: &crate::required::Required) -> Result<Signed> {
        Signed::make_as(self.key()?, &self.id, REQUIRED_CTX, r)
    }
}

/// Node names are `[A-Za-z0-9_-]+`.
fn check_name(node: &str) -> Result<()> {
    if node.is_empty()
        || !node
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        bail!("node names are [A-Za-z0-9_-]+");
    }
    Ok(())
}

/// The kinds an issuer signs: `service` has no person, every other kind
/// names one.
fn check_kind(kind: &str, has_person: bool) -> Result<()> {
    match (kind, has_person) {
        ("node" | "console" | "workspace", true) | ("service", false) => Ok(()),
        ("service", true) => bail!("a service certificate has no person"),
        ("node" | "console" | "workspace", false) => bail!("a {kind} certificate names its person"),
        _ => bail!("kind must be node, console, workspace, or service, not {kind:?}"),
    }
}

/// The signed body of a version 2 certificate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CertBody {
    pub v: u32,
    /// The trust domain: the mesh name on a personal mesh.
    pub org: String,
    /// `node` or `console` (`workspace` and `service` are an organization's).
    pub kind: String,
    pub name: String,
    #[serde(with = "b64")]
    pub ed_public: Vec<u8>,
    #[serde(with = "b64")]
    pub x_public: Vec<u8>,
    pub person: Option<Person>,
    /// The person who owns the trust domain, so every node knows who "the
    /// owner" is from its own certificate (a version 1 certificate is
    /// treated as theirs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub not_before: u64,
    pub not_after: u64,
    pub serial: String,
    pub issuer: String,
    /// The console of one of the organization's administrators (w-19a1).
    /// Read it with [`NodeCert::admin_console`], which says when it counts.
    /// A node older than the mark ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub admin: bool,
}

/// A root-signed revocation notice (§5.4). The highest serial wins.
/// `revoked` holds certificate serials and key fingerprints; a fingerprint
/// revokes a key whatever certificates it holds, version 1 included.
/// `min_cert: 2` stops version 1 certificates being accepted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Notice {
    pub mesh: String,
    pub serial: u64,
    #[serde(default)]
    pub revoked: Vec<String>,
    #[serde(default = "one")]
    pub min_cert: u32,
    pub issued_at: u64,
}
fn one() -> u32 {
    1
}

// ---------------------------------------------------------- role lists
//
// 2026-12-I-formats-certificates-and-role-lists.md, "Role list, version
// 1": one signed list for each project, naming its members and what each
// role may do. Roles are data and capabilities are code: a node knows the
// capability names below and nothing about role names, and ignores a
// capability it doesn't know, so an older node denies what it doesn't
// understand.

/// Every capability a role may grant.
pub const CAPABILITIES: &[&str] = &[
    "project.read",
    "project.admin",
    "files.write",
    "memory.write",
    "work.write",
    "work.request",
    "proposal.write",
    "proposal.comment",
    "proposal.approve",
    "gate.sign",
    "agent.run.read",
    "agent.run.write",
    "agent.message",
    "consult.ask",
    "desk.read",
    "desk.control",
    // Read the project's code on another person's machine that allows it.
    "code.read",
];

/// How long a role list lasts on a personal mesh, and when the console
/// warns that it is running out.
pub const ROLES_LIFETIME: u64 = 30 * 86400;
pub const ROLES_WARN: u64 = 7 * 86400;

/// The starting roles (PROPOSALS-2026-12-I Part 2 §5.3): owner, builder,
/// and observer. Others, such as contributor and reviewer, are data.
pub fn starting_roles() -> std::collections::BTreeMap<String, Vec<String>> {
    let all: Vec<String> = CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let builder: Vec<String> = [
        "project.read",
        "files.write",
        "memory.write",
        "work.write",
        "work.request",
        "proposal.write",
        "proposal.comment",
        "proposal.approve",
        "gate.sign",
        "agent.run.read",
        "agent.run.write",
        "agent.message",
        "consult.ask",
        "desk.read",
        "code.read",
    ]
    .iter()
    .map(|c| c.to_string())
    .collect();
    let mut m = std::collections::BTreeMap::new();
    m.insert("owner".to_owned(), all);
    m.insert("builder".to_owned(), builder);
    m.insert("observer".to_owned(), vec!["project.read".to_owned()]);
    m
}

/// One member of a project.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoleMember {
    pub person: String,
    #[serde(default)]
    pub name: String,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// A project's role list.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoleList {
    pub v: u32,
    /// The mesh (an organization's name, later).
    pub org: String,
    pub project: String,
    pub serial: u64,
    pub issued_at: u64,
    pub not_after: u64,
    pub roles: std::collections::BTreeMap<String, Vec<String>>,
    pub members: Vec<RoleMember>,
    /// The `service` nodes that hold the project, by certificate name
    /// (Proposal 2026-12-J §4.2): a project home. A `service` certificate
    /// alone grants nothing; a node holds only the projects whose list
    /// names it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service: Vec<ServiceEntry>,
    /// What the signer decided for the project (§4.5, §7).
    #[serde(default, skip_serializing_if = "RoleSettings::is_empty")]
    pub settings: RoleSettings,
}

/// A `service` node a role list names.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServiceEntry {
    /// The node's certificate name.
    pub name: String,
    /// What it does for the project, such as `project-home`.
    #[serde(default)]
    pub service: String,
}

/// A role list's settings. A field a node doesn't know is kept, so a list
/// signed by a newer signer still says the same when shown.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct RoleSettings {
    /// What a removed member's node does with its copy: `hide` or
    /// `delete`. Absent: `delete` in an organization, `hide` on a
    /// personal mesh (§8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_removal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_retention_days: Option<u64>,
    #[serde(flatten)]
    pub other: std::collections::BTreeMap<String, serde_json::Value>,
}

impl RoleSettings {
    pub fn is_empty(&self) -> bool {
        self.on_removal.is_none()
            && self.transcript_retention_days.is_none()
            && self.other.is_empty()
    }
}

impl RoleList {
    /// Whether the list names node `name` as a `service` holder.
    pub fn names_service(&self, name: &str) -> bool {
        self.service.iter().any(|s| s.name == name)
    }

    /// The role a person holds here, if any.
    pub fn role_of(&self, person: &str) -> Option<&str> {
        self.members
            .iter()
            .find(|m| m.person == person)
            .map(|m| m.role.as_str())
    }

    /// Whether `person` holds `cap` at `now`. A list past its `not_after`
    /// allows only `project.read`, to existing members, until a fresh one
    /// arrives.
    pub fn allows(&self, person: &str, cap: &str, now: u64) -> bool {
        let Some(role) = self.role_of(person) else {
            return false;
        };
        if now > self.not_after && cap != "project.read" {
            return false;
        }
        self.roles
            .get(role)
            .is_some_and(|caps| caps.iter().any(|c| c == cap))
    }
}

/// One person in the directory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub owner: bool,
}

/// The personal mesh's directory: a convenience for showing names. No
/// check reads it (§5.1).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Directory {
    pub mesh: String,
    pub serial: u64,
    pub people: Vec<DirectoryEntry>,
}

/// A renewal request: proves possession with the subject's own key and
/// names its registered record (mesh, name, keys), never the current
/// certificate, so an expired certificate renews like a valid one. A
/// version 1 certificate rides along the first time, so the root can
/// register a subject it has no record of.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenewRequest {
    pub mesh: String,
    pub name: String,
    #[serde(with = "b64")]
    pub ed_public: Vec<u8>,
    #[serde(with = "b64")]
    pub x_public: Vec<u8>,
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v1: Option<NodeCert>,
    #[serde(with = "b64")]
    pub sig: Vec<u8>,
}

fn renew_bytes(mesh: &str, name: &str, ed: &[u8], x: &[u8], at: u64) -> Vec<u8> {
    let mut v = RENEW_CTX.to_vec();
    v.extend_from_slice(mesh.as_bytes());
    v.push(0);
    v.extend_from_slice(name.as_bytes());
    v.push(0);
    v.extend_from_slice(ed);
    v.extend_from_slice(x);
    v.extend_from_slice(&at.to_be_bytes());
    v
}

impl RenewRequest {
    /// Check the subject's signature. Freshness is the server's call.
    pub fn verify(&self) -> Result<()> {
        let b: [u8; 32] = self
            .ed_public
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("malformed public key"))?;
        let key = VerifyingKey::from_bytes(&b)?;
        let sig: [u8; 64] = self
            .sig
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("malformed signature"))?;
        key.verify(
            &renew_bytes(
                &self.mesh,
                &self.name,
                &self.ed_public,
                &self.x_public,
                self.at,
            ),
            &Signature::from_bytes(&sig),
        )
        .map_err(|_| anyhow!("renewal request signature invalid"))
    }
}

/// One call to an organization's controller, signed by the machine that
/// makes it and bound to what it asks for (w-c092). A [`RenewRequest`]
/// proves only who asks: captured, it can be sent to any other route. This
/// one names the route, the controller, and every field of the call, so the
/// controller can refuse it anywhere else, and a second time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Call {
    pub v: u32,
    /// The organization, and the machine's name and keys, as registered.
    pub org: String,
    pub name: String,
    #[serde(with = "b64")]
    pub ed_public: Vec<u8>,
    #[serde(with = "b64")]
    pub x_public: Vec<u8>,
    /// The controller's API address, as its well-known document gives it.
    pub to: String,
    /// The route under it, for example `/cert/renew`.
    pub route: String,
    pub at: u64,
    /// New for each call.
    pub nonce: String,
    /// The call's other fields.
    pub fields: serde_json::Value,
}

impl Call {
    /// Check a call that came to `route` of the controller at `to`: its
    /// form, its signature with the key it names, and that it was made for
    /// this place. Whether the key is a known machine's, the time is near,
    /// and the nonce is new is the controller's to check.
    pub fn open(signed: &Signed, to: &str, route: &str) -> Result<Self> {
        let c: Self = serde_json::from_slice(&signed.payload).context("not a signed call")?;
        if c.v != 1 {
            bail!("a signed call of version {}; this one reads 1", c.v);
        }
        if signed.issuer != issuer_id(&c.ed_public) {
            bail!("the call names another key than the one that signed it");
        }
        signed.check(CALL_CTX, &c.ed_public, "the calling machine")?;
        if c.route != route {
            bail!("the call was signed for {}, not {route}", c.route);
        }
        if c.to.trim_end_matches('/') != to.trim_end_matches('/') {
            bail!("the call was signed for the controller at {}", c.to);
        }
        Ok(c)
    }
}

/// The mesh root: the user-held keypair. Lives only where the user puts it;
/// peers never need it — only its public half rides in certs and configs.
#[derive(Serialize, Deserialize)]
pub struct MeshRoot {
    pub mesh: String,
    #[serde(with = "b64")]
    pub root_secret: Vec<u8>,
    #[serde(with = "b64")]
    pub root_public: Vec<u8>,
}

impl MeshRoot {
    pub fn create(mesh: &str) -> Self {
        let key = SigningKey::from_bytes(&crate::random());
        Self {
            mesh: mesh.to_owned(),
            root_public: key.verifying_key().to_bytes().to_vec(),
            root_secret: key.to_bytes().to_vec(),
        }
    }

    fn signing_key(&self) -> Result<SigningKey> {
        let bytes: [u8; 32] = self
            .root_secret
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("malformed root secret"))?;
        Ok(SigningKey::from_bytes(&bytes))
    }

    /// Mint a version 2 certificate (§5.4): the version 1 signature, so a
    /// node without Part 2 still accepts it, plus the signed body.
    pub fn certify_v2(
        &self,
        req: &JoinRequest,
        kind: &str,
        person: Person,
        owner: &str,
    ) -> Result<NodeCert> {
        self.certify_v2_for(req, kind, person, owner, None)
    }

    /// `certify_v2` with a lifetime other than the kind's (tests).
    pub fn certify_v2_for(
        &self,
        req: &JoinRequest,
        kind: &str,
        person: Person,
        owner: &str,
        lifetime: Option<u64>,
    ) -> Result<NodeCert> {
        if !matches!(kind, "node" | "console") {
            bail!("kind must be node or console, not {kind:?}");
        }
        let mut cert = self.certify(req)?;
        let now = now_secs();
        let life = lifetime.unwrap_or(if kind == "console" {
            CONSOLE_LIFETIME
        } else {
            NODE_LIFETIME
        });
        let body = CertBody {
            v: 2,
            org: self.mesh.clone(),
            kind: kind.to_owned(),
            name: req.node.clone(),
            ed_public: req.ed_public.clone(),
            x_public: req.x_public.clone(),
            person: Some(person),
            owner: Some(owner.to_owned()),
            // A little slack for clocks that differ.
            not_before: now.saturating_sub(CLOCK_SLACK),
            not_after: now + life,
            serial: random_id(),
            issuer: issuer_id(&self.root_public),
            admin: false,
        };
        cert.v2 = Some(Signed::make(&self.signing_key()?, CERT_V2_CTX, &body)?);
        Ok(cert)
    }

    /// Sign a revocation notice.
    pub fn sign_notice(&self, n: &Notice) -> Result<Signed> {
        Signed::make(&self.signing_key()?, NOTICE_CTX, n)
    }

    /// Sign a directory.
    pub fn sign_directory(&self, d: &Directory) -> Result<Signed> {
        Signed::make(&self.signing_key()?, DIRECTORY_CTX, d)
    }

    /// Sign a project's role list.
    pub fn sign_roles(&self, r: &RoleList) -> Result<Signed> {
        Signed::make(&self.signing_key()?, ROLES_CTX, r)
    }

    /// Vouch for an issuer key: sign its statement.
    pub fn vouch(&self, st: &IssuerStatement) -> Result<Signed> {
        Signed::make(&self.signing_key()?, ISSUER_CTX, st)
    }

    /// Verify an enroll request and mint the node's certificate.
    pub fn certify(&self, req: &JoinRequest) -> Result<NodeCert> {
        check_name(&req.node)?;
        let key = self.signing_key()?;
        let msg = cert_signing_bytes(&self.mesh, &req.node, &req.ed_public, &req.x_public);
        let sig = key.sign(&msg);
        Ok(NodeCert {
            mesh: self.mesh.clone(),
            node: req.node.clone(),
            ed_public: req.ed_public.clone(),
            x_public: req.x_public.clone(),
            root_public: self.root_public.clone(),
            root_sig: sig.to_bytes().to_vec(),
            v2: None,
            issuer_statement: None,
        })
    }
}

/// The mesh's TLS certificate authority (docs/TLS.md): a P-256 X.509 CA
/// kept beside the root key, vouched for by the Ed25519 root. `root_sig`
/// covers `aspen-tls-ca-v1\0<mesh>\0<sha256(der)>`, so every member and
/// every console can check the CA came from the mesh root with no root
/// online — the same way a node cert is checked.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TlsCa {
    pub mesh: String,
    #[serde(with = "b64")]
    pub der: Vec<u8>,
    #[serde(with = "b64")]
    pub root_sig: Vec<u8>,
}

fn tls_ca_signing_bytes(mesh: &str, der: &[u8]) -> Vec<u8> {
    use sha2::Digest as _;
    let mut v = b"aspen-tls-ca-v1\0".to_vec();
    v.extend_from_slice(mesh.as_bytes());
    v.push(0);
    v.extend_from_slice(&sha2::Sha256::digest(der));
    v
}

impl TlsCa {
    pub fn verify_against(&self, trusted_root_public: &[u8]) -> Result<()> {
        let root_bytes: [u8; 32] = trusted_root_public
            .try_into()
            .map_err(|_| anyhow!("malformed root public key"))?;
        let root = VerifyingKey::from_bytes(&root_bytes).context("root public key")?;
        let sig_bytes: [u8; 64] = self
            .root_sig
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("malformed CA signature"))?;
        root.verify(
            &tls_ca_signing_bytes(&self.mesh, &self.der),
            &Signature::from_bytes(&sig_bytes),
        )
        .map_err(|_| anyhow!("TLS CA signature invalid for this mesh root"))
    }

    /// SHA-256 of the DER, colon-separated hex — what trust stores show.
    pub fn fingerprint(&self) -> String {
        use sha2::Digest as _;
        sha2::Sha256::digest(&self.der)
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":")
    }
}

impl MeshRoot {
    /// Vouch for a TLS CA certificate (DER) as this mesh's.
    pub fn sign_tls_ca(&self, der: &[u8]) -> Result<TlsCa> {
        let key = self.signing_key()?;
        let sig = key.sign(&tls_ca_signing_bytes(&self.mesh, der));
        Ok(TlsCa {
            mesh: self.mesh.clone(),
            der: der.to_vec(),
            root_sig: sig.to_bytes().to_vec(),
        })
    }
}

/// A node's own keys (secret halves stay on the node, mode-0600).
#[derive(Serialize, Deserialize)]
pub struct NodeIdentity {
    pub node: String,
    #[serde(with = "b64")]
    pub ed_secret: Vec<u8>,
    #[serde(with = "b64")]
    pub ed_public: Vec<u8>,
    #[serde(with = "b64")]
    pub x_secret: Vec<u8>,
    #[serde(with = "b64")]
    pub x_public: Vec<u8>,
    /// Present once certified (the primary mesh).
    pub cert: Option<NodeCert>,
    /// Certs for additional meshes (docs/MESHES.md): one keypair, N roots.
    #[serde(default)]
    pub certs: Vec<NodeCert>,
}

impl NodeIdentity {
    pub fn create(node: &str) -> Self {
        let ed = SigningKey::from_bytes(&crate::random());
        let x = x25519_dalek::StaticSecret::from(crate::random::<32>());
        let x_pub = x25519_dalek::PublicKey::from(&x);
        Self {
            node: node.to_owned(),
            ed_public: ed.verifying_key().to_bytes().to_vec(),
            ed_secret: ed.to_bytes().to_vec(),
            x_public: x_pub.to_bytes().to_vec(),
            x_secret: x.to_bytes().to_vec(),
            cert: None,
            certs: Vec::new(),
        }
    }

    /// The cert for one mesh, if held.
    pub fn cert_for(&self, mesh: &str) -> Option<&NodeCert> {
        if let Some(c) = &self.cert {
            if c.mesh == mesh {
                return Some(c);
            }
        }
        self.certs.iter().find(|c| c.mesh == mesh)
    }

    /// Install a cert for an additional mesh (same keys, same name).
    pub fn install_extra_cert(&mut self, cert: NodeCert) -> Result<()> {
        if cert.node != self.node {
            bail!(
                "cert names node {:?}, this node is {:?}",
                cert.node,
                self.node
            );
        }
        if cert.ed_public != self.ed_public || cert.x_public != self.x_public {
            bail!("cert covers different keys than this node holds");
        }
        cert.verify_against(&cert.root_public)?;
        if self.cert.as_ref().is_some_and(|c| c.mesh == cert.mesh) {
            bail!("already certified in mesh {:?} (the primary)", cert.mesh);
        }
        self.certs.retain(|c| c.mesh != cert.mesh);
        self.certs.push(cert);
        Ok(())
    }

    /// Drop the cert for an additional mesh; returns whether one was held.
    pub fn remove_extra_cert(&mut self, mesh: &str) -> bool {
        let before = self.certs.len();
        self.certs.retain(|c| c.mesh != mesh);
        self.certs.len() != before
    }

    pub fn join_request(&self) -> JoinRequest {
        JoinRequest {
            node: self.node.clone(),
            ed_public: self.ed_public.clone(),
            x_public: self.x_public.clone(),
        }
    }

    pub fn signing_key(&self) -> Result<SigningKey> {
        let bytes: [u8; 32] = self
            .ed_secret
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("malformed node secret"))?;
        Ok(SigningKey::from_bytes(&bytes))
    }

    /// A renewal request for this identity's certificate in `mesh`.
    pub fn renew_request(&self, mesh: &str, v1: Option<NodeCert>) -> Result<RenewRequest> {
        let at = now_secs();
        let sig = self.signing_key()?.sign(&renew_bytes(
            mesh,
            &self.node,
            &self.ed_public,
            &self.x_public,
            at,
        ));
        Ok(RenewRequest {
            mesh: mesh.to_owned(),
            name: self.node.clone(),
            ed_public: self.ed_public.clone(),
            x_public: self.x_public.clone(),
            at,
            v1,
            sig: sig.to_bytes().to_vec(),
        })
    }

    /// A call to the controller at `to`, bound to its route and fields.
    pub fn sign_call(
        &self,
        org: &str,
        to: &str,
        route: &str,
        fields: serde_json::Value,
    ) -> Result<Signed> {
        let call = Call {
            v: 1,
            org: org.to_owned(),
            name: self.node.clone(),
            ed_public: self.ed_public.clone(),
            x_public: self.x_public.clone(),
            to: to.trim_end_matches('/').to_owned(),
            route: route.to_owned(),
            at: now_secs(),
            nonce: random_id(),
            fields,
        };
        Signed::make(&self.signing_key()?, CALL_CTX, &call)
    }

    /// Sign a relay's challenge nonce, proving key possession at register.
    pub fn sign_relay_challenge(&self, mesh: &str, nonce: &[u8]) -> Result<Vec<u8>> {
        let ctx = crate::relay::challenge_context(mesh, &self.node, nonce);
        Ok(self.signing_key()?.sign(&ctx).to_bytes().to_vec())
    }

    pub fn x_secret_key(&self) -> Result<x25519_dalek::StaticSecret> {
        let bytes: [u8; 32] = self
            .x_secret
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("malformed node x25519 secret"))?;
        Ok(x25519_dalek::StaticSecret::from(bytes))
    }

    /// Install a cert minted for this identity, verifying it actually is.
    pub fn install_cert(&mut self, cert: NodeCert) -> Result<()> {
        if cert.node != self.node {
            bail!(
                "cert names node {:?}, this node is {:?}",
                cert.node,
                self.node
            );
        }
        if cert.ed_public != self.ed_public || cert.x_public != self.x_public {
            bail!("cert covers different keys than this node holds");
        }
        cert.verify_against(&cert.root_public)?;
        self.cert = Some(cert);
        Ok(())
    }
}

/// The enroll blob a new node prints for the root holder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinRequest {
    pub node: String,
    #[serde(with = "b64")]
    pub ed_public: Vec<u8>,
    #[serde(with = "b64")]
    pub x_public: Vec<u8>,
}

/// A root-signed statement binding a node name to its public keys. Any
/// mesh member can verify any other with only the root public key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeCert {
    pub mesh: String,
    pub node: String,
    #[serde(with = "b64")]
    pub ed_public: Vec<u8>,
    #[serde(with = "b64")]
    pub x_public: Vec<u8>,
    #[serde(with = "b64")]
    pub root_public: Vec<u8>,
    #[serde(with = "b64")]
    pub root_sig: Vec<u8>,
    /// Version 2 (§5.4): the signed body. Absent on a version 1 certificate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v2: Option<Signed>,
    /// The statement of the issuer key that signed `v2`, when that isn't
    /// the root: so whoever checks the certificate needs only the root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer_statement: Option<Signed>,
}

impl NodeCert {
    /// The version 2 body, if any. Parsed without checking the signature:
    /// call only on a certificate `verify_against` has passed.
    pub fn body(&self) -> Option<CertBody> {
        self.v2.as_ref().and_then(|s| s.peek())
    }

    /// `node` or `console`: from the body, else (version 1) from the name.
    pub fn kind(&self) -> String {
        match self.body() {
            Some(b) => b.kind,
            None if self.node.starts_with("console-") => "console".into(),
            None => "node".into(),
        }
    }

    /// Whether this is an administrator's console (w-19a1): of kind
    /// `console`, naming a person, signed by an issuer and not by the root,
    /// made to last [`ADMIN_LIFETIME`] at most. What it allows is the
    /// node's to say; the mark says nothing about any project. The root is
    /// the one this node trusts, not the certificate's own copy.
    pub fn admin_console(&self, trusted_root_public: &[u8]) -> bool {
        self.body().is_some_and(|b| {
            b.admin
                && b.kind == "console"
                && b.person.is_some()
                && b.issuer != issuer_id(trusted_root_public)
                && b.not_after.saturating_sub(b.not_before) <= ADMIN_LIFETIME + CLOCK_SLACK
        })
    }

    pub fn version(&self) -> u32 {
        if self.v2.is_some() {
            2
        } else {
            1
        }
    }

    /// Whether this certificate stands at `now`: within its validity (a
    /// version 1 certificate has none), and not named by `notice`.
    pub fn standing(&self, now: u64, notice: Option<&Notice>) -> Result<()> {
        if let Some(n) = notice {
            if self.v2.is_none() && n.min_cert >= 2 {
                bail!(
                    "version 1 certificates are no longer accepted in mesh {}",
                    self.mesh
                );
            }
            let fp = key_fingerprint(&self.ed_public);
            if n.revoked.contains(&fp) {
                bail!("the key of '{}' has been revoked", self.node);
            }
        }
        if let Some(b) = self.body() {
            if notice.is_some_and(|n| n.revoked.contains(&b.serial)) {
                bail!("the certificate of '{}' has been revoked", self.node);
            }
            if now + 300 < b.not_before {
                bail!("the certificate of '{}' isn't valid yet", self.node);
            }
            if now > b.not_after {
                bail!("the certificate of '{}' has expired", self.node);
            }
        }
        Ok(())
    }

    /// Whether this certificate should be renewed at `now`: a version 2
    /// certificate with half its lifetime or less left.
    pub fn due(&self, now: u64) -> bool {
        // The lifetime leaves out the slack `not_before` is set back by.
        self.body().is_some_and(|b| {
            let life = (b.not_after - b.not_before).saturating_sub(CLOCK_SLACK);
            now + life / 2 >= b.not_after
        })
    }
    /// Verify against a trusted root public key — the one from local mesh
    /// config, NEVER the cert's own embedded copy (that one is only a
    /// convenience for the joining node's first install).
    pub fn verify_against(&self, trusted_root_public: &[u8]) -> Result<()> {
        self.verify_with(trusted_root_public, &[])
    }

    /// [`verify_against`](Self::verify_against), also accepting a version 2
    /// certificate signed by an issuer key the root vouches for: in
    /// `issuers` (the statements this node keeps) or carried in the
    /// certificate. Such a certificate has no version 1 signature, and may
    /// be of kind `workspace` or `service`.
    pub fn verify_with(&self, trusted_root_public: &[u8], issuers: &[Signed]) -> Result<()> {
        if let Some(s) = &self.v2 {
            if s.issuer != issuer_id(trusted_root_public) {
                let mut known = issuers.to_vec();
                known.extend(self.issuer_statement.iter().cloned());
                let b: CertBody =
                    s.open_with(CERT_V2_CTX, trusted_root_public, &known, now_secs())?;
                self.matches(&b)?;
                if b.issuer != s.issuer {
                    bail!("the certificate of '{}' names another issuer", self.node);
                }
                check_kind(&b.kind, b.person.is_some())
                    .with_context(|| format!("the certificate of '{}'", self.node))?;
                return Ok(());
            }
        }
        let root_bytes: [u8; 32] = trusted_root_public
            .try_into()
            .map_err(|_| anyhow!("malformed root public key"))?;
        let root = VerifyingKey::from_bytes(&root_bytes).context("root public key")?;
        let sig_bytes: [u8; 64] = self
            .root_sig
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("malformed cert signature"))?;
        let msg = cert_signing_bytes(&self.mesh, &self.node, &self.ed_public, &self.x_public);
        root.verify(&msg, &Signature::from_bytes(&sig_bytes))
            .map_err(|_| anyhow!("certificate signature invalid for this mesh root"))?;
        // The version 2 body must be the root's and say the same thing.
        // The root signs for a personal mesh: nodes and consoles only.
        if let Some(s) = &self.v2 {
            let b: CertBody = s.open(CERT_V2_CTX, trusted_root_public)?;
            self.matches(&b)?;
            if !matches!(b.kind.as_str(), "node" | "console") {
                bail!(
                    "the certificate of '{}' is of kind {:?}, which the root doesn't sign",
                    self.node,
                    b.kind
                );
            }
        }
        Ok(())
    }

    /// The version 2 body says what the certificate says.
    fn matches(&self, b: &CertBody) -> Result<()> {
        if b.v != 2
            || b.org != self.mesh
            || b.name != self.node
            || b.ed_public != self.ed_public
            || b.x_public != self.x_public
        {
            bail!(
                "the version 2 body of '{}' doesn't match its certificate",
                self.node
            );
        }
        Ok(())
    }

    pub fn ed_key(&self) -> Result<VerifyingKey> {
        let b: [u8; 32] = self
            .ed_public
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("malformed node public key"))?;
        Ok(VerifyingKey::from_bytes(&b)?)
    }

    pub fn x_key(&self) -> Result<x25519_dalek::PublicKey> {
        let b: [u8; 32] = self
            .x_public
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("malformed node x25519 public key"))?;
        Ok(x25519_dalek::PublicKey::from(b))
    }
}

/// Paste-able blob helpers: `aspen:<tag>:<base64 json>`.
pub fn to_blob<T: Serialize>(tag: &str, v: &T) -> Result<String> {
    Ok(format!(
        "aspen:{tag}:{}",
        b64::encode(serde_json::to_vec(v)?.as_slice())
    ))
}

pub fn from_blob<T: for<'de> Deserialize<'de>>(tag: &str, blob: &str) -> Result<T> {
    let rest = blob
        .trim()
        .strip_prefix(&format!("aspen:{tag}:"))
        .ok_or_else(|| anyhow!("expected an aspen:{tag}:… blob"))?;
    Ok(serde_json::from_slice(&b64::decode(rest)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enroll_certify_join_verify() {
        let root = MeshRoot::create("home");
        let mut node = NodeIdentity::create("laptop");
        let cert = root.certify(&node.join_request()).unwrap();
        node.install_cert(cert.clone()).unwrap();
        // A peer verifies with only the trusted root public key.
        cert.verify_against(&root.root_public).unwrap();
        // A different root's key must fail.
        let other = MeshRoot::create("evil");
        assert!(cert.verify_against(&other.root_public).is_err());
    }

    #[test]
    fn tampered_cert_fails() {
        let root = MeshRoot::create("home");
        let node = NodeIdentity::create("laptop");
        let mut cert = root.certify(&node.join_request()).unwrap();
        cert.node = "impostor".into();
        assert!(cert.verify_against(&root.root_public).is_err());
    }

    fn me() -> Person {
        Person {
            id: "p1".into(),
            name: "Owner".into(),
        }
    }

    #[test]
    fn v2_certify_verify_and_standing() {
        let root = MeshRoot::create("home");
        let node = NodeIdentity::create("console-phone");
        let cert = root
            .certify_v2(&node.join_request(), "console", me(), "p1")
            .unwrap();
        cert.verify_against(&root.root_public).unwrap();
        assert_eq!(cert.kind(), "console");
        let b = cert.body().unwrap();
        assert_eq!(b.not_after - b.not_before, CONSOLE_LIFETIME + 300);
        let now = b.not_before + 300;
        cert.standing(now, None).unwrap();
        assert!(!cert.due(now));
        assert!(!cert.due(now + CONSOLE_LIFETIME / 2 - 60));
        assert!(cert.due(now + CONSOLE_LIFETIME / 2));
        assert!(cert.standing(b.not_after + 1, None).is_err());
        // Revoked by serial, and by key.
        let mut n = Notice {
            mesh: "home".into(),
            serial: 1,
            revoked: vec![b.serial.clone()],
            min_cert: 1,
            issued_at: now,
        };
        assert!(cert.standing(now, Some(&n)).is_err());
        n.revoked = vec![key_fingerprint(&node.ed_public)];
        assert!(cert.standing(now, Some(&n)).is_err());
        // A node without Part 2 still accepts it: the version 1 signature
        // stands on its own.
        let mut old = cert.clone();
        old.v2 = None;
        old.verify_against(&root.root_public).unwrap();
    }

    #[test]
    fn v2_body_must_match_and_be_the_roots() {
        let root = MeshRoot::create("home");
        let a = NodeIdentity::create("a");
        let b = NodeIdentity::create("b");
        let ca = root
            .certify_v2(&a.join_request(), "node", me(), "p1")
            .unwrap();
        let cb = root
            .certify_v2(&b.join_request(), "node", me(), "p1")
            .unwrap();
        // b's body on a's certificate.
        let mut mixed = ca.clone();
        mixed.v2 = cb.v2.clone();
        assert!(mixed.verify_against(&root.root_public).is_err());
        // Another root's body.
        let other = MeshRoot::create("home");
        let co = other
            .certify_v2(&a.join_request(), "node", me(), "p1")
            .unwrap();
        let mut forged = ca.clone();
        forged.v2 = co.v2;
        assert!(forged.verify_against(&root.root_public).is_err());
        // A version 1 certificate under min_cert 2.
        let v1 = root.certify(&a.join_request()).unwrap();
        let n = Notice {
            mesh: "home".into(),
            serial: 2,
            revoked: vec![],
            min_cert: 2,
            issued_at: 0,
        };
        assert!(v1.standing(0, Some(&n)).is_err());
        assert!(v1.standing(0, None).is_ok());
    }

    #[test]
    fn renew_request_and_signed_documents() {
        let root = MeshRoot::create("home");
        let node = NodeIdentity::create("laptop");
        let req = node.renew_request("home", None).unwrap();
        req.verify().unwrap();
        let mut bad = req.clone();
        bad.name = "other".into();
        assert!(bad.verify().is_err());
        let n = Notice {
            mesh: "home".into(),
            serial: 3,
            revoked: vec!["x".into()],
            min_cert: 1,
            issued_at: 1,
        };
        let s = root.sign_notice(&n).unwrap();
        assert_eq!(s.open::<Notice>(NOTICE_CTX, &root.root_public).unwrap(), n);
        // Not a directory, and not another root's.
        assert!(s.open::<Notice>(DIRECTORY_CTX, &root.root_public).is_err());
        // A role list verifies under its own context only, and its rules
        // hold: a member's role, and read-only once it has expired.
        let list = RoleList {
            v: 1,
            org: root.mesh.clone(),
            project: "p1".into(),
            serial: 3,
            issued_at: 100,
            not_after: 1000,
            roles: starting_roles(),
            service: vec![],
            settings: Default::default(),
            members: vec![RoleMember {
                person: "ana".into(),
                name: "Ana".into(),
                role: "builder".into(),
                via: None,
            }],
        };
        let signed = root.sign_roles(&list).unwrap();
        let back: RoleList = signed.open(ROLES_CTX, &root.root_public).unwrap();
        assert_eq!(back, list);
        assert!(signed
            .open::<RoleList>(DIRECTORY_CTX, &root.root_public)
            .is_err());
        assert!(back.allows("ana", "work.write", 500));
        assert!(!back.allows("ana", "project.admin", 500));
        assert!(!back.allows("bob", "project.read", 500));
        assert!(!back.allows("ana", "work.write", 2000));
        assert!(back.allows("ana", "project.read", 2000));
        assert!(s
            .open::<Notice>(NOTICE_CTX, &MeshRoot::create("home").root_public)
            .is_err());
    }

    /// A request made by the console's tunnel.ts (`renewRequest`), so the
    /// two sides sign and check the same bytes.
    #[test]
    fn a_signed_call_opens_only_where_it_was_made_for() {
        let id = NodeIdentity::create("n1");
        let (to, route) = ("https://grove.example/api", "/workspace/report");
        let s = id
            .sign_call("acme", to, route, serde_json::json!({ "busy": true }))
            .unwrap();
        let c = Call::open(&s, "https://grove.example/api/", route).unwrap();
        assert_eq!((c.org.as_str(), c.name.as_str()), ("acme", "n1"));
        assert_eq!(c.fields["busy"], true);
        assert!(Call::open(&s, to, "/cert/renew").is_err());
        assert!(Call::open(&s, "https://other.example/api", route).is_err());
        // Another call has another nonce, so a repeated one can be told.
        let again = id.sign_call("acme", to, route, c.fields.clone()).unwrap();
        assert_ne!(Call::open(&again, to, route).unwrap().nonce, c.nonce);

        // A changed field, or another machine's key in place of the signer's.
        let edit = |f: &dyn Fn(&mut Call)| {
            let mut c = c.clone();
            f(&mut c);
            Signed {
                payload: serde_json::to_vec(&c).unwrap(),
                ..s.clone()
            }
        };
        assert!(Call::open(&edit(&|_| ()), to, route).is_ok());
        assert!(Call::open(&edit(&|c| c.fields["busy"] = false.into()), to, route).is_err());
        assert!(Call::open(&edit(&|c| c.at += 1), to, route).is_err());
        let other = NodeIdentity::create("n2");
        let forged = edit(&|c| c.ed_public = other.ed_public.clone());
        assert!(Call::open(&forged, to, route).is_err());
    }

    /// The call the console's `signedCall.test.ts` makes.
    #[test]
    fn a_signed_call_from_the_console_opens() {
        let s: Signed = serde_json::from_str(r#"{"payload":"eyJ2IjoxLCJvcmciOiJhY21lIiwibmFtZSI6ImNvbnNvbGUtZngiLCJlZF9wdWJsaWMiOiI2a3BzWStLY1VncSs5VkI3RXk3RitaVkhkcTYrdm51U1FoN3FhUlJHMGl3PSIsInhfcHVibGljIjoiVjl0TE5aOGpybDRVYms0bEVnVm5CSElsQmpTTUZRd1VkVDBNa3owRTFDRT0iLCJ0byI6Imh0dHBzOi8vZ3JvdmUuZXhhbXBsZS9hcGkiLCJyb3V0ZSI6Ii9jZXJ0L2NvbnNvbGUiLCJhdCI6MTc5NzAwMDAwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsImZpZWxkcyI6e319","issuer":"root:fe812c12f3ab4ce6","sig":"0CsLKj75PvpTQYBx2i57ZOX2Vknns4Mlff3V/RGQr3zQRSgfeCjWU1iMCvszsPL/igprrf4dVUVlyPJR+dXOCA=="}"#).unwrap();
        let c = Call::open(&s, "https://grove.example/api", "/cert/console").unwrap();
        assert_eq!((c.name.as_str(), c.at), ("console-fx", 1797000000));
        assert!(Call::open(&s, "https://grove.example/api", "/roles").is_err());
    }

    #[test]
    fn renew_request_from_the_console_verifies() {
        let r: RenewRequest = serde_json::from_str(r#"{"mesh":"home","name":"console-fx","ed_public":"6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw=","x_public":"V9tLNZ8jrl4Ubk4lEgVnBHIlBjSMFQwUdT0Mkz0E1CE=","at":1797000000,"sig":"HNQ+eGxf1YjNQU7BBaoglx2VfSQMuLrvmwaTfvq5/md7aE+DFlhi/up1C+Zre4WZaqzOHFiD35RBRMH/8eIXAg=="}"#).unwrap();
        r.verify().unwrap();
        let mut bad = r.clone();
        bad.at += 1;
        assert!(bad.verify().is_err());
    }

    #[test]
    fn blob_roundtrip() {
        let node = NodeIdentity::create("laptop");
        let blob = to_blob("enroll", &node.join_request()).unwrap();
        let back: JoinRequest = from_blob("enroll", &blob).unwrap();
        assert_eq!(back.node, "laptop");
        assert!(from_blob::<JoinRequest>("cert", &blob).is_err());
    }

    // ------------------------------------------------------------ issuers

    /// A root, an issuer key it vouches for with `uses`, valid from
    /// `nb` to `na`, and the issuer that signs with it.
    fn issuer(root: &MeshRoot, uses: &[&str], nb: u64, na: u64) -> (Signed, Issuer) {
        let key = SigningKey::from_bytes(&crate::random());
        let st = IssuerStatement::ed25519(&key.verifying_key().to_bytes(), uses, nb, na).unwrap();
        let signed = root.vouch(&st).unwrap();
        let iss = Issuer::new(&key.to_bytes(), &st.id, &root.mesh, &root.root_public)
            .unwrap()
            .with_statement(signed.clone());
        (signed, iss)
    }

    #[test]
    fn a_document_wants_a_statement_only_for_an_issuer_not_held() {
        let root = MeshRoot::create("org");
        let (old, a) = issuer(&root, &["roles"], 100, 1000);
        let (new, b) = issuer(&root, &["roles"], 100, 1000);
        let wants =
            |s: &Signed, held: &[Signed], now| s.wants_statement(&root.root_public, held, now);
        let by_a = a.sign_roles(&roles_for("org")).unwrap();
        let by_b = b.sign_roles(&roles_for("org")).unwrap();
        let held = [old.clone()];
        assert!(!wants(&by_a, &held, 500));
        assert!(wants(&by_b, &held, 500));
        assert!(!wants(&by_b, &[old.clone(), new], 500));
        // The root's own documents need none.
        assert!(!wants(
            &root.sign_roles(&roles_for("org")).unwrap(),
            &[],
            500
        ));
        // A statement past its end may have been renewed.
        assert!(wants(&by_a, &held, 2000));
        // Another root's statement for the same id doesn't count.
        let other = MeshRoot::create("org");
        assert!(by_a.wants_statement(&other.root_public, &held, 500));
    }

    fn roles_for(org: &str) -> RoleList {
        RoleList {
            v: 1,
            org: org.into(),
            project: "p1".into(),
            serial: 1,
            issued_at: 100,
            not_after: u64::MAX,
            roles: starting_roles(),
            service: vec![],
            settings: Default::default(),
            members: vec![],
        }
    }

    fn notice_for(mesh: &str) -> Notice {
        Notice {
            mesh: mesh.into(),
            serial: 1,
            revoked: vec!["x".into()],
            min_cert: 1,
            issued_at: 100,
        }
    }

    /// A P-256 key, as a key vault holds it, signing a draft's digest:
    /// what the vault's ES256 returns, `r || s`, with `s` forced high when
    /// asked (a vault may give either).
    fn vault_sign(key: &p256::ecdsa::SigningKey, digest: &[u8; 32], high: bool) -> Vec<u8> {
        use p256::ecdsa::signature::hazmat::PrehashSigner;
        let sig: p256::ecdsa::Signature = key.sign_prehash(digest).unwrap();
        let sig = sig.normalize_s();
        if !high {
            return sig.to_bytes().to_vec();
        }
        let (r, s) = sig.split_scalars();
        p256::ecdsa::Signature::from_scalars(r.to_bytes(), (-*s).to_bytes())
            .unwrap()
            .to_bytes()
            .to_vec()
    }

    #[test]
    fn a_p256_issuer_in_a_key_vault_signs_through_drafts() {
        let root = MeshRoot::create("acme");
        let now = now_secs();
        let key = p256::ecdsa::SigningKey::from_slice(&[7u8; 32]).unwrap();
        let point = key.verifying_key().to_sec1_point(true);
        let st = IssuerStatement::p256(
            point.as_bytes(),
            &["cert", "roles", "notice"],
            now - 10,
            now + 3600,
        )
        .unwrap();
        assert_eq!(st.alg, "p256");
        let signed_st = root.vouch(&st).unwrap();
        let iss = Issuer::remote("acme", &root.root_public, signed_st.clone()).unwrap();
        assert_eq!(iss.id, st.id);
        // The key isn't here: the key-holding calls say so.
        assert!(iss
            .sign_notice(&notice_for("acme"))
            .unwrap_err()
            .to_string()
            .contains("key vault"));

        // A certificate: the vault signs the digest, finish makes it.
        let node = NodeIdentity::create("ws-ana");
        let ana = Person {
            id: "ana".into(),
            name: "Ana".into(),
        };
        let d = iss
            .cert_draft(&node.join_request(), "workspace", Some(ana), None, 3600)
            .unwrap();
        assert!(d.message().starts_with(CERT_V2_CTX));
        let sig = vault_sign(&key, &d.digest(), true);
        let cert = d.finish(&sig).unwrap();
        cert.verify_with(&root.root_public, &[]).unwrap();
        // finish stored the low form: the high one is refused on its own.
        let mut high = cert.clone();
        high.v2.as_mut().unwrap().sig = sig.clone();
        assert!(high
            .verify_with(&root.root_public, &[])
            .unwrap_err()
            .to_string()
            .contains("high s"));

        // A role list and a notice, the same way.
        let d = iss.roles_draft(&roles_for("acme")).unwrap();
        let sig = vault_sign(&key, &d.digest(), false);
        let roles = d.finish(&sig).unwrap();
        let back: RoleList = roles
            .open_with(
                ROLES_CTX,
                &root.root_public,
                std::slice::from_ref(&signed_st),
                now,
            )
            .unwrap();
        assert_eq!(back.project, "p1");
        let d = iss.notice_draft(&notice_for("acme")).unwrap();
        let sig = vault_sign(&key, &d.digest(), false);
        let notice = d.finish(&sig).unwrap();
        notice
            .open_with::<Notice>(
                NOTICE_CTX,
                &root.root_public,
                std::slice::from_ref(&signed_st),
                now,
            )
            .unwrap();

        // A signature by another key fails in finish, not on the nodes.
        let other = p256::ecdsa::SigningKey::from_slice(&[9u8; 32]).unwrap();
        let d = iss.notice_draft(&notice_for("acme")).unwrap();
        let bad = vault_sign(&other, &d.digest(), false);
        assert!(d.finish(&bad).is_err());
        assert!(iss
            .notice_draft(&notice_for("acme"))
            .unwrap()
            .finish(&[0u8; 10])
            .is_err());
    }

    #[test]
    fn a_p256_key_has_one_form_and_an_unknown_algorithm_is_named() {
        let key = p256::ecdsa::SigningKey::from_slice(&[7u8; 32]).unwrap();
        let long = key.verifying_key().to_sec1_point(false);
        assert!(
            IssuerStatement::p256(long.as_bytes(), &["cert"], 0, u64::MAX)
                .unwrap_err()
                .to_string()
                .contains("33 bytes")
        );
        // A statement for an algorithm this release doesn't know: a document
        // from that issuer is refused, and the refusal names it.
        let root = MeshRoot::create("acme");
        let now = now_secs();
        let short = key.verifying_key().to_sec1_point(true);
        let mut st =
            IssuerStatement::p256(short.as_bytes(), &["notice"], now - 10, now + 3600).unwrap();
        st.alg = "p384".into();
        let signed_st = root.vouch(&st).unwrap();
        let doc = Signed {
            payload: serde_json::to_vec(&notice_for("acme")).unwrap(),
            issuer: st.id.clone(),
            sig: vec![0; 64],
        };
        let err = doc
            .open_with::<Notice>(NOTICE_CTX, &root.root_public, &[signed_st], now)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("uses p384, which this node can't verify"),
            "{err}"
        );
    }

    #[test]
    fn issuer_signed_documents_are_accepted() {
        let root = MeshRoot::create("acme");
        let now = now_secs();
        let (st, iss) = issuer(&root, &["cert", "roles", "notice"], now - 10, now + 3600);
        let rp = &root.root_public;
        // A certificate carries its statement: the root alone checks it.
        let node = NodeIdentity::create("ws-ana");
        let ana = Person {
            id: "ana".into(),
            name: "Ana".into(),
        };
        let cert = iss
            .certify_v2(
                &node.join_request(),
                "workspace",
                Some(ana),
                Some("own"),
                3600,
            )
            .unwrap();
        cert.verify_against(rp).unwrap();
        assert_eq!(cert.kind(), "workspace");
        assert_eq!(cert.body().unwrap().issuer, iss.id);
        // Without the carried statement, a node that keeps it accepts it.
        let mut bare = cert.clone();
        bare.issuer_statement = None;
        assert!(bare.verify_against(rp).is_err());
        bare.verify_with(rp, std::slice::from_ref(&st)).unwrap();
        // A service certificate has no person.
        let svc = NodeIdentity::create("ci-runner");
        let c = iss
            .certify_v2(&svc.join_request(), "service", None, None, 3600)
            .unwrap();
        c.verify_against(rp).unwrap();
        assert!(iss
            .certify_v2(&svc.join_request(), "service", Some(me()), None, 3600)
            .is_err());
        // A role list and a notice.
        let r = iss.sign_roles(&roles_for("acme")).unwrap();
        let back: RoleList = r
            .open_with(ROLES_CTX, rp, std::slice::from_ref(&st), now)
            .unwrap();
        assert_eq!(back.project, "p1");
        let n = iss.sign_notice(&notice_for("acme")).unwrap();
        let back: Notice = n
            .open_with(NOTICE_CTX, rp, std::slice::from_ref(&st), now)
            .unwrap();
        assert_eq!(back.serial, 1);
        // Not without the statement, and never through plain `open`.
        assert!(r.open_with::<RoleList>(ROLES_CTX, rp, &[], now).is_err());
        assert!(r.open::<RoleList>(ROLES_CTX, rp).is_err());
        // A document only the root signs: never from an issuer.
        let d = Signed::make_as(
            iss.key().unwrap(),
            &iss.id,
            DIRECTORY_CTX,
            &roles_for("acme"),
        )
        .unwrap();
        assert!(d
            .open_with::<RoleList>(DIRECTORY_CTX, rp, std::slice::from_ref(&st), now)
            .is_err());
    }

    #[test]
    fn root_signed_documents_still_accepted() {
        let root = MeshRoot::create("home");
        let now = now_secs();
        let rp = &root.root_public;
        let r = root.sign_roles(&roles_for("home")).unwrap();
        r.open_with::<RoleList>(ROLES_CTX, rp, &[], now).unwrap();
        let n = root.sign_notice(&notice_for("home")).unwrap();
        n.open_with::<Notice>(NOTICE_CTX, rp, &[], now).unwrap();
        let node = NodeIdentity::create("laptop");
        let c = root
            .certify_v2(&node.join_request(), "node", me(), "p1")
            .unwrap();
        c.verify_with(rp, &[]).unwrap();
        assert!(c.issuer_statement.is_none());
    }

    #[test]
    fn issuer_documents_refused_when_the_statement_is_wrong() {
        let root = MeshRoot::create("acme");
        let rp = &root.root_public;
        let now = now_secs();
        let node = NodeIdentity::create("ws-ana");
        let make = |iss: &Issuer| {
            (
                iss.certify_v2(&node.join_request(), "node", Some(me()), None, 3600)
                    .unwrap(),
                iss.sign_roles(&roles_for("acme")).unwrap(),
                iss.sign_notice(&notice_for("acme")).unwrap(),
            )
        };
        let refused = |st: &Signed, iss: &Issuer, what: &str| {
            let (c, r, n) = make(iss);
            let sts = std::slice::from_ref(st);
            assert!(c.verify_with(rp, sts).is_err(), "cert accepted: {what}");
            assert!(
                r.open_with::<RoleList>(ROLES_CTX, rp, sts, now).is_err(),
                "roles accepted: {what}"
            );
            assert!(
                n.open_with::<Notice>(NOTICE_CTX, rp, sts, now).is_err(),
                "notice accepted: {what}"
            );
        };
        // Expired.
        let (st, iss) = issuer(&root, &["cert", "roles", "notice"], now - 7200, now - 3600);
        refused(&st, &iss, "expired");
        // Not yet valid.
        let (st, iss) = issuer(&root, &["cert", "roles", "notice"], now + 7200, now + 9000);
        refused(&st, &iss, "not yet valid");
        // Vouched for by another root.
        let evil = MeshRoot::create("acme");
        let (st, iss) = issuer(&evil, &["cert", "roles", "notice"], now - 10, now + 3600);
        let iss = Issuer {
            root_public: rp.clone(),
            ..iss
        };
        refused(&st, &iss, "another root");
        // The wrong use: each kind refused by an issuer for the others.
        let (st, iss) = issuer(&root, &["cert"], now - 10, now + 3600);
        let (c, r, n) = make(&iss);
        let sts = std::slice::from_ref(&st);
        c.verify_with(rp, sts).unwrap();
        assert!(r.open_with::<RoleList>(ROLES_CTX, rp, sts, now).is_err());
        assert!(n.open_with::<Notice>(NOTICE_CTX, rp, sts, now).is_err());
        let (st, iss) = issuer(&root, &["roles", "notice"], now - 10, now + 3600);
        let (c, r, n) = make(&iss);
        let sts = std::slice::from_ref(&st);
        assert!(c.verify_with(rp, sts).is_err());
        r.open_with::<RoleList>(ROLES_CTX, rp, sts, now).unwrap();
        n.open_with::<Notice>(NOTICE_CTX, rp, sts, now).unwrap();
        // A tampered statement no longer verifies against the root.
        let (mut st, iss) = issuer(&root, &["roles"], now - 10, now + 3600);
        let mut body: IssuerStatement = st.peek().unwrap();
        body.uses.push("cert".into());
        st.payload = serde_json::to_vec(&body).unwrap();
        let (c, _, _) = make(&Issuer {
            statement: Some(st.clone()),
            ..iss
        });
        assert!(c.verify_with(rp, std::slice::from_ref(&st)).is_err());
    }

    #[test]
    fn an_administrators_console_carries_a_mark_that_older_nodes_ignore() {
        let root = MeshRoot::create("contoso");
        let key = SigningKey::from_bytes(&crate::random());
        let now = now_secs();
        let st = IssuerStatement::ed25519(
            &key.verifying_key().to_bytes(),
            &["cert"],
            now - 60,
            now + 86400,
        )
        .unwrap();
        let iss = Issuer::new(&key.to_bytes(), &st.id, "contoso", &root.root_public)
            .unwrap()
            .with_statement(root.vouch(&st).unwrap());
        let me = || Person {
            id: "p1".into(),
            name: "Ana".into(),
        };
        let tab = NodeIdentity::create("tab");
        let req = tab.join_request();
        let cert = iss.certify_admin_console(&req, me(), None, 3600).unwrap();
        cert.verify_with(&root.root_public, &[]).unwrap();
        assert!(cert.admin_console(&root.root_public));
        assert_eq!(cert.kind(), "console");
        // The key vault's way signs the same body.
        assert!(iss.admin_console_draft(&req, me(), None, 3600).is_ok());
        // 24 hours at most, to sign and to count.
        assert!(iss
            .certify_admin_console(&req, me(), None, ADMIN_LIFETIME)
            .unwrap()
            .admin_console(&root.root_public));
        assert!(iss
            .certify_admin_console(&req, me(), None, ADMIN_LIFETIME + 1)
            .is_err());
        assert!(iss
            .admin_console_draft(&req, me(), None, ADMIN_LIFETIME + 1)
            .is_err());

        // An ordinary console's certificate doesn't mention the mark, so
        // its signed bytes are what they were.
        let plain = iss
            .certify_v2(&req, "console", Some(me()), None, 3600)
            .unwrap();
        assert!(!plain.admin_console(&root.root_public));
        let text =
            |c: &NodeCert| String::from_utf8(c.v2.as_ref().unwrap().payload.clone()).unwrap();
        assert!(!text(&plain).contains("admin"));
        assert!(text(&cert).contains(r#""admin":true"#));

        // The mark can't be added to a signed certificate, and doesn't
        // count on another kind, for longer, without a person, or from the
        // root.
        let with = |f: &dyn Fn(&mut CertBody)| {
            let mut b = cert.body().unwrap();
            f(&mut b);
            NodeCert {
                v2: Some(Signed::make_as(&key, &iss.id, CERT_V2_CTX, &b).unwrap()),
                ..cert.clone()
            }
        };
        assert!(with(&|_| {}).admin_console(&root.root_public));
        let bad: [&dyn Fn(&mut CertBody); 5] = [
            &|b| b.kind = "node".into(),
            &|b| b.kind = "workspace".into(),
            &|b| b.not_after += 86400,
            &|b| b.person = None,
            &|b| b.issuer = issuer_id(&root.root_public),
        ];
        for f in bad {
            assert!(!with(f).admin_console(&root.root_public));
        }
        let mut forged = plain.clone();
        let mut b = plain.body().unwrap();
        b.admin = true;
        forged.v2.as_mut().unwrap().payload = serde_json::to_vec(&b).unwrap();
        assert!(forged.verify_with(&root.root_public, &[]).is_err());

        // A node from before the mark reads the body without it.
        #[derive(Deserialize)]
        struct Earlier {
            kind: String,
            serial: String,
            issuer: String,
        }
        let e: Earlier = serde_json::from_str(&text(&cert)).unwrap();
        assert_eq!((e.kind.as_str(), &e.issuer), ("console", &iss.id));
        assert_eq!(e.serial, cert.body().unwrap().serial);
    }

    #[test]
    fn the_root_signs_no_workspace_or_service_certificate() {
        // A root-signed body of another kind is refused; the root's own
        // certify_v2 never makes one.
        let root = MeshRoot::create("home");
        let node = NodeIdentity::create("svc");
        assert!(root
            .certify_v2(&node.join_request(), "service", me(), "p1")
            .is_err());
    }
}
