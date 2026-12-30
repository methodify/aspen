//! When this node was last in contact with the others that hold a project
//! (w-6204). A project's record comes only over a link with a node that
//! holds it, so while no other person's machine and no project home can be
//! reached, this copy may be behind and nothing else says so.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::node::NodeInner;
use crate::store::Board;

/// How often the time of a link that stays up is written, so a node that
/// stops without closing its links is wrong by no more than this.
const EVERY: f64 = 300.0;

fn file(inner: &NodeInner) -> Option<PathBuf> {
    Some(inner.data_dir.as_ref()?.join("contact.json"))
}

/// Peer → when it was last linked.
fn read(inner: &NodeInner) -> HashMap<String, f64> {
    file(inner)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Write that `peers` were linked at `now`.
fn linked(inner: &NodeInner, peers: impl IntoIterator<Item = String>, now: f64) {
    static WRITING: Mutex<()> = Mutex::new(());
    let Some(path) = file(inner) else { return };
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = read(inner);
    all.extend(peers.into_iter().map(|p| (p, now)));
    let wrote = serde_json::to_vec(&all)
        .map_err(anyhow::Error::from)
        .and_then(|b| aspen_core::wholefile::write(&path, b).map_err(Into::into));
    if let Err(e) = wrote {
        tracing::warn!(error = %format!("{e:#}"), "couldn't write when other nodes were last linked");
    }
}

/// A link to `peer` closed.
pub fn closed(inner: &NodeInner, peer: &str) {
    linked(inner, [peer.to_owned()], crate::store::now_epoch());
}

/// On the node's 15-second tick: write the links that are up, when they
/// changed or [`EVERY`] passed.
pub fn tick(inner: &NodeInner, last: &mut (BTreeSet<String>, f64)) {
    let Some(mesh) = inner.mesh() else { return };
    let up: BTreeSet<String> = mesh.up_nodes().into_iter().collect();
    let now = crate::store::now_epoch();
    if up != last.0 || now >= last.1 + EVERY {
        if !up.is_empty() {
            linked(inner, up.iter().cloned(), now);
        }
        *last = (up, now);
    }
}

/// Whose machines hold project `b` besides `me`'s, when none of them can be
/// reached: their people, whether a project home is one of them, and when
/// one was last linked (null: not known). None while one is linked, or when
/// there is none.
pub fn from_others(inner: &Arc<NodeInner>, b: &Board, me: Option<&str>) -> Option<Value> {
    let mesh = inner.mesh()?;
    let facts = crate::holders::Projects::load(inner);
    let mesh_of = crate::boards::mesh_of(inner, b);
    let (mut people, mut home, mut nodes) = (BTreeSet::new(), false, vec![]);
    for p in mesh.peers() {
        let node = p.cert.node.clone();
        let who = crate::holders::Peer::load(inner, &node);
        let Some(h) = who.in_mesh(&mesh_of) else {
            continue;
        };
        if mesh.is_console(&node)
            || (!h.service && h.person.as_deref() == me)
            || !facts.peer_holds(inner, &b.id, &who)
        {
            continue;
        }
        if mesh.link_up(&node) {
            return None;
        }
        home |= h.service;
        if let Some(p) = mesh.person_of(&node).filter(|_| !h.service) {
            people.insert(p.name);
        }
        nodes.push(node);
    }
    if nodes.is_empty() {
        return None;
    }
    let seen = read(inner);
    let since = nodes
        .iter()
        .filter_map(|n| seen.get(n).copied())
        .reduce(f64::max);
    Some(json!({ "who": people, "home": home, "since": since }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_copy_no_other_holder_can_reach_says_whose_and_since_when() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::asking::tests::rig_as(t.path(), "contributor");
        let n = &node.inner;
        let b = n.store.boards(false).unwrap().remove(0);
        // Bo's and Cy's machines hold it; Di isn't on the project.
        let a = from_others(n, &b, Some("ana")).unwrap();
        assert_eq!(
            a,
            json!({ "who": ["BO", "CY"], "home": false, "since": null })
        );
        linked(n, ["pc".to_owned(), "far".to_owned()], 200.0);
        linked(n, ["lap".to_owned()], 100.0);
        let a = from_others(n, &b, Some("ana")).unwrap();
        assert_eq!(a["since"], 200.0, "the last one, and not Di's");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mesh = n.mesh().unwrap();
        mesh.links.lock().unwrap().insert("lap".into(), tx);
        assert!(from_others(n, &b, Some("ana")).is_none());
        // The tick writes it without waiting for the link to close.
        let mut last = Default::default();
        tick(n, &mut last);
        assert!(read(n)["lap"] > 200.0);
    }
}
