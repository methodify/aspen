//! One authorization table for every API route, mesh op, and agent tool
//! (PROPOSALS-2026-12-I Part 2 §5.3, T3).
//!
//! Each route and op maps to a [`Need`]: the rule a caller must meet, and
//! the capability class the old mesh policies (`full`, `observe`) know it
//! by. Four places check it:
//!
//! 1. The API's route middleware, on the matched route template. A route
//!    with no entry is refused, and a test fails when a route lacks one.
//!    The `http` op and console tokens come through the same middleware.
//! 2. The op dispatcher, for a peer's or a console's op.
//! 3. Agent tools, checked as the agent's owner: the owner of its node.
//! 4. Merging replicated records (T5).
//!
//! What a caller may do (§5.3):
//!
//! - The node's owner, from any of their consoles or nodes: everything.
//! - Anyone else, on a mesh with policy `roles`: what their role on the
//!   project allows. Role lists come in T5; until then a project with no
//!   list allows only the owner, so another person gets [`Rule::MeshMember`]
//!   entries only. Node-scoped writes are never allowed for another person.
//! - Anyone else, on a mesh that hasn't upgraded: its policy as before.
//!   `full` allows everything but starting agents, and `observe` allows
//!   reads.
//!
//! Trust-class entries (signing in, moving an agent to another repo, adding
//! repos, and the rest of the old Trust class) need the node's owner, and
//! each one done from a console or a peer raises a notice that every
//! console of the owner sees, and a card in **Needs you**.

use std::sync::Arc;

use crate::caller::Caller;
use crate::node::NodeInner;

/// What an op does to this node, as the old mesh policies class it
/// (MESHES.md §capabilities). `full` allows every class, `observe` only
/// [`Capability::Observe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    Observe,
    Control,
    Spawn,
    Trust,
}

/// What a role on a project allows (T5 gives people roles).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cap {
    /// See the project, its agents, and their work.
    Read,
    /// Message its agents and post to the project.
    Message,
    /// Change its work, files, and agents' settings.
    Write,
    /// Rename, delete, or move agents, and change the project itself.
    Manage,
}

/// Who may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// The capability on the project the route or op is about.
    Project(Cap),
    /// The caller's own agent, or the capability on its project.
    OwnAgentOr(Cap),
    /// The node's owner only.
    NodeOwner,
    /// Anyone this mesh admits.
    MeshMember,
    /// The node's own token, from a shell on the machine: certify, people,
    /// roles, upgrade (§5.3: shell-only steps stay shell-only).
    Shell,
}

/// What a route, op, or tool needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Need {
    pub rule: Rule,
    pub class: Capability,
}

impl Need {
    pub fn trust(&self) -> bool {
        self.class == Capability::Trust
    }
}

const fn obs(rule: Rule) -> Need {
    Need {
        rule,
        class: Capability::Observe,
    }
}
const fn ctl(rule: Rule) -> Need {
    Need {
        rule,
        class: Capability::Control,
    }
}
const TRUST: Need = Need {
    rule: Rule::NodeOwner,
    class: Capability::Trust,
};
const SPAWN: Need = Need {
    rule: Rule::NodeOwner,
    class: Capability::Spawn,
};

use Cap::*;
use Rule::*;

const PR: Need = obs(Project(Read));
const AR: Need = obs(OwnAgentOr(Read));
const AM: Need = ctl(OwnAgentOr(Message));
const AW: Need = ctl(OwnAgentOr(Write));
const AX: Need = ctl(OwnAgentOr(Manage));
const NR: Need = obs(NodeOwner);
const NW: Need = ctl(NodeOwner);
const MR: Need = obs(MeshMember);

