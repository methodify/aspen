//! Who an API request comes from, as this node worked it out
//! (PROPOSALS-2026-12-I Part 2 §5.2). The API's auth middleware sets it
//! for the length of a request, and so does the op dispatcher for a peer's
//! request; code below reads it with [`current`] and records it with
//! [`by`].
//!
//! A person is `owner` for the mesh's owner. Anyone else is the person a
//! version 2 certificate names (Part 2 T4), by id, or `owner@<node>` for a
//! version 1 node of another mesh. The owner's name comes from `aspen
//! config owner-name`, else git's `user.name`, else the login name.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::node::NodeInner;

/// The caller of the request being served.
#[derive(Clone, Debug, Default)]
pub struct Caller {
    /// The console a request came from, over its link or with a token it
    /// was minted over that link. `None` for the node token, the CLI, and
    /// a peer node's op.
    pub console: Option<String>,
    /// The caller is this node's owner: the person its certificate names,
    /// or, before people, every console and node of its primary mesh.
    pub owner: bool,
    /// The caller is the mesh's owner, who is owner of every project
    /// (§5.3). Before people, the same as `owner` on the primary mesh.
    pub mesh_owner: bool,
    /// The request came with this node's own token (the CLI, a shell on
    /// the machine, an agent's tools), not over a link or a console token.
    pub local: bool,
    /// The node the request came from: this node for the API, the peer
    /// for a peer's op.
    pub node: String,
    /// The person's name, for display.
    pub name: String,
    /// The person the link's version 2 certificate names, when it isn't
    /// the owner.
    pub person: Option<aspen_wire::identity::Person>,
    /// The serial of that certificate.
    pub serial: Option<String>,
    /// An administrator's console, on a machine of its organization's
    /// (`MeshState::admin_console`, w-19a1).
    pub admin: bool,
}

/// Who made a change, as recorded on it (§5.2): the person, the console,
/// and the node it came from. Shown, never trusted from another node.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct By {
    /// The person's id: `owner` until people exist (T4), `owner@<node>` for
    /// another mesh's node.
    pub person: String,
    /// Their name, for display.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console: Option<String>,
    pub node: String,
    /// The certificate it came over (T4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
}

impl Caller {
    /// The peer that asked: the console for a console's op (whose `node`
    /// is this node), else the node.
    pub fn peer_name(&self) -> String {
        self.console.clone().unwrap_or_else(|| self.node.clone())
    }

    /// Who an administrator's console asks for, on an update's record: its
    /// person, as the certificate names them. None for any other caller.
    pub fn administrator(&self) -> Option<String> {
        self.admin
            .then(|| format!("{}, administrator", self.by().name))
    }

    pub fn by(&self) -> By {
        By {
            person: match (&self.person, self.mesh_owner) {
                (_, true) => "owner".into(),
                (Some(p), false) => p.id.clone(),
                (None, false) => format!("owner@{}", self.node),
            },
            name: match (&self.person, self.mesh_owner) {
                (Some(p), false) => p.name.clone(),
                _ => self.name.clone(),
            },
            console: self.console.clone(),
            node: self.node.clone(),
            serial: self.serial.clone(),
        }
    }
}

/// Who a change is by: the caller of the request being served, else this
/// node's owner on this node (an agent's own write, a timer).
pub fn by(inner: &NodeInner) -> By {
    current()
        .map(|c| c.by())
        .unwrap_or_else(|| local(inner).by())
}

/// [`by`], as mesh `mesh` knows them: for a record of a project there, whose
/// other machines judge it by the person's id in that mesh.
pub fn by_in(inner: &NodeInner, mesh: &str) -> By {
    let by = by(inner);
    let Some(st) = inner.mesh().filter(|m| m.mesh_name() != mesh) else {
        return by;
    };
    if let Some(c) = current().filter(|c| !c.local && !c.owner) {
        return match for_peer_in(inner, &c.peer_name(), mesh) {
            Some(there) => Caller {
                console: c.console,
                node: c.node,
                ..there
            }
            .by(),
            None => by,
        };
    }
    // This node's own person.
    let Some(cert) = st.cert_for(mesh) else {
        return by;
    };
    let body = cert.body();
    let serial = body.as_ref().map(|b| b.serial.clone());
    match body.and_then(|b| b.person.filter(|p| b.owner.as_ref() != Some(&p.id))) {
        Some(p) => By {
            person: p.id,
            name: p.name,
            serial,
            ..by
        },
        None => By {
            person: "owner".into(),
            name: owner_name(inner),
            serial,
            ..by
        },
    }
}

