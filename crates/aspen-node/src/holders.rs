//! Who holds a project (Proposal 2026-12-J §4.2, §4.5): the nodes that
//! keep a copy of it. A node works this out from the project's role list
//! and the peers' certificates, never from a peer's word.
//!
//! A project's holders are the nodes whose person is on its role list (in
//! any role), the `service` nodes the list names, and, with no list, the
//! nodes of the person who made it. The mesh's owner is owner of every
//! project, so their nodes hold every project; a mesh before people (no
//! person on a certificate) holds every project on every node, as before.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use aspen_wire::identity::RoleList;

use crate::node::NodeInner;

/// A node a holder test is about, as its certificate names it.
#[derive(Debug, Clone, Default)]
pub struct Holder {
    pub node: String,
    /// The person the certificate names (version 2), else none.
    pub person: Option<String>,
    /// The person is the mesh's owner.
    pub mesh_owner: bool,
    /// A `service` certificate: it holds only what a list names.
    pub service: bool,
}

/// Whether `who` holds a project with role list `list` (None: no list
/// yet) made by `creator`.
pub fn holds(list: Option<&RoleList>, creator: Option<&str>, who: &Holder) -> bool {
    if list.is_some_and(|l| l.names_service(&who.node)) {
        return true;
    }
    if who.service {
        return false;
    }
    let Some(p) = who.person.as_deref() else {
        return true;
    };
    if who.mesh_owner {
        return true;
    }
    match list {
        Some(l) => l.role_of(p).is_some(),
        None => creator == Some(p),
    }
}

/// Whether `who` holds a dynamic board made by `creator`: only its
/// creator's nodes (one from before J3, the mesh owner's).
pub fn holds_view(creator: Option<&str>, who: &Holder) -> bool {
    match (who.person.as_deref(), creator) {
        (None, _) => !who.service,
        (Some(p), Some(c)) => p == c,
        (Some(_), None) => who.mesh_owner,
    }
}

/// A peer, by its certificate.
pub fn peer(inner: &NodeInner, peer: &str) -> Holder {
    let Some(mesh) = inner.mesh() else {
        return Holder {
            node: peer.to_owned(),
            ..Default::default()
        };
    };
    Holder {
        node: peer.to_owned(),
        person: mesh.person_of(peer).map(|p| p.id),
        mesh_owner: mesh.mesh_owner_peer(peer),
        service: mesh.peer_cert(peer).is_some_and(|c| c.kind() == "service"),
    }
}

/// A peer in each mesh that it shares with this node. Whose machine it is,
/// and whether it's the mesh's owner's, can differ from one to the next, so
/// a project asks in its own mesh.
pub struct Peer {
    node: String,
    by_mesh: HashMap<String, Holder>,
    /// Who the peer is where it has no certificate: a console, which this
    /// node serves its own projects of every mesh, and anyone while this
    /// node is in no mesh. Another node is nobody there.
    elsewhere: Option<Holder>,
}

impl Peer {
    pub fn load(inner: &NodeInner, node: &str) -> Peer {
        let mesh = inner.mesh();
        let by_mesh = mesh
            .iter()
            .flat_map(|m| m.mesh_names())
            .filter_map(|m| Some((m.clone(), peer_in(inner, node, &m)?)))
            .collect();
        let elsewhere = mesh.is_none_or(|m| m.is_console(node));
        Peer {
            node: node.to_owned(),
            by_mesh,
            elsewhere: elsewhere.then(|| peer(inner, node)),
        }
    }

    pub fn in_mesh(&self, mesh: &str) -> Option<&Holder> {
        self.by_mesh.get(mesh).or(self.elsewhere.as_ref())
    }
}