/// Every API route, by method and template (without `/api`).
pub const ROUTES: &[(&str, &str, Need)] = &[
    ("GET", "/node", MR),
    ("GET", "/ping", MR),
    ("GET", "/agents", PR),
    ("POST", "/agents", SPAWN),
    ("POST", "/agents/{name}/message", AM),
    ("POST", "/agents/{name}/interrupt", AM),
    ("POST", "/agents/{name}/limit/continue", AM),
    ("GET", "/agents/{name}/queue", AR),
    ("POST", "/agents/{name}/queue", AM),
    ("POST", "/agents/{name}/permission/{request_id}", AW),
    ("DELETE", "/agents/{name}", AX),
    ("POST", "/agents/{name}/revive", AX),
    ("GET", "/agents/{name}/artifacts", AR),
    ("GET", "/agents/{name}/activities", AR),
    ("GET", "/agents/{name}/workflows/{run}", AR),
    ("GET", "/activities", PR),
    ("GET", "/notices", NR),
    ("GET", "/push/vapid", MR),
    ("GET", "/push/subscriptions", NR),
    ("POST", "/push/subscribe", NW),
    ("DELETE", "/push/subscribe", NW),
    ("POST", "/push/test", NW),
    ("GET", "/usage", NR),
    ("GET", "/replicas", NR),
    ("POST", "/memory/resolve", NW),
    ("POST", "/mesh/{node}/evacuate", NW),
    ("GET", "/harness-defaults", NR),
    ("PUT", "/harness-defaults", NW),
    ("DELETE", "/harness-defaults", NW),
    ("GET", "/templates", NR),
    ("GET", "/library/skills", NR),
    ("PUT", "/library/skills/{id}", NW),
    ("DELETE", "/library/skills/{id}", NW),
    ("PUT", "/templates/{id}", NW),
    ("DELETE", "/templates/{id}", NW),
    ("POST", "/templates/{id}/spawn", SPAWN),
    ("GET", "/agents/{name}/move/preflight", AR),
    ("GET", "/agents/{name}/replica", AR),
    ("GET", "/agents/{name}/usage", AR),
    ("GET", "/agents/{name}/subagent/{id}", AR),
    ("POST", "/agents/{name}/move", NW),
    ("GET", "/agents/{name}/move-repo", NR),
    ("POST", "/agents/{name}/move-repo", TRUST),
    ("GET", "/plugins", NR),
    ("POST", "/plugins/sync", NW),
    ("PUT", "/plugins/marketplaces/{name}", NW),
    ("DELETE", "/plugins/marketplaces/{name}", NW),
    ("PUT", "/plugins/rules/{id}", NW),
    ("DELETE", "/plugins/rules/{id}", NW),
    ("GET", "/plugins/effective", NR),
    ("GET", "/plugins/status", NR),
    ("POST", "/plugins/inspect", NW),
    ("PUT", "/plugins/library/{marketplace}/{plugin}", NW),
    ("DELETE", "/plugins/library/{marketplace}/{plugin}", NW),
    ("POST", "/plugins/marketplaces/{name}/library", NW),
    ("GET", "/boards", PR),
    ("PUT", "/boards/{id}", ctl(Project(Manage))),
    ("DELETE", "/boards/{id}", ctl(Project(Manage))),
    ("POST", "/agents/{name}/export", AX),
    ("POST", "/sessions/import", NW),
    ("GET", "/agents/{name}/file", AR),
    ("GET", "/agents/{name}/files", AR),
    ("POST", "/agents/{name}/roots", TRUST),
    ("DELETE", "/agents/{name}/roots", TRUST),
    ("GET", "/agents/{name}/files/recent", AR),
    ("GET", "/agents/{name}/files/find", AR),
    ("GET", "/agents/{name}/changes", AR),
    ("GET", "/agents/{name}/changes/diff", AR),
    ("POST", "/agents/{name}/branch", AW),
    ("POST", "/agents/{name}/branch/undo", AW),
    ("POST", "/agents/{name}/move-to", AX),
    ("POST", "/agents/{name}/rename", AX),
    ("POST", "/agents/{name}/keep-transcript", AX),
    ("GET", "/agents/{name}/bookmarks", AR),
    ("POST", "/agents/{name}/bookmarks/{id}/resume", AW),
    ("DELETE", "/agents/{name}/bookmarks/{id}", AW),
    ("GET", "/agents/{name}/events", AR),
    ("GET", "/agents/{name}/transcript", AR),
    ("GET", "/sessions", NR),
    ("GET", "/bus/log", NR),
    ("POST", "/bus/send", ctl(Project(Message))),
    ("GET", "/operator/inbox", NR),
    ("POST", "/operator/inbox/read", NW),
    ("GET", "/channels", NR),
    ("POST", "/channels", NW),
    ("DELETE", "/channels/{name}", NW),
    ("GET", "/channels/{name}/log", NR),
    ("POST", "/channels/{name}/members", NW),
    ("POST", "/channels/{name}/members/remove", NW),
    ("GET", "/activity", PR),
    ("GET", "/repos", NR),
    ("POST", "/repos", TRUST),
    ("POST", "/repos/skip", TRUST),
    ("POST", "/repos/harness", NW),
    ("POST", "/repos/expose", NW),
    ("POST", "/repos/forget", NW),
    ("POST", "/repos/worktree", TRUST),
    ("POST", "/repos/worktree/remove", TRUST),
    ("GET", "/repo/autorun", NR),
    ("GET", "/repo/skills", NR),
    ("GET", "/repo/skill", NR),
    ("PUT", "/repo/skill", NW),
    ("DELETE", "/repo/skill", NW),
    ("POST", "/agents/{name}/reload", AW),
    ("GET", "/agents/{name}/mcp", AR),
    ("POST", "/agents/{name}/mcp", NW),
    ("POST", "/agents/{name}/recap", AM),
    ("POST", "/agents/{name}/glance", AM),
    ("POST", "/agents/{name}/take", AW),
    ("GET", "/search", PR),
    ("GET", "/agents/{name}/processes", AR),
    ("POST", "/agents/{name}/processes/stop", AW),
    ("POST", "/agents/{name}/mcp/{server}/reconnect", AW),
    ("POST", "/agents/{name}/mcp/{server}/toggle", AW),
    ("POST", "/agents/{name}/mcp/{server}/auth", NW),
    ("GET", "/agents/{name}/runtime", AR),
    ("GET", "/agents/{name}/context", AR),
    ("POST", "/agents/{name}/model", AW),
    ("POST", "/agents/{name}/effort", AW),
    ("POST", "/agents/{name}/mode", AX),
    ("POST", "/agents/{name}/title", AW),
    ("POST", "/agents/{name}/charter", AW),
    ("GET", "/needs", NR),
    ("GET", "/operator/mail", NR),
    ("POST", "/operator/mail/read", NW),
    ("POST", "/needs/read", NW),
    ("GET", "/dms", NR),
    ("GET", "/dm", NR),
    ("GET", "/bus/post/{post}", NR),
    ("GET", "/mesh", MR),
    ("POST", "/repos/discover", NW),
    ("POST", "/repos/rename", NW),
    ("GET", "/mesh/hosts", MR),
    ("GET", "/signin", NR),
    ("POST", "/signin/check", NW),
    ("POST", "/signin/start", TRUST),
    ("POST", "/signin/code", TRUST),
    ("POST", "/signin/cancel", TRUST),
    ("POST", "/signin/confirm", TRUST),
    ("GET", "/mesh/repos", NR),
    ("POST", "/mesh/reload", NW),
    ("GET", "/mesh/people", MR),
    ("POST", "/mesh/people", ctl(Shell)),
    ("POST", "/mesh/inspect", NW),
    ("GET", "/mesh/pending", NR),
    ("POST", "/mesh/pending", NW),
    ("DELETE", "/mesh/pending/{id}", NW),
    ("GET", "/history", NR),
    ("GET", "/links", NR),
    ("POST", "/links", NW),
    ("DELETE", "/links/{id}", NW),
    ("POST", "/shutdown", NW),
    ("GET", "/settings", NR),
    ("PUT", "/settings", NW),
    ("GET", "/update", NR),
    ("POST", "/update", NW),
    ("DELETE", "/update", NW),
    ("GET", "/node/autostart", NR),
    ("PUT", "/node/autostart", NW),
    ("POST", "/update/check", NW),
    ("PUT", "/update/policy", NW),
    ("POST", "/update/fleet", NW),
    ("DELETE", "/update/fleet", NW),
    ("GET", "/logs", NR),
    ("GET", "/adoptions", NR),
    ("POST", "/adoptions/scan", NW),
    ("POST", "/adoptions/{id}", TRUST),
    ("POST", "/hooks/session", NW),
    // The agent tools' own bridge: each tool is checked again by
    // [`tool_need`], as the agent's owner.
    ("GET", "/bridge/tools", NR),
    ("POST", "/bridge/call", NW),
    ("POST", "/repos/trust", TRUST),
    ("POST", "/repos/untrust", NW),
    // Sealed links: each frame is checked by the op table.
    ("GET", "/federation/ws", MR),
    ("GET", "/federation/relay", MR),
    ("GET", "/sessions/preview", NR),
    ("POST", "/repos/export/preflight", NR),
    ("POST", "/repos/export", NW),
    ("GET", "/boards/{id}/activity", PR),
    ("POST", "/boards/{id}/post", ctl(Project(Message))),
    ("POST", "/boards/{id}/decisions", ctl(Project(Write))),
    ("POST", "/boards/{id}/decisions/{did}", ctl(Project(Write))),
    ("GET", "/boards/{id}/pins", PR),
    ("POST", "/boards/{id}/pins", ctl(Project(Write))),
    ("DELETE", "/boards/{id}/pins/{pid}", ctl(Project(Write))),
    ("GET", "/boards/{id}/work", PR),
    ("POST", "/boards/{id}/work", ctl(Project(Write))),
    ("POST", "/boards/{id}/work/import", ctl(Project(Write))),
    ("GET", "/boards/{id}/memory", PR),
    ("POST", "/boards/{id}/memory", ctl(Project(Write))),
    ("POST", "/boards/{id}/memory/forget", ctl(Project(Write))),
    ("GET", "/boards/{id}/work/export", PR),
    ("POST", "/boards/{id}/work/{wid}", ctl(Project(Write))),
    ("POST", "/boards/{id}/work/request", ctl(Project(Write))),
    ("GET", "/boards/{id}/work/sent", PR),
    (
        "POST",
        "/boards/{id}/work/{wid}/accept",
        ctl(Project(Write)),
    ),
    (
        "POST",
        "/boards/{id}/work/{wid}/decline",
        ctl(Project(Write)),
    ),
    ("GET", "/boards/{id}/files", PR),
    ("PUT", "/boards/{id}/files", ctl(Project(Write))),
    ("DELETE", "/boards/{id}/files", ctl(Project(Write))),
    ("GET", "/boards/{id}/files/raw", PR),
    ("POST", "/boards/{id}/files/upload", ctl(Project(Write))),
    ("POST", "/boards/{id}/files/restore", ctl(Project(Write))),
    ("GET", "/boards/{id}/links", PR),
    ("POST", "/boards/{id}/links", TRUST),
    ("DELETE", "/boards/{id}/links/{link}", ctl(Project(Manage))),
    ("POST", "/boards/{id}/links/{link}/act", NW),
    ("GET", "/boards/{id}/search", PR),
    ("GET", "/fs/list", NW),
    ("POST", "/fs/mkdir", TRUST),
    ("POST", "/repos/import/upload/{id}", NW),
    ("GET", "/repos/import/upload/{id}", NW),
    ("POST", "/repos/import/upload/{id}/done", NW),
    ("GET", "/repos/export/read", NW),
    ("POST", "/repos/transfers", TRUST),
    ("GET", "/repos/transfers/{id}", NW),
    ("POST", "/repos/transfers/{id}/install", TRUST),
    ("GET", "/repos/export/download", NW),
    ("POST", "/repos/import/upload", NW),
    ("POST", "/repos/import/preflight", TRUST),
    ("POST", "/repos/import", TRUST),
    ("GET", "/tls", NR),
    ("POST", "/tls/renew", NW),
    ("POST", "/tls/trust", NW),
    ("GET", "/tls/root.mobileconfig", MR),
    ("GET", "/tls/root.crt", MR),
    // A console minting a token for itself, over its link.
    ("POST", "/console/token", ctl(MeshMember)),
    ("POST", "/mesh/{node}/console-token", ctl(MeshMember)),
];

