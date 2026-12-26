//! The mesh ceremony steps as plain functions, so both the `aspen mesh …`
//! subcommands and `aspen mesh apply` (executing console-authored
//! proposals) run exactly the same code. Each returns a human summary and,
//! where the step produces a public artifact (enroll blob, join bundle),
//! that artifact — for the console to show and deep-link onward.

use anyhow::{anyhow, bail, Result};

use aspen_node::mesh::{JoinBundle, MeshConfig, MeshFiles};
use aspen_wire::identity::{self, JoinRequest, MeshRoot, NodeCert, NodeIdentity};

pub struct Done {
    pub summary: String,
    pub artifact: Option<String>,
}

fn done(summary: impl Into<String>, artifact: Option<String>) -> Done {
    Done {
        summary: summary.into(),
        artifact,
    }
}

/// Create a mesh here: a new root key, and this node certified under it.
/// An uncertified identity left by an earlier `enroll` is reused (same
/// keypair, its name), so changing one's mind costs nothing.
pub fn init(files: &MeshFiles, mesh: &str, node_name: &str) -> Result<Done> {
    if files.load_mesh()?.is_some() {
        bail!("this node already belongs to a mesh (see `aspen mesh status`)");
    }
    let mesh = mesh.trim();
    if mesh.is_empty()
        || !mesh
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        bail!("mesh name must be letters, digits, - or _ (got {mesh:?})");
    }
    let root = MeshRoot::create(mesh);
    let mut id = match files.load_identity()? {
        Some(existing) if existing.cert.is_some() => bail!(
            "this node already has a certified identity ('{}')",
            existing.node
        ),
        Some(mut existing) => {
            if !node_name.is_empty() && existing.node != node_name {
                existing.node = node_name.to_owned();
            }
            existing
        }
        None => NodeIdentity::create(node_name),
    };
    let cert = root.certify(&id.join_request())?;
    id.install_cert(cert)?;
    files.save_root(&root)?;
    files.save_identity(&id)?;
    files.save_mesh(&MeshConfig {
        mesh: mesh.to_owned(),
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
    })?;
    let blob = identity::to_blob("cert", id.cert.as_ref().unwrap())?;
    Ok(done(
        format!(
            "mesh '{mesh}' created; this node is '{}' and holds the ROOT KEY ({}) — back it up",
            id.node,
            files.data_dir.join("root.key").display()
        ),
        Some(blob),
    ))
}

/// Forget a peer.
pub fn peers_remove(files: &MeshFiles, node: &str) -> Result<Done> {
    if files.remove_peer(node)? {
        Ok(done(
            format!("peer '{node}' removed from this node's mesh config"),
            None,
        ))
    } else {
        bail!("no peer named '{node}'")
    }
}

/// Leave the mesh (see MeshFiles::leave).
pub fn leave(files: &MeshFiles, discard_root: bool) -> Result<Done> {
    Ok(done(files.leave(discard_root)?, None))
}

/// Generate this node's identity (or reuse an uncertified one) and hand
/// back the enroll blob for the root holder.
pub fn enroll(files: &MeshFiles, node_name: &str) -> Result<Done> {
    let id = match files.load_identity()? {
        // Already certified: the same identity can enroll in a SECOND mesh
        // (docs/MESHES.md) — same keys, same name; the blob is the same.
        Some(existing) if existing.cert.is_some() => {
            // The name is fixed by the first mesh (the CLI passes the
            // hostname when none was given; that is not a rename request).
            let blob = identity::to_blob("enroll", &existing.join_request())?;
            return Ok(done(
                format!(
                    "'{}' is already certified in mesh '{}'; this enroll blob joins the SAME identity to another mesh — run `aspen mesh certify <blob>` where that mesh's root key lives, then `aspen mesh join <bundle> [--policy full|observe]` here",
                    existing.node,
                    existing.cert.as_ref().map(|c| c.mesh.as_str()).unwrap_or("?")
                ),
                Some(blob),
            ));
        }
        // An uncertified identity keeps its keypair but takes the name
        // asked for: the name is not part of the keys, and a mistyped one
        // is the common reason to enroll again.
        Some(mut existing) => {
            if existing.node != node_name {
                existing.node = node_name.to_owned();
                files.save_identity(&existing)?;
            }
            existing
        }
        None => {
            let id = NodeIdentity::create(node_name);
            files.save_identity(&id)?;
            id
        }
    };
    let blob = identity::to_blob("enroll", &id.join_request())?;
    Ok(done(
        format!(
            "enroll blob for '{}' — run `aspen mesh certify <blob>` where the root key lives",
            id.node
        ),
        Some(blob),
    ))
}

