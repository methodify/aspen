//! Projects on the node (PROPOSALS-2026-11-A; boards grown up): the write
//! paths, and what the members are told.
//!
//! A project is a team (BOARDS.md §9): its desk's session panes and its
//! bench are each other's neighborhood; the charter says so at spawn and
//! `bus_status` on demand. This is the push. When a project's membership,
//! charter or status changes, every *local* member it concerns gets one
//! **ambient** notice (A-3): it never wakes the agent, and is read with the
//! next thing written to it. Layout-only edits send nothing; a paused
//! project sends nothing at all. Each change is also an event on
//! `project:<id>`, for the project's activity.

use std::collections::BTreeSet;
use std::sync::Arc;

use anyhow::Result;
use serde_json::{json, Value};

use crate::node::NodeInner;
use crate::store::Board;

/// The most of a charter a notice carries.
const CHARTER_NOTICE_MAX: usize = 8 * 1024;

pub fn find(inner: &Arc<NodeInner>, id: &str) -> Option<Board> {
    inner.store.board(id).ok().flatten()
}

/// Merge a board from a peer (field by field) and notify. Returns whether
/// the stored row changed.
pub fn upsert_and_notify(inner: &Arc<NodeInner>, b: &Board) -> Result<bool> {
    let before = find(inner, &b.id).filter(|x| !x.deleted);
    let changed = inner.store.upsert_board(b)?;
    if changed {
        if let Some(after) = find(inner, &b.id) {
            notify(inner, before.as_ref(), &after);
        }
    }
    Ok(changed)
}

/// The mesh a project belongs to (Proposal J §4.1): the one it records,
/// else (a project from before J2) this node's primary mesh. None for a
/// project this node doesn't hold.
pub fn project_mesh(inner: &NodeInner, id: &str) -> Option<String> {
    let b = inner.store.board_fact(id).ok()??;
    Some(b.mesh.unwrap_or_else(|| primary(inner)))
}

/// Every held project's mesh, by id.
pub fn project_meshes(inner: &NodeInner) -> std::collections::HashMap<String, String> {
    inner
        .store
        .board_facts()
        .unwrap_or_default()
        .into_iter()
        .map(|b| (b.id, b.mesh.unwrap_or_else(|| primary(inner))))
        .collect()
}

/// The mesh a held project belongs to.
pub fn mesh_of(inner: &NodeInner, b: &Board) -> String {
    b.mesh.clone().unwrap_or_else(|| primary(inner))
}

/// The node's primary mesh, which a project that names none is in.
fn primary(inner: &NodeInner) -> String {
    inner.mesh().map(|m| m.mesh_name()).unwrap_or_default()
}