/// A peer, by its certificate in mesh `mesh`. None when it isn't in it.
pub fn peer_in(inner: &NodeInner, peer: &str, mesh: &str) -> Option<Holder> {
    let st = inner.mesh()?;
    let node = peer.to_owned();
    let Some(cert) = st.peer_cert_in(peer, mesh) else {
        return st.only_linked_in(peer, mesh).then(|| Holder {
            node,
            ..Default::default()
        });
    };
    let body = cert.body();
    let person = body.as_ref().and_then(|b| b.person.clone()).map(|p| p.id);
    Some(Holder {
        node,
        mesh_owner: person.is_some() && person == body.and_then(|b| b.owner),
        person,
        service: cert.kind() == "service",
    })
}

/// This node, by its certificate in mesh `mesh_name`.
pub fn me(inner: &NodeInner, mesh_name: &str) -> Holder {
    let node = inner.node_name();
    let Some(body) = inner
        .mesh()
        .and_then(|m| m.cert_for(mesh_name))
        .and_then(|c| c.body())
    else {
        return Holder {
            node,
            ..Default::default()
        };
    };
    let person = body.person.map(|p| p.id);
    Holder {
        node,
        mesh_owner: person.is_some() && person == body.owner,
        person,
        service: body.kind == "service",
    }
}

/// Whether this node is an organization's project home: its certificate
/// in some mesh is of kind `service`. A home has no person, so it runs no
/// agents (aspen-grove HOME_AND_WORKSPACES.md, "The project home").
pub fn is_home(inner: &NodeInner) -> bool {
    inner
        .mesh()
        .is_some_and(|m| m.configs().iter().any(|c| me(inner, &c.mesh).service))
}

/// Whether its organization archived the project: the role list says so, and
/// gives everyone the role that reads. A machine that wrote to its record
/// would be alone with the change.
pub fn org_archived(inner: &NodeInner, project: &str) -> bool {
    inner
        .mesh()
        .and_then(|m| m.role_list(project))
        .is_some_and(|l| l.settings.other.get("archived") == Some(&serde_json::json!(true)))
}

/// What a holder test needs about one project.
#[derive(Debug, Clone)]
pub struct Facts {
    /// A dynamic board (a fleet query): a desk with no project, its
    /// creator's only (Proposal J §4.4).
    pub query: bool,
    pub mesh: String,
    pub name: String,
    pub creator: Option<String>,
    pub list: Option<RoleList>,
}

/// Every project this node knows of, with its mesh, creator, and role
/// list: loaded once for a roster or a sync pass.
pub struct Projects {
    pub by_id: HashMap<String, Facts>,
    primary: String,
    mine: HashMap<String, Holder>,
}

impl Projects {
    pub fn load(inner: &NodeInner) -> Projects {
        let mesh = inner.mesh();
        let primary = mesh.as_ref().map(|m| m.mesh_name()).unwrap_or_default();
        let mut by_id = HashMap::new();
        for b in inner.store.board_facts().unwrap_or_default() {
            let m = b.mesh.clone().unwrap_or_else(|| primary.clone());
            // A list counts only when it names the project's mesh (§4.1).
            let list = mesh
                .as_ref()
                .and_then(|ms| ms.role_list(&b.id))
                .filter(|l| l.org == m);
            by_id.insert(
                b.id.clone(),
                Facts {
                    query: b.query,
                    mesh: m,
                    name: b.name.clone(),
                    creator: b.creator.clone(),
                    list,
                },
            );
        }
        let mut mine = HashMap::new();
        if let Some(ms) = &mesh {
            for n in ms.mesh_names() {
                mine.insert(n.clone(), me(inner, &n));
            }
        }
        Projects {
            by_id,
            primary,
            mine,
        }
    }

    /// The facts of project `id`; one this node has no record of (only
    /// its work or files, or nothing) is the primary mesh's, with the
    /// list held for it.
    fn facts(&self, inner: &NodeInner, id: &str) -> Facts {
        self.facts_in(inner, id, &self.primary)
    }