/// What a route needs, by method and template. `HEAD` is `GET`'s.
pub fn route_need(method: &str, template: &str) -> Option<Need> {
    let m = if method.eq_ignore_ascii_case("HEAD") {
        "GET"
    } else {
        method
    };
    ROUTES
        .iter()
        .find(|(rm, rp, _)| rm.eq_ignore_ascii_case(m) && *rp == template)
        .map(|(_, _, n)| *n)
}

/// What a mesh op needs (the ops `serve_api_req` serves, and the transfer
/// ops). An op with no entry is refused.
pub fn op_need(op: &str) -> Option<Need> {
    Some(match op {
        "message" | "interrupt" | "queue" | "limit_continue" | "recap" | "glance" => AM,
        "queue_list" | "bookmarks" | "processes" | "mcp_list" | "runtime" | "artifacts"
        | "activities" | "workflow" | "subagent" | "session_spec" | "file_stat" | "file_list"
        | "file_find" | "file_recent" | "file_read" | "changes" | "changes_diff" | "context"
        | "transcript" => AR,
        "set_effort" | "branch" | "branch_undo" | "resume_bookmark" | "delete_bookmark"
        | "reload" | "process_stop" | "take" | "mcp_reconnect" | "mcp_toggle" | "set_model"
        | "title" | "charter" | "permission" => AW,
        "shutdown" | "revive" | "move_to" | "keep_transcript" | "rename" | "session_export"
        | "set_mode" => AX,
        "fleet_activities" | "boards" | "project_files" | "project_work" | "project_links"
        | "project_blob" | "project_activity" | "search" => PR,
        "project_link_remove" => ctl(Project(Manage)),
        // The console's own request into this node's router, where the
        // route table checks it (RELAY.md §11).
        "http" => MR,
        "cert_renew" => MR,
        "console_token" => ctl(MeshMember),
        "templates"
        | "skills"
        | "harness_defaults"
        | "replica_offsets"
        | "memory_files"
        | "memory_conflicts"
        | "usage"
        | "notices"
        | "plugin_registry"
        | "plugins_status"
        | "plugins_registry_view"
        | "plugins_effective"
        | "needs"
        | "operator_mail"
        | "dm_pairs"
        | "dm_log"
        | "repo_export_preflight"
        | "node_repos"
        | "history"
        | "session_preview"
        | "node_sessions"
        | "session_preflight"
        | "node_preflight_target"
        | "node_update_status"
        | "signin_status"
        | "node_autostart"
        | "adoptions"
        | "node_logs" => NR,
        "mcp_auth" | "mcp_add" | "memory_resolve" | "replica_append" | "project_link_act"
        | "plugins_sync" | "bundle_read" | "bundle_done" | "session_moved" | "session_pull"
        | "mail_read" | "inbox_read" | "repo_export" | "tls_csr" | "node_discover" | "link_add"
        | "link_del" | "node_repo_rename" | "node_repo_forget" | "node_evacuate"
        | "node_update" | "node_update_cancel" | "node_update_check" | "move_repo_plan"
        | "signin_check" | "node_autostart_set" | "node_update_policy" | "trust_seen" => NW,
        "spawn" | "template_spawn" => SPAWN,
        "project_link_add"
        | "served_root"
        | "repo_import_preflight"
        | "repo_import"
        | "node_repo_add"
        | "node_repo_skip"
        | "worktree_add"
        | "worktree_remove"
        | "move_repo"
        | "signin_start"
        | "signin_code"
        | "signin_cancel"
        | "signin_confirm"
        | "adoption" => TRUST,
        // The transfer ops (transfer.rs).
        "fs_list" | "upload_chunk" | "upload_size" | "upload_done" | "export_read"
        | "export_delete" | "transfer_get" => NW,
        "fs_mkdir" | "transfer_start" | "transfer_install" => TRUST,
        _ => return None,
    })
}

