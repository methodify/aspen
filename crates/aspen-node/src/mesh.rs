//! Mesh membership on disk: this node's identity and the peer registry.
//!
//! Certs are public material; secrets stay in identity.json (0600) and —
//! only where the mesh was created — root.key. The root key is the mesh:
//! back it up, and never copy it to nodes that don't need to certify.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use aspen_wire::identity::{MeshRoot, NodeCert, NodeIdentity, TlsCa};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerConfig {
    pub cert: NodeCert,
    /// Dial URL (`ws://host:port/api/federation/ws`), if this node should
    /// dial out to the peer. Peers without URLs are reachable only when
    /// they dial us (or, later, via the rendezvous).
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeshConfig {
    pub mesh: String,
    #[serde(with = "aspen_wire::b64")]
    pub root_public: Vec<u8>,
    #[serde(default)]
    pub peers: Vec<PeerConfig>,
    /// Legacy single relay URL (pre-0.7.1). Read into `relays`; kept so
    /// older daemons can still parse the file.
    #[serde(default)]
    pub relay: Option<String>,
    /// Rendezvous relays (wss://…/relay), in preference order. A node keeps
    /// a client on each; a peer is reached through whichever presents it
    /// first. Empty = direct/tailnet only.
    #[serde(default)]
    pub relays: Vec<String>,
    /// What peers of this mesh may do here (docs/MESHES.md): "full" (every
    /// capability, the single-mesh behavior) or "observe" (read only).
    /// None: full for the primary mesh, observe for an additional one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    /// The mesh's TLS certificate authority (docs/TLS.md), once the root
    /// holder minted one; learned from rosters on other members, verified
    /// against `root_public` before it is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_ca: Option<aspen_wire::identity::TlsCa>,
    /// The newest root-signed revocation notice (PROPOSALS-2026-12-I Part 2
    /// §5.4), learned from rosters and verified before it is kept. The
    /// highest serial wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revocations: Option<aspen_wire::identity::Signed>,
    /// The newest root-signed directory of people (§5.1): a convenience
    /// for showing names. No check reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<aspen_wire::identity::Signed>,
    /// The newest root-signed role list of each project, by project id
    /// (Part 2 §5.3), learned from rosters and verified before it is kept.
    /// The highest serial wins.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub roles: std::collections::BTreeMap<String, aspen_wire::identity::Signed>,
    /// Issuer statements: the root vouching for keys that sign
    /// certificates, role lists, and notices for it (an organization's;
    /// a personal mesh has none). Learned from rosters, verified before
    /// they are kept, and dropped at their `not_after`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issuers: Vec<aspen_wire::identity::Signed>,
    /// The organization's controller, for a membership made with
    /// `aspen login` (proposals 2026-12-K): where this node renews its
    /// certificate, and whether it needs a sign-in. None for a mesh
    /// joined with a bundle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller: Option<crate::grove::Controller>,
}

impl MeshConfig {
    /// The revocation notice in force, if any (verified when it was kept).
    pub fn notice(&self) -> Option<aspen_wire::identity::Notice> {
        self.revocations.as_ref().and_then(|s| s.peek())
    }

    /// The directory, if any (verified when it was kept).
    pub fn directory(&self) -> Option<aspen_wire::identity::Directory> {
        self.directory.as_ref().and_then(|s| s.peek())
    }

    /// Whether `cert` may link here now: signed by this mesh's root (both
    /// versions), within its validity, not revoked, and of a version the
    /// mesh still accepts.
    pub fn admits(&self, cert: &NodeCert) -> Result<()> {
        cert.verify_with(&self.root_public, &self.issuers)?;
        cert.standing(now_secs(), self.notice().as_ref())
    }