/// Turn an enroll blob into a join bundle (needs the root key here).
pub fn certify(files: &MeshFiles, blob: &str, url: Option<&str>) -> Result<Done> {
    certify_as(files, blob, url, None, None)
}

/// `certify` with a kind and a person (PROPOSALS-2026-12-I Part 2 §5.1).
/// On an upgraded mesh the certificate is version 2: `kind` defaults to
/// `console` for a `console-` name, else `node`, and `person` (a handle)
/// to the owner. Before the upgrade both must be left out.
/// [`certify_as`] for a node whose old machine is gone, with new keys and
/// the same name. The mesh stops trusting the old keys first.
pub fn certify_replacing(
    files: &MeshFiles,
    blob: &str,
    url: Option<&str>,
    person: Option<&str>,
) -> Result<Done> {
    let req: JoinRequest = identity::from_blob("enroll", blob)?;
    if !aspen_node::people::upgraded(&files.data_dir) {
        bail!("this mesh can't stop trusting a key yet: run `aspen mesh upgrade` here first");
    }
    if files.load_identity()?.is_some_and(|id| id.node == req.node) {
        bail!("'{}' is this node's own name", req.node);
    }
    let known = files
        .verified_peers()?
        .into_iter()
        .find(|p| p.cert.node == req.node);
    if known
        .as_ref()
        .is_some_and(|p| p.cert.ed_public == req.ed_public)
    {
        bail!(
            "'{}' has the same keys as before, so there's nothing to replace",
            req.node
        );
    }
    let old_url = known.and_then(|p| p.url);
    let was = aspen_node::people::retire_node(files, &req.node)?;
    files.remove_peer(&req.node)?;
    let mut d = certify_as(files, blob, url, Some("node"), person.or(was.as_deref()))?;
    // It may well be where the old one was.
    if let (Some(url), Some(p)) = (
        old_url,
        files
            .verified_peers()?
            .into_iter()
            .find(|p| p.cert.node == req.node),
    ) {
        files.add_peer(p.cert, Some(url))?;
    }
    d.summary = format!(
        "The mesh no longer trusts the old keys of '{}'.\n{}",
        req.node, d.summary
    );
    Ok(d)
}