/// Merge the console's patch (the fields the operator changed) and notify.
/// A new project records its mesh: the one the patch names, which must be
/// one this node is in, else the primary. An existing project's mesh never
/// changes.
pub fn patch_and_notify(inner: &Arc<NodeInner>, patch: &Value) -> Result<bool> {
    let id = patch
        .get("id")
        .and_then(|i| i.as_str())
        .unwrap_or("")
        .to_owned();
    let held = inner.store.boards(true)?.into_iter().any(|b| b.id == id);
    let before = find(inner, &id).filter(|x| !x.deleted);
    // Who made it (PROPOSALS-2026-12-I Part 2 §5.2).
    let mut patch = patch.clone();
    if let Some(o) = patch.as_object_mut() {
        let asked = o.remove("mesh").and_then(|m| m.as_str().map(str::to_owned));
        o.remove("creator");
        // Only the join writes it (join.rs).
        o.remove("joins");
        if !held {
            if let Some(mesh) = inner.mesh() {
                let names = mesh.mesh_names();
                let m = match asked {
                    Some(m) if names.contains(&m) => m,
                    Some(m) => anyhow::bail!("this node isn't in a mesh named {m:?}"),
                    None => mesh.mesh_name(),
                };
                // Who made it: until it has a role list, only their nodes
                // hold it (Proposal J §4.2).
                let creator = crate::caller::current()
                    .and_then(|c| c.person.map(|p| p.id))
                    .or_else(|| crate::holders::me(inner, &m).person);
                if let Some(c) = creator {
                    o.insert("creator".into(), Value::String(c));
                }
                o.insert("mesh".into(), Value::String(m));
            }
        }
        if let Some(g) = o.get("goal").filter(|g| !g.is_null()) {
            crate::project_goal::check(g)?;
        }
        o.insert(
            "edited_by".into(),
            serde_json::json!(crate::caller::by(inner)),
        );
    }
    // The desk's fields are the caller's own desk (Proposal J §4.4); a
    // change to its panes or bench may add or remove members, which goes
    // to the project's `agents`, each checked.
    let key = desk_key(inner, crate::caller::current().as_ref());
    let mut desk = serde_json::Map::new();
    if let Some(o) = patch.as_object_mut() {
        o.remove("agents");
        for f in crate::store::DESK_FIELDS {
            if let Some(v) = o.remove(*f) {
                desk.insert((*f).to_owned(), v);
            }
        }
    }
    // A desk is its person's own, also while the project joins.
    if let (Some(b), Some(o)) = (&before, patch.as_object()) {
        if o.keys().any(|k| !matches!(k.as_str(), "id" | "edited_by")) {
            crate::join::writable(b)?;
        }
    }
    if !desk.is_empty() {
        let seen = before
            .clone()
            .map(|b| served(inner, b, &key))
            .unwrap_or_else(|| Board {
                layout: json!({ "kind": "empty", "id": "e1" }),
                ..empty_board(&id)
            });
        let mesh = before
            .as_ref()
            .map(|b| mesh_of(inner, b))
            .or_else(|| patch["mesh"].as_str().map(str::to_owned))
            .unwrap_or_else(|| primary(inner));
        let entries = membership_change(inner, &seen, &mesh, &desk, &key)?;
        if !entries.is_empty() {
            if let Some(o) = patch.as_object_mut() {
                o.insert("agents".into(), Value::Array(entries));
            }
        }
    }
    // A new project: in another of this node's meshes, its owner's to make
    // there; in the primary, `project.admin` (the route left it to this
    // check, since the project had no record to judge).
    if !held {
        let c = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
        let primary = inner.mesh().map(|m| m.mesh_name()).unwrap_or_default();
        let mesh = patch
            .get("mesh")
            .and_then(|m| m.as_str())
            .filter(|m| !m.is_empty())
            .unwrap_or(&primary)
            .to_owned();
        if mesh != primary {
            if !(c.owner && crate::authz::owner_in_mesh(inner, &mesh)) {
                anyhow::bail!("forbidden: only the owner of mesh '{mesh}' makes projects in it");
            }
        } else if c.local && !c.mesh_owner {
            crate::authz::allowed_about(
                inner,
                crate::authz::ctl_need(crate::authz::Cap::ProjectAdmin),
                &c,
                &crate::authz::About::project(&id),
            )
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        }
    }
    // A desk is its person's own; each shared field needs its capability
    // (the route needs only `project.read`), and a new project
    // `project.admin` as before.
    // On this node's own console too, unless its person owns the mesh: a
    // change that no other node takes would only look made.
    // `mesh_owner` is about the primary mesh, so it says nothing of a project
    // of another one.
    let elsewhere = before
        .as_ref()
        .is_some_and(|b| mesh_of(inner, b) != primary(inner));
    let mine = |c: &crate::caller::Caller| c.local && (!held || (c.mesh_owner && !elsewhere));
    if let Some(c) = crate::caller::current().filter(|c| !mine(c)) {
        let about = crate::authz::About::project(&id);
        let check = |cap: crate::authz::Cap| {
            crate::authz::allowed_about(inner, crate::authz::ctl_need(cap), &c, &about)
                .map_err(|e| anyhow::anyhow!("{e}"))
        };
        let primary = inner.mesh().map(|m| m.mesh_name()).unwrap_or_default();
        let other_mesh = patch
            .get("mesh")
            .and_then(|m| m.as_str())
            .is_some_and(|m| !m.is_empty() && m != primary);
        if !held && !other_mesh {
            check(crate::authz::Cap::ProjectAdmin)?;
        }
        for f in patch
            .as_object()
            .map(|o| o.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default()
        {
            if matches!(
                f.as_str(),
                "id" | "edited_by" | "mesh" | "creator" | "agents" | "answers" | "code"
            ) {
                continue;
            }
            if let Some(cap) = crate::authz::board_field_cap(&f) {
                check(cap)?;
            }
        }
    }
    let mut changed = inner.store.upsert_board_from_console(&patch)?;
    if !desk.is_empty() {
        changed |= inner
            .store
            .merge_desk(&id, &key, &Value::Object(desk), true)?;
    }
    if changed {
        if let Some(after) = find(inner, &id) {
            notify(inner, before.as_ref(), &after);
        }
    }
    Ok(changed)
}

/// Write fields a backup has (goback.rs) as new versions, and notify. The
/// caller checked that the person may change the project.
pub fn put_back(inner: &Arc<NodeInner>, patch: &Value) -> Result<bool> {
    let id = patch["id"].as_str().unwrap_or("").to_owned();
    let before = find(inner, &id).filter(|x| !x.deleted);
    let changed = inner.store.upsert_board_from_console(patch)?;
    if let (true, Some(after)) = (changed, find(inner, &id)) {
        notify(inner, before.as_ref(), &after);
    }
    Ok(changed)
}

/// A project record made from an organization's signed role list
/// (holders::adopt_listed): its id, name, mesh, and kind, the rest to come
/// from the project's other holders. Work items and memory are on, as for
/// any new project.
///
/// Its fields are as old as can be: whatever someone set on the project,
/// also before this node was on it, is newer.
pub fn listed_board(id: &str, name: &str, mesh: &str, kind: Option<&str>) -> Board {
    let mut b = empty_board(id);
    b.name = name.to_owned();
    b.mesh = Some(mesh.to_owned());
    let mut settings = json!({ "work": true, "memory": true });
    if let Some(k) = kind {
        settings["kind"] = json!(k);
    }
    b.settings = Some(settings);
    b.updated_at = 1.0;
    b
}

fn empty_board(id: &str) -> Board {
    serde_json::from_value(json!({ "id": id, "name": "", "updated_at": 0.0 }))
        .expect("an empty board")
}

/// Whose desk a request reads and writes (Proposal J §4.4): the mesh's
/// owner's desk is `owner` (and so is everyone's before people); another
/// person's is their id. A request from this node itself (its CLI, an
/// agent's tool, a timer) is this node's person's.
pub fn desk_key(inner: &NodeInner, caller: Option<&crate::caller::Caller>) -> String {
    match caller {
        Some(c) if !c.local => {
            if c.mesh_owner {
                crate::store::OWNER_DESK.to_owned()
            } else {
                c.person
                    .as_ref()
                    .map(|p| p.id.clone())
                    .unwrap_or_else(|| crate::store::OWNER_DESK.to_owned())
            }
        }
        _ => {
            let primary = inner.mesh().map(|m| m.mesh_name()).unwrap_or_default();
            holder_key(&crate::holders::me(inner, &primary))
        }
    }
}

/// A holder's desk key (see [`desk_key`]).
pub fn holder_key(h: &crate::holders::Holder) -> String {
    match &h.person {
        Some(p) if !h.mesh_owner => p.clone(),
        _ => crate::store::OWNER_DESK.to_owned(),
    }
}

/// The desk key of the person whose node `node` is.
pub fn node_key(inner: &NodeInner, node: &str) -> String {
    if node.is_empty() || node == inner.node_name() {
        desk_key(inner, None)
    } else {
        holder_key(&crate::holders::peer(inner, node))
    }
}

/// [`node_key`], by the node's certificate in mesh `mesh`. None for a node
/// that isn't in it.
pub fn node_key_in(inner: &NodeInner, node: &str, mesh: &str) -> Option<String> {
    if inner.mesh().is_none() {
        return Some(node_key(inner, node));
    }
    if node.is_empty() || node == inner.node_name() {
        return Some(holder_key(&crate::holders::me(inner, mesh)));
    }
    crate::holders::peer_in(inner, node, mesh).map(|h| holder_key(&h))
}

/// Put right the person on the entries of this node's own agents, on
/// projects outside the primary mesh. Before w-eb1b an entry had the
/// person's key in the primary mesh, and the project's other machines
/// refused it. `only`: these projects, else all. An entry is changed once:
/// after that its person is right. A project of a mesh that this node has no
/// certificate in yet waits for the next look. Returns how many changed.
pub fn name_own_agents(inner: &Arc<NodeInner>, only: Option<&[String]>) -> usize {
    let me = inner.node_name();
    let (first, wrong) = (primary(inner), desk_key(inner, None));
    let boards = match only {
        Some(ids) => ids.iter().filter_map(|id| find(inner, id)).collect(),
        None => inner.store.boards(false).unwrap_or_default(),
    };
    let mut here: Option<BTreeSet<String>> = None;
    let mut n = 0;
    for b in boards.into_iter().filter(|b| !b.deleted) {
        let mesh = mesh_of(inner, &b);
        let known = inner.mesh().is_some_and(|m| m.cert_for(&mesh).is_some());
        if mesh == first || !known {
            continue;
        }
        let Some(right) = node_key_in(inner, &me, &mesh).filter(|k| *k != wrong) else {
            continue;
        };
        let here = here.get_or_insert_with(|| {
            let agents = inner.store.agents().unwrap_or_default();
            agents
                .into_iter()
                .map(|a| format!("{}@{me}", a.name))
                .collect()
        });
        let ours = |e: &Value| {
            e["node"] == *me
                && e["person"] == *wrong
                && e["removed"] != true
                && e["agent"].as_str().is_some_and(|a| here.contains(a))
        };
        let fixed: Vec<Value> = b
            .agents
            .iter()
            .filter_map(|a| a.as_array())
            .flatten()
            .filter(|e| ours(e))
            .map(|e| {
                let mut e = e.clone();
                if e["added_by"] == *wrong {
                    e["added_by"] = json!(right);
                }
                e["person"] = json!(right);
                e["edited"] = json!(inner.store.hlc_now());
                e
            })
            .collect();
        if fixed.is_empty() {
            continue;
        }
        match put_back(inner, &json!({ "id": b.id, "agents": fixed })) {
            Ok(_) => n += 1,
            Err(e) => {
                tracing::warn!(project = %b.id, error = %e, "couldn't put right whose agents these are")
            }
        }
    }
    if n > 0 {
        tracing::info!(
            n,
            "put right whose this node's agents are, on projects of another mesh"
        );
        crate::federation::broadcast_roster(inner);
    }
    n
}

/// This node's person's desk keys. A node keeps its person's desks under
/// one key, theirs in the primary mesh ([`desk_key`]). Their other machines
/// can have another mesh first, and an organization's home knows them by
/// their id there, so a link carries the key of the project's mesh.
pub struct DeskKeys {
    here: String,
    by_mesh: std::collections::HashMap<String, String>,
}

impl DeskKeys {
    pub fn load(inner: &NodeInner) -> DeskKeys {
        let by_mesh = inner
            .mesh()
            .iter()
            .flat_map(|m| m.mesh_names())
            .map(|m| (m.clone(), holder_key(&crate::holders::me(inner, &m))))
            .collect();
        DeskKeys {
            here: desk_key(inner, None),
            by_mesh,
        }
    }

    /// The key a link carries for this person's desk on a project of `mesh`.
    pub fn sent(&self, mesh: &str) -> &str {
        self.by_mesh.get(mesh).unwrap_or(&self.here)
    }

    /// The key a desk is kept under here, from the one on the link.
    pub fn kept<'a>(&'a self, mesh: &str, key: &'a str) -> &'a str {
        if key == self.sent(mesh) {
            &self.here
        } else {
            key
        }
    }

    /// The key to send a desk kept here under `key` with. None for one that
    /// would pass for this person's and isn't.
    pub fn on_link(&self, mesh: &str, key: &str) -> Option<String> {
        if key == self.here {
            Some(self.sent(mesh).to_owned())
        } else {
            (key != self.sent(mesh)).then(|| key.to_owned())
        }
    }
}

/// A project as `key`'s console sees it (Proposal J §4.4): the shared
/// record with that person's desk (layout, tabs, rail, and pairs), and the
/// bench derived: the project's agents not placed on the desk, where a
/// benched pane sat kept from the desk.
pub fn served(inner: &NodeInner, mut b: Board, key: &str) -> Board {
    let _ = inner;
    let desk = inner.store.desk(&b.id, key);
    let get = |f: &str| {
        desk.as_ref()
            .and_then(|d| d.get(f))
            .filter(|v| !v.is_null())
            .cloned()
    };
    b.layout = get("layout").unwrap_or_else(|| json!({ "kind": "empty", "id": "e1" }));
    b.tab_order = get("tab_order");
    b.rail = get("rail");
    b.pairs = get("pairs");
    let bench = derive_bench(&b.layout, get("bench").as_ref(), b.agents.as_ref());
    b.bench = if bench.is_empty() && get("bench").is_none() {
        None
    } else {
        Some(Value::Array(bench))
    };
    b
}

/// What the request's caller is on a project, for the console to show only
/// what they can use (w-6204). None on a project with one person.
///
/// `role` is absent for the mesh's owner, who may do everything. `may` has
/// the capabilities ([`crate::authz::Cap::name`]), `whose` the person of
/// each agent that is someone else's, `apart` whose machines hold the
/// project while none can be reached ([`crate::apart`]), and `closed` those of them the
/// caller's role doesn't let them open.
pub fn yours(inner: &Arc<NodeInner>, b: &Board) -> Option<Value> {
    use crate::authz::{allowed_about, ctl_need, About, Cap};
    let mesh = inner.mesh()?;
    let c = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
    let list = mesh.role_list(&b.id);
    let key = desk_key(inner, Some(&c));
    let mine = |node: &str, person: &str| {
        if c.owner {
            node == inner.node_name() || crate::authz::same_persons_node(inner, Some(node))
        } else {
            person == key
        }
    };
    let name = |node: &str, person: &str| {
        mesh.peer_cert(node)
            .and_then(|x| x.body())
            .and_then(|x| x.person)
            .map(|p| p.name)
            .or_else(|| {
                let m = list.as_ref()?.members.iter().find(|m| m.person == person)?;
                Some(m.name.clone())
            })
            .filter(|n| !n.is_empty())
    };
    let me = match &c.person {
        Some(p) if !c.owner => Some(p.id.clone()),
        _ => crate::holders::me(inner, &mesh_of(inner, b)).person,
    };
    let mut whose = serde_json::Map::new();
    for e in b
        .agents
        .as_ref()
        .and_then(|a| a.as_array())
        .into_iter()
        .flatten()
    {
        let s = |k: &str| e[k].as_str().unwrap_or("");
        if e["removed"] != true && !mine(s("node"), s("person")) {
            whose.insert(s("agent").to_owned(), json!(name(s("node"), s("person"))));
        }
    }
    let others = list
        .as_ref()
        .is_some_and(|l| l.members.iter().any(|m| Some(&m.person) != me.as_ref()));
    if !others && whose.is_empty() {
        return None;
    }
    let about = About::project(&b.id);
    let may: Vec<&str> = Cap::ALL
        .into_iter()
        .filter(|cap| allowed_about(inner, ctl_need(*cap), &c, &about).is_ok())
        .map(Cap::name)
        .collect();
    let closed: Vec<&String> = match may.contains(&Cap::DeskRead.name()) {
        true => vec![],
        false => whose.keys().collect(),
    };
    let apart = crate::apart::from_others(inner, b, me.as_deref());
    let role = me.and_then(|p| list.as_ref()?.role_of(&p).map(str::to_owned));
    Some(json!({ "role": role, "may": may, "closed": closed, "whose": whose, "apart": apart }))
}

/// A board as a node before Proposal J §4.4 knows it: the record with
/// the owner's desk, its fields stamped as the desk's.
pub fn legacy_row(inner: &NodeInner, b: Board) -> Value {
    let stamps = inner
        .store
        .desk(&b.id, crate::store::OWNER_DESK)
        .and_then(|d| d.get("stamps").cloned());
    let mut v =
        serde_json::to_value(served(inner, b, crate::store::OWNER_DESK)).unwrap_or(Value::Null);
    if let (Some(Value::Object(ds)), Some(o)) = (stamps, v.as_object_mut()) {
        let st = o.entry("stamps").or_insert_with(|| json!({}));
        if let Some(st) = st.as_object_mut() {
            for (k, t) in ds {
                st.insert(k, t);
            }
        }
    }
    v
}

/// The bench a desk shows (Proposal J §4.4): the project's agents not
/// placed on its layout. The desk's own bench order first, with where each
/// pane sat; then members it hasn't seen, oldest first.
pub fn derive_bench(
    layout: &Value,
    desk_bench: Option<&Value>,
    agents: Option<&Value>,
) -> Vec<Value> {
    let mut placed = Vec::new();
    crate::topology::layout_agents(layout, &mut placed);
    let members = crate::store::live_agents(agents);
    let mut bench: Vec<Value> = Vec::new();
    for s in desk_bench.and_then(|v| v.as_array()).into_iter().flatten() {
        if let Some(a) = s.get("agent").and_then(|a| a.as_str()) {
            if members.iter().any(|m| m == a) && !placed.iter().any(|p| p == a) {
                bench.push(s.clone());
            }
        }
    }
    for m in &members {
        if placed.iter().any(|p| p == m) || bench.iter().any(|e| e["agent"] == m.as_str()) {
            continue;
        }
        let at = agents
            .and_then(|a| a.as_array())
            .into_iter()
            .flatten()
            .find(|e| e["agent"] == m.as_str())
            .and_then(|e| e.get("at"))
            .cloned()
            .unwrap_or(json!(0.0));
        bench.push(json!({ "agent": m, "at": at }));
    }
    bench
}

/// Every project as the current request's person sees it.
pub fn served_boards(inner: &NodeInner, with_deleted: bool) -> Result<Vec<Board>> {
    let key = desk_key(inner, crate::caller::current().as_ref());
    Ok(inner
        .store
        .boards(with_deleted)?
        .into_iter()
        .map(|b| served(inner, b, &key))
        .collect())
}

/// The `agents` entries a desk edit makes (Proposal J §4.4). A desk that
/// sends its bench says who is on the project: its panes and bench. One
/// that sends only its layout can add members (a pane placed), never
/// remove them. Adding or removing your own person's agent needs
/// [`crate::authz::Cap::AgentJoin`] on the project; anyone else's, `project.admin`.
fn membership_change(
    inner: &Arc<NodeInner>,
    seen: &Board,
    mesh: &str,
    desk: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Vec<Value>> {
    let before = crate::store::live_agents(seen.agents.as_ref());
    let layout = desk.get("layout").unwrap_or(&seen.layout);
    let mut now_on = Vec::new();
    crate::topology::layout_agents(layout, &mut now_on);
    let (added, removed): (Vec<String>, Vec<String>) = match desk.get("bench") {
        Some(bench) => {
            let after = crate::store::panes_and_bench(layout, Some(bench));
            (
                after
                    .iter()
                    .filter(|a| !before.contains(a))
                    .cloned()
                    .collect(),
                before
                    .iter()
                    .filter(|a| !after.contains(a))
                    .cloned()
                    .collect(),
            )
        }
        None => (
            now_on
                .iter()
                .filter(|a| !before.contains(a))
                .cloned()
                .collect(),
            vec![],
        ),
    };
    if added.is_empty() && removed.is_empty() {
        return Ok(vec![]);
    }
    let now = crate::store::now_epoch();
    let caller = crate::caller::current();
    // The entry goes to the project's other machines, which know a person
    // by their key in the project's mesh (w-eb1b).
    let by = crate::caller::by_in(inner, mesh).person;
    let mine = if mesh == primary(inner) { key } else { &by };
    let mut out = Vec::new();
    for (a, gone) in added
        .iter()
        .map(|a| (a, false))
        .chain(removed.iter().map(|a| (a, true)))
    {
        let node = a.rsplit_once('@').map(|(_, n)| n).unwrap_or("");
        let person = node_key_in(inner, node, mesh).unwrap_or_else(|| node_key(inner, node));
        if let Some(c) = caller.as_ref() {
            // Whoever sees the project can take their own agent off it.
            let need = match (person == mine, gone) {
                (true, true) => crate::authz::Cap::ProjectRead,
                (true, false) => crate::authz::Cap::AgentJoin,
                (false, _) => crate::authz::Cap::ProjectAdmin,
            };
            if let Err(e) = crate::authz::allowed_about(
                inner,
                crate::authz::ctl_need(need),
                c,
                &crate::authz::About::project(&seen.id),
            ) {
                let what = if gone { "takes off" } else { "adds" };
                let whose = if person == mine {
                    ""
                } else {
                    ", another person's agent"
                };
                anyhow::bail!(
                    "{}. The change {what} @{a}{whose}",
                    e.to_string().trim_end_matches('.')
                );
            }
        }
        let mut e = crate::store::agent_entry(a, &person, &by, now);
        if gone {
            e["removed"] = json!(true);
        }
        out.push(e);
    }
    Ok(out)
}

/// Whether the caller may put an agent of their own on project `id`, asked
/// before one starts for it: added without the role, it would show here and
/// no other node would take it (w-6204). A project this node has no record
/// of yet is checked again when it arrives ([`may_join_as`]).
pub fn may_join(inner: &Arc<NodeInner>, id: Option<&str>) -> Result<()> {
    let c = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
    match id {
        Some(id) => may_join_as(inner, id, &c),
        None => Ok(()),
    }
}

pub fn may_join_as(inner: &Arc<NodeInner>, id: &str, c: &crate::caller::Caller) -> Result<()> {
    let Some(b) = find(inner, id).filter(|b| !b.deleted) else {
        return Ok(());
    };
    crate::authz::allowed_about(
        inner,
        crate::authz::ctl_need(crate::authz::Cap::AgentJoin),
        c,
        &crate::authz::About::project(id),
    )
    .map_err(|_| {
        anyhow::anyhow!(
            "forbidden: {}'s role on \u{201c}{}\u{201d} doesn't allow agents of their own on it. Start the \
             agent on no project, or ask an owner of the project for a role that does",
            c.by().name,
            b.name
        )
    })
}

/// Tombstone the project and tell its members it is gone.
pub fn delete_and_notify(inner: &Arc<NodeInner>, id: &str) -> Result<()> {
    let before = find(inner, id).filter(|x| !x.deleted);
    if let Some(b) = find(inner, id) {
        if crate::join::out(&b).is_some_and(|o| o.state == "joining") {
            crate::join::writable(&b)?;
        }
    }
    inner.store.delete_board(id)?;
    if let (Some(b), Some(after)) = (before, find(inner, id)) {
        notify(inner, Some(&b), &after);
    }
    Ok(())
}

fn status(b: &Board) -> &str {
    b.status
        .as_ref()
        .and_then(|s| s.as_str())
        .unwrap_or("active")
}

fn charter(b: &Board) -> Option<&str> {
    b.charter
        .as_ref()
        .and_then(|c| c.as_str())
        .filter(|c| !c.trim().is_empty())
}

fn notify(inner: &Arc<NodeInner>, before: Option<&Board>, after: &Board) {
    let id = &after.id;
    let name = &after.name;
    let members = |b: &Board| -> BTreeSet<String> {
        if b.deleted {
            BTreeSet::new()
        } else {
            crate::topology::board_panes(inner, b).into_iter().collect()
        }
    };
    let old = before.map(members).unwrap_or_default();
    let new = members(after);
    let (st_old, st_new) = (before.map(status).unwrap_or("active"), status(after));
    let (ch_old, ch_new) = (before.and_then(charter), charter(after));
    // The activity's record, whatever the status.
    let record = |kind: &str, detail: Value| {
        let _ = inner
            .store
            .record_event(&format!("project:{id}"), kind, detail);
    };
    if let Some(b) = before {
        if b.name != after.name {
            record("project_renamed", json!({ "from": b.name, "to": name }));
        }
    }
    if st_old != st_new {
        record("project_status", json!({ "from": st_old, "to": st_new }));
    }
    if ch_old != ch_new {
        record("project_charter", json!({ "charter": ch_new }));
    }
    let (g_old, g_new) = (
        before.and_then(crate::project_goal::of),
        crate::project_goal::of(after),
    );
    if g_old != g_new {
        record("project_goal", json!({ "goal": g_new, "before": g_old }));
        crate::project_goal::count_end(inner, g_old.as_ref(), g_new.as_ref());
    }
    for m in new.difference(&old) {
        record("project_joined", json!({ "agent": m }));
    }
    for m in old.difference(&new) {
        record("project_left", json!({ "agent": m }));
    }
    if after.deleted {
        record("project_deleted", json!({}));
    }
    // Paused: the members stay, and hear nothing until it resumes.
    if st_new == "paused" && st_old == "paused" {
        return;
    }
    let local: BTreeSet<String> = inner
        .store
        .agents()
        .unwrap_or_default()
        .into_iter()
        .map(|a| a.name)
        .collect();
    let list = |v: &[&String]| {
        v.iter()
            .map(|m| format!("@{m}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let say = |agent: &str, body: String| {
        let display = format!("@{}", crate::addr::bare(agent));
        match inner.store.insert_message(
            "operator",
            agent,
            &display,
            "ambient",
            &body,
            Some(&format!("project:{id}")),
            None,
            None,
        ) {
            Ok(_) => inner.tick_delivery(agent),
            Err(e) => tracing::warn!(agent, err = %e, "project notice not queued"),
        }
    };
    // A join moves the team, and each machine tells its own agents
    // (joining.rs).
    if crate::join::entry(after).is_some_and(|o| o.state != "joining")
        && before.is_some_and(|b| b.joins != after.joins || st_old != st_new)
    {
        return;
    }
    // Status: told once, to whoever was or is a member.
    if st_old != st_new && !after.deleted {
        let line = match st_new {
            "paused" => format!("[project] The operator paused the project \u{201c}{name}\u{201d}: you stay on its team; nothing is needed from you for it until it resumes."),
            "archived" => format!("[project] The operator archived the project \u{201c}{name}\u{201d}: it is closed, and you are no longer on its team."),
            _ => format!("[project] The operator resumed the project \u{201c}{name}\u{201d}."),
        };
        for agent in old.union(&new).filter(|a| local.contains(*a)) {
            say(agent, line.clone());
        }
        // An archive ends the team; the status line said so.
        if st_new == "archived" {
            return;
        }
    }
    if st_new == "paused" {
        return;
    }
    // The charter: to every member, in full (capped).
    if ch_old != ch_new && !after.deleted {
        let body = match ch_new {
            Some(c) => {
                let c = if c.len() > CHARTER_NOTICE_MAX {
                    let mut end = CHARTER_NOTICE_MAX;
                    while !c.is_char_boundary(end) {
                        end -= 1;
                    }
                    format!("{}…", &c[..end])
                } else {
                    c.to_owned()
                };
                format!(
                    "[project] The charter of \u{201c}{name}\u{201d} changed. It now reads:\n\n{c}"
                )
            }
            None => {
                format!("[project] The project \u{201c}{name}\u{201d} no longer has a charter.")
            }
        };
        for agent in new
            .iter()
            .filter(|a| local.contains(*a) && old.contains(*a))
        {
            say(agent, body.clone());
        }
    }
    // The goal: what changed for the members, and the end of it.
    if !after.deleted {
        for (agent, body) in
            crate::project_goal::changed(before, after, new.iter().map(String::as_str))
        {
            if local.contains(agent) && old.contains(agent) {
                say(agent, body);
            }
        }
    }
    // Taking work turned on, or changed (§G4): idle members look again.
    if let Some(b) = before {
        let take = |x: &Board| {
            x.settings.as_ref().map(|s| {
                (
                    s.get("take_work").cloned(),
                    s.get("take").cloned(),
                    s.get("take_agents").cloned(),
                )
            })
        };
        if take(b) != take(after) {
            crate::take::poke_project(inner, &after.id);
        }
    }
    // The memory (§G2): what changed, to members who were already on it
    // (a new member reads it all in its briefing).
    if let Some(b) = before.filter(|_| !after.deleted && crate::projects::memory_on(after)) {
        let lines = crate::project_memory::changes(b, after);
        // Each member hears of the changes others made, not its own.
        for agent in new
            .iter()
            .filter(|a| local.contains(*a) && old.contains(*a))
        {
            let theirs: Vec<String> = lines
                .iter()
                .filter(|(by, _)| !crate::project_memory::same_agent(by, agent))
                .map(|(_, l)| format!("- {l}"))
                .collect();
            if theirs.is_empty() {
                continue;
            }
            say(
                agent,
                format!(
                    "[project] The memory of \u{201c}{name}\u{201d} changed:\n{}",
                    theirs.join("\n")
                ),
            );
        }
    }
    // Membership.
    for agent in old.union(&new) {
        if !local.contains(agent) {
            continue;
        }
        let was = old.contains(agent);
        let is = new.contains(agent);
        let mates_old: Vec<&String> = old.iter().filter(|m| *m != agent).collect();
        let mates_new: Vec<&String> = new.iter().filter(|m| *m != agent).collect();
        if was && is && mates_old == mates_new {
            continue;
        }
        let body = if !is {
            if after.deleted {
                format!("[project] The operator deleted the project \u{201c}{name}\u{201d}; you are no longer on its team.")
            } else {
                format!(
                    "[project] You are no longer on the operator's project \u{201c}{name}\u{201d}."
                )
            }
        } else if !was {
            let head = if mates_new.is_empty() {
                format!("[project] The operator put you on the project \u{201c}{name}\u{201d} (alone there so far).")
            } else {
                format!(
                    "[project] The operator put you on the project \u{201c}{name}\u{201d} with {}: they are your team for it.",
                    list(&mates_new)
                )
            };
            format!("{head}{}", briefing(inner, after, agent))
        } else {
            let set = |v: &[&String]| v.iter().map(|m| (*m).clone()).collect();
            crate::settle::team_text(name, &set(&mates_old), &set(&mates_new))
        };
        say(agent, body);
    }
    // Who answers, or whether it takes requests: after the membership, since
    // a new member's briefing said it.
    let says = |b: &Board| {
        (
            crate::asking::live(b),
            crate::projects::work_on(b),
            crate::code::parts(b),
        )
    };
    if !after.deleted && before.map(says) != Some(says(after)) {
        crate::standing::tell(inner);
    }
}

/// What a new member needs to be up to speed without asking anyone
/// (PROPOSALS-2026-11-A §A-8): the charter, the team, the files and the
/// decisions so far.
fn briefing(inner: &Arc<NodeInner>, b: &Board, agent: &str) -> String {
    let mut out = String::new();
    if let Some(c) = charter(b) {
        let c = if c.len() > CHARTER_NOTICE_MAX {
            let mut end = CHARTER_NOTICE_MAX;
            while !c.is_char_boundary(end) {
                end -= 1;
            }
            format!("{}…", &c[..end])
        } else {
            c.to_owned()
        };
        out.push_str(&format!("\n\nIts charter:\n{c}"));
    }
    let team: Vec<String> = crate::projects::team(inner, b)
        .into_iter()
        .filter(|m| m["agent"].as_str() != Some(agent))
        .map(|m| {
            let role = m["role"]
                .as_str()
                .map(|r| format!(" — {r}"))
                .unwrap_or_default();
            format!(
                "- @{}{role} [{}]",
                crate::addr::bare(m["agent"].as_str().unwrap_or("?")),
                m["node"].as_str().unwrap_or("?")
            )
        })
        .collect();
    if !team.is_empty() {
        out.push_str(&format!("\n\nThe team:\n{}", team.join("\n")));
    }
    let decisions = crate::projects::decisions(b);
    if !decisions.is_empty() {
        out.push_str("\n\nDecided so far:");
        for d in decisions.iter().rev().take(10).rev() {
            out.push_str(&format!(
                "\n- {} (@{})",
                d["text"].as_str().unwrap_or(""),
                crate::addr::bare(d["by"].as_str().unwrap_or("?"))
            ));
        }
    }
    out.push_str(&crate::standing::on_joining(inner, b, agent));
    out.push_str(&crate::project_memory::instructions(b));
    out.push_str(&crate::standards::line(inner, b));
    let files = crate::projfiles::listing(inner, &b.id);
    let folder = crate::projfiles::folder_for(inner, agent, b);
    if !files.is_empty() || folder.is_some() {
        out.push_str("\n\nShared files");
        if let Some(f) = &folder {
            out.push_str(&format!(" ({f})"));
        }
        if files.is_empty() {
            out.push_str(": none yet.");
        } else {
            out.push(':');
            for e in files.iter().take(40) {
                out.push_str(&format!("\n- {}", e.path));
            }
            if files.len() > 40 {
                out.push_str(&format!(
                    "\n- and {} more (project_files)",
                    files.len() - 40
                ));
            }
        }
    }
    out.push_str(if crate::standing::may_post(inner, b) {
        "\n\nproject_post reaches the whole team; project_get shows all of this again."
    } else {
        "\n\nproject_get shows all of this again."
    });
    out
}

/// Record this node's agents on every board by their full address
/// (PROPOSALS-2026-11-E): a pane or bench entry written `x@repo` by a console
/// attached here becomes `x@repo@<this node>`, so it still names the same
/// agent when the console attaches to another node. Membership is the same
/// either way, so no one is told anything. Only in a mesh (a solo node's
/// console names it by a hostname this node does not know). Returns how
/// many projects changed.
pub fn qualify_local_members(inner: &Arc<NodeInner>) -> usize {
    let Some(me) = inner.mesh().map(|m| m.identity.node.clone()) else {
        return 0;
    };
    let local: BTreeSet<String> = inner
        .store
        .agents()
        .unwrap_or_default()
        .into_iter()
        .map(|a| a.name)
        .collect();
    let qualify = |a: &str| -> Option<String> {
        (a.split('@').count() == 2 && local.contains(a)).then(|| format!("{a}@{me}"))
    };
    fn walk(n: &mut Value, q: &dyn Fn(&str) -> Option<String>) -> bool {
        let mut changed = false;
        match n.get("kind").and_then(|k| k.as_str()) {
            Some("split") => {
                if let Some(cs) = n.get_mut("children").and_then(|c| c.as_array_mut()) {
                    for c in cs {
                        changed |= walk(c, q);
                    }
                }
            }
            Some("session") | Some("view") => {
                if let Some(full) = n.get("agent").and_then(|a| a.as_str()).and_then(q) {
                    n["agent"] = Value::String(full);
                    changed = true;
                }
            }
            _ => {}
        }
        changed
    }
    let mut changed = 0;
    // Each desk held here (Proposal J §4.4).
    let mut touched: BTreeSet<String> = BTreeSet::new();
    for (project, person, d) in inner.store.desks() {
        let mut patch = serde_json::Map::new();
        if let Some(mut layout) = d.get("layout").cloned() {
            if walk(&mut layout, &qualify) {
                patch.insert("layout".into(), layout);
            }
        }
        if let Some(mut bench) = d.get("bench").cloned() {
            let mut any = false;
            for e in bench.as_array_mut().into_iter().flatten() {
                if let Some(full) = e.get("agent").and_then(|a| a.as_str()).and_then(qualify) {
                    e["agent"] = Value::String(full);
                    any = true;
                }
            }
            if any {
                patch.insert("bench".into(), bench);
            }
        }
        if let Some(order) = d.get("tab_order").cloned() {
            let mut any = false;
            let order: Vec<Value> = order
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| match v.as_str().and_then(qualify) {
                    Some(full) => {
                        any = true;
                        Value::String(full)
                    }
                    None => v.clone(),
                })
                .collect();
            if any {
                patch.insert("tab_order".into(), Value::Array(order));
            }
        }
        if !patch.is_empty()
            && inner
                .store
                .merge_desk(&project, &person, &Value::Object(patch), true)
                .unwrap_or(false)
        {
            touched.insert(project);
        }
    }
    // And each project's `agents`: the short entry goes, the full one comes.
    let now = crate::store::now_epoch();
    for b in inner.store.boards(false).unwrap_or_default() {
        let mut entries = Vec::new();
        for e in b
            .agents
            .as_ref()
            .and_then(|a| a.as_array())
            .into_iter()
            .flatten()
        {
            if e.get("removed").and_then(|r| r.as_bool()) == Some(true) {
                continue;
            }
            let Some(full) = e.get("agent").and_then(|a| a.as_str()).and_then(qualify) else {
                continue;
            };
            let mut gone = e.clone();
            gone["removed"] = json!(true);
            gone["edited"] = json!(now);
            let mut new = e.clone();
            new["id"] = json!(full);
            new["agent"] = json!(full);
            new["node"] = json!(me);
            new["edited"] = json!(now);
            entries.push(gone);
            entries.push(new);
        }
        if !entries.is_empty()
            && inner
                .store
                .upsert_board_from_console(&json!({ "id": b.id, "agents": entries }))
                .unwrap_or(false)
        {
            touched.insert(b.id.clone());
        }
    }
    changed += touched.len();
    changed
}

#[cfg(test)]
mod desk_tests {
    use super::*;
    use crate::store::{agent_entry, live_agents, panes_and_bench, BusStore, OWNER_DESK};

    #[test]
    fn a_one_person_board_reads_the_same_after_the_split() {
        let s = BusStore::open_in_memory().unwrap();
        let layout = json!({ "kind": "split", "id": "s1", "dir": "row", "sizes": [50, 50], "children": [
            { "kind": "session", "id": "p1", "agent": "a@r@n1" },
            { "kind": "session", "id": "p2", "agent": "b@r@n1" } ] });
        let bench = json!([{ "agent": "c@r@n1", "at": 5.0, "slot": { "parent": "s1", "index": 1, "size": 50 } }]);
        let tabs = json!(["b@r@n1", "a@r@n1"]);
        // A board as a node before J4 wrote it.
        s.upsert_board(
            &serde_json::from_value(json!({
                "id": "p", "name": "P", "layout": layout, "bench": bench, "tab_order": tabs,
                "rail": { "shown": true, "order": 2 }, "updated_at": 3.0,
            }))
            .unwrap(),
        )
        .unwrap();
        let b = s.boards(false).unwrap().remove(0);
        assert!(b.layout.is_null() && b.bench.is_none() && b.tab_order.is_none());
        assert_eq!(
            live_agents(b.agents.as_ref()),
            ["a@r@n1", "b@r@n1", "c@r@n1"]
        );
        // The owner's desk serves what the board held.
        let d = s.desk("p", OWNER_DESK).unwrap();
        assert_eq!(
            (d["layout"].clone(), d["tab_order"].clone()),
            (layout.clone(), tabs)
        );
        assert_eq!(d["rail"]["order"], 2);
        assert_eq!(
            derive_bench(&d["layout"], d.get("bench"), b.agents.as_ref()),
            bench.as_array().unwrap().clone()
        );
    }

    #[test]
    fn two_peoples_desks_on_one_project_stay_apart() {
        let s = BusStore::open_in_memory().unwrap();
        let agents = json!([
            agent_entry("a@r@n1", OWNER_DESK, "owner", 1.0),
            agent_entry("x@r@n2", "ana", "ana", 2.0)
        ]);
        s.upsert_board_from_console(&json!({ "id": "p", "name": "P", "agents": agents }))
            .unwrap();
        let mine = json!({ "kind": "session", "id": "p1", "agent": "a@r@n1" });
        let hers = json!({ "kind": "session", "id": "q1", "agent": "x@r@n2" });
        s.merge_desk("p", OWNER_DESK, &json!({ "layout": mine }), true)
            .unwrap();
        s.merge_desk(
            "p",
            "ana",
            &json!({ "layout": hers, "tab_order": ["x@r@n2"] }),
            true,
        )
        .unwrap();
        let (d1, d2) = (
            s.desk("p", OWNER_DESK).unwrap(),
            s.desk("p", "ana").unwrap(),
        );
        assert_eq!(
            (d1["layout"].clone(), d2["layout"].clone()),
            (mine.clone(), hers.clone())
        );
        assert!(d1.get("tab_order").is_none());
        // Each sees the other's agent on their bench.
        let a = s.boards(false).unwrap().remove(0).agents;
        assert_eq!(
            derive_bench(&d1["layout"], None, a.as_ref())[0]["agent"],
            "x@r@n2"
        );
        assert_eq!(
            derive_bench(&d2["layout"], None, a.as_ref())[0]["agent"],
            "a@r@n1"
        );
        // A peer's older copy of Ana's desk doesn't win; a newer one does.
        let old = json!({ "layout": mine, "stamps": { "layout": 1.0 } });
        assert!(!s.merge_desk("p", "ana", &old, false).unwrap());
        let newer = json!({ "layout": mine, "stamps": { "layout": f64::MAX } });
        assert!(s.merge_desk("p", "ana", &newer, false).unwrap());
        assert_eq!(s.desk("p", OWNER_DESK).unwrap()["layout"], mine);
        assert_eq!(
            panes_and_bench(&s.desk("p", "ana").unwrap()["layout"], None),
            ["a@r@n1"]
        );
    }

    /// The list of projects asks about each one's permissions, holders, and
    /// mesh. None of that may read every project whole again: with 15
    /// projects it took 15 seconds (w-f369).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_projects_row_reads_no_other_project_whole() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::asking::tests::rig_as(t.path(), "contributor");
        let n = &node.inner;
        let b = n.store.boards(false).unwrap().remove(0);
        let reads = || crate::store::FULL_READS.with(|r| r.get());
        let before = reads();
        let y = yours(n, &b).unwrap();
        assert_eq!(y["role"], "contributor");
        assert!(y["apart"].is_object());
        assert!(crate::authz::may_read_project(n, &b.id));
        assert_eq!(reads(), before);
    }
}