/// What an agent tool needs, checked as the agent's owner (§5.3, G9).
pub fn tool_need(tool: &str) -> Option<Need> {
    Some(match tool {
        "bus_status" | "bus_inbox" => MR,
        "bus_send" | "project_post" | "work_request" => ctl(Project(Message)),
        "project_list" | "project_get" | "project_files" | "project_read" | "work_list"
        | "work_get" | "project_recall" | "project_search" => PR,
        "project_write" | "project_pin" | "project_unpin" | "work_add" | "work_update"
        | "work_claim" | "work_close" | "work_accept" | "work_decline" | "project_remember"
        | "project_forget" | "project_delete" => ctl(Project(Write)),
        _ => return None,
    })
}

/// May `caller` do what `need` asks, under `policy` (the caller's mesh's)?
/// The error says why not, in words for the person.
pub fn check(need: Need, caller: &Caller, policy: &str) -> Result<(), String> {
    if need.rule == Shell {
        return if caller.owner && caller.console.is_none() && caller.local {
            Ok(())
        } else {
            Err("forbidden: run this from a shell on the node (`aspen` on the machine)".into())
        };
    }
    if caller.owner {
        return Ok(());
    }
    let who = caller.by().name;
    // `full` means one person. A caller whose certificate names another
    // person is on an upgraded mesh, whatever this node's copy of the
    // policy still says, so their role decides.
    let policy = if policy == "full" && caller.person.is_some() {
        "roles"
    } else {
        policy
    };
    match policy {
        // One person (a mesh that hasn't upgraded): everything, but never
        // starting agents on another person's node (§9 decision 2).
        "full" => {
            if need.class == Capability::Spawn {
                Err(format!(
                    "forbidden: only this node's owner starts agents on it, not {who}"
                ))
            } else {
                Ok(())
            }
        }
        "roles" => match need.rule {
            MeshMember => Ok(()),
            NodeOwner | Shell => Err(format!(
                "forbidden: only this node's owner may do that, not {who}"
            )),
            // Role lists come in T5: until then a project allows only the
            // owner (§5.3 defaults).
            Project(_) | OwnAgentOr(_) => Err(format!(
                "forbidden: {who} has no role on that project; its owner gives roles with `aspen roles set`"
            )),
        },
        _ => {
            if need.class == Capability::Observe {
                Ok(())
            } else {
                Err(format!(
                    "forbidden: {:?} isn't granted to your mesh here (policy {policy})",
                    need.class
                ))
            }
        }
    }
}