    /// [`Projects::facts`], with the mesh to take for a project this node
    /// has no record of.
    fn facts_in(&self, inner: &NodeInner, id: &str, mesh: &str) -> Facts {
        self.by_id.get(id).cloned().unwrap_or_else(|| Facts {
            query: false,
            mesh: mesh.to_owned(),
            name: String::new(),
            creator: None,
            list: inner
                .mesh()
                .and_then(|m| m.role_list(id))
                .filter(|l| l.org == mesh),
        })
    }

    /// The mesh of a project this node has a record of.
    pub fn mesh_of(&self, id: &str) -> Option<&str> {
        self.by_id.get(id).map(|f| f.mesh.as_str())
    }

    /// The desk key of a peer's person on project `id`.
    pub fn key_of(&self, id: &str, who: &Peer) -> Option<String> {
        who.in_mesh(self.mesh_of(id).unwrap_or(&self.primary))
            .map(crate::boards::holder_key)
    }

    /// Whether peer `who` holds project `id`, by who it is in the project's
    /// mesh. A list names a service by its node.
    pub fn peer_holds(&self, inner: &NodeInner, id: &str, who: &Peer) -> bool {
        self.peer_offers(inner, id, who, &self.primary)
    }

    /// [`Projects::peer_holds`], for a project offered on a link of
    /// `link_mesh`: a new one, with no record here yet, is that mesh's.
    pub fn peer_offers(&self, inner: &NodeInner, id: &str, who: &Peer, link_mesh: &str) -> bool {
        let f = self.facts_in(inner, id, link_mesh);
        let Some(who) = who.in_mesh(&f.mesh) else {
            tracing::trace!(peer = %who.node, project = id, mesh = %f.mesh, "not in the project's mesh");
            return false;
        };
        if f.query {
            return holds_view(f.creator.as_deref(), who);
        }
        holds(f.list.as_ref(), f.creator.as_deref(), who)
    }

    /// Whether project `id`'s list names node `node` in `service`.
    pub fn serves(&self, inner: &NodeInner, id: &str, node: &str) -> bool {
        self.facts(inner, id)
            .list
            .is_some_and(|l| l.names_service(node))
    }

    /// Whether this node holds project `id`. With no record here and no
    /// list, a project made by someone else can't be told apart from one
    /// of this person's, so it counts as held: what arrives is still
    /// checked against the record's creator once it's here.
    pub fn i_hold(&self, inner: &NodeInner, id: &str) -> bool {
        let f = self.facts(inner, id);
        let Some(me) = self.mine.get(&f.mesh) else {
            return true;
        };
        if f.list.is_none() && !self.by_id.contains_key(id) {
            return true;
        }
        if f.query {
            return holds_view(f.creator.as_deref(), me);
        }
        holds(f.list.as_ref(), f.creator.as_deref(), me)
    }
}

/// Whether this node holds project `id`.
pub fn i_hold(inner: &NodeInner, id: &str) -> bool {
    Projects::load(inner).i_hold(inner, id)
}

/// Whether peer `node` holds project `id`.
pub fn peer_holds(inner: &NodeInner, node: &str, id: &str) -> bool {
    Projects::load(inner).peer_holds(inner, id, &Peer::load(inner, node))
}

/// The projects each agent of this node is on, by agent name.
pub fn agent_projects(inner: &Arc<NodeInner>) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for b in inner.store.boards(false).unwrap_or_default() {
        for a in crate::topology::board_panes(inner, &b) {
            out.entry(a).or_default().push(b.id.clone());
        }
    }
    out
}

/// The projects a peer's last roster listed (its project map), so a list
/// that removes it still reaches it (§4.2).
fn last_maps() -> &'static std::sync::Mutex<HashMap<String, HashSet<String>>> {
    static M: std::sync::OnceLock<std::sync::Mutex<HashMap<String, HashSet<String>>>> =
        std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