/// Who a bus row's sender speaks for: the owner of the node it came from
/// (the sender was qualified with that node on arrival, §5.2).
pub fn by_sender(inner: &NodeInner, sender: &str) -> By {
    let me = inner.node_name();
    let node = crate::addr::home_node(sender).unwrap_or(&me).to_owned();
    if node == me {
        return Caller {
            local: false,
            ..local(inner)
        }
        .by();
    }
    let mesh = inner.mesh();
    let owner = mesh.as_ref().map(|m| m.same_owner(&node)).unwrap_or(true);
    let mesh_owner = mesh
        .as_ref()
        .map(|m| m.mesh_owner_peer(&node))
        .unwrap_or(true);
    let person = mesh.as_ref().and_then(|m| m.person_of(&node));
    Caller {
        console: None,
        owner,
        mesh_owner,
        local: false,
        name: if mesh_owner {
            owner_name(inner)
        } else if let Some(p) = &person {
            p.name.clone()
        } else {
            format!("the owner of {node}")
        },
        node,
        person,
        serial: None,
        admin: false,
    }
    .by()
}

/// Who asks for an update, as recorded on it: the administrator whose
/// console asks, else `other`.
pub fn asks(other: &str) -> String {
    current()
        .and_then(|c| c.administrator())
        .unwrap_or_else(|| other.to_owned())
}

/// This node's owner on this node, with no console.
/// On a node another person was certified for, that person, who isn't
/// the mesh's owner.
pub fn local(inner: &NodeInner) -> Caller {
    let mesh = inner.mesh();
    let person = mesh.as_ref().and_then(|m| m.my_person());
    // A `service` certificate (a project home) names no person, like a
    // node from before people, but speaks for no one: not the mesh's
    // owner (Proposal J §4.2).
    let service = mesh
        .as_ref()
        .and_then(|m| m.my_cert())
        .is_some_and(|c| c.kind() == "service");
    let mesh_owner = match (&mesh, &person) {
        (Some(m), Some(p)) => m.is_mesh_owner(&p.id),
        _ => !service,
    };
    Caller {
        console: None,
        owner: true,
        mesh_owner,
        local: true,
        node: inner.node_name(),
        name: match (&person, mesh_owner) {
            (Some(p), false) => p.name.clone(),
            _ => owner_name(inner),
        },
        person,
        serial: mesh
            .as_ref()
            .and_then(|m| m.my_cert())
            .and_then(|c| c.body())
            .map(|b| b.serial),
        admin: false,
    }
}

/// The caller for a request over a link from `peer`: a console (then the
/// request is served on this node) or a peer node. Who it is comes from
/// the link's certificate (§5.2 table).
pub fn for_peer(inner: &NodeInner, peer: &str, console: bool) -> Caller {
    let mesh = inner.mesh();
    let owner = mesh.as_ref().map(|m| m.same_owner(peer)).unwrap_or(true);
    let mesh_owner = mesh
        .as_ref()
        .map(|m| m.mesh_owner_peer(peer))
        .unwrap_or(true);
    let person = mesh.as_ref().and_then(|m| m.person_of(peer));
    let serial = mesh.as_ref().and_then(|m| m.serial_of(peer));
    Caller {
        console: console.then(|| peer.to_owned()),
        owner,
        mesh_owner,
        local: false,
        node: if console {
            inner.node_name()
        } else {
            peer.to_owned()
        },
        name: if mesh_owner {
            owner_name(inner)
        } else if let Some(p) = &person {
            p.name.clone()
        } else {
            format!("the owner of {peer}")
        },
        person,
        serial,
        admin: console && mesh.as_ref().is_some_and(|m| m.admin_console(peer)),
    }
}

/// [`for_peer`] for a node, as its certificate in mesh `mesh` names it.
/// None when it isn't in that mesh, where it is nobody.
pub fn for_peer_in(inner: &NodeInner, peer: &str, mesh: &str) -> Option<Caller> {
    let base = for_peer(inner, peer, false);
    let Some(st) = inner.mesh() else {
        return Some(base);
    };
    let body = st.peer_cert_in(peer, mesh).map(|c| c.body());
    if body.is_none() && !st.only_linked_in(peer, mesh) {
        return None;
    }
    let body = body.flatten();
    let mesh_owner = st.owner_peer_in(peer, mesh);
    let person = body.as_ref().and_then(|b| b.person.clone());
    Some(Caller {
        owner: mesh == st.mesh_name() && base.owner,
        mesh_owner,
        name: match &person {
            _ if mesh_owner => owner_name(inner),
            Some(p) => p.name.clone(),
            None => format!("the owner of {peer}"),
        },
        person,
        serial: body.map(|b| b.serial),
        ..base
    })
}