/// The policy that applies to `caller`: its mesh's, or the primary mesh's
/// for this node's own token.
pub fn policy_for(inner: &NodeInner, caller: &Caller) -> String {
    let Some(mesh) = inner.mesh() else {
        return "full".into();
    };
    let peer = caller.console.as_deref().unwrap_or(caller.node.as_str());
    let m = mesh.mesh_of_peer(peer).unwrap_or_else(|| mesh.mesh_name());
    mesh.policy_of(&m)
}

/// [`check`] with the caller's own policy.
pub fn allowed(inner: &NodeInner, need: Need, caller: &Caller) -> Result<(), String> {
    check(need, caller, &policy_for(inner, caller))
}

/// A trust-class op went through: tell every console of the owner and put
/// a card in **Needs you** (§5.3, the first protection). The node's own
/// token from a shell on the machine raises nothing.
pub fn trust_done(
    inner: &Arc<NodeInner>,
    caller: &Caller,
    what: &str,
    agent: &str,
    target: Option<&str>,
) {
    // A peer node's op came from a console or a shell there; that node
    // raised it already, or a person at a shell did it.
    let Some(console) = caller.console.as_deref() else {
        return;
    };
    let me = inner.node_name();
    let node = target
        .or_else(|| crate::addr::node_of(agent))
        .unwrap_or(&me)
        .to_owned();
    let bare = match crate::addr::node_of(agent) {
        Some(n) => crate::addr::strip_node(agent, n),
        None => agent,
    };
    let from = format!("@{}", console.strip_prefix("console-").unwrap_or(console));
    let did = describe(what, bare, &node);
    let title = format!("{from} {did}");
    let body = format!(
        "{} did this from {from}. If it wasn't you, remove that console with `aspen mesh consoles remove`.",
        caller.by().name
    );
    let _ = inner.store.record_event(
        "node",
        "trust_op",
        serde_json::json!({ "what": what, "agent": agent, "node": node, "by": caller.by() }),
    );
    crate::notify::raise(
        inner,
        "node",
        TRUST_NOTICE,
        &title,
        Some(&body),
        Some("/mesh"),
    );
}

