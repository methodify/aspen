//! People, consoles, and the certificates the root has issued
//! (PROPOSALS-2026-12-I Part 2 §5.1 and §5.4).
//!
//! These files live only on the node that holds the root key:
//!
//! - `people.json`: the register of people, the owner, and the serials of
//!   the directory and the revocation notice.
//! - `certs.json`: every version 2 certificate issued, by subject. Renewal
//!   looks a subject up here by its keys, never by its current certificate,
//!   so an expired certificate renews like a valid one.
//!
//! What other nodes see is signed by the root and rides the roster: the
//! revocation notice (checked at every hello and on every live link), the
//! directory (a convenience for names; no check reads it), and each
//! project's role list (§5.3), which every check on another person reads.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use aspen_wire::identity::{
    key_fingerprint, Directory, DirectoryEntry, JoinRequest, MeshRoot, NodeCert, Notice, Person,
    RenewRequest, RoleList, RoleMember,
};

use crate::mesh::{now_secs, MeshFiles};

/// How far a renewal request's time may be from the root's clock.
const RENEW_SKEW_SECS: u64 = 600;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Register {
    /// The owner's person id, once `aspen mesh upgrade` ran.
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub people: Vec<PersonRec>,
    #[serde(default)]
    pub directory_serial: u64,
    #[serde(default)]
    pub notice_serial: u64,
    /// Serials and key fingerprints no longer valid.
    #[serde(default)]
    pub revoked: Vec<String>,
    /// 2 once version 1 certificates are no longer accepted.
    #[serde(default = "one")]
    pub min_cert: u32,
    /// Each project's members and roles, by project id (§5.3). The owner
    /// isn't listed: the mesh's owner is owner of every project.
    #[serde(default)]
    pub roles: std::collections::BTreeMap<String, ProjectRoles>,
}

/// One project's members, as the root keeps them.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ProjectRoles {
    /// The project's name when the roles were last set, for `roles show`.
    #[serde(default)]
    pub name: String,
    /// The serial of the last list signed.
    #[serde(default)]
    pub serial: u64,
    /// Person id to role.
    #[serde(default)]
    pub members: std::collections::BTreeMap<String, String>,
    /// When the last list was signed.
    #[serde(default)]
    pub issued_at: u64,
    /// The nodes named the project's home (Proposal J §4.6), signed into
    /// the list's `service`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub homes: Vec<String>,
}
fn one() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PersonRec {
    pub id: String,
    pub name: String,
    /// Short name for commands: `ana`.
    pub handle: String,
    pub added_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_at: Option<u64>,
}

/// One subject the root has issued to: its newest certificate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CertRec {
    pub name: String,
    pub kind: String,
    pub person: String,
    #[serde(with = "aspen_wire::b64")]
    pub ed_public: Vec<u8>,
    #[serde(with = "aspen_wire::b64")]
    pub x_public: Vec<u8>,
    pub serial: String,
    pub issued_at: u64,
    pub not_after: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<u64>,
}

fn people_path(dir: &Path) -> PathBuf {
    dir.join("people.json")
}
fn certs_path(dir: &Path) -> PathBuf {
    dir.join("certs.json")
}