static OWNER: Mutex<Option<(std::time::Instant, String)>> = Mutex::new(None);

/// The name was changed: read it again next time.
pub fn forget_owner_name() {
    *OWNER.lock().unwrap() = None;
}

/// The owner's name: `aspen config owner-name`, else git's `user.name`,
/// else the login name. Read again at most once a minute.
pub fn owner_name(inner: &NodeInner) -> String {
    if let Some((at, n)) = OWNER.lock().unwrap().as_ref() {
        if at.elapsed() < std::time::Duration::from_secs(60) {
            return n.clone();
        }
    }
    let set = inner
        .data_dir
        .as_deref()
        .and_then(|d| crate::settings::load(d).owner_name)
        .filter(|n| !n.trim().is_empty());
    let name = set
        .or_else(git_user_name)
        .or_else(|| {
            std::env::var("USER")
                .ok()
                .or_else(|| std::env::var("USERNAME").ok())
        })
        .unwrap_or_else(|| "operator".into());
    *OWNER.lock().unwrap() = Some((std::time::Instant::now(), name.clone()));
    name
}

fn git_user_name() -> Option<String> {
    let out = crate::gitstate::quiet_command("git")
        .args(["config", "--global", "user.name"])
        .output()
        .ok()?;
    let n = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !n.is_empty()).then_some(n)
}

tokio::task_local! {
    static CALLER: Caller;
}

/// Run `f` as `caller`.
pub async fn scope<F: std::future::Future>(caller: Caller, f: F) -> F::Output {
    CALLER.scope(caller, f).await
}

/// [`scope`] for work on a blocking thread.
pub fn scope_sync<R>(caller: Caller, f: impl FnOnce() -> R) -> R {
    CALLER.sync_scope(caller, f)
}

/// The caller of the request being served, if this runs inside one.
pub fn current() -> Option<Caller> {
    CALLER.try_with(|c| c.clone()).ok()
}

/// Whether this node may forward the current request to a peer. A node
/// speaks only for its owner, so it forwards a console's request only when
/// the console is the owner's; anyone else's console connects to that node
/// itself, where its own person is checked (§5.2, Proxying).
pub fn may_forward() -> Result<(), String> {
    may_forward_as(current().as_ref())
}

fn may_forward_as(c: Option<&Caller>) -> Result<(), String> {
    match c {
        Some(Caller {
            console: Some(console),
            owner: false,
            ..
        }) => Err(format!(
            "this node forwards only its owner's requests; connect {console} to that node directly"
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owners_console_is_forwarded() {
        assert!(may_forward_as(None).is_ok());
        let cli = Caller::default();
        assert!(may_forward_as(Some(&cli)).is_ok());
        let mine = Caller {
            console: Some("console-a".into()),
            owner: true,
            ..Default::default()
        };
        assert!(may_forward_as(Some(&mine)).is_ok());
        let theirs = Caller {
            console: Some("console-b".into()),
            owner: false,
            ..Default::default()
        };
        assert!(may_forward_as(Some(&theirs))
            .unwrap_err()
            .contains("directly"));
    }

    #[tokio::test]
    async fn the_scope_carries_the_caller() {
        assert!(current().is_none());
        let c = Caller {
            console: Some("console-x".into()),
            owner: false,
            mesh_owner: false,
            local: false,
            node: "mac".into(),
            name: "Ana".into(),
            person: None,
            serial: None,
            admin: false,
        };
        let seen = scope(c, async { current() }).await;
        let seen = seen.unwrap();
        assert_eq!(seen.console.as_deref(), Some("console-x"));
        assert_eq!(seen.by().person, "owner@mac");
        assert!(may_forward().is_ok());
    }

    #[test]
    fn a_named_person_is_recorded_by_id_with_the_serial() {
        let c = Caller {
            console: Some("console-ana".into()),
            owner: false,
            mesh_owner: false,
            local: false,
            node: "mac".into(),
            name: "x".into(),
            person: Some(aspen_wire::identity::Person {
                id: "p-ana".into(),
                name: "Ana Ruiz".into(),
            }),
            serial: Some("s1".into()),
            admin: false,
        };
        let b = c.by();
        assert_eq!((b.person.as_str(), b.name.as_str()), ("p-ana", "Ana Ruiz"));
        assert_eq!(b.serial.as_deref(), Some("s1"));
        // The owner stays `owner`, whatever the certificate's id.
        let o = Caller {
            owner: true,
            mesh_owner: true,
            ..c
        };
        assert_eq!(o.by().person, "owner");
    }
}
