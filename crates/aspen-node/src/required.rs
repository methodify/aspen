//! The patterns that an organization requires of its projects (w-f028). A
//! controller signs one list (`aspen_wire::required`); docs/LIBRARIES.md has
//! the rules. A node enforces nothing:
//!
//! - A project that the list covers says so in its Brief, with a way to
//!   start using the pattern, or to say why not.
//! - The library's stewards read how many of the covered projects use it.
//!   The names go to an administrator's console on a machine of the
//!   organization's, and to whoever may read the project.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use aspen_wire::identity::Signed;
use aspen_wire::required::{Entry, Required};

use crate::authz::Cap;
use crate::catalog::{Catalogs, Says};
use crate::library::{self, Row, Use, WhyNot};
use crate::mesh::now_secs;
use crate::node::NodeInner;
use crate::store::Board;

// --------------------------------------------------------------- what is held

/// An organization's list, verified when it was kept.
#[derive(Debug, Serialize, Deserialize)]
struct Kept {
    /// The organization's root key then, as for its catalogs.
    #[serde(with = "aspen_wire::b64")]
    root: Vec<u8>,
    doc: Signed,
}

fn path(dir: &Path, org: &str) -> PathBuf {
    dir.join("required")
        .join(format!("{}.json", org.replace(['/', '\\'], "_")))
}

fn read(dir: &Path, org: &str, root: &[u8]) -> Option<Required> {
    let text = std::fs::read_to_string(path(dir, org)).ok()?;
    match serde_json::from_str::<Kept>(&text) {
        Ok(k) if k.root == root => k.doc.peek(),
        Ok(_) => None,
        Err(e) => {
            tracing::warn!(mesh = %org, error = %e, "couldn't read the organization's required patterns");
            None
        }
    }
}

/// Keep `doc` when it verifies and is newer than the one held. Returns
/// whether it was.
pub fn take(dir: &Path, org: &str, root: &[u8], issuers: &[Signed], doc: &Signed) -> Result<bool> {
    let r = Required::open(doc, org, root, issuers, now_secs())?;
    let _one = crate::mesh::files_lock();
    if read(dir, org, root).is_some_and(|h| h.serial >= r.serial) {
        return Ok(false);
    }
    for e in r.required.iter().filter(|e| !e.sound()) {
        tracing::warn!(mesh = %org, library = %e.collection, name = %e.name, "a required pattern that names no projects, or names them twice over, covers none");
    }
    let k = Kept {
        root: root.to_owned(),
        doc: doc.clone(),
    };
    std::fs::create_dir_all(dir.join("required"))?;
    aspen_core::wholefile::write(&path(dir, org), serde_json::to_string_pretty(&k)?)?;
    Ok(true)
}

/// Leaving an organization ends its requirements here.
pub fn forget(dir: &Path, org: &str) {
    let _ = std::fs::remove_file(path(dir, org));
}

/// A list that arrived with a report's answer or over a relay.
pub fn take_in(inner: &Arc<NodeInner>, org: &str, doc: &Signed) {
    let (Some(mesh), Some(dir)) = (inner.mesh(), inner.data_dir.as_deref()) else {
        return;
    };
    let configs = mesh.configs();
    let Some(cfg) = configs
        .iter()
        .find(|c| c.mesh == org && c.controller.is_some())
    else {
        return;
    };
    match take(dir, org, &cfg.root_public, &cfg.issuers, doc) {
        Ok(true) => {
            tracing::info!(mesh = %org, "took a newer list of the organization's required patterns")
        }
        Ok(false) => {}
        Err(e) => {
            tracing::warn!(mesh = %org, error = %format!("{e:#}"), "ignoring the organization's required patterns: they don't verify")
        }
    }
}

/// An organization that this node is in, and what it requires.
struct Org {
    id: String,
    name: String,
    entries: Vec<Entry>,
}

fn orgs(inner: &NodeInner) -> Vec<Org> {
    let (Some(mesh), Some(dir)) = (inner.mesh(), inner.data_dir.as_deref()) else {
        return vec![];
    };
    mesh.configs()
        .into_iter()
        .filter_map(|c| {
            let ctl = c.controller?;
            let mut entries = read(dir, &c.mesh, &c.root_public)?.required;
            entries.retain(Entry::sound);
            Some(Org {
                name: if ctl.name.is_empty() {
                    c.mesh.clone()
                } else {
                    ctl.name
                },
                id: c.mesh,
                entries,
            })
        })
        .collect()
}

// ---------------------------------------------------------------- one project