/// Record the projects a peer's roster listed.
pub fn note_peer_map(peer: &str, ids: impl IntoIterator<Item = String>) {
    last_maps()
        .lock()
        .unwrap()
        .insert(peer.to_owned(), ids.into_iter().collect());
}

/// Whether a peer's last roster listed project `id`.
pub fn peer_had(peer: &str, id: &str) -> bool {
    last_maps()
        .lock()
        .unwrap()
        .get(peer)
        .is_some_and(|s| s.contains(id))
}

/// What a removed node does with its copy: the list's `on_removal`, else
/// `delete` in an organization (a mesh with a controller) and `hide` on
/// a personal mesh (§8).
pub fn on_removal(inner: &NodeInner, list: &RoleList) -> String {
    if let Some(m) = list
        .settings
        .on_removal
        .as_deref()
        .filter(|m| *m == "hide" || *m == "delete")
    {
        return m.to_owned();
    }
    default_removal(inner, &list.org)
}

/// The default for a mesh: `delete` in an organization (a membership with
/// a controller), `hide` on a personal mesh (§8).
fn default_removal(inner: &NodeInner, mesh: &str) -> String {
    let org = inner.mesh().is_some_and(|ms| {
        ms.configs()
            .iter()
            .any(|c| c.mesh == mesh && c.controller.is_some())
    });
    if org { "delete" } else { "hide" }.to_owned()
}

/// Apply every removal the held role lists say (§4.5): for each project
/// here whose list no longer names this node, sync has already stopped
/// (the holder tests); the copy is hidden or deleted and the owner told.
/// A hidden project whose list names this node again comes back. Returns
/// how many projects changed.
/// Make a record for each project an organization's role list names this
/// node in (its person in any role, or this node as `service`) that this
/// node has no record of. In an organization no machine speaks for the
/// mesh's owner, so a record new to a node can't come from a peer's
/// roster; the signed list is what says the project exists. Returns how
/// many it made.
pub fn adopt_listed(inner: &Arc<NodeInner>) -> usize {
    let Some(mesh) = inner.mesh() else {
        return 0;
    };
    let now = crate::mesh::now_secs();
    let mut n = 0;
    for cfg in mesh.configs() {
        if cfg.controller.is_none() {
            continue;
        }
        let who = me(inner, &cfg.mesh);
        for s in cfg.roles.values() {
            let Some(list) = s.peek::<RoleList>() else {
                continue;
            };
            if list.org != cfg.mesh || now > list.not_after || !holds(Some(&list), None, &who) {
                continue;
            }
            if crate::boards::find(inner, &list.project).is_some_and(|b| !b.deleted) {
                continue;
            }
            let said = |k: &str| {
                let v = list.settings.other.get(k)?.as_str()?.trim();
                (!v.is_empty()).then(|| v.to_owned())
            };
            let name = said("name").unwrap_or_else(|| list.project.clone());
            // `library`, or nothing: an ordinary project.
            let kind = said("kind").filter(|k| k == crate::library::KIND);
            let b = crate::boards::listed_board(&list.project, &name, &cfg.mesh, kind.as_deref());
            match crate::boards::upsert_and_notify(inner, &b) {
                // Held as deleted, by someone who may: it stays so.
                Ok(false) => {}
                Ok(true) => {
                    tracing::info!(project = %list.project, name = %name, mesh = %cfg.mesh, "on a project of the organization's: made its record from the role list");
                    n += 1;
                }
                Err(e) => {
                    tracing::warn!(project = %list.project, error = %e, "couldn't make a project's record from its role list")
                }
            }
        }
    }
    n
}