pub fn load(dir: &Path) -> Register {
    std::fs::read_to_string(people_path(dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| Register {
            min_cert: 1,
            ..Default::default()
        })
}

fn save(dir: &Path, r: &Register) -> Result<()> {
    write_private(&people_path(dir), &serde_json::to_string_pretty(r)?)
}

pub fn load_certs(dir: &Path) -> Vec<CertRec> {
    std::fs::read_to_string(certs_path(dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_certs(dir: &Path, c: &[CertRec]) -> Result<()> {
    write_private(&certs_path(dir), &serde_json::to_string_pretty(c)?)
}

fn write_private(path: &Path, body: &str) -> Result<()> {
    aspen_core::wholefile::write_private(path, body)
        .with_context(|| format!("writing {}", path.display()))
}

/// Issue a version 2 certificate. `ASPEN_CERT_LIFETIME_SECS` shortens the
/// lifetime, for testing renewal and expiry on a rig; it is never set in
/// normal use.
fn mint(
    root: &MeshRoot,
    req: &JoinRequest,
    kind: &str,
    person: Person,
    owner: &str,
) -> Result<NodeCert> {
    let life = std::env::var("ASPEN_CERT_LIFETIME_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v >= 60);
    root.certify_v2_for(req, kind, person, owner, life)
}

fn root(files: &MeshFiles) -> Result<MeshRoot> {
    files.load_root()?.ok_or_else(|| {
        anyhow!("no root key here — run this on the machine that holds the mesh's root key")
    })
}

/// Whether `aspen mesh upgrade` ran here.
pub fn upgraded(dir: &Path) -> bool {
    load(dir).owner.is_some()
}

impl Register {
    pub fn person(&self, id: &str) -> Option<&PersonRec> {
        self.people.iter().find(|p| p.id == id)
    }

    pub fn by_handle(&self, handle: &str) -> Option<&PersonRec> {
        let h = handle.trim().trim_start_matches('@');
        let h = h.strip_prefix("person:").unwrap_or(h);
        self.people
            .iter()
            .find(|p| p.removed_at.is_none() && (p.handle == h || p.id == h))
    }

    fn owner_person(&self) -> Result<Person> {
        let id = self.owner.as_deref().ok_or_else(|| {
            anyhow!("this mesh hasn't been upgraded — run `aspen mesh upgrade` first")
        })?;
        let p = self
            .person(id)
            .ok_or_else(|| anyhow!("the owner is missing from people.json"))?;
        Ok(Person {
            id: p.id.clone(),
            name: p.name.clone(),
        })
    }

    /// A handle from a name: its first word, lowercase letters and digits,
    /// with a number added when taken.
    fn new_handle(&self, name: &str) -> String {
        let base: String = name
            .split_whitespace()
            .next()
            .unwrap_or("person")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        let base = if base.is_empty() {
            "person".into()
        } else {
            base
        };
        let mut h = base.clone();
        let mut n = 2;
        while self.people.iter().any(|p| p.handle == h) {
            h = format!("{base}{n}");
            n += 1;
        }
        h
    }

    fn add(&mut self, name: &str) -> PersonRec {
        let rec = PersonRec {
            id: aspen_wire::identity::random_id(),
            name: name.trim().to_owned(),
            handle: self.new_handle(name),
            added_at: now_secs(),
            removed_at: None,
        };
        self.people.push(rec.clone());
        rec
    }
}

/// Sign the register's notice and directory and keep them in mesh.json,
/// from where the daemon puts them in the roster.
fn publish(files: &MeshFiles, root: &MeshRoot, reg: &mut Register) -> Result<()> {
    let _one = crate::mesh::files_lock();
    let mut mesh = files
        .load_mesh()?
        .ok_or_else(|| anyhow!("this node is not in a mesh"))?;
    // A notice or directory already in mesh.json may carry a higher
    // serial than the register (a register restored from a backup): go
    // past it, so the new one wins everywhere.
    reg.notice_serial = reg.notice_serial.max(mesh.notice().map_or(0, |n| n.serial)) + 1;
    reg.directory_serial = reg
        .directory_serial
        .max(mesh.directory().map_or(0, |d| d.serial))
        + 1;
    let notice = Notice {
        mesh: root.mesh.clone(),
        serial: reg.notice_serial,
        revoked: reg.revoked.clone(),
        min_cert: reg.min_cert,
        issued_at: now_secs(),
    };
    let dir = Directory {
        mesh: root.mesh.clone(),
        serial: reg.directory_serial,
        people: reg
            .people
            .iter()
            .filter(|p| p.removed_at.is_none())
            .map(|p| DirectoryEntry {
                id: p.id.clone(),
                name: p.name.clone(),
                handle: p.handle.clone(),
                owner: reg.owner.as_deref() == Some(p.id.as_str()),
            })
            .collect(),
    };
    mesh.take_notice(&root.sign_notice(&notice)?)?;
    mesh.take_directory(&root.sign_directory(&dir)?)?;
    files.save_mesh(&mesh)
}

/// Record (or replace) a subject's newest certificate.
fn record(dir: &Path, cert: &NodeCert) -> Result<()> {
    let b = cert
        .body()
        .ok_or_else(|| anyhow!("not a version 2 certificate"))?;
    let mut certs = load_certs(dir);
    certs.retain(|c| !(c.name == b.name && c.ed_public == b.ed_public));
    certs.push(CertRec {
        name: b.name,
        kind: b.kind,
        person: b.person.map(|p| p.id).unwrap_or_default(),
        ed_public: b.ed_public,
        x_public: b.x_public,
        serial: b.serial,
        issued_at: now_secs(),
        not_after: b.not_after,
        revoked_at: None,
    });
    save_certs(dir, &certs)
}

/// `aspen mesh upgrade` (§5.1): make the owner, re-issue this node's
/// certificate as version 2, register every known peer for renewal, set
/// the policy to `roles`, and publish the directory and a notice. Other
/// nodes and consoles get version 2 when they renew, which they do as soon
/// as they see the mesh is upgraded.
pub fn upgrade(files: &MeshFiles, owner_name: &str) -> Result<String> {
    let root = root(files)?;
    let dir = files.data_dir.clone();
    let mut reg = load(&dir);
    if reg.owner.is_some() {
        bail!(
            "this mesh is already upgraded (owner: {})",
            reg.owner_person()?.name
        );
    }
    let owner = reg.add(owner_name);
    reg.owner = Some(owner.id.clone());
    let person = Person {
        id: owner.id.clone(),
        name: owner.name.clone(),
    };
    // This node.
    let mut id = files
        .load_identity()?
        .ok_or_else(|| anyhow!("this node has no identity"))?;
    let cert = mint(&root, &id.join_request(), "node", person.clone(), &owner.id)?;
    id.install_cert(cert.clone())?;
    record(&dir, &cert)?;
    // Every peer on file: registered with its keys, so its first renewal
    // finds it even without its version 1 certificate.
    let mut peers = 0;
    if let Some(mesh) = files.load_mesh()? {
        let mut certs = load_certs(&dir);
        for p in &mesh.peers {
            if certs.iter().any(|c| c.ed_public == p.cert.ed_public) {
                continue;
            }
            certs.push(CertRec {
                name: p.cert.node.clone(),
                kind: p.cert.kind(),
                person: owner.id.clone(),
                ed_public: p.cert.ed_public.clone(),
                x_public: p.cert.x_public.clone(),
                serial: String::new(),
                issued_at: 0,
                not_after: 0,
                revoked_at: None,
            });
            peers += 1;
        }
        save_certs(&dir, &certs)?;
    }
    save(&dir, &reg)?;
    files.save_identity(&id)?;
    files.set_policy(&root.mesh, "roles")?;
    publish(files, &root, &mut reg)?;
    save(&dir, &reg)?;
    Ok(format!(
        "mesh '{}' upgraded: you are the owner, {} (@person:{}); this node holds a version 2 certificate; {} peer(s) registered and get theirs at their next renewal; policy is roles",
        root.mesh, owner.name, owner.handle, peers
    ))
}

/// Issue a version 2 certificate for an enroll request (`aspen mesh
/// certify` on an upgraded mesh). `person` is a handle or id; the default
/// is the owner.
pub fn issue(
    files: &MeshFiles,
    req: &JoinRequest,
    kind: &str,
    person: Option<&str>,
) -> Result<NodeCert> {
    let root = root(files)?;
    let dir = files.data_dir.clone();
    let reg = load(&dir);
    let owner = reg.owner_person()?;
    let person = match person {
        None => owner.clone(),
        Some(h) => {
            let p = reg
                .by_handle(h)
                .ok_or_else(|| anyhow!("no person {h:?} — see `aspen people list`"))?;
            Person {
                id: p.id.clone(),
                name: p.name.clone(),
            }
        }
    };
    // Another person's node is theirs: it speaks for them, and its agents
    // are theirs (§5.1). What it may change in a project is their role's.
    if reg.notice_has(&key_fingerprint(&req.ed_public)) {
        bail!("that key has been revoked; enroll again for a new one");
    }
    let cert = mint(&root, req, kind, person, &owner.id)?;
    record(&dir, &cert)?;
    Ok(cert)
}

impl Register {
    fn notice_has(&self, s: &str) -> bool {
        self.revoked.iter().any(|r| r == s)
    }
}

/// Serve a renewal (§5.4) on the root node.
pub fn renew(files: &MeshFiles, req: &RenewRequest) -> Result<NodeCert> {
    let root = root(files)?;
    req.verify()?;
    if req.mesh != root.mesh {
        bail!(
            "a renewal for mesh {}, and this root is {}",
            req.mesh,
            root.mesh
        );
    }
    let now = now_secs();
    if req.at.abs_diff(now) > RENEW_SKEW_SECS {
        bail!(
            "the renewal request's time is {} s from the root's clock",
            req.at.abs_diff(now)
        );
    }
    let dir = files.data_dir.clone();
    let reg = load(&dir);
    let owner = reg.owner_person()?;
    let fp = key_fingerprint(&req.ed_public);
    if reg.notice_has(&fp) {
        bail!("'{}' has been revoked", req.name);
    }
    let certs = load_certs(&dir);
    let rec = certs
        .iter()
        .find(|c| c.ed_public == req.ed_public && c.name == req.name)
        .cloned();
    let (kind, person_id) = match rec {
        Some(r) => {
            if r.revoked_at.is_some() || (!r.serial.is_empty() && reg.notice_has(&r.serial)) {
                bail!("'{}' has been revoked", req.name);
            }
            if r.x_public != req.x_public {
                bail!("'{}' asks with other keys than its record", req.name);
            }
            (r.kind, r.person)
        }
        None => {
            // A subject from before the upgrade, met for the first time:
            // its version 1 certificate is the record.
            let v1 = req.v1.as_ref().ok_or_else(|| {
                anyhow!("no record of '{}' at the root; certify it again", req.name)
            })?;
            if reg.min_cert >= 2 {
                bail!(
                    "version 1 certificates are no longer accepted; certify '{}' again",
                    req.name
                );
            }
            v1.verify_against(&root.root_public)?;
            if v1.node != req.name || v1.ed_public != req.ed_public || v1.x_public != req.x_public {
                bail!("the version 1 certificate doesn't match the request");
            }
            (v1.kind(), owner.id.clone())
        }
    };
    let p = reg
        .person(&person_id)
        .filter(|p| p.removed_at.is_none())
        .ok_or_else(|| anyhow!("the person '{}' belongs to has been removed", req.name))?;
    let cert = mint(
        &root,
        &JoinRequest {
            node: req.name.clone(),
            ed_public: req.ed_public.clone(),
            x_public: req.x_public.clone(),
        },
        &kind,
        Person {
            id: p.id.clone(),
            name: p.name.clone(),
        },
        &owner.id,
    )?;
    record(&dir, &cert)?;
    Ok(cert)
}

/// `aspen mesh upgrade --require-v2`: stop accepting version 1
/// certificates anywhere on the mesh (`min_cert: 2` in the notice).
/// Refused while a registered subject has no version 2 certificate yet;
/// it is named, so it can connect first or be removed.
pub fn require_v2(files: &MeshFiles) -> Result<String> {
    let root = root(files)?;
    let dir = files.data_dir.clone();
    let mut reg = load(&dir);
    reg.owner_person()?;
    if reg.min_cert >= 2 {
        return Ok("version 1 certificates are already refused".into());
    }
    let waiting: Vec<String> = load_certs(&dir)
        .into_iter()
        .filter(|c| c.serial.is_empty() && c.revoked_at.is_none())
        .map(|c| format!("{} ({})", c.name, c.kind))
        .collect();
    if !waiting.is_empty() {
        bail!(
            "these still hold only a version 1 certificate: {}. Each renews when it next connects; remove one that won't (`aspen consoles remove`, `aspen mesh peers-remove`) and run this again",
            waiting.join(", ")
        );
    }
    reg.min_cert = 2;
    publish(files, &root, &mut reg)?;
    save(&dir, &reg)?;
    Ok("version 1 certificates are now refused on every node that receives the notice".into())
}

/// `aspen people add`. The caller checks that every node runs Part 2.
pub fn add(files: &MeshFiles, name: &str) -> Result<PersonRec> {
    let root = root(files)?;
    if name.trim().is_empty() {
        bail!("give the person's name, such as \"Ana Ruiz\"");
    }
    let dir = files.data_dir.clone();
    let mut reg = load(&dir);
    reg.owner_person()?;
    let rec = reg.add(name);
    publish(files, &root, &mut reg)?;
    save(&dir, &reg)?;
    Ok(rec)
}

/// Revoke every certificate a subject list holds: serials and keys.
fn revoke(
    reg: &mut Register,
    certs: &mut [CertRec],
    pick: impl Fn(&CertRec) -> bool,
) -> Vec<String> {
    let mut names = Vec::new();
    for c in certs.iter_mut().filter(|c| pick(c)) {
        if c.revoked_at.is_none() {
            c.revoked_at = Some(now_secs());
        }
        for r in [c.serial.clone(), key_fingerprint(&c.ed_public)] {
            if !r.is_empty() && !reg.revoked.contains(&r) {
                reg.revoked.push(r);
            }
        }
        names.push(c.name.clone());
    }
    names
}

/// `aspen people remove`: the person goes from the directory, and every
/// certificate they hold is revoked. Returns the names revoked.
pub fn remove(files: &MeshFiles, handle: &str) -> Result<(PersonRec, Vec<String>)> {
    let root = root(files)?;
    let dir = files.data_dir.clone();
    let mut reg = load(&dir);
    let p = reg
        .by_handle(handle)
        .cloned()
        .ok_or_else(|| anyhow!("no person {handle:?} — see `aspen people list`"))?;
    if reg.owner.as_deref() == Some(p.id.as_str()) {
        bail!("{} is the owner; the owner can't be removed", p.name);
    }
    let mut certs = load_certs(&dir);
    let names = revoke(&mut reg, &mut certs, |c| c.person == p.id);
    if let Some(x) = reg.people.iter_mut().find(|x| x.id == p.id) {
        x.removed_at = Some(now_secs());
    }
    save_certs(&dir, &certs)?;
    publish(files, &root, &mut reg)?;
    // Off every project they were on.
    let projects: Vec<String> = reg
        .roles
        .iter_mut()
        .filter_map(|(id, r)| r.members.remove(&p.id).map(|_| id.clone()))
        .collect();
    for id in projects {
        sign_roles(files, &root, &mut reg, &id)?;
    }
    save(&dir, &reg)?;
    Ok((p, names))
}

/// Every console the root has issued to.
pub fn consoles(dir: &Path) -> Vec<CertRec> {
    let mut v: Vec<CertRec> = load_certs(dir)
        .into_iter()
        .filter(|c| c.kind == "console")
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// `aspen consoles remove`: revoke a console's certificate and key.
pub fn remove_console(files: &MeshFiles, name: &str) -> Result<String> {
    let root = root(files)?;
    let dir = files.data_dir.clone();
    let mut reg = load(&dir);
    reg.owner_person()?;
    let mut certs = load_certs(&dir);
    let name = name.trim().trim_start_matches('@');
    let want = |c: &CertRec| {
        c.kind == "console" && (c.name == name || c.name == format!("console-{name}"))
    };
    if !certs.iter().any(want) {
        bail!("no console named {name:?} — see `aspen consoles`");
    }
    let names = revoke(&mut reg, &mut certs, want);
    save_certs(&dir, &certs)?;
    publish(files, &root, &mut reg)?;
    save(&dir, &reg)?;
    Ok(names.join(", "))
}

/// `aspen mesh certify --replace`: stop trusting the keys a node of this
/// name has had, for one whose machine was lost. Answers with the handle of
/// the person it belonged to.
pub fn retire_node(files: &MeshFiles, name: &str) -> Result<Option<String>> {
    let root = root(files)?;
    let dir = files.data_dir.clone();
    let mut reg = load(&dir);
    reg.owner_person()?;
    let mut certs = load_certs(&dir);
    let want = |c: &CertRec| c.kind != "console" && c.name == name;
    let person = certs
        .iter()
        .rev()
        .find(|c| want(c))
        .map(|c| c.person.clone());
    let Some(person) = person else {
        bail!("no node named {name:?} was certified here");
    };
    revoke(&mut reg, &mut certs, want);
    save_certs(&dir, &certs)?;
    publish(files, &root, &mut reg)?;
    save(&dir, &reg)?;
    Ok(reg
        .people
        .iter()
        .find(|p| p.id == person)
        .map(|p| p.handle.clone()))
}

// -------------------------------------------------------------- role lists

/// A role a person may be given on a project: one of the starting roles.
pub fn role_names() -> Vec<String> {
    aspen_wire::identity::starting_roles().into_keys().collect()
}

/// Sign `project`'s role list again with the next serial, a fresh
/// lifetime, and the members in the register, and keep it in mesh.json.
fn sign_roles(
    files: &MeshFiles,
    root: &MeshRoot,
    reg: &mut Register,
    project: &str,
) -> Result<RoleList> {
    let _one = crate::mesh::files_lock();
    let mut mesh = files
        .load_mesh()?
        .ok_or_else(|| anyhow!("this node is not in a mesh"))?;
    let held = mesh.role_list(project).map_or(0, |r| r.serial);
    let now = now_secs();
    let rec = reg.roles.entry(project.to_owned()).or_default();
    rec.serial = rec.serial.max(held) + 1;
    rec.issued_at = now;
    let members: Vec<RoleMember> = rec
        .members
        .iter()
        .map(|(id, role)| RoleMember {
            person: id.clone(),
            name: String::new(),
            role: role.clone(),
            via: None,
        })
        .collect();
    let serial = rec.serial;
    let names: std::collections::HashMap<String, String> = reg
        .people
        .iter()
        .map(|p| (p.id.clone(), p.name.clone()))
        .collect();
    let list = RoleList {
        v: 1,
        org: root.mesh.clone(),
        project: project.to_owned(),
        serial,
        issued_at: now,
        not_after: now + aspen_wire::identity::ROLES_LIFETIME,
        roles: aspen_wire::identity::starting_roles(),
        service: rec
            .homes
            .iter()
            .map(|n| aspen_wire::identity::ServiceEntry {
                name: n.clone(),
                service: "project-home".into(),
            })
            .collect(),
        // A personal mesh hides a removed member's copy (Proposal J §8).
        // The value is written into every list, so a node reads it from
        // the list it holds.
        settings: aspen_wire::identity::RoleSettings {
            on_removal: Some("hide".into()),
            ..Default::default()
        },
        members: members
            .into_iter()
            .map(|mut m| {
                m.name = names.get(&m.person).cloned().unwrap_or_default();
                m
            })
            .collect(),
    };
    mesh.take_roles(&root.sign_roles(&list)?)?;
    files.save_mesh(&mesh)?;
    Ok(list)
}

/// `aspen roles set <project> <person> <role>`: give a person a role on a
/// project, or take it away with `none`. Signs and keeps the project's new
/// role list.
pub fn roles_set(
    files: &MeshFiles,
    project: &str,
    project_name: &str,
    handle: &str,
    role: &str,
) -> Result<RoleList> {
    let root = root(files)?;
    let dir = files.data_dir.clone();
    let mut reg = load(&dir);
    reg.owner_person()?;
    let p = reg
        .by_handle(handle)
        .cloned()
        .ok_or_else(|| anyhow!("no person {handle:?} — see `aspen people list`"))?;
    if reg.owner.as_deref() == Some(p.id.as_str()) {
        bail!(
            "{} is the mesh's owner, who is owner of every project",
            p.name
        );
    }
    let rec = reg.roles.entry(project.to_owned()).or_default();
    if !project_name.is_empty() {
        rec.name = project_name.to_owned();
    }
    if role == "none" {
        rec.members.remove(&p.id);
    } else if role_names().iter().any(|r| r == role) {
        rec.members.insert(p.id.clone(), role.to_owned());
    } else {
        bail!(
            "no role {role:?}; the roles are {} (or none to take the role away)",
            role_names().join(", ")
        );
    }
    let list = sign_roles(files, &root, &mut reg, project)?;
    save(&dir, &reg)?;
    Ok(list)
}

/// `aspen roles home <project> <node>`: name a node the project's home,
/// which keeps its agents' transcripts (Proposal J §4.6), or stop with
/// `off`. Signs and keeps the project's new role list.
pub fn roles_home(
    files: &MeshFiles,
    project: &str,
    project_name: &str,
    node: &str,
    off: bool,
) -> Result<RoleList> {
    let root = root(files)?;
    let dir = files.data_dir.clone();
    let mut reg = load(&dir);
    reg.owner_person()?;
    let node = node.trim();
    if node.is_empty() {
        bail!("name the node to be the project's home");
    }
    let rec = reg.roles.entry(project.to_owned()).or_default();
    if !project_name.is_empty() {
        rec.name = project_name.to_owned();
    }
    rec.homes.retain(|n| n != node);
    if !off {
        rec.homes.push(node.to_owned());
    }
    let list = sign_roles(files, &root, &mut reg, project)?;
    save(&dir, &reg)?;
    Ok(list)
}

/// Re-issue every project's role list that is more than a day old, so a
/// list never runs out while the root node runs (§5.3). Returns how many
/// were signed. Nothing to do off the root or before the upgrade.
pub fn reissue_roles(files: &MeshFiles) -> Result<usize> {
    let Ok(root) = root(files) else {
        return Ok(0);
    };
    let dir = files.data_dir.clone();
    let mut reg = load(&dir);
    if reg.owner.is_none() {
        return Ok(0);
    }
    let now = now_secs();
    let due: Vec<String> = reg
        .roles
        .iter()
        .filter(|(_, r)| now.saturating_sub(r.issued_at) >= 86400)
        .map(|(id, _)| id.clone())
        .collect();
    for id in &due {
        sign_roles(files, &root, &mut reg, id)?;
    }
    if !due.is_empty() {
        save(&dir, &reg)?;
    }
    Ok(due.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::identity::NodeIdentity;

    fn rig() -> (tempfile::TempDir, MeshFiles) {
        let d = tempfile::tempdir().unwrap();
        let files = MeshFiles::new(d.path());
        let root = MeshRoot::create("home");
        let mut id = NodeIdentity::create("rootnode");
        id.install_cert(root.certify(&id.join_request()).unwrap())
            .unwrap();
        files.save_root(&root).unwrap();
        files.save_identity(&id).unwrap();
        files
            .save_mesh(&crate::mesh::MeshConfig {
                mesh: "home".into(),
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
            })
            .unwrap();
        (d, files)
    }

    #[test]
    fn upgrade_issue_renew_and_revoke() {
        let (_d, files) = rig();
        let root = files.load_root().unwrap().unwrap();
        // An old console, certified before the upgrade.
        let phone = NodeIdentity::create("console-phone");
        let v1 = root.certify(&phone.join_request()).unwrap();
        upgrade(&files, "Owner Person").unwrap();
        assert!(upgrade(&files, "x").is_err());
        let id = files.load_identity().unwrap().unwrap();
        assert_eq!(id.cert.as_ref().unwrap().version(), 2);
        let mesh = files.load_mesh().unwrap().unwrap();
        assert_eq!(mesh.policy.as_deref(), Some("roles"));
        assert_eq!(mesh.directory().unwrap().people.len(), 1);
        // The old console renews with its version 1 certificate.
        assert!(renew(&files, &phone.renew_request("home", None).unwrap()).is_err());
        let c = renew(&files, &phone.renew_request("home", Some(v1)).unwrap()).unwrap();
        assert_eq!(c.kind(), "console");
        // Then by its record alone.
        let c2 = renew(&files, &phone.renew_request("home", None).unwrap()).unwrap();
        assert_ne!(c.body().unwrap().serial, c2.body().unwrap().serial);
        // Removed: no renewal, and the notice names it.
        remove_console(&files, "phone").unwrap();
        assert!(renew(&files, &phone.renew_request("home", None).unwrap()).is_err());
        let mesh = files.load_mesh().unwrap().unwrap();
        assert!(mesh.admits(&c2).is_err());
        assert!(mesh.notice().unwrap().serial >= 2);
    }

    #[test]
    fn require_v2_waits_for_every_subject() {
        let (_d, files) = rig();
        let root = files.load_root().unwrap().unwrap();
        let peer = NodeIdentity::create("laptop");
        let v1 = root.certify(&peer.join_request()).unwrap();
        files.add_peer(v1.clone(), None).unwrap();
        upgrade(&files, "Owner").unwrap();
        // The laptop is registered but still holds version 1.
        assert!(require_v2(&files)
            .unwrap_err()
            .to_string()
            .contains("laptop"));
        renew(
            &files,
            &peer.renew_request("home", Some(v1.clone())).unwrap(),
        )
        .unwrap();
        require_v2(&files).unwrap();
        let mesh = files.load_mesh().unwrap().unwrap();
        assert_eq!(mesh.notice().unwrap().min_cert, 2);
        assert!(mesh.admits(&v1).is_err());
    }

    #[test]
    fn role_lists_are_signed_with_rising_serials() {
        let (_d, files) = rig();
        upgrade(&files, "Owner Person").unwrap();
        let ana = add(&files, "Ana Ruiz").unwrap();
        let l = roles_set(&files, "p1", "Hub", "ana", "builder").unwrap();
        assert_eq!(l.serial, 1);
        assert_eq!(l.role_of(&ana.id), Some("builder"));
        assert!(l.not_after - l.issued_at == aspen_wire::identity::ROLES_LIFETIME);
        let l = roles_set(&files, "p1", "Hub", "@person:ana", "observer").unwrap();
        assert_eq!(l.serial, 2);
        let mesh = files.load_mesh().unwrap().unwrap();
        assert_eq!(
            mesh.role_list("p1").unwrap().role_of(&ana.id),
            Some("observer")
        );
        // The owner owns every project; a role that doesn't exist is refused.
        assert!(roles_set(&files, "p1", "Hub", "owner", "builder").is_err());
        assert!(roles_set(&files, "p1", "Hub", "ana", "wizard").is_err());
        // An older list can't come back.
        let old = mesh.roles.get("p1").unwrap().clone();
        roles_set(&files, "p1", "Hub", "ana", "none").unwrap();
        let mut mesh = files.load_mesh().unwrap().unwrap();
        assert!(mesh.role_list("p1").unwrap().role_of(&ana.id).is_none());
        assert!(!mesh.take_roles(&old).unwrap());
        // Removing a person takes them off every list.
        roles_set(&files, "p2", "Other", "ana", "builder").unwrap();
        remove(&files, "ana").unwrap();
        let mesh = files.load_mesh().unwrap().unwrap();
        assert!(mesh.role_list("p2").unwrap().role_of(&ana.id).is_none());
    }

    #[test]
    fn people_add_remove_and_their_consoles() {
        let (_d, files) = rig();
        upgrade(&files, "Owner Person").unwrap();
        let ana = add(&files, "Ana Ruiz").unwrap();
        assert_eq!(ana.handle, "ana");
        assert_eq!(add(&files, "Ana Other").unwrap().handle, "ana2");
        let tab = NodeIdentity::create("console-ana");
        // A node of Ana's own names her (T5: her roles decide what it
        // may write), and so does a console.
        let laptop = NodeIdentity::create("ana-laptop");
        let n = issue(&files, &laptop.join_request(), "node", Some("ana")).unwrap();
        assert_eq!(n.body().unwrap().person.unwrap().id, ana.id);
        let c = issue(&files, &tab.join_request(), "console", Some("@person:ana")).unwrap();
        assert_eq!(c.body().unwrap().person.unwrap().id, ana.id);
        let mesh = files.load_mesh().unwrap().unwrap();
        mesh.admits(&c).unwrap();
        let (_, names) = remove(&files, "ana").unwrap();
        assert!(names.contains(&"console-ana".to_string()), "{names:?}");
        let mesh = files.load_mesh().unwrap().unwrap();
        assert!(mesh.admits(&c).is_err());
        assert!(mesh
            .directory()
            .unwrap()
            .people
            .iter()
            .all(|p| p.handle != "ana"));
        assert!(remove(&files, "owner").is_err());
    }

    #[test]
    fn a_replaced_nodes_old_keys_are_refused() {
        let (_d, files) = rig();
        assert!(retire_node(&files, "laptop").is_err(), "not upgraded");
        upgrade(&files, "Ana").unwrap();
        assert!(retire_node(&files, "laptop").is_err(), "unknown");
        let bo = add(&files, "Bo").unwrap();
        let old = NodeIdentity::create("laptop").join_request();
        issue(&files, &old, "node", Some(&bo.handle)).unwrap();
        // It stays Bo's.
        assert_eq!(retire_node(&files, "laptop").unwrap(), Some(bo.handle));
        assert!(issue(&files, &old, "node", None).is_err());
        let notice = files.load_mesh().unwrap().unwrap().notice().unwrap();
        assert!(notice.revoked.contains(&key_fingerprint(&old.ed_public)));
        let new = NodeIdentity::create("laptop").join_request();
        assert!(issue(&files, &new, "node", None).is_ok());
    }
}