    /// Keep an issuer statement: verified against the root, still
    /// standing, and not one already held (by id, the later `not_after`
    /// wins). Statements past their `not_after` are dropped. Returns
    /// whether anything changed.
    pub fn take_issuer(&mut self, s: &aspen_wire::identity::Signed) -> Result<bool> {
        use aspen_wire::identity::{IssuerStatement, ISSUER_CTX};
        let st: IssuerStatement = s.open(ISSUER_CTX, &self.root_public)?;
        let now = now_secs();
        let dropped = self.drop_expired_issuers(now);
        if now > st.not_after {
            return Ok(dropped);
        }
        let held = self
            .issuers
            .iter()
            .position(|h| h.peek::<IssuerStatement>().is_some_and(|h| h.id == st.id));
        match held {
            Some(i)
                if self.issuers[i]
                    .peek::<IssuerStatement>()
                    .is_some_and(|h| h.not_after >= st.not_after) =>
            {
                Ok(dropped)
            }
            Some(i) => {
                self.issuers[i] = s.clone();
                Ok(true)
            }
            None => {
                self.issuers.push(s.clone());
                Ok(true)
            }
        }
    }

    /// Drop issuer statements past their `not_after`; whether any went.
    pub fn drop_expired_issuers(&mut self, now: u64) -> bool {
        let before = self.issuers.len();
        self.issuers.retain(|s| {
            s.peek::<aspen_wire::identity::IssuerStatement>()
                .is_some_and(|st| now <= st.not_after)
        });
        self.issuers.len() != before
    }

    /// Keep a newer revocation notice: verified, for this mesh, with a
    /// higher serial than the one held. Returns whether it was kept.
    pub fn take_notice(&mut self, s: &aspen_wire::identity::Signed) -> Result<bool> {
        let n: aspen_wire::identity::Notice = s.open_with(
            aspen_wire::identity::NOTICE_CTX,
            &self.root_public,
            &self.issuers,
            now_secs(),
        )?;
        if n.mesh != self.mesh {
            bail!("a notice for mesh {}, not {}", n.mesh, self.mesh);
        }
        if self.notice().is_some_and(|cur| cur.serial >= n.serial) {
            return Ok(false);
        }
        self.revocations = Some(s.clone());
        Ok(true)
    }

    /// Keep a newer directory, the same way.
    pub fn take_directory(&mut self, s: &aspen_wire::identity::Signed) -> Result<bool> {
        let d: aspen_wire::identity::Directory =
            s.open(aspen_wire::identity::DIRECTORY_CTX, &self.root_public)?;
        if d.mesh != self.mesh {
            bail!("a directory for mesh {}, not {}", d.mesh, self.mesh);
        }
        if self.directory().is_some_and(|cur| cur.serial >= d.serial) {
            return Ok(false);
        }
        self.directory = Some(s.clone());
        Ok(true)
    }

    /// A project's role list, if any (verified when it was kept).
    pub fn role_list(&self, project: &str) -> Option<aspen_wire::identity::RoleList> {
        self.roles.get(project).and_then(|s| s.peek())
    }

    /// Keep a newer role list: verified, for this mesh, with a higher
    /// serial than the one held for its project, so an old list can't be
    /// replayed to bring back a removed member.
    pub fn take_roles(&mut self, s: &aspen_wire::identity::Signed) -> Result<bool> {
        let r: aspen_wire::identity::RoleList = s.open_with(
            aspen_wire::identity::ROLES_CTX,
            &self.root_public,
            &self.issuers,
            now_secs(),
        )?;
        if r.org != self.mesh {
            bail!("a role list for mesh {}, not {}", r.org, self.mesh);
        }
        if self
            .role_list(&r.project)
            .is_some_and(|cur| cur.serial >= r.serial)
        {
            return Ok(false);
        }
        self.roles.insert(r.project.clone(), s.clone());
        Ok(true)
    }

    pub fn policy_or(&self, default: &str) -> String {
        self.policy.clone().unwrap_or_else(|| default.to_owned())
    }