/// Whether a requirement can be about this record at all.
fn countable(b: &Board) -> bool {
    let archived = b.status.as_ref().and_then(|s| s.as_str()) == Some("archived");
    !b.deleted && b.query.is_none() && !archived && !library::is_library(b)
}

/// Whether `b`'s organization requires pattern `name` of library `lib` of
/// it.
pub fn covers(inner: &NodeInner, b: &Board, lib: &str, name: &str) -> bool {
    let org = crate::boards::mesh_of(inner, b);
    countable(b)
        && orgs(inner).iter().any(|o| {
            o.id == org
                && o.entries
                    .iter()
                    .any(|e| e.collection == lib && e.name == name && e.covers(&b.id))
        })
}

/// What the organization requires of a project, for its Brief. `rows` are
/// the project's own.
pub fn of_project(inner: &Arc<NodeInner>, b: &Board, rows: &[Row]) -> Vec<Value> {
    if !countable(b) {
        return vec![];
    }
    let org = crate::boards::mesh_of(inner, b);
    let Some(o) = orgs(inner).into_iter().find(|o| o.id == org) else {
        return vec![];
    };
    let c = Catalogs::load(inner);
    o.entries
        .iter()
        .filter(|e| e.covers(&b.id))
        .map(|e| {
            // Nothing from a library that the caller may not read.
            let held = crate::authz::may_read_project(inner, &e.collection);
            let lib = library::board(inner, &e.collection).ok().filter(|_| held);
            let v = lib
                .as_ref()
                .and_then(|_| library::newest_for_use(inner, &e.collection, &e.name));
            let (u, a) = theirs(rows, e);
            // Everyone knows a collection's name and versions.
            let known = lib.map(|l| l.name);
            let known = known.or_else(|| c.collection(&org, &e.collection).map(str::to_owned));
            let version = v.as_ref().map(|v| v.version);
            let version = version.or_else(|| c.in_collection(&org, &e.collection, &e.name));
            json!({
                "org_name": o.name, "library": e.collection, "library_name": known,
                "name": e.name, "since": e.since,
                "title": v.as_ref().map(|v| &v.title), "description": v.as_ref().map(|v| &v.description),
                "version": version,
                "using": u.is_some(),
                "answer": a.map(|a| json!({ "note": a.note, "at": a.edited, "by": a.edited_by })),
            })
        })
        .collect()
}

fn theirs<'a>(rows: &'a [Row], e: &Entry) -> (Option<&'a Use>, Option<&'a WhyNot>) {
    let u = rows.iter().find_map(|r| match r {
        Row::Use(u) if !u.removed && u.library == e.collection && u.name == e.name => Some(u),
        _ => None,
    });
    let a = rows.iter().find_map(|r| match r {
        Row::WhyNot(a) if !a.removed && a.library == e.collection && a.name == e.name => Some(a),
        _ => None,
    });
    (u, a)
}

// --------------------------------------------------------------- every project

/// How a covered project stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stand {
    /// It uses a version that the organization lists.
    Uses,
    /// It said why it doesn't.
    Not,
    /// Neither. A project whose version was withdrawn is here too.
    Open,
}

fn stand(u: Option<&Use>, a: Option<&WhyNot>, listed: impl Fn(&Use) -> bool) -> Stand {
    match (u, a) {
        (Some(u), _) if listed(u) => Stand::Uses,
        (None, Some(_)) => Stand::Not,
        _ => Stand::Open,
    }
}