/// The notice kind trust-class ops raise; **Needs you** lists them.
pub const TRUST_NOTICE: &str = "trust_op";

const TRUST_SEEN_FILE: &str = "trust-seen";

fn trust_seen_id(inner: &NodeInner) -> i64 {
    inner
        .data_dir
        .as_deref()
        .and_then(|d| std::fs::read_to_string(d.join(TRUST_SEEN_FILE)).ok())
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0)
}

/// Trust-class notices raised here that the owner hasn't dismissed in
/// **Needs you** (newest last; notices are kept 7 days).
pub fn trust_unseen(inner: &NodeInner) -> Vec<serde_json::Value> {
    let node = inner.node_name();
    inner
        .store
        .notices_since(trust_seen_id(inner), 500)
        .unwrap_or_default()
        .iter()
        .filter(|n| n.kind == TRUST_NOTICE)
        .map(|n| crate::notify::notice_json(n, Some(&node)))
        .collect()
}

/// The owner dismissed the trust-class cards for this node.
pub fn mark_trust_seen(inner: &NodeInner) {
    if let Some(d) = inner.data_dir.as_deref() {
        let _ = std::fs::write(
            d.join(TRUST_SEEN_FILE),
            inner.store.notices_head().to_string(),
        );
    }
}

/// A trust-class op, in words: "started a sign-in on anindor".
fn describe(what: &str, agent: &str, node: &str) -> String {
    let at = |a: &str| {
        if a.is_empty() {
            "an agent".to_owned()
        } else {
            format!("@{a}")
        }
    };
    match what {
        "signin_start" | "POST /signin/start" => format!("started a sign-in on {node}"),
        "signin_code" | "POST /signin/code" => format!("sent a sign-in code to {node}"),
        "signin_cancel" | "POST /signin/cancel" => format!("cancelled a sign-in on {node}"),
        "signin_confirm" | "POST /signin/confirm" => {
            format!("confirmed the account {node} is signed in to")
        }
        "move_repo" | "POST /agents/{name}/move-repo" => {
            format!("moved {} to another repo on {node}", at(agent))
        }
        "served_root" | "POST /agents/{name}/roots" | "DELETE /agents/{name}/roots" => {
            format!("changed which folders {} may read on {node}", at(agent))
        }
        "node_repo_add" | "POST /repos" => format!("added a repo on {node}"),
        "node_repo_skip" | "POST /repos/skip" => format!("changed which repos {node} skips"),
        "worktree_add" | "POST /repos/worktree" => format!("added a worktree on {node}"),
        "worktree_remove" | "POST /repos/worktree/remove" => {
            format!("removed a worktree on {node}")
        }
        "fs_mkdir" | "POST /fs/mkdir" => format!("made a folder on {node}"),
        "repo_import_preflight" | "POST /repos/import/preflight" => {
            format!("checked a repo import on {node}")
        }
        "repo_import" | "POST /repos/import" => format!("imported a repo on {node}"),
        "transfer_start" | "POST /repos/transfers" => format!("started a repo transfer to {node}"),
        "transfer_install" | "POST /repos/transfers/{id}/install" => {
            format!("installed a repo transfer on {node}")
        }
        "adoption" | "POST /adoptions/{id}" => format!("adopted a session on {node}"),
        "project_link_add" | "POST /boards/{id}/links" => {
            format!("linked a folder on {node} to a project")
        }
        "POST /repos/trust" => format!("trusted a repo on {node}"),
        other => format!("ran {other} on {node}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller(owner: bool, console: Option<&str>, local: bool) -> Caller {
        Caller {
            console: console.map(str::to_owned),
            owner,
            local,
            node: "n".into(),
            name: "Ana".into(),
            person: None,
            serial: None,
        }
    }

    /// The op classes the old `op_capability` gave, kept for meshes that
    /// haven't upgraded: an observe-policy peer reads exactly these.
    #[test]
    fn op_classes_match_the_old_policy_classes() {
        let observe = [
            "transcript",
            "activities",
            "workflow",
            "repo_export_preflight",
            "subagent",
            "artifacts",
            "file_stat",
            "file_read",
            "file_list",
            "file_find",
            "file_recent",
            "runtime",
            "context",
            "bookmarks",
            "plugins_effective",
            "boards",
            "project_files",
            "project_work",
            "project_blob",
            "project_activity",
            "plugin_registry",
            "plugins_registry_view",
            "plugins_status",
            "templates",
            "skills",
            "needs",
            "operator_mail",
            "dm_pairs",
            "dm_log",
            "node_repos",
            "node_sessions",
            "session_preview",
            "history",
            "node_update_status",
            "node_autostart",
            "node_logs",
            "signin_status",
            "adoptions",
            "usage",
            "fleet_activities",
            "notices",
            "memory_files",
            "memory_conflicts",
            "replica_offsets",
            "session_spec",
            "session_preflight",
            "node_preflight_target",
            "harness_defaults",
            "mcp_list",
            "processes",
            "search",
            "project_links",
            "queue_list",
            "changes",
            "changes_diff",
            "http",
            "cert_renew",
        ];
        let trust = [
            "adoption",
            "node_repo_skip",
            "node_repo_add",
            "fs_mkdir",
            "served_root",
            "repo_import_preflight",
            "repo_import",
            "transfer_start",
            "transfer_install",
            "project_link_add",
            "worktree_add",
            "worktree_remove",
            "signin_start",
            "signin_code",
            "signin_cancel",
            "move_repo",
        ];
        for op in observe {
            assert_eq!(op_need(op).unwrap().class, Capability::Observe, "{op}");
        }
        for op in trust {
            assert_eq!(op_need(op).unwrap().class, Capability::Trust, "{op}");
        }
        assert_eq!(op_need("spawn").unwrap().class, Capability::Spawn);
        assert_eq!(op_need("template_spawn").unwrap().class, Capability::Spawn);
        assert_eq!(op_need("message").unwrap().class, Capability::Control);
        assert!(op_need("something_new").is_none());
    }

    #[test]
    fn the_owner_may_do_everything_but_shell_steps_from_a_console() {
        let me = caller(true, None, true);
        let phone = caller(true, Some("console-phone"), false);
        for (_, _, need) in ROUTES {
            for policy in ["full", "roles", "observe"] {
                assert!(check(*need, &me, policy).is_ok());
                if need.rule != Shell {
                    assert!(check(*need, &phone, policy).is_ok());
                }
            }
        }
        assert!(check(route_need("POST", "/mesh/people").unwrap(), &phone, "roles").is_err());
        // The owner's other node, over its link, isn't a shell here.
        let other = caller(true, None, false);
        assert!(check(route_need("POST", "/mesh/people").unwrap(), &other, "full").is_err());
    }

    #[test]
    fn another_person_gets_mesh_member_entries_until_roles() {
        let ana = caller(false, Some("console-ana"), false);
        let need = |m, p| route_need(m, p).unwrap();
        assert!(check(need("GET", "/node"), &ana, "roles").is_ok());
        assert!(check(need("GET", "/mesh"), &ana, "roles").is_ok());
        assert!(check(need("POST", "/console/token"), &ana, "roles").is_ok());
        assert!(check(need("GET", "/boards"), &ana, "roles").is_err());
        assert!(check(need("POST", "/agents"), &ana, "roles").is_err());
        assert!(check(need("PUT", "/settings"), &ana, "roles").is_err());
        assert!(check(need("POST", "/signin/start"), &ana, "roles").is_err());
        assert!(check(op_need("message").unwrap(), &ana, "roles").is_err());
    }

    #[test]
    fn a_named_person_gets_roles_rules_under_full() {
        let ana = Caller {
            person: Some(aspen_wire::identity::Person {
                id: "p-ana".into(),
                name: "Ana Ruiz".into(),
            }),
            ..caller(false, Some("console-ana"), false)
        };
        assert!(check(op_need("message").unwrap(), &ana, "full").is_err());
        assert!(check(op_need("signin_start").unwrap(), &ana, "full").is_err());
        assert!(check(op_need("transcript").unwrap(), &ana, "full").is_err());
        assert!(check(op_need("cert_renew").unwrap(), &ana, "full").is_ok());
        // Another mesh's people keep that mesh's observe policy.
        assert!(check(op_need("transcript").unwrap(), &ana, "observe").is_ok());
        assert!(check(op_need("message").unwrap(), &ana, "observe").is_err());
    }

    #[test]
    fn old_policies_keep_their_meaning_but_never_spawn_for_others() {
        let peer = caller(false, None, false);
        assert!(check(op_need("message").unwrap(), &peer, "full").is_ok());
        assert!(check(op_need("move_repo").unwrap(), &peer, "full").is_ok());
        assert!(check(op_need("spawn").unwrap(), &peer, "full").is_err());
        assert!(check(op_need("template_spawn").unwrap(), &peer, "full").is_err());
        assert!(check(op_need("transcript").unwrap(), &peer, "observe").is_ok());
        assert!(check(op_need("message").unwrap(), &peer, "observe").is_err());
        assert!(check(op_need("console_token").unwrap(), &peer, "observe").is_err());
    }

    #[test]
    fn every_route_is_listed_once() {
        let mut seen = std::collections::HashSet::new();
        for (m, p, _) in ROUTES {
            assert!(seen.insert((*m, *p)), "{m} {p} listed twice");
        }
    }

    #[test]
    fn every_tool_has_an_entry() {
        for t in [
            "bus_send",
            "bus_status",
            "bus_inbox",
            "project_list",
            "project_get",
            "project_post",
            "project_files",
            "project_read",
            "project_write",
            "project_pin",
            "project_unpin",
            "work_list",
            "work_get",
            "work_add",
            "work_update",
            "work_claim",
            "work_close",
            "work_request",
            "work_accept",
            "work_decline",
            "project_remember",
            "project_recall",
            "project_search",
            "project_forget",
            "project_delete",
        ] {
            assert!(tool_need(t).is_some(), "{t}");
        }
    }
}