    /// Every relay this node should sit on, legacy field folded in.
    pub fn relay_urls(&self) -> Vec<String> {
        let mut v = self.relays.clone();
        if let Some(r) = &self.relay {
            if !v.contains(r) {
                v.push(r.clone());
            }
        }
        v
    }
    /// Add a relay (idempotent). Returns whether it was new.
    pub fn add_relay(&mut self, url: &str) -> bool {
        let url = url.trim();
        if url.is_empty() || self.relay_urls().iter().any(|u| u == url) {
            return false;
        }
        self.relays.push(url.to_owned());
        true
    }
    /// Remove a relay (from either field). Returns whether it was present.
    pub fn remove_relay(&mut self, url: &str) -> bool {
        let before = self.relay_urls().len();
        self.relays.retain(|u| u != url);
        if self.relay.as_deref() == Some(url) {
            self.relay = None;
        }
        self.relay_urls().len() != before
    }
}

pub struct MeshFiles {
    pub data_dir: PathBuf,
}

impl MeshFiles {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_owned(),
        }
    }
    fn identity_path(&self) -> PathBuf {
        self.data_dir.join("identity.json")
    }
    fn mesh_path(&self) -> PathBuf {
        self.data_dir.join("mesh.json")
    }
    fn root_path(&self) -> PathBuf {
        self.data_dir.join("root.key")
    }
    fn extras_dir(&self) -> PathBuf {
        self.data_dir.join("meshes")
    }
    fn extra_path(&self, mesh: &str) -> PathBuf {
        self.extras_dir()
            .join(format!("{}.json", mesh.replace(['/', '\\'], "_")))
    }

    /// Additional meshes this node belongs to (docs/MESHES.md), peers
    /// verified against each mesh's own root.
    pub fn load_extra_meshes(&self) -> Result<Vec<MeshConfig>> {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir(self.extras_dir()) else {
            return Ok(out);
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            if let Some(mut m) = read_json::<MeshConfig>(&p)? {
                m.peers = verified(&m);
                out.push(m);
            }
        }
        out.sort_by(|a, b| a.mesh.cmp(&b.mesh));
        Ok(out)
    }
    pub fn save_extra_mesh(&self, m: &MeshConfig) -> Result<()> {
        write_json(&self.extra_path(&m.mesh), m)
    }
    pub fn remove_extra_mesh(&self, mesh: &str) -> Result<bool> {
        match std::fs::remove_file(self.extra_path(mesh)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
    /// Every mesh config, the primary first.
    pub fn load_all_meshes(&self) -> Result<Vec<MeshConfig>> {
        let mut v = Vec::new();
        if let Some(mut m) = self.load_mesh()? {
            m.peers = verified(&m);
            v.push(m);
        }
        v.extend(self.load_extra_meshes()?);
        Ok(v)
    }
    /// Every peer name across every mesh, for the uniqueness guard.
    pub fn all_peer_names(&self) -> Result<Vec<String>> {
        Ok(self
            .load_all_meshes()?
            .iter()
            .flat_map(|m| m.peers.iter().map(|p| p.cert.node.clone()))
            .collect())
    }

    pub fn load_identity(&self) -> Result<Option<NodeIdentity>> {
        read_json(&self.identity_path())
    }
    pub fn save_identity(&self, id: &NodeIdentity) -> Result<()> {
        write_json_private(&self.identity_path(), id)
    }
    pub fn load_mesh(&self) -> Result<Option<MeshConfig>> {
        read_json(&self.mesh_path())
    }
    pub fn save_mesh(&self, m: &MeshConfig) -> Result<()> {
        write_json(&self.mesh_path(), m)
    }
    pub fn load_root(&self) -> Result<Option<MeshRoot>> {
        read_json(&self.root_path())
    }
    pub fn save_root(&self, r: &MeshRoot) -> Result<()> {
        write_json_private(&self.root_path(), r)
    }

    /// Verified peer lookup: every cert re-checked against the trusted root
    /// on every load, so a hand-edited mesh.json cannot smuggle a peer in.
    pub fn verified_peers(&self) -> Result<Vec<PeerConfig>> {
        let Some(mesh) = self.load_mesh()? else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for p in mesh.peers {
            match p.cert.verify_with(&mesh.root_public, &mesh.issuers) {
                Ok(()) => out.push(p),
                Err(e) => tracing::warn!(peer = %p.cert.node, error = %e,
                    "peer cert failed verification; skipping"),
            }
        }
        Ok(out)
    }

    pub fn add_peer(&self, cert: NodeCert, url: Option<String>) -> Result<()> {
        let _one = files_lock();
        let Some(primary) = self.load_mesh()? else {
            bail!("this node has not joined a mesh (run `aspen mesh init` or `aspen mesh join`)");
        };
        if let Some(id) = self.load_identity()? {
            if id.node == cert.node {
                bail!("that cert is this node's own");
            }
        }
        if cert.mesh == primary.mesh {
            let mut mesh = primary;
            cert.verify_with(&mesh.root_public, &mesh.issuers)
                .context("peer cert does not verify against this mesh's root")?;
            // A re-record without a URL keeps the one on file.
            let url = url.or_else(|| {
                mesh.peers
                    .iter()
                    .find(|p| p.cert.node == cert.node)
                    .and_then(|p| p.url.clone())
            });
            mesh.peers.retain(|p| p.cert.node != cert.node);
            mesh.peers.push(PeerConfig { cert, url });
            return self.save_mesh(&mesh);
        }
        let mut extras = self.load_extra_meshes()?;
        let Some(m) = extras.iter_mut().find(|m| m.mesh == cert.mesh) else {
            bail!(
                "that cert is for mesh '{}', which this node has not joined (this node is in '{}'{})",
                cert.mesh,
                primary.mesh,
                if extras.is_empty() { String::new() } else { format!(" and {}", extras.iter().map(|m| m.mesh.as_str()).collect::<Vec<_>>().join(", ")) }
            );
        };
        cert.verify_with(&m.root_public, &m.issuers)
            .context("peer cert does not verify against that mesh's root")?;
        let url = url.or_else(|| {
            m.peers
                .iter()
                .find(|p| p.cert.node == cert.node)
                .and_then(|p| p.url.clone())
        });
        m.peers.retain(|p| p.cert.node != cert.node);
        m.peers.push(PeerConfig { cert, url });
        let m = m.clone();
        self.save_extra_mesh(&m)
    }

    /// Forget a peer. Its cert stays valid (only the root can revoke, and
    /// we have no revocation yet) — this node simply stops dialing and
    /// refusing it is up to the link check on the next hello.
    pub fn remove_peer(&self, node: &str) -> Result<bool> {
        let _one = files_lock();
        let Some(mut mesh) = self.load_mesh()? else {
            bail!("this node has not joined a mesh");
        };
        let before = mesh.peers.len();
        mesh.peers.retain(|p| p.cert.node != node);
        let mut removed = mesh.peers.len() != before;
        if removed {
            self.save_mesh(&mesh)?;
        }
        for mut m in self.load_extra_meshes()? {
            let b = m.peers.len();
            m.peers.retain(|p| p.cert.node != node);
            if m.peers.len() != b {
                self.save_extra_mesh(&m)?;
                removed = true;
            }
        }
        Ok(removed)
    }

    /// Leave an additional mesh: drop its config and cert. The primary
    /// mesh is left with `leave`.
    pub fn leave_extra(&self, mesh: &str) -> Result<String> {
        let _one = files_lock();
        if self.load_mesh()?.is_some_and(|m| m.mesh == mesh) {
            bail!("'{mesh}' is this node's primary mesh — `aspen mesh leave` (without --mesh) leaves it");
        }
        if !self.remove_extra_mesh(mesh)? {
            bail!("this node is not in a mesh named '{mesh}'");
        }
        crate::terms::forget(&self.data_dir, mesh);
        crate::catalog::forget(&self.data_dir, mesh);
        crate::required::forget(&self.data_dir, mesh);
        if let Some(mut id) = self.load_identity()? {
            id.remove_extra_cert(mesh);
            self.save_identity(&id)?;
        }
        Ok(format!("left mesh '{mesh}'; its cert and peers dropped"))
    }

    /// Record a mesh's TLS CA (verified against that mesh's root first).
    /// Returns whether anything changed.
    pub fn set_tls_ca(&self, ca: &TlsCa) -> Result<bool> {
        let _one = files_lock();
        if let Some(mut m) = self.load_mesh()? {
            if m.mesh == ca.mesh {
                ca.verify_against(&m.root_public)?;
                if m.tls_ca.as_ref() == Some(ca) {
                    return Ok(false);
                }
                m.tls_ca = Some(ca.clone());
                self.save_mesh(&m)?;
                return Ok(true);
            }
        }
        for mut m in self.load_extra_meshes()? {
            if m.mesh == ca.mesh {
                ca.verify_against(&m.root_public)?;
                if m.tls_ca.as_ref() == Some(ca) {
                    return Ok(false);
                }
                m.tls_ca = Some(ca.clone());
                self.save_extra_mesh(&m)?;
                return Ok(true);
            }
        }
        bail!("this node is not in a mesh named '{}'", ca.mesh)
    }

    /// The TLS CA of a mesh, if known here.
    pub fn tls_ca(&self, mesh: &str) -> Result<Option<TlsCa>> {
        Ok(self
            .load_all_meshes()?
            .into_iter()
            .find(|m| m.mesh == mesh)
            .and_then(|m| m.tls_ca))
    }

    /// Set what peers of a mesh may do here.
    pub fn set_policy(&self, mesh: &str, policy: &str) -> Result<()> {
        let _one = files_lock();
        if !matches!(policy, "full" | "observe" | "roles") {
            bail!("policy must be full|observe|roles, not {policy:?}");
        }
        if let Some(mut m) = self.load_mesh()? {
            if m.mesh == mesh {
                m.policy = Some(policy.to_owned());
                return self.save_mesh(&m);
            }
        }
        for mut m in self.load_extra_meshes()? {
            if m.mesh == mesh {
                m.policy = Some(policy.to_owned());
                return self.save_extra_mesh(&m);
            }
        }
        bail!("this node is not in a mesh named '{mesh}'")
    }

    /// Leave the mesh: drop mesh.json and this node's cert (the keypair is
    /// kept so a re-enroll keeps the same identity). The root key is left
    /// alone unless `discard_root`, since deleting it ends the mesh for
    /// everyone who was certified by it.
    pub fn leave(&self, discard_root: bool) -> Result<String> {
        let _one = files_lock();
        let mesh = self
            .load_mesh()?
            .ok_or_else(|| anyhow::anyhow!("this node is not in a mesh"))?;
        let has_root = self.load_root()?.is_some();
        if has_root && !discard_root {
            bail!(
                "this node holds the ROOT KEY of mesh '{}' — leaving would orphan every node it certified. Move the mesh elsewhere first, or pass --discard-root to end it.",
                mesh.mesh
            );
        }
        if let Some(mut id) = self.load_identity()? {
            id.cert = None;
            self.save_identity(&id)?;
        }
        std::fs::remove_file(self.mesh_path())?;
        crate::terms::forget(&self.data_dir, &mesh.mesh);
        crate::catalog::forget(&self.data_dir, &mesh.mesh);
        crate::required::forget(&self.data_dir, &mesh.mesh);
        if has_root {
            std::fs::remove_file(self.root_path())?;
        }
        Ok(format!(
            "left mesh '{}'{}; identity keys kept for a future enroll",
            mesh.mesh,
            if has_root {
                " and discarded its root key"
            } else {
                ""
            }
        ))
    }
}

fn verified(m: &MeshConfig) -> Vec<PeerConfig> {
    let mut out = Vec::new();
    for p in &m.peers {
        match p.cert.verify_with(&m.root_public, &m.issuers) {
            Ok(()) => out.push(p.clone()),
            Err(e) => tracing::warn!(peer = %p.cert.node, mesh = %m.mesh, error = %e,
                "peer cert failed verification; skipping"),
        }
    }
    out
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// One save of the mesh files at a time, held from the read to the save:
/// two tasks that each read `mesh.json`, change their part, and save it
/// would otherwise drop one of the changes (a removal notice, for one).
///
/// Take it before any lock on the live mesh state, never after. A thread
/// that holds it may take it again.
pub fn files_lock() -> FilesLock {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let outer = FILES_HELD.with(|h| h.replace(h.get() + 1)) == 0;
    FilesLock(outer.then(|| L.lock().unwrap_or_else(|e| e.into_inner())))
}

thread_local! {
    static FILES_HELD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// See [`files_lock`]. It stays on its thread, so never across an await.
#[must_use]
pub struct FilesLock(#[allow(dead_code)] Option<std::sync::MutexGuard<'static, ()>>);

impl Drop for FilesLock {
    fn drop(&mut self) {
        FILES_HELD.with(|h| h.set(h.get() - 1));
    }
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>> {
    let text = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let err = match serde_json::from_str(&text) {
        Ok(v) => return Ok(Some(v)),
        Err(e) => e,
    };
    // Releases before v0.76.1 could write two saves over each other: a
    // complete file, then the end of a longer one. The complete part is
    // what the last save wrote, and the next save replaces the file.
    if let Some(Ok(v)) = serde_json::Deserializer::from_str(&text).into_iter().next() {
        tracing::warn!(path = %path.display(), error = %err, "this file has leftover text after its end; using the complete part");
        return Ok(Some(v));
    }
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    let hint = match &*file {
        "identity.json" => "It holds this machine's keys. Restore it from a backup. Without one, move it away and join the mesh again as a new machine",
        "root.key" => "It holds the mesh's root key. Restore it from a backup",
        _ => "Restore it from a backup. Without one, move it away and join the mesh again: `aspen login <controller>` for an organization, or `aspen mesh join`",
    };
    Err(err).with_context(|| format!("{} is damaged. {hint}", path.display()))
}

fn write_json<T: Serialize>(path: &Path, v: &T) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).ok();
    }
    aspen_core::wholefile::write(path, serde_json::to_string_pretty(v)?)
        .with_context(|| format!("writing {}", path.display()))
}

fn write_json_private<T: Serialize>(path: &Path, v: &T) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).ok();
    }
    aspen_core::wholefile::write_private(path, serde_json::to_string_pretty(v)?)
        .with_context(|| format!("writing {}", path.display()))
}

