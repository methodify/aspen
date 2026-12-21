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

/// A work item's assignee as stored (§5.6): `person:<handle>` or
/// `person:<id>` becomes `person:<id>`, the mesh's owner `operator`;
/// anything else is kept, without a leading `@`.
pub fn assignee(inner: &NodeInner, a: &str) -> Result<String, String> {
    let a = a.trim().trim_start_matches('@');
    let Some(h) = a.strip_prefix("person:") else {
        return Ok(a.to_owned());
    };
    let dir = inner
        .mesh()
        .and_then(|m| m.config.read().unwrap().directory())
        .ok_or_else(|| "this mesh has one person; assign to operator".to_owned())?;
    let p = dir
        .people
        .iter()
        .find(|p| p.handle.eq_ignore_ascii_case(h) || p.id == h)
        .ok_or_else(|| format!("no person @person:{h}; `aspen people list` lists them"))?;
    Ok(if p.owner {
        "operator".to_owned()
    } else {
        format!("person:{}", p.id)
    })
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

/// Work items assigned to `v` that aren't done, from every project they
/// may read.
pub fn assigned_work(inner: &Arc<NodeInner>, v: &Viewer) -> Vec<Value> {
    let keys = v.assignees();
    inner
        .store
        .work_items(None)
        .unwrap_or_default()
        .into_iter()
        .filter(|w| !w.deleted && w.status != "done")
        .filter(|w| w.assignee.as_ref().is_some_and(|a| keys.contains(a)))
        .map(|w| with_project_name(inner, json!(w), &w.project))
        .collect()
}

/// Open requests to projects where `v` is owner or builder (§5.6). The
/// mesh's owner is owner of every project.
pub fn open_requests(inner: &Arc<NodeInner>, v: &Viewer) -> Vec<Value> {
    let lists = inner.mesh().map(|m| m.role_lists()).unwrap_or_default();
    let may = |project: &str| {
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