pub fn apply_removals(inner: &Arc<NodeInner>) -> usize {
    let adopted = adopt_listed(inner);
    let t = Projects::load(inner);
    let removed: HashMap<String, crate::store::RemovedProject> = inner
        .store
        .removed_projects()
        .unwrap_or_default()
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect();
    let mut n = 0;
    for (id, f) in &t.by_id {
        let held = t.i_hold(inner, id);
        let Some(list) = f.list.as_ref() else {
            // No list: only its creator's nodes hold it. A copy that came
            // here before J3, when every node got every project, goes
            // now: a project by its mesh's default, an owner's dynamic
            // board (a view, no project data) quietly.
            if !held && !removed.contains_key(id) {
                n += remove_unlisted(inner, id, f);
            }
            continue;
        };
        match (held, removed.get(id)) {
            (false, None) => {
                let mode = on_removal(inner, list);
                match inner.store.remove_project(id, &f.name, &f.mesh, &mode) {
                    Ok(shas) => {
                        let blobs = crate::projfiles::drop_unused_blobs(inner, &shas);
                        tracing::info!(project = %id, name = %f.name, mode, blobs, "removed from a project");
                        let node = inner.node_name();
                        let what = if mode == "delete" {
                            format!("{node} deleted its copy.")
                        } else {
                            format!("{node} keeps its copy, read-only, under Removed projects.")
                        };
                        let body = format!(
                            "You're no longer on {}. It stopped syncing to {node}, and its agents on {node} are off the project. {what} Deleting a copy is a courtesy, not a protection: what was on {node}, checkouts included, may still be on it.",
                            f.name
                        );
                        crate::notify::raise(
                            inner,
                            "",
                            "project_removed",
                            &format!("Removed from {}", f.name),
                            Some(&body),
                            Some("/projects/removed"),
                        );
                        n += 1;
                    }
                    Err(e) => {
                        tracing::warn!(project = %id, error = %e, "couldn't apply a removal")
                    }
                }
            }
            (true, Some(r)) if inner.store.forget_removal(id).is_ok() => {
                tracing::info!(project = %id, mode = %r.mode, "on a project again");
                n += 1;
            }
            _ => {}
        }
    }
    // A deleted copy has no record left, so its removal is undone only
    // when a list names this node again.
    for (id, r) in &removed {
        if r.mode == "delete" && !t.by_id.contains_key(id) {
            let back = inner
                .mesh()
                .and_then(|m| m.role_list(id))
                .filter(|l| l.org == r.mesh)
                .is_some_and(|l| holds(Some(&l), None, &me(inner, &r.mesh)));
            if back && inner.store.forget_removal(id).is_ok() {
                n += 1;
            }
        }
    }
    prune_desks(inner, &t);
    if n > 0 || adopted > 0 {
        crate::federation::broadcast_roster(inner);
    }
    n + adopted
}

/// Remove a copy of a project with no role list that this node doesn't
/// hold (see [`apply_removals`]). Returns 1 when it went.
fn remove_unlisted(inner: &Arc<NodeInner>, id: &str, f: &Facts) -> usize {
    let mode = if f.query {
        "delete".to_owned()
    } else {
        default_removal(inner, &f.mesh)
    };
    let shas = match inner.store.remove_project(id, &f.name, &f.mesh, &mode) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(project = %id, error = %e, "couldn't remove a copy of another person's project");
            return 0;
        }
    };
    let blobs = crate::projfiles::drop_unused_blobs(inner, &shas);
    tracing::info!(project = %id, name = %f.name, mode, blobs, "removed a copy of another person's project");
    if !f.query {
        let node = inner.node_name();
        let what = if mode == "delete" {
            format!("{node} deleted its copy.")
        } else {
            format!("{node} keeps its copy, read-only, under Removed projects.")
        };
        let body = format!(
            "{} isn't one of your projects: it reached {node} before projects synced only to their members, and it no longer syncs here. {what}",
            f.name
        );
        crate::notify::raise(
            inner,
            "",
            "project_removed",
            &format!("{} no longer syncs here", f.name),
            Some(&body),
            Some("/projects/removed"),
        );
    }
    1
}