/// What `aspen mesh certify` hands back to a joining node: its own cert plus
/// enough about the certifier to wire the first link without a second
/// round of copy-paste — the certifier's cert, how to dial it (if the
/// operator said), and the mesh's relay (if any).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct JoinBundle {
    /// The joining node's root-signed cert.
    pub cert: NodeCert,
    /// The certifying node's cert, so the joiner can register it as a peer.
    pub certifier: NodeCert,
    /// How the joiner should dial the certifier (ws://…/api/federation/ws).
    /// None = the certifier will dial the joiner, or a relay carries it.
    #[serde(default)]
    pub certifier_url: Option<String>,
    /// The mesh relay, if the certifier has one configured.
    #[serde(default)]
    pub relay: Option<String>,
}

#[cfg(test)]
mod issuer_tests {
    use super::*;
    use aspen_wire::identity::{IssuerStatement, MeshRoot};

    fn config(root: &MeshRoot) -> MeshConfig {
        MeshConfig {
            mesh: root.mesh.clone(),
            root_public: root.root_public.clone(),
            peers: vec![],
            relay: None,
            relays: vec![],
            policy: None,
            tls_ca: None,
            revocations: None,
            directory: None,
            roles: Default::default(),
            issuers: Vec::new(),
            controller: None,
        }
    }