pub fn certify_as(
    files: &MeshFiles,
    blob: &str,
    url: Option<&str>,
    kind: Option<&str>,
    person: Option<&str>,
) -> Result<Done> {
    let root = files
        .load_root()?
        .ok_or_else(|| anyhow!("no root key here — run this on the mesh's root node"))?;
    let req: JoinRequest = identity::from_blob("enroll", blob)?;
    // Names route the mesh; a duplicate would make two nodes
    // indistinguishable (the Windows+WSL hostname trap).
    if files.load_identity()?.is_some_and(|id| id.node == req.node) {
        bail!(
            "'{}' is THIS node's name — re-enroll the other node with a distinct one: aspen mesh enroll --node <name>",
            req.node
        );
    }
    if files
        .verified_peers()?
        .iter()
        .any(|p| p.cert.node == req.node)
    {
        bail!(
            "a peer named '{}' already exists in this mesh — re-enroll with a distinct name",
            req.node
        );
    }
    let upgraded = aspen_node::people::upgraded(&files.data_dir);
    let cert = if upgraded {
        let kind = kind.map(str::to_owned).unwrap_or_else(|| {
            if req.node.starts_with("console-") {
                "console".into()
            } else {
                "node".into()
            }
        });
        aspen_node::people::issue(files, &req, &kind, person)?
    } else {
        if kind.is_some() || person.is_some() {
            bail!("--kind and --person need an upgraded mesh: run `aspen mesh upgrade` first");
        }
        root.certify(&req)?
    };
    // Register them here too (inbound-only). A console lives only for its
    // link, so it isn't kept as a peer.
    if cert.kind() != "console" {
        files.add_peer(cert.clone(), None).ok();
    }
    let me = files
        .load_identity()?
        .and_then(|id| id.cert)
        .ok_or_else(|| anyhow!("this node has no cert of its own"))?;
    // The mesh's relay if one is configured; otherwise, since every node
    // hosts a relay at /api/federation/relay, offer THIS node's — it is the
    // one reachable at `url`, and joiners that only dial out (loopback
    // listeners) can then reach each other through it.
    let relay = files
        .load_mesh()?
        .and_then(|m| m.relay)
        .or_else(|| url.map(|u| u.replacen("/api/federation/ws", "/api/federation/relay", 1)));
    let bundle = JoinBundle {
        cert: cert.clone(),
        certifier: me,
        certifier_url: url.map(str::to_owned),
        relay: relay.clone(),
    };
    let blob = identity::to_blob("bundle", &bundle)?;
    Ok(done(
        format!(
            "certified '{}'; peer registered here as inbound-only. The bundle carries this node's cert{}{} — run `aspen mesh join <bundle>` on '{}'",
            cert.node,
            if url.is_some() { " + dial URL" } else { " (no dial URL — the joiner will be inbound-only unless you pass --url)" },
            if relay.is_some() { " + relay (this node's, so joiners reach each other through it)" } else { "" },
            cert.node,
        ),
        Some(blob),
    ))
}

/// Install a join bundle (or bare cert) on this node. A cert for a mesh
/// other than the one already joined makes this node a member of a
/// second mesh (docs/MESHES.md): same keypair and name, its own peers,
/// relays and policy (`observe` unless told otherwise).
pub fn join(files: &MeshFiles, blob: &str) -> Result<Done> {
    join_with_policy(files, blob, None)
}

pub fn join_with_policy(files: &MeshFiles, blob: &str, policy: Option<&str>) -> Result<Done> {
    let bundle: Option<JoinBundle> = identity::from_blob("bundle", blob).ok();
    let cert: NodeCert = match &bundle {
        Some(b) => b.cert.clone(),
        None => identity::from_blob("cert", blob)?,
    };
    let mut id = files
        .load_identity()?
        .ok_or_else(|| anyhow!("no identity here — run `aspen mesh enroll` first"))?;
    if let Some(primary) = files.load_mesh()? {
        if id.cert.is_some() && cert.mesh != primary.mesh {
            return join_extra(files, id, primary, cert, bundle, policy);
        }
    }
    id.install_cert(cert.clone())?;
    files.save_identity(&id)?;
    if files.load_mesh()?.is_none() {
        // First join: trust the root key this cert carries (verified against
        // itself at install; the operator carried the blob).
        files.save_mesh(&MeshConfig {
            mesh: cert.mesh.clone(),
            root_public: cert.root_public.clone(),
            peers: vec![],
            relay: None,
            relays: vec![],
            policy: None,
            tls_ca: None,
            revocations: None,
            directory: None,
            roles: Default::default(),
            // A certificate from an issuer key carries the root's statement
            // for it (verified at install): keep it, so this node passes it on.
            issuers: cert.issuer_statement.clone().into_iter().collect(),
            controller: None,
        })?;
    }
    let mut summary = format!("joined mesh '{}' as node '{}'", cert.mesh, cert.node);
    if let Some(b) = bundle {
        files.add_peer(b.certifier.clone(), b.certifier_url.clone())?;
        summary.push_str(&format!(
            "; peer '{}' registered{}",
            b.certifier.node,
            match &b.certifier_url {
                Some(u) => format!(" — dialing {u}"),
                None => " — inbound only (it dials us, or a relay carries it)".into(),
            }
        ));
        if let Some(relay) = b.relay {
            let _one = aspen_node::mesh::files_lock();
            let mut m = files.load_mesh()?.expect("saved above");
            if m.add_relay(&relay) {
                files.save_mesh(&m)?;
                summary.push_str(&format!("; relay added from bundle: {relay}"));
            }
        }
    } else {
        summary.push_str(" (bare cert: add peers with `aspen mesh peers-add`)");
    }
    summary.push_str(&known_before(files, &cert)?);
    Ok(done(summary, None))
}

