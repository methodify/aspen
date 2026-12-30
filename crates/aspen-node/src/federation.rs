//! Node↔node federation: authenticated links carrying sealed envelopes.
//!
//! Link lifecycle: plaintext `hello` (cert + fresh nonce) both ways → each
//! side proves key possession by returning the peer's nonce inside a sealed
//! envelope → link up → roster exchange → bus traffic. Everything after
//! hello is a `SealedEnvelope`: signed by the sender, encrypted to the
//! recipient, so the transport underneath (tailnet, LAN, later a relay) is
//! never trusted.
//!
//! Cross-node bus delivery is store-and-forward, at-least-once: rows stay
//! pending on the origin until the home node confirms insertion into ITS
//! store (`bus_ack`); duplicate forwards are absorbed by a uuid unique
//! index. The trail on the origin shows `federated:<node>`; the home node's
//! trail shows the local delivery lifecycle.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Context as _, Result};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use aspen_wire::identity::{NodeCert, NodeIdentity};
use aspen_wire::SealedEnvelope;

use crate::mesh::MeshConfig;
use crate::node::{NodeInner, TurnState};
use crate::store::StoredMessage;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteAgent {
    pub name: String,
    pub channel: String,
    pub live: bool,
    pub turn_state: Option<String>,
    /// Work summary + title, so a peer's fleet view is as rich as ours.
    #[serde(default)]
    pub summary: Option<Value>,
    #[serde(default)]
    pub title: Option<String>,
    /// Running-activity counts (ACTIVITY.md), live sessions only.
    #[serde(default)]
    pub activities: Option<Value>,
    /// Which runtime the session runs on (HARNESSES.md).
    #[serde(default)]
    pub harness: aspen_core::Harness,
    /// MCP servers by status (PROPOSALS-MCP.md), live sessions only.
    #[serde(default)]
    pub mcp: Option<Value>,
    /// What the process runs with (plugins.rs), and newer cached versions.
    #[serde(default)]
    pub plugins: Option<Value>,
    #[serde(default)]
    pub plugin_updates: Option<Value>,
    /// When it last worked (its transcript's mtime), epoch seconds.
    #[serde(default)]
    pub last_active: Option<f64>,
    /// Its role: the first line of its charter (PROPOSALS-2026-11-A §A-4).
    #[serde(default)]
    pub role: Option<String>,
    /// The effort the operator chose (A-10); None is the model's default.
    #[serde(default)]
    pub effort: Option<String>,
    /// The operator allowed it to ask side copies of other agents.
    #[serde(default)]
    pub consults: bool,
    /// It runs under an agent host (PROPOSALS-2026-12-A), so it keeps
    /// running when its node stops or loses the link.
    #[serde(default)]
    pub hosted: bool,
    /// Its model, mode and runtime version (setup.rs); None from a node
    /// that doesn't say.
    #[serde(default)]
    pub setup: Option<Value>,
}

pub struct MeshState {
    pub identity: NodeIdentity,
    /// This node's certificate in the primary mesh: `identity.cert` until
    /// a renewal replaces it (PROPOSALS-2026-12-I Part 2 §5.4).
    pub cert: std::sync::RwLock<Option<NodeCert>>,
    /// This node's certificates in its other meshes: `identity.certs`
    /// until a reload or a renewal with an organization's controller
    /// replaces them (proposals 2026-12-K).
    pub extra_certs: std::sync::RwLock<Vec<NodeCert>>,
    /// Peers whose certificate stopped standing (revoked or expired)
    /// while linked, with why: their links close at the next check.
    pub untrusted: Mutex<HashMap<String, String>>,
    /// node → the certificate its live link was admitted with (or a newer
    /// one its roster carried): what the trust sweep checks, even for a
    /// console, which is never on disk.
    pub link_certs: Mutex<HashMap<String, NodeCert>>,
    /// Interior-mutable so `aspen mesh peers-add` / `relay` take effect in
    /// the running daemon without a restart (see Node::reload_mesh).
    pub config: std::sync::RwLock<MeshConfig>,
    /// Additional meshes (MESHES.md): each with its own root, peers,
    /// relays and policy. Node names are unique across all of them.
    pub extra: std::sync::RwLock<Vec<MeshConfig>>,
    /// node → the mesh its live link was made in.
    pub link_mesh: Mutex<HashMap<String, String>>,
    /// Peers with a dialer task already running (idempotent ensure_dialers).
    pub dialing: Mutex<std::collections::HashSet<String>>,
    /// Relay URLs with a client task running (idempotent ensure_dialers).
    pub relay_running: Mutex<std::collections::HashSet<String>>,
    /// Connected relays: url → since (epoch), and the socket writer — for
    /// the mailbox (Store frames go to whichever relay is up).
    pub relay_up: Mutex<HashMap<String, (f64, mpsc::UnboundedSender<String>)>>,
    /// Bus rows handed to a relay mailbox: uuid → when. Re-handed after a
    /// while if still pending (the mailbox may have been full or lost).
    pub mailed: Mutex<HashMap<String, f64>>,
    /// workspace → what its organization's relay last said about starting
    /// it, and when (waking.rs).
    pub wakes: Mutex<HashMap<String, (std::time::Instant, String)>>,
    /// The roster ticker has been started.
    pub ticker_started: std::sync::atomic::AtomicBool,
    /// The mailbox re-hand ticker has been started.
    pub mail_ticker_started: std::sync::atomic::AtomicBool,
    /// Per-relay last error, for the console.
    pub relay_errors: Mutex<HashMap<String, (String, f64)>>,
    /// Live relay sessions: url → how to start/stop per-peer links over it
    /// and who the relay says is present. Lets a direct link supersede a
    /// relay link, and a lost direct link fall back to a relay.
    pub relay_sessions: Mutex<HashMap<String, RelaySession>>,
    /// Relay URLs learned from peers' advertisements (not configured; not
    /// persisted; the console shows them as discovered).
    pub discovered_relays: Mutex<HashMap<String, String>>,
    /// Relay URLs that turned out to be another name for a relay this node
    /// is already on: url → that relay's node, and this node's own relay
    /// addresses at the time (`relay_known`).
    pub relay_aliases: Mutex<HashMap<String, (String, Vec<String>)>>,
    /// node → how its live link was made: "direct" or "relay:<url>".
    pub link_kind: Mutex<HashMap<String, String>>,
    /// The node's measurements; set once the node has them (measure.rs).
    pub measure: std::sync::OnceLock<Arc<crate::measure::Recorder>>,
    /// node → how many times a link to it has come up. A call whose reply
    /// was lost because its link was replaced (a direct link superseding
    /// the relay one) shows as a change here.
    pub link_gen: Mutex<HashMap<String, u64>>,
    /// node → the agents its last roster had running under a host, kept
    /// when its link goes down: they keep running without a node (H-7).
    /// Cleared by the next roster from it.
    pub no_node: Mutex<HashMap<String, Vec<String>>>,
    /// This node is stopping and leaves these agents running under their
    /// hosts; every roster from now on says so (`kept`), so a peer lists
    /// them as running without a node (H-7).
    pub leaving_kept: Mutex<Vec<String>>,
    /// node name → sender of already-serialized wire frames.
    pub links: Mutex<HashMap<String, mpsc::UnboundedSender<String>>>,
    /// node name → last roster it sent us.
    pub remote: Mutex<HashMap<String, Vec<RemoteAgent>>>,
    /// Outstanding api_req calls we made, keyed by request id.
    pub pending_api: Mutex<HashMap<String, tokio::sync::oneshot::Sender<Value>>>,
    /// Calls a peer refused with "unknown remote op", until its link next
    /// comes up (Proposal 2026-12-L §3.3): an older node lacking a call is
    /// asked for it once per link, then the call fails at once. By call,
    /// not group: a node a release behind lacks the newest calls of a
    /// group it still answers.
    pub refused: Mutex<HashMap<String, std::collections::HashSet<String>>>,
    /// Event subscriptions WE serve to peers: sub id → forwarder task.
    pub served_subs: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    /// Event subscriptions we REQUESTED: sub id → (serving peer, consumer).
    pub remote_subs: Mutex<HashMap<String, (String, mpsc::UnboundedSender<Value>)>>,
    /// Epoch seconds when the (first) relay session came up; None when
    /// none is up. Kept for the status readout; relay_up has the detail.
    pub relay_connected_at: Mutex<Option<f64>>,
    /// Per-peer diagnostics for the console: why isn't X linked?
    pub health: Mutex<HashMap<String, PeerHealth>>,
    /// What we have learned about every URL we dial (peers' candidates,
    /// relays): consecutive failures, when we may try it again, when it
    /// last worked. Backoff lives here, so a dead candidate is tried less
    /// and less (to a cap) and a proven one is tried first.
    pub reach: Mutex<HashMap<String, UrlReach>>,
    /// Wakes the dialers that wait out a back-off.
    redial: tokio::sync::Notify,
    /// Renewals refused lately, by the key that asked (w-119c).
    refusals: Mutex<HashMap<Vec<u8>, Refusal>>,
}

/// What an op does to this node: the old mesh policy classes, now kept
/// in the authorization table (authz.rs).
pub use crate::authz::Capability;

/// Reachability memory for one dial URL.
#[derive(Debug, Clone, Default, Serialize)]
pub struct UrlReach {
    pub fails: u32,
    /// Epoch seconds before which this URL is not tried.
    pub until: f64,
    pub last_ok: Option<f64>,
    pub last_error: Option<String>,
}

/// A renewal this node refused.
struct Refusal {
    why: String,
    at: std::time::Instant,
    /// When the log last said so.
    said: std::time::Instant,
}

/// For how long a refused renewal gets the same answer again, without
/// asking the root: a machine from before w-119c asks every second.
const REFUSED_FOR: std::time::Duration = std::time::Duration::from_secs(30);
/// How often the log repeats that a machine is refused for the same reason.
const REFUSED_SAID: std::time::Duration = std::time::Duration::from_secs(3600);
/// The most refusals remembered.
const REFUSALS: usize = 256;

/// Connect timeout for any dial (peer or relay). A black-holed address
/// otherwise holds the dialer for the OS's own timeout (75s on macOS), and
/// every other candidate for that peer waits behind it.
pub const DIAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Backoff caps: a URL the operator configured is retried at least this
/// often; one we merely learned (advertised, discovered) may sleep longer.
pub const BACKOFF_CAP_CONFIGURED: f64 = 60.0;
pub const BACKOFF_CAP_LEARNED: f64 = 600.0;

/// One live relay session, as other parts of the node see it.
pub struct RelaySession {
    pub tx: mpsc::UnboundedSender<String>,
    pub peer_ins: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<String>>>>,
    pub present: std::collections::HashSet<String>,
    /// The node hosting this relay, when it said (embedded relays do).
    pub host: Option<String>,
}

/// What a node tells peers about how to reach it (rides the roster).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Advertised {
    /// Federation dial URLs peers may try directly.
    #[serde(default)]
    pub dial_urls: Vec<String>,
    /// "wsl-nat": every address here is WSL's NAT-internal one and no
    /// `aspen config advertise` URL is set — other machines cannot dial
    /// this node without a forwarded port or a relay (RELAY.md §9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Relay endpoints this node hosts that peers may rendezvous at.
    #[serde(default)]
    pub relay_urls: Vec<String>,
    /// Where a console may reach this node over https directly
    /// (docs/TLS.md): one URL per name the leaf covers.
    #[serde(default)]
    pub https_urls: Vec<String>,
}

/// What we know about a peer's link, for humans.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PeerHealth {
    pub last_error: Option<String>,
    pub last_error_at: Option<f64>,
    pub last_up: Option<f64>,
    pub last_down: Option<f64>,
    pub last_roster: Option<f64>,
    /// The peer's daemon version/sha, from its roster.
    pub version: Option<String>,
    pub sha: Option<String>,
    /// Fingerprint of the cert the peer presented (short hash of its key).
    pub fingerprint: Option<String>,
    /// Servicing, from the peer's roster: a newer release it knows of, its
    /// state (ready/draining/updating) with detail, policy mode, inventory
    /// (os/arch/claude version/started_at), and its last update outcome.
    pub update_available: Option<String>,
    pub service_state: Option<String>,
    pub service_detail: Option<String>,
    pub policy: Option<String>,
    pub inventory: Option<Value>,
    pub last_outcome: Option<Value>,
    /// The peer holds the mesh's root key (certify happens there).
    pub has_root: Option<bool>,
    /// The peer knows version 2 certificates (Part 2), from its roster:
    /// `aspen people add` waits until every node does.
    pub certs_v2: Option<bool>,
    /// The peer syncs project by project (Proposal J §4.3, `sync: 2`):
    /// a person gets a role only once every node does, since an older
    /// node serves any project file's blob to any peer that asks.
    pub sync2: Option<bool>,
    /// Where the peer says it can be reached (from its roster).
    pub advertised: Option<Advertised>,
    /// The groups of calls the peer answers, from its roster (Proposal
    /// 2026-12-L). `None`: a node from before the list, or no roster yet.
    pub serves: Option<Vec<String>>,
}

/// Every group of calls a node can answer (Proposal 2026-12-L §3.1). A
/// peer lists the ones it serves; a fan-out asks only peers that list its
/// group. The list routes; it grants nothing.
pub const GROUPS: &[&str] = &[
    "sessions", "agents", "mail", "repos", "projects", "blobs", "search", "plugins", "host",
    "trust", "runtimes", "join",
];

/// A peer's answer to a call its version doesn't have: from the dispatcher
/// before v0.68, from its authorization table since.
pub fn is_unknown_op(error: &str) -> bool {
    error.starts_with("unknown remote op") || error.starts_with("forbidden: unknown op")
}

/// The group a call between nodes belongs to. Every call the dispatcher
/// serves has one (a test checks), so no call can be added without one.
pub fn group_of(op: &str) -> Option<&'static str> {
    Some(match op {
        "fleet_activities"
        | "activities"
        | "history"
        | "replica_offsets"
        | "replica_append"
        | "project_replica_offsets"
        | "project_replica_append"
        | "project_transcripts"
        | "project_transcript"
        | "session_spec"
        | "session_export"
        | "session_pull"
        | "session_preview"
        | "node_sessions"
        | "export_read"
        | "export_delete" => "sessions",
        "message"
        | "interrupt"
        | "queue_list"
        | "queue"
        | "limit_continue"
        | "shutdown"
        | "revive"
        | "move_to"
        | "set_effort"
        | "keep_transcript"
        | "rename"
        | "branch_undo"
        | "branch"
        | "bookmarks"
        | "resume_bookmark"
        | "delete_bookmark"
        | "reload"
        | "processes"
        | "process_stop"
        | "mcp_list"
        | "recap"
        | "glance"
        | "consult"
        | "answers_get"
        | "answers_set"
        | "answers_stop"
        | "set_consults"
        | "set_side_tools"
        | "take"
        | "mcp_reconnect"
        | "mcp_toggle"
        | "mcp_auth"
        | "mcp_add"
        | "runtime"
        | "artifacts"
        | "http"
        | "workflow"
        | "subagent"
        | "changes"
        | "changes_diff"
        | "context"
        | "set_model"
        | "set_mode"
        | "title"
        | "charter"
        | "permission"
        | "transcript"
        | "spawn"
        | "librarian_start"
        | "template_spawn"
        | "session_preflight"
        | "node_preflight_target"
        | "session_moved"
        | "move_repo_plan"
        | "move_repo"
        | "agent_moved"
        | "agent_forget_plan"
        | "agent_forget"
        | "signin_status"
        | "signin_check"
        | "signin_start"
        | "signin_code"
        | "signin_cancel"
        | "signin_confirm" => "agents",
        "needs" | "operator_mail" | "mail_read" | "dm_pairs" | "dm_log" | "inbox_read"
        | "adoptions" | "adoption" => "mail",
        "node_repos"
        | "node_discover"
        | "node_repo_add"
        | "node_repo_skip"
        | "node_repo_rename"
        | "node_repo_forget"
        | "worktree_add"
        | "worktree_remove"
        | "repo_export_preflight"
        | "repo_export"
        | "repo_import_preflight"
        | "repo_import"
        | "bundle_read"
        | "bundle_done"
        | "file_stat"
        | "file_list"
        | "file_find"
        | "served_root"
        | "file_recent"
        | "file_read"
        | "fs_list"
        | "fs_mkdir"
        | "upload_chunk"
        | "upload_size"
        | "upload_done"
        | "transfer_start"
        | "transfer_get"
        | "transfer_install"
        | "repo_look" => "repos",
        "boards"
        | "project_files"
        | "project_work"
        | "project_links"
        | "project_link_add"
        | "project_link_update"
        | "project_link_remove"
        | "project_link_act"
        | "project_pull"
        | "desk_pull"
        | "project_activity"
        | "project_goal"
        | "project_answers"
        | "project_ask"
        | "project_code"
        | "project_code_read"
        | "project_code_read_for"
        | "collections"
        | "collection_read"
        | "code_look"
        | "code_allow"
        | "code_stop"
        | "code_reads"
        | "memory_files"
        | "memory_conflicts"
        | "memory_resolve" => "projects",
        "project_blob" => "blobs",
        // Joining a project to an organization (joinrun.rs). A node that
        // lists the group knows a join's entry too.
        "join_has" => "join",
        "search" => "search",
        "templates"
        | "skills"
        | "harness_defaults"
        | "plugin_registry"
        | "plugins_status"
        | "plugins_sync"
        | "plugins_registry_view"
        | "plugins_effective" => "plugins",
        "usage" | "measurements" | "node_update" | "node_update_cancel" | "node_update_check"
        | "node_update_status" | "node_update_policy" | "node_autostart" | "node_autostart_set"
        | "node_settings" | "node_settings_set" | "node_logs" | "node_evacuate" | "speech"
        | "speech_say" | "speech_drop" => "host",
        "node_backup"
        | "node_backup_set"
        | "node_backup_now"
        | "node_backup_work"
        | "node_backup_open"
        | "node_backup_plan"
        | "node_backup_restore"
        | "node_backup_close"
        | "node_backup_keep" => "host",
        "notices" | "console_token" | "tls_csr" | "link_add" | "link_del" | "cert_renew"
        | "trust_seen" => "trust",
        // Runtime versions and updates (runtimes.rs, v0.75.0).
        "runtime_status" | "runtime_check" | "runtime_update" | "runtime_again"
        | "runtime_dismiss" => "runtimes",
        // Machine notices (machine_notes.rs): for a node that runs agents.
        "machine_notices" | "machine_notice_post" | "machine_notice_retract" => "agents",
        _ => return None,
    })
}

/// The groups this node answers, for its roster. A project home (a
/// `service` certificate) runs no agents and keeps no repos for work.
pub fn my_serves(inner: &NodeInner) -> Vec<&'static str> {
    let service = inner
        .mesh()
        .and_then(|m| m.my_cert())
        .is_some_and(|c| c.kind() == "service");
    let search = crate::index::get(inner).is_some();
    GROUPS
        .iter()
        .copied()
        .filter(|g| match *g {
            "agents" | "mail" | "repos" | "plugins" | "runtimes" => !service,
            "search" => search,
            _ => true,
        })
        .collect()
}

/// Federation frame protocol. Bump only when a frame format changes
/// incompatibly; a peer on a different number is refused at hello with a
/// health error that says so (docs/SERVICING.md §9).
pub const PROTOCOL: u32 = 1;

/// The daemon's own version stamp, set by the binary at startup (the node
/// crate can't see the bin crate's version).
pub static VERSION: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();

/// Short, human fingerprint of a public key: first 8 hex of its sha256.
pub fn fingerprint(key: &[u8]) -> String {
    use sha2::Digest as _;
    let h = sha2::Sha256::digest(key);
    h.iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}

/// Whose machine a peer is, going by its certificate and this node's own in
/// the same mesh: `service` (an organization's own, with no person), `you`
/// (this node's person), or `other`. None when either says nothing of people.
fn whose(
    peer: Option<&aspen_wire::identity::CertBody>,
    mine: Option<&aspen_wire::identity::CertBody>,
) -> Option<&'static str> {
    let (peer, mine) = (peer?, mine?);
    if peer.kind == "service" {
        return Some("service");
    }
    let them = peer.person.as_ref()?;
    Some(match &mine.person {
        Some(me) if me.id == them.id => "you",
        _ => "other",
    })
}

impl MeshState {
    /// Whether `url` is another name for a relay this node is on, so there's
    /// nothing to dial. For its own relay, that holds until the node's relay
    /// addresses (`mine`) change; for another's, while a session to it
    /// stays up.
    pub fn relay_known(&self, url: &str, mine: &[String]) -> bool {
        let alias = self.relay_aliases.lock().unwrap().get(url).cloned();
        let Some((host, then)) = alias else {
            return false;
        };
        if host == self.identity.node {
            return then == mine;
        }
        let sessions = self.relay_sessions.lock().unwrap();
        sessions
            .iter()
            .any(|(u, s)| u != url && s.host.as_ref() == Some(&host))
    }

    pub fn note_relay(&self, url: &str, err: Option<String>) {
        let mut e = self.relay_errors.lock().unwrap();
        match err {
            Some(msg) => {
                e.insert(url.to_owned(), (msg, crate::store::now_epoch()));
            }
            None => {
                e.remove(url);
            }
        }
    }

    pub fn note(&self, peer: &str, f: impl FnOnce(&mut PeerHealth)) {
        let mut h = self.health.lock().unwrap();
        f(h.entry(peer.to_owned()).or_default());
    }

    /// A dial to `url` succeeded: clear its backoff, remember it as proven.
    pub fn url_ok(&self, url: &str) {
        let mut r = self.reach.lock().unwrap();
        let e = r.entry(url.to_owned()).or_default();
        e.fails = 0;
        e.until = 0.0;
        e.last_ok = Some(crate::store::now_epoch());
        e.last_error = None;
    }

    /// Forget every dial's failures: this node has a new certificate, which
    /// is what most peers that refused it were missing.
    pub fn reach_clear(&self) {
        self.reach.lock().unwrap().clear();
        self.redial.notify_waiters();
    }

    /// When a dial to `url` last ended in a link.
    fn last_ok(&self, url: &str) -> Option<f64> {
        self.reach.lock().unwrap().get(url).and_then(|r| r.last_ok)
    }

    /// The answer a renewal by `key` got within [`REFUSED_FOR`], if it was
    /// refused.
    fn refused_lately(&self, key: &[u8]) -> Option<String> {
        self.refusals
            .lock()
            .unwrap()
            .get(key)
            .filter(|r| r.at.elapsed() < REFUSED_FOR)
            .map(|r| r.why.clone())
    }

    /// Remember a refused renewal. True when the log should say so: the
    /// first time, for a new reason, and once an hour.
    fn note_refusal(&self, key: &[u8], why: &str) -> bool {
        let now = std::time::Instant::now();
        let mut m = self.refusals.lock().unwrap();
        if let Some(r) = m.get_mut(key) {
            let say = r.why != why || r.said.elapsed() >= REFUSED_SAID;
            r.at = now;
            r.why = why.to_owned();
            if say {
                r.said = now;
            }
            return say;
        }
        if m.len() >= REFUSALS {
            m.retain(|_, r| r.at.elapsed() < REFUSED_FOR);
            if m.len() >= REFUSALS {
                m.clear();
            }
        }
        m.insert(
            key.to_vec(),
            Refusal {
                why: why.to_owned(),
                at: now,
                said: now,
            },
        );
        true
    }

    /// Forget what we know about `url` (a fresh signal makes it worth a
    /// try at once).
    pub fn url_reset(&self, url: &str) {
        self.reach.lock().unwrap().remove(url);
    }

    /// A relay link to `peer` over `relay_url` is a dial like any other:
    /// this is its key in the reach memory (R-1: a peer that is present
    /// on a relay but never answers a hello — a laptop asleep behind a
    /// stale registration — used to be redialed every 27 s for ever).
    pub fn relay_link_key(relay_url: &str, peer: &str) -> String {
        format!("relay-link:{relay_url}#{peer}")
    }

    /// May a relay link to `peer` over `relay_url` be started now: not
    /// backing off, and no better relay (by configured order, P-3) has the
    /// peer present right now.
    pub fn relay_link_allowed(&self, relay_url: &str, peer: &str) -> bool {
        if self
            .order_urls(&[Self::relay_link_key(relay_url, peer)])
            .is_empty()
        {
            return false;
        }
        match self.preferred_relay_for(peer) {
            Some(best) => best == relay_url,
            None => true,
        }
    }

    /// Every relay this node sits on, best first: the configured list in
    /// its order (`aspen mesh relay <url> --first` puts one ahead), then
    /// the discovered ones.
    pub fn relays_ordered(&self) -> Vec<String> {
        let mut v = self.relay_urls();
        let disc: Vec<String> = self
            .discovered_relays
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        for d in disc {
            if !v.contains(&d) {
                v.push(d);
            }
        }
        v
    }

    /// The best connected relay where `peer` is present right now, by the
    /// order above; relays not in the list come last, in map order.
    pub fn preferred_relay_for(&self, peer: &str) -> Option<String> {
        // Never block here: a caller that already holds the sessions lock
        // would deadlock the relay task and, behind it, the whole API. If
        // the lock is busy, answer "no preference" and let the caller go.
        let Ok(sessions) = self.relay_sessions.try_lock() else {
            return None;
        };
        let mut present: Vec<String> = sessions
            .iter()
            .filter(|(_, s)| s.present.contains(peer))
            .map(|(u, _)| u.clone())
            .collect();
        if present.is_empty() {
            return None;
        }
        let order = self.relays_ordered();
        present.sort_by_key(|u| order.iter().position(|o| o == u).unwrap_or(usize::MAX));
        present.into_iter().next()
    }

    /// The first connected relay by preference order (mail goes there).
    pub fn preferred_relay_up(&self) -> Option<String> {
        let up = self.relay_up.lock().unwrap();
        let order = self.relays_ordered();
        let mut v: Vec<String> = up.keys().cloned().collect();
        v.sort_by_key(|u| order.iter().position(|o| o == u).unwrap_or(usize::MAX));
        v.into_iter().next()
    }

    /// The connected relays that can start the stopped workspace `peer`:
    /// the ones its organization configured. Empty when `peer` isn't a
    /// workspace, or no such relay is up.
    pub fn wake_relays(&self, peer: &str) -> Vec<String> {
        let workspace = self
            .peer_cert(peer)
            .is_some_and(|c| c.kind() == "workspace");
        let Some(org) = self.mesh_of_peer(peer).filter(|_| workspace) else {
            return vec![];
        };
        let urls: Vec<String> = self
            .configs()
            .into_iter()
            .filter(|c| c.mesh == org && c.controller.is_some())
            .flat_map(|c| c.relay_urls())
            .collect();
        let up = self.relay_up.lock().unwrap();
        urls.into_iter().filter(|u| up.contains_key(u)).collect()
    }

    /// A dial to `url` failed: back off exponentially (5s doubling) up to
    /// `cap` seconds. Returns the consecutive-failure count, so the caller
    /// can log the first loudly and the rest quietly.
    pub fn url_failed(&self, url: &str, err: &str, cap: f64) -> u32 {
        let mut r = self.reach.lock().unwrap();
        let e = r.entry(url.to_owned()).or_default();
        e.fails = e.fails.saturating_add(1);
        let wait = (5.0 * 2f64.powi(e.fails.saturating_sub(1).min(20) as i32)).min(cap);
        e.until = crate::store::now_epoch() + wait;
        e.last_error = Some(err.to_owned());
        e.fails
    }

    /// The candidates we may try right now, best first: the one that last
    /// worked, then the never-failed, then the rest by fewest failures.
    /// A URL inside its backoff window is left out.
    pub fn order_urls(&self, cands: &[String]) -> Vec<String> {
        let now = crate::store::now_epoch();
        let r = self.reach.lock().unwrap();
        let mut v: Vec<(String, f64, u32)> = cands
            .iter()
            .filter_map(|u| {
                let e = r.get(u).cloned().unwrap_or_default();
                (e.until <= now).then(|| (u.clone(), e.last_ok.unwrap_or(0.0), e.fails))
            })
            .collect();
        v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then(a.2.cmp(&b.2)));
        v.into_iter().map(|t| t.0).collect()
    }

    /// Any of `cands` never tried at all? Those are worth a probe at once,
    /// even while a relay link carries the peer.
    pub fn has_untried(&self, cands: &[String]) -> bool {
        let r = self.reach.lock().unwrap();
        cands.iter().any(|u| !r.contains_key(u))
    }

    /// Seconds until the soonest of `cands` leaves its backoff window
    /// (0 when one is available now; 5 when none are known).
    pub fn next_try_in(&self, cands: &[String]) -> f64 {
        let now = crate::store::now_epoch();
        let r = self.reach.lock().unwrap();
        cands
            .iter()
            .map(|u| r.get(u).map(|e| (e.until - now).max(0.0)).unwrap_or(0.0))
            .fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.min(x))))
            .unwrap_or(5.0)
    }

    /// Reach memory for a set of URLs, for the console.
    pub fn reach_of(&self, cands: &[String]) -> Vec<Value> {
        let now = crate::store::now_epoch();
        let r = self.reach.lock().unwrap();
        cands
            .iter()
            .map(|u| {
                let e = r.get(u).cloned().unwrap_or_default();
                json!({
                    "url": u,
                    "fails": e.fails,
                    "retry_in_secs": (e.until - now).max(0.0).round(),
                    "last_ok": e.last_ok,
                    "last_error": e.last_error,
                })
            })
            .collect()
    }
}

impl MeshState {
    pub fn new(identity: NodeIdentity, config: MeshConfig) -> Self {
        Self {
            cert: std::sync::RwLock::new(identity.cert.clone()),
            extra_certs: std::sync::RwLock::new(identity.certs.clone()),
            untrusted: Mutex::new(HashMap::new()),
            link_certs: Mutex::new(HashMap::new()),
            identity,
            config: std::sync::RwLock::new(config),
            extra: std::sync::RwLock::new(Vec::new()),
            link_mesh: Mutex::new(HashMap::new()),
            dialing: Mutex::new(std::collections::HashSet::new()),
            relay_running: Mutex::new(std::collections::HashSet::new()),
            relay_up: Mutex::new(HashMap::new()),
            mailed: Mutex::new(HashMap::new()),
            wakes: Mutex::new(HashMap::new()),
            ticker_started: std::sync::atomic::AtomicBool::new(false),
            mail_ticker_started: std::sync::atomic::AtomicBool::new(false),
            relay_errors: Mutex::new(HashMap::new()),
            relay_sessions: Mutex::new(HashMap::new()),
            discovered_relays: Mutex::new(HashMap::new()),
            relay_aliases: Mutex::new(HashMap::new()),
            link_kind: Mutex::new(HashMap::new()),
            measure: std::sync::OnceLock::new(),
            link_gen: Mutex::new(HashMap::new()),
            no_node: Mutex::new(HashMap::new()),
            leaving_kept: Mutex::new(Vec::new()),
            links: Mutex::new(HashMap::new()),
            remote: Mutex::new(HashMap::new()),
            pending_api: Mutex::new(HashMap::new()),
            refused: Mutex::new(HashMap::new()),
            served_subs: Mutex::new(HashMap::new()),
            remote_subs: Mutex::new(HashMap::new()),
            relay_connected_at: Mutex::new(None),
            health: Mutex::new(HashMap::new()),
            reach: Mutex::new(HashMap::new()),
            redial: tokio::sync::Notify::new(),
            refusals: Mutex::new(HashMap::new()),
        }
    }

    /// Remote API call over the federation link, correlated by id.
    pub async fn api_call(
        &self,
        node: &str,
        op: &str,
        agent: &str,
        body: Value,
        timeout: std::time::Duration,
    ) -> Result<Value> {
        // A node forwards only its owner's requests (§5.2, Proxying).
        crate::caller::may_forward().map_err(|e| anyhow!("forbidden: {e}"))?;
        // A peer known not to answer this group fails at once, not after
        // the timeout (Proposal 2026-12-L §3.4).
        if let Some(g) = group_of(op) {
            if !self.serves(node, g) {
                return Err(anyhow!("{node} doesn't answer {g}"));
            }
        }
        if self
            .refused
            .lock()
            .unwrap()
            .get(node)
            .is_some_and(|r| r.contains(op))
        {
            return Err(anyhow!(
                "unknown remote op {op:?} (asked before; {node} runs an older version)"
            ));
        }
        let started = std::time::Instant::now();
        let via = self.via(node);
        let failed = |why: &str| {
            if let Some(m) = self.measure.get() {
                m.count(&crate::measure::CALL_FAILED, &[op, why]);
            }
        };
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.pending_api.lock().unwrap().insert(id.clone(), tx);
        let sent = self.send_to(
            node,
            &json!({ "t": "api_req", "id": id, "op": op, "agent": agent, "body": body }),
        );
        if let Err(e) = sent {
            self.pending_api.lock().unwrap().remove(&id);
            failed("not_linked");
            return Err(e);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(v)) => {
                if let Some(m) = self.measure.get() {
                    m.time(&crate::measure::CALL_TIME, &[op, via], started.elapsed());
                }
                if v.get("ok").and_then(|b| b.as_bool()) == Some(true) {
                    Ok(v.get("body").cloned().unwrap_or(Value::Null))
                } else {
                    let e = v
                        .get("error")
                        .and_then(|e| e.as_str())
                        .unwrap_or("remote error");
                    let older = is_unknown_op(e);
                    failed(if older {
                        "older_version"
                    } else if e.starts_with("forbidden") {
                        "forbidden"
                    } else {
                        "error"
                    });
                    if older {
                        self.refused
                            .lock()
                            .unwrap()
                            .entry(node.to_owned())
                            .or_default()
                            .insert(op.to_owned());
                    }
                    Err(anyhow!("{e}"))
                }
            }
            Ok(Err(_)) => {
                failed("dropped");
                Err(anyhow!("link to {node:?} dropped mid-call"))
            }
            Err(_) => {
                failed("timeout");
                self.pending_api.lock().unwrap().remove(&id);
                Err(anyhow!("remote call to {node:?} timed out"))
            }
        }
    }
}

impl MeshState {
    /// Every peer across every mesh (names are unique across them).
    pub fn peers(&self) -> Vec<crate::mesh::PeerConfig> {
        let mut v = self.config.read().unwrap().peers.clone();
        for m in self.extra.read().unwrap().iter() {
            v.extend(m.peers.iter().cloned());
        }
        v
    }
    /// Whether `peer` answers the calls of `group` (Proposal 2026-12-L
    /// §3.3): a console answers nothing; a peer that sent its list answers
    /// what it lists; one that sent none (older, or no roster yet) is
    /// asked for everything, as before, and a call it refuses fails at
    /// once after (see `refused`).
    pub fn serves(&self, peer: &str, group: &str) -> bool {
        if self.is_console(peer) {
            return false;
        }
        match self
            .health
            .lock()
            .unwrap()
            .get(peer)
            .and_then(|h| h.serves.clone())
        {
            Some(list) => list.iter().any(|g| g == group),
            None => true,
        }
    }

    /// Whether `peer` listed `group` itself. Unlike [`Self::serves`], a peer
    /// that sent no list doesn't count.
    pub fn lists(&self, peer: &str, group: &str) -> bool {
        self.health
            .lock()
            .unwrap()
            .get(peer)
            .and_then(|h| h.serves.as_ref())
            .is_some_and(|l| l.iter().any(|g| g == group))
    }

    /// Whether `peer` said that it doesn't know `op`: its version is older.
    pub fn is_older_than(&self, peer: &str, op: &str) -> bool {
        let r = self.refused.lock().unwrap();
        r.get(peer).is_some_and(|ops| ops.contains(op))
    }

    /// The peers to ask in a fan-out for `group`: every known peer that
    /// answers it, linked or not (the caller checks the link).
    pub fn peers_serving(&self, group: &str) -> Vec<crate::mesh::PeerConfig> {
        let all = self.peers();
        all.into_iter()
            .filter(|p| self.serves(&p.cert.node, group))
            .collect()
    }
    /// Every mesh config, the primary first.
    pub fn configs(&self) -> Vec<MeshConfig> {
        let mut v = vec![self.config.read().unwrap().clone()];
        v.extend(self.extra.read().unwrap().iter().cloned());
        v
    }
    pub fn mesh_names(&self) -> Vec<String> {
        self.configs().into_iter().map(|c| c.mesh).collect()
    }
    pub fn is_multi(&self) -> bool {
        !self.extra.read().unwrap().is_empty()
    }
    /// The mesh a peer is configured in, else the mesh its link was made
    /// in (a peer met through a relay before any config listed it).
    pub fn mesh_of_peer(&self, node: &str) -> Option<String> {
        for c in self.configs() {
            if c.peers.iter().any(|p| p.cert.node == node) {
                return Some(c.mesh);
            }
        }
        self.link_mesh.lock().unwrap().get(node).cloned()
    }
    pub fn root_for(&self, mesh: &str) -> Option<Vec<u8>> {
        self.configs()
            .into_iter()
            .find(|c| c.mesh == mesh)
            .map(|c| c.root_public)
    }
    /// "full" | "observe" for a mesh (MESHES.md §capabilities).
    pub fn policy_of(&self, mesh: &str) -> String {
        let primary = self.config.read().unwrap().mesh.clone();
        self.configs()
            .into_iter()
            .find(|c| c.mesh == mesh)
            .map(|c| c.policy_or(if c.mesh == primary { "full" } else { "observe" }))
            .unwrap_or_else(|| "observe".into())
    }
    /// The mesh a relay URL belongs to: the config listing it, else the
    /// mesh of the peer that advertised it, else the primary.
    pub fn relay_mesh(&self, url: &str) -> String {
        for c in self.configs() {
            if c.relay_urls().iter().any(|u| u == url) {
                return c.mesh;
            }
        }
        if let Some(from) = self.discovered_relays.lock().unwrap().get(url).cloned() {
            if let Some(m) = self.mesh_of_peer(&from) {
                return m;
            }
        }
        self.mesh_name()
    }
    /// What a peer may do here: every capability for a "full" mesh; reads
    /// only for "observe" (MESHES.md §4). A console peer gets what its mesh
    /// grants, like any member: a name starting `console-` is not itself a
    /// credential (another mesh's root could certify a node so named).
    /// Whether `peer` belongs to this node's owner. Until certificates
    /// name people (PROPOSALS-2026-12-I Part 2 T4), the primary mesh is
    /// the owner's machines and any other mesh is someone else's.
    pub fn same_owner(&self, peer: &str) -> bool {
        let primary = self.mesh_name();
        // A version 2 certificate names its person and the mesh's owner,
        // both signed by the root (Part 2 §5.4): the peer is this node's
        // owner's when it names the same person as this node's own
        // certificate, else (this node not yet re-certified) when it names
        // the mesh's owner. A version 1 certificate is the owner's when it
        // is from the primary mesh.
        if let Some(b) = self.peer_cert(peer).and_then(|c| c.body()) {
            let mine = self.my_person().map(|p| p.id).or_else(|| b.owner.clone());
            return b.org == primary
                && mine.is_some()
                && b.person.as_ref().map(|p| &p.id) == mine.as_ref();
        }
        self.mesh_of_peer(peer).unwrap_or_else(|| primary.clone()) == primary
    }

    /// Whose machine a peer is, for the console: see [`whose`]. No lock on
    /// `links` or `health`, which `/api/mesh` holds when it asks.
    pub fn whose(&self, peer: &NodeCert) -> Option<&'static str> {
        whose(
            peer.body().as_ref(),
            self.cert_for(&peer.mesh).and_then(|c| c.body()).as_ref(),
        )
    }

    /// Whether `peer` speaks for the mesh's owner, who is owner of every
    /// project (§5.3). A version 1 peer of the primary mesh does, as
    /// before people.
    pub fn mesh_owner_peer(&self, peer: &str) -> bool {
        if let Some(b) = self.peer_cert(peer).and_then(|c| c.body()) {
            return b.org == self.mesh_name()
                && b.owner.is_some()
                && b.person.as_ref().map(|p| &p.id) == b.owner.as_ref();
        }
        self.mesh_of_peer(peer).unwrap_or_else(|| self.mesh_name()) == self.mesh_name()
    }

    /// Whether `peer` is a machine of the person who owns `mesh`, going by
    /// its certificate in that mesh. Any of this node's meshes can be the
    /// primary one, and a peer of another mesh is nobody here. A version 1
    /// certificate names nobody, and speaks for its own mesh.
    pub fn owner_peer_in(&self, peer: &str, mesh: &str) -> bool {
        match self.peer_cert_in(peer, mesh) {
            None => self.only_linked_in(peer, mesh),
            Some(c) => match c.body() {
                None => true,
                Some(b) => {
                    b.kind != "service"
                        && b.owner.is_some()
                        && b.person.as_ref().map(|p| &p.id) == b.owner.as_ref()
                }
            },
        }
    }

    /// A peer's certificate in one of this node's meshes.
    pub fn peer_cert_in(&self, peer: &str, mesh: &str) -> Option<NodeCert> {
        let find = |c: &MeshConfig| {
            let p = c.peers.iter().find(|p| p.cert.node == peer)?;
            Some(p.cert.clone())
        };
        {
            let c = self.config.read().unwrap();
            if c.mesh == mesh {
                return find(&c);
            }
        }
        let extra = self.extra.read().unwrap();
        extra.iter().find(|c| c.mesh == mesh).and_then(find)
    }

    /// Whether a peer with no certificate on file in any mesh is linked in
    /// `mesh`: it counts as a version 1 peer there.
    pub fn only_linked_in(&self, peer: &str, mesh: &str) -> bool {
        self.peer_cert(peer).is_none() && self.mesh_of_peer(peer).as_deref() == Some(mesh)
    }

    /// The person a peer's certificate names (version 2 only).
    pub fn person_of(&self, peer: &str) -> Option<aspen_wire::identity::Person> {
        self.peer_cert(peer)
            .and_then(|c| c.body())
            .and_then(|b| b.person)
    }

    /// The serial of a peer's certificate (version 2 only).
    pub fn serial_of(&self, peer: &str) -> Option<String> {
        self.peer_cert(peer)
            .and_then(|c| c.body())
            .map(|b| b.serial)
    }

    /// Whether a peer is a console: its certificate's kind, which replaces
    /// the `console-` name prefix (§5.4); a version 1 certificate still
    /// goes by the name.
    pub fn is_console(&self, peer: &str) -> bool {
        match self.peer_cert(peer) {
            Some(c) => c.kind() == "console",
            None => peer.starts_with("console-"),
        }
    }

    /// Whether `peer` is the console of an administrator of the
    /// organization this machine belongs to (w-19a1): its certificate has
    /// the mark, and this node's own certificate in that organization is
    /// `service`. A machine that is also in a mesh as someone's node, or
    /// as a workspace, isn't only the organization's, so nobody is.
    pub fn admin_console(&self, peer: &str) -> bool {
        let Some(org) = self
            .peer_cert(peer)
            .filter(|c| {
                self.root_for(&c.mesh)
                    .is_some_and(|root| c.admin_console(&root))
            })
            .map(|c| c.mesh)
        else {
            return false;
        };
        let mine = self.mesh_names();
        mine.contains(&org)
            && mine
                .iter()
                .all(|m| self.cert_for(m).is_some_and(|c| c.kind() == "service"))
    }

    /// This node's own certificate in the primary mesh.
    pub fn my_cert(&self) -> Option<NodeCert> {
        self.cert.read().unwrap().clone()
    }

    /// This node's own certificate in one mesh, the primary or another.
    pub fn cert_for(&self, mesh: &str) -> Option<NodeCert> {
        if let Some(c) = self.my_cert().filter(|c| c.mesh == mesh) {
            return Some(c);
        }
        self.extra_certs
            .read()
            .unwrap()
            .iter()
            .find(|c| c.mesh == mesh)
            .cloned()
    }

    /// Take a certificate an organization's controller renewed (already
    /// written to disk by `grove::install`): the live certificate, and the
    /// membership's issuers, relays, and controller from its file.
    pub fn take_renewed(&self, cert: &NodeCert, files: &crate::mesh::MeshFiles) {
        if self.mesh_name() == cert.mesh {
            *self.cert.write().unwrap() = Some(cert.clone());
            if let Ok(Some(disk)) = files.load_mesh() {
                let mut cfg = self.config.write().unwrap();
                cfg.issuers = disk.issuers;
                cfg.controller = disk.controller;
                if let Some(n) = &disk.revocations {
                    let _ = cfg.take_notice(n);
                }
                for r in disk.roles.values() {
                    let _ = cfg.take_roles(r);
                }
                for r in &disk.relays {
                    cfg.add_relay(r);
                }
            }
        } else {
            {
                let mut v = self.extra_certs.write().unwrap();
                v.retain(|c| c.mesh != cert.mesh);
                v.push(cert.clone());
            }
            if let Ok(extra) = files.load_extra_meshes() {
                *self.extra.write().unwrap() = extra;
            }
        }
    }

    /// Why this node doesn't dial `relay_url` now: the organization whose
    /// relay it is said this machine is out (`Controller.stopped`).
    pub fn relay_halted(&self, relay_url: &str) -> Option<String> {
        let org = self.relay_mesh(relay_url);
        self.configs()
            .into_iter()
            .find(|c| c.mesh == org && c.relay_urls().iter().any(|u| u == relay_url))
            .and_then(|c| c.controller)
            .and_then(|c| c.stopped)
    }

    /// Record a controller's answer on a membership in the live state.
    pub fn set_controller(&self, mesh: &str, ctl: crate::grove::Controller) {
        if self.mesh_name() == mesh {
            self.config.write().unwrap().controller = Some(ctl);
        } else if let Some(m) = self
            .extra
            .write()
            .unwrap()
            .iter_mut()
            .find(|m| m.mesh == mesh)
        {
            m.controller = Some(ctl);
        }
    }

    /// The person this node's own certificate names (version 2 only).
    pub fn my_person(&self) -> Option<aspen_wire::identity::Person> {
        self.my_cert().and_then(|c| c.body()).and_then(|b| b.person)
    }

    /// The mesh's owner, as this node's own certificate names them
    /// (version 2 only).
    pub fn owner_id(&self) -> Option<String> {
        self.my_cert().and_then(|c| c.body()).and_then(|b| b.owner)
    }

    /// Whether `person` is the mesh's owner. With no version 2
    /// certificate here, nobody is named, so this is false.
    pub fn is_mesh_owner(&self, person: &str) -> bool {
        self.owner_id().is_some_and(|o| o == person)
    }

    /// A project's role list: from the primary mesh, else the first other
    /// mesh that holds one. A list names its mesh (`org`), and a mesh
    /// config takes only its own (Proposal J §4.1).
    pub fn role_list(&self, project: &str) -> Option<aspen_wire::identity::RoleList> {
        self.config.read().unwrap().role_list(project).or_else(|| {
            self.extra
                .read()
                .unwrap()
                .iter()
                .find_map(|c| c.role_list(project))
        })
    }

    /// Every role list, every mesh's.
    pub fn role_lists(&self) -> Vec<aspen_wire::identity::RoleList> {
        let mut v: Vec<_> = {
            let c = self.config.read().unwrap();
            c.roles.keys().filter_map(|p| c.role_list(p)).collect()
        };
        for c in self.extra.read().unwrap().iter() {
            v.extend(c.roles.keys().filter_map(|p| c.role_list(p)));
        }
        v
    }

    /// The signed role lists of mesh `name`, for a roster to that mesh.
    pub fn signed_roles_of(&self, name: &str) -> Vec<aspen_wire::identity::Signed> {
        if name == self.mesh_name() {
            return self
                .config
                .read()
                .unwrap()
                .roles
                .values()
                .cloned()
                .collect();
        }
        self.extra
            .read()
            .unwrap()
            .iter()
            .find(|c| c.mesh == name)
            .map(|c| c.roles.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Whether a certificate may link here now, by its mesh's rules.
    pub fn admits(&self, cert: &NodeCert) -> Result<()> {
        let cfg = self
            .configs()
            .into_iter()
            .find(|c| c.mesh == cert.mesh)
            .ok_or_else(|| anyhow!("not a member of mesh {}", cert.mesh))?;
        cfg.admits(cert)
    }

    pub fn allows(&self, peer: &str, cap: Capability) -> bool {
        let mesh = self.mesh_of_peer(peer).unwrap_or_else(|| self.mesh_name());
        match self.policy_of(&mesh).as_str() {
            // `roles` checks each project's role list (Part 2 T5); until
            // then it is `full`, which is right while one person owns the
            // mesh.
            "full" | "roles" => true,
            _ => matches!(cap, Capability::Observe),
        }
    }
    /// First configured relay (status readouts); `relay_urls` has them all.
    pub fn relay_url(&self) -> Option<String> {
        self.relay_urls().into_iter().next()
    }
    pub fn relay_urls(&self) -> Vec<String> {
        let mut v = self.config.read().unwrap().relay_urls();
        for m in self.extra.read().unwrap().iter() {
            for u in m.relay_urls() {
                if !v.contains(&u) {
                    v.push(u);
                }
            }
        }
        v
    }
    pub fn mesh_name(&self) -> String {
        self.config.read().unwrap().mesh.clone()
    }
    pub fn root_public(&self) -> Vec<u8> {
        self.config.read().unwrap().root_public.clone()
    }

    /// The TLS CA of a mesh, as held in memory.
    pub fn tls_ca_of(&self, mesh: &str) -> Option<aspen_wire::identity::TlsCa> {
        let c = self.config.read().unwrap();
        if c.mesh == mesh {
            return c.tls_ca.clone();
        }
        drop(c);
        self.extra
            .read()
            .unwrap()
            .iter()
            .find(|m| m.mesh == mesh)
            .and_then(|m| m.tls_ca.clone())
    }

    /// Record a mesh's TLS CA in memory (verified by the caller against
    /// that mesh's root; MeshFiles::set_tls_ca persists it).
    pub fn set_tls_ca(&self, ca: &aspen_wire::identity::TlsCa) {
        let mut c = self.config.write().unwrap();
        if c.mesh == ca.mesh {
            c.tls_ca = Some(ca.clone());
            return;
        }
        drop(c);
        for m in self.extra.write().unwrap().iter_mut() {
            if m.mesh == ca.mesh {
                m.tls_ca = Some(ca.clone());
            }
        }
    }

    pub fn link_up(&self, node: &str) -> bool {
        self.links.lock().unwrap().contains_key(node)
    }

    /// Every peer with a link up right now.
    pub fn up_peers(&self) -> Vec<String> {
        self.links.lock().unwrap().keys().cloned().collect()
    }

    /// Every node with a link up right now, by name. A console attached
    /// through a relay is a link too, but not a node: nothing to update,
    /// check, or set there.
    pub fn up_nodes(&self) -> Vec<String> {
        // The names first: `is_console` must not run under the links lock.
        let mut up = self.up_peers();
        up.retain(|p| !self.is_console(p));
        up.sort();
        up
    }

    /// Every peer with a link up right now that answers `group` (see
    /// `serves`): the peers a fan-out for that group asks.
    pub fn up_serving(&self, group: &str) -> Vec<String> {
        let up = self.up_peers();
        up.into_iter().filter(|p| self.serves(p, group)).collect()
    }

    /// A copy of the remote rosters. Iterate this, never the guard, when
    /// the loop asks `link_up` (which takes `links`): the lock order is
    /// links → remote → health → link_mesh (get_mesh), and a handler that
    /// held `remote` while taking `links` deadlocked against it — two
    /// console polls, minutes apart in the wild (DESIGN.md, v0.23.4).
    pub fn remote_snapshot(&self) -> Vec<(String, Vec<RemoteAgent>)> {
        self.remote
            .lock()
            .unwrap()
            .iter()
            .map(|(n, a)| (n.clone(), a.clone()))
            .collect()
    }

    /// Where a bare agent name is homed remotely, if anywhere.
    pub fn find_remote(&self, agent: &str) -> Option<(String, RemoteAgent)> {
        let remote = self.remote.lock().unwrap();
        for (node, agents) in remote.iter() {
            if let Some(a) = agents.iter().find(|a| a.name == agent) {
                return Some((node.clone(), a.clone()));
            }
        }
        None
    }

    pub fn remote_channel_members(&self, channel: &str) -> Vec<(String, String)> {
        let remote = self.remote.lock().unwrap();
        let mut out = Vec::new();
        for (node, agents) in remote.iter() {
            for a in agents.iter().filter(|a| a.channel == channel) {
                out.push((a.name.clone(), node.clone()));
            }
        }
        out
    }

    pub fn peer_cert(&self, node: &str) -> Option<NodeCert> {
        // Across every mesh (MESHES.md): names are unique across them.
        self.peers()
            .into_iter()
            .find(|p| p.cert.node == node)
            .map(|p| p.cert)
    }

    /// How a peer is linked, for a measurement.
    fn via(&self, node: &str) -> &'static str {
        crate::measure::via(self.link_kind.lock().unwrap().get(node).map(String::as_str))
    }

    /// Seal and queue a payload for a peer. Err if no live link.
    pub fn send_to(&self, node: &str, payload: &Value) -> Result<()> {
        let of = |k| payload.get(k).and_then(|v| v.as_str()).unwrap_or("");
        match of("t") {
            "api_req" => self.send_as(node, of("op"), payload),
            t => self.send_as(node, t, payload),
        }
    }

    /// `send_to`, for an answer: `what` is the operation it answers, which
    /// the measurements need and the payload doesn't say.
    fn send_as(&self, node: &str, what: &str, payload: &Value) -> Result<()> {
        let cert = self
            .peer_cert(node)
            .ok_or_else(|| anyhow!("no cert on file for node {node:?}"))?;
        let env = SealedEnvelope::seal(&self.identity, &cert, payload.to_string().as_bytes())?;
        let frame = serde_json::to_string(&env)?;
        // Its own lock, taken and released before `links`.
        let via = self.via(node);
        let links = self.links.lock().unwrap();
        let tx = links
            .get(node)
            .ok_or_else(|| anyhow!("no live link to node {node:?}"))?;
        // Big frames travel in fragments (RELAY.md §12): a relay caps a
        // WebSocket message (Cloudflare: 1 MiB), and a transcript sealed
        // and base64'd passes that easily. Small frames go as they are.
        for piece in fragment(&frame) {
            tx.send(piece)
                .map_err(|_| anyhow!("link to {node:?} closed"))?;
        }
        drop(links);
        if let Some(m) = self.measure.get() {
            m.add(&crate::measure::LINK_SENT, &[what, via], frame.len() as u64);
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- fragments
// (RELAY.md §12). A frame over FRAG_BYTES is sent as
// `{"frag":{"id","i","n","d"}}` pieces and put back together by the
// receiver before anything looks inside. Relays forward pieces as they
// forward any frame; the console tunnel reassembles the same way.

/// Largest single frame sent whole. Cloudflare's Durable Object limit is
/// 1 MiB per message; the relay's `route` wrapper and JSON escaping add a
/// little, so stay well under. `ASPEN_FRAG_BYTES` overrides (tests).
pub fn frag_bytes() -> usize {
    std::env::var("ASPEN_FRAG_BYTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(192 * 1024)
}

pub fn fragment(frame: &str) -> Vec<String> {
    let max = frag_bytes();
    if frame.len() <= max {
        return vec![frame.to_owned()];
    }
    let id = uuid::Uuid::new_v4().to_string();
    let mut pieces: Vec<&str> = Vec::new();
    let mut start = 0;
    while start < frame.len() {
        let mut end = (start + max).min(frame.len());
        while !frame.is_char_boundary(end) {
            end -= 1;
        }
        pieces.push(&frame[start..end]);
        start = end;
    }
    let n = pieces.len();
    pieces
        .into_iter()
        .enumerate()
        .map(|(i, d)| json!({ "frag": { "id": id, "i": i, "n": n, "d": d } }).to_string())
        .collect()
}

/// At most this many pieces to one frame (about 1.5 GB at the default
/// piece size).
const MAX_FRAG_PIECES: usize = 8192;
/// At most this many frames being reassembled on one link at once.
const MAX_FRAG_ASSEMBLIES: usize = 64;

/// Per-link reassembly: pieces by id until all `n` are in. A frame that
/// is not a fragment passes straight through.
#[derive(Default)]
pub struct Reassembler {
    parts: HashMap<String, (usize, Vec<Option<String>>, std::time::Instant)>,
}

impl Reassembler {
    /// `Some(frame)` when a whole frame is available (the input itself, or
    /// a completed reassembly); `None` while pieces are still arriving.
    pub fn feed(&mut self, frame: String) -> Option<String> {
        if !frame.starts_with("{\"frag\":") {
            return Some(frame);
        }
        let v: Value = serde_json::from_str(&frame).ok()?;
        let f = v.get("frag")?;
        let id = f.get("id")?.as_str()?.to_owned();
        let i = f.get("i")?.as_u64()? as usize;
        let n = f.get("n")?.as_u64()? as usize;
        let d = f.get("d")?.as_str()?.to_owned();
        // `n` comes off the wire and sizes an allocation: a frame claiming
        // 2^60 pieces aborted the daemon (the 2026-10 quality pass). Real
        // frames are far smaller (an 80 MB reply is ~420 pieces).
        if n == 0 || i >= n || n > MAX_FRAG_PIECES {
            return None;
        }
        // Forget assemblies nobody finished (a link that dropped mid-frame).
        self.parts
            .retain(|_, (_, _, at)| at.elapsed() < std::time::Duration::from_secs(120));
        if !self.parts.contains_key(&id) && self.parts.len() >= MAX_FRAG_ASSEMBLIES {
            tracing::warn!("too many frames in assembly on one link; dropping a fragment");
            return None;
        }
        let entry = self
            .parts
            .entry(id.clone())
            .or_insert_with(|| (n, vec![None; n], std::time::Instant::now()));
        if entry.1.len() == n {
            entry.1[i] = Some(d);
        }
        if entry.1.iter().all(|p| p.is_some()) {
            let (_, pieces, _) = self.parts.remove(&id)?;
            return Some(
                pieces
                    .into_iter()
                    .map(|p| p.unwrap_or_default())
                    .collect::<String>(),
            );
        }
        None
    }
}

#[cfg(test)]
mod frag_tests {
    use super::*;

    #[test]
    fn a_fragment_claiming_absurd_piece_counts_is_dropped() {
        let mut r = Reassembler::default();
        let huge = json!({ "frag": { "id": "x", "i": 0, "n": 1u64 << 60, "d": "a" } }).to_string();
        assert!(r.feed(huge).is_none());
        assert!(r.parts.is_empty());
    }

    #[test]
    fn fragments_round_trip() {
        std::env::set_var("ASPEN_FRAG_BYTES", "100");
        let frame: String = (0..1000)
            .map(|i| char::from(b'a' + (i % 26) as u8))
            .collect();
        let pieces = fragment(&frame);
        assert!(pieces.len() >= 10);
        let mut r = Reassembler::default();
        let mut out = None;
        // Out of order, with a stray small frame in between.
        let mut order: Vec<usize> = (0..pieces.len()).collect();
        order.reverse();
        assert_eq!(
            r.feed("{\"t\":\"x\"}".into()).as_deref(),
            Some("{\"t\":\"x\"}")
        );
        for i in order {
            if let Some(f) = r.feed(pieces[i].clone()) {
                out = Some(f);
            }
        }
        assert_eq!(out.as_deref(), Some(frame.as_str()));
        std::env::remove_var("ASPEN_FRAG_BYTES");
    }
}

// ------------------------------------------------------------------ payloads

/// The sender a bus row from `peer` is stored under, or `None` to refuse
/// it (PROPOSALS-2026-12-I Part 2 §5.2). A node speaks only for itself:
///
/// - `x@repo` becomes `x@repo@peer`; `x@repo@peer` is kept.
/// - A sender naming any other node is refused.
/// - `operator` is the operator when the peer is the owner's, else
///   `operator@peer`, the owner of that node.
pub(crate) fn sender_from(sender: &str, peer: &str, same_owner: bool) -> Option<String> {
    if sender == "operator" {
        return Some(if same_owner {
            "operator".to_owned()
        } else {
            format!("operator@{peer}")
        });
    }
    match crate::addr::home_node(sender) {
        Some(n) if n == peer => {
            // The peer's own operator is plain `operator` when it is ours.
            if crate::addr::operator_node(sender).is_some() && same_owner {
                Some("operator".to_owned())
            } else {
                Some(sender.to_owned())
            }
        }
        Some(_) => None,
        None => Some(format!("{sender}@{peer}")),
    }
}

/// The sender a bus row from `peer` is stored under, or `None` to refuse
/// it: [`sender_from`], and a `person:<id>` sender kept as it is when the
/// peer speaks for that person, being their own node or a node of the
/// mesh's owner, which serves their console (Part 2 §5.6).
fn bus_sender(mesh: &MeshState, sender: &str, peer: &str) -> Option<String> {
    match sender.strip_prefix("person:") {
        Some(id) => (mesh.mesh_owner_peer(peer)
            || mesh.person_of(peer).is_some_and(|p| p.id == id))
        .then(|| sender.to_owned()),
        None => sender_from(sender, peer, mesh.same_owner(peer)),
    }
}

/// A recipient as this node stores it: `operator@<this node>` is plain
/// `operator`.
fn local_recipient(recipient: &str, me: &str) -> String {
    if crate::addr::operator_node(recipient) == Some(me) {
        "operator".to_owned()
    } else {
        recipient.to_owned()
    }
}

/// The recipient of a row from a peer: an address an agent moved away from
/// leads to where it is now.
fn arriving_for(inner: &NodeInner, recipient: &str, me: &str) -> String {
    let key = local_recipient(recipient, me);
    inner.moved_to(&key).unwrap_or(key)
}

/// Log and record a bus row refused for its sender. The sender's node gets
/// an ack all the same, so it stops retrying a row that will never be taken.
fn refuse_bus_row(inner: &Arc<NodeInner>, peer: &str, sender: &str, uuid: &str, via: &str) {
    tracing::warn!(
        peer,
        sender,
        uuid,
        via,
        "bus row refused: its sender names another node"
    );
    let _ = inner.store.record_event(
        "node",
        "bus_refused",
        json!({ "peer": peer, "sender": sender, "uuid": uuid, "via": via,
                "reason": "the sender names another node" }),
    );
}

fn bus_payload(m: &StoredMessage, dest_node: &str) -> Value {
    // A recipient qualified with the destination node travels bare — on
    // that node it IS the local name.
    let recipient = if crate::addr::operator_node(&m.recipient) == Some(dest_node) {
        "operator"
    } else {
        crate::addr::strip_node(&m.recipient, dest_node)
    };
    json!({
        "t": "bus",
        "uuid": m.uuid, "thread": m.thread, "sender": m.sender,
        "recipient": recipient, "to_display": m.to_display,
        "urgency": m.urgency, "body": m.body, "record_ref": m.record_ref,
        "created_at": m.created_at,
    })
}

/// This node's reachable addresses, for the roster: the listen address
/// when it is beyond loopback (as hostname and as every non-loopback IPv4),
/// plus anything the operator set with `aspen config advertise`. A
/// loopback-only node advertises nothing — it is a spoke by its own choice.
pub fn advertised(inner: &Arc<NodeInner>) -> Advertised {
    // Interface enumeration, a hostname lookup and (Windows) a child
    // process: cached, because the roster ticker and every received
    // roster ask, on runtime workers.
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, Advertised)>> =
        std::sync::Mutex::new(None);
    if let Some((at, a)) = CACHE.lock().unwrap().as_ref() {
        if at.elapsed() < std::time::Duration::from_secs(120) {
            return a.clone();
        }
    }
    let out = advertised_uncached(inner);
    *CACHE.lock().unwrap() = Some((std::time::Instant::now(), out.clone()));
    out
}

fn advertised_uncached(inner: &Arc<NodeInner>) -> Advertised {
    let mut out = Advertised::default();
    let Some(dir) = inner.data_dir.as_deref() else {
        return out;
    };
    let listen = std::fs::read_to_string(dir.join("daemon.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["listen"].as_str().map(str::to_owned));
    let port = listen
        .as_deref()
        .and_then(|l| l.parse::<std::net::SocketAddr>().ok())
        .filter(|a| !a.ip().is_loopback())
        .map(|a| a.port());
    if let Some(port) = port {
        let mut hosts: Vec<String> = Vec::new();
        let mut v4s: Vec<std::net::Ipv4Addr> = Vec::new();
        if let Ok(ifs) = if_addrs::get_if_addrs() {
            for i in ifs {
                if i.is_loopback() {
                    continue;
                }
                if let std::net::IpAddr::V4(v4) = i.ip() {
                    if !v4.is_link_local() {
                        v4s.push(v4);
                    }
                }
            }
        }
        // The hostname goes first — but only when it names THIS machine
        // for others: it must resolve to one of our own IPv4 addresses. A
        // WSL node carries the Windows host's name, which resolves to the
        // Windows side (IPv6 at that); advertising it sent every peer to
        // the wrong box, and the relay client chased it forever.
        if let Some(h) = hostname() {
            if hostname_is_ours(&h, port, &v4s) {
                hosts.push(h);
            }
        }
        hosts.extend(v4s.iter().map(|v| v.to_string()));
        for h in hosts {
            let dial = format!("ws://{h}:{port}/api/federation/ws");
            if !out.dial_urls.contains(&dial) {
                out.dial_urls.push(dial);
            }
            out.relay_urls
                .push(format!("ws://{h}:{port}/api/federation/relay"));
        }
    }
    let configured = crate::settings::load(dir).advertise_urls();
    for u in &configured {
        if !out.dial_urls.contains(u) {
            out.dial_urls.push(u.clone());
        }
        let relay = u.replacen("/api/federation/ws", "/api/federation/relay", 1);
        if relay != *u && !out.relay_urls.contains(&relay) {
            out.relay_urls.push(relay);
        }
    }
    // Direct https (docs/TLS.md): every name the installed leaf covers, at
    // the port that serves TLS — the main one (sniffed) or `--tls-listen`.
    if let Some(port) = inner.tls.https_port() {
        if let Ok(Some(leaf)) = crate::tls::leaf_info(dir) {
            for n in &leaf.names {
                let host = if n.contains(':') {
                    format!("[{n}]")
                } else {
                    n.clone()
                };
                out.https_urls.push(format!("https://{host}:{port}"));
            }
        }
    }
    if configured.is_empty() && is_wsl() {
        out.hint = Some("wsl-nat".into());
    } else if !crate::winfw::block_profiles().is_empty() {
        // Windows: a Block rule names this executable (winfw.rs); the
        // addresses above are real but a Public-profile peer times out.
        out.hint = Some("win-firewall-block".into());
    }
    out
}

/// WSL2's virtual NIC sits behind Windows' NAT: its addresses mean
/// nothing to other machines.
pub(crate) fn is_wsl() -> bool {
    std::fs::read_to_string("/proc/version")
        .map(|v| v.to_ascii_lowercase().contains("microsoft"))
        .unwrap_or(false)
}

/// Does `host` resolve to one of our own non-loopback IPv4 addresses?
/// Resolution is cached for five minutes (it runs on every roster).
fn hostname_is_ours(host: &str, port: u16, ours: &[std::net::Ipv4Addr]) -> bool {
    use std::net::ToSocketAddrs;
    static CACHE: std::sync::OnceLock<Mutex<HashMap<String, (std::time::Instant, bool)>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((at, ok)) = cache.lock().unwrap().get(host) {
        if at.elapsed() < std::time::Duration::from_secs(300) {
            return *ok;
        }
    }
    let ok = (host, port)
        .to_socket_addrs()
        .map(|it| {
            it.filter_map(|a| match a.ip() {
                std::net::IpAddr::V4(v4) => Some(v4),
                _ => None,
            })
            .any(|v4| ours.contains(&v4))
        })
        .unwrap_or(false);
    if !ok {
        tracing::info!(
            host,
            "hostname does not resolve to this node's own IPv4 address; not advertising it"
        );
    }
    cache
        .lock()
        .unwrap()
        .insert(host.to_owned(), (std::time::Instant::now(), ok));
    ok
}

/// This machine's name: $HOSTNAME, %COMPUTERNAME%, else `hostname`.
pub fn hostname() -> Option<String> {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| {
            crate::gitstate::quiet_command("hostname")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_owned())
        })
        .filter(|s| !s.is_empty())
}

/// The roster a peer in `mesh` receives: only agents whose repo is
/// exposed to that mesh (MESHES.md §exposure); mesh-wide digests only for
/// the primary mesh, so boards, plugins and templates never cross meshes.
/// What a peer's roster teaches about relays, into `disc` (url → the peer
/// it came from):
/// - the relay it hosts (`hosted`: one relay under several names): the
///   first name we do not host ourselves, unless we already dial the peer
///   by a configured URL (its relay is at the same place);
/// - the relays it is configured on (`joined`): each one we are not
///   configured on, so members with no path to each other still meet
///   somewhere. Not one in `my_hosted`: this node's own relay, or another
///   name of one it's on. A loopback URL names the peer's own machine and is skipped.
///
/// What the peer no longer advertises is dropped first.
fn merge_peer_relays(
    disc: &mut HashMap<String, String>,
    peer: &str,
    hosted: &[String],
    joined: &[String],
    dialed: bool,
    my_hosted: &[String],
    my_configured: &[String],
) {
    disc.retain(|u, from| from != peer || hosted.contains(u) || joined.contains(u));
    if !dialed
        && !disc
            .iter()
            .any(|(u, from)| from == peer && hosted.contains(u))
    {
        if let Some(u) = hosted.iter().find(|u| !my_hosted.contains(u)) {
            disc.entry(u.clone()).or_insert_with(|| peer.to_owned());
        }
    }
    for u in joined {
        if relay_url_joinable(u) && !my_configured.contains(u) && !my_hosted.contains(u) {
            disc.entry(u.clone()).or_insert_with(|| peer.to_owned());
        }
    }
}

/// A relay URL another machine may usefully dial: ws(s), not loopback.
fn relay_url_joinable(u: &str) -> bool {
    let Some(rest) = u.strip_prefix("wss://").or_else(|| u.strip_prefix("ws://")) else {
        return false;
    };
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    !(host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()))
}

type ProjectMap = serde_json::Map<String, Value>;

/// Pull the desks a peer's roster lists that differ from ours (Proposal J
/// §4.4). This node keeps its own person's desks, and every desk of a
/// project it's a `service` holder of; it takes a desk only from a node
/// of that desk's person, such a holder, or the mesh owner's node.
async fn sync_desks_from(
    inner: &Arc<NodeInner>,
    peer: &str,
    link_mesh: &str,
    theirs: Vec<(String, String)>,
) {
    let Some(mesh) = inner.mesh() else {
        return;
    };
    let inner2 = inner.clone();
    let peer2 = peer.to_owned();
    let link_mesh = link_mesh.to_owned();
    // Each desk's key on the link, and the one it's kept under here.
    let want: Vec<(String, String, String)> = match tokio::task::spawn_blocking(move || {
        let t = crate::holders::Projects::load(&inner2);
        let keys = crate::boards::DeskKeys::load(&inner2);
        let me = inner2.node_name();
        let sender = crate::holders::Peer::load(&inner2, &peer2);
        let ours = inner2.store.desk_digests();
        theirs
            .into_iter()
            .filter_map(|(k, d)| {
                let (p, q) = k.split_once(' ')?;
                let mesh = t.mesh_of(p).unwrap_or(&link_mesh);
                let sender = sender.in_mesh(mesh);
                let keep =
                    (q == keys.sent(mesh) && t.i_hold(&inner2, p)) || t.serves(&inner2, p, &me);
                // From a node of the desk's person, the project's home, or
                // the mesh owner's node (which serves any member's console).
                let from = t.serves(&inner2, p, &peer2)
                    || sender.is_some_and(|s| q == crate::boards::holder_key(s) || s.mesh_owner);
                let here = keys.kept(mesh, q);
                let differs = ours.get(&(p.to_owned(), here.to_owned())) != Some(&d);
                (keep && from && differs).then(|| (p.to_owned(), q.to_owned(), here.to_owned()))
            })
            .collect()
    })
    .await
    {
        Ok(w) => w,
        Err(_) => return,
    };
    let mut changed = false;
    for (p, q, here) in want {
        let v = match mesh
            .api_call(
                peer,
                "desk_pull",
                "",
                json!({ "project": p, "person": q }),
                std::time::Duration::from_secs(20),
            )
            .await
        {
            Ok(v) => v,
            Err(e) => {
                tracing::info!(peer, project = %p, error = %e, "desk pull failed; the next roster pulls again");
                continue;
            }
        };
        if let Some(d) = v.get("desk").filter(|d| d.is_object()) {
            changed |= inner.store.merge_desk(&p, &here, d, false).unwrap_or(false);
        }
    }
    if changed {
        broadcast_roster(inner);
    }
}

/// Whether project `id` belongs to `mesh`: its recorded mesh, else (a
/// project from before J2, or one this node holds only work or files of)
/// the primary.
fn project_in_mesh(inner: &Arc<NodeInner>, id: &str, mesh: &str) -> bool {
    match crate::boards::project_mesh(inner, id) {
        Some(m) => m == mesh,
        None => inner.mesh().is_some_and(|m| m.mesh_name() == mesh),
    }
}

/// Whether project `id` belongs to the primary mesh.
fn primary_project(inner: &Arc<NodeInner>, id: &str) -> bool {
    inner
        .mesh()
        .is_none_or(|m| project_in_mesh(inner, id, &m.mesh_name()))
}

/// Whether to serve blob `sha` to a peer (Proposal J §4.3): for a named
/// project, when the caller may read it and a file of it has the blob;
/// for none, only to the mesh owner's nodes (or a mesh that hasn't
/// upgraded), so an older node of theirs still fetches during an update.
fn blob_allowed(
    caller: Option<&crate::caller::Caller>,
    service: bool,
    project: Option<&str>,
    sha: &str,
    may_read: impl Fn(&str) -> bool,
    has: impl Fn(&str) -> bool,
) -> Result<()> {
    match project {
        Some(p) if may_read(p) && has(p) => Ok(()),
        Some(_) => bail!("no blob {sha} in that project here"),
        None if caller.is_none_or(|c| c.mesh_owner || (c.person.is_none() && !service)) => Ok(()),
        None => bail!("name the project of blob {sha}"),
    }
}

/// Cut a roster for one peer (Proposal J §4.3): its project map keeps
/// only the projects the peer's owner may read, and the whole-table
/// digests go only to the mesh owner's nodes (an older one of theirs pulls
/// whole tables during an update). With one person, nothing is cut.
fn cut_roster_for(inner: &Arc<NodeInner>, peer: &str, payload: &mut Value) {
    let gate = crate::authz::MergeGate::for_peer(inner, peer);
    let who = crate::holders::peer(inner, peer);
    // Which account this node is signed in to is for its own person and
    // the mesh's owner (signin.rs).
    let accounts = inner
        .mesh()
        .is_some_and(|m| m.same_owner(peer) || m.mesh_owner_peer(peer));
    if !accounts {
        payload["signin"] = json!(crate::signin::view(inner.signin.mine(), false));
    }
    // A mesh before people: every node holds everything, as before.
    if who.person.is_none() && !who.service {
        return;
    }
    let t = crate::holders::Projects::load(inner);
    let whos = crate::holders::Peer::load(inner, peer);
    // The project map: the projects both this node and the peer hold
    // (Proposal J §4.3).
    if let Some(m) = payload.get_mut("projects").and_then(|m| m.as_object_mut()) {
        m.retain(|id, _| t.peer_holds(inner, id, &whos) && t.i_hold(inner, id));
    }
    // Role lists go to holders only (§4.2, §8): to a peer that holds the
    // project under the list, or listed it last time (how a removed node
    // learns it was removed).
    if let Some(a) = payload.get_mut("roles").and_then(|m| m.as_array_mut()) {
        a.retain(|s| {
            let Some(l) = serde_json::from_value::<aspen_wire::identity::Signed>(s.clone())
                .ok()
                .and_then(|s| s.peek::<aspen_wire::identity::RoleList>())
            else {
                return false;
            };
            whos.in_mesh(&l.org)
                .is_some_and(|who| crate::holders::holds(Some(&l), None, who))
                || crate::holders::peer_had(peer, &l.project)
        });
    }
    // Desks: the peer's own person's, or every desk of a project whose
    // list names the peer in `service` (a project home keeps desks).
    if let Some(m) = payload.get_mut("desks").and_then(|m| m.as_object_mut()) {
        m.retain(|k, _| {
            let (p, q) = k.split_once(' ').unwrap_or((k.as_str(), ""));
            (t.key_of(p, &whos).as_deref() == Some(q) && t.peer_holds(inner, p, &whos))
                || t.serves(inner, p, &who.node)
        });
    }
    // The agent list: agents of projects the peer holds, and every agent
    // of its own person; an agent on no project goes only to its own
    // person's nodes (§4.3).
    let same_person = who.person.is_some()
        && who.person
            == crate::holders::me(
                inner,
                &inner.mesh().map(|m| m.mesh_name()).unwrap_or_default(),
            )
            .person;
    if !same_person {
        let on = crate::holders::agent_projects(inner);
        if let Some(a) = payload.get_mut("agents").and_then(|m| m.as_array_mut()) {
            a.retain(|ag| {
                let name = ag.get("name").and_then(|n| n.as_str()).unwrap_or("");
                on.get(name)
                    .is_some_and(|ps| ps.iter().any(|p| t.peer_holds(inner, p, &whos)))
            });
        }
    }
    if !gate.trusted() {
        if let Some(o) = payload.as_object_mut() {
            for k in ["boards_digest", "project_files_digest", "work_digest"] {
                o.remove(k);
            }
        }
    }
}

pub fn roster_payload_for(inner: &Arc<NodeInner>, mesh: Option<&str>) -> Value {
    let agents = inner.store.agents().unwrap_or_default();
    let primary = inner.mesh().map(|m| m.mesh_name());
    let for_primary = mesh.is_none() || mesh == primary.as_deref();
    let list: Vec<Value> = agents
        .iter()
        .filter(|a| match mesh {
            Some(m) => crate::node::repo_exposed(inner, &a.repo, m),
            None => true,
        })
        .map(|a| {
            let live = inner.live(&a.name);
            json!({
                "name": a.name,
                "channel": a.channel,
                "title": a.title,
                "live": live.is_some(),
                "hosted": live.as_ref().is_some_and(|s| s.handle.hosted()),
                "turn_state": live.as_ref().map(|s| match s.turn_state() {
                    TurnState::Idle => "idle",
                    TurnState::Busy => "busy",
                }),
                "summary": live.as_ref().map(|s| {
                    let mut v = crate::node::summary_json(s);
                    v["take"] = crate::take::state_json(inner, &s.name);
                    v
                }),
                "activities": live.as_ref().map(|m| m.activity_counts.lock().unwrap().clone()),
                "harness": a.harness,
                "last_active": inner.last_active(a),
                "effort": inner.store.agent_effort(&a.name),
                "consults": inner.store.agent_consults(&a.name),
                "setup": crate::setup::of(inner, a, live.as_ref()),
                "role": a.charter.as_deref().map(crate::projects::role_line).filter(|r| !r.is_empty()),
                "mcp": live.as_ref().map(|m| crate::node::mcp_summary(m)),
                "plugins": live.as_ref().map(|m| json!(m.plugins)),
                "plugin_updates": match (live.as_ref(), inner.data_dir.as_deref()) {
                    (Some(m), Some(dd)) => Some(json!(crate::plugins::updates_for(dd, &m.plugins))),
                    _ => None,
                },
            })
        })
        .collect();
    let (version, sha) = VERSION.get().cloned().unwrap_or_default();
    let policy = inner
        .data_dir
        .as_deref()
        .map(crate::settings::load)
        .unwrap_or_default()
        .update;
    let mode = policy.mode.as_deref().unwrap_or("notify");
    let has_root = inner
        .data_dir
        .as_deref()
        .map(crate::mesh::MeshFiles::new)
        .and_then(|f| f.load_root().ok().flatten())
        .is_some();
    // Each project goes only to its own mesh's links (Proposal J §4.1).
    let target = mesh
        .map(str::to_owned)
        .or(primary.clone())
        .unwrap_or_default();
    let meshes = crate::boards::project_meshes(inner);
    let projects: ProjectMap = inner
        .store
        .project_digests()
        .into_iter()
        .filter(|(id, _)| meshes.get(id).map_or(for_primary, |m| *m == target))
        .map(|(id, d)| (id, Value::String(d.combined())))
        .collect();
    // Each desk this node holds (Proposal J §4.4), as `<project> <person>`:
    // cut per peer to its own person's desks.
    let keys = crate::boards::DeskKeys::load(inner);
    let desks: ProjectMap = inner
        .store
        .desk_digests()
        .into_iter()
        .filter(|((p, _), _)| meshes.get(p).is_some_and(|m| *m == target))
        .filter_map(|((p, q), d)| {
            let q = keys.on_link(&target, &q)?;
            Some((format!("{p} {q}"), Value::String(d)))
        })
        .collect();
    json!({
        "t": "roster", "agents": list, "desks": desks, "version": version, "sha": sha,
        "kept": inner.mesh().map(|m| m.leaving_kept.lock().unwrap().clone()).unwrap_or_default(),
        // The machine under this node, its newest reading (hoststats.rs).
        "host": inner.host.latest(&inner.node_name()),
        // Model sign-ins on this node (signin.rs; PROPOSALS-2026-12-I §I2).
        "signin": inner.signin.mine(),
        // Its runtimes: versions, and an update (runtimes.rs).
        "runtimes": crate::runtimes::mine(inner),
        "servicing": inner.servicing.roster_json(mode),
        "has_root": has_root,
        "advertised": advertised(inner),
        // The relays this node is configured on for this mesh (a hosted
        // CF relay, another node's): a peer with no path to some member
        // joins them too, since a relay is a meeting place, not a router
        // (B-wsl on B-win's relay never met dev009 on the CF one).
        "joined_relays": inner.mesh().map(|st| {
            let want = mesh.map(str::to_owned).unwrap_or_else(|| st.mesh_name());
            st.configs().into_iter().find(|c| c.mesh == want).map(|c| c.relay_urls()).unwrap_or_default()
        }).unwrap_or_default(),
        // The mesh's TLS CA (docs/TLS.md), so members and consoles learn it
        // with no root contact; verified against the root on receipt.
        // Only that mesh's: another mesh of this node's never learns it.
        "tls_ca": mesh.and_then(|m| inner.mesh().and_then(|st| st.tls_ca_of(m)))
            .or_else(|| if for_primary { inner.mesh().and_then(|st| st.tls_ca_of(&st.mesh_name())) } else { None }),
        // Project state, project by project (Proposal J §4.3): cut for
        // each peer by `cut_roster_for`. The whole-table digests stay for
        // an older node of the mesh owner's.
        "sync": 2,
        "projects": projects,
        "boards_digest": if for_primary { Some(inner.store.boards_digest()) } else { None },
        "project_files_digest": if for_primary { Some(inner.store.project_files_digest()) } else { None },
        "work_digest": if for_primary { Some(inner.store.work_digest()) } else { None },
        "plugins_digest": if for_primary { Some(inner.store.plugin_registry_digest()) } else { None },
        "templates_digest": if for_primary { Some(inner.store.templates_digest()) } else { None },
        "skills_digest": if for_primary { Some(inner.store.skills_digest()) } else { None },
        "harness_defaults_digest": if for_primary { Some(inner.store.harness_defaults_digest()) } else { None },
        "memory": if for_primary { crate::memory::roster_digests(inner) } else { None },
        "meshes": inner.mesh().map(|m| m.mesh_names()),
        // Part 2 (§5.1, §5.4): this node knows version 2 certificates; the
        // newest revocation notice and directory, so they spread to every
        // member; and its own certificate, so peers take a renewal at once.
        "certs_v2": true,
        // The groups of calls this node answers (Proposal 2026-12-L).
        "serves": my_serves(inner),
        // The notice of the mesh this roster goes to: an organization's
        // spreads among its members as the personal mesh's does.
        "revocations": inner.mesh().and_then(|st| {
            let want = mesh.map(str::to_owned).unwrap_or_else(|| st.mesh_name());
            st.configs().into_iter().find(|c| c.mesh == want).and_then(|c| c.revocations)
        }),
        "directory": if for_primary { inner.mesh().and_then(|m| m.config.read().unwrap().directory.clone()) } else { None },
        // Every project's role list (§5.3), so each spreads to every member.
        "roles": inner.mesh().map(|m| m.signed_roles_of(&target)),
        // Issuer statements, so a document signed by an issuer key verifies
        // on a node that hasn't seen that issuer before: those of the mesh
        // this roster goes to.
        "issuers": inner.mesh().and_then(|m| {
            m.configs().into_iter().find(|c| c.mesh == target).map(|c| c.issuers)
        }).filter(|v| !v.is_empty()),
        // This node's certificate in that mesh: a renewal in an
        // organization joined beside the personal mesh reaches its peers too.
        "cert": inner.mesh().and_then(|m| m.cert_for(&target)),
    })
}

/// The mesh that `peer` made this roster for: that of the certificate in it,
/// when this node is in that mesh too, else that of the link. Two machines
/// that share two meshes can each have the other one first. This only picks
/// whose root checks the roster's documents.
fn roster_mesh(mesh: &MeshState, peer: &str, payload: &Value) -> String {
    payload["cert"]["mesh"]
        .as_str()
        .filter(|m| mesh.mesh_names().iter().any(|n| n == m))
        .map(str::to_owned)
        .or_else(|| mesh.mesh_of_peer(peer))
        .unwrap_or_else(|| mesh.mesh_name())
}

/// Take what a roster carries for Part 2: a newer revocation notice or
/// directory (verified against the root; the highest serial wins), and the
/// peer's own certificate when it renewed. A new notice is checked against
/// every live link at once and passed on in this node's next roster.
fn take_trust(inner: &Arc<NodeInner>, mesh: &MeshState, peer: &str, payload: &Value) {
    let files = inner.data_dir.as_deref().map(crate::mesh::MeshFiles::new);
    let mut changed = false;
    // What the roster says is of the mesh it was made for: the primary one,
    // or an organization joined beside it.
    let link_mesh = roster_mesh(mesh, peer, payload);
    let primary = link_mesh == mesh.mesh_name();
    // A statement stops counting at its `not_after` (open_with checks the
    // time); drop it from the file then, whether or not this roster had any.
    let now = crate::mesh::now_secs();
    if mesh.config.write().unwrap().drop_expired_issuers(now) {
        changed = true;
        tracing::info!("dropped an issuer statement past its not_after");
    }
    // Issuer statements first: the notice and role lists may need them.
    let statements: Vec<aspen_wire::identity::Signed> = payload
        .get("issuers")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if take_issuers_in(inner, &link_mesh, &statements) > 0 {
        tracing::info!(peer, mesh = %link_mesh, "took an issuer statement from a roster");
    }
    // A peer in an organization carries that organization's notice.
    if let Some(s) = payload
        .get("revocations")
        .and_then(|v| serde_json::from_value::<aspen_wire::identity::Signed>(v.clone()).ok())
    {
        match take_notice_in(inner, &link_mesh, &s) {
            Ok(true) => {
                tracing::info!(peer, mesh = %link_mesh, "took a newer revocation notice from a roster");
            }
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(peer, error = %e, "ignoring a revocation notice that doesn't verify")
            }
        }
    }
    // Only the primary mesh keeps a directory.
    if let Some(s) = payload
        .get("directory")
        .filter(|_| primary)
        .and_then(|v| serde_json::from_value::<aspen_wire::identity::Signed>(v.clone()).ok())
    {
        let took = mesh.config.write().unwrap().take_directory(&s);
        match took {
            Ok(true) => {
                changed = true;
                tracing::info!(peer, kind = "directory", "took a newer one from a roster");
            }
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(peer, kind = "directory", error = %e, "ignoring one that doesn't verify")
            }
        }
    }
    // Role lists, one per project; each verified, the highest serial wins.
    let lists: Vec<aspen_wire::identity::Signed> = payload
        .get("roles")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    // Each mesh keeps its own projects' lists (Proposal J §4.1): a link's
    // lists go to its mesh's config, which refuses one of another mesh.
    let mut extra_changed = false;
    for s in &lists {
        let took = if primary {
            mesh.config.write().unwrap().take_roles(s)
        } else {
            let mut extra = mesh.extra.write().unwrap();
            match extra.iter_mut().find(|c| c.mesh == link_mesh) {
                Some(c) => c.take_roles(s).inspect(|t| extra_changed |= *t),
                None => Ok(false),
            }
        };
        match took {
            Ok(true) => {
                changed = true;
                tracing::info!(peer, mesh = %link_mesh, "took a newer role list from a roster");
            }
            Ok(false) => {}
            Err(e) => tracing::warn!(peer, error = %e, "ignoring a role list that doesn't verify"),
        }
    }
    if extra_changed {
        if let Some(f) = &files {
            let _one = crate::mesh::files_lock();
            let c = mesh
                .extra
                .read()
                .unwrap()
                .iter()
                .find(|c| c.mesh == link_mesh)
                .cloned();
            if let Some(c) = c {
                if let Err(e) = f.save_extra_mesh(&c) {
                    tracing::warn!(error = %e, mesh = %link_mesh, "could not keep the role lists");
                }
            }
        }
    }
    if changed {
        if let Some(f) = &files {
            let _one = crate::mesh::files_lock();
            if let Ok(Some(mut disk)) = f.load_mesh() {
                let (r, d, roles, issuers) = {
                    let cfg = mesh.config.read().unwrap();
                    (
                        cfg.revocations.clone(),
                        cfg.directory.clone(),
                        cfg.roles.clone(),
                        cfg.issuers.clone(),
                    )
                };
                disk.revocations = r;
                disk.directory = d;
                disk.roles = roles;
                disk.issuers = issuers;
                if let Err(e) = f.save_mesh(&disk) {
                    tracing::warn!(error = %e, "could not keep the notice and directory");
                }
            }
        }
        // A new role list may remove this node from a project, or bring it
        // back (Proposal J §4.5).
        let inner2 = inner.clone();
        tokio::task::spawn_blocking(move || {
            crate::holders::apply_removals(&inner2);
            crate::standing::tell(&inner2);
        });
        broadcast_roster(inner);
    }
    // The peer's own certificate, newer than the one on file.
    if let Some(cert) = payload
        .get("cert")
        .and_then(|v| serde_json::from_value::<NodeCert>(v.clone()).ok())
    {
        let cur = mesh.peer_cert(peer);
        let newer = cert.node == peer
            && cur.as_ref().is_some_and(|c| {
                c.mesh == cert.mesh && c.ed_public == cert.ed_public && c.x_public == cert.x_public
            })
            && cur.as_ref().map(|c| (&c.root_sig, &c.v2)) != Some((&cert.root_sig, &cert.v2))
            && mesh.admits(&cert).is_ok();
        if newer {
            {
                let mut cfg = mesh.config.write().unwrap();
                if cfg.mesh == cert.mesh {
                    if let Some(p) = cfg.peers.iter_mut().find(|p| p.cert.node == peer) {
                        p.cert = cert.clone();
                    }
                }
            }
            for cfg in mesh.extra.write().unwrap().iter_mut() {
                if cfg.mesh != cert.mesh {
                    continue;
                }
                if let Some(p) = cfg.peers.iter_mut().find(|p| p.cert.node == peer) {
                    p.cert = cert.clone();
                }
            }
            if cert.kind() != "console" {
                if let Some(f) = &files {
                    let _ = f.add_peer(cert.clone(), None);
                }
            }
            mesh.link_certs
                .lock()
                .unwrap()
                .insert(peer.to_owned(), cert);
            mesh.untrusted.lock().unwrap().remove(peer);
        }
    }
}

/// Serve a renewal (Part 2 §5.4): here when this node holds the root key,
/// else passed on to the root node over its link.
pub async fn serve_renew(
    inner: &Arc<NodeInner>,
    req: &aspen_wire::identity::RenewRequest,
) -> Result<NodeCert> {
    let files = inner
        .data_dir
        .as_deref()
        .map(crate::mesh::MeshFiles::new)
        .ok_or_else(|| anyhow!("no data folder"))?;
    if files.load_root()?.is_some() {
        return crate::people::renew(&files, req);
    }
    let mesh = inner.mesh().ok_or_else(|| anyhow!("not in a mesh"))?;
    let root =
        root_node(&mesh).ok_or_else(|| anyhow!("no link to the node that holds the root key"))?;
    let v = mesh
        .api_call(
            &root,
            "cert_renew",
            "",
            json!(req),
            std::time::Duration::from_secs(20),
        )
        .await?;
    Ok(serde_json::from_value(v)?)
}

/// Whether a link ended because one side has a new certificate, so that it
/// links again at once.
fn linking_again(why: &str) -> bool {
    why == RENEWED || why.ends_with(RENEWED_IT)
}
const RENEWED: &str = "certificate renewed; linking again";
const RENEWED_IT: &str = "'; it links again";

/// The linked peer whose roster says it holds the root key.
fn root_node(mesh: &MeshState) -> Option<String> {
    let linked = mesh.up_peers();
    let h = mesh.health.lock().unwrap();
    linked
        .into_iter()
        .find(|p| h.get(p).and_then(|x| x.has_root) == Some(true))
}

/// Install a renewed certificate for this node: identity.json, then the
/// live state. The roster carries it to the peers.
pub fn install_own_cert(inner: &Arc<NodeInner>, mesh: &MeshState, cert: NodeCert) -> Result<()> {
    let primary = mesh.mesh_name();
    if cert.mesh != primary {
        bail!(
            "a certificate for mesh {}, and this node's primary is {primary}",
            cert.mesh
        );
    }
    mesh.admits(&cert)?;
    let dir = inner
        .data_dir
        .as_deref()
        .ok_or_else(|| anyhow!("no data folder"))?;
    let files = crate::mesh::MeshFiles::new(dir);
    {
        let _one = crate::mesh::files_lock();
        let mut id = files
            .load_identity()?
            .ok_or_else(|| anyhow!("no identity on disk"))?;
        id.install_cert(cert.clone())?;
        files.save_identity(&id)?;
    }
    let until = cert.body().map(|b| b.not_after).unwrap_or(0);
    *mesh.cert.write().unwrap() = Some(cert);
    mesh.reach_clear();
    tracing::info!(until, "installed a renewed certificate");
    let _ = inner.store.record_event(
        crate::servicing::NODE_AGENT,
        "cert_renewed",
        json!({ "until": until }),
    );
    Ok(())
}

/// Check every live link against the certificate on file (Part 2 §5.4):
/// a peer that is revoked, expired, or of a version the mesh no longer
/// accepts loses its link within one link tick (5 s).
/// Keep a newer revocation notice for `org` (the primary mesh or one
/// more membership): verified against that mesh's root and issuers,
/// written to its file, links to peers it revokes dropped, and spread in
/// the next rosters. Returns whether it was newer.
pub fn take_notice_in(
    inner: &Arc<NodeInner>,
    org: &str,
    s: &aspen_wire::identity::Signed,
) -> Result<bool> {
    let Some(mesh) = inner.mesh() else {
        return Ok(false);
    };
    let files = inner.data_dir.as_deref().map(crate::mesh::MeshFiles::new);
    if mesh.mesh_name() == org {
        if !mesh.config.write().unwrap().take_notice(s)? {
            return Ok(false);
        }
        if let Some(f) = &files {
            let _one = crate::mesh::files_lock();
            if let Ok(Some(mut disk)) = f.load_mesh() {
                // The newest one held, which may have come after this one.
                disk.revocations = mesh.config.read().unwrap().revocations.clone();
                if let Err(e) = f.save_mesh(&disk) {
                    tracing::warn!(error = %e, "could not keep the revocation notice");
                }
            }
        }
    } else {
        let _one = crate::mesh::files_lock();
        let kept = {
            let mut extra = mesh.extra.write().unwrap();
            let Some(c) = extra.iter_mut().find(|c| c.mesh == org) else {
                bail!("not a member of mesh {org}");
            };
            if !c.take_notice(s)? {
                return Ok(false);
            }
            c.clone()
        };
        if let Some(f) = &files {
            if let Err(e) = f.save_extra_mesh(&kept) {
                tracing::warn!(error = %e, mesh = %org, "could not keep the revocation notice");
            }
        }
    }
    let serial = s
        .peek::<aspen_wire::identity::Notice>()
        .map(|n| n.serial)
        .unwrap_or(0);
    tracing::info!(mesh = %org, serial, "took a newer revocation notice");
    let _ = inner.store.record_event(
        crate::servicing::NODE_AGENT,
        "revocation_notice",
        json!({ "mesh": org, "serial": serial }),
    );
    trust_sweep(inner);
    broadcast_roster(inner);
    Ok(true)
}

/// Keep the issuer statements among `list` that `org`'s root signed (the
/// primary mesh or one more membership), in memory and in its file, and
/// spread them in the next rosters. Returns how many were new.
pub fn take_issuers_in(
    inner: &Arc<NodeInner>,
    org: &str,
    list: &[aspen_wire::identity::Signed],
) -> usize {
    let Some(mesh) = inner.mesh() else {
        return 0;
    };
    let files = inner.data_dir.as_deref().map(crate::mesh::MeshFiles::new);
    let take = |c: &mut crate::mesh::MeshConfig| {
        list.iter()
            .filter(|s| match c.take_issuer(s) {
                Ok(new) => new,
                Err(e) => {
                    tracing::warn!(mesh = %org, error = %e, "ignoring an issuer statement that doesn't verify");
                    false
                }
            })
            .count()
    };
    let primary = mesh.mesh_name() == org;
    let one = crate::mesh::files_lock();
    let (took, kept) = if primary {
        let mut c = mesh.config.write().unwrap();
        (take(&mut c), c.clone())
    } else {
        let mut extra = mesh.extra.write().unwrap();
        let Some(c) = extra.iter_mut().find(|c| c.mesh == org) else {
            return 0;
        };
        (take(c), c.clone())
    };
    if took == 0 {
        return 0;
    }
    if let Some(f) = &files {
        let saved = if primary {
            f.load_mesh().ok().flatten().map(|mut disk| {
                disk.issuers = kept.issuers.clone();
                f.save_mesh(&disk)
            })
        } else {
            Some(f.save_extra_mesh(&kept))
        };
        if let Some(Err(e)) = saved {
            tracing::warn!(mesh = %org, error = %e, "could not keep the issuer statements");
        }
    }
    drop(one);
    broadcast_roster(inner);
    took
}

/// Keep the newer of `lists` for `org` (the primary mesh or one more
/// membership), each verified against that mesh's root and issuers,
/// written to its file. Then make records for projects that now name this
/// node, apply removals, and spread the lists. Returns how many were newer.
pub fn take_roles_in(
    inner: &Arc<NodeInner>,
    org: &str,
    lists: &[aspen_wire::identity::Signed],
) -> usize {
    let Some(mesh) = inner.mesh() else {
        return 0;
    };
    let files = inner.data_dir.as_deref().map(crate::mesh::MeshFiles::new);
    let mut took = 0;
    let primary = mesh.mesh_name() == org;
    {
        let mut take = |c: &mut crate::mesh::MeshConfig| {
            for s in lists {
                match c.take_roles(s) {
                    Ok(true) => took += 1,
                    Ok(false) => {}
                    Err(e) => {
                        tracing::warn!(mesh = %org, error = %e, "ignoring a role list that doesn't verify")
                    }
                }
            }
        };
        if primary {
            take(&mut mesh.config.write().unwrap());
        } else if let Some(c) = mesh
            .extra
            .write()
            .unwrap()
            .iter_mut()
            .find(|c| c.mesh == org)
        {
            take(c);
        }
    }
    if took == 0 {
        return 0;
    }
    if let Some(f) = &files {
        let _one = crate::mesh::files_lock();
        let saved = if primary {
            f.load_mesh().ok().flatten().map(|mut disk| {
                disk.roles = mesh.config.read().unwrap().roles.clone();
                f.save_mesh(&disk)
            })
        } else {
            let c = mesh
                .extra
                .read()
                .unwrap()
                .iter()
                .find(|c| c.mesh == org)
                .cloned();
            c.map(|c| f.save_extra_mesh(&c))
        };
        if let Some(Err(e)) = saved {
            tracing::warn!(mesh = %org, error = %e, "could not keep the role lists");
        }
    }
    tracing::info!(mesh = %org, lists = took, "took newer role lists");
    let inner2 = inner.clone();
    tokio::task::spawn_blocking(move || {
        crate::holders::apply_removals(&inner2);
        crate::standing::tell(&inner2);
    });
    broadcast_roster(inner);
    took
}

pub fn trust_sweep(inner: &Arc<NodeInner>) {
    let Some(mesh) = inner.mesh() else { return };
    for peer in mesh.up_peers() {
        let held = mesh.link_certs.lock().unwrap().get(&peer).cloned();
        let Some(cert) = held.or_else(|| mesh.peer_cert(&peer)) else {
            continue;
        };
        if let Err(e) = mesh.admits(&cert) {
            let why = format!("{e:#}");
            let new = mesh
                .untrusted
                .lock()
                .unwrap()
                .insert(peer.clone(), why.clone())
                .is_none();
            if new {
                tracing::warn!(peer = %peer, reason = %why, "certificate no longer stands; dropping the link");
                mesh.note(&peer, |h| {
                    h.last_error = Some(why.clone());
                    h.last_error_at = Some(crate::store::now_epoch());
                });
                let _ = inner.store.record_event(
                    crate::servicing::NODE_AGENT,
                    "link_untrusted",
                    json!({ "peer": peer, "reason": why }),
                );
            }
        }
    }
}

/// Renew this node's certificate when it is due (half its lifetime
/// gone), or when it is version 1 and the mesh has been upgraded (a
/// directory exists). Here if this node holds the root, else over the
/// link to the root node. An expired certificate renews in the hello.
pub async fn renew_if_due(inner: &Arc<NodeInner>) -> Result<bool> {
    let Some(mesh) = inner.mesh() else {
        return Ok(false);
    };
    let Some(cert) = mesh.my_cert() else {
        return Ok(false);
    };
    let upgraded = mesh.config.read().unwrap().directory.is_some();
    let due = cert.due(crate::mesh::now_secs()) || (cert.version() == 1 && upgraded);
    if !due {
        return Ok(false);
    }
    let v1 = (cert.version() == 1).then(|| cert.clone());
    let req = mesh.identity.renew_request(&cert.mesh, v1)?;
    let new = serve_renew(inner, &req).await?;
    install_own_cert(inner, &mesh, new)?;
    broadcast_roster(inner);
    Ok(true)
}

/// Push the current roster to every connected peer (spawns/exits/timer).
pub fn broadcast_roster(inner: &Arc<NodeInner>) {
    let Some(mesh) = inner.mesh() else { return };
    let peers: Vec<String> = mesh.links.lock().unwrap().keys().cloned().collect();
    let mut by_mesh: HashMap<Option<String>, Value> = HashMap::new();
    for p in peers {
        let m = mesh.mesh_of_peer(&p);
        let mut payload = by_mesh
            .entry(m.clone())
            .or_insert_with(|| roster_payload_for(inner, m.as_deref()))
            .clone();
        cut_roster_for(inner, &p, &mut payload);
        if let Err(e) = mesh.send_to(&p, &payload) {
            tracing::debug!(peer = %p, error = %e, "roster push failed");
        }
    }
}

/// Forward every pending row for `recipient` to its home `node`.
/// Rows stay pending until the peer acks storage (at-least-once).
pub fn forward_pending(inner: &Arc<NodeInner>, recipient: &str, node: &str) {
    let Some(mesh) = inner.mesh() else { return };
    let Ok(pending) = inner.store.pending_for(recipient) else {
        return;
    };
    for m in &pending {
        if let Err(e) = mesh.send_to(node, &bus_payload(m, node)) {
            tracing::debug!(peer = %node, error = %e, "bus forward failed; stays pending");
            return;
        }
    }
}

// ----------------------------------------------------------------- the link

#[derive(Serialize, Deserialize)]
struct Hello {
    hello: NodeCert,
    #[serde(with = "aspen_wire::b64")]
    nonce: Vec<u8>,
    /// Absent on pre-servicing daemons → treated as 1.
    #[serde(default = "proto_one")]
    proto: u32,
    /// Certs for every additional mesh the sender is in (MESHES.md);
    /// `hello` is the primary. The receiver picks one for a mesh it shares.
    #[serde(default)]
    certs: Vec<NodeCert>,
    /// A renewal request (Part 2 §5.4), sent when the sender's certificate
    /// has expired so it can't link. The receiver answers with one frame,
    /// `{t: "renewed", cert}` or `{t: "renew_refused", reason}`, and
    /// closes; the sender installs the certificate and links again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    renew: Option<aspen_wire::identity::RenewRequest>,
    /// Not a link: the sender is about to be restored from a backup, and
    /// asks whether a node with its name is linked here now (`still_here`).
    /// The receiver answers `{t: "here", nonce, up}`, sealed, and closes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    here: bool,
}
fn proto_one() -> u32 {
    1
}

/// Run one authenticated link over a pair of text-frame channels. The
/// transport adapters (axum WS server side, tungstenite client side) bridge
/// to these channels; this function is transport-blind.
/// `kind`: `None` for a direct socket (dialed or inbound), `Some("relay:<url>")`
/// for a link over a relay session. Explicit, per link: a shared "pending"
/// slot keyed by peer let a direct dial that completed its handshake first
/// walk off with the kind a concurrent relay link had announced — and
/// then both sides disagreed about what they had (seen live 2026-09-09:
/// a direct link that died the millisecond it came up, every 30 s).
pub async fn run_link(
    inner: Arc<NodeInner>,
    out_tx: mpsc::UnboundedSender<String>,
    mut in_rx: mpsc::UnboundedReceiver<String>,
    kind: Option<String>,
    dialed: Option<&str>,
) -> Result<()> {
    let mesh = inner
        .mesh()
        .ok_or_else(|| anyhow!("this node has not joined a mesh"))?;

    // 1. Hello out.
    let my_nonce = aspen_wire::random::<32>().to_vec();
    let my_cert = mesh
        .my_cert()
        .ok_or_else(|| anyhow!("node identity has no certificate"))?;
    // An expired certificate can't link, so it asks for a new one in the
    // hello instead.
    let expired = my_cert
        .body()
        .is_some_and(|b| crate::mesh::now_secs() > b.not_after);
    let renew = if expired {
        Some(mesh.identity.renew_request(&my_cert.mesh, None)?)
    } else {
        None
    };
    let asked = renew.is_some();
    out_tx
        .send(serde_json::to_string(&Hello {
            hello: my_cert,
            nonce: my_nonce.clone(),
            proto: PROTOCOL,
            certs: mesh.extra_certs.read().unwrap().clone(),
            renew,
            here: false,
        })?)
        .map_err(|_| anyhow!("link closed before hello"))?;

    // 2. Hello in: verify the peer's cert against OUR trusted root. A
    // handshake that stalls (the other side gave up, a crossed attempt)
    // must not hold the peer's slot forever.
    let first = tokio::time::timeout(HANDSHAKE_TIMEOUT, in_rx.recv())
        .await
        .map_err(|_| anyhow!("handshake timed out waiting for the peer's hello"))?
        .ok_or_else(|| anyhow!("link closed before peer hello"))?;
    let peer_hello: Hello = serde_json::from_str(&first)?;
    // A renewal asked in the hello. A new certificate is sent back and the
    // link closes, so the peer links again with it. When the renewal
    // fails, a peer whose certificate still stands links as usual, and
    // one whose certificate doesn't is told why. A console asks while it
    // holds a version 1 certificate, which renews only on an upgraded mesh.
    if let Some(req) = &peer_hello.renew {
        let who = req.name.clone();
        let stands = peer_hello.hello.node == who && mesh.admits(&peer_hello.hello).is_ok();
        let upgraded = mesh.config.read().unwrap().directory.is_some();
        if !stands || upgraded {
            // Only a request its own key signed is remembered, so nobody
            // can have another machine refused.
            let signed = req.verify().is_ok();
            let known = mesh.refused_lately(&req.ed_public).filter(|_| signed);
            let again = known.is_some();
            let served = match known {
                Some(why) => Err(anyhow!("{why}")),
                None => serve_renew(&inner, req).await,
            };
            match served {
                Ok(cert) => {
                    tracing::info!(peer = %who, "renewed a certificate asked in a hello");
                    let _ = out_tx.send(json!({ "t": "renewed", "cert": cert }).to_string());
                    // Let the frame go out before the link closes.
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    bail!("renewed the certificate of '{who}{RENEWED_IT}");
                }
                Err(e) if !stands => {
                    if !again {
                        if !signed || mesh.note_refusal(&req.ed_public, &format!("{e:#}")) {
                            tracing::warn!(peer = %who, error = %e, "refused a renewal asked in a hello");
                        } else {
                            tracing::debug!(peer = %who, error = %e, "refused a renewal again");
                        }
                    }
                    let _ = out_tx.send(
                        json!({ "t": "renew_refused", "reason": format!("{e:#}") }).to_string(),
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    bail!("refused a renewal from '{who}': {e:#}");
                }
                Err(e) => {
                    tracing::info!(peer = %who, error = %e, "renewal not served; linking with the current certificate")
                }
            }
        }
    }
    // We asked for one: the next frame is the answer. A peer without Part
    // 2 ignores the request and goes on with the handshake.
    let mut held: Option<String> = None;
    if asked {
        let next = tokio::time::timeout(HANDSHAKE_TIMEOUT, in_rx.recv())
            .await
            .map_err(|_| anyhow!("handshake timed out waiting for a renewal"))?
            .ok_or_else(|| anyhow!("link closed before the renewal answer"))?;
        let v: Value = serde_json::from_str(&next).unwrap_or(Value::Null);
        match v.get("t").and_then(|t| t.as_str()) {
            Some("renewed") => {
                let cert: NodeCert = serde_json::from_value(v["cert"].clone())?;
                install_own_cert(&inner, &mesh, cert)?;
                bail!("{RENEWED}");
            }
            Some("renew_refused") => {
                let why = v["reason"].as_str().unwrap_or("no reason given").to_owned();
                mesh.note(&peer_hello.hello.node, |h| {
                    h.last_error = Some(format!("renewal refused: {why}"));
                    h.last_error_at = Some(crate::store::now_epoch());
                });
                bail!("renewal refused: {why}");
            }
            _ => held = Some(next),
        }
    }
    // Pick the peer's cert for a mesh we share (MESHES.md): the primary
    // `hello` first, then any extra; each verified against THAT mesh's
    // root. No shared mesh = no link.
    let mut offered: Vec<NodeCert> = vec![peer_hello.hello.clone()];
    offered.extend(peer_hello.certs.iter().cloned());
    let mut chosen: Option<(NodeCert, String)> = None;
    let mut last_err: Option<anyhow::Error> = None;
    for c in &offered {
        if mesh.root_for(&c.mesh).is_none() {
            continue;
        }
        // Signed by that mesh's root, still valid, not revoked (§5.4).
        match mesh.admits(c) {
            Ok(()) => {
                chosen = Some((c.clone(), c.mesh.clone()));
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let Some((peer_cert, link_mesh)) = chosen else {
        let who = peer_hello.hello.node.clone();
        let msg = match last_err {
            Some(e) => format!("cert from '{who}' does not verify against this mesh's root: {e}"),
            None => format!(
                "'{who}' is in mesh {} — this node is in {}",
                offered
                    .iter()
                    .map(|c| c.mesh.as_str())
                    .collect::<Vec<_>>()
                    .join("/"),
                mesh.mesh_names().join("/")
            ),
        };
        mesh.note(&who, |h| {
            h.last_error = Some(msg.clone());
            h.last_error_at = Some(crate::store::now_epoch());
        });
        bail!("{msg}");
    };
    // Sealed to the certificate's key, so only the node itself can read it.
    if peer_hello.here {
        let name = &peer_cert.node;
        let up = mesh.link_up(name)
            || mesh
                .relay_sessions
                .lock()
                .unwrap()
                .values()
                .any(|s| s.present.contains(name));
        let nonce = aspen_wire::b64::encode(&peer_hello.nonce);
        let answer = SealedEnvelope::seal(
            &mesh.identity,
            &peer_cert,
            json!({ "t": "here", "nonce": nonce, "up": up })
                .to_string()
                .as_bytes(),
        )?;
        let _ = out_tx.send(serde_json::to_string(&answer)?);
        // Let the frame go out before the link closes.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        return Ok(());
    }
    mesh.link_mesh
        .lock()
        .unwrap()
        .insert(peer_cert.node.clone(), link_mesh.clone());
    mesh.note(&peer_cert.node, |h| {
        h.fingerprint = Some(fingerprint(&peer_cert.ed_public));
    });
    if peer_hello.proto != PROTOCOL {
        let msg = format!(
            "peer '{}' speaks federation protocol {}, this node speaks {} — update the older side",
            peer_cert.node, peer_hello.proto, PROTOCOL
        );
        mesh.note(&peer_cert.node, |h| {
            h.last_error = Some(msg.clone());
            h.last_error_at = Some(crate::store::now_epoch());
        });
        bail!("{msg}");
    }
    if peer_cert.node == mesh.identity.node {
        bail!("peer presented this node's own name");
    }
    // A link that comes up admitted is trusted again (a renewed cert).
    mesh.untrusted.lock().unwrap().remove(&peer_cert.node);
    // Record a cert not on file, or a newer one (a renewal) for the same
    // keys. A revoked cert never gets here: `admits` refused it.
    if mesh
        .peer_cert(&peer_cert.node)
        .map(|c| (c.ed_public, c.root_sig, c.v2))
        != Some((
            peer_cert.ed_public.clone(),
            peer_cert.root_sig.clone(),
            peer_cert.v2.clone(),
        ))
    {
        // A valid root-signed cert we don't have on file yet — typical for a
        // peer met through the relay (the join bundle only carried the
        // certifier's). Certs are public facts: record it, in memory for
        // send_to (envelopes are sealed to the peer's cert) and on disk so
        // it is a known peer from now on (no dial URL: reached via relay or
        // inbound).
        tracing::info!(peer = %peer_cert.node, mesh = %link_mesh, "peer cert not on file; recording it (signature verified against the root or an issuer it vouches for)");
        {
            let primary = mesh.config.read().unwrap().mesh.clone();
            if link_mesh == primary {
                let mut cfg = mesh.config.write().unwrap();
                cfg.peers.retain(|p| p.cert.node != peer_cert.node);
                cfg.peers.push(crate::mesh::PeerConfig {
                    cert: peer_cert.clone(),
                    url: None,
                });
            } else {
                let mut ex = mesh.extra.write().unwrap();
                if let Some(cfg) = ex.iter_mut().find(|c| c.mesh == link_mesh) {
                    cfg.peers.retain(|p| p.cert.node != peer_cert.node);
                    cfg.peers.push(crate::mesh::PeerConfig {
                        cert: peer_cert.clone(),
                        url: None,
                    });
                }
            }
        }
        // A console peer (RELAY.md §11) lives only for its link: it is
        // never a configured peer on disk.
        if peer_cert.kind() != "console" {
            if let Some(dir) = inner.data_dir.as_deref() {
                if let Err(e) = crate::mesh::MeshFiles::new(dir).add_peer(peer_cert.clone(), None) {
                    tracing::warn!(peer = %peer_cert.node, error = %e, "could not persist peer cert");
                }
            }
        }
    }

    // 3. Prove key possession both ways: return their nonce sealed.
    let auth_out = SealedEnvelope::seal(
        &mesh.identity,
        &peer_cert,
        json!({ "t": "auth", "nonce": aspen_wire::b64::encode(&peer_hello.nonce) })
            .to_string()
            .as_bytes(),
    )?;
    out_tx
        .send(serde_json::to_string(&auth_out)?)
        .map_err(|_| anyhow!("link closed during auth"))?;

    let auth_frame = match held {
        Some(f) => f,
        None => tokio::time::timeout(HANDSHAKE_TIMEOUT, in_rx.recv())
            .await
            .map_err(|_| anyhow!("handshake timed out waiting for the peer's auth"))?
            .ok_or_else(|| anyhow!("link closed before peer auth"))?,
    };
    let env: SealedEnvelope = serde_json::from_str(&auth_frame)?;
    let payload: Value = serde_json::from_slice(&env.open(&mesh.identity, &peer_cert)?)?;
    if payload.get("t").and_then(|t| t.as_str()) != Some("auth")
        || payload.get("nonce").and_then(|n| n.as_str())
            != Some(aspen_wire::b64::encode(&my_nonce)).as_deref()
    {
        bail!("peer failed nonce proof");
    }

    mesh.link_certs
        .lock()
        .unwrap()
        .insert(peer_cert.node.clone(), peer_cert.clone());

    // 4. Link up. Kind: a relay link announced itself as pending; anything
    // else is direct (dialed or inbound). A direct link supersedes a relay
    // one — drop the relay-side channel so that session ends.
    let peer = peer_cert.node.clone();
    let kind = kind.unwrap_or_else(|| "direct".into());
    // Two locks, never nested: a `link_kind` guard alive in the condition
    // while `link_up` took `links` — against teardown's links → link_kind —
    // could deadlock two runtime workers and, with them, the daemon.
    let direct_already_up = kind != "direct"
        && mesh
            .link_kind
            .lock()
            .unwrap()
            .get(&peer)
            .is_some_and(|k| k == "direct")
        && mesh.link_up(&peer);
    if kind == "direct" {
        let sessions = mesh.relay_sessions.lock().unwrap();
        for s in sessions.values() {
            if s.peer_ins.lock().unwrap().remove(&peer).is_some() {
                tracing::info!(peer = %peer, "direct link supersedes the relay link");
            }
        }
    } else if direct_already_up {
        // A direct link already carries this peer: don't replace it.
        bail!("direct link already up; relay link not needed");
    }
    mesh.link_kind
        .lock()
        .unwrap()
        .insert(peer.clone(), kind.clone());
    *mesh
        .link_gen
        .lock()
        .unwrap()
        .entry(peer.clone())
        .or_insert(0) += 1;
    mesh.links
        .lock()
        .unwrap()
        .insert(peer.clone(), out_tx.clone());
    if let Some(key) = dialed {
        mesh.url_ok(key);
    }
    tracing::info!(peer = %peer, kind = %kind, "federation link up");
    // A peer that refused a call may answer it now (it may have updated).
    mesh.refused.lock().unwrap().remove(&peer);
    // A console links and leaves as its page opens and closes, so only
    // other nodes are measured.
    let is_node = !mesh.is_console(&peer);
    if is_node {
        let m = &inner.measure;
        m.count(
            &crate::measure::LINK_UP,
            &[crate::measure::via(Some(&kind))],
        );
        // Down since: unset while a link another one replaced still counts.
        let down = mesh
            .health
            .lock()
            .unwrap()
            .get(&peer)
            .filter(|h| h.last_down > h.last_up)
            .and_then(|h| h.last_down);
        if let Some(at) = down {
            m.since(&crate::measure::LINK_APART, &[], at);
        }
    }
    mesh.note(&peer, |h| {
        h.last_up = Some(crate::store::now_epoch());
        h.last_error = None;
        h.last_error_at = None;
    });
    let mut roster = roster_payload_for(&inner, mesh.mesh_of_peer(&peer).as_deref());
    cut_roster_for(&inner, &peer, &mut roster);
    let _ = mesh.send_to(&peer, &roster);
    // Anything pending for agents homed there can move now.
    let homed: Vec<String> = mesh
        .remote
        .lock()
        .unwrap()
        .get(&peer)
        .map(|v| v.iter().map(|a| a.name.clone()).collect())
        .unwrap_or_default();
    for name in homed {
        inner.tick_delivery(&name);
    }

    // 5. Steady state.
    let mut why = "closed";
    let result = link_loop(&inner, &mesh, &peer, &peer_cert, &mut in_rx, &mut why).await;

    // 6. Teardown (only if the registered link is still ours).
    let ours = {
        let mut links = mesh.links.lock().unwrap();
        let ours = links.get(&peer).is_some_and(|tx| tx.same_channel(&out_tx));
        if ours {
            links.remove(&peer);
        }
        ours
    };
    if ours {
        mesh.link_certs.lock().unwrap().remove(&peer);
    }
    if ours {
        mesh.link_kind.lock().unwrap().remove(&peer);
    }
    if !ours {
        // Superseded (a direct link replaced this relay link): nothing else
        // to tear down — the live link's state stays.
        return result;
    }
    // A direct link that dropped: fall back to any relay where the peer is
    // present (lower name starts it; the peer's side does the same).
    // A console always dials us (RELAY.md §11), so no fallback to one.
    if kind == "direct" && mesh.identity.node.as_str() < peer.as_str() && !mesh.is_console(&peer) {
        // Decide before taking the sessions lock: `relay_link_allowed`
        // reads presence under that same lock (v0.43.0 held it here and
        // deadlocked every node whose direct link to a peer dropped).
        let pick = mesh
            .preferred_relay_for(&peer)
            .filter(|url| mesh.relay_link_allowed(url, &peer));
        if let Some(url) = pick {
            let sessions = mesh.relay_sessions.lock().unwrap();
            if let Some(s) = sessions.get(&url) {
                start_relay_link(&inner, &peer, &url, &s.tx, &s.peer_ins);
                tracing::info!(peer = %peer, relay = %url, "direct link lost; falling back to relay");
            }
        }
    }
    let last = mesh.remote.lock().unwrap().remove(&peer);
    let hosted: Vec<String> = last
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a.live && a.hosted)
        .map(|a| a.name)
        .collect();
    // A crash says nothing: the agents its last roster had live under a
    // host are most likely still running. A stopping node's `kept` list,
    // already recorded, stands.
    if !hosted.is_empty() {
        mesh.no_node
            .lock()
            .unwrap()
            .entry(peer.clone())
            .or_insert(hosted);
    }
    mesh.link_mesh.lock().unwrap().remove(&peer);
    // Consumers of subscriptions served over this link learn immediately
    // (their channel closes) rather than waiting on silence.
    mesh.remote_subs
        .lock()
        .unwrap()
        .retain(|_, (served_by, _)| served_by != &peer);
    tracing::info!(peer = %peer, "federation link down");
    if is_node {
        inner.measure.count(
            &crate::measure::LINK_DOWN,
            &[crate::measure::via(Some(&kind)), why],
        );
    }
    mesh.note(&peer, |h| h.last_down = Some(crate::store::now_epoch()));
    if is_node {
        crate::apart::closed(&inner, &peer);
    }
    // Pending mail for agents homed there takes the mailbox from now on —
    // don't wait for the periodic tick.
    for r in inner.store.pending_recipients().unwrap_or_default() {
        if crate::addr::node_of(&r) == Some(peer.as_str()) {
            inner.tick_delivery(&r);
        }
    }
    result
}

async fn link_loop(
    inner: &Arc<NodeInner>,
    mesh: &Arc<MeshState>,
    peer: &str,
    peer_cert: &NodeCert,
    in_rx: &mut mpsc::UnboundedReceiver<String>,
    // Why it ended, for the measurements: `closed` unless set here.
    ended: &mut &'static str,
) -> Result<()> {
    let mut reasm = Reassembler::default();
    loop {
        // Liveness for every link kind (RELAY.md §8): a live peer sends a
        // roster every 10s, so silence past LINK_SILENCE_SECS means the
        // peer is gone (laptop sleep, a relay that replaced the socket)
        // and the link must come down so the dialer tries again.
        // A peer whose certificate stopped standing (revoked, expired)
        // loses its link within one tick (Part 2 §5.4: within 60 s).
        let since = std::time::Instant::now();
        let frame = loop {
            if let Some(why) = mesh.untrusted.lock().unwrap().get(peer).cloned() {
                *ended = "untrusted";
                bail!("{why}; closing the link");
            }
            // Taken off the map (`peers remove`, leaving the mesh): stop.
            if !mesh.link_up(peer) {
                *ended = "removed";
                bail!("link removed here; closing it");
            }
            match tokio::time::timeout(std::time::Duration::from_secs(5), in_rx.recv()).await {
                Ok(f) => break f,
                Err(_) if since.elapsed().as_secs() >= LINK_SILENCE_SECS => {
                    *ended = "silent";
                    bail!("link silent for {LINK_SILENCE_SECS}s; closing so it is redialed")
                }
                Err(_) => {}
            }
        };
        let Some(frame) = frame else { break };
        // A piece of a bigger frame (RELAY.md §12): wait for the rest.
        let Some(frame) = reasm.feed(frame) else {
            continue;
        };
        // A hello on a live link: the peer started over (its process
        // restarted) and is asking for a fresh handshake. Take this link
        // down; presence or the dial loop brings a new one up.
        if serde_json::from_str::<Hello>(&frame).is_ok() {
            *ended = "restarted";
            bail!("peer sent a new hello on a live link; closing so it is redialed");
        }
        let env: SealedEnvelope = match serde_json::from_str(&frame) {
            Ok(e) => e,
            Err(e) => {
                tracing::warn!(peer, error = %e, "unparseable federation frame skipped");
                continue;
            }
        };
        let payload: Value = match env
            .open(&mesh.identity, peer_cert)
            .and_then(|b| Ok(serde_json::from_slice(&b)?))
        {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(peer, error = %e, "envelope rejected");
                continue;
            }
        };
        match payload.get("t").and_then(|t| t.as_str()).unwrap_or("") {
            // A notice raised on a peer (NOTIFICATIONS.md §6): pushed to
            // every device subscribed HERE that asked for its kind — the
            // operator subscribes on the one node they talk to, and the
            // mesh brings the rest of the fleet's notices to it.
            "notice" if !mesh.is_console(peer) => {
                if let Some(n) = payload.get("notice") {
                    // The link was written on the raising node with the
                    // local name; from here that agent is `name@node`.
                    let mut n = n.clone();
                    if let Some(link) = n.get("link").and_then(|l| l.as_str()) {
                        if let Some(rest) = link.strip_prefix("/session/") {
                            if crate::addr::node_of(rest).is_none() {
                                n["link"] = json!(format!("/session/{rest}@{peer}"));
                            }
                        }
                    }
                    crate::push::send_for_notice(inner, &n);
                }
            }
            "bus" if !mesh.allows(peer, Capability::Control) => {
                tracing::info!(peer, "bus row from an observe-only peer dropped");
            }
            "bus" => {
                let uuid = payload.get("uuid").and_then(|u| u.as_str()).unwrap_or("");
                let sender = payload
                    .get("sender")
                    .and_then(|s| s.as_str())
                    .unwrap_or("?");
                // A node speaks only for itself (PROPOSALS-2026-12-I Part 2
                // §5.2): the sender is qualified with the peer it came
                // from, and a row claiming another node's sender is refused.
                let Some(sender) = bus_sender(mesh, sender, peer) else {
                    refuse_bus_row(inner, peer, sender, uuid, "link");
                    let _ = mesh.send_to(peer, &json!({ "t": "bus_ack", "uuid": uuid }));
                    continue;
                };
                let recipient = arriving_for(
                    inner,
                    payload
                        .get("recipient")
                        .and_then(|s| s.as_str())
                        .unwrap_or(""),
                    &mesh.identity.node,
                );
                let recipient = recipient.as_str();
                let inserted = inner.store.insert_federated(
                    uuid,
                    &sender,
                    recipient,
                    payload
                        .get("to_display")
                        .and_then(|s| s.as_str())
                        .unwrap_or(""),
                    payload
                        .get("urgency")
                        .and_then(|s| s.as_str())
                        .unwrap_or("normal"),
                    payload.get("body").and_then(|s| s.as_str()).unwrap_or(""),
                    payload.get("thread").and_then(|s| s.as_str()),
                    payload.get("record_ref").and_then(|s| s.as_str()),
                    payload.get("created_at").and_then(|c| c.as_f64()),
                );
                match inserted {
                    Ok(_) => {
                        inner.tick_delivery(recipient);
                        let _ = mesh.send_to(peer, &json!({ "t": "bus_ack", "uuid": uuid }));
                    }
                    Err(e) => tracing::warn!(peer, error = %e, "federated insert failed"),
                }
            }
            "bus_ack" => {
                if let Some(uuid) = payload.get("uuid").and_then(|u| u.as_str()) {
                    let _ = inner
                        .store
                        .mark_delivered_by_uuid(uuid, &format!("federated:{peer}"));
                    // Acked over the link: the mailbox hand-off record is
                    // done with too (it only grew; the 2026-10 quality pass).
                    mesh.mailed.lock().unwrap().remove(uuid);
                }
            }
            // A console's link keepalive (RELAY.md §8): its socket-level
            // ping is answered by the relay and never reaches us, so the
            // console also sends this sealed frame every 20s. Any inbound
            // frame resets the silence timer above; nothing else to do.
            "ping" => {}
            "roster" => {
                let agents: Vec<RemoteAgent> = payload
                    .get("agents")
                    .and_then(|a| serde_json::from_value(a.clone()).ok())
                    .unwrap_or_default();
                let names: Vec<String> = agents.iter().map(|a| a.name.clone()).collect();
                mesh.remote.lock().unwrap().insert(peer.to_owned(), agents);
                // A stopping node names the agents it leaves running.
                let kept: Vec<String> = payload
                    .get("kept")
                    .and_then(|k| serde_json::from_value(k.clone()).ok())
                    .unwrap_or_default();
                if kept.is_empty() {
                    mesh.no_node.lock().unwrap().remove(peer);
                } else {
                    mesh.no_node.lock().unwrap().insert(peer.to_owned(), kept);
                }
                if let Some(h) = payload.get("host").and_then(|h| {
                    serde_json::from_value::<crate::hoststats::HostSample>(h.clone()).ok()
                }) {
                    inner.host.record(peer, h);
                }
                if let Some(list) = payload.get("signin").and_then(|v| {
                    serde_json::from_value::<Vec<crate::signin::SignInStatus>>(v.clone()).ok()
                }) {
                    inner.signin.record(peer, list);
                }
                if let Some(list) = payload.get("runtimes").and_then(|v| {
                    serde_json::from_value::<Vec<crate::runtimes::RuntimeStatus>>(v.clone()).ok()
                }) {
                    inner.runtimes.record(peer, list);
                }
                {
                    let v = payload
                        .get("version")
                        .and_then(|x| x.as_str())
                        .map(str::to_owned);
                    let s = payload
                        .get("sha")
                        .and_then(|x| x.as_str())
                        .map(str::to_owned);
                    let svc = payload.get("servicing").cloned();
                    let has_root = payload.get("has_root").and_then(|b| b.as_bool());
                    take_trust(inner, mesh, peer, &payload);
                    let certs_v2 = payload.get("certs_v2").and_then(|b| b.as_bool()) == Some(true);
                    let sync2_seen = payload.get("sync").and_then(|v| v.as_u64()).unwrap_or(1) >= 2;
                    let serves: Option<Vec<String>> = payload
                        .get("serves")
                        .and_then(|v| serde_json::from_value(v.clone()).ok());
                    if let Some(ca) = payload.get("tls_ca").and_then(|c| {
                        serde_json::from_value::<aspen_wire::identity::TlsCa>(c.clone()).ok()
                    }) {
                        if mesh.tls_ca_of(&ca.mesh).as_ref() != Some(&ca) {
                            match inner
                                .data_dir
                                .as_deref()
                                .map(crate::mesh::MeshFiles::new)
                                .map(|f| f.set_tls_ca(&ca))
                            {
                                Some(Ok(_)) => {
                                    mesh.set_tls_ca(&ca);
                                    tracing::info!(peer, mesh = %ca.mesh, "learned the mesh TLS CA");
                                }
                                Some(Err(e)) => {
                                    tracing::warn!(peer, error = %e, "ignoring a TLS CA that does not verify")
                                }
                                None => {}
                            }
                        }
                    }
                    let adv: Option<Advertised> = payload
                        .get("advertised")
                        .and_then(|a| serde_json::from_value(a.clone()).ok());
                    if let Some(a) = &adv {
                        let dialed = mesh
                            .peers()
                            .iter()
                            .any(|p| p.cert.node == peer && p.url.is_some());
                        let joined: Vec<String> = payload
                            .get("joined_relays")
                            .and_then(|j| serde_json::from_value(j.clone()).ok())
                            .unwrap_or_default();
                        // Its own relay's addresses, and other names of
                        // relays it's already on: nothing to learn.
                        let mine = advertised(inner).relay_urls;
                        let mut known: Vec<String> = a
                            .relay_urls
                            .iter()
                            .chain(&joined)
                            .filter(|u| mesh.relay_known(u, &mine))
                            .cloned()
                            .collect();
                        known.extend(mine);
                        merge_peer_relays(
                            &mut mesh.discovered_relays.lock().unwrap(),
                            peer,
                            &a.relay_urls,
                            &joined,
                            dialed,
                            &known,
                            &mesh.relay_urls(),
                        );
                    }
                    // Project state (Proposal J §4.3): a peer that sends a
                    // project map is pulled project by project, only where
                    // a digest differs. An older node is pulled whole
                    // tables, as before, only when it is the mesh owner's.
                    let sync2 = payload.get("sync").and_then(|v| v.as_u64()).unwrap_or(1) >= 2;
                    if sync2 {
                        let theirs: Vec<(String, String)> = payload
                            .get("projects")
                            .and_then(|m| m.as_object())
                            .map(|m| {
                                m.iter()
                                    .filter_map(|(k, v)| {
                                        v.as_str().map(|d| (k.clone(), d.to_owned()))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        crate::holders::note_peer_map(
                            peer,
                            theirs.iter().map(|(id, _)| id.clone()),
                        );
                        if let Some(d) = payload.get("desks").and_then(|m| m.as_object()) {
                            let desks: Vec<(String, String)> = d
                                .iter()
                                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())))
                                .collect();
                            if !desks.is_empty() {
                                let inner2 = inner.clone();
                                let peer2 = peer.to_owned();
                                let link_mesh =
                                    mesh.mesh_of_peer(peer).unwrap_or_else(|| mesh.mesh_name());
                                tokio::spawn(async move {
                                    sync_desks_from(&inner2, &peer2, &link_mesh, desks).await;
                                });
                            }
                        }
                        if !theirs.is_empty() {
                            let inner2 = inner.clone();
                            let peer2 = peer.to_owned();
                            let link_mesh =
                                mesh.mesh_of_peer(peer).unwrap_or_else(|| mesh.mesh_name());
                            tokio::spawn(async move {
                                sync_projects_from(&inner2, &peer2, &link_mesh, theirs).await;
                            });
                        }
                    }
                    let whole = !sync2 && crate::authz::MergeGate::for_peer(inner, peer).trusted();
                    if let Some(d) = payload
                        .get("boards_digest")
                        .and_then(|d| d.as_str())
                        .filter(|_| whole)
                    {
                        if d != inner.store.boards_digest() {
                            let inner2 = inner.clone();
                            let peer2 = peer.to_owned();
                            tokio::spawn(async move {
                                sync_boards_from(&inner2, &peer2).await;
                            });
                        }
                    }
                    if let Some(d) = payload
                        .get("project_files_digest")
                        .and_then(|d| d.as_str())
                        .filter(|_| whole)
                    {
                        if d != inner.store.project_files_digest() {
                            let inner2 = inner.clone();
                            let peer2 = peer.to_owned();
                            tokio::spawn(async move {
                                sync_project_files_from(&inner2, &peer2).await;
                            });
                        }
                    }
                    if let Some(d) = payload
                        .get("work_digest")
                        .and_then(|d| d.as_str())
                        .filter(|_| whole)
                    {
                        if d != inner.store.work_digest() {
                            let inner2 = inner.clone();
                            let peer2 = peer.to_owned();
                            tokio::spawn(async move {
                                sync_work_from(&inner2, &peer2).await;
                            });
                        }
                    }
                    if let Some(d) = payload.get("skills_digest").and_then(|d| d.as_str()) {
                        if d != inner.store.skills_digest() {
                            let inner2 = inner.clone();
                            let peer2 = peer.to_owned();
                            tokio::spawn(async move {
                                sync_skills_from(&inner2, &peer2).await;
                            });
                        }
                    }
                    if let Some(d) = payload.get("templates_digest").and_then(|d| d.as_str()) {
                        if d != inner.store.templates_digest() {
                            let inner2 = inner.clone();
                            let peer2 = peer.to_owned();
                            tokio::spawn(async move {
                                sync_templates_from(&inner2, &peer2).await;
                            });
                        }
                    }
                    if let Some(d) = payload
                        .get("harness_defaults_digest")
                        .and_then(|d| d.as_str())
                    {
                        if d != inner.store.harness_defaults_digest() {
                            let inner2 = inner.clone();
                            let peer2 = peer.to_owned();
                            tokio::spawn(async move {
                                sync_harness_defaults_from(&inner2, &peer2).await;
                            });
                        }
                    }
                    if let Some(m) = payload.get("memory").and_then(|m| m.as_object()) {
                        if let Some(mine) = crate::memory::roster_digests(inner) {
                            for (key, d) in m {
                                if mine.get(key).is_some() && mine.get(key) != Some(d) {
                                    let inner2 = inner.clone();
                                    let peer2 = peer.to_owned();
                                    let key2 = key.clone();
                                    tokio::spawn(async move {
                                        crate::memory::sync_from(&inner2, &peer2, &key2).await;
                                    });
                                }
                            }
                        }
                    }
                    if let Some(d) = payload.get("plugins_digest").and_then(|d| d.as_str()) {
                        if d != inner.store.plugin_registry_digest() {
                            let inner2 = inner.clone();
                            let peer2 = peer.to_owned();
                            tokio::spawn(async move {
                                sync_plugin_registry_from(&inner2, &peer2).await;
                            });
                        }
                    }
                    mesh.note(peer, |h| {
                        h.last_roster = Some(crate::store::now_epoch());
                        if has_root.is_some() {
                            h.has_root = has_root;
                        }
                        h.certs_v2 = Some(certs_v2);
                        h.sync2 = Some(sync2_seen);
                        h.serves = serves;
                        if adv.is_some() {
                            h.advertised = adv;
                        }
                        if v.is_some() {
                            h.version = v;
                        }
                        if s.is_some() {
                            h.sha = s;
                        }
                        if let Some(svc) = &svc {
                            let g =
                                |k: &str| svc.get(k).and_then(|x| x.as_str()).map(str::to_owned);
                            h.update_available = g("available");
                            h.service_state = g("state");
                            h.service_detail = g("state_detail");
                            h.policy = g("policy");
                            h.inventory = svc.get("inventory").cloned().filter(|v| !v.is_null());
                            h.last_outcome =
                                svc.get("last_outcome").cloned().filter(|v| !v.is_null());
                        }
                    });
                }
                // Channel members from before scoped names (`main@node`)
                // can only be resolved once we see that node's roster.
                let _ = inner.store.heal_legacy_remote_members(peer, &names);
                // New addresses may have arrived: dialers for peers we can
                // now reach directly, clients for relays peers host.
                ensure_dialers(inner.clone());
                for name in names {
                    // Remote keys are addressed here as key@node; a bare
                    // key can also be homed there (delivery finds it).
                    inner.tick_delivery(&format!("{name}@{peer}"));
                    inner.tick_delivery(&name);
                }
            }
            "update_hint" => {
                // A hint, never authority: we check the channel ourselves.
                if let Some(v) = payload.get("version").and_then(|v| v.as_str()) {
                    crate::servicing::on_hint(inner, v);
                }
            }
            "api_req" => {
                // Serve the peer's console. Spawned: ops like spawn/revive
                // take seconds and must not stall the link.
                let id = payload
                    .get("id")
                    .and_then(|i| i.as_str())
                    .unwrap_or("")
                    .to_owned();
                let op = payload
                    .get("op")
                    .and_then(|o| o.as_str())
                    .unwrap_or("")
                    .to_owned();
                let agent = payload
                    .get("agent")
                    .and_then(|a| a.as_str())
                    .unwrap_or("")
                    .to_owned();
                let body = payload.get("body").cloned().unwrap_or(Value::Null);
                let inner = inner.clone();
                let mesh = mesh.clone();
                let peer = peer.to_owned();
                // The authorization table (authz.rs, PROPOSALS-2026-12-I
                // Part 2 §5.3): what this op needs, checked for the caller
                // the link proves before dispatch. An op with no entry is
                // refused. Spawn and trust from a peer are on the fleet
                // trail.
                let caller = crate::caller::for_peer(&inner, &peer, mesh.is_console(&peer));
                let need = crate::authz::op_need(&op);
                let verdict = match need {
                    None => Err(format!("forbidden: unknown op '{op}'")),
                    Some(n) => {
                        // What it is about, for the role check (T5); the
                        // mesh's owner passes every project entry.
                        let about = if caller.mesh_owner {
                            crate::authz::About::default()
                        } else if !agent.is_empty() {
                            crate::authz::about_agent(&inner, &agent)
                        } else {
                            ["project", "id", "board"]
                                .iter()
                                .find_map(|k| body.get(*k).and_then(|v| v.as_str()))
                                .map(crate::authz::About::project)
                                .unwrap_or_default()
                        };
                        crate::authz::allowed_about(&inner, n, &caller, &about)
                    }
                };
                if let Err(e) = verdict {
                    let reply = json!({ "t": "api_res", "id": id, "ok": false, "error": e });
                    let _ = mesh.send_as(&peer, &op, &reply);
                    continue;
                }
                let need = need.expect("checked above");
                if matches!(need.class, Capability::Spawn | Capability::Trust) {
                    let _ = inner.store.record_event(
                        "node",
                        "remote_control",
                        json!({ "peer": peer, "mesh": mesh.mesh_of_peer(&peer), "op": op, "agent": agent, "by": caller.by() }),
                    );
                }
                tokio::spawn(async move {
                    // What a trust-class op was asked, for its notice.
                    let asked = need.trust().then(|| body.clone());
                    // Exposure (MESHES.md): a peer sees and acts on only what
                    // its mesh is allowed to; checked before and after.
                    let peer_mesh = mesh.mesh_of_peer(&peer).unwrap_or_else(|| mesh.mesh_name());
                    // The caller is the peer node, speaking for its owner
                    // (PROPOSALS-2026-12-I Part 2 §5.2), or a console, whose
                    // op is served here for the console's person.
                    let res = match exposure_precheck(&inner, &peer_mesh, &op, &agent, &body) {
                        Err(e) => Err(e),
                        Ok(()) => crate::caller::scope(
                            caller.clone(),
                            serve_api_req(&inner, &peer, &op, &agent, body),
                        )
                        .await
                        .map(|v| exposure_filter(&inner, &peer_mesh, &op, v)),
                    };
                    if let (Ok(answer), Some(asked)) = (&res, &asked) {
                        crate::authz::trust_done(&inner, &caller, &op, &agent, None, asked, answer);
                    }
                    let reply = match res {
                        Ok(body) => json!({ "t": "api_res", "id": id, "ok": true, "body": body }),
                        Err(e) => {
                            json!({ "t": "api_res", "id": id, "ok": false, "error": e.to_string() })
                        }
                    };
                    let _ = mesh.send_as(&peer, &op, &reply);
                });
            }
            "api_res" => {
                if let Some(id) = payload.get("id").and_then(|i| i.as_str()) {
                    if let Some(tx) = mesh.pending_api.lock().unwrap().remove(id) {
                        let _ = tx.send(payload);
                    }
                }
            }
            "sub" => {
                let id = payload
                    .get("id")
                    .and_then(|i| i.as_str())
                    .unwrap_or("")
                    .to_owned();
                let agent = payload
                    .get("agent")
                    .and_then(|a| a.as_str())
                    .unwrap_or("")
                    .to_owned();
                // What changes here (feed.rs), for a console or a node.
                if agent == crate::feed::SUB || agent == crate::feed::SUB_HERE {
                    let caller = crate::caller::for_peer(inner, peer, mesh.is_console(peer));
                    let may = crate::authz::op_need("needs").is_some_and(|n| {
                        crate::authz::allowed_about(inner, n, &caller, &Default::default()).is_ok()
                    });
                    if !may {
                        let _ = mesh.send_to(
                            peer,
                            &json!({ "t": "sub_end", "id": id, "reason": "forbidden" }),
                        );
                        continue;
                    }
                    let (inner, mesh2) = (inner.clone(), mesh.clone());
                    let (peer, id2) = (peer.to_owned(), id.clone());
                    let task = tokio::spawn(async move {
                        let mut feed = crate::feed::watch(&inner, agent == crate::feed::SUB).await;
                        while let Some(ev) = feed.next().await {
                            let frame = json!({ "t": "ev", "id": id2, "ev": ev });
                            if mesh2.send_to(&peer, &frame).is_err() {
                                break;
                            }
                        }
                        let _ = mesh2.send_to(&peer, &json!({ "t": "sub_end", "id": id2 }));
                        mesh2.served_subs.lock().unwrap().remove(&id2);
                    });
                    mesh.served_subs.lock().unwrap().insert(id, task);
                    continue;
                }
                // A console peer may ask for an agent homed on another
                // node (`bare@node`): subscribe there on its behalf and
                // relay the frames (RELAY.md §11).
                if inner.live(&agent).is_none() {
                    if let Some((bare, home)) = agent
                        .rsplit_once('@')
                        .filter(|(_, h)| mesh.peers().iter().any(|p| p.cert.node == *h))
                    {
                        let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
                        let up_id = uuid::Uuid::new_v4().to_string();
                        mesh.remote_subs
                            .lock()
                            .unwrap()
                            .insert(up_id.clone(), (home.to_owned(), tx));
                        if mesh
                            .send_to(home, &json!({ "t": "sub", "id": up_id, "agent": bare }))
                            .is_err()
                        {
                            mesh.remote_subs.lock().unwrap().remove(&up_id);
                            let _ = mesh.send_to(peer, &json!({ "t": "sub_end", "id": id, "reason": format!("no live link to {home}") }));
                            continue;
                        }
                        let mesh2 = mesh.clone();
                        let peer2 = peer.to_owned();
                        let id2 = id.clone();
                        let home2 = home.to_owned();
                        let up_id2 = up_id.clone();
                        let task = tokio::spawn(async move {
                            while let Some(f) = rx.recv().await {
                                let t = f.get("t").and_then(|t| t.as_str()).unwrap_or("");
                                if t == "sub_end" {
                                    break;
                                }
                                if mesh2.send_to(&peer2, &json!({ "t": "ev", "id": id2, "ev": f.get("ev").cloned().unwrap_or(Value::Null) })).is_err() {
                                    break;
                                }
                            }
                            mesh2.remote_subs.lock().unwrap().remove(&up_id2);
                            let _ = mesh2.send_to(&home2, &json!({ "t": "unsub", "id": up_id2 }));
                            let _ = mesh2.send_to(&peer2, &json!({ "t": "sub_end", "id": id2 }));
                        });
                        mesh.served_subs.lock().unwrap().insert(id.clone(), task);
                        continue;
                    }
                }
                let Some(sess) = inner.live(&agent) else {
                    let _ = mesh.send_to(
                        peer,
                        &json!({ "t": "sub_end", "id": id, "reason": "no such live agent" }),
                    );
                    continue;
                };
                let mut rx = sess.events.subscribe();
                let mesh2 = mesh.clone();
                let peer2 = peer.to_owned();
                let id2 = id.clone();
                let task = tokio::spawn(async move {
                    loop {
                        match rx.recv().await {
                            Ok(ev) => {
                                let Ok(ev_json) = serde_json::to_value(&ev) else {
                                    continue;
                                };
                                if mesh2
                                    .send_to(
                                        &peer2,
                                        &json!({ "t": "ev", "id": id2, "ev": ev_json }),
                                    )
                                    .is_err()
                                {
                                    break;
                                }
                                if matches!(ev, aspen_core::SessionEvent::Exited { .. }) {
                                    break;
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(_) => break,
                        }
                    }
                    let _ = mesh2.send_to(&peer2, &json!({ "t": "sub_end", "id": id2 }));
                    mesh2.served_subs.lock().unwrap().remove(&id2);
                });
                mesh.served_subs.lock().unwrap().insert(id, task);
            }
            "unsub" => {
                if let Some(id) = payload.get("id").and_then(|i| i.as_str()) {
                    if let Some(task) = mesh.served_subs.lock().unwrap().remove(id) {
                        task.abort();
                    }
                }
            }
            "ev" | "sub_end" => {
                if let Some(id) = payload.get("id").and_then(|i| i.as_str()) {
                    let is_end = payload.get("t").and_then(|t| t.as_str()) == Some("sub_end");
                    let dead = {
                        let subs = mesh.remote_subs.lock().unwrap();
                        subs.get(id)
                            .map(|(_, tx)| tx.send(payload.clone()).is_err())
                    };
                    if dead != Some(false) || is_end {
                        mesh.remote_subs.lock().unwrap().remove(id);
                        // Also one from before the link was made again,
                        // which the peer would serve for good.
                        if !is_end {
                            let _ = mesh.send_to(peer, &json!({ "t": "unsub", "id": id }));
                        }
                    }
                }
            }
            other => tracing::debug!(peer, other, "unknown federation payload ignored"),
        }
    }
    Ok(())
}

/// Execute a peer console's request against this node. The op vocabulary
/// mirrors the local REST API; every op is scoped to one named agent.
/// Refuse before dispatch what a peer's mesh may not touch: a local agent
/// in an unexposed repo; a spawn into one; mesh-wide tables from a mesh
/// that is not the primary (boards, plugins, templates, memory never
/// cross meshes). With one mesh nothing is filtered.
fn exposure_precheck(
    inner: &Arc<NodeInner>,
    peer_mesh: &str,
    op: &str,
    agent: &str,
    body: &Value,
) -> Result<()> {
    let Some(mesh) = inner.mesh() else {
        return Ok(());
    };
    // An op about one project is answered only on a link of the project's
    // own mesh (Proposal J §4.1).
    let project_op = matches!(
        op,
        "project_pull"
            | "desk_pull"
            | "project_replica_offsets"
            | "project_replica_append"
            | "project_transcripts"
            | "project_transcript"
            | "project_blob"
            | "join_has"
            | "project_activity"
            | "project_answers"
            | "project_goal"
            | "project_ask"
            | "project_code"
            | "project_code_read"
            | "project_code_read_for"
            | "project_links"
            | "project_link_add"
            | "project_link_update"
            | "project_link_remove"
            | "project_link_act"
    );
    if project_op {
        let id = body
            .get("project")
            .or_else(|| body.get("id"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if let Some(pm) = crate::boards::project_mesh(inner, id) {
            if pm != peer_mesh {
                return Err(anyhow!("{op}: that project isn't in mesh '{peer_mesh}'"));
            }
        }
    }
    if !mesh.is_multi() {
        return Ok(());
    }
    let primary = mesh.mesh_name();
    if peer_mesh != primary
        && !project_op
        && matches!(
            op,
            "boards"
                | "project_files"
                | "project_work"
                | "plugin_registry"
                | "plugins_sync"
                | "plugins_registry_view"
                | "plugins_status"
                | "tls_csr"
                | "templates"
                | "skills"
                | "template_spawn"
                | "memory_files"
                | "memory_conflicts"
                | "memory_resolve"
                | "inbox_read"
                | "operator_mail"
                | "mail_read"
                | "dm_pairs"
                | "dm_log"
                | "link_add"
                | "link_del"
                | "node_update"
                | "node_update_cancel"
                | "node_update_policy"
                | "node_settings"
                | "node_settings_set"
                | "node_backup"
                | "node_backup_set"
                | "node_backup_now"
                | "node_backup_work"
                | "node_backup_open"
                | "node_backup_plan"
                | "node_backup_restore"
                | "node_backup_close"
                | "node_backup_keep"
                | "node_evacuate"
                | "adoption"
                | "adoptions"
                | "node_logs"
                | "speech"
                | "speech_say"
                | "speech_drop"
                | "signin_status"
                | "signin_check"
                | "signin_start"
                | "signin_code"
                | "signin_cancel"
                | "runtime_status"
                | "runtime_check"
                | "runtime_update"
                | "runtime_again"
                | "runtime_dismiss"
                | "machine_notices"
                | "machine_notice_post"
                | "machine_notice_retract"
        )
    {
        return Err(anyhow!(
            "{op}: mesh-wide state and node servicing belong to this node's primary mesh"
        ));
    }
    if !agent.is_empty() && !crate::node::agent_exposed(inner, agent, peer_mesh) {
        return Err(anyhow!("@{agent} is not exposed to mesh '{peer_mesh}'"));
    }
    if matches!(
        op,
        "spawn"
            | "node_sessions"
            | "session_preview"
            | "node_repo_skip"
            | "node_repo_rename"
            | "node_repo_forget"
            | "worktree_add"
            | "worktree_remove"
            | "move_repo"
            | "move_repo_plan"
    ) {
        if let Some(r) = body
            .get("repo")
            .or_else(|| body.get("path"))
            .and_then(|r| r.as_str())
        {
            let path = crate::node::normalize_repo(std::path::Path::new(r));
            if !crate::node::repo_exposed(inner, &path, peer_mesh) {
                return Err(anyhow!("{r} is not exposed to mesh '{peer_mesh}'"));
            }
        }
    }
    Ok(())
}

/// Drop from a response what a peer's mesh may not see: repo rows and
/// anything tagged with an unexposed agent.
fn exposure_filter(inner: &Arc<NodeInner>, peer_mesh: &str, op: &str, v: Value) -> Value {
    let Some(mesh) = inner.mesh() else { return v };
    if !mesh.is_multi() {
        return v;
    }
    let agent_ok = |item: &Value| -> bool {
        for k in ["agent", "of_agent", "name"] {
            if let Some(a) = item.get(k).and_then(|a| a.as_str()) {
                if op == "node_repos" || op == "node_discover" {
                    break;
                }
                return crate::node::agent_exposed(inner, a, peer_mesh);
            }
        }
        true
    };
    let repo_ok = |item: &Value| -> bool {
        match item.get("path").and_then(|p| p.as_str()) {
            Some(p) => crate::node::repo_exposed(inner, std::path::Path::new(p), peer_mesh),
            None => true,
        }
    };
    match (op, v) {
        ("node_repos" | "node_discover", Value::Array(items)) => {
            Value::Array(items.into_iter().filter(|i| repo_ok(i)).collect())
        }
        ("fleet_activities" | "usage" | "adoptions", Value::Array(items)) => {
            Value::Array(items.into_iter().filter(|i| agent_ok(i)).collect())
        }
        ("history", mut v) => {
            for k in ["events", "messages"] {
                if let Some(Value::Array(items)) = v.get(k).cloned() {
                    v[k] = Value::Array(items.into_iter().filter(|i| agent_ok(i)).collect());
                }
            }
            v
        }
        ("needs", mut v) => {
            for k in ["prompts", "adoptions"] {
                if let Some(Value::Array(items)) = v.get(k).cloned() {
                    v[k] = Value::Array(items.into_iter().filter(|i| agent_ok(i)).collect());
                }
            }
            // Operator mail and memory conflicts are this operator's.
            v["inbox"] = json!([]);
            v["memory"] = json!([]);
            v
        }
        ("notices", mut v) => {
            if let Some(Value::Array(items)) = v.get("notices").cloned() {
                v["notices"] = Value::Array(items.into_iter().filter(|i| agent_ok(i)).collect());
            }
            v
        }
        (_, v) => v,
    }
}

async fn serve_api_req(
    inner: &Arc<NodeInner>,
    peer: &str,
    op: &str,
    agent: &str,
    body: Value,
) -> Result<Value> {
    let node = crate::node::Node {
        inner: inner.clone(),
    };
    match op {
        "message" => {
            let text = body
                .get("text")
                .and_then(|t| t.as_str())
                .ok_or_else(|| anyhow!("missing text"))?;
            let attachments: Vec<crate::artifacts::Attachment> = body
                .get("attachments")
                .and_then(|a| serde_json::from_value(a.clone()).ok())
                .unwrap_or_default();
            let uuid = node
                .send_operator_message_with(agent, text.to_owned(), attachments)
                .await?;
            Ok(json!({ "uuid": uuid }))
        }
        "interrupt" => {
            node.interrupt(agent).await?;
            Ok(json!({}))
        }
        "queue_list" => Ok(json!({
            "queue": node.inner.store.queue(agent)?,
            "notes": crate::delivery::notes(&node.inner, agent),
        })),
        "queue" => {
            let q = crate::queue::act(&node.inner, agent, &body).await?;
            Ok(json!({ "queue": q }))
        }
        "limit_continue" => {
            let on = body.get("on").and_then(|v| v.as_bool()).unwrap_or(true);
            let st = node.limit_continue(agent, on)?;
            Ok(json!({ "limit": st }))
        }
        "shutdown" => {
            node.shutdown_agent(agent).await?;
            Ok(json!({}))
        }
        "revive" => {
            let choice = body
                .get("resume_choice")
                .and_then(|c| c.as_str())
                .map(str::to_owned);
            match node.revive_agent(agent, true, choice).await {
                Ok(_) => Ok(json!({})),
                // Same structured reply as a start: the caller maps it back
                // to the fork / in-place question.
                Err(e) => match e.downcast_ref::<crate::node::LiveElsewhere>() {
                    Some(le) => Ok(json!({
                        "live_elsewhere": { "session": le.session, "written_ago_secs": le.written_ago_secs },
                    })),
                    None => Err(e),
                },
            }
        }
        "move_to" => {
            let session = body
                .get("session")
                .and_then(|x| x.as_str())
                .ok_or_else(|| anyhow!("missing session"))?;
            let sess = node
                .move_to(agent, session, body.get("at").and_then(|a| a.as_str()))
                .await?;
            Ok(json!({ "name": sess.name }))
        }
        "set_effort" => {
            node.set_effort(agent, body.get("effort").and_then(|e| e.as_str()))
                .await?;
            Ok(json!({ "ok": true }))
        }
        "keep_transcript" => {
            let others_get = body
                .get("others_get")
                .and_then(|x| x.as_str())
                .unwrap_or("copy");
            let others = node.keep_transcript(agent, others_get).await?;
            Ok(json!({ "others": others }))
        }
        "rename" => {
            let to = body
                .get("to")
                .and_then(|x| x.as_str())
                .ok_or_else(|| anyhow!("missing to"))?;
            let new = node.rename_agent(agent, to).await?;
            Ok(json!({ "name": new }))
        }
        "branch_undo" => {
            let sess = node.undo_branch(agent).await?;
            Ok(json!({ "name": sess.name }))
        }
        "branch" => {
            let sess = node
                .branch_agent(
                    agent,
                    body.get("label").and_then(|l| l.as_str()),
                    body.get("at").and_then(|a| a.as_str()),
                    body.get("as").and_then(|a| a.as_str()),
                )
                .await?;
            Ok(json!({ "name": sess.name }))
        }
        "bookmarks" => {
            let head = node
                .inner
                .store
                .agents()?
                .into_iter()
                .find(|a| a.name == agent)
                .and_then(|a| a.session_id);
            let lineage = head
                .as_deref()
                .and_then(|h| node.inner.store.lineage_of(h).ok())
                .unwrap_or_default();
            Ok(json!({
                "head": head,
                "lineage": lineage.iter().map(|(p, at)| json!({ "session_id": p, "fork_message": at })).collect::<Vec<_>>(),
                "bookmarks": node.inner.store.bookmarks(agent)?,
            }))
        }
        "resume_bookmark" => {
            let id = body
                .get("id")
                .and_then(|i| i.as_i64())
                .ok_or_else(|| anyhow!("missing id"))?;
            let sess = node
                .resume_bookmark(agent, id, body.get("as").and_then(|a| a.as_str()))
                .await?;
            Ok(json!({ "name": sess.name }))
        }
        "delete_bookmark" => {
            let id = body
                .get("id")
                .and_then(|i| i.as_i64())
                .ok_or_else(|| anyhow!("missing id"))?;
            node.inner.store.delete_bookmark(agent, id)?;
            Ok(json!({}))
        }
        "reload" => node.reload_plugins(agent).await,
        "processes" => node.processes(agent).await,
        "process_stop" => {
            node.stop_process(
                agent,
                body.get("activity").and_then(|v| v.as_str()),
                body.get("pid").and_then(|v| v.as_u64()).map(|v| v as u32),
            )
            .await
        }
        "mcp_list" => {
            node.mcp_list(
                agent,
                body.get("refresh")
                    .and_then(|r| r.as_bool())
                    .unwrap_or(false),
            )
            .await
        }
        "recap" => node.recap(agent).await,
        "glance" => crate::watchdog::glance(&node.inner, agent).await,
        "consult" => crate::consult::serve(&node.inner, agent, &body).await,
        "project_ask" => crate::asking::serve(&node.inner, &body).await,
        "project_code"
        | "project_code_read"
        | "project_code_read_for"
        | "code_look"
        | "code_allow"
        | "code_stop"
        | "code_reads" => crate::code::serve(&node.inner, op, &body).await,
        "collections" | "collection_read" => crate::collections::serve(&node.inner, op, &body),
        "project_goal" => {
            let b = crate::boards::find(&node.inner, body["project"].as_str().unwrap_or(""));
            Ok(b.map_or(serde_json::Value::Null, |b| {
                crate::project_goal::view(&node.inner, &b)
            }))
        }
        "project_answers" => {
            crate::asking::status(&node.inner, body["project"].as_str().unwrap_or(""))
        }
        "answers_get" => crate::asking::of_agent(&node.inner, agent).await,
        "answers_set" => crate::asking::allow(&node.inner, agent, &body).await,
        "answers_stop" => {
            crate::asking::stop(&node.inner, agent, body["project"].as_str().unwrap_or("")).await
        }
        "librarian_start" => crate::librarian::serve_start(&node, &body).await,
        "repo_look" => crate::sources::serve(&node.inner, agent, body).await,
        "set_side_tools" => {
            let list: Vec<String> =
                serde_json::from_value(body.get("allow").cloned().unwrap_or(json!([])))?;
            crate::consult::set_side_tools(&node.inner, agent, &list)
        }
        "set_consults" => {
            let on = body.get("on").and_then(|v| v.as_bool()).unwrap_or(false);
            crate::consult::allow(&node.inner, agent, on)
        }
        "take" => {
            let choice = body.get("choice").and_then(|v| v.as_str()).unwrap_or("");
            let n = crate::take::set_choice(&node.inner, agent, choice)?;
            Ok(json!({ "ok": true, "projects": n }))
        }
        "mcp_reconnect" => {
            node.mcp_reconnect(
                agent,
                body.get("server").and_then(|v| v.as_str()).unwrap_or(""),
            )
            .await
        }
        "mcp_toggle" => {
            node.mcp_toggle(
                agent,
                body.get("server").and_then(|v| v.as_str()).unwrap_or(""),
                body.get("enabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
            )
            .await
        }
        "mcp_auth" => {
            node.mcp_auth(
                agent,
                body.get("server").and_then(|v| v.as_str()).unwrap_or(""),
            )
            .await
        }
        "mcp_add" => {
            node.mcp_add(
                agent,
                body.get("server").and_then(|v| v.as_str()).unwrap_or(""),
                body.get("config").cloned().unwrap_or(Value::Null),
            )
            .await
        }
        "runtime" => node.runtime_info(agent),
        "artifacts" => Ok(json!(node.artifacts(agent)?)),
        "fleet_activities" => {
            let inner = node.inner.clone();
            let acts = tokio::task::spawn_blocking(move || crate::node::fleet_activities(&inner));
            Ok(json!(acts.await.unwrap_or_default()))
        }
        "http" => {
            // A console peer's request, dispatched into this node's own
            // router (RELAY.md §11). Only /api/ paths; the gateway names
            // the console, and the route middleware checks the matched
            // route against the authorization table for the console's
            // person (authz.rs, Part 2 §5.3). Consoles of this node's
            // primary mesh only: another mesh's console uses ops.
            let primary = node.inner.mesh().map(|m| m.mesh_name()).unwrap_or_default();
            let peer_mesh = node.inner.mesh().and_then(|m| m.mesh_of_peer(peer));
            let console = node.inner.mesh().is_some_and(|m| m.is_console(peer));
            if !console || peer_mesh.as_deref() != Some(primary.as_str()) {
                return Err(anyhow!(
                    "forbidden: the http op serves consoles of this node's primary mesh only"
                ));
            }
            let gw = inner
                .http_gateway
                .get()
                .cloned()
                .ok_or_else(|| anyhow!("no http gateway on this node (headless?)"))?;
            let method = body
                .get("method")
                .and_then(|m| m.as_str())
                .unwrap_or("GET")
                .to_owned();
            let path = body
                .get("path")
                .and_then(|p| p.as_str())
                .unwrap_or("/")
                .to_owned();
            if !path.starts_with("/api/") {
                return Err(anyhow!("http op serves /api/ paths only"));
            }
            let b = body.get("body").and_then(|b| b.as_str()).map(str::to_owned);
            let mut headers: HashMap<String, String> = body
                .get("headers")
                .and_then(|h| serde_json::from_value(h.clone()).ok())
                .unwrap_or_default();
            // Who is asking, as the link proved it — set here, never by
            // the caller (the gateway strips a client-supplied one).
            headers.retain(|k, _| !k.eq_ignore_ascii_case("x-aspen-peer"));
            headers.insert("x-aspen-peer".into(), peer.to_owned());
            Ok(gw(method, path, b, headers).await)
        }
        "templates" => Ok(json!(node.inner.store.templates(true)?)),
        "skills" => Ok(json!(node.inner.store.skills(true)?)),
        "harness_defaults" => Ok(json!(node.inner.store.harness_defaults(true)?)),
        "template_spawn" => {
            let id = body
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            let overrides = body.get("overrides").cloned().unwrap_or(Value::Null);
            node.spawn_from_template(&id, &overrides).await
        }
        "replica_offsets" => crate::replicate::offsets(&node.inner, peer, agent),
        "memory_files" => {
            let key = body
                .get("key")
                .and_then(|k| k.as_str())
                .unwrap_or("")
                .to_owned();
            let inner = node.inner.clone();
            tokio::task::spawn_blocking(move || crate::memory::files_for_key(&inner, &key)).await?
        }
        "memory_conflicts" => Ok(json!(crate::memory::conflicts(&node.inner))),
        "memory_resolve" => {
            let repo =
                std::path::PathBuf::from(body.get("repo").and_then(|v| v.as_str()).unwrap_or(""));
            let rel = body.get("rel").and_then(|v| v.as_str()).unwrap_or("");
            let copy = body.get("copy").and_then(|v| v.as_str()).unwrap_or("");
            let choice = body.get("choice").and_then(|v| v.as_str()).unwrap_or("");
            crate::memory::resolve(&node.inner, &repo, rel, copy, choice)?;
            Ok(json!({ "ok": true }))
        }
        // A project's home (Proposal J §4.6): the asker's person must own
        // the agent and be on the project; checked in replicate.rs.
        "project_replica_offsets" => {
            let inner = node.inner.clone();
            let peer = peer.to_owned();
            tokio::task::spawn_blocking(move || {
                crate::replicate::home_offsets(&inner, &peer, &body)
            })
            .await?
        }
        "project_replica_append" => {
            let inner = node.inner.clone();
            let peer = peer.to_owned();
            tokio::task::spawn_blocking(move || crate::replicate::home_append(&inner, &peer, &body))
                .await?
        }
        "project_transcripts" => {
            let project = body
                .get("project")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            Ok(json!({ "transcripts": crate::replicate::home_visible(&node.inner, &project) }))
        }
        "project_transcript" => crate::replicate::home_read(&node.inner, &body),
        "replica_append" => {
            let inner = node.inner.clone();
            let peer = peer.to_owned();
            let agent = agent.to_owned();
            tokio::task::spawn_blocking(move || {
                crate::replicate::append(&inner, &peer, &agent, &body)
            })
            .await?
        }
        "measurements" => {
            let max = body.get("weeks").and_then(|v| v.as_u64()).unwrap_or(4);
            let m = inner.measure.clone();
            Ok(tokio::task::spawn_blocking(move || m.answer(max as usize)).await?)
        }
        "usage" => {
            let from = body.get("from").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let to = body.get("to").and_then(|v| v.as_f64()).unwrap_or(f64::MAX);
            let one = (!agent.is_empty()).then(|| agent.to_owned());
            let inner = node.inner.clone();
            // Off the runtime: a long transcript read for the first time
            // takes seconds.
            let rows = tokio::task::spawn_blocking(move || {
                crate::node::usage_rows(&inner, from, to, one.as_deref())
            })
            .await?;
            Ok(json!(rows))
        }
        "notices" => {
            let since = body.get("since").and_then(|v| v.as_i64()).unwrap_or(-1);
            if since < 0 {
                return Ok(json!({ "head": node.inner.store.notices_head(), "notices": [] }));
            }
            let rows = node.inner.store.notices_since(since, 200)?;
            // Only the notices of the person this is for (Part 2 §5.6).
            let caller = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
            let v = crate::attention::viewer_for_op(&caller, &body);
            let owns = v.owns_here(inner);
            let out: Vec<Value> = rows
                .iter()
                .filter(|n| v.sees_notice(n.person.as_deref(), owns))
                .map(|n| crate::notify::notice_json(n, None))
                .collect();
            Ok(
                json!({ "head": rows.last().map(|n| n.id).unwrap_or(since), "notices": out, "for_viewer": true }),
            )
        }
        "activities" => Ok(json!(node.activities(agent).await?)),
        "workflow" => {
            let run = body
                .get("run")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing run"))?;
            node.workflow(agent, run).await
        }
        "subagent" => {
            let rows = node.inner.store.agents()?;
            let row = rows
                .iter()
                .find(|a| a.name == agent)
                .ok_or_else(|| anyhow!("no agent named @{agent}"))?;
            let sid = row
                .session_id
                .as_deref()
                .ok_or_else(|| anyhow!("no session on record"))?;
            let id = body
                .get("id")
                .and_then(|i| i.as_str())
                .ok_or_else(|| anyhow!("missing id"))?;
            if id.contains(['/', '\\', '.']) {
                return Err(anyhow!("bad agent id"));
            }
            Ok(json!(node
                .inner
                .store_for(row.harness)
                .subagent(&row.repo, sid, id)
                .unwrap_or_default()))
        }
        // Each list holds only the projects the caller may read (T5).
        // Whole tables, for an older node (before Proposal J): only the
        // primary mesh's projects, the only ones it knows.
        "boards" => {
            let mut b = node.inner.store.boards(true)?;
            b.retain(|b| {
                primary_project(&node.inner, &b.id)
                    && crate::authz::may_read_project(&node.inner, &b.id)
            });
            // An older node knows no desks: each board carries the owner's
            // (Proposal J §4.4), the only node that pulls whole tables.
            Ok(Value::Array(
                b.into_iter()
                    .map(|b| crate::boards::legacy_row(&node.inner, b))
                    .collect(),
            ))
        }
        "project_files" => {
            let mut f = node.inner.store.file_entries(None)?;
            f.retain(|e| {
                primary_project(&node.inner, &e.project)
                    && crate::authz::may_read_project(&node.inner, &e.project)
            });
            Ok(json!(f))
        }
        // The work ledger (PROPOSALS-2026-12-G §G1), every project's.
        "project_work" => {
            let mut w = node.inner.store.work_items(None)?;
            w.retain(|i| {
                primary_project(&node.inner, &i.project)
                    && crate::authz::may_read_project(&node.inner, &i.project)
            });
            Ok(json!(w))
        }
        // Linked folders this node keeps (PROPOSALS-2026-12-C).
        "project_links"
        | "project_link_add"
        | "project_link_update"
        | "project_link_remove"
        | "project_link_act" => {
            let project = body
                .get("project")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing project"))?;
            let id = body.get("link").and_then(|v| v.as_str()).unwrap_or("");
            match op {
                "project_links" => Ok(json!(crate::projfiles::link_report(&node.inner, project))),
                "project_link_add" => Ok(json!(crate::projfiles::link_add(
                    &node.inner,
                    project,
                    body.get("spec").unwrap_or(&Value::Null)
                )?)),
                "project_link_update" => {
                    let inner = node.inner.clone();
                    let (project, id) = (project.to_owned(), id.to_owned());
                    let spec = body.get("spec").cloned().unwrap_or(Value::Null);
                    tokio::task::spawn_blocking(move || {
                        crate::projfiles::link_update(&inner, &project, &id, &spec)
                    })
                    .await?
                }
                "project_link_remove" => {
                    crate::projfiles::link_remove(&node.inner, project, id)?;
                    Ok(json!({ "ok": true }))
                }
                _ => {
                    let action = body.get("action").and_then(|v| v.as_str()).unwrap_or("");
                    let path = body.get("path").and_then(|v| v.as_str());
                    let inner = node.inner.clone();
                    let (project, id, action, path) = (
                        project.to_owned(),
                        id.to_owned(),
                        action.to_owned(),
                        path.map(str::to_owned),
                    );
                    tokio::task::spawn_blocking(move || {
                        crate::projfiles::link_act(&inner, &project, &id, &action, path.as_deref())
                    })
                    .await?
                }
            }
        }
        // One project's differing parts (Proposal J §4.3): the asker sends
        // its digest of each, and gets back the parts that differ. Nothing
        // for a project the asker may not read.
        "project_pull" => {
            let id = body
                .get("project")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing project"))?
                .to_owned();
            // Only to a node that holds the project, from one that does
            // (Proposal J §4.3).
            let asker = crate::caller::current().map(|c| c.peer_name());
            let t = crate::holders::Projects::load(&node.inner);
            if !crate::authz::may_read_project(&node.inner, &id)
                || !t.i_hold(&node.inner, &id)
                || asker.is_some_and(|a| {
                    !t.peer_holds(
                        &node.inner,
                        &id,
                        &crate::holders::Peer::load(&node.inner, &a),
                    )
                })
            {
                return Ok(json!({}));
            }
            let have: crate::store::ProjectDigest = body
                .get("have")
                .and_then(|h| serde_json::from_value(h.clone()).ok())
                .unwrap_or_default();
            let inner = node.inner.clone();
            // A library's drafts go only to some of its holders.
            let gate = crate::caller::current().filter(|c| !c.local).map(|c| {
                crate::authz::MergeGate::for_peer(&node.inner, &c.peer_name())
                    .about(&node.inner, &id)
                    .into_owned()
            });
            tokio::task::spawn_blocking(move || -> Result<Value> {
                let ours = inner
                    .store
                    .project_digests()
                    .remove(&id)
                    .unwrap_or_default();
                let mut out = json!({ "digest": ours });
                if ours.record != have.record {
                    out["record"] =
                        json!(inner.store.boards(true)?.into_iter().find(|b| b.id == id));
                }
                if ours.work != have.work {
                    out["work"] = json!(inner.store.work_items(Some(&id))?);
                }
                if ours.files != have.files {
                    out["files"] = json!(inner.store.file_entries(Some(&id))?);
                }
                if ours.standards != have.standards {
                    let mut rows = inner.store.standard_rows(Some(&id))?;
                    if let Some(gate) = &gate {
                        rows.retain(|r| crate::library::may_have(gate, r));
                    }
                    out["standards"] = json!(rows);
                }
                Ok(out)
            })
            .await?
        }
        // One desk (Proposal J §4.4): to a node of its person, or to the
        // project's `service` holder.
        "desk_pull" => {
            let project = body
                .get("project")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            let person = body
                .get("person")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            let Some(asker) = crate::caller::current().map(|c| c.peer_name()) else {
                return Ok(json!({}));
            };
            let t = crate::holders::Projects::load(&node.inner);
            let who = crate::holders::Peer::load(&node.inner, &asker);
            let ok = (t.key_of(&project, &who).as_ref() == Some(&person)
                && t.peer_holds(&node.inner, &project, &who))
                || t.serves(&node.inner, &project, &asker);
            if !ok {
                return Ok(json!({}));
            }
            let keys = crate::boards::DeskKeys::load(&node.inner);
            let here = match t.mesh_of(&project) {
                Some(m) => keys.kept(m, &person),
                None => &person,
            };
            Ok(json!({ "desk": node.inner.store.desk(&project, here) }))
        }
        // A blob is served for a project: a file of that project has it,
        // and the asker may read the project (the op's need, checked on
        // `project`). Before Proposal J the request named no project, so
        // any peer with any role could fetch any blob; a request without
        // one is now served only to the mesh owner's nodes (an older one
        // of theirs, during an update).
        "join_has" => crate::joinrun::has(&node.inner, &body),
        "project_blob" => {
            let sha = body
                .get("sha")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing sha"))?;
            let offset = body.get("offset").and_then(|v| v.as_u64()).unwrap_or(0);
            blob_allowed(
                crate::caller::current().as_ref(),
                crate::caller::current()
                    .is_some_and(|c| crate::holders::peer(&node.inner, &c.peer_name()).service),
                body.get("project").and_then(|v| v.as_str()),
                sha,
                |p| {
                    crate::authz::may_read_project(&node.inner, p)
                        && crate::caller::current().is_none_or(|c| {
                            crate::holders::peer_holds(&node.inner, &c.peer_name(), p)
                        })
                },
                |p| crate::projfiles::project_has_blob(&node.inner, p, sha),
            )?;
            crate::projfiles::blob_piece(&node.inner, sha, offset)
        }
        "project_activity" => {
            let id = body
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing id"))?;
            Ok(json!({ "messages": node
                .inner
                .store
                .project_messages(id, 200)?
                .iter()
                .map(|m| m.to_json())
                .collect::<Vec<_>>() }))
        }
        "plugin_registry" => Ok(crate::plugins::registry_tables(&node.inner)),
        "plugins_status" => Ok(crate::plugins::node_status(&node.inner)),
        "plugins_sync" => {
            // A console's "sync the mesh" pushes its registry first, so a
            // node the roster sync never reached gets it now (L-7).
            if let Some(reg) = body.get("registry") {
                if crate::plugins::merge_registry(&node.inner, reg, "push") {
                    tracing::info!("plugin registry merged from a sync push");
                    broadcast_roster(&node.inner);
                }
            }
            let c = crate::plugins::spawn_sync(
                node.inner.clone(),
                body.get("marketplace")
                    .and_then(|m| m.as_str())
                    .map(str::to_owned),
            )
            .await?;
            Ok(json!(c))
        }
        "plugins_registry_view" => Ok(crate::plugins::registry_json(&node.inner)),
        "plugins_effective" => {
            let dd = node
                .inner
                .data_dir
                .clone()
                .ok_or_else(|| anyhow!("no data dir"))?;
            let rows = node.inner.store.agents()?;
            let row = rows
                .iter()
                .find(|a| a.name == agent)
                .ok_or_else(|| anyhow!("no agent named @{agent}"))?;
            let rules = node.inner.store.plugin_rules(false)?;
            let me = node
                .inner
                .mesh()
                .map(|m| m.identity.node.clone())
                .unwrap_or_else(|| "local".into());
            let (active, missing) = crate::plugins::resolve(&dd, &rules, &me, &row.repo, &row.name);
            let running = node
                .inner
                .live(&row.name)
                .map(|m| m.plugins.clone())
                .unwrap_or_default();
            Ok(
                json!({ "would_start_with": active, "missing": missing, "running": running, "updates": crate::plugins::updates_for(&dd, &running) }),
            )
        }
        // Migration (migrate.rs): the source stages a bundle and serves
        // it in chunks; the target pulls, installs, and reports back.
        "session_spec" => Ok(json!(node.session_spec(agent)?)),
        "session_export" => {
            let opts: crate::migrate::ExportOpts =
                serde_json::from_value(body.clone()).unwrap_or_default();
            let (bundle_id, manifest) = node.session_export(agent, &opts).await?;
            Ok(json!({ "bundle_id": bundle_id, "manifest": manifest }))
        }
        "bundle_read" => node.bundle_read(
            body.get("bundle_id").and_then(|b| b.as_str()).unwrap_or(""),
            body.get("rel").and_then(|r| r.as_str()).unwrap_or(""),
            body.get("offset").and_then(|o| o.as_u64()).unwrap_or(0),
            body.get("len")
                .and_then(|l| l.as_u64())
                .unwrap_or(crate::artifacts::READ_CHUNK),
        ),
        "bundle_done" => {
            node.bundle_done(body.get("bundle_id").and_then(|b| b.as_str()).unwrap_or(""))?;
            Ok(json!({}))
        }
        "session_moved" => node.session_moved(
            agent,
            body.get("to").and_then(|t| t.as_str()).unwrap_or(""),
            body.get("as").and_then(|t| t.as_str()).unwrap_or(agent),
        ),
        "session_pull" => {
            let from = body
                .get("from")
                .and_then(|f| f.as_str())
                .ok_or_else(|| anyhow!("missing from"))?
                .to_owned();
            let opts: crate::migrate::ImportOpts =
                serde_json::from_value(body.clone()).unwrap_or_default();
            node.pull_session(&from, agent, &opts).await
        }
        "file_stat" => node.file_stat(
            agent,
            body.get("path").and_then(|p| p.as_str()).unwrap_or(""),
        ),
        "file_list" => node.file_list(agent, body.get("dir").and_then(|p| p.as_str())),
        "changes" => {
            let node = node.clone();
            let agent = agent.to_owned();
            let src = body
                .get("source")
                .and_then(|p| p.as_str())
                .unwrap_or("uncommitted")
                .to_owned();
            tokio::task::spawn_blocking(move || node.changes_list(&agent, &src)).await?
        }
        "changes_diff" => {
            let node = node.clone();
            let agent = agent.to_owned();
            let src = body
                .get("source")
                .and_then(|p| p.as_str())
                .unwrap_or("uncommitted")
                .to_owned();
            let path = body
                .get("path")
                .and_then(|p| p.as_str())
                .unwrap_or("")
                .to_owned();
            tokio::task::spawn_blocking(move || node.changes_diff(&agent, &src, &path)).await?
        }
        "file_find" => node.file_find(
            agent,
            body.get("q").and_then(|p| p.as_str()).unwrap_or(""),
            body.get("root").and_then(|p| p.as_str()),
            body.get("limit").and_then(|l| l.as_u64()).unwrap_or(50) as usize,
        ),
        "served_root" => node
            .set_served_root(
                agent,
                body.get("path").and_then(|p| p.as_str()).unwrap_or(""),
                body.get("scope")
                    .and_then(|p| p.as_str())
                    .unwrap_or("agent"),
                body.get("add").and_then(|p| p.as_bool()).unwrap_or(true),
            )
            .map(|()| json!({ "ok": true })),
        "file_recent" => node.file_recent(
            agent,
            body.get("limit").and_then(|l| l.as_u64()).unwrap_or(50) as usize,
        ),
        "file_read" => node.file_read(
            agent,
            body.get("path").and_then(|p| p.as_str()).unwrap_or(""),
            body.get("offset").and_then(|o| o.as_u64()).unwrap_or(0),
            body.get("len")
                .and_then(|l| l.as_u64())
                .unwrap_or(crate::artifacts::READ_CHUNK),
        ),
        "context" => node.context_usage(agent).await,
        "set_model" => {
            node.set_model(agent, body.get("model").and_then(|m| m.as_str()))
                .await?;
            Ok(json!({}))
        }
        "set_mode" => {
            node.set_permission_mode(
                agent,
                body.get("mode")
                    .and_then(|m| m.as_str())
                    .ok_or_else(|| anyhow!("missing mode"))?,
            )
            .await?;
            Ok(json!({}))
        }
        "title" => {
            node.set_title(agent, body.get("title").and_then(|v| v.as_str()))?;
            Ok(json!({}))
        }
        "charter" => {
            node.set_charter(agent, body.get("charter").and_then(|v| v.as_str()))?;
            Ok(json!({}))
        }
        // Node-level ops (the `agent` field is ignored):
        // What needs the person this is for, on this node (Part 2 §5.6).
        "needs" => {
            let caller = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
            let v = crate::attention::viewer_for_op(&caller, &body);
            Ok(crate::attention::needs_here(&node, &v))
        }
        "operator_mail" => {
            let limit = body.get("limit").and_then(|l| l.as_i64()).unwrap_or(300);
            let caller = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
            let v = crate::attention::viewer_for_op(&caller, &body);
            let mail: Vec<Value> = inner
                .store
                .mail_for(&v.recipients(inner), limit.clamp(1, 2000))?
                .iter()
                .map(|m| {
                    let mut j = m.to_json();
                    crate::attention::fix_sender(inner, &v, &mut j);
                    j
                })
                .collect();
            // Asked for a person: say so, so the asker can tell this from an
            // older node's list, which is always its owner's.
            Ok(if body.get("for").is_some() {
                json!({ "mail": mail })
            } else {
                json!(mail)
            })
        }
        "mail_read" => {
            let ids: Vec<i64> = body
                .get("ids")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let read = body.get("read").and_then(|r| r.as_bool()).unwrap_or(true);
            let caller = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
            let v = crate::attention::viewer_for_op(&caller, &body);
            Ok(
                json!({ "changed": inner.store.set_mail_read_for(&v.recipients(inner), &ids, read)? }),
            )
        }
        "dm_pairs" => Ok(json!(inner
            .store
            .dm_pairs()?
            .iter()
            .map(|(a, b, last, n)| json!({ "a": a, "b": b, "last_at": last, "messages": n }))
            .collect::<Vec<_>>())),
        "dm_log" => {
            let g = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("");
            let n = body.get("n").and_then(|v| v.as_i64()).unwrap_or(200);
            Ok(json!(inner
                .store
                .dm_log(g("a"), g("b"), n)?
                .iter()
                .map(|m| m.to_json())
                .collect::<Vec<_>>()))
        }
        "inbox_read" => {
            // All of the operator's pending mail, or just the ids named
            // (a card dismissed on the Now page).
            let caller = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
            let v = crate::attention::viewer_for_op(&caller, &body);
            let mut rows = Vec::new();
            for r in v.recipients(inner) {
                rows.extend(inner.store.pending_for(&r)?);
            }
            let only: Option<Vec<i64>> = body
                .get("ids")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let ids: Vec<i64> = rows
                .iter()
                .map(|m| m.id)
                .filter(|id| only.as_ref().is_none_or(|o| o.contains(id)))
                .collect();
            inner.store.mark_delivered(&ids, "operator-ui", None)?;
            Ok(json!({ "read": ids.len() }))
        }
        "permission" => {
            node.answer_permission(
                agent,
                body.get("request_id")
                    .and_then(|r| r.as_str())
                    .ok_or_else(|| anyhow!("missing request_id"))?,
                body.get("allow").and_then(|a| a.as_bool()).unwrap_or(false),
                body.get("message")
                    .and_then(|m| m.as_str())
                    .map(str::to_owned),
                body.get("updated_input").cloned().filter(|v| !v.is_null()),
                body.get("updated_permissions")
                    .cloned()
                    .filter(|v| !v.is_null()),
            )?;
            Ok(json!({}))
        }
        "transcript" => {
            let rows = inner.store.agents()?;
            let row = rows
                .iter()
                .find(|a| a.name == agent)
                .ok_or_else(|| anyhow!("no agent named @{agent}"))?;
            if row.session_id.is_none() {
                return Err(anyhow!("no session on record"));
            }
            let after = body.get("after").and_then(|a| a.as_str());
            let before = body.get("before").and_then(|a| a.as_str());
            let tail = body
                .get("tail_bytes")
                .and_then(|t| t.as_u64())
                .map(|t| t as usize);
            if let Some(budget) = tail {
                // Paged (the console's `tail_bytes`): see the HTTP route.
                let budget = budget.clamp(256 * 1024, 48 * 1024 * 1024);
                let (items, found, earlier) =
                    crate::node::transcript_paged(&node.inner, row, after, before, budget);
                return Ok(json!({ "items": items, "after_found": found, "earlier": earlier }));
            }
            let (items, found) = crate::node::transcript_with_record(&node.inner, row, after);
            if after.is_some() {
                return Ok(json!({ "items": items, "after_found": found }));
            }
            Ok(json!(items))
        }
        // -------------------------------------------------- node-scoped ops
        // These ignore `agent` — they act on the node, for the Library's
        // mesh-wide view. Repos/sessions recovered here register on THIS
        // node; a peer that loses the mesh link stops seeing them, which is
        // the intended "remote content lives on its owning node" model.
        "console_token" => {
            // A member vouches for a console it is linked to (TLS.md §8):
            // mint a token so that console may call this node directly.
            let console = body
                .get("console")
                .and_then(|c| c.as_str())
                .filter(|c| inner.mesh().is_some_and(|m| m.is_console(c)))
                .ok_or_else(|| anyhow!("console_token needs a console name"))?;
            let (token, expires) = node.inner.mint_console_token(console);
            let _ = node.inner.store.record_event(
                "node",
                "console_token",
                json!({ "console": console, "via": peer }),
            );
            Ok(json!({ "token": token, "expires": expires, "node": node.inner.node_name() }))
        }
        // Repo bundles (docs/BUNDLES.md): the verbs run on the repo's node.
        // Moving repos around the mesh (transfer.rs, PROPOSALS-2026-10-U):
        // a listing, pieces in and out, the transfer job. Control by
        // default (a full-policy peer only); starting and installing a
        // transfer are trust, as import is.
        op if crate::transfer::OPS.contains(&op) => {
            crate::transfer::dispatch(&node.inner, op, &body).await
        }
        "repo_export_preflight" | "repo_export" | "repo_import_preflight" | "repo_import" => {
            let inner2 = node.inner.clone();
            let op2 = op.to_owned();
            tokio::task::spawn_blocking(move || match op2.as_str() {
                "repo_export_preflight" => crate::repobundle::verb_export_preflight(&inner2, &body),
                "repo_export" => crate::repobundle::verb_export(&inner2, &body),
                "repo_import_preflight" => crate::repobundle::verb_import_preflight(&inner2, &body),
                _ => crate::repobundle::verb_import(&inner2, &body),
            })
            .await
            .map_err(|e| anyhow!("{e}"))?
        }
        "tls_csr" => {
            // Nodes of this mesh ask for their leaf; a console never does
            // (the primary-mesh rule is in exposure_precheck; the 2026-10
            // quality pass).
            if inner.mesh().is_some_and(|m| m.is_console(peer)) {
                return Err(anyhow!("tls_csr is for member nodes"));
            }
            // A member asks the root holder for a leaf (docs/TLS.md §3): the
            // CSR is signed here, every name checked, the issue recorded.
            let files = node
                .inner
                .data_dir
                .as_deref()
                .map(crate::mesh::MeshFiles::new)
                .ok_or_else(|| anyhow!("node has no data dir"))?;
            if files.load_root()?.is_none() {
                bail!("this node does not hold the mesh root; ask the root holder");
            }
            let csr =
                aspen_wire::b64::decode(body.get("csr").and_then(|c| c.as_str()).unwrap_or(""))
                    .context("csr")?;
            let names = crate::tls::csr_names(&csr)?;
            let ca = crate::tls::ca_ensure(&files, &[])?;
            if let Some(m) = node.inner.mesh() {
                m.set_tls_ca(&ca);
            }
            let leaf = crate::tls::sign_csr(&files, &csr)?;
            let _ = node.inner.store.record_event(
                "node",
                "tls_issue",
                json!({ "node": peer, "names": names }),
            );
            Ok(json!({ "leaf": aspen_wire::b64::encode(&leaf), "ca": ca }))
        }
        "node_repos" => {
            let repos = node.inner.store.repos()?;
            let agents = node.inner.store.agents().unwrap_or_default();
            Ok(json!(repos
                .iter()
                .map(|r| {
                    let sessions = crate::node::enumerate_all(&node.inner, &r.path)
                        .iter()
                        .filter(|si| si.user_messages > 0)
                        .count();
                    let live = agents
                        .iter()
                        .filter(|a| a.repo == r.path && node.inner.live(&a.name).is_some())
                        .count();
                    json!({
                        "path": r.path.to_string_lossy(),
                        "handle": r.handle,
                        "git": crate::gitstate::last(&r.path),
                        "skip_permissions": r.skip_permissions,
                        "default_harness": node.inner.store.repo_default_harness(&r.path),
                        "trusted": node.trust_state(&r.path).1,
                        "sessions": sessions,
                        "live": live,
                        "worktree": crate::worktree::is_worktree(&r.path),
                    })
                })
                .collect::<Vec<_>>()))
        }
        "node_discover" => {
            let found = node.discover_repos()?;
            Ok(json!(found
                .iter()
                .map(|(path, sessions, added)| json!({
                    "path": path, "sessions": sessions, "added": added,
                }))
                .collect::<Vec<_>>()))
        }
        "history" => {
            let g = |k: &str| body.get(k).and_then(|v| v.as_f64());
            let to = g("to").unwrap_or_else(crate::store::now_epoch);
            let from = g("from").unwrap_or(to - 86400.0);
            let n = body.get("n").and_then(|v| v.as_i64()).unwrap_or(2000);
            let agent = body.get("agent").and_then(|a| a.as_str());
            let mut events = node.inner.store.events(from, to, agent, n)?;
            if !crate::signin::may_see_account(&node.inner, &node.inner.node_name()) {
                for e in &mut events {
                    crate::signin::event_without_account(&e.kind, &mut e.detail);
                }
            }
            let messages: Vec<Value> = node
                .inner
                .store
                .messages_between(from, to, n)?
                .iter()
                .map(|m| {
                    json!({
                        "id": m.id, "uuid": m.uuid, "thread": m.thread, "sender": m.sender,
                        "recipient": m.recipient, "to_display": m.to_display, "urgency": m.urgency,
                        "body": m.body, "record": m.record_ref, "created_at": m.created_at,
                        "delivered_at": m.delivered_at, "delivered_via": m.delivered_via,
                        "ingested_at": m.ingested_at, "post": m.post,
                    })
                })
                .collect();
            Ok(json!({ "events": events, "messages": messages }))
        }
        "link_add" => {
            let g = |k: &str| body.get(k).and_then(|v| v.as_str()).map(str::to_owned);
            let (Some(src), Some(dst)) = (g("src"), g("dst")) else {
                return Err(anyhow!("missing src/dst"));
            };
            node.inner.store.add_link(
                &src,
                &dst,
                body.get("two_way")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false),
                g("purpose").as_deref(),
                g("urgency").as_deref(),
            )?;
            Ok(json!({ "ok": true }))
        }
        "link_del" => {
            let g = |k: &str| body.get(k).and_then(|v| v.as_str()).map(str::to_owned);
            let (Some(src), Some(dst)) = (g("src"), g("dst")) else {
                return Err(anyhow!("missing src/dst"));
            };
            node.inner.store.delete_link_by_ends(&src, &dst)?;
            Ok(json!({ "ok": true }))
        }
        "node_repo_add" => {
            let path = body
                .get("path")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing path"))?;
            let skip = body.get("skip_permissions").and_then(|b| b.as_bool());
            let flag = |k: &str| body.get(k).and_then(|b| b.as_bool()).unwrap_or(false);
            let p = crate::transfer::prepare_repo_dir(path, flag("create"), flag("git_init"))
                .map_err(|e| anyhow!("{e} (on this node)"))?;
            node.inner.store.add_repo(&p, skip)?;
            let row = node
                .inner
                .store
                .repo(&p)?
                .ok_or_else(|| anyhow!("added but not found"))?;
            Ok(json!({ "ok": true, "path": row.path.to_string_lossy(), "handle": row.handle }))
        }
        "node_repo_skip" => {
            let path = body
                .get("path")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing path"))?;
            let skip = body
                .get("skip_permissions")
                .and_then(|b| b.as_bool())
                .ok_or_else(|| anyhow!("missing skip_permissions"))?;
            node.inner.store.set_repo_skip(
                &crate::node::normalize_repo(std::path::Path::new(path)),
                skip,
            )?;
            Ok(json!({ "ok": true }))
        }
        "node_repo_rename" => {
            let path = body
                .get("path")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing path"))?;
            let handle = body
                .get("handle")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing handle"))?;
            let live: Vec<String> = inner.sessions.lock().unwrap().keys().cloned().collect();
            let me = node.inner.mesh().map(|m| m.identity.node.clone());
            node.inner.store.rename_handle(
                &crate::node::normalize_repo(std::path::Path::new(path)),
                handle,
                &live,
                me.as_deref(),
            )?;
            Ok(json!({ "ok": true }))
        }
        "worktree_add" => {
            let repo = body
                .get("repo")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing repo"))?
                .to_owned();
            let name = body
                .get("name")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing name"))?
                .to_owned();
            let branch = body
                .get("branch")
                .and_then(|r| r.as_str())
                .map(str::to_owned);
            let node = node.clone();
            let path = tokio::task::spawn_blocking(move || {
                node.worktree_add(std::path::Path::new(&repo), &name, branch.as_deref())
            })
            .await??;
            Ok(json!({ "path": path.to_string_lossy() }))
        }
        "worktree_remove" => {
            let path = body
                .get("path")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing path"))?
                .to_owned();
            let node = node.clone();
            tokio::task::spawn_blocking(move || node.worktree_remove(std::path::Path::new(&path)))
                .await??;
            Ok(json!({ "ok": true }))
        }
        "node_repo_forget" => {
            let path = body
                .get("path")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing path"))?;
            node.inner
                .store
                .remove_repo(&crate::node::normalize_repo(std::path::Path::new(path)))?;
            Ok(json!({ "ok": true }))
        }
        "session_preview" => {
            let repo = body
                .get("repo")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing repo"))?;
            let session = body
                .get("session")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing session"))?;
            if !aspen_core::paths::safe_id(session) {
                return Err(anyhow!("bad session id"));
            }
            let harness = body
                .get("harness")
                .and_then(|h| h.as_str())
                .and_then(aspen_core::Harness::parse)
                .unwrap_or_default();
            let recent = body["recent"] == true;
            let (inner, repo, session) = (
                node.inner.clone(),
                std::path::PathBuf::from(repo),
                session.to_owned(),
            );
            tokio::task::spawn_blocking(move || {
                crate::node::session_preview(&inner, &repo, &session, harness, recent)
            })
            .await?
        }
        "node_sessions" => {
            let repo = body
                .get("repo")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing repo"))?;
            Ok(crate::node::sessions_json(
                &node.inner,
                std::path::Path::new(repo),
            ))
        }
        "spawn" => {
            // Body is a spawn request; run it here and return the agent name.
            let name = body
                .get("name")
                .and_then(|n| n.as_str())
                .ok_or_else(|| anyhow!("missing name"))?
                .to_owned();
            let repo = body
                .get("repo")
                .and_then(|r| r.as_str())
                .ok_or_else(|| anyhow!("missing repo"))?;
            let opts = crate::node::SpawnOpts {
                charter: body
                    .get("charter")
                    .and_then(|c| c.as_str())
                    .map(str::to_owned),
                model: body
                    .get("model")
                    .and_then(|m| m.as_str())
                    .map(str::to_owned),
                resume: body
                    .get("resume")
                    .and_then(|r| r.as_str())
                    .map(str::to_owned),
                allow_all: body
                    .get("allow_all")
                    .and_then(|a| a.as_bool())
                    .unwrap_or(false),
                interactive: true,
                skip_permissions: body.get("skip_permissions").and_then(|s| s.as_bool()),
                extra_args: body
                    .get("extra_args")
                    .and_then(|a| a.as_str())
                    .filter(|a| !a.trim().is_empty())
                    .map(str::to_owned),
                resume_choice: body
                    .get("resume_choice")
                    .and_then(|a| a.as_str())
                    .map(str::to_owned),
                harness: body
                    .get("harness")
                    .and_then(|h| h.as_str())
                    .and_then(aspen_core::Harness::parse),
                posture: body
                    .get("posture")
                    .and_then(|h| h.as_str())
                    .and_then(aspen_core::Posture::parse),
                ..Default::default()
            };
            let project = body.get("project").and_then(|p| p.as_str());
            crate::boards::may_join(&node.inner, project.filter(|p| !p.trim().is_empty()))?;
            let ack = body.get("acknowledge_trust").and_then(|a| a.as_bool()) == Some(true);
            let repo_path = crate::node::normalize_repo(std::path::Path::new(repo));
            let (autorun, trusted) = node.trust_state(&repo_path);
            if ack {
                let _ = node.record_trust(&repo_path);
            } else if !trusted && autorun.has_autorun {
                // Mirror the local 428 as a structured error the caller maps
                // back to a trust prompt.
                return Ok(json!({
                    "trust_required": true,
                    "autorun": autorun,
                }));
            }
            let sess = match node
                .spawn_agent(&name, std::path::PathBuf::from(repo), opts)
                .await
            {
                Ok(s) => s,
                // Mirror the local 409 as a structured reply the caller maps
                // back to the fork / in-place question.
                Err(e) => {
                    if let Some(le) = e.downcast_ref::<crate::node::LiveElsewhere>() {
                        return Ok(json!({
                            "live_elsewhere": { "session": le.session, "written_ago_secs": le.written_ago_secs },
                        }));
                    }
                    return Err(e);
                }
            };
            let key = sess.name.clone();
            if let Some(title) = body
                .get("title")
                .and_then(|t| t.as_str())
                .filter(|t| !t.trim().is_empty())
            {
                let _ = node.inner.store.set_agent_title(&key, Some(title));
            }
            let s = |k: &str| {
                body.get(k)
                    .and_then(|v| v.as_str())
                    .filter(|v| !v.trim().is_empty())
                    .map(str::to_owned)
            };
            if let Some(e) = s("effort") {
                let _ = node.set_effort(&key, Some(&e)).await;
            }
            node.after_start(&key, s("prompt"), s("project"));
            Ok(json!({ "name": key }))
        }
        // ------------------------------------------------- servicing ops
        // Control-class (a peer makes this machine fetch and run a binary,
        // from the release channel this machine verifies itself). Own-mesh
        // peers only — the `service` capability once the capability layer
        // exists (DESIGN §8.1).
        "node_evacuate" => {
            let to = body.get("to").and_then(|t| t.as_str()).unwrap_or("");
            let by = body.get("by").and_then(|b| b.as_str()).unwrap_or("peer");
            let st = crate::servicing::evacuate(inner, to, by)?;
            Ok(serde_json::to_value(st)?)
        }
        "session_preflight" => node.session_preflight(agent),
        "node_preflight_target" => {
            // Can this node receive the session described by `spec`?
            let spec: crate::migrate::AgentSpec =
                serde_json::from_value(body.get("spec").cloned().unwrap_or(Value::Null))?;
            let counterpart = crate::migrate::find_counterpart(&inner.store, &spec);
            let adapter = inner.adapters.get(&spec.harness);
            Ok(json!({
                "counterpart": counterpart.map(|p| p.to_string_lossy().into_owned()),
                "harness": adapter.and_then(|a| a.version()),
                "harness_name": spec.harness,
                "state": inner.servicing.state().name(),
                "accepting": inner.servicing.accepting_spawns() && adapter.is_some(),
                "error": if adapter.is_none() { Some(format!("{} is not available on this node", spec.harness)) } else { None },
            }))
        }
        "node_update" => {
            let when = body.get("when").and_then(|w| w.as_str()).unwrap_or("quiet");
            let by = body
                .get("by")
                .and_then(|b| b.as_str())
                // Only this node acts for an organization.
                .filter(|b| *b != crate::fleet_notice::ORG)
                .map(str::to_owned)
                .unwrap_or_else(|| "peer".into());
            let st = crate::servicing::request(inner, when, &crate::caller::asks(&by))?;
            Ok(serde_json::to_value(st)?)
        }
        "node_update_cancel" => {
            let by = body
                .get("by")
                .and_then(|b| b.as_str())
                .filter(|b| *b != crate::fleet_notice::ORG && *b != "system")
                .unwrap_or("peer");
            let cancelled = crate::servicing::cancel(inner, &crate::caller::asks(by))?;
            Ok(json!({ "ok": true, "cancelled": cancelled }))
        }
        "node_update_check" => {
            let r = crate::servicing::check_async(inner.clone()).await?;
            Ok(
                json!({ "ok": true, "latest": r.version, "behind": inner.servicing.newer().is_some() }),
            )
        }
        "node_update_status" => Ok(crate::servicing::status_json(inner)),
        "signin_status" => Ok(crate::signin::status_json(inner)),
        // A renewal passed on by a peer (Part 2 §5.4). The request proves
        // itself with the subject's key; only the root node serves it.
        "cert_renew" => {
            let req: aspen_wire::identity::RenewRequest = serde_json::from_value(body)?;
            let files = inner
                .data_dir
                .as_deref()
                .map(crate::mesh::MeshFiles::new)
                .ok_or_else(|| anyhow!("no data folder"))?;
            Ok(json!(crate::people::renew(&files, &req)?))
        }
        "agent_moved" => Ok(json!({ "to": inner.moved_to(agent) })),
        "agent_forget_plan" => Ok(json!({ "plan": crate::forget::plan(&node, agent)? })),
        "agent_forget" => crate::forget::run(&node, agent),
        "move_repo_plan" => {
            let repo = body
                .get("repo")
                .and_then(|r| r.as_str())
                .unwrap_or_default();
            let p = crate::repomove::plan(
                inner,
                agent,
                std::path::Path::new(repo),
                body.get("as").and_then(|a| a.as_str()),
            )?;
            Ok(json!({ "plan": p }))
        }
        "move_repo" => {
            let repo = body
                .get("repo")
                .and_then(|r| r.as_str())
                .unwrap_or_default();
            crate::repomove::run(
                &node,
                agent,
                std::path::Path::new(repo),
                body.get("memory").and_then(|m| m.as_bool()).unwrap_or(true),
                body.get("as").and_then(|a| a.as_str()),
            )
            .await
        }
        "machine_notices" => crate::machine_notes::list(inner),
        "machine_notice_post" => {
            crate::machine_notes::post(inner, &serde_json::from_value(body.clone())?)
        }
        "machine_notice_retract" => {
            crate::machine_notes::retract(inner, body["id"].as_str().unwrap_or_default())
        }
        "runtime_status" => Ok(crate::runtimes::status_json(inner)),
        "runtime_check" => {
            crate::runtimes::refresh(inner).await;
            Ok(crate::runtimes::status_json(inner))
        }
        "runtime_update" | "runtime_again" | "runtime_dismiss" => {
            let harness = body
                .get("harness")
                .and_then(|h| h.as_str())
                .unwrap_or_default();
            match op {
                "runtime_update" => {
                    let by = body.get("by").and_then(|b| b.as_str()).unwrap_or(peer);
                    let by = crate::caller::asks(by);
                    Ok(json!({ "run": crate::runtimes::update(inner, harness, &by).await? }))
                }
                "runtime_again" => {
                    Ok(json!({ "again": crate::runtimes::start_idle_again(inner, harness).await? }))
                }
                _ => {
                    crate::runtimes::dismiss(inner, harness);
                    Ok(json!({ "ok": true }))
                }
            }
        }
        "signin_check" => {
            crate::signin::refresh(inner).await;
            Ok(crate::signin::status_json(inner))
        }
        "signin_start" => {
            let harness = body
                .get("harness")
                .and_then(|h| h.as_str())
                .unwrap_or("claude");
            let by = body
                .get("by")
                .and_then(|b| b.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| peer.to_owned());
            Ok(json!({ "job": crate::signin::start(inner, harness, &by).await? }))
        }
        "signin_code" => {
            let id = body.get("id").and_then(|i| i.as_str()).unwrap_or_default();
            let code = body
                .get("code")
                .and_then(|c| c.as_str())
                .unwrap_or_default();
            Ok(json!({ "job": crate::signin::submit_code(inner, id, code).await? }))
        }
        "signin_cancel" => {
            let id = body.get("id").and_then(|i| i.as_str()).unwrap_or_default();
            Ok(json!({ "job": crate::signin::cancel(inner, id)? }))
        }
        "signin_confirm" => {
            let harness = body
                .get("harness")
                .and_then(|i| i.as_str())
                .unwrap_or("claude");
            crate::signin::confirm(inner, harness)?;
            Ok(json!({ "ok": true }))
        }
        "trust_seen" => {
            crate::authz::mark_trust_seen(inner);
            Ok(json!({ "ok": true }))
        }
        "node_autostart" => Ok(crate::servicing::autostart_json(inner)),
        "node_autostart_set" => {
            let enabled = body
                .get("enabled")
                .and_then(|e| e.as_bool())
                .unwrap_or(true);
            let pid = crate::servicing::launch_cli(
                inner,
                &["autostart", if enabled { "enable" } else { "disable" }],
            )?;
            Ok(json!({ "started": true, "pid": pid, "enabled": enabled }))
        }
        "search" => {
            // This node's answer only (the asker merges): from the index,
            // ranked, every kind (PROPOSALS-2026-12-I §I1).
            let mut p: crate::search::Params =
                serde_json::from_value(body.clone()).unwrap_or_default();
            p.repo = None;
            let inner2 = inner.clone();
            Ok(
                tokio::task::spawn_blocking(move || crate::search::search_node(&inner2, &p))
                    .await?,
            )
        }
        "adoptions" => Ok(json!(inner
            .store
            .adoptions(true)?
            .iter()
            .map(crate::adoption::adoption_json)
            .collect::<Vec<_>>())),
        "adoption" => {
            let id = body
                .get("id")
                .and_then(|i| i.as_i64())
                .ok_or_else(|| anyhow!("missing id"))?;
            let how = body
                .get("action")
                .and_then(|a| a.as_str())
                .ok_or_else(|| anyhow!("missing action"))?;
            crate::adoption::resolve(&node, id, how, body.get("name").and_then(|n| n.as_str()))
                .await
        }
        "node_settings" => {
            let dir = inner
                .data_dir
                .as_deref()
                .ok_or_else(|| anyhow!("node has no data dir"))?;
            Ok(serde_json::to_value(crate::settings::load(dir))?)
        }
        "node_settings_set" => {
            crate::settings::Settings::check_afar(&body)?;
            crate::settings::change(inner, &body)?;
            Ok(json!({ "ok": true }))
        }
        "node_backup"
        | "node_backup_set"
        | "node_backup_now"
        | "node_backup_work"
        | "node_backup_open"
        | "node_backup_plan"
        | "node_backup_restore"
        | "node_backup_close"
        | "node_backup_keep" => crate::backup_run::serve(inner, op, &body).await,
        "speech" | "speech_say" | "speech_drop" => crate::speech::serve(inner, op, body).await,
        "node_update_policy" => {
            let policy: crate::settings::UpdateSettings =
                serde_json::from_value(body.get("policy").cloned().unwrap_or(Value::Null))
                    .map_err(|e| anyhow!("bad policy: {e}"))?;
            policy.validate()?;
            let dir = inner
                .data_dir
                .as_deref()
                .ok_or_else(|| anyhow!("node has no data dir"))?;
            let mut s = crate::settings::load(dir);
            s.update = policy;
            crate::settings::save(dir, &s)?;
            Ok(json!({ "ok": true }))
        }
        "node_logs" => {
            let n = body.get("lines").and_then(|v| v.as_u64()).unwrap_or(200) as usize;
            let dir = inner
                .data_dir
                .as_deref()
                .ok_or_else(|| anyhow!("node has no data dir"))?;
            Ok(json!({ "lines": crate::servicing::tail_log(dir, n) }))
        }
        other => Err(anyhow!("unknown remote op {other:?}")),
    }
}

// ----------------------------------------------------------------- dialing

/// Dial every configured peer with a URL, forever, with backoff. Idempotent:
/// safe to call again after the config changes — only peers without a
/// running dialer get one, the roster ticker starts once, and the relay
/// client starts when a relay is (newly) configured.
pub fn ensure_dialers(inner: Arc<NodeInner>) {
    let Some(mesh) = inner.mesh() else { return };
    for peer in mesh.peers() {
        let name = peer.cert.node.clone();
        // Candidates: the configured URL, then whatever the peer advertises.
        if dial_candidates(&mesh, &name).is_empty() {
            continue;
        }
        if !mesh.dialing.lock().unwrap().insert(name.clone()) {
            continue; // already dialing this peer
        }
        let inner = inner.clone();
        tokio::spawn(async move {
            loop {
                // Stop when the mesh is gone or this peer was removed.
                let Some(m) = inner.mesh() else { break };
                if !m.peers().iter().any(|p| p.cert.node == name) {
                    m.dialing.lock().unwrap().remove(&name);
                    break;
                }
                let candidates = dial_candidates(&m, &name);
                if candidates.is_empty() {
                    m.dialing.lock().unwrap().remove(&name);
                    break;
                }
                // Only one DIRECT link per peer; a relay link doesn't stop
                // us — a direct one supersedes it (run_link handles that).
                let already = m
                    .link_kind
                    .lock()
                    .unwrap()
                    .get(&name)
                    .is_some_and(|k| k == "direct");
                // Best candidate first; none = all backing off. The
                // configured URL is retried at least every minute, a
                // learned one may sleep up to ten.
                let configured = m
                    .peers()
                    .iter()
                    .find(|p| p.cert.node == name)
                    .and_then(|p| p.url.clone());
                let ready = m.order_urls(&candidates);
                if !already && !ready.is_empty() {
                    let url = ready[0].clone();
                    let cap = if configured.as_deref() == Some(url.as_str()) {
                        BACKOFF_CAP_CONFIGURED
                    } else {
                        BACKOFF_CAP_LEARNED
                    };
                    let dialed =
                        tokio::time::timeout(DIAL_TIMEOUT, tokio_tungstenite::connect_async(&url))
                            .await
                            .map_err(|_| {
                                anyhow!("connect timed out after {}s", DIAL_TIMEOUT.as_secs())
                            })
                            .and_then(|r| r.map_err(|e| anyhow!("{e}")));
                    match dialed {
                        Ok((ws, _)) => {
                            // An open socket isn't a link yet: `run_link`
                            // marks the dial good when the peer admits us.
                            let before = m.last_ok(&url);
                            tracing::debug!(peer = %name, url = %url, "direct dial connected");
                            let (mut sink, mut stream) = ws.split();
                            let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
                            let (in_tx, in_rx) = mpsc::unbounded_channel::<String>();
                            let writer = tokio::spawn(async move {
                                while let Some(f) = out_rx.recv().await {
                                    if sink
                                        .send(tokio_tungstenite::tungstenite::Message::text(f))
                                        .await
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                            });
                            let reader = tokio::spawn(async move {
                                while let Some(Ok(msg)) = stream.next().await {
                                    if let tokio_tungstenite::tungstenite::Message::Text(t) = msg {
                                        if in_tx.send(t.to_string()).is_err() {
                                            break;
                                        }
                                    }
                                }
                            });
                            let ended =
                                run_link(inner.clone(), out_tx, in_rx, None, Some(&url)).await;
                            writer.abort();
                            reader.abort();
                            // Refused before the link was up (an expired
                            // certificate, another mesh, a revoked peer):
                            // a failed dial, so it backs off like one.
                            if let Err(e) = ended {
                                let msg = format!("{e:#}");
                                if m.last_ok(&url) == before && !linking_again(&msg) {
                                    let n = m.url_failed(&url, &msg, cap);
                                    if n == 1 {
                                        tracing::info!(peer = %name, url = %url, error = %msg, "no link after a direct dial; backing off");
                                    } else {
                                        tracing::debug!(peer = %name, url = %url, fails = n, error = %msg, "no link after a direct dial");
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            let n = m.url_failed(&url, &e.to_string(), cap);
                            // First failure of a URL is news; the rest are
                            // the backoff doing its job.
                            if n == 1 {
                                tracing::info!(peer = %name, url = %url, error = %e, "direct dial failed; backing off");
                            } else {
                                tracing::debug!(peer = %name, url = %url, fails = n, error = %e, "direct dial failed");
                            }
                            // A relay link is fine; only complain when
                            // there is no link at all.
                            if !m.link_up(&name) {
                                m.note(&name, |h| {
                                    h.last_error = Some(format!("dial {url} failed: {e}"));
                                    h.last_error_at = Some(crate::store::now_epoch());
                                });
                            }
                        }
                    }
                }
                // Pace: a relay link carrying the peer → probe for a direct
                // one every 30s; otherwise as soon as a candidate is out of
                // backoff (at least 1s, at most 30s between looks).
                // Decide on a fresh candidate list: the peer's advertisement
                // usually lands over the relay link during the first dial.
                let carried = inner.mesh().is_some_and(|m| m.link_up(&name));
                let (untried, next_in) = inner
                    .mesh()
                    .map(|m| {
                        let fresh = dial_candidates(&m, &name);
                        (m.has_untried(&fresh), m.next_try_in(&fresh))
                    })
                    .unwrap_or((false, 5.0));
                let wait = if carried && !untried {
                    30.0
                } else {
                    next_in.clamp(1.0, 30.0)
                };
                tokio::select! {
                    _ = tokio::time::sleep(std::time::Duration::from_secs_f64(wait)) => {}
                    _ = m.redial.notified() => {}
                }
            }
        });
    }
    // Periodic roster refresh so turn states stay roughly current.
    if !mesh
        .ticker_started
        .swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        let inner2 = inner.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                broadcast_roster(&inner2);
            }
        });
        // Certificates (Part 2 §5.4): live links checked every 15 s, so a
        // revoked or expired peer is dropped well within 60 s; this node's
        // own certificate renewed once it is due (checked on the same tick,
        // which costs nothing until then).
        let inner3 = inner.clone();
        tokio::spawn(async move {
            // After a failed renewal, wait 10 minutes before the next try.
            let mut wait: u32 = 0;
            let mut contact = Default::default();
            loop {
                crate::apart::tick(&inner3, &mut contact);
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                trust_sweep(&inner3);
                // Memberships made with `aspen login` renew with their
                // organization's controller (proposals 2026-12-K), on their
                // own schedule and back-off.
                // The report goes first: a renewal may depend on it.
                crate::fleet::report_due(&inner3).await;
                crate::grove::renew_due(&inner3).await;
                crate::grove::fetch_notices(&inner3).await;
                // A workspace's node tells its controller whether it's at
                // work (w-354a); nothing on any other node.
                crate::workspace::report_due(&inner3).await;
                // Versions this node's person published wait here for the
                // organization's catalog when the controller was away.
                crate::catalog::ask_due(&inner3).await;
                if wait > 0 {
                    wait -= 1;
                    continue;
                }
                match renew_if_due(&inner3).await {
                    Ok(true) => tracing::info!("certificate renewed"),
                    Ok(false) => {}
                    Err(e) => {
                        tracing::warn!(error = %e, "certificate renewal failed; trying again in 10 minutes");
                        wait = 40;
                    }
                }
            }
        });
    }

    // Keep a client on every configured rendezvous relay — the fallback
    // for peers with no direct path, and the mailbox for peers that are
    // offline. A client whose URL is removed from the config exits.
    // The relay this node hosts is one it is a client of too: a relay
    // host was not registered on its own relay, so anything addressed to
    // it there — a console attaching to the node whose relay it reached —
    // came back undeliverable, and the host never showed as present.
    if let Some(u) = inner.self_relay.get() {
        mesh.discovered_relays
            .lock()
            .unwrap()
            .entry(u.clone())
            .or_insert_with(|| mesh.identity.node.clone());
    }
    let mut relay_urls = mesh.relay_urls();
    for u in mesh.discovered_relays.lock().unwrap().keys() {
        if !relay_urls.contains(u) {
            relay_urls.push(u.clone());
        }
    }
    for relay_url in relay_urls {
        if mesh.relay_running.lock().unwrap().insert(relay_url.clone()) {
            spawn_relay_client(inner.clone(), relay_url);
        }
    }
    // Pending mail for peers with no live link: hand it to a relay mailbox,
    // and re-hand it if it stays pending (mailbox full/lost, peer never
    // present). The delivery engine does the same on every tick.
    if !mesh
        .mail_ticker_started
        .swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        let inner3 = inner.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                for r in inner3.store.pending_recipients().unwrap_or_default() {
                    inner3.tick_delivery(&r);
                }
            }
        });
    }
}

/// Direct dial URLs for a peer: the configured one first, then what the
/// peer advertises (deduped, never our own address).
pub fn dial_candidates(mesh: &MeshState, peer: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(u) = mesh
        .peers()
        .iter()
        .find(|p| p.cert.node == peer)
        .and_then(|p| p.url.clone())
    {
        out.push(u);
    }
    if let Some(a) = mesh
        .health
        .lock()
        .unwrap()
        .get(peer)
        .and_then(|h| h.advertised.clone())
    {
        for u in a.dial_urls {
            if !out.contains(&u) {
                out.push(u);
            }
        }
    }
    out
}

/// A relay refused this node's registration, or dropped it (`Rejected`).
#[derive(Debug)]
pub struct RelayRejected {
    pub reason: String,
    pub code: Option<String>,
}

impl std::fmt::Display for RelayRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "relay rejected this node: {}", self.reason)
    }
}

impl std::error::Error for RelayRejected {}

/// Seconds to wait after the `n`th rejection in a row: 5, doubling, at
/// most 5 minutes. A rejection comes after the connection succeeds, so
/// the dial backoff never grows for it.
pub fn reject_wait(n: u32) -> u64 {
    (5u64 << n.saturating_sub(1).min(10)).min(300)
}

/// Maintain one relay connection, muxing per-peer federation links over it.
fn spawn_relay_client(inner: Arc<NodeInner>, relay_url: String) {
    tokio::spawn(async move {
        let mut rejects: u32 = 0;
        loop {
            let Some(mesh) = inner.mesh() else { break };
            // An organization that said this machine is out: no dialing
            // its relays until `aspen login` reloads the membership.
            if let Some(why) = mesh.relay_halted(&relay_url) {
                mesh.note_relay(&relay_url, Some(why));
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                continue;
            }
            let wanted = mesh.relay_urls().contains(&relay_url)
                || mesh
                    .discovered_relays
                    .lock()
                    .unwrap()
                    .contains_key(&relay_url);
            if !wanted {
                mesh.relay_running.lock().unwrap().remove(&relay_url);
                break;
            }
            if mesh.relay_known(&relay_url, &advertised(&inner).relay_urls) {
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                continue;
            }
            // The relay under every name we know for it: the configured
            // URL plus the other addresses its host advertises (one relay,
            // many names — a hostname that resolves badly from here must
            // not keep us off a relay reachable by IP).
            let cands = relay_candidates(&mesh, &relay_url);
            let ready = mesh.order_urls(&cands);
            let Some(dial) = ready.first().cloned() else {
                let wait = mesh.next_try_in(&cands).clamp(1.0, 60.0);
                tokio::time::sleep(std::time::Duration::from_secs_f64(wait)).await;
                continue;
            };
            let cap = if dial == relay_url {
                BACKOFF_CAP_CONFIGURED
            } else {
                BACKOFF_CAP_LEARNED
            };
            match relay_session(&inner, &relay_url, &dial).await {
                Ok(()) => {
                    // Clean end (relay closed): try again shortly.
                    rejects = 0;
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
                Err(e) if e.downcast_ref::<RelayRejected>().is_some() => {
                    let r = e.downcast_ref::<RelayRejected>().unwrap();
                    let org = mesh.relay_mesh(&relay_url);
                    mesh.note_relay(&relay_url, Some(format!("{e}")));
                    match r.code.as_deref() {
                        Some(c) if crate::grove::halts(c) => {
                            tracing::warn!(relay = %relay_url, code = c, reason = %r.reason, "relay says this machine is out of the organization");
                            crate::grove::halt(&inner, &org, c);
                            // A relay with no controller behind it can't
                            // halt anything: back off like any rejection.
                            if mesh.relay_halted(&relay_url).is_some() {
                                rejects = 0;
                                continue;
                            }
                        }
                        Some("cert_expired") => crate::grove::renew_soon(&inner, &org),
                        _ => {}
                    }
                    rejects = rejects.saturating_add(1);
                    let wait = reject_wait(rejects);
                    if rejects == 1 || wait == 300 {
                        tracing::info!(relay = %relay_url, code = ?r.code, reason = %r.reason, wait, "relay rejected this node; backing off");
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                }
                Err(e) => {
                    rejects = 0;
                    let was_up = mesh.relay_up.lock().unwrap().contains_key(&relay_url);
                    let n = mesh.url_failed(&dial, &e.to_string(), cap);
                    if n == 1 || was_up {
                        tracing::info!(relay = %relay_url, dial = %dial, error = %e, "relay session ended; backing off");
                    } else {
                        tracing::debug!(relay = %relay_url, dial = %dial, fails = n, error = %e, "relay dial failed");
                    }
                    mesh.note_relay(&relay_url, Some(format!("{e}")));
                    let wait = mesh.next_try_in(&cands).clamp(1.0, 60.0);
                    tokio::time::sleep(std::time::Duration::from_secs_f64(wait)).await;
                }
            }
        }
    });
}

/// Pull a peer's boards and merge them (newer wins per id, tombstones
/// included). If anything changed, our digest changes and the next roster
/// lets everyone else pull from us. Each field is checked against what the
/// peer's owner may change (PROPOSALS-2026-12-I Part 2 §5.3).
async fn sync_boards_from(inner: &Arc<NodeInner>, peer: &str) {
    let gate = crate::authz::MergeGate::for_peer(inner, peer);
    let refused = std::sync::atomic::AtomicUsize::new(0);
    pull_table(inner, peer, "boards", "boards", |v: &Value| {
        merge_board(inner, &gate, v).unwrap_or_else(|| {
            refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            false
        })
    })
    .await;
    log_refused(&gate, "boards", refused.into_inner());
}

/// Merge one of a peer's boards: `None` when refused, else whether it
/// changed anything. Membership changes made on another console reach
/// this node's agents the same way (boards.rs).
fn merge_board(inner: &Arc<NodeInner>, gate: &crate::authz::MergeGate, v: &Value) -> Option<bool> {
    let b = gate_board(inner, gate, v)?;
    let changed = crate::boards::upsert_and_notify(inner, &b).unwrap_or(false);
    if changed {
        crate::joining::poke(&b.id);
        if let Some(after) = crate::boards::find(inner, &b.id) {
            note_via(
                inner,
                gate,
                "board",
                &b.id,
                after
                    .edited_by
                    .as_ref()
                    .and_then(|e| e.get("node"))
                    .and_then(|n| n.as_str()),
                after.updated_at,
            );
        }
    }
    Some(changed)
}

/// A peer's board as this node may take it: `None` when it is too far
/// ahead of this clock, or new from a peer whose owner isn't the mesh's
/// owner; otherwise with each field the peer's owner may not change put
/// back to ours, its stamp dropped, so the merge keeps ours.
fn gate_board(
    inner: &Arc<NodeInner>,
    gate: &crate::authz::MergeGate,
    inc: &Value,
) -> Option<crate::store::Board> {
    let stamps = inc.get("stamps").and_then(|s| s.as_object());
    let latest = stamps
        .into_iter()
        .flat_map(|m| m.values())
        .filter_map(|t| t.as_f64())
        .fold(
            inc.get("updated_at")
                .and_then(|t| t.as_f64())
                .unwrap_or(0.0),
            f64::max,
        );
    if !gate.fresh(latest) {
        return None;
    }
    let id = inc.get("id").and_then(|i| i.as_str())?;
    let held = crate::boards::find(inner, id);
    // Whose the peer is counts in the project's own mesh: what this node
    // holds says which that is, not the peer.
    let mesh = held
        .as_ref()
        .and_then(|b| b.mesh.clone())
        .or_else(|| {
            let m = inc.get("mesh").and_then(|m| m.as_str());
            m.filter(|_| held.is_none()).map(str::to_owned)
        })
        .or_else(|| inner.mesh().map(|m| m.mesh_name()))
        .unwrap_or_default();
    let gate = &gate.in_mesh(inner, &mesh);
    let mut v = inc.clone();
    gate_joins(inner, gate, &mesh, held.as_ref(), &mut v);
    if gate.trusted() {
        return serde_json::from_value(v).ok();
    }
    // A project with no role list allows only the owner, so a new one from
    // anyone else is refused.
    let cur = serde_json::to_value(held?).ok()?;
    let o = v.as_object_mut()?;
    // Each `agents` entry the peer changed must be true to it (Proposal J
    // §4.4); one that isn't is put back to ours.
    if let Some(Value::Array(theirs)) = o.get("agents").cloned() {
        let ours: Vec<Value> = cur
            .get("agents")
            .and_then(|a| a.as_array().cloned())
            .unwrap_or_default();
        let sender_key = crate::boards::node_key_in(inner, &gate.peer, &mesh)?;
        let may_run = gate.may(id, crate::authz::Cap::AgentJoin);
        let may_admin = gate.may(id, crate::authz::Cap::ProjectAdmin);
        let kept: Vec<Value> = theirs
            .into_iter()
            .filter_map(|e| {
                let held = ours.iter().find(|x| x.get("id") == e.get("id"));
                if held == Some(&e) {
                    return Some(e);
                }
                let node = e.get("node").and_then(|n| n.as_str()).unwrap_or("");
                let node_is_senders = node == gate.peer
                    || crate::boards::node_key_in(inner, node, &mesh).as_ref() == Some(&sender_key);
                if crate::authz::agent_entry_allowed(&e, &sender_key, node_is_senders, may_run, may_admin) {
                    Some(e)
                } else {
                    tracing::warn!(peer = %gate.peer, project = id, agent = ?e.get("agent"), "refused an agents entry that isn't the sender's to make");
                    held.cloned()
                }
            })
            .collect();
        o.insert("agents".into(), Value::Array(kept));
    }
    // The same for who answers (asking.rs).
    if let Some(Value::Array(theirs)) = o.get("answers").cloned() {
        let ours: Vec<Value> = cur
            .get("answers")
            .and_then(|a| a.as_array().cloned())
            .unwrap_or_default();
        let sender_key = crate::boards::node_key_in(inner, &gate.peer, &mesh)?;
        let is_senders = |node: &str| {
            node == gate.peer
                || (node != inner.node_name()
                    && crate::boards::node_key_in(inner, node, &mesh).as_ref() == Some(&sender_key))
        };
        let may_run = gate.may(id, crate::authz::Cap::AgentRun);
        let may_admin = gate.may(id, crate::authz::Cap::ProjectAdmin);
        let kept: Vec<Value> = theirs
            .into_iter()
            .filter_map(|e| {
                let held = ours.iter().find(|x| x.get("id") == e.get("id"));
                if held == Some(&e)
                    || crate::asking::entry_allowed(
                        &e,
                        held,
                        &sender_key,
                        &is_senders,
                        may_run,
                        may_admin,
                    )
                {
                    return Some(e);
                }
                // An older version of what's held isn't a change to refuse.
                held.cloned()
            })
            .collect();
        o.insert("answers".into(), Value::Array(kept));
    }
    // And for the project's code (code.rs).
    if let Some(Value::Array(theirs)) = o.get("code").cloned() {
        let ours: Vec<Value> = cur
            .get("code")
            .and_then(|a| a.as_array().cloned())
            .unwrap_or_default();
        let sender_key = crate::boards::node_key_in(inner, &gate.peer, &mesh)?;
        let is_senders = |node: &str| {
            node == gate.peer
                || (node != inner.node_name()
                    && crate::boards::node_key_in(inner, node, &mesh).as_ref() == Some(&sender_key))
        };
        let may_join = gate.may(id, crate::authz::Cap::AgentJoin);
        let may_admin = gate.may(id, crate::authz::Cap::ProjectAdmin);
        let kept: Vec<Value> = theirs
            .into_iter()
            .filter_map(|e| {
                let held = ours.iter().find(|x| x.get("id") == e.get("id"));
                if held == Some(&e)
                    || crate::code::entry_allowed(
                        &e,
                        held,
                        &sender_key,
                        &is_senders,
                        may_join,
                        may_admin,
                    )
                {
                    return Some(e);
                }
                held.cloned()
            })
            .collect();
        o.insert("code".into(), Value::Array(kept));
    }
    for &f in crate::store::BOARD_FIELDS {
        let Some(cap) = crate::authz::board_field_cap(f) else {
            continue;
        };
        if gate.may(id, cap) {
            continue;
        }
        match cur.get(f) {
            Some(c) => o.insert(f.to_owned(), c.clone()),
            None => o.remove(f),
        };
        if let Some(st) = o.get_mut("stamps").and_then(|s| s.as_object_mut()) {
            st.remove(f);
        }
    }
    serde_json::from_value(v).ok()
}

/// Each `joins` entry that isn't the peer's to make is put back to ours, or
/// left out (join.rs). An organization's project never says that it joined
/// one, whoever sends it.
fn gate_joins(
    inner: &Arc<NodeInner>,
    gate: &crate::authz::MergeGate,
    mesh: &str,
    held: Option<&crate::store::Board>,
    v: &mut Value,
) {
    // Anything but a list is as good as none.
    let theirs = match v.get("joins") {
        None | Some(Value::Null) => return,
        Some(j) => j.as_array().cloned().unwrap_or_default(),
    };
    let id = v["id"].as_str().unwrap_or("").to_owned();
    let owner = inner.mesh().is_none_or(|m| {
        let of_org = m
            .configs()
            .iter()
            .any(|c| c.mesh == mesh && c.controller.is_some());
        !of_org && m.owner_peer_in(&gate.peer, mesh)
    });
    let may_admin = gate.may(&id, crate::authz::Cap::ProjectAdmin);
    let ours: Vec<Value> = held
        .and_then(|b| b.joins.as_ref()?.as_array().cloned())
        .unwrap_or_default();
    let kept: Vec<Value> = theirs
        .into_iter()
        .filter_map(|e| {
            let held = ours.iter().find(|x| x.get("id") == e.get("id"));
            if held == Some(&e) || crate::join::entry_allowed(&e, owner, may_admin) {
                return Some(e);
            }
            tracing::warn!(peer = %gate.peer, project = id, entry = ?e.get("id"), "refused what a peer said about a join, because it isn't the peer's to say");
            held.cloned()
        })
        .collect();
    if let Some(o) = v.as_object_mut() {
        if kept.is_empty() {
            o.remove("joins");
            if let Some(st) = o.get_mut("stamps").and_then(|s| s.as_object_mut()) {
                st.remove("joins");
            }
        } else {
            o.insert("joins".into(), Value::Array(kept));
        }
    }
}

/// Whether to pull the mesh-wide library (skills, templates, harness
/// defaults, plugins) from `peer`: both this node and the peer are the
/// primary mesh's owner's. The library is of no project, so the primary
/// mesh decides, and a peer of another mesh never brings a plugin.
fn library_sync(inner: &Arc<NodeInner>, peer: &str) -> bool {
    crate::caller::local(inner).mesh_owner
        && inner
            .mesh()
            .is_none_or(|m| m.owner_peer_in(peer, &m.mesh_name()))
}

/// Remember the peer a version came through when that peer didn't make
/// it, so the console shows "by X, via P".
fn note_via(
    inner: &Arc<NodeInner>,
    gate: &crate::authz::MergeGate,
    kind: &str,
    id: &str,
    made_on: Option<&str>,
    at: f64,
) {
    if made_on.is_some_and(|n| n != gate.peer) {
        inner.store.set_via(kind, id, &gate.peer, at);
    }
}

fn log_refused(gate: &crate::authz::MergeGate, what: &str, n: usize) {
    if n > 0 {
        tracing::info!(
            peer = %gate.peer,
            what,
            n,
            "refused versions the peer's owner ({}) may not write, or stamped too far ahead",
            gate.who()
        );
    }
}

/// Pull a peer's project-file manifest and merge it entry by entry
/// (PROPOSALS-2026-11-A §5); the blobs follow on their own. An entry is
/// taken when the peer's owner may write the project's files.
async fn sync_project_files_from(inner: &Arc<NodeInner>, peer: &str) {
    let gate = crate::authz::MergeGate::for_peer(inner, peer);
    let refused = std::sync::atomic::AtomicUsize::new(0);
    pull_table(
        inner,
        peer,
        "project_files",
        "project files",
        |e: &crate::projfiles::FileEntry| {
            merge_file(inner, &gate, e).unwrap_or_else(|| {
                refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                false
            })
        },
    )
    .await;
    log_refused(&gate, "project files", refused.into_inner());
}

/// Merge one of a peer's file entries: `None` when refused, else whether
/// it changed anything.
fn merge_file(
    inner: &Arc<NodeInner>,
    gate: &crate::authz::MergeGate,
    e: &crate::projfiles::FileEntry,
) -> Option<bool> {
    // What this node holds already isn't a write.
    if inner
        .store
        .file_entry(&e.project, &e.path)
        .ok()
        .flatten()
        .as_ref()
        == Some(e)
    {
        return Some(false);
    }
    let gate = &gate.about(inner, &e.project);
    if !gate.fresh(e.at) || !gate.may(&e.project, crate::authz::Cap::FilesWrite) {
        return None;
    }
    let changed = crate::projfiles::merge_incoming(inner, e);
    if changed {
        crate::joining::poke(&e.project);
        let made_on = e.edited_by.as_ref().map(|b| b.node.as_str());
        note_via(
            inner,
            gate,
            "file",
            &format!("{}\0{}", e.project, e.path),
            made_on,
            e.at,
        );
    }
    Some(changed)
}

/// Pull a peer's work ledger (PROPOSALS-2026-12-G §G1), merged per item.
/// An item is taken when the peer's owner may write the project's work,
/// or, for a new item, send it a request.
async fn sync_work_from(inner: &Arc<NodeInner>, peer: &str) {
    let gate = crate::authz::MergeGate::for_peer(inner, peer);
    let refused = std::sync::atomic::AtomicUsize::new(0);
    pull_table(
        inner,
        peer,
        "project_work",
        "work items",
        |w: &crate::work::WorkItem| {
            merge_work(inner, &gate, w).unwrap_or_else(|| {
                refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                false
            })
        },
    )
    .await;
    log_refused(&gate, "work items", refused.into_inner());
}

/// Merge one of a peer's work items: `None` when refused, else whether it
/// changed anything.
fn merge_work(
    inner: &Arc<NodeInner>,
    gate: &crate::authz::MergeGate,
    w: &crate::work::WorkItem,
) -> Option<bool> {
    let latest = w
        .stamps
        .values()
        .copied()
        .fold(w.edited.max(w.at), f64::max);
    let held = inner.store.work_item(&w.id).ok().flatten();
    if held.as_ref() == Some(w) {
        return Some(false);
    }
    let gate = &gate.about(inner, &w.project);
    let ok = gate.fresh(latest)
        && match &held {
            None => {
                gate.may(&w.project, crate::authz::Cap::WorkWrite)
                    || (w.is_open_request() && gate.may(&w.project, crate::authz::Cap::WorkRequest))
            }
            // An item that moves is judged in both projects, each in its
            // own mesh.
            Some(h) => {
                gate.may(&w.project, crate::authz::Cap::WorkWrite)
                    && gate
                        .about(inner, &h.project)
                        .may(&h.project, crate::authz::Cap::WorkWrite)
            }
        };
    if !ok {
        return None;
    }
    // A project's home passes on what its members wrote. What it wrote
    // itself speaks for no one, and is one thing only (w-b917).
    let homes_own = |b: &crate::caller::By| {
        b.node == gate.peer && b.person == format!("owner@{}", gate.peer) && b.console.is_none()
    };
    if gate.home_of(&w.project)
        && w.edited_by.as_ref().is_some_and(homes_own)
        && !crate::standards::a_home_may_write(inner, w)
    {
        return None;
    }
    let changed = crate::work::merge_incoming(inner, w);
    if changed {
        crate::joining::poke(&w.project);
        if let Ok(Some(after)) = inner.store.work_item(&w.id) {
            let made_on = after.edited_by.as_ref().map(|b| b.node.as_str());
            note_via(
                inner,
                gate,
                "work",
                &w.id,
                made_on,
                after.edited.max(after.at),
            );
        }
    }
    Some(changed)
}

/// (peer, project) → (the peer's digest, ours) after the last pull.
type Settled = Mutex<HashMap<(String, String), (String, String)>>;
static SETTLED: std::sync::OnceLock<Settled> = std::sync::OnceLock::new();

/// Look again at what peers offered: what this node judges it by changed,
/// such as a catalog that came after the item about its version.
pub(crate) fn look_again() {
    if let Some(s) = SETTLED.get() {
        s.lock().unwrap().clear();
    }
}

/// Pull, from a peer that sends a project map (`sync: 2`), each project
/// whose digest differs from this node's, part by part (Proposal J §4.3).
/// One pass for each peer at a time; the next roster starts another.
async fn sync_projects_from(
    inner: &Arc<NodeInner>,
    peer: &str,
    link_mesh: &str,
    theirs: Vec<(String, String)>,
) {
    static PULLING: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    let pulling = PULLING.get_or_init(Default::default);
    let inner2 = inner.clone();
    let peer2 = peer.to_owned();
    let ids: Vec<String> = theirs.iter().map(|(id, _)| id.clone()).collect();
    let of = link_mesh.to_owned();
    let (ours, meshes, holding) = match tokio::task::spawn_blocking(move || {
        // The projects both this node and the peer hold (Proposal J
        // §4.3): nothing else is taken from it.
        let t = crate::holders::Projects::load(&inner2);
        let who = crate::holders::Peer::load(&inner2, &peer2);
        let holding: std::collections::HashSet<String> = ids
            .into_iter()
            .filter(|id| t.i_hold(&inner2, id) && t.peer_offers(&inner2, id, &who, &of))
            .collect();
        (
            inner2.store.project_digests(),
            crate::boards::project_meshes(&inner2),
            holding,
        )
    })
    .await
    {
        Ok(v) => v,
        Err(_) => return,
    };
    // A pull that left the two copies different (a write the peer won't
    // take is held here, Part 2 §5.3) isn't repeated until either side's
    // digest moves.
    let settled = SETTLED.get_or_init(Default::default);
    let want: Vec<(String, String, crate::store::ProjectDigest)> = theirs
        .into_iter()
        .filter_map(|(id, d)| {
            // A project of another mesh never comes over this link, nor
            // one this node or the peer doesn't hold.
            if meshes.get(&id).is_some_and(|m| m != link_mesh) || !holding.contains(&id) {
                return None;
            }
            let have = ours.get(&id).cloned().unwrap_or_default();
            let mine = have.combined();
            if ours.contains_key(&id) && mine == d {
                return None;
            }
            let key = (peer.to_owned(), id.clone());
            if settled.lock().unwrap().get(&key) == Some(&(d.clone(), mine)) {
                return None;
            }
            Some((id, d, have))
        })
        .collect();
    if want.is_empty() || !pulling.lock().unwrap().insert(peer.to_owned()) {
        return;
    }
    tracing::debug!(
        peer,
        n = want.len(),
        "projects differ from the peer's; pulling them"
    );
    struct Done<'a>(&'a Mutex<std::collections::HashSet<String>>, String);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            self.0.lock().unwrap().remove(&self.1);
        }
    }
    let _done = Done(pulling, peer.to_owned());
    let gate = crate::authz::MergeGate::for_peer_in(inner, peer, link_mesh);
    let mut changed = false;
    for (id, _, have) in &want {
        changed |= pull_project(inner, &gate, peer, link_mesh, id, have).await;
    }
    let inner2 = inner.clone();
    let ids: Vec<String> = want.iter().map(|(id, _, _)| id.clone()).collect();
    let after = tokio::task::spawn_blocking(move || {
        // A project that arrives now can hold what a start would put right.
        crate::boards::name_own_agents(&inner2, Some(&ids));
        inner2.store.project_digests()
    })
    .await
    .unwrap_or_default();
    {
        let mut s = settled.lock().unwrap();
        for (id, theirs, _) in want {
            let mine = after.get(&id).map(|d| d.combined()).unwrap_or_default();
            let key = (peer.to_owned(), id);
            if mine == theirs {
                s.remove(&key);
            } else {
                s.insert(key, (theirs, mine));
            }
        }
    }
    if changed {
        broadcast_roster(inner);
    }
}

/// Pull one project's differing parts from a peer and merge them row by
/// row. Returns whether anything changed.
async fn pull_project(
    inner: &Arc<NodeInner>,
    gate: &crate::authz::MergeGate,
    peer: &str,
    link_mesh: &str,
    project: &str,
    have: &crate::store::ProjectDigest,
) -> bool {
    let Some(mesh) = inner.mesh() else {
        return false;
    };
    let v = match mesh
        .api_call(
            peer,
            "project_pull",
            "",
            json!({ "project": project, "have": have }),
            std::time::Duration::from_secs(20),
        )
        .await
    {
        Ok(v) => v,
        Err(e) => {
            tracing::info!(peer, project, error = %e, "project pull failed; the next roster pulls again");
            return false;
        }
    };
    let mut changed = false;
    let mut refused = 0usize;
    let mut tally = |r: Option<bool>| match r {
        Some(c) => changed |= c,
        None => refused += 1,
    };
    // The project's mesh (Proposal J §4.1): a record from another mesh is
    // refused whole; one from before J2 is the link's mesh's.
    if let Some(b) = v.get("record").filter(|b| !b.is_null()) {
        match b.get("mesh").and_then(|m| m.as_str()) {
            Some(m) if m != link_mesh => {
                tracing::warn!(
                    peer,
                    project,
                    mesh = m,
                    link_mesh,
                    "refused a project of another mesh"
                );
                return false;
            }
            Some(_) => tally(merge_board(inner, gate, b)),
            None => {
                let mut b = b.clone();
                b["mesh"] = Value::String(link_mesh.to_owned());
                tally(merge_board(inner, gate, &b));
            }
        }
    }
    let in_mesh = match crate::boards::project_mesh(inner, project) {
        Some(m) => m == link_mesh,
        None => inner.mesh().is_some_and(|m| m.mesh_name() == link_mesh),
    };
    if !in_mesh {
        return changed;
    }
    for row in v
        .get("files")
        .and_then(|f| f.as_array())
        .into_iter()
        .flatten()
    {
        match serde_json::from_value::<crate::projfiles::FileEntry>(row.clone()) {
            Ok(e) if e.project == project => tally(merge_file(inner, gate, &e)),
            Ok(_) => tally(None),
            Err(e) => tracing::warn!(peer, project, error = %e, "file entry skipped"),
        }
    }
    for row in v
        .get("work")
        .and_then(|f| f.as_array())
        .into_iter()
        .flatten()
    {
        match serde_json::from_value::<crate::work::WorkItem>(row.clone()) {
            Ok(w) if w.project == project => tally(merge_work(inner, gate, &w)),
            Ok(_) => tally(None),
            Err(e) => tracing::warn!(peer, project, error = %e, "work item skipped"),
        }
    }
    for row in v
        .get("standards")
        .and_then(|f| f.as_array())
        .into_iter()
        .flatten()
    {
        match serde_json::from_value::<crate::library::Row>(row.clone()) {
            Ok(r) if r.project() == project => {
                tally(crate::library::merge_incoming(inner, gate, &r))
            }
            Ok(_) => tally(None),
            Err(e) => tracing::warn!(peer, project, error = %e, "library row skipped"),
        }
    }
    log_refused(gate, "project rows", refused);
    if changed {
        tracing::info!(peer, project, "synced a project from peer");
    }
    changed
}

/// Pull a peer's skill library (PROPOSALS-2026-11-F); if anything changed,
/// the running agents' skill folders follow.
async fn sync_skills_from(inner: &Arc<NodeInner>, peer: &str) {
    // Mesh-wide settings: only the mesh's owner changes them, and they
    // are theirs, so another person's node keeps its own (T5).
    if !library_sync(inner, peer) {
        return;
    }
    let before = inner.store.skills_digest();
    pull_table(
        inner,
        peer,
        "skills",
        "skills",
        |t: &crate::store::Template| inner.store.upsert_skill(t).unwrap_or(false),
    )
    .await;
    if inner.store.skills_digest() != before {
        crate::skilllib::refresh_live(inner);
    }
}

/// Pull a peer's templates and merge (newer wins per id).
async fn sync_templates_from(inner: &Arc<NodeInner>, peer: &str) {
    // Mesh-wide settings: only the mesh's owner changes them, and they
    // are theirs, so another person's node keeps its own (T5).
    if !library_sync(inner, peer) {
        return;
    }
    pull_table(
        inner,
        peer,
        "templates",
        "templates",
        |t: &crate::store::Template| inner.store.upsert_template(t).unwrap_or(false),
    )
    .await;
}

/// Pull a peer's harness defaults and merge (newer wins per row).
async fn sync_harness_defaults_from(inner: &Arc<NodeInner>, peer: &str) {
    // Mesh-wide settings: only the mesh's owner changes them, and they
    // are theirs, so another person's node keeps its own (T5).
    if !library_sync(inner, peer) {
        return;
    }
    pull_table(
        inner,
        peer,
        "harness_defaults",
        "harness defaults",
        |d: &crate::store::HarnessDefault| inner.store.upsert_harness_default(d).unwrap_or(false),
    )
    .await;
}

/// Pull one of a peer's mesh-wide tables with `op` and merge it row by
/// row; if anything changed, our digest did too, so re-broadcast. A failed
/// pull is logged and one unreadable row is skipped, not the whole table.
/// (Three copies of this, which dropped every row for one bad one and
/// failed silently; the 2026-10 quality pass.)
async fn pull_table<T: serde::de::DeserializeOwned>(
    inner: &Arc<NodeInner>,
    peer: &str,
    op: &str,
    what: &str,
    upsert: impl Fn(&T) -> bool,
) {
    let Some(mesh) = inner.mesh() else { return };
    let gen = |m: &MeshState| m.link_gen.lock().unwrap().get(peer).copied();
    let before = gen(&mesh);
    let v = match mesh
        .api_call(peer, op, "", json!({}), std::time::Duration::from_secs(20))
        .await
    {
        Ok(v) => v,
        Err(e) => {
            // The link was replaced during the call (a direct link took
            // over from the relay one): the reply went with the old link.
            // The peer's next roster pulls again; not a failure.
            if gen(&mesh) != before {
                tracing::info!(peer, what, error = %e, "mesh table pull lost in a link change; the next roster pulls again");
            } else {
                tracing::warn!(peer, what, error = %e, "mesh table pull failed");
            }
            return;
        }
    };
    let rows = v.as_array().cloned().unwrap_or_default();
    let mut changed = false;
    for row in &rows {
        match serde_json::from_value::<T>(row.clone()) {
            Ok(r) => changed |= upsert(&r),
            Err(e) => tracing::warn!(peer, what, error = %e, "mesh table row skipped"),
        }
    }
    if changed {
        tracing::info!(peer, what, n = rows.len(), "synced from peer");
        broadcast_roster(inner);
    }
}

/// Pull a peer's plugin registry and merge (newer wins per row). A change
/// re-broadcasts our digest and triggers a sync so activated plugins get
/// cached here.
async fn sync_plugin_registry_from(inner: &Arc<NodeInner>, peer: &str) {
    // Mesh-wide settings: only the mesh's owner changes them, and they
    // are theirs, so another person's node keeps its own (T5).
    if !library_sync(inner, peer) {
        return;
    }
    let Some(mesh) = inner.mesh() else { return };
    let v = match mesh
        .api_call(
            peer,
            "plugin_registry",
            "",
            json!({}),
            std::time::Duration::from_secs(20),
        )
        .await
    {
        Ok(v) => v,
        Err(e) => {
            // Was silent: a node whose pulls kept failing never learned
            // a marketplace, and nothing said so (L-7).
            tracing::warn!(peer, error = %e, "plugin registry pull failed");
            return;
        }
    };
    if crate::plugins::merge_registry(inner, &v, peer) {
        tracing::info!(peer, "plugin registry synced from peer");
        broadcast_roster(inner);
        // spawn_blocking runs at once; the handle is not awaited here.
        drop(crate::plugins::spawn_sync(inner.clone(), None));
    }
}

/// Every URL we know for the relay at `relay_url`: itself, then the other
/// relay URLs advertised by whichever peer advertises this one (that peer
/// hosts it). Order is by reach memory at dial time.
pub fn relay_candidates(mesh: &MeshState, relay_url: &str) -> Vec<String> {
    let mut out = vec![relay_url.to_owned()];
    let health = mesh.health.lock().unwrap();
    for h in health.values() {
        if let Some(a) = &h.advertised {
            if a.relay_urls.iter().any(|u| u == relay_url) {
                for u in &a.relay_urls {
                    if !out.contains(u) {
                        out.push(u.clone());
                    }
                }
            }
        }
    }
    out
}

/// One relay session. `relay_url` is the relay's identity (the configured
/// or discovered URL, which keys every table); `dial` is the address used
/// this time — the same, or an alternate name for the same host.
async fn relay_session(inner: &Arc<NodeInner>, relay_url: &str, dial: &str) -> Result<()> {
    use aspen_wire::relay::{Challenge, Register};

    let mesh = inner.mesh().ok_or_else(|| anyhow!("no mesh"))?.clone();
    let (ws, _) = tokio::time::timeout(DIAL_TIMEOUT, tokio_tungstenite::connect_async(dial))
        .await
        .map_err(|_| anyhow!("connect timed out after {}s", DIAL_TIMEOUT.as_secs()))??;
    mesh.url_ok(dial);
    if dial != relay_url {
        tracing::info!(relay = %relay_url, dial = %dial, "relay reached under an alternate address");
    }
    let (mut sink, mut stream) = ws.split();

    // Challenge → Register.
    let first = stream
        .next()
        .await
        .ok_or_else(|| anyhow!("relay closed before challenge"))??;
    let challenge: Challenge = serde_json::from_str(first.to_text()?)?;
    let relay_mesh = mesh.relay_mesh(relay_url);
    let cert = mesh
        .cert_for(&relay_mesh)
        .ok_or_else(|| anyhow!("node not certified in mesh {relay_mesh}"))?;
    let reg = Register {
        mesh: relay_mesh.clone(),
        node: mesh.identity.node.clone(),
        challenge_sig: mesh
            .identity
            .sign_relay_challenge(&relay_mesh, &challenge.nonce)?,
        cert,
    };
    sink.send(tokio_tungstenite::tungstenite::Message::text(
        serde_json::to_string(&reg)?,
    ))
    .await?;

    let now = crate::store::now_epoch();
    *mesh.relay_connected_at.lock().unwrap() = Some(now);
    mesh.note_relay(relay_url, None);

    // Mux: outbound relay frames + per-peer inbound channels.
    let (relay_tx, mut relay_rx) = mpsc::unbounded_channel::<String>();
    let peer_ins: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<String>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    mesh.relay_up
        .lock()
        .unwrap()
        .insert(relay_url.to_owned(), (now, relay_tx.clone()));
    mesh.relay_sessions.lock().unwrap().insert(
        relay_url.to_owned(),
        RelaySession {
            tx: relay_tx.clone(),
            peer_ins: peer_ins.clone(),
            present: std::collections::HashSet::new(),
            host: None,
        },
    );
    // Anything pending for peers we have no link to can go to the mailbox.
    for r in inner.store.pending_recipients().unwrap_or_default() {
        inner.tick_delivery(&r);
    }

    // Writer task: everything queued for the relay socket.
    let writer = tokio::spawn(async move {
        while let Some(frame) = relay_rx.recv().await {
            if sink
                .send(tokio_tungstenite::tungstenite::Message::text(frame))
                .await
                .is_err()
            {
                break;
            }
        }
    });

    // Which peers we dial vs accept: lower node name dials, to avoid double
    // links (both sides otherwise start one).
    let me = mesh.identity.node.clone();

    let result = relay_read_loop(
        inner,
        &mesh,
        &me,
        relay_url,
        &relay_tx,
        &peer_ins,
        &mut stream,
    )
    .await;
    mesh.relay_sessions.lock().unwrap().remove(relay_url);
    {
        let mut up = mesh.relay_up.lock().unwrap();
        up.remove(relay_url);
        if up.is_empty() {
            *mesh.relay_connected_at.lock().unwrap() = None;
        }
    }
    writer.abort();
    // Drop all per-peer links routed over this relay.
    peer_ins.lock().unwrap().clear();
    result
}

/// Is there a link (or an attempt) to this peer riding this relay?
fn relay_link_in_flight(
    peer_ins: &Arc<Mutex<HashMap<String, mpsc::UnboundedSender<String>>>>,
    peer: &str,
) -> bool {
    peer_ins
        .lock()
        .unwrap()
        .get(peer)
        .is_some_and(|tx| !tx.is_closed())
}

#[allow(clippy::too_many_arguments)]
async fn relay_read_loop(
    inner: &Arc<NodeInner>,
    mesh: &Arc<MeshState>,
    me: &str,
    relay_url: &str,
    relay_tx: &mpsc::UnboundedSender<String>,
    peer_ins: &Arc<Mutex<HashMap<String, mpsc::UnboundedSender<String>>>>,
    stream: &mut (impl futures_util::Stream<
        Item = std::result::Result<
            tokio_tungstenite::tungstenite::Message,
            tokio_tungstenite::tungstenite::Error,
        >,
    > + Unpin),
) -> Result<()> {
    use aspen_wire::relay::RelayFrame;

    // Keepalive: a relay that restarts (a worker deploy, a host bounce)
    // drops our socket without a close frame; TCP alone never tells us.
    // Ping every 20s; anything inbound within 45s keeps the session, else
    // it is dead and we reconnect (and re-register, and re-link).
    let pinger = {
        let tx = relay_tx.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(RELAY_PING_SECS)).await;
                if tx.send("ping".into()).is_err() {
                    break;
                }
            }
        })
    };
    // Re-link: every RELAY_RELINK_SECS, any present peer we dial without a
    // link gets one. Presence frames are the fast path; this is the net.
    let relinker = {
        let inner = inner.clone();
        let mesh = mesh.clone();
        let me = me.to_owned();
        let relay_url = relay_url.to_owned();
        let relay_tx = relay_tx.clone();
        let peer_ins = peer_ins.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(RELAY_RELINK_SECS)).await;
                let present: Vec<String> = mesh
                    .relay_sessions
                    .lock()
                    .unwrap()
                    .get(&relay_url)
                    .map(|s| s.present.iter().cloned().collect())
                    .unwrap_or_default();
                for p in present {
                    if me < p
                        && !p.starts_with("console-")
                        && !relay_link_in_flight(&peer_ins, &p)
                        && !mesh.link_up(&p)
                        && mesh.relay_link_allowed(&relay_url, &p)
                    {
                        tracing::info!(peer = %p, "present on the relay with no link; starting one");
                        start_relay_link(&inner, &p, &relay_url, &relay_tx, &peer_ins);
                    }
                }
            }
        })
    };
    let result = loop {
        let next = tokio::time::timeout(
            std::time::Duration::from_secs(RELAY_SILENCE_SECS),
            stream.next(),
        )
        .await;
        let msg = match next {
            Ok(Some(m)) => m,
            Ok(None) => break Ok(()),
            Err(_) => {
                break Err(anyhow!(
                    "relay silent for {RELAY_SILENCE_SECS}s (no pong) — reconnecting"
                ))
            }
        };
        let msg = match msg {
            Ok(m) => m,
            Err(e) => break Err(e.into()),
        };
        let text = match msg.to_text() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if text == "pong" || text == "ping" {
            continue;
        }
        let frame: RelayFrame = match serde_json::from_str(text) {
            Ok(f) => f,
            Err(_) => continue,
        };
        match frame {
            RelayFrame::Welcome { peers, host } => {
                // The same relay under another address? Keep the session
                // that got there first; this one is a duplicate — and if
                // it came from discovery, forget the URL.
                if let Some(h) = &host {
                    let dup = mesh
                        .relay_sessions
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|(u, s)| u != relay_url && s.host.as_deref() == Some(h.as_str()));
                    if dup {
                        mesh.discovered_relays.lock().unwrap().remove(relay_url);
                        let mine = advertised(inner).relay_urls;
                        mesh.relay_aliases
                            .lock()
                            .unwrap()
                            .insert(relay_url.to_owned(), (h.clone(), mine));
                        return Err(anyhow!(
                            "relay at {relay_url} is node '{h}', already reached by another session"
                        ));
                    }
                }
                if let Some(s) = mesh.relay_sessions.lock().unwrap().get_mut(relay_url) {
                    s.present = peers.iter().cloned().collect();
                    s.host = host;
                }
                for p in peers {
                    if me < p.as_str()
                        && !p.starts_with("console-")
                        && !relay_link_in_flight(peer_ins, &p)
                        && !mesh.link_up(&p)
                        && mesh.relay_link_allowed(relay_url, &p)
                    {
                        start_relay_link(inner, &p, relay_url, relay_tx, peer_ins);
                    }
                }
            }
            RelayFrame::Presence { node, online } => {
                if let Some(s) = mesh.relay_sessions.lock().unwrap().get_mut(relay_url) {
                    if online {
                        s.present.insert(node.clone());
                    } else {
                        s.present.remove(&node);
                    }
                }
                if online {
                    // Checked against this relay's own links, not `links`:
                    // an offline→online pair (the relay replaced the
                    // peer's socket) arrives while the old link is still
                    // tearing down, and `link_up` would say "already up".
                    // A console always dials us (RELAY.md §11), whatever its
                    // name sorts as: a node named before "console-" that
                    // started a link here sent a hello the console never
                    // asked for, and the console's own hello then replaced
                    // that link with a fresh nonce the console's proof no
                    // longer matched — "peer failed nonce proof", every time,
                    // for every node whose name sorts before "console-".
                    // A fresh registration is a fresh socket on the peer's
                    // side: whatever failed before may work now.
                    mesh.url_reset(&MeshState::relay_link_key(relay_url, &node));
                    if me < node.as_str()
                        && !node.starts_with("console-")
                        && !relay_link_in_flight(peer_ins, &node)
                        && !mesh.link_up(&node)
                        && mesh.relay_link_allowed(relay_url, &node)
                    {
                        start_relay_link(inner, &node, relay_url, relay_tx, peer_ins);
                    }
                } else {
                    // Gone: drop the link riding this relay now, so pending
                    // mail takes the mailbox instead of a dead session.
                    if peer_ins.lock().unwrap().remove(&node).is_some() {
                        tracing::info!(peer = %node, "peer left the relay; link closed");
                    }
                }
            }
            RelayFrame::Route {
                from: Some(from),
                data,
                ..
            } => {
                // Only a HELLO may start a link. A stray mid-handshake or
                // sealed frame (from a session that just died) used to
                // spawn a fresh link that then choked on it — and its
                // failure produced the next stray frame: a cascade of
                // dead links every 100 ms (seen live). Now: a hello from a
                // peer that dials us replaces whatever link we had with
                // it (it is telling us it started over); a hello from a
                // peer WE dial is a crossing — ignore it, our attempt is
                // the one that counts; anything else goes to the live
                // link or the floor.
                let is_hello = serde_json::from_str::<Hello>(&data).is_ok();
                let existing = peer_ins.lock().unwrap().get(&from).cloned();
                // A console peer always dials us (RELAY.md §11), whatever
                // its name sorts as.
                let i_dial = me < from.as_str() && !from.starts_with("console-");
                match (is_hello, existing) {
                    // We dial this peer: its hello is the reply to our
                    // attempt (feed it) — or, with no attempt in flight, a
                    // stray from an older session (ignore; presence drives
                    // our next attempt).
                    (true, Some(tx)) if i_dial => {
                        let _ = tx.send(data);
                    }
                    (true, None) if i_dial => {
                        tracing::info!(peer = %from, "hello from a peer we dial with no attempt in flight; ignored");
                    }
                    (true, existing) => {
                        if existing.is_some() {
                            tracing::info!(peer = %from, "peer restarted its relay link; replacing ours");
                            peer_ins.lock().unwrap().remove(&from);
                        }
                        let tx = start_relay_link(inner, &from, relay_url, relay_tx, peer_ins);
                        let _ = tx.send(data);
                    }
                    (false, Some(tx)) => {
                        let _ = tx.send(data);
                    }
                    (false, None) => {
                        tracing::debug!(peer = %from, "stray relay frame with no link; dropped");
                    }
                }
            }
            RelayFrame::Undeliverable { to } => {
                peer_ins.lock().unwrap().remove(&to);
            }
            RelayFrame::Rejected { reason, code } => {
                return Err(RelayRejected { reason, code }.into());
            }
            RelayFrame::Documents {
                roles,
                revocations,
                terms,
                fleet,
                catalogs,
                required,
            } => {
                let org = mesh.relay_mesh(relay_url);
                let docs = || {
                    let one = revocations.iter().chain(terms.iter()).chain(fleet.iter());
                    let many = roles
                        .iter()
                        .chain(catalogs.iter())
                        .chain(required.as_deref());
                    many.chain(one).collect::<Vec<_>>()
                };
                if crate::grove::wants_statement(inner, &org, docs()) {
                    // Reading the controller's statements can take seconds;
                    // the relay's other frames don't wait for it.
                    let inner = inner.clone();
                    tokio::spawn(async move {
                        let one = revocations.iter().chain(terms.iter()).chain(fleet.iter());
                        let many = roles
                            .iter()
                            .chain(catalogs.iter())
                            .chain(required.as_deref());
                        let docs: Vec<_> = many.chain(one).collect();
                        crate::grove::learn_issuers(&inner, &org, &docs).await;
                        take_documents(&inner, &org, &roles, revocations.as_ref());
                        take_org_wishes(&inner, &org, terms.as_ref(), fleet.as_ref());
                        crate::catalog::take_in(&inner, &org, &catalogs);
                        if let Some(r) = &required {
                            crate::required::take_in(&inner, &org, r);
                        }
                    });
                } else {
                    take_documents(inner, &org, &roles, revocations.as_ref());
                    take_org_wishes(inner, &org, terms.as_ref(), fleet.as_ref());
                    crate::catalog::take_in(inner, &org, &catalogs);
                    if let Some(r) = &required {
                        crate::required::take_in(inner, &org, r);
                    }
                }
            }
            RelayFrame::Mail { from, id, data } => {
                receive_mail(inner, mesh, &from, &id, &data);
            }
            // Only what this node asked for, from the organization's own
            // relay: any other could say anything.
            RelayFrame::Wake { node, state } => {
                if mesh.wake_relays(&node).iter().any(|u| u == relay_url) {
                    let now = std::time::Instant::now();
                    mesh.wakes.lock().unwrap().insert(node, (now, state));
                }
            }
            RelayFrame::MailboxFull { to } => {
                tracing::warn!(peer = %to, "relay mailbox full; rows stay pending");
                // Forget our hand-off so the next tick tries again later.
                mesh.mailed
                    .lock()
                    .unwrap()
                    .retain(|_, at| crate::store::now_epoch() - *at > MAIL_RETRY_SECS);
            }
            _ => {}
        }
    };
    pinger.abort();
    relinker.abort();
    result
}

/// Role lists and a revocation notice an organization's relay pushed
/// (w-5847), for that relay's mesh. Taken only when the mesh has a
/// controller; each document is verified as a fetched one is. Returns how
/// many lists and notices were new.
fn take_documents(
    inner: &Arc<NodeInner>,
    org: &str,
    roles: &[aspen_wire::identity::Signed],
    notice: Option<&aspen_wire::identity::Signed>,
) -> usize {
    let has_controller = inner.mesh().is_some_and(|m| {
        m.configs()
            .into_iter()
            .any(|c| c.mesh == org && c.controller.is_some())
    });
    if !has_controller {
        tracing::debug!(
            mesh = org,
            "ignoring signed documents from a relay of a mesh with no controller"
        );
        return 0;
    }
    let mut n = 0;
    if let Some(s) = notice {
        match take_notice_in(inner, org, s) {
            Ok(true) => {
                tracing::info!(mesh = org, "took a newer revocation notice from the relay");
                n += 1;
            }
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(mesh = org, error = %e, "ignoring a revocation notice from the relay that doesn't verify")
            }
        }
    }
    if !roles.is_empty() {
        n += take_roles_in(inner, org, roles);
    }
    n
}

/// What an organization asks of this machine, as its relay pushed it. The
/// terms first: they decide what the notice may do.
fn take_org_wishes(
    inner: &Arc<NodeInner>,
    org: &str,
    terms: Option<&aspen_wire::identity::Signed>,
    fleet: Option<&aspen_wire::identity::Signed>,
) {
    if let Some(t) = terms {
        crate::terms::take_in(inner, org, t);
    }
    if let Some(n) = fleet {
        crate::fleet_notice::take_in(inner, org, n);
    }
}

/// A link handshake (hello → auth) must complete within this.
const HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Relay keepalive cadence (docs/RELAY.md §8).
const RELAY_PING_SECS: u64 = 20;
const RELAY_SILENCE_SECS: u64 = 45;
/// A federation link (direct or relayed) with nothing inbound this long
/// is dead: rosters arrive every 10s from a live peer.
const LINK_SILENCE_SECS: u64 = 45;
/// How often a relay session re-checks that every present peer we dial
/// has a link (the presence race: offline then online while the old link
/// was still tearing down left no link and nothing to start one).
const RELAY_RELINK_SECS: u64 = 30;

/// How long a handed-off row waits before being handed off again if it is
/// still pending (the mailbox was full, the relay lost it, the ack got lost).
const MAIL_RETRY_SECS: f64 = 10.0 * 60.0;

/// Seal `payload` to `peer` and hand it to a connected relay's mailbox.
/// Err when no relay is up or the peer's cert isn't on file.
pub fn mailbox_send(mesh: &MeshState, peer: &str, id: &str, payload: &Value) -> Result<()> {
    let best = mesh
        .preferred_relay_up()
        .ok_or_else(|| anyhow!("no relay connected"))?;
    mailbox_send_on(mesh, &best, peer, id, payload)
}

/// The same, on the relay at `url`.
pub fn mailbox_send_on(
    mesh: &MeshState,
    url: &str,
    peer: &str,
    id: &str,
    payload: &Value,
) -> Result<()> {
    use aspen_wire::relay::RelayFrame;
    let cert = mesh
        .peer_cert(peer)
        .ok_or_else(|| anyhow!("no cert on file for node {peer:?}"))?;
    let env = SealedEnvelope::seal(&mesh.identity, &cert, payload.to_string().as_bytes())?;
    let frame = serde_json::to_string(&RelayFrame::Store {
        to: peer.to_owned(),
        id: id.to_owned(),
        data: serde_json::to_string(&env)?,
    })?;
    let up = mesh.relay_up.lock().unwrap();
    let (_, tx) = up.get(url).ok_or_else(|| anyhow!("no relay connected"))?;
    tx.send(frame).map_err(|_| anyhow!("relay writer closed"))
}

/// Pending rows for `recipient` (homed on `node`, no live link): hand each
/// to a relay mailbox, at most once per MAIL_RETRY_SECS per row. Rows stay
/// pending until the home node's bus_ack arrives — by link or by mail.
pub fn mail_pending(inner: &Arc<NodeInner>, recipient: &str, node: &str) {
    let Some(mesh) = inner.mesh() else { return };
    if mesh.relay_up.lock().unwrap().is_empty() {
        return;
    }
    let Ok(pending) = inner.store.pending_for(recipient) else {
        return;
    };
    let now = crate::store::now_epoch();
    // Hand-offs long past any retry are history: a row delivered some other
    // way never comes back to clear its entry.
    mesh.mailed
        .lock()
        .unwrap()
        .retain(|_, at| now - *at < MAIL_RETRY_SECS * 10.0);
    for m in &pending {
        {
            let mut mailed = mesh.mailed.lock().unwrap();
            if mailed
                .get(&m.uuid)
                .is_some_and(|at| now - at < MAIL_RETRY_SECS)
            {
                continue;
            }
            mailed.insert(m.uuid.clone(), now);
        }
        if let Err(e) = mailbox_send(&mesh, node, &m.uuid, &bus_payload(m, node)) {
            tracing::debug!(peer = %node, error = %e, "mailbox hand-off failed; stays pending");
            mesh.mailed.lock().unwrap().remove(&m.uuid);
            return;
        }
        tracing::info!(peer = %node, uuid = %m.uuid, "bus row handed to relay mailbox");
    }
}

/// A mailbox delivery: open it with the sender's cert (on file — a peer we
/// have met) and treat it as the bus / bus_ack frame it is.
fn receive_mail(inner: &Arc<NodeInner>, mesh: &Arc<MeshState>, from: &str, id: &str, data: &str) {
    let Some(cert) = mesh.peer_cert(from) else {
        tracing::warn!(peer = %from, "mail from a node with no cert on file; dropped");
        return;
    };
    let env: SealedEnvelope = match serde_json::from_str(data) {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!(peer = %from, error = %e, "unparseable mail dropped");
            return;
        }
    };
    let payload: Value = match env
        .open(&mesh.identity, &cert)
        .and_then(|b| Ok(serde_json::from_slice(&b)?))
    {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(peer = %from, error = %e, "mail envelope rejected");
            return;
        }
    };
    match payload.get("t").and_then(|t| t.as_str()).unwrap_or("") {
        // The same policy as a row over a link: the mailbox was a way
        // around it (the 2026-10 quality pass).
        "bus" if !mesh.allows(from, Capability::Control) => {
            tracing::info!(peer = %from, "bus row from an observe-only peer dropped (mailbox)");
        }
        "bus" => {
            let uuid = payload.get("uuid").and_then(|u| u.as_str()).unwrap_or("");
            let sender = payload
                .get("sender")
                .and_then(|s| s.as_str())
                .unwrap_or("?");
            // The envelope's signer is the node it came from (§5.2).
            let Some(sender) = bus_sender(mesh, sender, from) else {
                refuse_bus_row(inner, from, sender, uuid, "mailbox");
                let ack = json!({ "t": "bus_ack", "uuid": uuid });
                if mesh.send_to(from, &ack).is_err() {
                    let _ = mailbox_send(mesh, from, &format!("ack:{id}"), &ack);
                }
                return;
            };
            let recipient = arriving_for(
                inner,
                payload
                    .get("recipient")
                    .and_then(|s| s.as_str())
                    .unwrap_or(""),
                &mesh.identity.node,
            );
            let recipient = recipient.as_str();
            let g = |k: &str| payload.get(k).and_then(|s| s.as_str());
            let inserted = inner.store.insert_federated(
                uuid,
                &sender,
                recipient,
                g("to_display").unwrap_or(""),
                g("urgency").unwrap_or("normal"),
                g("body").unwrap_or(""),
                g("thread"),
                g("record_ref"),
                payload.get("created_at").and_then(|c| c.as_f64()),
            );
            match inserted {
                Ok(_) => {
                    inner.tick_delivery(recipient);
                    tracing::info!(peer = %from, uuid, "bus row received by mail");
                }
                Err(e) => tracing::warn!(peer = %from, error = %e, "mail insert failed"),
            }
            // Ack by link if one is up, else back through the mailbox.
            let ack = json!({ "t": "bus_ack", "uuid": uuid });
            if mesh.send_to(from, &ack).is_err() {
                let _ = mailbox_send(mesh, from, &format!("ack:{id}"), &ack);
            }
        }
        "bus_ack" => {
            if let Some(uuid) = payload.get("uuid").and_then(|u| u.as_str()) {
                let _ = inner
                    .store
                    .mark_delivered_by_uuid(uuid, &format!("federated:{from} (mail)"));
                mesh.mailed.lock().unwrap().remove(uuid);
            }
        }
        other => tracing::debug!(peer = %from, other, "unknown mail payload ignored"),
    }
}

/// Start one federation link that rides the relay to `peer`: wrap outbound
/// frames as Route{to:peer}, feed inbound Route data in. Returns the inbound
/// sender registered for the peer.
fn start_relay_link(
    inner: &Arc<NodeInner>,
    peer: &str,
    relay_url: &str,
    relay_tx: &mpsc::UnboundedSender<String>,
    peer_ins: &Arc<Mutex<HashMap<String, mpsc::UnboundedSender<String>>>>,
) -> mpsc::UnboundedSender<String> {
    use aspen_wire::relay::RelayFrame;

    let (in_tx, in_rx) = mpsc::unbounded_channel::<String>();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    peer_ins
        .lock()
        .unwrap()
        .insert(peer.to_owned(), in_tx.clone());

    // Bridge this link's outbound frames into relay Route envelopes.
    let relay_tx2 = relay_tx.clone();
    let peer2 = peer.to_owned();
    tokio::spawn(async move {
        while let Some(data) = out_rx.recv().await {
            let framed = serde_json::to_string(&RelayFrame::Route {
                to: Some(peer2.clone()),
                from: None,
                data,
            })
            .unwrap();
            if relay_tx2.send(framed).is_err() {
                break;
            }
        }
    });

    let inner2 = inner.clone();
    let peer3 = peer.to_owned();
    let peer_ins2 = peer_ins.clone();
    // Weak: a strong copy held here kept the channel open for the link's
    // whole life, so removing its entry (the relay session ended, the peer
    // left the relay, a direct link superseded it) never closed it; the
    // link lingered until the 45 s silence check, and a peer stayed
    // unreachable for a minute after a relay hiccup that took seconds to
    // heal (seen on the work mesh, 2026-10-08).
    let mine = in_tx.downgrade();
    let kind = format!("relay:{relay_url}");
    let key = MeshState::relay_link_key(relay_url, peer);
    tracing::info!(peer = %peer, relay = %relay_url, "relay link starting");
    tokio::spawn(async move {
        match run_link(inner2.clone(), out_tx, in_rx, Some(kind), Some(&key)).await {
            Ok(()) => {
                if let Some(m) = inner2.mesh() {
                    m.url_ok(&key);
                }
            }
            Err(e) => {
                let msg = e.to_string();
                // A link superseded by a direct one is not a failure.
                let benign =
                    msg.contains("already up") || msg.contains("not needed") || linking_again(&msg);
                let fails = match (&benign, inner2.mesh()) {
                    (false, Some(m)) => m.url_failed(&key, &msg, BACKOFF_CAP_LEARNED),
                    _ => 0,
                };
                if fails <= 1 {
                    tracing::info!(peer = %peer3, error = %e, "relay link ended");
                } else {
                    tracing::debug!(peer = %peer3, error = %e, fails, "relay link ended; backing off");
                }
            }
        }
        // Only our own slot: a link that replaced this one (a fallback
        // started while this one was ending, a peer's fresh hello) owns
        // the entry now, and removing it would close that link before its
        // hello — the "closed before peer hello" every 30 s seen live.
        let mut ins = peer_ins2.lock().unwrap();
        let ours = mine.upgrade();
        if ins
            .get(&peer3)
            .is_some_and(|tx| ours.as_ref().is_some_and(|o| tx.same_channel(o)))
        {
            ins.remove(&peer3);
        }
    });
    in_tx
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    /// Both wordings are what nodes in use answer, so neither can change.
    #[test]
    fn an_older_peer_is_known_by_its_answer() {
        assert!(super::is_unknown_op("unknown remote op \"measurements\""));
        assert!(super::is_unknown_op("forbidden: unknown op 'measurements'"));
        assert!(!super::is_unknown_op(
            "forbidden: only this node's owner may do that"
        ));
    }

    /// Every op `serve_api_req` serves has an entry in the authorization
    /// table (authz.rs), so none is refused as unknown, and none is served
    /// unchecked.
    #[test]
    fn every_op_has_an_authorization_entry() {
        // A Windows checkout has CRLF line endings.
        let src = include_str!("federation.rs").replace("\r\n", "\n");
        let start = src.find("async fn serve_api_req(").unwrap();
        let body = &src[start..];
        let end = body.find("\n}\n").unwrap();
        let mut ops = Vec::new();
        let mut pending = String::new();
        for line in body[..end].lines() {
            let arm = line.starts_with("        \"") || line.starts_with("        | \"");
            if arm
                || (!pending.is_empty()
                    && line.starts_with("        ")
                    && !line.starts_with("         "))
            {
                pending.push_str(line);
                if let Some(pat) = pending
                    .split("=>")
                    .next()
                    .filter(|_| pending.contains("=>"))
                {
                    for part in pat.split('"').skip(1).step_by(2) {
                        ops.push(part.to_owned());
                    }
                    pending.clear();
                }
            } else {
                pending.clear();
            }
        }
        assert!(ops.len() > 100, "found only {} ops", ops.len());
        for op in ops
            .iter()
            .map(String::as_str)
            .chain(crate::transfer::OPS.iter().copied())
        {
            assert!(
                crate::authz::op_need(op).is_some(),
                "op '{op}' has no entry in authz.rs"
            );
        }
    }

    #[test]
    fn a_console_gets_its_meshes_policy_and_a_console_name_grants_nothing() {
        let root = aspen_wire::identity::MeshRoot::create("home");
        let mut me = NodeIdentity::create("me");
        me.install_cert(root.certify(&me.join_request()).unwrap())
            .unwrap();
        let cfg = |mesh: &str, policy: Option<&str>| MeshConfig {
            mesh: mesh.into(),
            root_public: root.root_public.clone(),
            peers: vec![],
            relay: None,
            relays: vec![],
            policy: policy.map(str::to_owned),
            tls_ca: None,
            revocations: None,
            directory: None,
            roles: Default::default(),
            issuers: Vec::new(),
            controller: None,
        };
        let st = MeshState::new(me, cfg("home", None));
        st.extra.write().unwrap().push(cfg("work", None));
        st.link_mesh
            .lock()
            .unwrap()
            .insert("console-phone".into(), "home".into());
        st.link_mesh
            .lock()
            .unwrap()
            .insert("console-evil".into(), "work".into());
        // The operator's console in the primary mesh: everything.
        assert!(st.allows("console-phone", Capability::Spawn));
        assert!(st.allows("console-phone", Capability::Trust));
        // A "console-" name in an observe-policy mesh: reads only.
        assert!(st.allows("console-evil", Capability::Observe));
        assert!(!st.allows("console-evil", Capability::Control));
        // The same through the authorization table (Part 2 §5.3): a console
        // acts as its person. The owner's console may do everything the
        // API offers, trust-class ops included; the shell-only steps stay
        // shell-only.
        use crate::authz::{check, op_need, route_need};
        let phone = crate::caller::Caller {
            console: Some("console-phone".into()),
            owner: true,
            node: "me".into(),
            ..Default::default()
        };
        let home = st.policy_of("home");
        for op in [
            "spawn",
            "template_spawn",
            "signin_start",
            "move_repo",
            "message",
        ] {
            assert!(check(op_need(op).unwrap(), &phone, &home).is_ok(), "{op}");
        }
        assert!(check(route_need("POST", "/mesh/people").unwrap(), &phone, &home).is_err());
        // Another mesh's console takes that mesh's policy: reads only.
        let evil = crate::caller::Caller {
            console: Some("console-evil".into()),
            owner: false,
            node: "me".into(),
            ..Default::default()
        };
        let work = st.policy_of("work");
        assert!(check(op_need("transcript").unwrap(), &evil, &work).is_ok());
        assert!(check(op_need("message").unwrap(), &evil, &work).is_err());
        assert!(check(op_need("http").unwrap(), &evil, &work).is_ok());
        assert!(check(
            route_need("POST", "/agents/{name}/message").unwrap(),
            &evil,
            &work
        )
        .is_err());
        // Another person's console on an upgraded mesh: mesh-member
        // entries only until role lists (T5), and never node-scoped writes.
        let ana = crate::caller::Caller {
            owner: false,
            ..evil.clone()
        };
        assert!(check(route_need("GET", "/mesh").unwrap(), &ana, "roles").is_ok());
        assert!(check(route_need("PUT", "/settings").unwrap(), &ana, "roles").is_err());
        assert!(check(op_need("spawn").unwrap(), &ana, "roles").is_err());
    }

    #[test]
    fn relay_links_back_off_and_reset_on_presence() {
        let root = aspen_wire::identity::MeshRoot::create("home");
        let mut me = NodeIdentity::create("me");
        me.install_cert(root.certify(&me.join_request()).unwrap())
            .unwrap();
        let st = MeshState::new(
            me,
            MeshConfig {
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
            },
        );
        let relay = "wss://r/relay";
        assert!(st.relay_link_allowed(relay, "mac"));
        let key = MeshState::relay_link_key(relay, "mac");
        assert_eq!(
            st.url_failed(&key, "hello timed out", BACKOFF_CAP_LEARNED),
            1
        );
        assert!(!st.relay_link_allowed(relay, "mac"));
        // Another peer over the same relay is unaffected.
        assert!(st.relay_link_allowed(relay, "pc"));
        // A fresh presence clears it.
        st.url_reset(&key);
        assert!(st.relay_link_allowed(relay, "mac"));
        // Preference order (P-3): with the peer present on two relays,
        // only the first by configured order may start the link.
        let (tx, _rx) = mpsc::unbounded_channel::<String>();
        let mk = |present: &[&str]| RelaySession {
            tx: tx.clone(),
            peer_ins: Arc::new(Mutex::new(HashMap::new())),
            present: present.iter().map(|s| s.to_string()).collect(),
            host: None,
        };
        st.config.write().unwrap().relays = vec!["wss://a/relay".into(), "wss://b/relay".into()];
        st.relay_sessions
            .lock()
            .unwrap()
            .insert("wss://b/relay".into(), mk(&["mac"]));
        st.relay_sessions
            .lock()
            .unwrap()
            .insert("wss://a/relay".into(), mk(&["mac"]));
        assert_eq!(
            st.preferred_relay_for("mac").as_deref(),
            Some("wss://a/relay")
        );
        assert!(st.relay_link_allowed("wss://a/relay", "mac"));
        assert!(!st.relay_link_allowed("wss://b/relay", "mac"));
        st.relay_sessions.lock().unwrap().remove("wss://a/relay");
        assert!(st.relay_link_allowed("wss://b/relay", "mac"));

        // Another name of a relay it's on isn't dialed (w-3968).
        let (own, own2) = (vec!["ws://10.0.0.2/relay".to_owned()], vec![]);
        assert!(!st.relay_known("ws://me/relay", &own));
        let alias = |url: &str, host: &str| {
            st.relay_aliases
                .lock()
                .unwrap()
                .insert(url.into(), (host.into(), own.clone()));
        };
        // Its own relay: until its addresses change.
        alias("ws://me/relay", &st.identity.node);
        assert!(st.relay_known("ws://me/relay", &own));
        assert!(!st.relay_known("ws://me/relay", &own2));
        // Another node's: while the session that reached it is up.
        alias("ws://pc/relay", "pc");
        assert!(!st.relay_known("ws://pc/relay", &own));
        st.relay_sessions
            .lock()
            .unwrap()
            .get_mut("wss://b/relay")
            .unwrap()
            .host = Some("pc".into());
        assert!(st.relay_known("ws://pc/relay", &own));
        assert!(!st.relay_known("wss://b/relay", &own));
    }

    #[test]
    fn policy_and_console_grants() {
        let root = aspen_wire::identity::MeshRoot::create("home");
        let mut me = NodeIdentity::create("me");
        me.install_cert(root.certify(&me.join_request()).unwrap())
            .unwrap();
        let work_root = aspen_wire::identity::MeshRoot::create("work");
        let peer = NodeIdentity::create("w1");
        let peer_cert = work_root.certify(&peer.join_request()).unwrap();
        let cfg = MeshConfig {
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
        };
        let st = MeshState::new(me, cfg);
        st.extra.write().unwrap().push(MeshConfig {
            mesh: "work".into(),
            root_public: work_root.root_public.clone(),
            peers: vec![crate::mesh::PeerConfig {
                cert: peer_cert,
                url: None,
            }],
            relay: None,
            relays: vec![],
            policy: None,
            tls_ca: None,
            revocations: None,
            directory: None,
            roles: Default::default(),
            issuers: Vec::new(),
            controller: None,
        });
        assert_eq!(st.mesh_of_peer("w1").as_deref(), Some("work"));
        assert_eq!(st.policy_of("work"), "observe");
        assert!(st.allows("w1", Capability::Observe));
        assert!(!st.allows("w1", Capability::Control));
        st.extra.write().unwrap()[0].policy = Some("full".into());
        assert!(st.allows("w1", Capability::Spawn));
        // A console takes its mesh's policy (an unknown one, the primary's,
        // full here); its name alone grants nothing (2026-10 quality pass).
        assert!(st.allows("console-abc", Capability::Control));
        st.link_mesh
            .lock()
            .unwrap()
            .insert("console-w".into(), "work".into());
        st.extra.write().unwrap()[0].policy = Some("observe".into());
        assert!(!st.allows("console-w", Capability::Control));
    }
    /// Every call the dispatcher serves, and every transfer call, has a
    /// group, and every group is one a node can list (Proposal 2026-12-L).
    #[test]
    fn every_op_has_a_group() {
        let src = include_str!("federation.rs").replace("\r\n", "\n");
        let start = src.find("async fn serve_api_req(").unwrap();
        let body = &src[start..];
        let end = body.find("\n}\n").unwrap();
        let mut n = 0;
        for line in body[..end].lines() {
            let t = line.trim_start();
            if !(line.starts_with("        \"") || line.starts_with("        | \"")) {
                continue;
            }
            for op in t.split("=>").next().unwrap().split('"').skip(1).step_by(2) {
                n += 1;
                let g = group_of(op).unwrap_or_else(|| panic!("op '{op}' has no group"));
                assert!(GROUPS.contains(&g));
            }
        }
        assert!(n > 100, "found only {n} ops");
        for op in crate::transfer::OPS {
            assert!(group_of(op).is_some(), "transfer op '{op}' has no group");
        }
    }

    /// Who a fan-out asks (Proposal 2026-12-L §3.3): never a console; a
    /// peer with no list, everything; a peer with a list, what it lists.
    #[test]
    fn rejections_back_off_and_carry_a_code() {
        assert_eq!(
            (1..=8).map(super::reject_wait).collect::<Vec<_>>(),
            [5, 10, 20, 40, 80, 160, 300, 300]
        );
        use aspen_wire::relay::RelayFrame;
        // An older relay sends no code; a node still reads the frame.
        let old: RelayFrame = serde_json::from_str(r#"{"t":"rejected","reason":"no"}"#).unwrap();
        assert!(matches!(old, RelayFrame::Rejected { code: None, .. }));
        let new: RelayFrame =
            serde_json::from_str(r#"{"t":"rejected","reason":"gone","code":"removed"}"#).unwrap();
        assert!(matches!(new, RelayFrame::Rejected { code: Some(ref c), .. } if c == "removed"));
        // And a node's relay sends none, as before.
        let out = serde_json::to_string(&RelayFrame::Rejected {
            reason: "no".into(),
            code: None,
        })
        .unwrap();
        assert_eq!(out, r#"{"t":"rejected","reason":"no"}"#);
    }

    #[test]
    fn an_organizations_relay_pushes_signed_documents() {
        use aspen_wire::relay::RelayFrame;
        let sig = r#"{"payload":"e30=","issuer":"iss:ab","sig":"AA=="}"#;
        // Role lists and a notice, as the controller sends them.
        let both: RelayFrame = serde_json::from_str(&format!(
            r#"{{"t":"documents","roles":[{sig},{sig}],"revocations":{sig}}}"#
        ))
        .unwrap();
        assert!(
            matches!(both, RelayFrame::Documents { ref roles, revocations: Some(_), .. } if roles.len() == 2)
        );
        // Either may be missing: no notice, or no lists at all.
        let lists: RelayFrame =
            serde_json::from_str(&format!(r#"{{"t":"documents","roles":[{sig}]}}"#)).unwrap();
        assert!(matches!(
            lists,
            RelayFrame::Documents {
                revocations: None,
                ..
            }
        ));
        let notice: RelayFrame =
            serde_json::from_str(&format!(r#"{{"t":"documents","revocations":{sig}}}"#)).unwrap();
        assert!(
            matches!(notice, RelayFrame::Documents { ref roles, revocations: Some(_), .. } if roles.is_empty())
        );
    }

    /// An organization `contoso` and what its issuer signs: this node's own
    /// certificate, by kind, and two consoles, `admins` with the mark.
    fn in_contoso(kind: &str) -> (MeshState, aspen_wire::identity::Issuer) {
        use aspen_wire::identity::{Issuer, IssuerStatement, MeshRoot, Person};
        let root = MeshRoot::create("contoso");
        let key = NodeIdentity::create("issuer");
        let now = crate::store::now_epoch() as u64;
        let st =
            IssuerStatement::ed25519(&key.ed_public, &["cert"], now - 60, now + 86400).unwrap();
        let iss = Issuer::new(&key.ed_secret, &st.id, "contoso", &root.root_public)
            .unwrap()
            .with_statement(root.vouch(&st).unwrap());
        let person = || Person {
            id: "p1".into(),
            name: "Ana".into(),
        };
        let mut me = NodeIdentity::create("home1");
        let named = (kind != "service").then(person);
        me.install_cert(
            iss.certify_v2(&me.join_request(), kind, named, None, 3600)
                .unwrap(),
        )
        .unwrap();
        let (a, b) = (NodeIdentity::create("admins"), NodeIdentity::create("tab"));
        let peer = |cert| crate::mesh::PeerConfig { cert, url: None };
        let peers = vec![
            peer(
                iss.certify_admin_console(&a.join_request(), person(), None, 3600)
                    .unwrap(),
            ),
            peer(
                iss.certify_v2(&b.join_request(), "console", Some(person()), None, 3600)
                    .unwrap(),
            ),
        ];
        let st = MeshState::new(me, bare_mesh("contoso", root.root_public.clone(), peers));
        (st, iss)
    }

    /// What the gate leaves of a peer's word that project `x` joined.
    fn says_it_joined(n: &Arc<NodeInner>, peer: &str, entry: Value) -> bool {
        let gate = crate::authz::MergeGate::for_peer(n, peer);
        let v = json!({ "id": "x", "name": "P", "mesh": "home", "updated_at": 1.0,
            "stamps": { "joins": 1.0 }, "joins": entry });
        gate_board(n, &gate, &v).is_some_and(|b| b.joins.is_some())
    }

    fn joined_entry() -> Value {
        json!([{ "id": "out", "state": "joined", "edited": 1.0 }])
    }

    /// This node is Ana's: in her own mesh `home`, which she owns, and in the
    /// organization `contoso`, with `primary` first. Her machine `desk` is in
    /// `home`, and in `contoso` too when `both`. `tab` is hers there only.
    fn ana_in_two(
        n: &Arc<NodeInner>,
        v2: bool,
        primary: &str,
        both: bool,
    ) -> aspen_wire::identity::Issuer {
        use aspen_wire::identity::{MeshRoot, Person};
        let (st, iss) = in_contoso("node");
        let root = MeshRoot::create("home");
        let ana = |id: &str| Person {
            id: id.into(),
            name: "Ana".into(),
        };
        let cert = |r: &aspen_wire::identity::JoinRequest| {
            if v2 {
                root.certify_v2(r, "node", ana("o1"), "o1").unwrap()
            } else {
                root.certify(r).unwrap()
            }
        };
        let mine = cert(&st.identity.join_request());
        let desk = NodeIdentity::create("desk");
        let peer = |cert| crate::mesh::PeerConfig { cert, url: None };
        let home = bare_mesh(
            "home",
            root.root_public.clone(),
            vec![peer(cert(&desk.join_request()))],
        );
        {
            let mut c = st.config.write().unwrap();
            c.controller = serde_json::from_value(
                json!({ "url": "http://127.0.0.1:1", "api": "http://127.0.0.1:1", "renew_every": 3600, "name": "Contoso", "renewed_at": 0 }),
            )
            .unwrap();
            if both {
                let c2 = iss
                    .certify_v2(&desk.join_request(), "node", Some(ana("p1")), None, 3600)
                    .unwrap();
                c.peers.push(peer(c2));
            }
        }
        let (other, cert) = if primary == "contoso" {
            (home, mine)
        } else {
            (
                std::mem::replace(&mut *st.config.write().unwrap(), home),
                st.cert.write().unwrap().replace(mine).unwrap(),
            )
        };
        st.extra.write().unwrap().push(other);
        st.extra_certs.write().unwrap().push(cert);
        *n.mesh.write().unwrap() = Some(Arc::new(st));
        iss
    }

    /// That a project joined an organization comes from the machines of its
    /// mesh's owner, whichever mesh is this node's primary one.
    #[tokio::test]
    async fn an_owners_machine_says_that_a_project_joined() {
        for (v2, primary, both) in [
            (true, "contoso", false),
            (true, "contoso", true),
            (true, "home", false),
            (true, "home", true),
            (false, "contoso", false),
            (false, "home", false),
        ] {
            let t = tempfile::tempdir().unwrap();
            let node = crate::node::Node::open(&t.path().join("data")).unwrap();
            let n = &node.inner;
            ana_in_two(n, v2, primary, both);
            let why = format!("v2 {v2}, primary {primary}, both {both}");
            let project = |mesh: &str| {
                crate::boards::put_back(n, &json!({ "id": "x", "name": "P", "mesh": mesh }))
                    .unwrap()
            };
            project("home");
            assert!(says_it_joined(n, "desk", joined_entry()), "{why}");
            assert!(!says_it_joined(n, "desk", json!("out")), "not a list");
            // Ana's other machine in the organization, which isn't in `home`.
            assert!(!says_it_joined(n, "tab", joined_entry()), "{why}");
            // An organization's own project never joined one.
            let t2 = crate::boards::listed_board("y", "P", "contoso", None);
            crate::boards::upsert_and_notify(n, &t2).unwrap();
            let gate = crate::authz::MergeGate::for_peer(n, "desk");
            let v = json!({ "id": "y", "name": "P", "mesh": "contoso", "updated_at": 1.0, "joins": joined_entry() });
            let b = gate_board(n, &gate, &v);
            assert!(b.is_none_or(|b| b.joins.is_none()), "{why}");
        }
    }

    /// This node is its owner's in `home`, and a guest in `friends`, where
    /// `bo` is.
    fn with_a_friend(n: &Arc<NodeInner>, v2: bool) {
        use aspen_wire::identity::{MeshRoot, Person};
        let (mine, theirs) = (MeshRoot::create("home"), MeshRoot::create("friends"));
        let p = |id: &str| Person {
            id: id.into(),
            name: id.into(),
        };
        let mut me = NodeIdentity::create("home1");
        me.install_cert(
            mine.certify_v2(&me.join_request(), "node", p("o1"), "o1")
                .unwrap(),
        )
        .unwrap();
        let r = NodeIdentity::create("bo").join_request();
        let cert = if v2 {
            theirs.certify_v2(&r, "node", p("bo"), "bo").unwrap()
        } else {
            theirs.certify(&r).unwrap()
        };
        let st = MeshState::new(me, bare_mesh("home", mine.root_public.clone(), vec![]));
        st.extra.write().unwrap().push(bare_mesh(
            "friends",
            theirs.root_public.clone(),
            vec![crate::mesh::PeerConfig { cert, url: None }],
        ));
        *n.mesh.write().unwrap() = Some(Arc::new(st));
    }

    /// A peer of somebody else's mesh doesn't, with either certificate.
    #[tokio::test]
    async fn a_friend_does_not_say_that_a_project_joined() {
        for v2 in [true, false] {
            let t = tempfile::tempdir().unwrap();
            let node = crate::node::Node::open(&t.path().join("data")).unwrap();
            let n = &node.inner;
            with_a_friend(n, v2);
            crate::boards::put_back(n, &json!({ "id": "x", "name": "P", "mesh": "home" })).unwrap();
            assert!(!says_it_joined(n, "bo", joined_entry()), "version 2: {v2}");
        }
    }

    /// Which of a peer's records about project `id` this node takes, and
    /// what it lets the peer hold and read. `n` tells the calls apart.
    fn taken(inner: &Arc<NodeInner>, peer: &str, id: &str, n: u32) -> Vec<&'static str> {
        let gate = crate::authz::MergeGate::for_peer(inner, peer);
        let by = json!({ "person": "o1", "name": "Ana", "node": peer });
        let name = format!("Q{n}");
        let mesh = crate::boards::project_mesh(inner, id);
        let board = json!({ "id": id, "name": name, "mesh": mesh, "updated_at": 1.0,
            "stamps": { "name": 1.0 } });
        let file = json!({ "project": id, "path": format!("{n}.md"), "rev": format!("r{n}"),
            "sha": "s", "size": 1, "by": "operator", "node": peer, "at": 5.0, "edited_by": by });
        let work = json!({ "id": format!("w-{id}{n}"), "project": id, "title": "T",
            "by": "operator", "at": 5.0, "edited": 5.0, "edited_by": by });
        let pattern = json!({ "kind": "use", "project": id, "library": "eng",
            "library_name": "Eng", "name": format!("a{n}"), "version": 1, "hash": crate::library::hash_of(&[]),
            "title": "A", "description": "d", "files": [], "at": 1.0, "by": by, "edited": 2.0,
            "edited_by": by });
        let t = crate::holders::Projects::load(inner);
        let who = crate::holders::Peer::load(inner, peer);
        let holds = t.peer_holds(inner, id, &who);
        let caller = crate::caller::for_peer(inner, peer, false);
        let reads = crate::authz::allowed_about(
            inner,
            crate::authz::op_need("project_pull").unwrap(),
            &caller,
            &crate::authz::About::project(id),
        );
        let row = serde_json::from_value(pattern).unwrap();
        [
            (
                "project",
                gate_board(inner, &gate, &board).is_some_and(|b| b.name == name),
            ),
            (
                "file",
                merge_file(inner, &gate, &serde_json::from_value(file).unwrap()) == Some(true),
            ),
            (
                "work",
                merge_work(inner, &gate, &serde_json::from_value(work).unwrap()) == Some(true),
            ),
            (
                "pattern",
                crate::library::merge_incoming(inner, &gate, &row) == Some(true),
            ),
            ("holds", holds),
            ("reads", reads.is_ok()),
        ]
        .into_iter()
        .filter_map(|(k, ok)| ok.then_some(k))
        .collect()
    }

    const EVERYTHING: [&str; 6] = ["project", "file", "work", "pattern", "holds", "reads"];

    /// Each record is judged by who the peer is in its project's own mesh
    /// (w-6bd0): whichever mesh is this node's primary one, and with either
    /// certificate.
    #[tokio::test]
    async fn a_peer_is_judged_in_the_projects_mesh() {
        for (v2, primary, both) in [
            (true, "contoso", false),
            (true, "contoso", true),
            (true, "home", false),
            (true, "home", true),
            (false, "contoso", false),
            (false, "contoso", true),
            (false, "home", false),
            (false, "home", true),
        ] {
            let t = tempfile::tempdir().unwrap();
            let node = crate::node::Node::open(&t.path().join("data")).unwrap();
            let n = &node.inner;
            ana_in_two(n, v2, primary, both);
            for (id, mesh) in [("x", "home"), ("y", "contoso")] {
                let b = crate::boards::listed_board(id, "P", mesh, None);
                crate::boards::upsert_and_notify(n, &b).unwrap();
            }
            let why = format!("v2 {v2}, primary {primary}, both {both}");
            // One this node has no record of yet, offered on each mesh's link.
            let t = crate::holders::Projects::load(n);
            let offers = |peer: &str, mesh: &str| {
                let who = crate::holders::Peer::load(n, peer);
                t.peer_offers(n, "new", &who, mesh)
            };
            assert!(offers("desk", "home"), "{why}");
            assert!(!offers("tab", "home"), "{why}");
            assert!(!offers("desk", "contoso"), "{why}");
            assert_eq!(taken(n, "desk", "x", 1), EVERYTHING, "{why}");
            // Nothing else is taken from a peer or sent to one: Ana has no role
            // on the organization's project, where owning `home` counts for
            // nothing, and `tab` isn't in `home`. (A request may still read:
            // that's the link's policy, and no record moves by it.)
            for (peer, id, k) in [("desk", "y", 2), ("tab", "x", 3), ("tab", "y", 4)] {
                let y = taken(n, peer, id, k);
                assert!(
                    !y.iter().any(|k| *k != "reads"),
                    "{why}, {peer} {id}: {y:?}"
                );
            }
        }
    }

    /// Being trusted in one's own mesh counts for nothing in another's.
    #[tokio::test]
    async fn a_peer_of_another_mesh_changes_nothing() {
        for v2 in [true, false] {
            let t = tempfile::tempdir().unwrap();
            let node = crate::node::Node::open(&t.path().join("data")).unwrap();
            let n = &node.inner;
            with_a_friend(n, v2);
            for (id, mesh) in [("x", "home"), ("z", "friends")] {
                let b = crate::boards::listed_board(id, "P", mesh, None);
                crate::boards::upsert_and_notify(n, &b).unwrap();
            }
            let x = taken(n, "bo", "x", 1);
            assert!(!x.iter().any(|k| *k != "reads"), "version 2 {v2}: {x:?}");
            assert!(!library_sync(n, "bo"), "version 2: {v2}");
            assert_eq!(
                taken(n, "bo", "z", 2)[..5],
                EVERYTHING[..5],
                "version 2: {v2}"
            );
        }
    }

    /// A desk is kept under one key here, and travels under the one its
    /// project's mesh knows. The start's cleanup leaves it alone.
    #[tokio::test]
    async fn a_desk_travels_under_the_projects_meshs_key() {
        for (primary, here, home, contoso) in [
            ("contoso", "p1", "owner", "p1"),
            ("home", "owner", "owner", "p1"),
        ] {
            let t = tempfile::tempdir().unwrap();
            let node = crate::node::Node::open(&t.path().join("data")).unwrap();
            let n = &node.inner;
            ana_in_two(n, true, primary, true);
            let keys = crate::boards::DeskKeys::load(n);
            for (id, mesh, key) in [("x", "home", home), ("y", "contoso", contoso)] {
                let b = crate::boards::listed_board(id, "P", mesh, None);
                crate::boards::upsert_and_notify(n, &b).unwrap();
                assert_eq!(keys.sent(mesh), key, "{primary}, {mesh}");
                assert_eq!(keys.kept(mesh, key), here);
                assert_eq!(keys.on_link(mesh, here).as_deref(), Some(key));
                assert_eq!(keys.kept(mesh, "bo"), "bo");
                // The peer is asked for, and may have, what it calls its own.
                let who = crate::holders::Peer::load(n, "desk");
                let t = crate::holders::Projects::load(n);
                assert_eq!(t.key_of(id, &who).as_deref(), Some(key));
                n.store
                    .merge_desk(
                        id,
                        here,
                        &json!({ "tab_order": ["a"], "stamps": { "tab_order": 1.0 } }),
                        false,
                    )
                    .unwrap();
                let sent = roster_payload_for(n, Some(mesh));
                assert!(sent["desks"][format!("{id} {key}")].is_string(), "{sent}");
            }
            let t = crate::holders::Projects::load(n);
            n.store
                .merge_desk("y", "bo", &json!({ "tab_order": [] }), false)
                .unwrap();
            assert_eq!(
                crate::holders::prune_desks(n, &t),
                1,
                "{primary}: only Bo's"
            );
            assert!(n.store.desk("x", here).is_some() && n.store.desk("y", here).is_some());
        }
    }

    /// Ana's machine with `primary` first, and one of the organization's of
    /// `kind`: a project's home, or Bo's. Both hold project `y` and library
    /// `lib` of the organization, where Ana is a builder.
    fn ana_builds(
        dir: &std::path::Path,
        primary: &str,
        kind: &str,
    ) -> (crate::node::Node, crate::node::Node) {
        ana_with_role(dir, primary, kind, "builder")
    }

    /// [`ana_builds`], with Ana in role `role`.
    fn ana_with_role(
        dir: &std::path::Path,
        primary: &str,
        kind: &str,
        role: &str,
    ) -> (crate::node::Node, crate::node::Node) {
        use aspen_wire::identity::{Person, RoleList};
        let open = |name: &str| crate::node::Node::open(&dir.join(name)).unwrap();
        let (ana, theirs) = (open("ana"), open("theirs"));
        let (a, b) = (&ana.inner, &theirs.inner);
        let iss = ana_in_two(a, true, primary, false);
        let me = a.mesh().unwrap();
        let mine = me.cert_for("contoso").unwrap();
        let mut roles = std::collections::HashMap::new();
        for id in ["y", "lib"] {
            let list: RoleList = serde_json::from_value(json!({
                "v": 1, "org": "contoso", "project": id, "serial": 1, "issued_at": 1,
                "not_after": 9_999_999_999u64, "roles": aspen_wire::identity::starting_roles(),
                "members": [{ "person": "p1", "name": "Ana", "role": role },
                            { "person": "p2", "name": "Bo", "role": "owner" }],
                "service": [{ "name": "org1", "service": crate::replicate::PROJECT_HOME }],
            }))
            .unwrap();
            roles.insert(id.to_owned(), iss.sign_roles(&list).unwrap());
        }
        // The lists are on both.
        let give = |c: &mut MeshConfig| {
            c.roles.extend(roles.clone());
            c.policy = Some("roles".into());
        };
        if primary == "contoso" {
            give(&mut me.config.write().unwrap());
        } else {
            give(&mut me.extra.write().unwrap()[0]);
        }
        let mut org = me
            .configs()
            .into_iter()
            .find(|c| c.mesh == "contoso")
            .unwrap();
        let mut id = NodeIdentity::create("org1");
        let bo = (kind == "node").then(|| Person {
            id: "p2".into(),
            name: "Bo".into(),
        });
        let cert = iss
            .certify_v2(&id.join_request(), kind, bo, None, 3600)
            .unwrap();
        id.install_cert(cert).unwrap();
        org.peers = vec![crate::mesh::PeerConfig {
            cert: mine,
            url: None,
        }];
        *b.mesh.write().unwrap() = Some(Arc::new(MeshState::new(id, org)));
        let y = crate::boards::listed_board("y", "P", "contoso", None);
        let lib = crate::boards::listed_board("lib", "L", "contoso", Some("library"));
        for n in [a, b] {
            crate::boards::upsert_and_notify(n, &y).unwrap();
            crate::boards::upsert_and_notify(n, &lib).unwrap();
        }
        drop(me);
        (ana, theirs)
    }

    /// A builder on an organization's project adds an agent of their own,
    /// on a machine with either mesh first. The project's home and another
    /// member's machine both take the entry (w-eb1b).
    #[tokio::test]
    async fn a_builders_own_agent_reaches_the_organizations_machines() {
        for (primary, kind) in [
            ("home", "service"),
            ("home", "node"),
            ("contoso", "service"),
            ("contoso", "node"),
        ] {
            {
                let t = tempfile::tempdir().unwrap();
                let (ana, theirs) = ana_builds(t.path(), primary, kind);
                let (a, b) = (&ana.inner, &theirs.inner);
                let agent = format!("{kind}@web@{}", a.node_name());
                let pane = json!({ "kind": "session", "id": "e1", "agent": agent });
                crate::boards::patch_and_notify(a, &json!({ "id": "y", "layout": pane })).unwrap();
                let sent = crate::boards::find(a, "y").unwrap();
                let entry = |n: &Arc<NodeInner>, agent: &str| -> Value {
                    let b = crate::boards::find(n, "y").unwrap();
                    let all = b.agents.unwrap();
                    let e = all.as_array().unwrap().iter().find(|e| e["agent"] == agent);
                    e.unwrap().clone()
                };
                let on = |n: &Arc<NodeInner>| {
                    let b = crate::boards::find(n, "y").unwrap();
                    crate::store::live_agents(b.agents.as_ref())
                };
                assert!(on(a).contains(&agent), "{:?}", sent.agents);
                let gate = crate::authz::MergeGate::for_peer(b, &a.node_name());
                merge_board(b, &gate, &serde_json::to_value(&sent).unwrap());
                assert!(on(b).contains(&agent), "{primary} first, to a {kind}");
                assert_eq!(entry(a, &agent)["person"], "p1");
                assert_eq!(entry(a, &agent)["added_by"], "p1");

                // One written before this was fixed is put right once, and
                // then the others take it.
                let mut old = entry(a, &agent);
                let name = format!("old-{kind}@web");
                let harness = aspen_core::Harness::Claude;
                let repo = t.path().join("web");
                a.store
                    .register_agent(&name, &repo, "web", kind, None, None, harness)
                    .unwrap();
                // Nor is an agent this node doesn't have, or one taken off.
                let mut others = vec![old.clone(), old.clone()];
                others[0]["id"] = json!(format!("gone-{agent}"));
                others[1]["id"] = json!(format!("off-{agent}"));
                others[1]["removed"] = json!(true);
                for e in &mut others {
                    e["agent"] = e["id"].clone();
                    e["person"] = json!(crate::boards::desk_key(a, None));
                }
                crate::boards::put_back(a, &json!({ "id": "y", "agents": others.clone() }))
                    .unwrap();
                old["id"] = json!(format!("old-{agent}"));
                old["agent"] = old["id"].clone();
                let wrong = crate::boards::desk_key(a, None);
                old["person"] = json!(wrong);
                crate::boards::put_back(a, &json!({ "id": "y", "agents": [old] })).unwrap();
                let fixed = usize::from(primary == "home");
                assert_eq!(crate::boards::name_own_agents(a, None), fixed);
                assert_eq!(crate::boards::name_own_agents(a, None), 0);
                for e in &others {
                    assert_eq!(entry(a, e["id"].as_str().unwrap())["person"], json!(wrong));
                }
                let sent = crate::boards::find(a, "y").unwrap();
                merge_board(b, &gate, &serde_json::to_value(&sent).unwrap());
                assert!(on(b).contains(&format!("old-{agent}")), "{:?}", sent.agents);

                // And she takes her own off again.
                let empty =
                    json!({ "id": "y", "layout": { "kind": "empty", "id": "e1" }, "bench": [] });
                crate::boards::patch_and_notify(a, &empty).unwrap();
                let sent = crate::boards::find(a, "y").unwrap();
                merge_board(b, &gate, &serde_json::to_value(&sent).unwrap());
                assert!(on(b).is_empty(), "{:?}", on(b));
            }
        }
    }

    /// The rest of what a builder writes for themselves on an organization's
    /// project: that their agent answers, that a folder of theirs may be
    /// read, and a draft of a pattern. Written as the console does, and
    /// judged by the gate of the other machine.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_builder_writes_for_themselves_reaches_the_others() {
        for (primary, kind) in [
            ("home", "service"),
            ("home", "node"),
            ("contoso", "service"),
            ("contoso", "node"),
        ] {
            let why = format!("{primary} first, to a {kind}");
            let t = tempfile::tempdir().unwrap();
            let (ana, theirs) = ana_builds(t.path(), primary, kind);
            let (a, b) = (&ana.inner, &theirs.inner);
            let gate = crate::authz::MergeGate::for_peer(b, &a.node_name());
            let folder = t.path().join("web");
            std::fs::create_dir_all(&folder).unwrap();
            a.store
                .register_agent(
                    "main@web",
                    &folder,
                    "web",
                    "s1",
                    None,
                    None,
                    aspen_core::Harness::Claude,
                )
                .unwrap();
            let agent = format!("main@web@{}", a.node_name());
            let pane = json!({ "kind": "session", "id": "e1", "agent": agent });
            crate::boards::patch_and_notify(a, &json!({ "id": "y", "layout": pane })).unwrap();
            // Bo listed the code, which both have.
            let part = json!([{ "id": "c-1", "name": "erp", "edited": 1.0 }]);
            for n in [a, b] {
                crate::boards::put_back(n, &json!({ "id": "y", "code": part })).unwrap();
            }

            let grant = json!({ "project": "y", "allowance": 1000, "text": "Ask about x" });
            crate::asking::allow(a, "main@web", &grant).await.unwrap();
            let grant = json!({ "project": "y", "part": "c-1", "path": folder });
            crate::code::serve(a, "code_allow", &grant).await.unwrap();
            let sent = crate::boards::find(a, "y").unwrap();
            merge_board(b, &gate, &serde_json::to_value(&sent).unwrap());
            let there = crate::boards::find(b, "y").unwrap();
            let by_ana = |l: &Option<Value>| {
                let l = l.as_ref().and_then(|l| l.as_array()).into_iter().flatten();
                l.filter(|e| e["person"] == "p1").count()
            };
            assert_eq!(by_ana(&there.agents), 1, "{why}: {:?}", there.agents);
            assert_eq!(by_ana(&there.answers), 1, "{why}: {:?}", sent.answers);
            assert_eq!(by_ana(&there.code), 1, "{why}: {:?}", sent.code);

            let named = |name: &str| crate::library::DraftPatch {
                name: Some(name.into()),
                ..Default::default()
            };
            let d = crate::library::save_draft(a, "lib", None, named("retry")).unwrap();
            assert_eq!(d.by.person, "p1", "{why}");
            let take = |d: &crate::library::Draft| {
                crate::library::merge_incoming(b, &gate, &crate::library::Row::Draft(d.clone()))
            };
            assert_eq!(take(&d), Some(true), "{why}");
            // One written before this was fixed is still hers here, and the
            // others take it once she saves it again.
            let mut old = d.clone();
            old.id = "old".into();
            old.by.person = crate::boards::desk_key(a, None);
            a.store
                .put_standard_row(&crate::library::Row::Draft(old.clone()))
                .unwrap();
            assert_eq!(take(&old), (primary == "contoso").then_some(true), "{why}");
            let saved = crate::library::save_draft(a, "lib", Some("old"), named("again")).unwrap();
            assert_eq!(take(&saved), Some(true), "{why}");
        }
    }

    /// Whom work is for on an organization's project is the same person on
    /// each of its machines, whichever mesh is first on them (w-8022).
    #[tokio::test]
    async fn an_assignee_is_the_same_person_on_every_machine() {
        use crate::attention::assigned_work;
        for (primary, kind) in [
            ("home", "service"),
            ("home", "node"),
            ("contoso", "service"),
            ("contoso", "node"),
        ] {
            let why = format!("{primary} first, with a {kind}");
            let t = tempfile::tempdir().unwrap();
            let (ana, theirs) = ana_builds(t.path(), primary, kind);
            let (a, b) = (&ana.inner, &theirs.inner);
            let y = |n: &Arc<NodeInner>| crate::boards::find(n, "y").unwrap();
            let item = |title: &str, to: &str| crate::work::NewItem {
                title: title.into(),
                assignee: Some(to.into()),
                ..Default::default()
            };
            let needs = |n: &Arc<NodeInner>| {
                let mut l: Vec<String> = assigned_work(n)
                    .iter()
                    .map(|w| w["title"].as_str().unwrap().to_owned())
                    .collect();
                l.sort();
                l
            };
            let bos = |l: &[&str]| -> Vec<String> {
                let l = l.iter().filter(|_| kind == "node");
                l.map(|x| (*x).to_owned()).collect()
            };
            let gate = crate::authz::MergeGate::for_peer(b, &a.node_name());
            let give = |w: &crate::work::WorkItem| {
                assert_eq!(merge_work(b, &gate, w), Some(true), "{why}: {}", w.title);
            };

            // Ana and her agent name Bo and Ana, in each way there is.
            for (title, by, to, id) in [
                ("bo1", "operator", "person:p2", "person:p2"),
                ("bo2", "main@web", "@person:bo", "person:p2"),
                ("ana1", "main@web", "operator", "person:p1"),
                ("ana2", "operator", "@operator", "person:p1"),
                ("ana3", "main@web", "person:Ana", "person:p1"),
            ] {
                let w = crate::work::add(a, &y(a), by, item(title, to)).unwrap();
                assert_eq!(w.assignee.as_deref(), Some(id), "{why}: {title}");
                let kept = a.store.work_item(&w.id).unwrap().unwrap();
                assert_eq!(kept.edited_by.as_ref().unwrap().person, "p1", "{why}");
                give(&kept);
            }
            let e = crate::work::add(a, &y(a), "main@web", item("x", "person:cy")).unwrap_err();
            assert!(e.to_string().contains("person:p2 (Bo)"), "{why}: {e}");
            assert_eq!(needs(a), ["ana1", "ana2", "ana3"], "{why}");
            assert_eq!(needs(b), bos(&["bo1", "bo2"]), "{why}");
            // The page that lists all work says the same.
            let turns = |n: &Arc<NodeInner>| {
                let v = crate::work_overview::open(n);
                let l = v["items"].as_array().unwrap().iter();
                let mut l: Vec<String> = l
                    .filter(|w| w["turn"] == "you")
                    .map(|w| w["title"].as_str().unwrap().to_owned())
                    .collect();
                l.sort();
                l
            };
            assert_eq!(turns(a), needs(a), "{why}");
            assert_eq!(turns(b), needs(b), "{why}");
            for w in crate::work_overview::open(a)["items"].as_array().unwrap() {
                assert_eq!(w["yours"], w["assignee"] == "person:p1", "{why}: {w}");
            }
            // A goal waits for a person, blocked or not.
            let mut l = crate::work_overview::look(a, &y(a)).left;
            l.retain(|x| x.turn != crate::work_overview::Turn::You);
            assert!(l.is_empty(), "{why}: {l:?}");

            // A request that is accepted for someone.
            let r = crate::work::request(a, &y(a), "x@far", None, "asked", "").unwrap();
            let to = Some("operator".to_owned());
            let w = crate::work::accept(a, &y(a), "main@web", &r.id, None, None, to).unwrap();
            assert_eq!(w.assignee.as_deref(), Some("person:p1"), "{why}");
            crate::work::close(a, &y(a), "main@web", &w.id, "done").unwrap();

            // Bo gives one to Ana, who hears of it by the id she reads with.
            let mut w = crate::work::add(a, &y(a), "main@web", item("from bo", "")).unwrap();
            w.assignee = Some("person:p1".into());
            crate::work::touch(&mut w, &["assignee"], a.store.hlc_now());
            assert!(crate::work::merge_incoming(a, &w));
            assert!(needs(a).contains(&"from bo".to_owned()), "{why}");
            let v = crate::attention::Viewer::current(a);
            let heard = a.store.notices_since(-1, 50).unwrap();
            let heard: Vec<_> = heard
                .iter()
                .filter(|n| n.body.as_deref().is_some_and(|b| b.contains("from bo")))
                .collect();
            assert_eq!(heard.len(), 1, "{why}");
            assert!(
                v.sees_notice(heard[0].person.as_deref(), true),
                "{why}: {heard:?}"
            );

            // An older node wrote `operator`: it means who wrote it last,
            // and stays theirs when another person changes the item.
            let mut old = crate::work::add(a, &y(a), "main@web", item("old", "")).unwrap();
            old.assignee = Some("operator".into());
            old.edited_by = Some(crate::caller::By {
                node: a.node_name(),
                ..crate::caller::by(a)
            });
            crate::work::touch(&mut old, &["assignee"], a.store.hlc_now());
            a.store.put_work(&old).unwrap();
            give(&old);
            assert!(needs(a).contains(&"old".to_owned()), "{why}");
            assert_eq!(needs(b), bos(&["bo1", "bo2"]), "{why}");
            let patch = crate::work::Patch {
                priority: Some(1),
                ..Default::default()
            };
            let w = crate::work::update(b, &y(b), "x@y", &old.id, patch).unwrap();
            assert_eq!(w.assignee.as_deref(), Some("person:p1"), "{why}");

            // In Ana's own mesh, she is `operator`, as before.
            if primary == "home" {
                let own = json!({ "id": "own", "name": "Own", "mesh": "home" });
                crate::boards::patch_and_notify(a, &own).unwrap();
                let own = crate::boards::find(a, "own").unwrap();
                let w = crate::work::add(a, &own, "main@web", item("own", "operator")).unwrap();
                assert_eq!(w.assignee.as_deref(), Some("operator"));
                assert!(needs(a).contains(&"own".to_owned()));
            }

            // The console offers the project's people, and only its.
            let offered = crate::attention::project_people(a);
            let y1 = offered.iter().find(|p| p["id"] == "y").unwrap();
            let ids = y1["people"].as_array().unwrap().iter().map(|p| &p["id"]);
            assert_eq!(ids.collect::<Vec<_>>(), ["p1", "p2"], "{why}");
            assert!(!offered.iter().any(|p| p["id"] == "own"), "{why}");

            // Ana can't take a new version of a pattern here, and Bo can.
            for n in [a, b] {
                let who = crate::attention::administrator(n, &y(n));
                assert_eq!(who.as_deref(), Some("person:p2"), "{why}");
            }
        }
    }

    /// Requests, and a note that says "operator", are for the people of the
    /// project's own mesh, whichever is first on the machine (w-8b53).
    #[tokio::test]
    async fn requests_and_notes_go_by_the_projects_mesh() {
        let mut wrong = Vec::new();
        for (primary, role) in [
            ("home", "observer"),
            ("home", "builder"),
            ("contoso", "observer"),
            ("contoso", "builder"),
        ] {
            let t = tempfile::tempdir().unwrap();
            let (ana, bo) = ana_with_role(t.path(), primary, "node", role);
            let (a, b) = (&ana.inner, &bo.inner);
            let y = |n: &Arc<NodeInner>| crate::boards::find(n, "y").unwrap();
            let mut check = |what: &str, got: bool, want: bool| {
                if got != want {
                    wrong.push(format!("{primary} first, {role}: {what} is {got}"));
                }
            };
            let r = crate::work::request(b, &y(b), "x@far", None, "asked", "").unwrap();
            crate::work::merge_incoming(a, &r);
            let sees = |n: &Arc<NodeInner>| !crate::attention::open_requests(n).is_empty();
            check("Ana's request", sees(a), role == "builder");
            check("Bo's request", sees(b), true);

            // One agent of each, with a note that says "operator".
            for (n, agent) in [(a, "main@web"), (b, "main@erp")] {
                let repo = t.path().join(agent);
                let harness = aspen_core::Harness::Claude;
                let store = &n.store;
                let sid = agent;
                store
                    .register_agent(agent, &repo, &agent[5..], sid, None, None, harness)
                    .unwrap();
                let new = crate::work::NewItem {
                    title: agent.into(),
                    ..Default::default()
                };
                let w = crate::work::add(n, &y(n), agent, new).unwrap();
                let patch = crate::work::Patch {
                    note: Some("Waiting for the operator.".into()),
                    status: Some("blocked".into()),
                    ..Default::default()
                };
                let w = crate::work::update(n, &y(n), agent, &w.id, patch).unwrap();
                crate::work::merge_incoming(if n.node_name() == a.node_name() { b } else { a }, &w);
            }
            for (n, who, own) in [(a, "Ana", "main@web"), (b, "Bo", "main@erp")] {
                let v = crate::work_overview::open(n);
                for w in v["items"].as_array().unwrap() {
                    if let Some(asks) = w["asks_operator"].as_bool() {
                        let title = w["title"].as_str().unwrap();
                        check(&format!("{who} named by {title}"), asks, title == own);
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// A builder can't change an organization's Brief, on their own machine
    /// either: nobody else would take it. Their desk is theirs, and so is
    /// the Brief of a project in their own mesh.
    #[tokio::test]
    async fn a_builders_own_console_refuses_what_the_others_would() {
        for primary in ["home", "contoso"] {
            let t = tempfile::tempdir().unwrap();
            let (ana, _theirs) = ana_builds(t.path(), primary, "service");
            let a = &ana.inner;
            let own = json!({ "id": "own", "name": "Own", "mesh": "home" });
            crate::boards::patch_and_notify(a, &own).unwrap();
            let patch = |v: Value| {
                crate::caller::scope_sync(crate::caller::local(a), || {
                    crate::boards::patch_and_notify(a, &v)
                })
            };
            let e = patch(json!({ "id": "y", "charter": "mine" })).unwrap_err();
            assert!(e.to_string().contains("Ana's role"), "{primary}: {e}");
            assert_eq!(crate::boards::find(a, "y").unwrap().charter, None);
            let empty = json!({ "kind": "empty", "id": "e9" });
            assert!(patch(json!({ "id": "y", "layout": empty })).unwrap());
            assert!(patch(json!({ "id": "own", "charter": "mine" })).unwrap());
        }
    }

    #[test]
    fn a_settled_late_change_needs_what_other_changes_need() {
        for (entry, owner, admin, may) in [
            ("out", false, true, false),
            ("out", true, false, true),
            ("late/x", false, true, true),
            ("late/x", false, false, false),
        ] {
            let e = json!({ "id": entry });
            assert_eq!(crate::join::entry_allowed(&e, owner, admin), may, "{entry}");
        }
    }

    /// An organization's project home offers no sign-in, and a member of an
    /// organization asks nobody for an https certificate while no linked
    /// machine holds the root.
    #[tokio::test]
    async fn a_home_signs_in_to_nothing_and_an_organization_gives_no_certificate() {
        let t = tempfile::tempdir().unwrap();
        for kind in ["service", "node"] {
            let node = crate::node::Node::open(&t.path().join(kind)).unwrap();
            let n = &node.inner;
            let files = crate::mesh::MeshFiles::new(n.data_dir.as_deref().unwrap());
            assert_eq!(crate::tls::org_without_root(n, &files), None, "no mesh");
            let (st, _) = in_contoso(kind);
            *n.mesh.write().unwrap() = Some(Arc::new(st));
            assert_eq!(
                crate::tls::org_without_root(n, &files),
                None,
                "no controller"
            );
            let (st, _) = in_contoso(kind);
            st.config.write().unwrap().controller = serde_json::from_value(
                json!({ "url": "http://127.0.0.1:1", "api": "http://127.0.0.1:1", "renew_every": 3600, "name": "Contoso", "renewed_at": 0 }),
            )
            .unwrap();
            *n.mesh.write().unwrap() = Some(Arc::new(st));
            assert_eq!(
                crate::tls::org_without_root(n, &files).as_deref(),
                Some("Contoso")
            );
            // A runtime that nobody has, so that nothing runs here.
            let e = crate::signin::start(n, "none", "test")
                .await
                .err()
                .unwrap()
                .to_string();
            assert_eq!(e.contains("project home"), kind == "service", "{e}");
            if kind == "service" {
                assert!(crate::signin::runtimes(n).is_empty());
            }
        }
    }

    /// Bo is on a project of an organization's, and can't read the library
    /// that one of its patterns comes from. The project's home can.
    #[tokio::test]
    async fn a_home_writes_the_question_about_a_listed_version_and_nothing_else() {
        use aspen_wire::catalog::{Catalog, Entry, Listed};
        use aspen_wire::identity::{Issuer, IssuerStatement, MeshRoot, Person, RoleList};
        let root = MeshRoot::create("contoso");
        let key = NodeIdentity::create("issuer");
        let now = crate::store::now_epoch() as u64;
        let uses = ["cert", "roles", "catalog"];
        let st = IssuerStatement::ed25519(&key.ed_public, &uses, now - 60, now + 86400).unwrap();
        let vouched = root.vouch(&st).unwrap();
        let iss = Issuer::new(&key.ed_secret, &st.id, "contoso", &root.root_public)
            .unwrap()
            .with_statement(vouched.clone());
        let (mut me, home) = (NodeIdentity::create("bo"), NodeIdentity::create("home1"));
        let bo = Person {
            id: "bo".into(),
            name: "Bo".into(),
        };
        me.install_cert(
            iss.certify_v2(&me.join_request(), "node", Some(bo), None, 3600)
                .unwrap(),
        )
        .unwrap();
        let cert = iss
            .certify_v2(&home.join_request(), "service", None, None, 3600)
            .unwrap();
        let list: RoleList = serde_json::from_value(json!({
            "v": 1, "org": "contoso", "project": "app", "serial": 1, "issued_at": now, "not_after": now + 9999,
            "roles": aspen_wire::identity::starting_roles(),
            "members": [{ "person": "bo", "name": "Bo", "role": "owner" }],
            "service": [{ "name": "home1", "service": "project-home" }],
        }))
        .unwrap();
        let mut cfg = bare_mesh(
            "contoso",
            root.root_public.clone(),
            vec![crate::mesh::PeerConfig { cert, url: None }],
        );
        cfg.policy = Some("roles".into());
        cfg.issuers = vec![vouched];
        cfg.controller = serde_json::from_value(
            json!({ "url": "http://127.0.0.1:1", "api": "http://127.0.0.1:1", "renew_every": 3600, "name": "Contoso", "renewed_at": 0 }),
        )
        .unwrap();
        cfg.roles
            .insert("app".into(), iss.sign_roles(&list).unwrap());

        let t = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let n = &node.inner;
        *n.mesh.write().unwrap() = Some(Arc::new(MeshState::new(me, cfg)));
        crate::boards::patch_and_notify(
            n,
            &json!({ "id": "app", "name": "App", "mesh": "contoso", "settings": { "work": true } }),
        )
        .unwrap();
        let by = json!({ "person": "bo", "name": "Bo", "node": "bo" });
        n.store
            .put_standard_row(
                &serde_json::from_value(json!({
                    "kind": "use", "project": "app", "library": "eng", "library_name": "Eng", "name": "a",
                    "version": 1, "hash": crate::library::hash_of(&[]), "title": "A", "description": "d", "files": [],
                    "at": 1.0, "by": by, "edited": 1.0, "edited_by": by,
                }))
                .unwrap(),
            )
            .unwrap();
        let catalog = |serial: u64, versions: &[(u32, bool)]| {
            let c = Catalog {
                v: 1,
                org: "contoso".into(),
                collection: "eng".into(),
                serial,
                issued_at: 1,
                standards: vec![Entry {
                    name: "a".into(),
                    versions: versions
                        .iter()
                        .map(|(v, w)| Listed {
                            version: *v,
                            hash: format!("h{v}"),
                            withdrawn: *w,
                        })
                        .collect(),
                }],
                ..Default::default()
            };
            crate::catalog::take_in(n, "contoso", &[iss.sign_catalog(&c).unwrap()]);
        };
        let item = |v: u32, more: Value| -> crate::work::WorkItem {
            let mut w = json!({
                "id": crate::standards::item_id("app", "eng", "a", v), "project": "app",
                "title": format!("Version {v}"), "by": "aspen", "at": 10.0, "edited": 10.0,
                "metadata": { "standard": { "library": "eng", "name": "a", "version": v } },
                "edited_by": { "person": "owner@home1", "name": "operator", "node": "home1" },
            });
            for (k, x) in more.as_object().unwrap() {
                w[k] = x.clone();
            }
            serde_json::from_value(w).unwrap()
        };
        let gate = crate::authz::MergeGate::for_peer(n, "home1");
        let take = |w: &crate::work::WorkItem| merge_work(n, &gate, w);
        let held = |v: u32| {
            let id = crate::standards::item_id("app", "eng", "a", v);
            n.store.work_item(&id).unwrap().unwrap()
        };

        // Not before the catalog lists the version.
        assert_eq!(take(&item(2, json!({}))), None);
        catalog(1, &[(1, false), (2, false), (3, false)]);
        for bad in [
            json!({ "metadata": null }),
            json!({ "id": "w-1" }),
            json!({ "status": "done" }),
            json!({ "deleted": true }),
        ] {
            assert_eq!(take(&item(2, bad.clone())), None, "{bad}");
        }
        assert_eq!(take(&item(4, json!({}))), None);
        assert_eq!(take(&item(2, json!({}))), Some(true));
        // What a member wrote still comes through the home.
        let ana = json!({ "id": "w-2", "metadata": null, "edited_by": { "person": "ana", "name": "Ana", "node": "mac" } });
        assert_eq!(take(&item(2, ana)), Some(true));

        // The third version replaces the question, also without the library.
        assert_eq!(take(&item(3, json!({}))), Some(true));
        crate::standards::tend(n);
        assert_eq!(held(2).reason.as_deref(), Some("Version 3 came after it."));
        // Withdrawn: the second is the question again.
        catalog(2, &[(1, false), (2, false), (3, true)]);
        crate::standards::tend(n);
        assert_eq!(
            (held(3).status.as_str(), held(2).status.as_str()),
            ("done", "open")
        );
        // Bo can't take what this node can't read, and can say no.
        let review = |w| crate::library::review(n, "app", "eng", "a", w, "", None);
        assert!(review("taken")
            .unwrap_err()
            .to_string()
            .contains("doesn't have the library"));
        assert_eq!(review("differs").unwrap().reviewed.unwrap().version, 2);
        assert_eq!(held(2).reason.as_deref(), Some("Differs."));
    }

    fn bare_mesh(
        name: &str,
        root_public: Vec<u8>,
        peers: Vec<crate::mesh::PeerConfig>,
    ) -> MeshConfig {
        MeshConfig {
            mesh: name.into(),
            root_public,
            peers,
            relay: None,
            relays: vec![],
            policy: None,
            tls_ca: None,
            revocations: None,
            directory: None,
            roles: Default::default(),
            issuers: Vec::new(),
            controller: None,
        }
    }

    /// Two machines share a personal mesh and an organization, and one has
    /// them the other way around: a roster says which one it's for.
    #[test]
    fn a_roster_is_of_the_mesh_that_its_certificate_names() {
        let (st, _) = in_contoso("node");
        st.extra
            .write()
            .unwrap()
            .push(bare_mesh("home", vec![1; 32], vec![]));
        let of = |peer: &str, mesh: &str| roster_mesh(&st, peer, &json!({"cert": {"mesh": mesh}}));
        assert_eq!(of("tab", "home"), "home");
        assert_eq!(of("tab", "contoso"), "contoso");
        // A mesh this node isn't in, or none named: the link's.
        assert_eq!(of("tab", "fabrikam"), "contoso");
        assert_eq!(roster_mesh(&st, "tab", &json!({})), "contoso");
        let laptop = ("laptop".to_owned(), "home".to_owned());
        st.link_mesh.lock().unwrap().extend([laptop]);
        assert_eq!(roster_mesh(&st, "laptop", &json!({})), "home");
        assert_eq!(roster_mesh(&st, "stranger", &json!({})), "contoso");
    }

    #[test]
    fn an_administrators_console_counts_only_on_the_organizations_own_machine() {
        let (home, _) = in_contoso("service");
        assert!(home.admin_console("admins"));
        assert!(!home.admin_console("tab"));
        assert!(!home.admin_console("nobody"));
        // Nothing on a person's machine or a workspace.
        for kind in ["node", "workspace"] {
            assert!(!in_contoso(kind).0.admin_console("admins"));
        }
        // Another organization's administrator, met on another mesh.
        let (_, other) = in_contoso("service");
        let tab = NodeIdentity::create("fabrikam-tab");
        let cert = aspen_wire::identity::NodeCert {
            mesh: "fabrikam".into(),
            ..other
                .certify_admin_console(
                    &tab.join_request(),
                    aspen_wire::identity::Person {
                        id: "p2".into(),
                        name: "Ben".into(),
                    },
                    None,
                    3600,
                )
                .unwrap()
        };
        home.config
            .write()
            .unwrap()
            .peers
            .push(crate::mesh::PeerConfig { cert, url: None });
        assert!(!home.admin_console("fabrikam-tab"));
        // The machine is also in a mesh as someone's node.
        home.extra
            .write()
            .unwrap()
            .push(bare_mesh("home", vec![1; 32], vec![]));
        assert!(!home.admin_console("admins"));
    }

    #[test]
    fn a_refused_renewal_is_remembered_and_said_once() {
        let (st, _) = in_contoso("node");
        assert!(st.refused_lately(b"k").is_none());
        assert!(st.note_refusal(b"k", "no record"));
        assert_eq!(st.refused_lately(b"k").as_deref(), Some("no record"));
        assert!(st.refused_lately(b"other").is_none());
        // Again for the same reason: quiet. Another reason: said.
        assert!(!st.note_refusal(b"k", "no record"));
        assert!(st.note_refusal(b"k", "revoked"));
        // It never grows past its size.
        for i in 0..2 * REFUSALS {
            st.note_refusal(&i.to_be_bytes(), "x");
        }
        assert!(st.refusals.lock().unwrap().len() <= REFUSALS);
    }

    #[test]
    fn a_new_certificate_links_again_at_once() {
        assert!(linking_again(RENEWED));
        assert!(linking_again(&format!(
            "renewed the certificate of 'mac{RENEWED_IT}"
        )));
        assert!(!linking_again("renewal refused: no record of 'mac'"));
        let (st, _) = in_contoso("node");
        let url = "ws://mac:7420/api/federation/ws".to_string();
        st.url_failed(&url, "renewal refused", BACKOFF_CAP_CONFIGURED);
        assert!(st.order_urls(std::slice::from_ref(&url)).is_empty());
        assert!(st.last_ok(&url).is_none());
        st.reach_clear();
        assert_eq!(st.order_urls(std::slice::from_ref(&url)).len(), 1);
        st.url_ok(&url);
        assert!(st.last_ok(&url).is_some());
    }

    #[test]
    fn serves_reads_the_list() {
        let root = aspen_wire::identity::MeshRoot::create("home");
        let mut me = NodeIdentity::create("me");
        me.install_cert(root.certify(&me.join_request()).unwrap())
            .unwrap();
        let person = || aspen_wire::identity::Person {
            id: "p1".into(),
            name: "Ana".into(),
        };
        let node = NodeIdentity::create("n1");
        // A console whose name doesn't say so: the certificate decides.
        let tab = NodeIdentity::create("work-laptop");
        let peers = vec![
            crate::mesh::PeerConfig {
                cert: root
                    .certify_v2(&node.join_request(), "node", person(), "p1")
                    .unwrap(),
                url: None,
            },
            crate::mesh::PeerConfig {
                cert: root
                    .certify_v2(&tab.join_request(), "console", person(), "p1")
                    .unwrap(),
                url: None,
            },
        ];
        let st = MeshState::new(
            me,
            MeshConfig {
                mesh: "home".into(),
                root_public: root.root_public.clone(),
                peers,
                relay: None,
                relays: vec![],
                policy: None,
                tls_ca: None,
                revocations: None,
                directory: None,
                roles: Default::default(),
                issuers: Vec::new(),
                controller: None,
            },
        );
        let names = |v: Vec<crate::mesh::PeerConfig>| -> Vec<String> {
            v.into_iter().map(|p| p.cert.node).collect()
        };
        assert_eq!(names(st.peers()), ["n1", "work-laptop"]);
        assert!(st.is_console("work-laptop"));
        assert!(st.is_console("console-gone"));
        assert!(!st.is_console("n1"));
        // No list yet: asked for everything; a console, for nothing.
        assert_eq!(names(st.peers_serving("search")), ["n1"]);
        assert!(st.serves("n1", "mail"));
        // A list: what it says.
        st.note("n1", |h| {
            h.serves = Some(vec!["projects".into(), "blobs".into()])
        });
        assert!(st.serves("n1", "blobs"));
        assert!(!st.serves("n1", "search"));
        assert!(st.peers_serving("mail").is_empty());
        // A call to a group the peer doesn't answer fails at once.
        let call = |op: &str| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(st.api_call(
                "n1",
                op,
                "",
                serde_json::Value::Null,
                std::time::Duration::from_millis(50),
            ))
            .unwrap_err()
            .to_string()
        };
        assert_eq!(call("node_repos"), "n1 doesn't answer repos");
        // No list again: everything.
        st.note("n1", |h| h.serves = None);
        assert!(st.serves("n1", "search"));
        // A call the peer refused before fails at once, until its link
        // comes back up; other calls in the same group still go.
        st.refused
            .lock()
            .unwrap()
            .entry("n1".into())
            .or_default()
            .insert("project_transcripts".into());
        assert!(call("project_transcripts").contains("asked before"));
        assert!(call("project_transcript").contains("no live link"));
    }
}

#[cfg(test)]
mod whose_tests {
    use super::whose;
    use aspen_wire::identity::CertBody;

    fn cert(kind: &str, person: Option<&str>) -> CertBody {
        serde_json::from_value(serde_json::json!({
            "v": 2, "org": "acme", "kind": kind, "name": "n",
            "ed_public": "", "x_public": "",
            "person": person.map(|p| serde_json::json!({ "id": p, "name": p })),
            "not_before": 0, "not_after": 1, "serial": "s", "issuer": "root",
        }))
        .unwrap()
    }

    #[test]
    fn a_certificate_says_whose_a_machine_is() {
        let (ana, bo) = (cert("node", Some("ana")), cert("node", Some("bo")));
        let home = cert("service", None);
        assert_eq!(whose(Some(&ana), Some(&ana)), Some("you"));
        assert_eq!(whose(Some(&bo), Some(&ana)), Some("other"));
        assert_eq!(whose(Some(&home), Some(&ana)), Some("service"));
        // A home has no person, so nobody's machine is its own.
        assert_eq!(whose(Some(&ana), Some(&home)), Some("other"));
        // Version 1 certificates name no one.
        assert_eq!(whose(None, Some(&ana)), None);
        assert_eq!(whose(Some(&ana), None), None);
    }
}

#[cfg(test)]
mod hello_tests {
    #[test]
    fn sealed_envelope_is_not_a_hello() {
        let env = serde_json::json!({
            "v": 1, "from": "a", "to": "b", "nonce": "AAAA", "ciphertext": "AAAA", "sig": "AAAA"
        })
        .to_string();
        assert!(serde_json::from_str::<super::Hello>(&env).is_err());
    }

    #[test]
    fn a_peers_joined_relays_are_adopted() {
        use std::collections::HashMap;
        let cf = "wss://r.example.workers.dev/relay?mesh=m".to_string();
        let hosted = vec![
            "ws://b-win:7420/api/federation/relay".to_string(),
            "ws://10.0.0.2:7420/api/federation/relay".to_string(),
        ];
        let mut disc = HashMap::new();
        // B-wsl hears B-win: its hosted relay (first name) and the CF one.
        super::merge_peer_relays(
            &mut disc,
            "b-win",
            &hosted,
            &[cf.clone(), "ws://127.0.0.1:7420/relay".into()],
            false,
            &[],
            &[],
        );
        assert_eq!(disc.get(&cf).map(String::as_str), Some("b-win"));
        assert_eq!(disc.get(&hosted[0]).map(String::as_str), Some("b-win"));
        assert_eq!(
            disc.len(),
            2,
            "loopback skipped, one hosted name only: {disc:?}"
        );
        // Already configured here: not discovered again.
        let mut mine = HashMap::new();
        super::merge_peer_relays(
            &mut mine,
            "b-win",
            &hosted,
            std::slice::from_ref(&cf),
            true,
            &[],
            std::slice::from_ref(&cf),
        );
        assert!(mine.is_empty(), "{mine:?}");
        // The peer leaves the CF relay: dropped.
        super::merge_peer_relays(&mut disc, "b-win", &hosted, &[], false, &[], &[]);
        assert!(!disc.contains_key(&cf));
        assert!(disc.contains_key(&hosted[0]));
    }

    #[test]
    fn joinable_relay_urls() {
        assert!(super::relay_url_joinable(
            "wss://x.workers.dev/relay?mesh=a"
        ));
        assert!(super::relay_url_joinable(
            "ws://BRYON-MINI:7420/api/federation/relay"
        ));
        assert!(!super::relay_url_joinable(
            "ws://127.0.0.1:7420/api/federation/relay"
        ));
        assert!(!super::relay_url_joinable("ws://localhost/relay"));
        assert!(!super::relay_url_joinable("ws://[::1]:7420/relay"));
        assert!(super::relay_url_joinable("ws://[fd7a::1]:7420/relay"));
        assert!(!super::relay_url_joinable("http://x/relay"));
    }
}

#[cfg(test)]
mod sender_tests {
    use super::*;

    #[test]
    fn a_node_speaks_only_for_itself() {
        // Its own agents gain its name, or keep it.
        assert_eq!(
            sender_from("arch@hub", "mac", true).as_deref(),
            Some("arch@hub@mac")
        );
        assert_eq!(
            sender_from("arch@hub@mac", "mac", true).as_deref(),
            Some("arch@hub@mac")
        );
        // Another node's agent, or this node's own, is refused.
        assert_eq!(sender_from("arch@hub@win", "mac", true), None);
        assert_eq!(sender_from("arch@hub@me", "mac", true), None);
        // The operator: ours from the owner's node, that node's from anyone else's.
        assert_eq!(
            sender_from("operator", "mac", true).as_deref(),
            Some("operator")
        );
        assert_eq!(
            sender_from("operator", "ana-mac", false).as_deref(),
            Some("operator@ana-mac")
        );
        assert_eq!(
            sender_from("operator@mac", "mac", true).as_deref(),
            Some("operator")
        );
        assert_eq!(
            sender_from("operator@ana-mac", "ana-mac", false).as_deref(),
            Some("operator@ana-mac")
        );
        assert_eq!(sender_from("operator@win", "mac", true), None);
    }

    #[test]
    fn operator_at_this_node_is_the_operator() {
        assert_eq!(local_recipient("operator@me", "me"), "operator");
        assert_eq!(local_recipient("operator@mac", "me"), "operator@mac");
        assert_eq!(local_recipient("arch@hub", "me"), "arch@hub");
    }
}

#[cfg(test)]
mod blob_tests {
    use super::*;

    fn caller(mesh_owner: bool, person: Option<&str>) -> crate::caller::Caller {
        crate::caller::Caller {
            console: None,
            owner: mesh_owner,
            mesh_owner,
            local: false,
            node: "n".into(),
            name: "x".into(),
            person: person.map(|p| aspen_wire::identity::Person {
                id: p.into(),
                name: p.into(),
            }),
            serial: None,
            admin: false,
        }
    }

    #[test]
    fn a_blob_is_served_only_for_a_project_the_asker_may_read() {
        let ana = caller(false, Some("ana"));
        let readable = |p: &str| p == "p1";
        let has = |p: &str| p == "p1" || p == "p2";
        // Her project, with the blob.
        assert!(blob_allowed(Some(&ana), false, Some("p1"), "s", readable, has).is_ok());
        // A project she may not read, though the blob is in it.
        assert!(blob_allowed(Some(&ana), false, Some("p2"), "s", readable, has).is_err());
        // Her project, but the blob isn't one of its files.
        assert!(blob_allowed(Some(&ana), false, Some("p1"), "s", readable, |_| false).is_err());
        // No project named: refused to her, served to the mesh owner's
        // nodes and to a mesh that hasn't upgraded (an older node).
        assert!(blob_allowed(Some(&ana), false, None, "s", readable, has).is_err());
        assert!(blob_allowed(
            Some(&caller(true, Some("bryon"))),
            false,
            None,
            "s",
            readable,
            has
        )
        .is_ok());
        assert!(blob_allowed(Some(&caller(false, None)), false, None, "s", readable, has).is_ok());
        // A project's home names no person either, but isn't a node from
        // before people: it names the project, like Ana.
        assert!(blob_allowed(Some(&caller(false, None)), true, None, "s", readable, has).is_err());
        assert!(blob_allowed(
            Some(&caller(false, None)),
            true,
            Some("p1"),
            "s",
            readable,
            has
        )
        .is_ok());
    }
}
