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
//! 4. Merging replicated records ([`MergeGate`], T5).
//!
//! What a caller may do (§5.3):
//!
//! - The node's owner, from any of their consoles or nodes: everything.
//! - An administrator's console, on a machine of the organization's: the
//!   entries with [`Rule::Updates`], and nothing else beyond the roles of
//!   its person (w-19a1).
//! - The mesh's owner: every project, on every node (T5).
//! - Anyone else, on a mesh with policy `roles`: what their role on the
//!   project allows, by its signed role list ([`check_about`]). A project
//!   with no list allows only the owner. Node-scoped writes are never
//!   allowed for another person.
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

/// A capability a role on a project grants: the role list's vocabulary
/// (`aspen_wire::identity::CAPABILITIES`). Roles are data; these are code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cap {
    /// See the project, its work, files, memory, and who is running.
    ProjectRead,
    /// Change the project itself: its settings, members, and links.
    ProjectAdmin,
    FilesWrite,
    MemoryWrite,
    /// Add, change, claim, and close work items.
    WorkWrite,
    /// Send a request to the project from outside it.
    WorkRequest,
    /// Record and answer decisions.
    ProposalApprove,
    /// Message another person's agent on the project.
    AgentMessage,
    /// Read another person's agent: its transcript, files, and changes.
    DeskRead,
    /// Steer, stop, or answer prompts for another person's agent.
    DeskControl,
    /// Run your own agents on the project: add them to it or take them
    /// off (Proposal J §4.4), and let one answer for it.
    AgentRun,
    /// Have your own agents on the project's team, whatever else your role
    /// allows: `agent.run.read` or `agent.run.write` (w-6204). A
    /// contributor's agent reads the project, asks, and requests work.
    AgentJoin,
    /// Ask the project a question that a side copy of an agent answers
    /// (asking.rs).
    ConsultAsk,
    /// Read the project's code where a member's machine lets the project
    /// (code.rs).
    CodeRead,
}

impl Cap {
    /// Those a console asks about, to show only what a person can use.
    pub const ALL: [Cap; 14] = [
        Cap::ProjectRead,
        Cap::ProjectAdmin,
        Cap::FilesWrite,
        Cap::MemoryWrite,
        Cap::WorkWrite,
        Cap::WorkRequest,
        Cap::ProposalApprove,
        Cap::AgentMessage,
        Cap::DeskRead,
        Cap::DeskControl,
        Cap::AgentRun,
        Cap::AgentJoin,
        Cap::ConsultAsk,
        Cap::CodeRead,
    ];

    /// The capability's name in a role list.
    pub const fn name(self) -> &'static str {
        match self {
            Cap::ProjectRead => "project.read",
            Cap::ProjectAdmin => "project.admin",
            Cap::FilesWrite => "files.write",
            Cap::MemoryWrite => "memory.write",
            Cap::WorkWrite => "work.write",
            Cap::WorkRequest => "work.request",
            Cap::ProposalApprove => "proposal.approve",
            Cap::AgentMessage => "agent.message",
            Cap::DeskRead => "desk.read",
            Cap::DeskControl => "desk.control",
            Cap::AgentRun => "agent.run.write",
            Cap::AgentJoin => "agent.run.read",
            Cap::ConsultAsk => "consult.ask",
            Cap::CodeRead => "code.read",
        }
    }

    /// What it lets a person do, for a refusal.
    pub const fn does(self) -> &'static str {
        match self {
            Cap::ProjectRead => "reading it",
            Cap::ProjectAdmin => "changing the project or its team",
            Cap::FilesWrite => "changing its files",
            Cap::MemoryWrite => "changing its memory",
            Cap::WorkWrite => "changing its work items",
            Cap::WorkRequest => "asking it for work",
            Cap::ProposalApprove => "making its decisions",
            Cap::AgentMessage => "messages to its agents",
            Cap::DeskRead => "opening other people's agents",
            Cap::DeskControl => "controlling other people's agents",
            Cap::AgentRun => "letting an agent answer for it",
            Cap::AgentJoin => "putting your own agents on it",
            Cap::ConsultAsk => "asking it questions",
            Cap::CodeRead => "reading its code",
        }
    }

    /// Whether `person`'s role on `list` has it.
    pub fn held(self, list: &aspen_wire::identity::RoleList, person: &str, now: u64) -> bool {
        list.allows(person, self.name(), now)
            || (self == Cap::AgentJoin && list.allows(person, Cap::AgentRun.name(), now))
    }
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
    /// Reading and updating this machine's Aspen and runtimes, and its
    /// backups: the node's owner, or an administrator's console on a
    /// machine of the organization's ([`Caller::admin`], w-19a1, w-e993). The entries with this
    /// rule are all that such a console may do beyond its person's roles,
    /// besides what [`org_administrator`] lets it read.
    Updates,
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
/// The need to change something on a project with capability `cap`.
pub const fn ctl_need(cap: Cap) -> Need {
    ctl(Project(cap))
}

const fn ctl(rule: Rule) -> Need {
    Need {
        rule,
        class: Capability::Control,
    }
}
const RUN: Need = ctl(Project(AgentRun));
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

const PR: Need = obs(Project(ProjectRead));
const AR: Need = obs(OwnAgentOr(DeskRead));
const AM: Need = ctl(OwnAgentOr(AgentMessage));
const AW: Need = ctl(OwnAgentOr(DeskControl));
const AX: Need = ctl(OwnAgentOr(DeskControl));
const PA: Need = ctl(Project(ProjectAdmin));
/// A write to a project that its fields decide: a desk is any member's
/// own; each shared field is checked by `boards::patch_and_notify`.
const PD: Need = ctl(Project(ProjectRead));
const FW: Need = ctl(Project(FilesWrite));
const MW: Need = ctl(Project(MemoryWrite));
const WW: Need = ctl(Project(WorkWrite));
const PM: Need = ctl(Project(AgentMessage));
const NR: Need = obs(NodeOwner);
const NW: Need = ctl(NodeOwner);
const MR: Need = obs(MeshMember);
const UR: Need = obs(Updates);
const UW: Need = ctl(Updates);