/// A node that was restored with new keys knows where its peers and relays
/// were (`restore::REJOIN`).
fn known_before(files: &MeshFiles, cert: &NodeCert) -> Result<String> {
    let path = files.data_dir.join(aspen_node::restore::REJOIN);
    let old: MeshConfig = match std::fs::read(&path) {
        Ok(b) => serde_json::from_slice(&b)?,
        Err(_) => return Ok(String::new()),
    };
    if old.root_public != cert.root_public {
        return Ok(String::new());
    }
    let mut n = 0;
    for p in old.peers {
        // Each is checked against the root as it's added.
        if p.cert.kind() != "console" && files.add_peer(p.cert, p.url).is_ok() {
            n += 1;
        }
    }
    {
        let _one = aspen_node::mesh::files_lock();
        let mut m = files.load_mesh()?.expect("joined above");
        for r in old.relays.iter().chain(&old.relay) {
            m.add_relay(r);
        }
        files.save_mesh(&m)?;
    }
    std::fs::remove_file(&path)?;
    Ok(format!(
        "; {n} peer(s) and the relays known from before the restore"
    ))
}

fn join_extra(
    files: &MeshFiles,
    mut id: NodeIdentity,
    primary: MeshConfig,
    cert: NodeCert,
    bundle: Option<JoinBundle>,
    policy: Option<&str>,
) -> Result<Done> {
    // Names route the mesh: this node's name must be the same in every
    // mesh, and no peer anywhere may share a name with another.
    if cert.node != id.node {
        bail!(
            "that cert names '{}' but this node is '{}' — enroll in the second mesh with the same name (aspen mesh enroll --node {})",
            cert.node, id.node, id.node
        );
    }
    let taken = files.all_peer_names()?;
    if let Some(b) = &bundle {
        if taken.contains(&b.certifier.node) || b.certifier.node == id.node {
            bail!(
                "peer name '{}' already exists in another mesh here; node names must be unique across every mesh this node is in",
                b.certifier.node
            );
        }
    }
    let policy = match policy {
        Some(p) if matches!(p, "full" | "observe" | "roles") => Some(p.to_owned()),
        Some(p) => bail!("policy must be full|observe|roles, not {p:?}"),
        None => Some("observe".to_owned()),
    };
    id.install_extra_cert(cert.clone())?;
    files.save_identity(&id)?;
    let mut m = MeshConfig {
        mesh: cert.mesh.clone(),
        root_public: cert.root_public.clone(),
        peers: vec![],
        relay: None,
        relays: vec![],
        policy: policy.clone(),
        tls_ca: None,
        revocations: None,
        directory: None,
        roles: Default::default(),
        issuers: Vec::new(),
        controller: None,
    };
    let mut summary = format!(
        "joined a SECOND mesh '{}' as '{}' (policy {}); existing repos stay in '{}', new ones are exposed to no mesh until you say",
        cert.mesh,
        cert.node,
        policy.as_deref().unwrap_or("observe"),
        primary.mesh
    );
    if let Some(b) = bundle {
        b.certifier.verify_against(&m.root_public)?;
        m.peers.push(aspen_node::mesh::PeerConfig {
            cert: b.certifier.clone(),
            url: b.certifier_url.clone(),
        });
        summary.push_str(&format!("; peer '{}' registered", b.certifier.node));
        if let Some(relay) = b.relay {
            m.add_relay(&relay);
            summary.push_str(&format!("; relay {relay}"));
        }
    }
    files.save_extra_mesh(&m)?;
    Ok(done(summary, None))
}

