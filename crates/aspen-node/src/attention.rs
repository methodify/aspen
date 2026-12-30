//! Attention for each person (PROPOSALS-2026-12-I Part 2 §5.6, T7): whose
//! mail, prompts, sign-ins, work, and requests a request is about.
//!
//! - Mail to `@operator` is for the owner of the node it is kept on. Mail
//!   to `@person:<handle>` is kept under `person:<id>`, except on that
//!   person's own node, where it is plain `operator`. Each recipient has
//!   its own read state.
//! - **Needs you** shows a person what is theirs: prompts and node-scoped
//!   cards from nodes they own, their mail, sign-in for nodes they own,
//!   work items assigned to them, and requests to projects where they are
//!   owner or builder.
//! - A notice may name a person; one with no person is for whoever owns
//!   the node it was raised on.
//!
//! With one person every viewer is the owner, so everything is as before.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::caller::Caller;
use crate::node::NodeInner;

/// Who a request is for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Viewer {
    /// The person's id, when their certificate names one.
    pub person: Option<String>,
    /// The mesh's owner (before people, everyone of the primary mesh).
    pub mesh_owner: bool,
}

impl Viewer {
    pub fn of(c: &Caller) -> Viewer {
        Viewer {
            person: c.person.as_ref().map(|p| p.id.clone()),
            mesh_owner: c.mesh_owner,
        }
    }

    /// The caller of the request being served, else this node's owner.
    pub fn current(inner: &NodeInner) -> Viewer {
        Viewer::of(&crate::caller::current().unwrap_or_else(|| crate::caller::local(inner)))
    }