    fn statement(
        root: &MeshRoot,
        key: &[u8; 32],
        nb: u64,
        na: u64,
    ) -> aspen_wire::identity::Signed {
        let st = IssuerStatement::ed25519(key, &["cert"], nb, na).unwrap();
        root.vouch(&st).unwrap()
    }

    /// The damage an Azure workspace had: a complete config, then the end
    /// of a longer one.
    #[test]
    fn a_file_with_leftover_text_still_reads_and_a_cut_one_says_what_to_do() {
        let d = tempfile::tempdir().unwrap();
        let files = MeshFiles::new(d.path());
        let m = config(&MeshRoot::create("org"));
        files.save_mesh(&m).unwrap();
        let p = d.path().join("mesh.json");
        let good = std::fs::read_to_string(&p).unwrap();
        std::fs::write(
            &p,
            format!("{good}arsal\",\n    \"renew_every\": 9\n  }}\n}}"),
        )
        .unwrap();
        assert_eq!(
            files.load_mesh().unwrap().unwrap().root_public,
            m.root_public
        );
        files.set_policy("org", "roles").unwrap();
        let now = std::fs::read_to_string(&p).unwrap();
        assert!(serde_json::from_str::<MeshConfig>(&now).is_ok());
        std::fs::write(&p, &good[..good.len() / 2]).unwrap();
        let e = format!("{:#}", files.load_mesh().unwrap_err());
        assert!(e.contains("is damaged") && e.contains("aspen login"), "{e}");
    }