/// What each organization requires, and how the projects this node holds
/// stand: for whoever may publish in the pattern's library, and for an
/// administrator's console. A project home holds every project, so its
/// counts are whole.
pub fn overview(inner: &Arc<NodeInner>) -> Vec<Value> {
    let orgs = orgs(inner);
    if orgs.iter().all(|o| o.entries.is_empty()) {
        return vec![];
    }
    let boards = inner.store.boards(true).unwrap_or_default();
    let mut rows: std::collections::HashMap<String, Vec<Row>> = Default::default();
    for r in inner.store.standard_rows(None).unwrap_or_default() {
        if matches!(r, Row::Use(_) | Row::WhyNot(_)) {
            rows.entry(r.project().to_owned()).or_default().push(r);
        }
    }
    let c = Catalogs::load(inner);
    let mut out = vec![];
    for o in &orgs {
        let admin = crate::authz::org_administrator(inner, &o.id);
        for e in &o.entries {
            if !admin && library::may(inner, &e.collection, Cap::ProjectAdmin).is_err() {
                continue;
            }
            let listed = |u: &Use| {
                matches!(
                    c.says(&o.id, &u.library, &u.name, u.version, &u.hash),
                    None | Some(Says::Listed)
                )
            };
            let mut n = std::collections::BTreeMap::from([("uses", 0), ("not", 0), ("open", 0)]);
            let mut named = vec![];
            for b in &boards {
                if !countable(b) || !e.covers(&b.id) || crate::boards::mesh_of(inner, b) != o.id {
                    continue;
                }
                let (u, a) = theirs(rows.get(&b.id).map_or(&[], Vec::as_slice), e);
                let s = stand(u, a, listed);
                *n.entry(match s {
                    Stand::Uses => "uses",
                    Stand::Not => "not",
                    Stand::Open => "open",
                })
                .or_default() += 1;
                if admin || crate::authz::may_read_project(inner, &b.id) {
                    // The words of an answer or a review stay in the project.
                    named.push(json!({
                        "id": b.id, "name": b.name, "stand": s, "version": u.map(|u| u.version),
                        "reviewed": u.and_then(|u| u.reviewed.as_ref()).map(|r| json!({ "version": r.version, "word": r.word })),
                    }));
                }
            }
            let away = e.projects.iter().flatten();
            let away = away
                .filter(|id| !boards.iter().any(|b| b.id == **id))
                .count();
            let lib = library::board(inner, &e.collection).ok().map(|l| l.name);
            let lib = lib.or_else(|| c.collection(&o.id, &e.collection).map(str::to_owned));
            let v = library::newest_for_use(inner, &e.collection, &e.name);
            out.push(json!({
                "org": o.id, "org_name": o.name, "library": e.collection, "library_name": lib,
                "name": e.name, "title": v.map(|v| v.title), "all": e.all, "since": e.since,
                "count": n, "away": away, "projects": named,
            }));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::identity::{Issuer, IssuerStatement, MeshRoot, NodeIdentity};

    #[test]
    fn a_project_uses_it_said_why_not_or_hasnt_answered() {
        let by = json!({ "person": "p", "name": "P", "node": "n" });
        let u: Use = serde_json::from_value(json!({
            "project": "p1", "library": "lib", "library_name": "L", "name": "a", "version": 1, "hash": "h",
            "title": "", "description": "", "files": [], "at": 1.0, "by": by, "edited": 1.0, "edited_by": by,
        }))
        .unwrap();
        let a: WhyNot = serde_json::from_value(json!({
            "project": "p1", "library": "lib", "name": "a", "note": "no web", "edited": 1.0, "edited_by": by,
        }))
        .unwrap();
        assert_eq!(stand(Some(&u), None, |_| true), Stand::Uses);
        // Its version was withdrawn: agents don't get it.
        assert_eq!(stand(Some(&u), None, |_| false), Stand::Open);
        assert_eq!(stand(None, Some(&a), |_| true), Stand::Not);
        assert_eq!(stand(None, None, |_| true), Stand::Open);
    }

    #[test]
    fn the_newest_list_is_kept_and_another_roots_isnt_read() {
        let t = tempfile::tempdir().unwrap();
        let root = MeshRoot::create("contoso");
        // Any new ed25519 key: a node's identity has one.
        let id = NodeIdentity::create("issuer");
        let secret: [u8; 32] = id.ed_secret.clone().try_into().unwrap();
        let st = IssuerStatement::ed25519(&id.ed_public, &["catalog"], 0, u64::MAX / 2).unwrap();
        let k = Issuer::new(&secret, &st.id, "contoso", &root.root_public).unwrap();
        let st = vec![root.vouch(&st).unwrap()];
        let list = |serial, names: &[&str]| {
            k.sign_required(&Required {
                v: 1,
                org: "contoso".into(),
                serial,
                issued_at: 1,
                required: names
                    .iter()
                    .map(|n| Entry {
                        collection: "lib".into(),
                        name: n.to_string(),
                        all: true,
                        projects: None,
                        since: 1,
                    })
                    .collect(),
            })
            .unwrap()
        };
        let (d, pk) = (t.path(), &root.root_public[..]);
        assert!(take(d, "contoso", pk, &st, &list(2, &["a", "b"])).unwrap());
        assert!(!take(d, "contoso", pk, &st, &list(1, &["c"])).unwrap());
        assert_eq!(read(d, "contoso", pk).unwrap().required.len(), 2);
        assert!(read(d, "contoso", b"another root").is_none());
        // Signed by a key nobody vouches for.
        assert!(take(d, "contoso", pk, &[], &list(9, &["a"])).is_err());
        // An empty list takes every requirement away.
        assert!(take(d, "contoso", pk, &st, &list(3, &[])).unwrap());
        assert!(read(d, "contoso", pk).unwrap().required.is_empty());
        forget(d, "contoso");
        assert!(read(d, "contoso", pk).is_none());
    }
}