    /// [`Viewer::current`], as mesh `mesh` knows them: a person has another
    /// id in each mesh, and may own one and not the next.
    pub fn current_in(inner: &NodeInner, mesh: &str) -> Viewer {
        let here = Viewer::current(inner);
        if inner.mesh().is_none_or(|m| m.mesh_name() == mesh) {
            return here;
        }
        let there = match crate::caller::current().filter(|c| !c.local && !c.owner) {
            Some(c) => crate::holders::peer_in(inner, &c.peer_name(), mesh),
            None => Some(crate::holders::me(inner, mesh)),
        };
        match there {
            // A mesh before people names nobody.
            Some(h) if h.person.is_none() && !h.service => Viewer {
                person: None,
                ..here
            },
            Some(h) => Viewer {
                person: h.person,
                mesh_owner: h.mesh_owner,
            },
            None => Viewer::default(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({ "person": self.person, "mesh_owner": self.mesh_owner })
    }

    fn from_json(v: &Value) -> Viewer {
        Viewer {
            person: v.get("person").and_then(|p| p.as_str()).map(str::to_owned),
            mesh_owner: v
                .get("mesh_owner")
                .and_then(|m| m.as_bool())
                .unwrap_or(false),
        }
    }

    /// Whether the viewer owns `node` (this node's name or a peer's): its
    /// certificate names them, or, with no person on it, they are the
    /// mesh's owner (a mesh before people).
    pub fn owns_node(&self, inner: &NodeInner, node: &str) -> bool {
        let Some(mesh) = inner.mesh() else {
            return self.mesh_owner;
        };
        let person = if node == inner.node_name() {
            mesh.my_person()
        } else {
            mesh.person_of(node)
        };
        match person {
            Some(p) => {
                self.person.as_deref() == Some(p.id.as_str())
                    || (self.mesh_owner && mesh.is_mesh_owner(&p.id))
            }
            None => self.mesh_owner,
        }
    }

    /// Whether the viewer owns this node.
    pub fn owns_here(&self, inner: &NodeInner) -> bool {
        self.owns_node(inner, &inner.node_name())
    }

    /// The bus recipients whose mail the viewer reads on this node.
    pub fn recipients(&self, inner: &NodeInner) -> Vec<String> {
        let mut out = Vec::new();
        if self.owns_here(inner) {
            out.push("operator".to_owned());
        }
        if let Some(p) = &self.person {
            out.push(format!("person:{p}"));
        }
        out
    }

    /// What the viewer sends as on this node: `operator` on their own
    /// node, else `person:<id>`.
    pub fn sender(&self, inner: &NodeInner) -> String {
        match (&self.person, self.owns_here(inner)) {
            (Some(p), false) => format!("person:{p}"),
            _ => "operator".to_owned(),
        }
    }

    /// The assignees that mean the viewer on a work item: `operator` for
    /// the mesh's owner, and `person:<id>`.
    pub fn assignees(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.mesh_owner {
            out.push("operator".to_owned());
        }
        if let Some(p) = &self.person {
            out.push(format!("person:{p}"));
        }
        out
    }

    /// Whether a notice raised on a node the viewer may or may not own is
    /// theirs: one naming a person is that person's; one naming nobody is
    /// the node owner's.
    pub fn sees_notice(&self, person: Option<&str>, owns_node: bool) -> bool {
        match person {
            // `person:<id>`, as notices keep it.
            Some(p) => {
                let id = p.strip_prefix("person:").unwrap_or(p);
                self.person.as_deref() == Some(id)
            }
            None => owns_node,
        }
    }
}

/// The viewer a peer's op is for: the person the asking node names in
/// `for`, when that node speaks for the mesh's owner (it may see
/// everything anyway); otherwise the asking node's own owner.
pub fn viewer_for_op(caller: &Caller, body: &Value) -> Viewer {
    match body.get("for") {
        Some(f) if caller.mesh_owner => Viewer::from_json(f),
        _ => Viewer::of(caller),
    }
}

/// A person's address on the bus, `@person:<handle>`, resolved on this
/// node: `operator` when it is this node's owner, else `person:<id>`.
pub fn resolve_person(inner: &NodeInner, handle: &str) -> Result<String, String> {
    let h = handle.trim().trim_start_matches('@');
    let h = h.strip_prefix("person:").unwrap_or(h);
    let mesh = inner
        .mesh()
        .ok_or_else(|| "people exist only on a mesh".to_owned())?;
    let dir = mesh
        .config
        .read()
        .unwrap()
        .directory()
        .ok_or_else(|| "this mesh has one person; write to @operator".to_owned())?;
    let p = dir
        .people
        .iter()
        .find(|p| p.handle.eq_ignore_ascii_case(h) || p.id == h)
        .ok_or_else(|| format!("no person @person:{h}; `aspen people list` lists them"))?;
    let here = Viewer {
        person: Some(p.id.clone()),
        mesh_owner: p.owner,
    };
    Ok(if here.owns_here(inner) {
        "operator".to_owned()
    } else {
        format!("person:{}", p.id)
    })
}

/// A work item's assignee as stored (§5.6), so that it names the same
/// person on every machine of project `b`: `person:<handle>`,
/// `person:<id>`, or a member's name becomes `person:<id>`, and the owner
/// of the project's mesh `operator`. In a mesh with no owner, `operator`
/// is the caller, or the person whose agent asks. Anything else is kept,
/// without a leading `@`.
pub fn assignee(inner: &NodeInner, b: &crate::store::Board, a: &str) -> Result<String, String> {
    let a = a.trim().trim_start_matches('@');
    let mesh = crate::boards::mesh_of(inner, b);
    if a == "operator" && ownerless(inner, &mesh) {
        return Viewer::current_in(inner, &mesh)
            .person
            .map(|p| format!("person:{p}"))
            .ok_or_else(|| {
                format!("{mesh} has no operator; assign to a person, as person:<name>")
            });
    }
    let Some(h) = a.strip_prefix("person:") else {
        return Ok(a.to_owned());
    };
    let people = people_of(inner, &b.id, &mesh);
    if people.is_empty() {
        return Err("this mesh has one person; assign to operator".to_owned());
    }
    let one = |is_it: &dyn Fn(&Someone) -> bool| {
        let mut l = people.iter().filter(|p| is_it(p));
        l.next().filter(|_| l.next().is_none())
    };
    let handle = |p: &Someone| {
        p.handle
            .as_deref()
            .is_some_and(|x| x.eq_ignore_ascii_case(h))
    };
    // An id first: nobody can take another's by their name.
    let p = one(&|p| p.id == h)
        .or_else(|| one(&handle))
        .or_else(|| one(&|p| p.name.to_lowercase() == h.to_lowercase()))
        .ok_or_else(|| {
            let known: Vec<String> = people
                .iter()
                .map(|p| format!("person:{} ({})", p.id, p.name))
                .collect();
            format!(
                "no one person is @person:{h} on \u{201c}{}\u{201d}. It has {}",
                b.name,
                known.join(", ")
            )
        })?;
    Ok(if p.owner {
        "operator".to_owned()
    } else {
        format!("person:{}", p.id)
    })
}

/// Whether mesh `mesh` has no owner, as an organization's: `operator` is
/// nobody there, so a work item names a person.
pub(crate) fn ownerless(inner: &NodeInner, mesh: &str) -> bool {
    inner
        .mesh()
        .and_then(|m| m.cert_for(mesh))
        .and_then(|c| c.body())
        .is_some_and(|b| b.owner.is_none())
}

/// Someone an item on a project can be for.
struct Someone {
    id: String,
    name: String,
    handle: Option<String>,
    owner: bool,
}

/// The people of a project's mesh that this node knows: those in the
/// mesh's directory, and those on the project's role list.
fn people_of(inner: &NodeInner, project: &str, mesh: &str) -> Vec<Someone> {
    let Some(c) = inner
        .mesh()
        .and_then(|m| m.configs().into_iter().find(|c| c.mesh == mesh))
    else {
        return Vec::new();
    };
    let mut out: Vec<Someone> = c
        .directory()
        .into_iter()
        .flat_map(|d| d.people)
        .map(|p| Someone {
            id: p.id,
            name: p.name,
            handle: Some(p.handle),
            owner: p.owner,
        })
        .collect();
    for m in c.role_list(project).into_iter().flat_map(|l| l.members) {
        if !out.iter().any(|p| p.id == m.person) {
            out.push(Someone {
                id: m.person,
                name: m.name,
                handle: None,
                owner: false,
            });
        }
    }
    out
}

/// The people work can be for on each project the caller may read whose
/// people aren't the first mesh's directory, for the console to offer and
/// to name. `operator`: whom that is there: `you`, `owner` for the owner of
/// the project's mesh, or null when it has none.
pub fn project_people(inner: &NodeInner) -> Vec<Value> {
    let read = crate::authz::Cap::ProjectRead;
    let first = inner.mesh().map(|m| m.mesh_name());
    crate::boards::project_meshes(inner)
        .into_iter()
        .filter(|(_, mesh)| first.as_ref().is_some_and(|f| f != mesh) || ownerless(inner, mesh))
        .filter(|(id, _)| crate::library::may(inner, id, read).is_ok())
        .map(|(id, mesh)| {
            let l = people_of(inner, &id, &mesh);
            let l: Vec<Value> = l
                .iter()
                .map(|p| json!({ "id": p.id, "name": p.name }))
                .collect();
            let operator = match () {
                _ if ownerless(inner, &mesh) => None,
                _ if Viewer::current_in(inner, &mesh).mesh_owner => Some("you"),
                _ => Some("owner"),
            };
            json!({ "id": id, "people": l, "operator": operator })
        })
        .collect()
}

/// Whom an item is for, as every machine of its project should read it.
/// `operator` in a mesh with no owner, which older nodes write,
/// means the person who wrote the item last.
pub(crate) fn meant(inner: &NodeInner, mesh: &str, w: &crate::work::WorkItem) -> Option<String> {
    let a = w.assignee.clone()?;
    if a != "operator" || !ownerless(inner, mesh) {
        return Some(a);
    }
    Some(writer(inner, mesh, w).map_or(a, |id| format!("person:{id}")))
}

/// The id in mesh `mesh` of the person who changed an item last.
fn writer(inner: &NodeInner, mesh: &str, w: &crate::work::WorkItem) -> Option<String> {
    let by = w.edited_by.as_ref()?;
    let known = people_of(inner, &w.project, mesh);
    if known.iter().any(|p| p.id == by.person) {
        return Some(by.person.clone());
    }
    if by.node == inner.node_name() {
        crate::holders::me(inner, mesh).person
    } else {
        crate::holders::peer_in(inner, &by.node, mesh).and_then(|h| h.person)
    }
}

/// Whether `operator`, in a note by `by` on item `w`, is viewer `v` of the
/// project's mesh: its owner, or, with no owner, the person whose agent
/// wrote the note.
pub(crate) fn named_in_note(
    inner: &NodeInner,
    b: &crate::store::Board,
    v: &Viewer,
    w: &crate::work::WorkItem,
    by: &str,
) -> bool {
    let mesh = crate::boards::mesh_of(inner, b);
    if !ownerless(inner, &mesh) {
        return v.mesh_owner;
    }
    // A note names its agent without the node. The project says whose it
    // is, unless two people have one of that name.
    let key = |a: &str| a.split('@').take(2).collect::<Vec<_>>().join("@");
    let entries = b.agents.as_ref().and_then(|a| a.as_array());
    let mut whose: Vec<&str> = entries
        .into_iter()
        .flatten()
        .filter(|e| e["agent"].as_str().is_some_and(|a| key(a) == key(by)))
        .filter_map(|e| e["person"].as_str())
        .collect();
    whose.sort_unstable();
    whose.dedup();
    let asks = match whose[..] {
        [one] => Some(one.to_owned()),
        _ => writer(inner, &mesh, w),
    };
    asks.is_some() && asks == v.person
}

/// Whom an agent asks for what takes an administrator of the project: its
/// own person when they are one, else the mesh's owner, else, in a mesh
/// with no owner, the first on the role list who is.
pub(crate) fn administrator(inner: &NodeInner, b: &crate::store::Board) -> Option<String> {
    let mesh = crate::boards::mesh_of(inner, b);
    let v = Viewer::current_in(inner, &mesh);
    let cap = crate::authz::Cap::ProjectAdmin;
    if let Some(p) = v.person.as_ref().filter(|_| !v.mesh_owner) {
        if crate::library::may(inner, &b.id, cap).is_ok() {
            return Some(format!("person:{p}"));
        }
    }
    if !ownerless(inner, &mesh) {
        return Some("operator".to_owned());
    }
    let c = inner
        .mesh()?
        .configs()
        .into_iter()
        .find(|c| c.mesh == mesh)?;
    let l = c.role_list(&b.id)?;
    let now = crate::store::now_epoch() as u64;
    let m = l
        .members
        .iter()
        .find(|m| l.allows(&m.person, cap.name(), now))?;
    Some(format!("person:{}", m.person))
}

/// A mail row's sender as `v` should read it: `operator` on a node the
/// viewer doesn't own is that node's owner, so it becomes their
/// `person:<id>`, and a reply reaches them.
pub fn sender_for(inner: &NodeInner, v: &Viewer, sender: &str) -> String {
    if sender == "operator" && !v.owns_here(inner) {
        if let Some(p) = inner.mesh().and_then(|m| m.my_person()) {
            return format!("person:{}", p.id);
        }
    }
    sender.to_owned()
}

/// [`sender_for`] on a mail row's JSON.
pub fn fix_sender(inner: &NodeInner, v: &Viewer, m: &mut Value) {
    if let Some(snd) = m.get("sender").and_then(|s| s.as_str()) {
        let fixed = sender_for(inner, v, snd);
        m["sender"] = json!(fixed);
    }
}

/// A sender for a person to read: a person's name, this node's owner's
/// name for `operator`, else `@sender`.
pub fn sender_display(inner: &NodeInner, sender: &str) -> String {
    if sender == "operator" {
        return inner
            .mesh()
            .and_then(|m| m.my_person())
            .map(|p| p.name)
            .unwrap_or_else(|| crate::caller::owner_name(inner));
    }
    person_name(inner, sender).unwrap_or_else(|| format!("@{sender}"))
}

/// The name of a `person:<id>` that an item on `project` is for.
pub(crate) fn name_on(inner: &NodeInner, project: &str, key: &str) -> Option<String> {
    let id = key.strip_prefix("person:")?;
    let mesh = crate::boards::project_mesh(inner, project)?;
    let l = people_of(inner, project, &mesh);
    l.into_iter().find(|p| p.id == id).map(|p| p.name)
}

/// A person's name for a `person:<id>` key, from the directory.
pub fn person_name(inner: &NodeInner, key: &str) -> Option<String> {
    let id = key.strip_prefix("person:")?;
    let mesh = inner.mesh()?;
    let dir = mesh.config.read().unwrap().directory()?;
    dir.people.into_iter().find(|p| p.id == id).map(|p| p.name)
}

/// What needs `v` on this node: prompts, adoptions, memory conflicts, and
/// trust-class cards when they own it, and their mail either way.
pub fn needs_here(node: &crate::node::Node, v: &Viewer) -> Value {
    let inner = &node.inner;
    let mine = v.owns_here(inner);
    let prompts: Vec<Value> = if mine {
        node.open_prompts()
            .into_iter()
            .map(|(agent, p)| {
                json!({
                    "agent": agent, "request_id": p.request_id,
                    "tool_name": p.tool_name, "input": p.input,
                    "suggestions": p.suggestions, "asked_at": p.asked_at,
                    "is_question": p.is_question,
                    "prompt_kind": p.prompt_kind, "tool_kind": p.tool_kind,
                    "decisions": p.decisions, "questions": p.questions,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let inbox: Vec<Value> = v
        .recipients(inner)
        .iter()
        .flat_map(|r| inner.store.pending_for(r).unwrap_or_default())
        .map(|m| {
            json!({
                "id": m.id, "sender": sender_for(inner, v, &m.sender), "recipient": m.recipient,
                "to_display": m.to_display, "urgency": m.urgency,
                "body": m.body, "thread": m.thread, "record": m.record_ref,
                "created_at": m.created_at,
            })
        })
        .collect();
    let (adoptions, memory, trust) = if mine {
        (
            inner
                .store
                .adoptions(true)
                .unwrap_or_default()
                .iter()
                .map(crate::adoption::adoption_json)
                .collect::<Vec<_>>(),
            crate::memory::conflicts(inner),
            crate::authz::trust_unseen(inner),
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };
    json!({
        "prompts": prompts, "inbox": inbox, "adoptions": adoptions,
        "memory": memory, "trust": trust,
        // This node filtered for the viewer (an older node didn't).
        "for_viewer": true,
    })
}

/// Work items assigned to the caller that aren't done, from every project
/// they may read. Each is asked in its project's mesh.
pub fn assigned_work(inner: &Arc<NodeInner>) -> Vec<Value> {
    let meshes = crate::boards::project_meshes(inner);
    let mut yours: HashMap<&str, Vec<String>> = HashMap::new();
    for m in meshes.values() {
        yours
            .entry(m)
            .or_insert_with(|| Viewer::current_in(inner, m).assignees());
    }
    inner
        .store
        .work_items(None)
        .unwrap_or_default()
        .into_iter()
        .filter(|w| !w.deleted && w.status != "done")
        .filter_map(|mut w| {
            let mesh = meshes.get(&w.project)?;
            w.assignee = meant(inner, mesh, &w);
            let you = yours.get(mesh.as_str())?;
            you.contains(w.assignee.as_ref()?).then_some(w)
        })
        .map(|w| with_project_name(inner, json!(w), &w.project))
        .collect()
}

/// Open requests to projects where the caller is owner or builder (§5.6),
/// as each project's mesh knows them. A mesh's owner is owner of every
/// project in it.
pub fn open_requests(inner: &Arc<NodeInner>) -> Vec<Value> {
    let meshes = crate::boards::project_meshes(inner);
    let mut viewers: HashMap<&str, Viewer> = HashMap::new();
    for m in meshes.values() {
        viewers
            .entry(m)
            .or_insert_with(|| Viewer::current_in(inner, m));
    }
    let lists = inner.mesh().map(|m| m.role_lists()).unwrap_or_default();
    let may = |project: &str| {
        let Some(v) = meshes.get(project).and_then(|m| viewers.get(m.as_str())) else {
            return false;
        };
        v.mesh_owner
            || v.person.as_deref().is_some_and(|p| {
                lists
                    .iter()
                    .find(|l| l.project == project)
                    .and_then(|l| l.role_of(p))
                    .is_some_and(|r| r == "owner" || r == "builder")
            })
    };
    inner
        .store
        .work_items(None)
        .unwrap_or_default()
        .into_iter()
        .filter(|w| !w.deleted && w.kind == crate::work::REQUEST)
        .filter(|w| w.request().is_some_and(|r| r.state == "open"))
        .filter(|w| may(&w.project))
        .map(|w| with_project_name(inner, json!(w), &w.project))
        .collect()
}

fn with_project_name(inner: &NodeInner, mut v: Value, project: &str) -> Value {
    if let Some(b) = inner
        .store
        .boards(false)
        .unwrap_or_default()
        .into_iter()
        .find(|b| b.id == project)
    {
        v["project_name"] = json!(b.name);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_viewer_sees_their_own_notices() {
        let ana = Viewer {
            person: Some("p-ana".into()),
            mesh_owner: false,
        };
        let owner = Viewer {
            person: Some("p-bryon".into()),
            mesh_owner: true,
        };
        // A notice for nobody is the node owner's.
        assert!(owner.sees_notice(None, true));
        assert!(!ana.sees_notice(None, false));
        assert!(ana.sees_notice(None, true));
        // A notice for a person is theirs wherever it was raised.
        assert!(ana.sees_notice(Some("person:p-ana"), false));
        assert!(!owner.sees_notice(Some("person:p-ana"), true));
        assert!(!ana.sees_notice(Some("person:p-bryon"), true));
        assert!(owner.sees_notice(Some("person:p-bryon"), false));
    }

    #[test]
    fn assignees_name_the_viewer() {
        let owner = Viewer {
            person: None,
            mesh_owner: true,
        };
        assert_eq!(owner.assignees(), vec!["operator".to_string()]);
        let ana = Viewer {
            person: Some("p-ana".into()),
            mesh_owner: false,
        };
        assert_eq!(ana.assignees(), vec!["person:p-ana".to_string()]);
    }

    #[test]
    fn a_peer_names_someone_else_only_for_the_owner() {
        let body = json!({ "for": { "person": "p-ana", "mesh_owner": false } });
        let owners = Caller {
            owner: true,
            mesh_owner: true,
            ..Default::default()
        };
        assert_eq!(
            viewer_for_op(&owners, &body).person.as_deref(),
            Some("p-ana")
        );
        let anas = Caller {
            person: Some(aspen_wire::identity::Person {
                id: "p-ana".into(),
                name: "Ana".into(),
            }),
            ..Default::default()
        };
        let claim = json!({ "for": { "person": "p-bryon", "mesh_owner": true } });
        let v = viewer_for_op(&anas, &claim);
        assert_eq!(v.person.as_deref(), Some("p-ana"));
        assert!(!v.mesh_owner);
    }
}