/// Leave an additional mesh by name.
pub fn leave_mesh(files: &MeshFiles, mesh: &str) -> Result<Done> {
    Ok(done(files.leave_extra(mesh)?, None))
}

/// Set what peers of a mesh may do here.
pub fn policy(files: &MeshFiles, mesh: &str, policy: &str) -> Result<Done> {
    files.set_policy(mesh, policy)?;
    Ok(done(
        format!(
            "mesh '{mesh}': peers may now {} here",
            if policy == "full" {
                "do everything (full)"
            } else {
                "only observe"
            }
        ),
        None,
    ))
}

pub fn peers_add(files: &MeshFiles, blob: &str, url: Option<&str>) -> Result<Done> {
    let cert: NodeCert = identity::from_blob("cert", blob)?;
    if files
        .load_identity()?
        .is_some_and(|id| id.node == cert.node)
    {
        bail!(
            "that cert names '{}' — this node's own name. Two nodes can't share a name.",
            cert.node
        );
    }
    files.add_peer(cert.clone(), url.map(str::to_owned))?;
    Ok(done(
        format!(
            "peer '{}' registered{}",
            cert.node,
            url.map(|u| format!(" (dialing {u})")).unwrap_or_default()
        ),
        None,
    ))
}

/// Relays: add one (`url`, `remove` = false), remove one (`remove` =
/// true), or clear all (`url` = None).
/// The same, with `first`: the URL becomes the preferred relay (RELAY.md
/// §10 — the order is consumed since v0.43: a peer present on several
/// relays is linked through the first, mail goes to the first that is up).
pub fn relay_with_order(
    files: &MeshFiles,
    url: Option<&str>,
    remove: bool,
    first: bool,
) -> Result<Done> {
    let _one = aspen_node::mesh::files_lock();
    let mut mesh = files
        .load_mesh()?
        .ok_or_else(|| anyhow!("this node has not joined a mesh"))?;
    let summary = match url {
        Some(u) if remove => {
            if mesh.remove_relay(u) {
                format!("relay removed: {u}")
            } else {
                bail!("no relay {u} configured")
            }
        }
        Some(u) => {
            // The console shows relays as https://…; that's wss:// here.
            let u = if let Some(rest) = u.strip_prefix("https://") {
                format!("wss://{rest}")
            } else if let Some(rest) = u.strip_prefix("http://") {
                format!("ws://{rest}")
            } else {
                u.to_owned()
            };
            let u = u.as_str();
            if !u.starts_with("ws://") && !u.starts_with("wss://") {
                bail!("relay URL must start with ws:// or wss:// (got {u:?})");
            }
            let added = mesh.add_relay(u);
            if first {
                // Fold the legacy field in, then put this URL at the front.
                let mut v = mesh.relay_urls();
                v.retain(|x| x != u);
                v.insert(0, u.to_owned());
                mesh.relay = None;
                mesh.relays = v;
                format!(
                    "relay preferred: {u}{} ({} total)",
                    if added { " (added)" } else { "" },
                    mesh.relay_urls().len()
                )
            } else if added {
                format!("relay added: {u} ({} total)", mesh.relay_urls().len())
            } else {
                format!("relay already configured: {u}")
            }
        }
        None => {
            mesh.relay = None;
            mesh.relays.clear();
            "relays cleared".into()
        }
    };
    files.save_mesh(&mesh)?;
    Ok(done(summary, None))
}