/// Every API route, by method and template (without `/api`).
pub const ROUTES: &[(&str, &str, Need)] = &[
    ("GET", "/node", MR),
    ("GET", "/ping", MR),
    ("GET", "/agents", MR),
    ("POST", "/agents", SPAWN),
    ("POST", "/agents/{name}/message", AM),
    ("POST", "/agents/{name}/interrupt", AW),
    ("POST", "/agents/{name}/limit/continue", AM),
    ("GET", "/agents/{name}/queue", AR),
    ("POST", "/agents/{name}/queue", AM),
    ("POST", "/agents/{name}/permission/{request_id}", AW),
    ("DELETE", "/agents/{name}", AX),
    ("POST", "/agents/{name}/revive", AX),
    ("GET", "/agents/{name}/artifacts", AR),
    ("GET", "/agents/{name}/activities", AR),
    ("GET", "/agents/{name}/workflows/{run}", AR),
    ("GET", "/activities", NR),
    ("GET", "/notices", MR),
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
    ("GET", "/agents/{name}/moved", AR),
    ("GET", "/agents/{name}/forget", NR),
    ("POST", "/agents/{name}/forget", NW),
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
    ("GET", "/boards", MR),
    ("GET", "/work", MR),
    ("GET", "/work/finished", MR),
    // Projects this node was removed from (Proposal J §4.5): its owner's.
    ("GET", "/projects/removed", NR),
    ("DELETE", "/projects/removed/{id}", NW),
    ("PUT", "/boards/{id}", PD),
    ("DELETE", "/boards/{id}", PA),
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
    // To an agent: the caller's own (here or on their other node), or one
    // on a project whose role allows messaging it, as `/agents/{name}/message`.
    ("POST", "/bus/send", AM),
    ("GET", "/operator/inbox", NR),
    ("POST", "/operator/inbox/read", NW),
    ("GET", "/channels", NR),
    ("POST", "/channels", NW),
    ("DELETE", "/channels/{name}", NW),
    ("GET", "/channels/{name}/log", NR),
    ("POST", "/channels/{name}/members", NW),
    ("POST", "/channels/{name}/members/remove", NW),
    ("GET", "/activity", NR),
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
    ("POST", "/agents/{name}/consults", NW),
    ("GET", "/agents/{name}/answers", NR),
    ("PUT", "/agents/{name}/answers", NW),
    ("DELETE", "/agents/{name}/answers", NW),
    ("PUT", "/agents/{name}/side-tools", NW),
    ("POST", "/agents/{name}/glance", AM),
    ("POST", "/agents/{name}/take", AW),
    ("GET", "/search", NR),
    ("GET", "/search/job/{id}", NR),
    ("DELETE", "/search/job/{id}", NR),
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
    ("GET", "/needs", MR),
    // Topics, no content (feed.rs).
    ("GET", "/changes", MR),
    ("GET", "/operator/mail", MR),
    ("POST", "/operator/mail/read", ctl(MeshMember)),
    ("POST", "/needs/read", ctl(MeshMember)),
    ("GET", "/dms", NR),
    ("GET", "/dm", NR),
    ("GET", "/bus/post/{post}", NR),
    ("GET", "/mesh", MR),
    ("POST", "/repos/discover", NW),
    ("POST", "/repos/rename", NW),
    ("GET", "/mesh/hosts", MR),
    ("GET", "/mesh/measurements", NR),
    ("GET", "/mesh/report", NR),
    ("GET", "/signin", NR),
    ("POST", "/signin/check", NW),
    ("POST", "/signin/start", TRUST),
    ("POST", "/signin/code", TRUST),
    ("POST", "/signin/cancel", TRUST),
    ("POST", "/signin/confirm", TRUST),
    ("GET", "/machine/notices", NR),
    ("POST", "/machine/notices", NW),
    ("DELETE", "/machine/notices/{id}", NW),
    ("GET", "/runtimes", UR),
    ("POST", "/runtimes/check", UW),
    ("POST", "/runtimes/update", UW),
    ("POST", "/runtimes/update-all", NW),
    ("DELETE", "/runtimes/update-all", NW),
    ("POST", "/runtimes/again", NW),
    ("POST", "/runtimes/dismiss", NW),
    ("GET", "/mesh/repos", NR),
    ("POST", "/mesh/reload", NW),
    ("GET", "/mesh/people", MR),
    ("POST", "/mesh/people", ctl(Shell)),
    ("GET", "/mesh/roles", MR),
    ("POST", "/mesh/roles", ctl(Shell)),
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
    ("GET", "/speech", NR),
    ("POST", "/speech", NW),
    ("DELETE", "/speech", NW),
    ("GET", "/measurements", NR),
    // A console's own timings, checked against the list (measure.rs).
    ("POST", "/measure", ctl(MeshMember)),
    ("PUT", "/settings", NW),
    ("GET", "/update", UR),
    ("POST", "/update", UW),
    ("DELETE", "/update", UW),
    ("GET", "/backup", UR),
    ("PUT", "/backup", UW),
    ("GET", "/backup/work", NR),
    ("POST", "/backup/run", UW),
    ("POST", "/backup/open", UW),
    ("POST", "/backup/plan", UW),
    ("POST", "/backup/restore", UW),
    ("POST", "/backup/close", UW),
    ("GET", "/mesh/backup", UR),
    ("POST", "/mesh/backup", UW),
    ("GET", "/node/autostart", NR),
    ("PUT", "/node/autostart", NW),
    ("POST", "/update/check", UW),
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
    // A side copy's: the copy's own secret says what it may read, and for
    // whom (copytools.rs). Nothing here is done as the node's owner.
    ("GET", "/copy/tools", MR),
    ("POST", "/copy/call", MR),
    ("POST", "/repos/trust", TRUST),
    ("POST", "/repos/untrust", NW),
    // Sealed links: each frame is checked by the op table.
    ("GET", "/federation/ws", MR),
    ("GET", "/federation/relay", MR),
    ("GET", "/sessions/preview", NR),
    ("POST", "/repos/export/preflight", NR),
    ("POST", "/repos/export", NW),
    ("GET", "/boards/{id}/activity", PR),
    ("POST", "/boards/{id}/post", PM),
    (
        "POST",
        "/boards/{id}/decisions",
        ctl(Project(ProposalApprove)),
    ),
    (
        "POST",
        "/boards/{id}/decisions/{did}",
        ctl(Project(ProposalApprove)),
    ),
    ("GET", "/boards/{id}/pins", PR),
    ("GET", "/boards/{id}/answers", PR),
    ("PUT", "/boards/{id}/answers", RUN),
    ("DELETE", "/boards/{id}/answers", PA),
    ("GET", "/boards/{id}/code", PR),
    ("PUT", "/boards/{id}/code", PA),
    ("DELETE", "/boards/{id}/code", PA),
    // A folder of a machine's own person's: theirs alone (code.rs).
    ("POST", "/boards/{id}/code/look", NW),
    ("PUT", "/boards/{id}/code/place", NW),
    ("DELETE", "/boards/{id}/code/place", NW),
    ("GET", "/boards/{id}/code/reads", NR),
    ("POST", "/boards/{id}/pins", FW),
    ("DELETE", "/boards/{id}/pins/{pid}", FW),
    ("GET", "/boards/{id}/goal", PR),
    ("GET", "/boards/{id}/work", PR),
    ("POST", "/boards/{id}/work", WW),
    ("POST", "/boards/{id}/work/import", WW),
    ("GET", "/boards/{id}/memory", PR),
    ("POST", "/boards/{id}/memory", MW),
    ("POST", "/boards/{id}/memory/forget", MW),
    ("GET", "/boards/{id}/work/export", PR),
    ("GET", "/boards/{id}/work/{wid}", PR),
    ("POST", "/boards/{id}/work/{wid}", WW),
    (
        "POST",
        "/boards/{id}/work/request",
        ctl(Project(WorkRequest)),
    ),
    ("GET", "/boards/{id}/work/sent", PR),
    ("POST", "/boards/{id}/work/{wid}/accept", WW),
    ("POST", "/boards/{id}/work/{wid}/decline", WW),
    ("GET", "/boards/{id}/files", PR),
    ("PUT", "/boards/{id}/files", FW),
    ("DELETE", "/boards/{id}/files", FW),
    ("GET", "/boards/{id}/files/raw", PR),
    ("POST", "/boards/{id}/files/upload", FW),
    ("POST", "/boards/{id}/files/restore", FW),
    // Libraries (library.rs). A list shows what the caller may read; each
    // write checks again what it needs.
    // Joining projects to an organization (joinrun.rs): this machine's
    // owner's, and the controller asks the person too.
    ("GET", "/joins", NR),
    ("POST", "/joins", NW),
    ("POST", "/joins/check", NW),
    ("POST", "/joins/act", NW),
    ("GET", "/boards/{id}/join", NR),
    ("POST", "/boards/{id}/join", NW),
    ("DELETE", "/boards/{id}/join", NW),
    ("GET", "/libraries", MR),
    ("GET", "/collections", MR),
    ("GET", "/collections/{id}/pattern", MR),
    // What an organization requires, and how its projects stand: each part
    // by the caller (required.rs).
    ("GET", "/required", MR),
    ("POST", "/libraries", NW),
    ("GET", "/boards/{id}/standards", PR),
    ("GET", "/boards/{id}/standards/one", PR),
    ("GET", "/boards/{id}/standards/file", PR),
    ("GET", "/boards/{id}/standards/changes", PR),
    ("POST", "/boards/{id}/standards/drafts", MW),
    ("POST", "/boards/{id}/standards/drafts/{did}", MW),
    ("DELETE", "/boards/{id}/standards/drafts/{did}", MW),
    ("POST", "/boards/{id}/standards/drafts/{did}/publish", PA),
    ("POST", "/boards/{id}/standards/mark", PA),
    ("POST", "/boards/{id}/standards/catalog", PA),
    ("POST", "/boards/{id}/standards/import", NW),
    ("POST", "/boards/{id}/standards/use", PA),
    ("POST", "/boards/{id}/standards/answer", PA),
    ("DELETE", "/boards/{id}/standards/answer", PA),
    ("DELETE", "/boards/{id}/standards/use", PA),
    ("POST", "/boards/{id}/standards/review", WW),
    ("POST", "/boards/{id}/standards/sources", PA),
    ("DELETE", "/boards/{id}/standards/sources", PA),
    ("GET", "/boards/{id}/standards/origin", PA),
    ("POST", "/boards/{id}/standards/harvest", SPAWN),
    ("POST", "/boards/{id}/standards/ask", SPAWN),
    ("POST", "/boards/{id}/standards/notes", PA),
    ("POST", "/boards/{id}/standards/notes/{nid}", PA),
    ("GET", "/boards/{id}/links", PR),
    ("POST", "/boards/{id}/links", TRUST),
    ("POST", "/boards/{id}/links/{link}", TRUST),
    ("DELETE", "/boards/{id}/links/{link}", PA),
    ("POST", "/boards/{id}/links/{link}/act", NW),
    ("GET", "/boards/{id}/search", PR),
    ("GET", "/boards/{id}/transcripts", PR),
    ("GET", "/boards/{id}/transcripts/{node}/{agent}", PR),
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

/// The route that a call goes to, as `GET /agents/{name}/transcript`, from
/// `GET /api/agents/ana/transcript?q=x`. A part that is spelled out wins
/// over one that is a name.
pub fn pattern_of(call: &str) -> Option<String> {
    let (method, path) = call.split_once(' ')?;
    let path = path.split(['?', '#']).next()?;
    let parts: Vec<&str> = path
        .strip_prefix("/api")
        .unwrap_or(path)
        .split('/')
        .collect();
    let fits = |template: &str| {
        let mut names = 0;
        let t: Vec<&str> = template.split('/').collect();
        (t.len() == parts.len()
            && t.iter().zip(&parts).all(|(t, p)| {
                let name = t.starts_with('{');
                names += usize::from(name);
                if name {
                    !p.is_empty()
                } else {
                    t == p
                }
            }))
        .then_some(names)
    };
    ROUTES
        .iter()
        .filter(|(m, _, _)| *m == method)
        .filter_map(|(m, t, _)| Some((fits(t)?, format!("{m} {t}"))))
        .min()
        .map(|(_, r)| r)
}

/// What a mesh op needs (the ops `serve_api_req` serves, and the transfer
/// ops). An op with no entry is refused.
pub fn op_need(op: &str) -> Option<Need> {
    Some(match op {
        "message" | "queue" | "limit_continue" | "recap" | "glance" => AM,
        "interrupt" => AW,
        "queue_list" | "bookmarks" | "processes" | "mcp_list" | "runtime" | "artifacts"
        | "activities" | "workflow" | "subagent" | "session_spec" | "file_stat" | "file_list"
        | "agent_moved" | "file_find" | "file_recent" | "file_read" | "changes" | "changes_diff" | "context"
        | "transcript" => AR,
        "set_effort" | "branch" | "branch_undo" | "resume_bookmark" | "delete_bookmark"
        | "reload" | "process_stop" | "take" | "mcp_reconnect" | "mcp_toggle" | "set_model"
        | "title" | "charter" | "permission" => AW,
        "shutdown" | "revive" | "move_to" | "keep_transcript" | "rename" | "session_export"
        | "set_mode" => AX,
        // Lists: each shows only the projects the caller may read.
        "boards" | "project_files" | "project_work" => MR,
        // Published to everyone in the organization. The handler checks who
        // asks, and what the catalog says (collections.rs).
        "collections" | "collection_read" => MR,
        "project_links" | "project_blob" | "join_has" | "project_activity" | "project_pull" | "desk_pull" | "project_answers" | "project_goal" | "project_code" => PR,
        // A project's home (Proposal J §4.6): on the project, then the
        // handler's own check (whose agent, whose transcript).
        "project_replica_offsets"
        | "project_replica_append"
        | "project_transcripts"
        | "project_transcript" => PR,
        "fleet_activities" | "search" => NR,
        "project_link_remove" => PA,
        // The handler checks `consult.ask` on every question (asking.rs), so
        // that the agent's person sees who was refused.
        "project_ask" => PR,
        // The same for `code.read` (code.rs).
        "project_code_read" | "project_code_read_for" => PR,
        // The console's own request into this node's router, where the
        // route table checks it (RELAY.md §11).
        "http" => MR,
        // Each answers for the person it is asked for (attention.rs, §5.6).
        "needs" | "operator_mail" | "notices" => MR,
        "mail_read" | "inbox_read" => ctl(MeshMember),
        "cert_renew" => MR,
        "console_token" => ctl(MeshMember),
        "templates"
        | "skills"
        | "harness_defaults"
        | "replica_offsets"
        | "memory_files"
        | "memory_conflicts"
        | "usage"
        | "measurements"
        | "plugin_registry"
        | "plugins_status"
        | "plugins_registry_view"
        | "plugins_effective"
        | "dm_pairs"
        | "dm_log"
        | "repo_export_preflight"
        | "node_repos"
        | "history"
        | "session_preview"
        | "node_sessions"
        | "session_preflight"
        | "node_preflight_target"
        | "signin_status"
        | "node_autostart"
        | "node_settings"
        | "node_backup_work"
        | "adoptions"
        | "node_logs"
        | "speech"
        | "answers_get"
        | "code_reads"
        // The code itself, so the node's owner only (sources.rs).
        | "repo_look"
        | "machine_notices" => NR,
        "node_backup_keep" | "mcp_auth" | "mcp_add" | "memory_resolve" | "replica_append" | "project_link_act"
        | "plugins_sync" | "bundle_read" | "bundle_done" | "session_moved" | "session_pull"
        | "repo_export" | "tls_csr" | "node_discover" | "link_add" | "link_del"
        | "node_repo_rename" | "node_repo_forget" | "node_evacuate" | "move_repo_plan"
        | "agent_forget_plan" | "agent_forget"
        | "signin_check" | "node_autostart_set" | "node_settings_set" | "node_update_policy"
        | "trust_seen"
        | "speech_say" | "speech_drop"
        | "machine_notice_post" | "machine_notice_retract"
        | "answers_set" | "answers_stop"
        | "code_look" | "code_allow" | "code_stop"
        | "consult" | "set_consults" | "set_side_tools" | "runtime_again" | "runtime_dismiss" => NW,
        "node_update_status" | "runtime_status" | "node_backup" => UR,
        "node_backup_set" | "node_backup_now" | "node_backup_open" | "node_backup_plan"
        | "node_backup_restore" | "node_backup_close" => UW,
        "node_update" | "node_update_cancel" | "node_update_check" | "runtime_check"
        | "runtime_update" => UW,
        "spawn" | "template_spawn" | "librarian_start" => SPAWN,
        "project_link_add"
        | "project_link_update"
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
        "bus_send" | "project_post" => PM,
        // Each question can use a model plan, so the node's owner's agents
        // only. Another person's node makes its own checks (asking.rs).
        "agent_consult" => NW,
        "work_request" => ctl(Project(WorkRequest)),
        "project_list" | "project_get" | "project_files" | "project_read" | "work_list"
        | "work_get" | "project_recall" | "project_search" | "standards_list" | "standards_get"
        | "source_repos" | "source_search" | "source_read" | "source_log" => PR,
        "project_write" | "project_pin" | "project_unpin" | "project_delete" => FW,
        "work_add" | "work_update" | "work_claim" | "work_close" | "work_accept"
        | "work_decline" | "standards_review" | "goal_met" | "goal_decide" => WW,
        "project_remember" | "project_forget" => MW,
        // Each checks the library itself, which publishers write in.
        "library_guide" | "library_list" | "library_open" | "library_copy" => PR,
        "library_save" | "library_note" | "library_order" | "library_placeholder" => MW,
        _ => return None,
    })
}

/// What a request is about, for the role check: the projects it touches
/// (a board's id, or the projects an agent is on) and whether the agent it
/// acts on lives on this node.
#[derive(Debug, Clone, Default)]
pub struct About {
    pub projects: Vec<String>,
    pub own_agent: bool,
}

impl About {
    pub fn project(id: impl Into<String>) -> About {
        About {
            projects: vec![id.into()],
            own_agent: false,
        }
    }
}

/// The role lists a check reads: the primary mesh's, by project id.
pub trait Roles {
    fn list(&self, project: &str) -> Option<aspen_wire::identity::RoleList>;
    /// Whether `person` holds a role on any project.
    fn member_anywhere(&self, person: &str) -> bool;
}

/// No role lists: a mesh that hasn't upgraded, or a test.
pub struct NoRoles;
impl Roles for NoRoles {
    fn list(&self, _: &str) -> Option<aspen_wire::identity::RoleList> {
        None
    }
    fn member_anywhere(&self, _: &str) -> bool {
        false
    }
}

impl Roles for crate::federation::MeshState {
    fn list(&self, project: &str) -> Option<aspen_wire::identity::RoleList> {
        self.role_list(project)
    }
    fn member_anywhere(&self, person: &str) -> bool {
        self.role_lists()
            .iter()
            .any(|l| l.role_of(person).is_some())
    }
}

/// May `caller` do what `need` asks, under `policy` (the caller's mesh's),
/// with no project in view? See [`check_about`].
pub fn check(need: Need, caller: &Caller, policy: &str) -> Result<(), String> {
    check_about(need, caller, policy, &About::default(), &NoRoles, now())
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// May `caller` do what `need` asks, under `policy` (the caller's mesh's),
/// on what `about` names, by the role lists in `roles`? The error says why
/// not, in words for the person.
///
/// - The node's owner passes node-scoped entries; anyone else is refused
///   them, unless their mesh hasn't upgraded and its policy allows it.
/// - The mesh's owner is owner of every project (§5.3 defaults). With one
///   person that is everyone this node serves, so nothing changes.
/// - Your own agent on this node is yours to read and steer.
/// - Another person on this mesh gets what their role on the project
///   allows. A project with no role list allows only the owner.
/// - A caller whose mesh hasn't upgraded keeps its policy: `full` allows
///   everything but starting agents, `observe` allows reads.
pub fn check_about(
    need: Need,
    caller: &Caller,
    policy: &str,
    about: &About,
    roles: &dyn Roles,
    now: u64,
) -> Result<(), String> {
    let who = caller.by().name;
    // `full` means one person. A caller whose certificate names another
    // person is on an upgraded mesh, whatever this node's copy of the
    // policy still says, so their role decides.
    let policy = if policy == "full" && caller.person.is_some() && !caller.mesh_owner {
        "roles"
    } else {
        policy
    };
    let legacy = || -> Result<(), String> {
        match policy {
            // One person (a mesh that hasn't upgraded): everything, but
            // never starting agents on another person's node (§9 decision 2).
            "full" if need.class == Capability::Spawn => Err(format!(
                "forbidden: only this node's owner starts agents on it, not {who}"
            )),
            "full" => Ok(()),
            "roles" => Err(format!(
                "forbidden: only this node's owner may do that, not {who}"
            )),
            _ if need.class == Capability::Observe => Ok(()),
            _ => Err(format!(
                "forbidden: {:?} isn't granted to your mesh here (policy {policy})",
                need.class
            )),
        }
    };
    match need.rule {
        Shell => {
            if caller.owner && caller.console.is_none() && caller.local {
                Ok(())
            } else {
                Err("forbidden: run this from a shell on the node (`aspen` on the machine)".into())
            }
        }
        Updates if caller.admin => Ok(()),
        NodeOwner | Updates => {
            if caller.owner {
                Ok(())
            } else {
                legacy()
            }
        }
        MeshMember => {
            if caller.owner || caller.mesh_owner || policy == "roles" {
                Ok(())
            } else {
                legacy()
            }
        }
        Project(cap) | OwnAgentOr(cap) => {
            if matches!(need.rule, OwnAgentOr(_)) && about.own_agent && caller.owner {
                return Ok(());
            }
            if caller.mesh_owner {
                return Ok(());
            }
            // A project's home (a `service` node its list names) reads that
            // project, and only reads it (Proposal J §4.2).
            if caller.person.is_none()
                && cap == ProjectRead
                && about
                    .projects
                    .iter()
                    .any(|p| roles.list(p).is_some_and(|l| l.names_service(&caller.node)))
            {
                return Ok(());
            }
            let Some(person) = caller.person.as_ref().filter(|_| policy == "roles") else {
                // No person named (a node that hasn't upgraded), or another
                // mesh's person under that mesh's policy.
                return if caller.owner { Ok(()) } else { legacy() };
            };
            if about.projects.is_empty() {
                // A list of projects or agents: the handler shows only
                // what the person's roles let them read.
                return if cap == ProjectRead && roles.member_anywhere(&person.id) {
                    Ok(())
                } else {
                    Err(format!(
                        "forbidden: {who} has no role that allows {} here",
                        cap.name()
                    ))
                };
            }
            let ok = about
                .projects
                .iter()
                .any(|p| roles.list(p).is_some_and(|l| cap.held(&l, &person.id, now)));
            if ok {
                Ok(())
            } else {
                Err(format!(
                    "forbidden: {who}'s role on that project doesn't allow {} ({}); {OWNER_GIVES}",
                    cap.does(),
                    cap.name()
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

/// [`check`] with the caller's own policy and no project in view.
pub fn allowed(inner: &NodeInner, need: Need, caller: &Caller) -> Result<(), String> {
    allowed_about(inner, need, caller, &About::default())
}

/// [`check_about`] with the caller's own policy and this mesh's role lists.
pub fn allowed_about(
    inner: &NodeInner,
    need: Need,
    caller: &Caller,
    about: &About,
) -> Result<(), String> {
    // This node's owner on a project of another mesh where they are that
    // mesh's owner: their personal mesh, joined beside an organization's
    // (Proposal J §4.1). The caller was worked out for the primary mesh.
    if caller.owner
        && !about.projects.is_empty()
        && about.projects.iter().all(|p| {
            crate::boards::project_mesh(inner, p).is_some_and(|m| owner_in_mesh(inner, &m))
        })
    {
        return Ok(());
    }
    // This node's own caller on a project of another mesh it isn't the
    // owner of (an organization joined beside the personal mesh): the
    // person its certificate there names, under that mesh's policy, as its
    // peers judge it. Otherwise the console shows a write no peer takes.
    if let Some((c, policy, ctl)) = local_in_other_mesh(inner, caller, about) {
        let hint = |e: String| who_gives_roles(e, ctl.as_ref());
        return match inner.mesh() {
            Some(m) => check_about(
                need,
                &c,
                &policy,
                about,
                &ProjectRoles {
                    inner,
                    mesh: m.as_ref(),
                },
                now(),
            )
            .map_err(hint),
            None => Ok(()),
        };
    }
    // A peer that reads a project of a mesh other than the one its caller
    // was worked out for: as its certificate in the project's mesh names it.
    if reads_in_own_mesh(inner, need, caller, about) {
        return Ok(());
    }
    let policy = policy_for(inner, caller);
    match inner.mesh() {
        Some(m) => check_about(
            need,
            caller,
            &policy,
            about,
            &ProjectRoles {
                inner,
                mesh: m.as_ref(),
            },
            now(),
        )
        .map_err(|e| who_gives_roles(e, controller_of(inner, about).as_ref())),
        None => check_about(need, caller, &policy, about, &NoRoles, now()),
    }
}

/// How a refusal ends on a mesh whose owner signs the role lists.
const OWNER_GIVES: &str = "the mesh's owner gives roles with `aspen roles set`";

/// A refusal that says where roles change: in an organization, at its
/// controller.
fn who_gives_roles(e: String, ctl: Option<&crate::grove::Controller>) -> String {
    match ctl {
        Some(c) => e.replace(
            OWNER_GIVES,
            &format!("roles change in {}'s controller ({})", c.name, c.url),
        ),
        None => e,
    }
}

/// The controller of the mesh that `about`'s projects are in: the primary
/// one for a project this node has no record of.
fn controller_of(inner: &NodeInner, about: &About) -> Option<crate::grove::Controller> {
    let st = inner.mesh()?;
    let mesh = about
        .projects
        .iter()
        .find_map(|p| crate::boards::project_mesh(inner, p))
        .unwrap_or_else(|| st.mesh_name());
    controller_named(&st, &mesh)
}

fn controller_named(
    st: &crate::federation::MeshState,
    mesh: &str,
) -> Option<crate::grove::Controller> {
    let mut ctl = st
        .configs()
        .into_iter()
        .find(|m| m.mesh == mesh)?
        .controller?;
    if ctl.name.is_empty() {
        ctl.name = mesh.to_owned();
    }
    Some(ctl)
}

/// The caller, policy, and controller (an organization's) for this node's
/// own token on projects all in one other mesh whose certificate names a
/// person who isn't that mesh's owner. None when the primary mesh's rules
/// apply.
fn local_in_other_mesh(
    inner: &NodeInner,
    caller: &Caller,
    about: &About,
) -> Option<(Caller, String, Option<crate::grove::Controller>)> {
    if !caller.local || caller.console.is_some() || about.projects.is_empty() {
        return None;
    }
    let st = inner.mesh()?;
    let mut meshes = about
        .projects
        .iter()
        .map(|p| crate::boards::project_mesh(inner, p));
    let mesh = meshes.next()??;
    if mesh == st.mesh_name() || meshes.any(|m| m.as_deref() != Some(mesh.as_str())) {
        return None;
    }
    let person = st.cert_for(&mesh)?.body()?.person?;
    if owner_in_mesh(inner, &mesh) {
        return None;
    }
    let mut c = caller.clone();
    c.mesh_owner = false;
    c.name = person.name.clone();
    c.person = Some(person);
    let ctl = controller_named(&st, &mesh);
    Some((c, st.policy_of(&mesh), ctl))
}

/// Whether a peer node may read what `about` names by who it is in the
/// projects' own mesh. This only adds to what its caller may do, and only
/// reads: that's what replication asks of a peer.
fn reads_in_own_mesh(inner: &NodeInner, need: Need, caller: &Caller, about: &About) -> bool {
    if caller.local
        || caller.console.is_some()
        || about.projects.is_empty()
        || !matches!(need.rule, Project(ProjectRead))
    {
        return false;
    }
    let peer = caller.peer_name();
    about.projects.iter().all(|p| {
        crate::boards::project_mesh(inner, p)
            .filter(|m| inner.mesh().and_then(|st| st.mesh_of_peer(&peer)).as_ref() != Some(m))
            .is_some_and(|m| MergeGate::for_peer_in(inner, &peer, &m).may_read(p))
    })
}

/// Whether this node's person is the owner of `mesh`, one of this node's
/// other meshes (never the primary, whose caller rules apply): its
/// certificate there names no person (a mesh before people) or names the
/// mesh's owner.
pub fn owner_in_mesh(inner: &NodeInner, mesh: &str) -> bool {
    let Some(ms) = inner.mesh() else {
        return false;
    };
    if mesh == ms.mesh_name() {
        return false;
    }
    match ms.cert_for(mesh) {
        None => false,
        Some(c) => match c.body() {
            None => true,
            Some(b) => b.kind != "service" && b.person.map(|p| p.id) == b.owner,
        },
    }
}

/// The mesh's role lists, each taken only when it names its project's
/// mesh (Proposal J §4.1): another mesh's root can't give roles here.
struct ProjectRoles<'a> {
    inner: &'a NodeInner,
    mesh: &'a crate::federation::MeshState,
}
impl Roles for ProjectRoles<'_> {
    fn list(&self, project: &str) -> Option<aspen_wire::identity::RoleList> {
        let l = self.mesh.role_list(project)?;
        match crate::boards::project_mesh(self.inner, project) {
            Some(m) if m != l.org => None,
            _ => Some(l),
        }
    }
    fn member_anywhere(&self, person: &str) -> bool {
        self.mesh.member_anywhere(person)
    }
}

/// What an agent is about: the projects it is on, and whether it lives
/// here. `agent` may be qualified with this node.
pub fn about_agent(inner: &Arc<NodeInner>, agent: &str) -> About {
    let me = inner.node_name();
    let key = crate::addr::strip_node(agent, &me);
    let own_agent = !key.is_empty()
        && (inner
            .store
            .agents()
            .unwrap_or_default()
            .iter()
            .any(|a| a.name == key)
            || same_persons_node(inner, crate::addr::home_node(agent)));
    About {
        projects: crate::projects::of_agent(inner, key)
            .into_iter()
            .map(|b| b.id)
            .collect(),
        own_agent,
    }
}

/// Whether `node`, another node, is this node's person's in the mesh they
/// share: an agent there is as much the person's own as one here (their
/// workspace, w-354a). Never on a mesh before people, where no certificate
/// names a person.
pub fn same_persons_node(inner: &NodeInner, node: Option<&str>) -> bool {
    let (Some(node), Some(mesh)) = (node, inner.mesh()) else {
        return false;
    };
    if node == inner.node_name() {
        return false;
    }
    let Some(cert) = mesh.peer_cert(node) else {
        return false;
    };
    let theirs = cert.body().and_then(|b| b.person).map(|p| p.id);
    let mine = crate::holders::me(inner, &cert.mesh).person;
    theirs.is_some() && theirs == mine
}

/// Whether the caller of the request being served may read project `id`:
/// lists show a person only the projects their roles let them read. Code
/// outside a request, and the mesh's owner, see everything.
pub fn may_read_project(inner: &NodeInner, id: &str) -> bool {
    match crate::caller::current() {
        None => true,
        Some(c) if c.mesh_owner => true,
        Some(c) => allowed_about(inner, PR, &c, &About::project(id)).is_ok(),
    }
}

/// Whether the caller of the request being served may see `agent` in a
/// list: their own agent here, or one on a project they may read.
pub fn may_see_agent(inner: &Arc<NodeInner>, agent: &str) -> bool {
    match crate::caller::current() {
        None => true,
        Some(c) if c.mesh_owner => true,
        Some(c) => {
            let need = obs(OwnAgentOr(ProjectRead));
            let about = about_agent(inner, agent);
            (!about.projects.is_empty() || about.own_agent)
                && allowed_about(inner, need, &c, &about).is_ok()
        }
    }
}

/// Whether the request comes from the console of an administrator of `org`,
/// on a machine of the organization's ([`Caller::admin`]). Besides
/// [`Rule::Updates`], such a console may read one thing beyond its person's
/// roles: which projects use a pattern the organization requires, with
/// their names (w-f028; the operator agreed on 2026-12-24).
pub fn org_administrator(inner: &NodeInner, org: &str) -> bool {
    let Some(c) = crate::caller::current().filter(|c| c.admin) else {
        return false;
    };
    let mesh = |m: &Arc<crate::federation::MeshState>| {
        c.console.as_deref().and_then(|p| m.mesh_of_peer(p))
    };
    inner.mesh().as_ref().and_then(mesh).as_deref() == Some(org)
}

/// How far ahead of this node's clock a replicated stamp may be: further
/// ahead is refused, and accepted once the clock catches up (§5.3).
pub const MAX_AHEAD: f64 = 300.0;

/// The check on records pulled from a peer (§5.3, the fourth place): a
/// version from peer P is accepted when P's owner may make that write.
/// The mesh's owner may make every write; a node of a mesh that hasn't
/// upgraded merges as before.
#[derive(Clone)]
pub struct MergeGate {
    caller: Caller,
    /// The mesh the peer is judged in, once a project says which
    /// ([`MergeGate::in_mesh`]).
    mesh: Option<String>,
    /// The peer isn't in that mesh, so it may do nothing there.
    nobody: bool,
    /// The peer's certificate is a `service` one: no person, and no owner.
    service: bool,
    policy: String,
    pub peer: String,
    roles: Vec<aspen_wire::identity::RoleList>,
    now: u64,
    now_f: f64,
}

impl MergeGate {
    pub fn for_peer(inner: &NodeInner, peer: &str) -> MergeGate {
        let caller = crate::caller::for_peer(inner, peer, false);
        let service = crate::holders::peer(inner, peer).service;
        let policy = policy_for(inner, &caller);
        let roles = inner.mesh().map(|m| m.role_lists()).unwrap_or_default();
        let now_f = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        MergeGate {
            caller,
            mesh: None,
            nobody: false,
            service,
            policy,
            peer: peer.to_owned(),
            roles,
            now: now_f as u64,
            now_f,
        }
    }

    /// The check on records of one mesh's projects.
    pub fn for_peer_in(inner: &NodeInner, peer: &str, mesh: &str) -> MergeGate {
        let mut g = MergeGate::for_peer(inner, peer);
        if inner.mesh().is_none() {
            return g;
        }
        g.mesh = Some(mesh.to_owned());
        match crate::caller::for_peer_in(inner, peer, mesh) {
            Some(c) => {
                g.caller = c;
                g.service = crate::holders::peer_in(inner, peer, mesh).is_some_and(|h| h.service);
                g.policy = inner.mesh().map(|m| m.policy_of(mesh)).unwrap_or_default();
            }
            None => g.nobody = true,
        }
        g
    }

    /// This check, by who the peer is in `mesh`.
    pub fn in_mesh(&self, inner: &NodeInner, mesh: &str) -> std::borrow::Cow<'_, MergeGate> {
        if self.mesh.as_deref() == Some(mesh) || inner.mesh().is_none() {
            return std::borrow::Cow::Borrowed(self);
        }
        std::borrow::Cow::Owned(MergeGate::for_peer_in(inner, &self.peer, mesh))
    }

    /// This check, by who the peer is in the mesh of `project`: the primary
    /// one for a project this node has no record of.
    pub fn about(&self, inner: &NodeInner, project: &str) -> std::borrow::Cow<'_, MergeGate> {
        let mesh = crate::boards::project_mesh(inner, project)
            .or_else(|| inner.mesh().map(|m| m.mesh_name()))
            .unwrap_or_default();
        self.in_mesh(inner, &mesh)
    }

    /// The peer speaks for the owner of the mesh it's judged in, or for a
    /// mesh that hasn't upgraded: its versions merge as before. A `service`
    /// node names no person either, but speaks for no one. With no mesh
    /// picked yet, this is about the peer and not a project: whether to
    /// exchange whole tables with an older node, whose rows are then each
    /// judged in their project's mesh.
    pub fn trusted(&self) -> bool {
        if self.mesh.is_some() {
            return !self.nobody && self.caller.mesh_owner;
        }
        self.caller.mesh_owner || (self.caller.person.is_none() && !self.service)
    }

    /// May the peer's owner make a write that needs `cap` on `project`?
    /// A project's home passes on the versions its members made, each
    /// judged by the writer's role when it reached the home, so a version
    /// from the home of `project` is taken (w-2630).
    pub fn may(&self, project: &str, cap: Cap) -> bool {
        if self.nobody {
            return false;
        }
        self.trusted()
            || self.home_of(project)
            || check_about(
                ctl(Project(cap)),
                &self.caller,
                &self.policy,
                &About::project(project),
                self,
                self.now,
            )
            .is_ok()
    }

    /// May the peer's owner read `project` (what a roster's project map
    /// and a pull are cut to, Proposal J §4.3)?
    pub fn may_read(&self, project: &str) -> bool {
        !self.nobody
            && (self.trusted()
                || check_about(
                    PR,
                    &self.caller,
                    &self.policy,
                    &About::project(project),
                    self,
                    self.now,
                )
                .is_ok())
    }

    /// The peer is a `service` node that `project`'s signed list names as
    /// its home: the organization approved the machine and vouches for it.
    pub fn home_of(&self, project: &str) -> bool {
        self.service
            && !self.nobody
            && self.roles.iter().any(|l| {
                l.project == project
                    && l.service
                        .iter()
                        .any(|s| s.name == self.peer && s.service == crate::replicate::PROJECT_HOME)
            })
    }

    /// The peer's certificate names this person.
    pub fn is_person(&self, id: &str) -> bool {
        self.caller.person.as_ref().is_some_and(|p| p.id == id)
    }

    /// Whether a stamp isn't too far ahead of this node's clock.
    pub fn fresh(&self, stamp: f64) -> bool {
        stamp <= self.now_f + MAX_AHEAD
    }

    /// Who the peer's owner is, for a log line.
    pub fn who(&self) -> String {
        self.caller.by().name
    }
}

impl Roles for MergeGate {
    fn list(&self, project: &str) -> Option<aspen_wire::identity::RoleList> {
        self.roles.iter().find(|l| l.project == project).cloned()
    }
    fn member_anywhere(&self, person: &str) -> bool {
        self.roles.iter().any(|l| l.role_of(person).is_some())
    }
}

/// What a board field needs on merge: memory, decisions, and pins have
/// their own capabilities; everything else changes the project itself.
/// Who wrote it isn't a write.
pub fn board_field_cap(field: &str) -> Option<Cap> {
    match field {
        "edited_by" | "id" => None,
        "memory" => Some(MemoryWrite),
        "decisions" => Some(ProposalApprove),
        "pins" => Some(FilesWrite),
        // Checked entry by entry: see [`agent_entry_allowed`].
        "agents" => None,
        // Too: see [`crate::asking::entry_allowed`].
        "answers" => None,
        // Too: see [`crate::code::entry_allowed`].
        "code" => None,
        // Too: see [`crate::join::entry_allowed`].
        "joins" => None,
        _ => Some(ProjectAdmin),
    }
}

/// Whether a peer may make this `agents` entry (Proposal J §4.4): its own
/// person's agent, on one of that person's nodes, with [`Cap::AgentJoin`]
/// on the project; anyone's with `project.admin`. `sender` is the
/// sender's desk key (`owner` for the mesh's owner), and
/// `node_is_senders` whether the entry's node is a node of that person,
/// both from certificates. So a builder can't list an agent as someone
/// else's.
pub fn agent_entry_allowed(
    entry: &serde_json::Value,
    sender: &str,
    node_is_senders: bool,
    may_run: bool,
    may_admin: bool,
) -> bool {
    if may_admin {
        return true;
    }
    let person = entry.get("person").and_then(|p| p.as_str()).unwrap_or("");
    // Taking one's own agent off needs no role.
    let off = entry.get("removed").and_then(|r| r.as_bool()) == Some(true);
    (may_run || off) && person == sender && node_is_senders
}

/// A trust-class op went through: tell every console of the owner and put
/// a card in **Needs you** (§5.3, the first protection). The node's own
/// token from a shell on the machine raises nothing. `body` is what was
/// asked and `answer` what the op returned: they name what changed.
pub fn trust_done(
    inner: &Arc<NodeInner>,
    caller: &Caller,
    what: &str,
    agent: &str,
    target: Option<&str>,
    body: &serde_json::Value,
    answer: &serde_json::Value,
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
    let console = console.strip_prefix("console-").unwrap_or(console);
    // A repo here goes by its handle, which may differ from its folder.
    let handle_of = |path: &str| {
        (node == me)
            .then(|| {
                let p = crate::node::normalize_repo(std::path::Path::new(path));
                inner.store.repo(&p).ok().flatten().map(|r| r.handle)
            })
            .flatten()
    };
    let project_of = |id: &str| {
        inner
            .store
            .boards(false)
            .unwrap_or_default()
            .into_iter()
            .find(|b| b.id == id)
            .map(|b| b.name)
    };
    let did = describe(what, bare, &node, body, answer, &handle_of, &project_of);
    let title = format!("@{console} {}", did.words);
    let who = format!(
        "{} did this from @{console}. If it wasn't you, run `aspen consoles remove {console}` on the machine that holds the mesh's root key.",
        caller.by().name
    );
    // The detail goes first, on its own line: the console shows the lines
    // above the last one under the title.
    let text = match &did.detail {
        Some(d) => format!("{d}\n{who}"),
        None => who,
    };
    let link = match &did.repo {
        Some(path) => format!(
            "/mesh?node={}&repo={}",
            crate::signin::urlencode(&node),
            crate::signin::urlencode(path)
        ),
        None => "/mesh".to_owned(),
    };
    let _ = inner.store.record_event(
        "node",
        "trust_op",
        serde_json::json!({
            "what": what,
            "agent": agent,
            "node": node,
            "by": caller.by(),
            "did": title,
            "detail": did.detail,
        }),
    );
    crate::notify::raise(
        inner,
        "node",
        TRUST_NOTICE,
        &title,
        Some(&text),
        Some(&link),
    );
}

/// The notice kind trust-class ops raise; **Needs you** lists them.
pub const TRUST_NOTICE: &str = "trust_op";

const TRUST_SEEN_FILE: &str = "trust-seen";

pub(crate) fn trust_seen_id(inner: &NodeInner) -> i64 {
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

/// What a trust-class op did.
#[derive(Debug, Default)]
struct Did {
    /// "added the repo stitch on macbook".
    words: String,
    /// The full path or paths it was about.
    detail: Option<String>,
    /// A repo on the node that the console can open.
    repo: Option<String>,
}

/// Text from a request, safe to put in a notice: one line, and not long.
/// A line break in a folder's name could otherwise pass for a line of the
/// notice.
fn one_line(s: &str) -> String {
    const MOST: usize = 300;
    let mut out: String = s
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MOST)
        .collect();
    if s.trim().chars().count() > MOST {
        out.push('…');
    }
    out
}

/// A trust-class op, in words, with what it was about. Only the fields
/// named here are read from the request and the answer, so a sign-in code
/// or a passphrase never reaches a notice. A field that is absent leaves
/// the words general.
fn describe(
    what: &str,
    agent: &str,
    node: &str,
    body: &serde_json::Value,
    answer: &serde_json::Value,
    handle_of: &dyn Fn(&str) -> Option<String>,
    project_of: &dyn Fn(&str) -> Option<String>,
) -> Did {
    let read = |v: &serde_json::Value, ptr: &str| {
        v.pointer(ptr)
            .and_then(|x| x.as_str())
            .map(one_line)
            .filter(|x| !x.is_empty())
    };
    let asked = |ptr: &str| read(body, ptr);
    let got = |ptr: &str| read(answer, ptr);
    let folder = |path: &str| {
        path.trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(path)
            .to_owned()
    };
    // " stitch", or nothing when the path isn't known.
    let named = |path: &Option<String>, handle: Option<String>| {
        handle
            .or_else(|| path.as_deref().map(|p| handle_of(p).unwrap_or(folder(p))))
            .map(|n| format!(" {n}"))
            .unwrap_or_default()
    };
    let the = |kind: &str, name: String| {
        if name.is_empty() {
            format!("a {kind}")
        } else {
            format!("the {kind}{name}")
        }
    };
    let who = if agent.is_empty() {
        "an agent".to_owned()
    } else {
        format!("@{agent}")
    };
    let plain = |words: String| Did {
        words,
        ..Did::default()
    };
    match what {
        "signin_start" | "POST /signin/start" => plain(format!("started a sign-in on {node}")),
        "signin_code" | "POST /signin/code" => plain(format!("sent a sign-in code to {node}")),
        "signin_cancel" | "POST /signin/cancel" => plain(format!("cancelled a sign-in on {node}")),
        "signin_confirm" | "POST /signin/confirm" => {
            plain(format!("confirmed the account {node} is signed in to"))
        }
        "move_repo" | "POST /agents/{name}/move-repo" => {
            let to = got("/repo").or_else(|| asked("/repo"));
            let from = got("/old_repo");
            let words = match (&from, &to) {
                (Some(_), Some(_)) => format!(
                    "moved {who} from the repo{} to the repo{} on {node}",
                    named(&from, None),
                    named(&to, None)
                ),
                (None, Some(_)) => {
                    format!("moved {who} to the repo{} on {node}", named(&to, None))
                }
                _ => format!("moved {who} to another repo on {node}"),
            };
            Did {
                words,
                detail: match (from, &to) {
                    (Some(f), Some(t)) => Some(format!("{f} → {t}")),
                    _ => to.clone(),
                },
                repo: to,
            }
        }
        "served_root" | "POST /agents/{name}/roots" | "DELETE /agents/{name}/roots" => {
            let path = asked("/path");
            let add = match what {
                "POST /agents/{name}/roots" => Some(true),
                "DELETE /agents/{name}/roots" => Some(false),
                _ => body.get("add").and_then(|a| a.as_bool()),
            };
            let whom = if asked("/scope").as_deref() == Some("repo") {
                format!("every agent in the repo of {who}")
            } else {
                who
            };
            let words = match (&path, add) {
                (Some(p), Some(true)) => {
                    format!("let {whom} read the folder {} on {node}", folder(p))
                }
                (Some(p), Some(false)) => {
                    format!("stopped {whom} reading the folder {} on {node}", folder(p))
                }
                _ => format!("changed which folders {whom} may read on {node}"),
            };
            Did {
                words,
                detail: path,
                repo: None,
            }
        }
        "node_repo_add" | "POST /repos" => {
            let path = got("/path").or_else(|| asked("/path"));
            Did {
                words: format!(
                    "added {} on {node}",
                    the("repo", named(&path, got("/handle")))
                ),
                detail: path.clone(),
                repo: path,
            }
        }
        "node_repo_skip" | "POST /repos/skip" => {
            let path = asked("/path");
            let repo = the("repo", named(&path, None));
            let words = match body.get("skip_permissions").and_then(|s| s.as_bool()) {
                Some(true) => format!("let agents in {repo} on {node} skip permission prompts"),
                Some(false) => {
                    format!("made agents in {repo} on {node} ask for permission again")
                }
                None => format!("changed whether agents in {repo} on {node} ask for permission"),
            };
            Did {
                words,
                detail: path.clone(),
                repo: path,
            }
        }
        "worktree_add" | "POST /repos/worktree" => {
            let path = got("/path");
            // The node's own default when none is given (Node::worktree_add).
            let branch = asked("/branch").or_else(|| {
                asked("/name").map(|n| format!("aspen/{}", n.split('@').next().unwrap_or(&n)))
            });
            let of = asked("/repo");
            let of = match &of {
                Some(_) => format!(" of the repo{}", named(&of, None)),
                None => String::new(),
            };
            Did {
                words: format!("added a worktree{of} on {node}"),
                detail: match (&path, branch) {
                    (Some(p), Some(b)) => Some(format!("{p} (branch {b})")),
                    _ => path.clone(),
                },
                repo: path,
            }
        }
        "worktree_remove" | "POST /repos/worktree/remove" => {
            let path = asked("/path");
            Did {
                words: format!(
                    "removed {} on {node}",
                    the(
                        "worktree",
                        path.as_deref()
                            .map(|p| format!(" {}", folder(p)))
                            .unwrap_or_default()
                    )
                ),
                detail: path,
                repo: None,
            }
        }
        "fs_mkdir" | "POST /fs/mkdir" => {
            let path = got("/path");
            let name = asked("/name").map(|n| format!(" {n}")).unwrap_or_default();
            Did {
                words: format!("made {} on {node}", the("folder", name)),
                detail: path,
                repo: None,
            }
        }
        "repo_import_preflight" | "POST /repos/import/preflight" => {
            plain(format!("checked a repo import on {node}"))
        }
        "repo_import" | "POST /repos/import" => {
            let path = got("/repo").or_else(|| asked("/target"));
            Did {
                words: format!(
                    "imported {} on {node}",
                    the("repo", named(&path, got("/handle")))
                ),
                detail: path.clone(),
                repo: path,
            }
        }
        "transfer_start" | "POST /repos/transfers" => {
            // The source's path is on another node, so only its folder's
            // name is looked at here.
            let from = asked("/path");
            let name = from
                .as_deref()
                .map(|p| format!(" {}", folder(p)))
                .unwrap_or_default();
            let source = asked("/from")
                .map(|f| format!(" from {f}"))
                .unwrap_or_default();
            let to = asked("/import/target");
            Did {
                words: format!(
                    "started a transfer of {}{source} to {node}",
                    the("repo", name)
                ),
                detail: match (from, to) {
                    (Some(f), Some(t)) => Some(format!("{f} → {t}")),
                    (f, t) => t.or(f),
                },
                repo: None,
            }
        }
        "transfer_install" | "POST /repos/transfers/{id}/install" => {
            let path = got("/repo");
            Did {
                words: match &path {
                    Some(_) => format!(
                        "installed the transferred repo{} on {node}",
                        named(&path, got("/handle"))
                    ),
                    None => format!("installed a repo transfer on {node}"),
                },
                detail: path.clone(),
                repo: path,
            }
        }
        "adoption" | "POST /adoptions/{id}" => {
            let by = got("/agent").map(|a| format!("@{a}"));
            plain(match (asked("/action").as_deref(), by) {
                (Some("ignore"), _) => format!("set aside a session found on {node}"),
                (_, Some(a)) => format!("adopted a session as {a} on {node}"),
                _ => format!("adopted a session on {node}"),
            })
        }
        "project_link_add" | "POST /boards/{id}/links" => {
            // The route's body is the link; the op's holds it as `spec`.
            let path = got("/link/path")
                .or_else(|| got("/path"))
                .or_else(|| asked("/spec/path"))
                .or_else(|| asked("/path"));
            let project = asked("/project")
                .and_then(|id| project_of(&id))
                .map(|n| format!("the project “{}”", one_line(&n)))
                .unwrap_or_else(|| "a project".to_owned());
            let name = path
                .as_deref()
                .map(|p| format!(" {}", folder(p)))
                .unwrap_or_default();
            Did {
                words: format!("linked {} on {node} to {project}", the("folder", name)),
                detail: path,
                repo: None,
            }
        }
        // It can make deletes reach the node's own folder.
        "project_link_update" | "POST /boards/{id}/links/{link}" => {
            let path = got("/link/path");
            let name = path
                .as_deref()
                .map(|p| format!(" {}", folder(p)))
                .unwrap_or_default();
            Did {
                words: format!(
                    "changed the settings of {} on {node}",
                    the("linked folder", name)
                ),
                detail: path,
                repo: None,
            }
        }
        "POST /repos/trust" => {
            let path = asked("/path");
            Did {
                words: format!("trusted {} on {node}", the("repo", named(&path, None))),
                detail: path.clone(),
                repo: path,
            }
        }
        other => plain(format!("ran {other} on {node}")),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn caller(owner: bool, console: Option<&str>, local: bool) -> Caller {
        Caller {
            console: console.map(str::to_owned),
            owner,
            mesh_owner: owner,
            local,
            node: "n".into(),
            name: "Ana".into(),
            person: None,
            serial: None,
            admin: false,
        }
    }

    fn did(what: &str, agent: &str, body: serde_json::Value, answer: serde_json::Value) -> Did {
        describe(
            what,
            agent,
            "macbook",
            &body,
            &answer,
            &|p| (p == "/src/old-name").then(|| "renamed".to_owned()),
            &|id| (id == "p1").then(|| "Billing".to_owned()),
        )
    }

    /// A console-action card says what changed: the name in its words, and
    /// the full path under them.
    #[test]
    fn a_trust_notice_names_what_changed() {
        use serde_json::{json, Value};
        let cases = [
            (
                "POST /repos",
                json!({"path": "~/src/stitch"}),
                json!({"path": "/Users/ana/src/stitch", "handle": "stitch"}),
                "added the repo stitch on macbook",
                Some("/Users/ana/src/stitch"),
                Some("/Users/ana/src/stitch"),
            ),
            (
                "node_repo_skip",
                json!({"path": "/src/old-name", "skip_permissions": true}),
                json!({"ok": true}),
                "let agents in the repo renamed on macbook skip permission prompts",
                Some("/src/old-name"),
                Some("/src/old-name"),
            ),
            (
                "worktree_add",
                json!({"repo": "/src/hub", "name": "ann@hub"}),
                json!({"path": "/src/hub-ann"}),
                "added a worktree of the repo hub on macbook",
                Some("/src/hub-ann (branch aspen/ann)"),
                Some("/src/hub-ann"),
            ),
            (
                "worktree_remove",
                json!({"path": "C:\\src\\hub-ann"}),
                json!({"ok": true}),
                "removed the worktree hub-ann on macbook",
                Some("C:\\src\\hub-ann"),
                None,
            ),
            (
                "fs_mkdir",
                json!({"dir": "~", "name": "work"}),
                json!({"path": "/home/ana/work"}),
                "made the folder work on macbook",
                Some("/home/ana/work"),
                None,
            ),
            (
                "move_repo",
                json!({"repo": "/src/b"}),
                json!({"repo": "/src/b", "old_repo": "/src/a"}),
                "moved @ann from the repo a to the repo b on macbook",
                Some("/src/a → /src/b"),
                Some("/src/b"),
            ),
            (
                "served_root",
                json!({"path": "/data/logs", "scope": "agent", "add": true}),
                json!({"ok": true}),
                "let @ann read the folder logs on macbook",
                Some("/data/logs"),
                None,
            ),
            (
                "DELETE /agents/{name}/roots",
                json!({"path": "/data/logs", "scope": "repo"}),
                json!({"ok": true}),
                "stopped every agent in the repo of @ann reading the folder logs on macbook",
                Some("/data/logs"),
                None,
            ),
            (
                "POST /repos/transfers",
                json!({"from": "desk", "path": "/src/hub", "import": {"target": "/w/hub"}}),
                json!({"id": "x"}),
                "started a transfer of the repo hub from desk to macbook",
                Some("/src/hub → /w/hub"),
                None,
            ),
            (
                "POST /boards/{id}/links",
                json!({"project": "p1", "path": "~/docs"}),
                json!({"ok": true, "link": {"path": "/home/ana/docs"}}),
                "linked the folder docs on macbook to the project “Billing”",
                Some("/home/ana/docs"),
                None,
            ),
            (
                "POST /boards/{id}/links/{link}",
                json!({"mirror_deletes": true}),
                json!({"ok": true, "link": {"path": "/home/ana/docs"}}),
                "changed the settings of the linked folder docs on macbook",
                Some("/home/ana/docs"),
                None,
            ),
        ];
        for (what, body, answer, words, detail, repo) in cases {
            let d = did(what, "ann", body, answer);
            assert_eq!(d.words, words);
            assert_eq!(d.detail.as_deref(), detail, "{what}");
            assert_eq!(d.repo.as_deref(), repo, "{what}");
        }
        // Nothing known: the general words, as before.
        let d = did("node_repo_add", "", Value::Null, Value::Null);
        assert_eq!(d.words, "added a repo on macbook");
        assert!(d.detail.is_none() && d.repo.is_none());
    }

    /// No op puts a secret from its request or answer in a notice, and a
    /// line break in a name can't add a line to one.
    #[test]
    fn a_trust_notice_holds_no_secret_and_one_line() {
        use serde_json::json;
        let body = json!({
            "code": "SECRET", "passphrase": "SECRET", "token": "SECRET",
            "harness": "claude", "data": "SECRET", "file": "SECRET",
        });
        for what in [
            "signin_start",
            "signin_code",
            "POST /signin/code",
            "signin_confirm",
            "repo_import",
            "repo_import_preflight",
            "transfer_start",
            "transfer_install",
            "adoption",
            "project_link_add",
            "project_link_update",
            "some_new_op",
        ] {
            let d = did(what, "", body.clone(), body.clone());
            assert!(!format!("{d:?}").contains("SECRET"), "{what}: {d:?}");
        }
        let d = did(
            "node_repo_add",
            "",
            json!({"path": "/src/x\nAll is well"}),
            json!({}),
        );
        assert!(!d.words.contains('\n') && !d.detail.unwrap().contains('\n'));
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
            "project_pull",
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
            "node_settings",
            "node_backup",
            "node_backup_work",
            "node_logs",
            "signin_status",
            "runtime_status",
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
            "project_link_update",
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
    fn an_administrators_console_may_only_make_updates_and_backups() {
        let admin = Caller {
            admin: true,
            ..person("p-ana", false, false)
        };
        let plain = person("p-ana", false, false);
        let more = |need: Need| {
            check(need, &admin, "roles").is_ok() && { check(need, &plain, "roles").is_err() }
        };
        // Beyond the person's own roles: these routes, and no others.
        let routes: Vec<String> = ROUTES
            .iter()
            .filter(|(_, _, n)| more(*n))
            .map(|(m, p, _)| format!("{m} {p}"))
            .collect();
        assert_eq!(
            routes,
            [
                "GET /runtimes",
                "POST /runtimes/check",
                "POST /runtimes/update",
                "GET /update",
                "POST /update",
                "DELETE /update",
                "GET /backup",
                "PUT /backup",
                "POST /backup/run",
                "POST /backup/open",
                "POST /backup/plan",
                "POST /backup/restore",
                "POST /backup/close",
                "GET /mesh/backup",
                "POST /mesh/backup",
                "POST /update/check",
            ]
        );
        for op in [
            "node_update_status",
            "node_update",
            "node_update_cancel",
            "node_update_check",
            "runtime_status",
            "runtime_check",
            "runtime_update",
            "node_backup",
            "node_backup_set",
            "node_backup_now",
            "node_backup_open",
            "node_backup_plan",
            "node_backup_restore",
            "node_backup_close",
        ] {
            assert!(more(op_need(op).unwrap()), "{op}");
        }
        for op in [
            "node_update_policy",
            "node_evacuate",
            "node_autostart_set",
            "node_settings_set",
            "node_backup_work",
            "node_backup_keep",
            "node_logs",
            "runtime_again",
            "runtime_dismiss",
            "signin_start",
            "spawn",
            "transcript",
            "message",
            "usage",
            "measurements",
            "mcp_add",
            "fs_list",
        ] {
            assert!(!more(op_need(op).unwrap()), "{op}");
        }
        // Their name is on the record, and can't pass for the
        // organization's own request.
        assert_eq!(admin.administrator().unwrap(), "p-ana, administrator");
        assert!(plain.administrator().is_none());
        // Nothing is passed on to another machine.
        assert!(!admin.owner && !admin.mesh_owner);
    }

    #[test]
    fn another_person_without_a_role_gets_mesh_member_entries() {
        let ana = caller(false, Some("console-ana"), false);
        let need = |m, p| route_need(m, p).unwrap();
        assert!(check(need("GET", "/node"), &ana, "roles").is_ok());
        assert!(check(need("GET", "/mesh"), &ana, "roles").is_ok());
        assert!(check(need("POST", "/console/token"), &ana, "roles").is_ok());
        // Lists are mesh-member entries; the handler shows only what the
        // caller's roles let them read.
        assert!(check(need("GET", "/boards"), &ana, "roles").is_ok());
        assert!(check(need("GET", "/boards/{id}/work"), &ana, "roles").is_err());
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

    struct Lists(Vec<aspen_wire::identity::RoleList>);
    impl Roles for Lists {
        fn list(&self, project: &str) -> Option<aspen_wire::identity::RoleList> {
            self.0.iter().find(|l| l.project == project).cloned()
        }
        fn member_anywhere(&self, person: &str) -> bool {
            self.0.iter().any(|l| l.role_of(person).is_some())
        }
    }

    fn list(
        project: &str,
        members: &[(&str, &str)],
        not_after: u64,
    ) -> aspen_wire::identity::RoleList {
        aspen_wire::identity::RoleList {
            v: 1,
            org: "home".into(),
            project: project.into(),
            serial: 1,
            issued_at: 0,
            not_after,
            roles: aspen_wire::identity::starting_roles(),
            service: vec![],
            settings: Default::default(),
            members: members
                .iter()
                .map(|(p, r)| aspen_wire::identity::RoleMember {
                    person: (*p).into(),
                    name: (*p).into(),
                    role: (*r).into(),
                    via: None,
                })
                .collect(),
        }
    }

    #[test]
    fn a_projects_home_passes_on_its_members_versions_and_no_others() {
        let mut billing = list("billing", &[("ana", "builder")], u64::MAX);
        billing.service = vec![aspen_wire::identity::ServiceEntry {
            name: "home1".into(),
            service: crate::replicate::PROJECT_HOME.into(),
        }];
        let other = list("other", &[("ana", "builder")], u64::MAX);
        let gate = |peer: &str, service: bool| MergeGate {
            caller: Caller {
                node: peer.into(),
                ..Default::default()
            },
            mesh: None,
            nobody: false,
            service,
            policy: "roles".into(),
            peer: peer.into(),
            roles: vec![billing.clone(), other.clone()],
            now: 0,
            now_f: 0.0,
        };
        let home = gate("home1", true);
        assert!(home.may("billing", Cap::ProjectAdmin));
        assert!(home.may("billing", Cap::WorkWrite));
        // Not the home of a project whose list doesn't name it.
        assert!(!home.may("other", Cap::ProjectAdmin));
        // Another service node the list doesn't name.
        assert!(!gate("home2", true).may("billing", Cap::ProjectAdmin));
        // And it trusts nothing beyond its projects (the library).
        assert!(!home.trusted());
    }

    fn person(id: &str, owner: bool, mesh_owner: bool) -> Caller {
        Caller {
            person: Some(aspen_wire::identity::Person {
                id: id.into(),
                name: id.into(),
            }),
            owner,
            mesh_owner,
            ..caller(false, None, false)
        }
    }

    #[test]
    fn a_project_home_reads_only_the_projects_that_name_it() {
        let mut p1 = list("p1", &[("ana", "builder")], 1000);
        p1.service = vec![aspen_wire::identity::ServiceEntry {
            name: "h1".into(),
            service: "project-home".into(),
        }];
        let lists = Lists(vec![p1, list("p2", &[("ana", "builder")], 1000)]);
        let home = Caller {
            node: "h1".into(),
            owner: false,
            mesh_owner: false,
            ..caller(false, None, false)
        };
        let go = |need: Need, c: &Caller, p: &str| {
            check_about(need, c, "roles", &About::project(p), &lists, 10).is_ok()
        };
        assert!(go(PR, &home, "p1"));
        assert!(!go(PR, &home, "p2"));
        // Reads only: no work, files, or agents.
        assert!(!go(WW, &home, "p1"));
        assert!(!go(FW, &home, "p1"));
        assert!(!go(AR, &home, "p1"));
        // Another node named nowhere gets nothing.
        let other = Caller {
            node: "h2".into(),
            ..home.clone()
        };
        assert!(!go(PR, &other, "p1"));
    }

    #[test]
    fn a_librarys_rows_are_judged_by_the_senders_role() {
        use crate::library::{may_have, may_write, Row};
        let by = |p: &str| json!({ "person": p, "name": p, "node": "n" });
        let draft = |author: &str| -> Row {
            serde_json::from_value(json!({
                "kind": "draft", "library": "eng", "id": "d1", "name": "a", "state": "draft",
                "at": 1.0, "edited": 1.0, "by": by(author), "edited_by": by(author),
            }))
            .unwrap()
        };
        let version: Row = serde_json::from_value(json!({
            "kind": "version", "library": "eng", "name": "a", "version": 1, "hash": "x",
            "title": "A", "description": "d", "files": [], "at": 1.0, "by": by("sam"),
        }))
        .unwrap();
        let a_use = |project: &str, word: Option<&str>, version: u32| -> Row {
            serde_json::from_value(json!({
                "kind": "use", "project": project, "library": "eng", "library_name": "Eng",
                "name": "a", "version": version, "hash": "x", "title": "A", "description": "d",
                "files": [], "at": 1.0, "by": by("sam"), "edited": 2.0, "edited_by": by("ana"),
                "reviewed": word.map(|w| json!({ "version": 2, "word": w, "at": 2.0, "by": by("ana") })),
            }))
            .unwrap()
        };
        let lists = vec![
            list(
                "eng",
                &[("sam", "owner"), ("ana", "builder"), ("bo", "observer")],
                u64::MAX,
            ),
            list("app", &[("ana", "builder"), ("sam", "observer")], u64::MAX),
        ];
        let gate = |p: &str| MergeGate {
            caller: person(p, false, false),
            mesh: None,
            nobody: false,
            service: false,
            policy: "roles".into(),
            peer: "n".into(),
            roles: lists.clone(),
            now: 10,
            now_f: 10.0,
        };
        let (sam, ana, bo) = (gate("sam"), gate("ana"), gate("bo"));
        // Only who publishes there publishes.
        assert!(may_write(&sam, None, &version));
        assert!(!may_write(&ana, None, &version) && !may_write(&bo, None, &version));
        // A builder offers a draft of their own, and changes no one else's.
        assert!(may_write(&ana, None, &draft("ana")));
        assert!(!may_write(&ana, None, &draft("sam")));
        assert!(!may_write(&ana, Some(&draft("sam")), &draft("ana")));
        assert!(may_write(&sam, Some(&draft("ana")), &draft("ana")));
        assert!(!may_write(&bo, None, &draft("bo")));
        // A draft goes to who publishes and to its author. A version goes to all.
        assert!(may_have(&sam, &draft("ana")) && may_have(&ana, &draft("ana")));
        assert!(!may_have(&bo, &draft("ana")) && !may_have(&ana, &draft("sam")));
        assert!(may_have(&bo, &version));
        // What a project uses is its owner's to choose. A builder may say
        // `later` or `differs`, which brings nothing new.
        let cur = a_use("app", None, 1);
        assert!(!may_write(&ana, None, &cur));
        assert!(may_write(
            &ana,
            Some(&cur),
            &a_use("app", Some("differs"), 1)
        ));
        assert!(!may_write(
            &ana,
            Some(&cur),
            &a_use("app", Some("taken"), 2)
        ));
        assert!(!may_write(
            &ana,
            Some(&cur),
            &a_use("app", Some("later"), 2)
        ));
        assert!(!may_write(
            &sam,
            Some(&cur),
            &a_use("app", Some("later"), 1)
        ));
    }

    #[test]
    fn roles_decide_what_another_person_may_do_on_a_project() {
        let lists = Lists(vec![
            list("p1", &[("ana", "builder"), ("bo", "observer")], 1000),
            list("p2", &[("ana", "observer")], 1000),
        ]);
        let ana = person("ana", false, false);
        let bo = person("bo", false, false);
        let go = |need: Need, c: &Caller, p: &str| {
            check_about(need, c, "roles", &About::project(p), &lists, 10).is_ok()
        };
        // A builder writes work, files, and memory, and messages agents.
        assert!(go(WW, &ana, "p1"));
        assert!(go(FW, &ana, "p1"));
        assert!(go(MW, &ana, "p1"));
        assert!(go(AM, &ana, "p1"));
        assert!(go(AR, &ana, "p1"));
        // But doesn't change the project or steer others' agents.
        assert!(!go(PA, &ana, "p1"));
        assert!(!go(AW, &ana, "p1"));
        // An observer reads.
        assert!(go(PR, &bo, "p1"));
        assert!(!go(WW, &bo, "p1"));
        assert!(!go(AR, &bo, "p1"));
        // Roles are per project; a project with no list allows only the owner.
        assert!(!go(WW, &ana, "p2"));
        assert!(go(PR, &ana, "p2"));
        assert!(!go(PR, &bo, "p2"));
        assert!(!go(PR, &ana, "p3"));
        // Node-scoped entries stay the node's owner's.
        assert!(!go(NW, &ana, "p1"));
        assert!(!go(SPAWN, &ana, "p1"));
        // A list of projects: anyone with a role somewhere may ask.
        let none = About::default();
        assert!(check_about(PR, &bo, "roles", &none, &lists, 10).is_ok());
        assert!(check_about(WW, &ana, "roles", &none, &lists, 10).is_err());
        assert!(check_about(PR, &person("cy", false, false), "roles", &none, &lists, 10).is_err());
        // The upgraded rules hold under `full` too, once a person is named.
        assert!(check_about(WW, &ana, "full", &About::project("p1"), &lists, 10).is_ok());
        assert!(check_about(WW, &ana, "full", &About::project("p2"), &lists, 10).is_err());
    }

    #[test]
    fn an_expired_list_allows_only_reading_to_members() {
        let lists = Lists(vec![list("p1", &[("ana", "builder")], 1000)]);
        let ana = person("ana", false, false);
        let at = |need: Need, now: u64| {
            check_about(need, &ana, "roles", &About::project("p1"), &lists, now).is_ok()
        };
        assert!(at(WW, 999));
        assert!(!at(WW, 1001));
        assert!(at(PR, 1001));
    }

    #[test]
    fn the_mesh_owner_owns_every_project_and_your_own_agent_is_yours() {
        let lists = Lists(vec![]);
        // The mesh's owner on another person's node: every project, but
        // not that node's own entries.
        let bryon = person("bryon", false, true);
        let p = About::project("p9");
        assert!(check_about(PA, &bryon, "roles", &p, &lists, 10).is_ok());
        assert!(check_about(AW, &bryon, "roles", &p, &lists, 10).is_ok());
        assert!(check_about(NW, &bryon, "roles", &p, &lists, 10).is_err());
        // That node's own person: their own agent, but no project writes
        // without a role.
        let ana = person("ana", true, false);
        let mine = About {
            projects: vec!["p9".into()],
            own_agent: true,
        };
        assert!(check_about(AW, &ana, "roles", &mine, &lists, 10).is_ok());
        assert!(check_about(AX, &ana, "roles", &mine, &lists, 10).is_ok());
        assert!(check_about(WW, &ana, "roles", &mine, &lists, 10).is_err());
        assert!(check_about(NW, &ana, "roles", &mine, &lists, 10).is_ok());
        // A one-person mesh: the owner, no lists, everything as before.
        let me = caller(true, None, true);
        for (_, _, need) in ROUTES {
            assert!(check_about(*need, &me, "full", &p, &lists, 10).is_ok());
        }
    }

    #[test]
    fn board_fields_need_their_own_capabilities() {
        assert_eq!(board_field_cap("memory"), Some(MemoryWrite));
        assert_eq!(board_field_cap("decisions"), Some(ProposalApprove));
        assert_eq!(board_field_cap("pins"), Some(FilesWrite));
        assert_eq!(board_field_cap("name"), Some(ProjectAdmin));
        assert_eq!(board_field_cap("deleted"), Some(ProjectAdmin));
        assert_eq!(board_field_cap("edited_by"), None);
        for f in crate::store::BOARD_FIELDS {
            let _ = board_field_cap(f);
        }
    }

    #[test]
    fn a_builder_cant_list_an_agent_as_someone_elses() {
        let e = |person: &str| serde_json::json!({ "id": "x@r@n9", "agent": "x@r@n9", "node": "n9", "person": person });
        // Ana, a builder, lists her own agent on her own node.
        assert!(agent_entry_allowed(&e("ana"), "ana", true, true, false));
        // Not as Bo's, nor as the owner's, nor on a node that isn't hers.
        assert!(!agent_entry_allowed(&e("bo"), "ana", true, true, false));
        assert!(!agent_entry_allowed(&e("owner"), "ana", true, true, false));
        assert!(!agent_entry_allowed(&e("ana"), "ana", false, true, false));
        // An observer can't add even her own; project.admin can add anyone's.
        assert!(!agent_entry_allowed(&e("ana"), "ana", true, false, false));
        assert!(agent_entry_allowed(&e("bo"), "ana", false, false, true));
    }

    #[test]
    fn capability_names_are_the_role_lists() {
        for c in [
            ProjectRead,
            ProjectAdmin,
            FilesWrite,
            MemoryWrite,
            WorkWrite,
            WorkRequest,
            ProposalApprove,
            AgentMessage,
            DeskRead,
            DeskControl,
            AgentRun,
            AgentJoin,
            ConsultAsk,
        ] {
            assert!(
                aspen_wire::identity::CAPABILITIES.contains(&c.name()),
                "{}",
                c.name()
            );
        }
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
            "agent_consult",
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
            "standards_list",
            "standards_get",
            "goal_met",
            "goal_decide",
            "standards_review",
            "source_repos",
            "source_search",
            "source_read",
            "source_log",
            "library_guide",
            "library_list",
            "library_open",
            "library_copy",
            "library_save",
            "library_note",
            "library_placeholder",
            "library_order",
        ] {
            assert!(tool_need(t).is_some(), "{t}");
        }
    }
}
