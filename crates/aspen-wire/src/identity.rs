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
pub const ROLES_CTX: &[u8] = b"aspen-roles-v1\0";

/// How far `not_before` is set back, for clocks that differ.
pub const CLOCK_SLACK: u64 = 300;

/// Lifetimes on a personal mesh (§5.4), in seconds.
pub const CONSOLE_LIFETIME: u64 = 14 * 86400;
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
    use rand_core::RngCore;
    let mut b = [0u8; 16];
    rand_core::OsRng.fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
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
        let payload = serde_json::to_vec(doc)?;
        let mut msg = ctx.to_vec();
        msg.extend_from_slice(&payload);
        Ok(Self {
            issuer: issuer_id(&key.verifying_key().to_bytes()),
            sig: key.sign(&msg).to_bytes().to_vec(),
            payload,
        })
    }

    /// Verify against the trusted root and parse. On a personal mesh the
    /// root signs directly, so the issuer must be the root itself.
    pub fn open<T: for<'de> Deserialize<'de>>(&self, ctx: &[u8], root_public: &[u8]) -> Result<T> {
        if self.issuer != issuer_id(root_public) {
            bail!("signed by {}, not this mesh's root", self.issuer);
        }
        let root_bytes: [u8; 32] = root_public
            .try_into()
            .map_err(|_| anyhow!("malformed root public key"))?;
        let root = VerifyingKey::from_bytes(&root_bytes).context("root public key")?;
        let sig: [u8; 64] = self
            .sig
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("malformed signature"))?;
        let mut msg = ctx.to_vec();
        msg.extend_from_slice(&self.payload);
        root.verify(&msg, &Signature::from_bytes(&sig))
            .map_err(|_| anyhow!("signature invalid for this mesh root"))?;
        Ok(serde_json::from_slice(&self.payload)?)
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
}

impl RoleList {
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
        let key = SigningKey::generate(&mut rand_core::OsRng);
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

    /// Verify an enroll request and mint the node's certificate.
    pub fn certify(&self, req: &JoinRequest) -> Result<NodeCert> {
        if req.node.is_empty()
            || !req
                .node
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            bail!("node names are [A-Za-z0-9_-]+");
        }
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
        let ed = SigningKey::generate(&mut rand_core::OsRng);
        let x = x25519_dalek::StaticSecret::random_from_rng(rand_core::OsRng);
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

    /// Sign a relay's challenge nonce, proving key possession at register.
    pub fn sign_relay_challenge(&self, mesh: &str, nonce: &[u8]) -> Result<Vec<u8>> {
        let ctx = crate::relay::challenge_context(mesh, &self.node, nonce);
        Ok(self.signing_key()?.sign(&ctx).to_vec())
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
        if let Some(s) = &self.v2 {
            let b: CertBody = s.open(CERT_V2_CTX, trusted_root_public)?;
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
}