    #[test]
    fn changes_at_once_are_all_kept() {
        let d = tempfile::tempdir().unwrap();
        MeshFiles::new(d.path())
            .save_mesh(&config(&MeshRoot::create("org")))
            .unwrap();
        std::thread::scope(|s| {
            for t in 0..4 {
                let dir = d.path();
                s.spawn(move || {
                    let files = MeshFiles::new(dir);
                    for i in 0..10 {
                        let _one = files_lock();
                        // Taken again inside, as `set_policy` does.
                        files.set_policy("org", "roles").unwrap();
                        let mut m = files.load_mesh().unwrap().unwrap();
                        m.add_relay(&format!("ws://r{t}-{i}/relay"));
                        files.save_mesh(&m).unwrap();
                    }
                });
            }
        });
        let m = MeshFiles::new(d.path()).load_mesh().unwrap().unwrap();
        assert_eq!(m.relay_urls().len(), 40);
    }

    #[test]
    fn statements_are_kept_by_id_and_dropped_at_not_after() {
        let root = MeshRoot::create("org");
        let mut m = config(&root);
        let now = now_secs();
        let key = [7u8; 32];
        let short = statement(&root, &key, now - 10, now + 100);
        let long = statement(&root, &key, now - 10, now + 1000);
        assert!(m.take_issuer(&short).unwrap());
        // The same key again with a later not_after replaces it; an
        // earlier one doesn't.
        assert!(m.take_issuer(&long).unwrap());
        assert!(!m.take_issuer(&short).unwrap());
        assert_eq!(m.issuers.len(), 1);
        // An expired statement isn't kept.
        let old = statement(&root, &[8u8; 32], now - 100, now - 50);
        assert!(!m.take_issuer(&old).unwrap());
        assert_eq!(m.issuers.len(), 1);
        // Another root's statement is refused.
        let other = MeshRoot::create("org");
        assert!(m
            .take_issuer(&statement(&other, &[9u8; 32], now, now + 100))
            .is_err());
        // At its not_after the held one goes.
        assert!(!m.drop_expired_issuers(now + 1000));
        assert!(m.drop_expired_issuers(now + 1001));
        assert!(m.issuers.is_empty());
    }
}