/// Whether a node keeps the desk of person `desk` on a project: its own
/// person's (`mine`), or any when it's the project's `service` holder
/// (Proposal J §4.4).
pub fn keeps_desk(desk: &str, mine: &str, serves: bool) -> bool {
    desk == mine || serves
}

/// Drop the desks this node shouldn't keep: another person's, unless it
/// is the project's `service` holder. Left by the J4 migration (which
/// gave every node an `owner` desk) and by a node that stopped being a
/// project's home. Returns how many went.
pub fn prune_desks(inner: &NodeInner, t: &Projects) -> usize {
    let primary = inner.mesh().map(|m| m.mesh_name()).unwrap_or_default();
    let me_node = inner.node_name();
    let own = crate::boards::desk_key(inner, None);
    let mut n = 0;
    for (project, person, _) in inner.store.desks() {
        let mesh = t
            .by_id
            .get(&project)
            .map(|f| f.mesh.clone())
            .unwrap_or_else(|| primary.clone());
        // This node keeps its own person's desk under their key in the
        // primary mesh, whichever mesh the project is in.
        let mine = crate::boards::holder_key(&me(inner, &mesh));
        if !keeps_desk(&person, &mine, t.serves(inner, &project, &me_node))
            && person != own
            && inner.store.delete_desk(&project, &person).is_ok()
        {
            n += 1;
        }
    }
    if n > 0 {
        tracing::info!(n, "dropped desks of other people");
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::identity::{RoleMember, ServiceEntry};

    fn list(members: &[&str], service: &[&str]) -> RoleList {
        RoleList {
            v: 1,
            org: "home".into(),
            project: "p".into(),
            serial: 1,
            issued_at: 0,
            not_after: u64::MAX,
            roles: aspen_wire::identity::starting_roles(),
            members: members
                .iter()
                .map(|p| RoleMember {
                    person: (*p).into(),
                    name: String::new(),
                    role: "observer".into(),
                    via: None,
                })
                .collect(),
            service: service
                .iter()
                .map(|n| ServiceEntry {
                    name: (*n).into(),
                    service: "project-home".into(),
                })
                .collect(),
            settings: Default::default(),
        }
    }

    fn who(person: Option<&str>, owner: bool, service: bool, node: &str) -> Holder {
        Holder {
            node: node.into(),
            person: person.map(Into::into),
            mesh_owner: owner,
            service,
        }
    }

    #[test]
    fn a_node_keeps_its_own_persons_desk_and_a_home_keeps_all() {
        assert!(keeps_desk("ana", "ana", false));
        assert!(!keeps_desk("owner", "ana", false));
        assert!(!keeps_desk("ana", "owner", false));
        assert!(keeps_desk("ana", "owner", true));
    }

    #[test]
    fn holders_come_from_the_list_the_creator_and_the_owner() {
        let l = list(&["ana"], &["home1"]);
        // On the list, in any role.
        assert!(holds(Some(&l), None, &who(Some("ana"), false, false, "a1")));
        assert!(!holds(Some(&l), None, &who(Some("bo"), false, false, "b1")));
        // The mesh's owner holds every project; a node before people too.
        assert!(holds(Some(&l), None, &who(Some("own"), true, false, "o1")));
        assert!(holds(Some(&l), None, &who(None, false, false, "old")));
        // A service node only when the list names it.
        assert!(holds(Some(&l), None, &who(None, false, true, "home1")));
        assert!(!holds(Some(&l), None, &who(None, false, true, "home2")));
        assert!(!holds(None, Some("ana"), &who(None, false, true, "home1")));
        // No list: the creator's nodes.
        assert!(holds(
            None,
            Some("bo"),
            &who(Some("bo"), false, false, "b1")
        ));
        assert!(!holds(
            None,
            Some("bo"),
            &who(Some("ana"), false, false, "a1")
        ));
        assert!(!holds(None, None, &who(Some("ana"), false, false, "a1")));
    }
}
