//! Servicing: the node's self-update state machine, inventory, and the
//! rolling fleet rollout (docs/SERVICING.md).
//!
//! The daemon never replaces its own binary in-process. It *checks* the
//! release channel, *drains* (refuses new spawns, waits for the quiet
//! gate), then launches `aspen update --restart --unattended` detached and
//! lets that stop it. The updater keeps a rollback slot, health-checks the
//! new daemon, and leaves `update-outcome.json` for the next daemon to
//! report. Peers only ever *hint* that a release exists; every node checks
//! and verifies for itself.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::fleet_notice::ORG;
use crate::node::{NodeInner, TurnState};
use crate::release::{self, ReleaseInfo};
use crate::store::now_epoch;

fn check_interval_secs() -> u64 {
    std::env::var("ASPEN_CHECK_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(6 * 3600)
}
/// A drain that has waited this long is flagged so the console escalates.
const OVERDUE_SECS: f64 = 24.0 * 3600.0;
/// Hints from peers trigger a check at most this often.
const HINT_MIN_GAP_SECS: f64 = 60.0;
/// The fleet event "agent" for node-level servicing events.
pub const NODE_AGENT: &str = "node";

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum NodeState {
    Ready,
    Draining {
        since: f64,
        /// policy | operator | peer:<name> | organization
        by: String,
        /// quiet | now | urgent (an organization's: quiet for 10 minutes)
        when: String,
        /// Why we haven't gone yet (empty = about to).
        waiting_on: Vec<String>,
        overdue: bool,
        target: String,
    },
    Updating {
        since: f64,
        by: String,
        target: String,
    },
    /// Every live session is being moved to `to` (SERVICING.md §evacuate):
    /// spawns are refused until the list is empty or the operator cancels.
    Evacuating {
        since: f64,
        by: String,
        to: String,
        done: Vec<String>,
        /// (agent, why) — not retried in this evacuation.
        skipped: Vec<(String, String)>,
        pending: Vec<String>,
    },
}

impl NodeState {
    pub fn name(&self) -> &'static str {
        match self {
            NodeState::Ready => "ready",
            NodeState::Draining { .. } => "draining",
            NodeState::Updating { .. } => "updating",
            NodeState::Evacuating { .. } => "evacuating",
        }
    }
    /// One line for rosters and status readouts.
    pub fn detail(&self) -> Option<String> {
        match self {
            NodeState::Ready => None,
            NodeState::Draining {
                waiting_on,
                when,
                overdue,
                ..
            } => Some(if waiting_on.is_empty() {
                format!("update ({when}) about to start")
            } else {
                format!(
                    "{}waiting on: {}",
                    if *overdue { "overdue · " } else { "" },
                    waiting_on.join(", ")
                )
            }),
            NodeState::Updating { since, .. } => Some(format!("updater running since {since:.0}")),
            NodeState::Evacuating {
                to,
                done,
                pending,
                skipped,
                ..
            } => Some(format!(
                "evacuating to {to}: {} moved, {} pending{}",
                done.len(),
                pending.len(),
                if skipped.is_empty() {
                    String::new()
                } else {
                    format!(", {} skipped", skipped.len())
                }
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckResult {
    pub at: f64,
    pub ok: bool,
    pub error: Option<String>,
}

/// What the updater leaves behind (`update-outcome.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outcome {
    pub from: String,
    pub to: String,
    pub ok: bool,
    #[serde(default)]
    pub rolled_back: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub trigger: String,
    pub started_at: f64,
    pub finished_at: f64,
    /// Set once a daemon has recorded the fleet event for it.
    #[serde(default)]
    pub recorded: bool,
}

pub fn outcome_path(data_dir: &Path) -> PathBuf {
    data_dir.join("update-outcome.json")
}

pub fn read_outcome(data_dir: &Path) -> Option<Outcome> {
    std::fs::read_to_string(outcome_path(data_dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

pub fn write_outcome(data_dir: &Path, o: &Outcome) -> Result<()> {
    std::fs::create_dir_all(data_dir)?;
    aspen_core::wholefile::write(&outcome_path(data_dir), serde_json::to_string_pretty(o)?)?;
    Ok(())
}

/// Write a failure, unless the updater already said how this try ended: it
/// can fail before it gets that far, for example when the release can't be
/// read, and an older try's outcome must not pass for this one's.
pub fn failed_unless_told(data_dir: &Path, o: Outcome) {
    if read_outcome(data_dir).is_some_and(|r| r.finished_at >= o.started_at) {
        return;
    }
    if let Err(e) = write_outcome(data_dir, &o) {
        tracing::warn!(error = %format!("{e:#}"), "couldn't keep how the update ended");
    }
}

/// What is on this machine, for the roster and the console's node rows.
#[derive(Debug, Serialize)]
pub struct Inventory {
    pub os: &'static str,
    pub arch: &'static str,
    pub started_at: f64,
    pub pid: u32,
}

impl Inventory {
    pub fn json(&self) -> Value {
        json!({
            "os": self.os,
            "arch": self.arch,
            "started_at": self.started_at,
            "pid": self.pid,
        })
    }
}

/// The rolling fleet rollout's progress (lives on the node that runs it).
#[derive(Debug, Clone, Serialize, Default)]
pub struct Rollout {
    pub target: String,
    pub when: String,
    pub order: Vec<String>,
    pub done: Vec<String>,
    pub current: Option<String>,
    pub failed: Option<(String, String)>,
    pub stopped: bool,
    pub finished: bool,
    pub started_at: f64,
    pub finished_at: Option<f64>,
}

pub struct Servicing {
    /// The running binary's version.
    pub current: String,
    /// The binary to run the updater with (resolved at start: after a unix
    /// rename, /proc/self/exe reads "(deleted)").
    pub exe: Option<PathBuf>,
    pub available: Mutex<Option<ReleaseInfo>>,
    pub last_check: Mutex<Option<CheckResult>>,
    /// Versions already announced (event + hint), so each is once.
    announced: Mutex<HashSet<String>>,
    pub state: Mutex<NodeState>,
    pub last_outcome: Mutex<Option<Outcome>>,
    pub inventory: Inventory,
    /// The updater child while it runs — so a failure *before* it stops us
    /// is noticed and the node returns to ready.
    updater: Mutex<Option<std::process::Child>>,
    pub check_now: tokio::sync::Notify,
    wake: tokio::sync::Notify,
    pub rollout: Mutex<Option<Rollout>>,
    rollout_cancel: AtomicBool,
}

impl Servicing {
    pub fn new(current: String, exe: Option<PathBuf>) -> Self {
        Self {
            current,
            exe,
            available: Mutex::new(None),
            last_check: Mutex::new(None),
            announced: Mutex::new(HashSet::new()),
            state: Mutex::new(NodeState::Ready),
            last_outcome: Mutex::new(None),
            inventory: Inventory {
                os: std::env::consts::OS,
                arch: std::env::consts::ARCH,
                started_at: now_epoch(),
                pid: std::process::id(),
            },
            updater: Mutex::new(None),
            check_now: tokio::sync::Notify::new(),
            wake: tokio::sync::Notify::new(),
            rollout: Mutex::new(None),
            rollout_cancel: AtomicBool::new(false),
        }
    }

    pub fn state(&self) -> NodeState {
        self.state.lock().unwrap().clone()
    }

    /// New work is refused while an update is pending.
    pub fn accepting_spawns(&self) -> bool {
        matches!(self.state(), NodeState::Ready)
    }

    /// The newest release we know of, if newer than what runs.
    pub fn newer(&self) -> Option<ReleaseInfo> {
        self.available
            .lock()
            .unwrap()
            .clone()
            .filter(|r| release::is_newer(&r.version, &self.current))
    }

    /// We run something newer than what is published (a retracted tag).
    pub fn withdrawn(&self) -> bool {
        self.available
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|r| release::is_newer(&self.current, &r.version))
    }

    /// The compact form that rides the roster.
    pub fn roster_json(&self, policy_mode: &str) -> Value {
        let st = self.state();
        json!({
            "available": self.newer().map(|r| r.version),
            "withdrawn": self.withdrawn(),
            "state": st.name(),
            "state_detail": st.detail(),
            "policy": policy_mode,
            "inventory": self.inventory.json(),
            "last_outcome": self.last_outcome.lock().unwrap().as_ref().map(|o| json!({
                "from": o.from, "to": o.to, "ok": o.ok, "rolled_back": o.rolled_back,
                "error": o.error, "finished_at": o.finished_at,
            })),
        })
    }
}

/// Full status for GET /api/update and `aspen status`.
pub fn status_json(inner: &Arc<NodeInner>) -> Value {
    let s = &inner.servicing;
    let policy = inner
        .data_dir
        .as_deref()
        .map(crate::settings::load)
        .unwrap_or_default()
        .update;
    let available = s.available.lock().unwrap().clone();
    let newer = s.newer();
    let skipped = newer
        .as_ref()
        .is_some_and(|r| policy.skip.as_deref() == Some(r.version.as_str()));
    let soaked = newer.as_ref().map(|r| soaked(r, &policy));
    json!({
        "current": s.current,
        "sha": crate::federation::VERSION.get().map(|(_, s)| s.clone()),
        "available": newer,
        "latest": available.as_ref().map(|r| r.version.clone()),
        "behind": newer.is_some(),
        "withdrawn": s.withdrawn(),
        "skipped": skipped,
        "soaked": soaked,
        "last_check": *s.last_check.lock().unwrap(),
        "state": s.state(),
        "policy": policy,
        "policy_effective": {
            "auto": policy.auto(),
            "in_window": policy.in_window_now(),
        },
        "waiting_on": if matches!(s.state(), NodeState::Ready) { quiet_gate(inner, false) } else { Vec::new() },
        "inventory": s.inventory.json(),
        "last_outcome": *s.last_outcome.lock().unwrap(),
        "rollout": *s.rollout.lock().unwrap(),
        "exe": s.exe.as_ref().map(|p| p.to_string_lossy().into_owned()),
    })
}

fn soaked(r: &ReleaseInfo, policy: &crate::settings::UpdateSettings) -> bool {
    match (policy.soak_secs(), r.published_at) {
        (Some(soak), Some(published)) => now_epoch() - published >= soak as f64,
        (Some(_), None) => false,
        (None, _) => true,
    }
}

/// Why a restart is not safe right now (empty = safe). `force` skips the
/// session gates (the human said *now*).
///
/// What the gate defends (decision 2026-09-15): work in flight. A session
/// mid-turn, a session with an open prompt (the answer would be lost), or
/// a session whose background activities — subagents, tasks, workflows —
/// are still running as of its last turn boundary. An *idle* session is
/// not a reason to wait: a restart revives it exactly where it is. The
/// earlier "idle for less than five minutes" and "spawned recently" gates
/// made a busy node undrainable — some session had always just finished.
pub fn quiet_gate(inner: &Arc<NodeInner>, force: bool) -> Vec<String> {
    if force {
        return Vec::new();
    }
    let mut out = runtime_gate(inner);
    let sessions: Vec<Arc<crate::node::ManagedSession>> =
        inner.sessions.lock().unwrap().values().cloned().collect();
    for s in &sessions {
        // Under an agent host, a session outlives the restart, prompts
        // and background work included (PROPOSALS-2026-12-A §H-4).
        if s.handle.hosted() {
            continue;
        }
        if s.turn_state() == TurnState::Busy {
            out.push(format!("{} busy", s.name));
            continue;
        }
        if let Some(b) = &s.broker {
            if !b.open_prompts().is_empty() {
                out.push(format!("{} has an open prompt", s.name));
                continue;
            }
        }
        let (tasks, agents) = running_work(inner, s);
        if tasks > 0 || agents > 0 {
            let mut parts = Vec::new();
            if tasks > 0 {
                parts.push(format!(
                    "{tasks} running task{}",
                    if tasks == 1 { "" } else { "s" }
                ));
            }
            if agents > 0 {
                parts.push(format!(
                    "{agents} running subagent{}",
                    if agents == 1 { "" } else { "s" }
                ));
            }
            out.push(format!("{} has {}", s.name, parts.join(" and ")));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// What a restart would cut off however urgent it is: a runtime's update,
/// which could leave the runtime broken, and agents on their way to start
/// again, which would stay stopped.
fn runtime_gate(inner: &NodeInner) -> Vec<String> {
    let updates = crate::runtimes::updating(inner);
    let mut out: Vec<String> = updates.iter().map(|r| format!("{r}'s update")).collect();
    if crate::runtimes::starting_again(inner) {
        out.push("agents that start again".into());
    }
    out
}

/// Background work still going for a session: (shell commands, the rest),
/// by the rule every list and count uses (`node::background`).
fn running_work(inner: &Arc<NodeInner>, s: &crate::node::ManagedSession) -> (usize, usize) {
    if s.running_acts.lock().unwrap().is_empty() {
        return (0, 0);
    }
    let rows = inner.store.agents().unwrap_or_default();
    let Some(row) = rows.iter().find(|a| a.name == s.name) else {
        return (0, 0);
    };
    let acts = crate::node::background(inner, row, &Default::default());
    let running = acts.iter().filter(|a| a["status"] == "running");
    let (tasks, rest): (Vec<_>, Vec<_>) = running.partition(|a| a["kind"] == "task");
    (tasks.len(), rest.len())
}

/// Ask this node to update: drain, then go. `when` is "quiet" or "now".
pub fn request(inner: &Arc<NodeInner>, when: &str, by: &str) -> Result<NodeState> {
    let s = &inner.servicing;
    let when = match when {
        "now" => "now",
        _ => "quiet",
    };
    let target = s.newer().map(|r| r.version).ok_or_else(|| {
        anyhow!(
            "no newer release known (running {}; latest seen {})",
            s.current,
            s.available
                .lock()
                .unwrap()
                .as_ref()
                .map(|r| r.version.clone())
                .unwrap_or_else(|| "none — check first".into())
        )
    })?;
    if s.exe.is_none() {
        return Err(anyhow!(
            "this daemon has no known executable path to update"
        ));
    }
    let st = s.state.lock().unwrap();
    match &*st {
        NodeState::Updating { .. } => return Err(anyhow!("an update is already running")),
        NodeState::Evacuating { to, .. } => {
            return Err(anyhow!("the node is evacuating to {to}; cancel that first"))
        }
        NodeState::Draining { .. } if when != "now" => {
            // Already draining; a second "quiet" request is a no-op.
            return Ok(st.clone());
        }
        _ => {}
    }
    drop(st);
    Ok(drain_to(inner, &target, when, by))
}

/// Drain toward one version, whatever this node drained for before. The
/// caller has looked at the state.
pub fn drain_to(inner: &Arc<NodeInner>, target: &str, when: &str, by: &str) -> NodeState {
    let s = &inner.servicing;
    let snapshot = NodeState::Draining {
        since: now_epoch(),
        by: by.to_owned(),
        when: when.to_owned(),
        waiting_on: Vec::new(),
        overdue: false,
        target: target.to_owned(),
    };
    *s.state.lock().unwrap() = snapshot.clone();
    let _ = inner.store.record_event(
        NODE_AGENT,
        "update_requested",
        json!({ "to": target, "when": when, "by": by, "caller": crate::caller::by(inner) }),
    );
    s.wake.notify_one();
    snapshot
}

pub fn cancel(inner: &Arc<NodeInner>, by: &str) -> Result<bool> {
    let s = &inner.servicing;
    let mut st = s.state.lock().unwrap();
    match &*st {
        NodeState::Draining { by: whose, .. }
            if whose == ORG && by != ORG && by != "system" =>
        {
            Err(anyhow!(
                "your organization decides when {} updates, by the terms you accepted; aspen terms shows them",
                inner.node_name()
            ))
        }
        NodeState::Draining { target, .. } => {
            let target = target.clone();
            *st = NodeState::Ready;
            drop(st);
            let _ = inner.store.record_event(
                NODE_AGENT,
                "update_cancelled",
                json!({ "to": target, "by": by, "caller": crate::caller::by(inner) }),
            );
            Ok(true)
        }
        NodeState::Updating { .. } => Err(anyhow!(
            "the updater is already running; too late to cancel"
        )),
        NodeState::Evacuating { to, done, .. } => {
            let (to, n) = (to.clone(), done.len());
            *st = NodeState::Ready;
            drop(st);
            let _ = inner.store.record_event(
                NODE_AGENT,
                "evacuate_cancelled",
                json!({ "to": to, "moved": n, "by": by, "caller": crate::caller::by(inner) }),
            );
            Ok(true)
        }
        NodeState::Ready => Ok(false),
    }
}

/// Evacuate: move every live session here to `to`, one at a time, then
/// return to ready. Busy sessions wait for their turn boundary; a session
/// that fails to move is skipped and named. Spawns are refused meanwhile.
pub fn evacuate(inner: &Arc<NodeInner>, to: &str, by: &str) -> Result<NodeState> {
    let s = &inner.servicing;
    let mesh = inner
        .mesh()
        .ok_or_else(|| anyhow!("this node is not in a mesh"))?;
    if to == mesh.identity.node {
        return Err(anyhow!("cannot evacuate a node to itself"));
    }
    if !mesh.link_up(to) {
        return Err(anyhow!("no live link to node {to:?}"));
    }
    {
        let mut st = s.state.lock().unwrap();
        match &*st {
            NodeState::Ready => {}
            other => return Err(anyhow!("node is {}; cancel that first", other.name())),
        }
        let pending: Vec<String> = inner.sessions.lock().unwrap().keys().cloned().collect();
        *st = NodeState::Evacuating {
            since: now_epoch(),
            by: by.to_owned(),
            to: to.to_owned(),
            done: Vec::new(),
            skipped: Vec::new(),
            pending,
        };
    }
    let _ = inner.store.record_event(
        NODE_AGENT,
        "evacuate_requested",
        json!({ "to": to, "by": by, "caller": crate::caller::by(inner) }),
    );
    let inner2 = inner.clone();
    let to2 = to.to_owned();
    tokio::spawn(async move { run_evacuation(inner2, to2).await });
    Ok(s.state())
}

async fn run_evacuation(inner: Arc<NodeInner>, to: String) {
    let s = &inner.servicing;
    let started = now_epoch();
    let me = inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_default();
    loop {
        // Still evacuating? (cancel puts us back to ready)
        let (done, skipped) = match s.state() {
            NodeState::Evacuating { done, skipped, .. } => (done, skipped),
            _ => return,
        };
        if now_epoch() - started > 3600.0 {
            let _ = inner.store.record_event(
                NODE_AGENT,
                "evacuate_timeout",
                json!({ "to": to, "moved": done.len() }),
            );
            *s.state.lock().unwrap() = NodeState::Ready;
            return;
        }
        let candidates: Vec<(String, bool)> = {
            let sessions = inner.sessions.lock().unwrap();
            sessions
                .values()
                .filter(|m| !done.contains(&m.name) && !skipped.iter().any(|(a, _)| a == &m.name))
                .map(|m| {
                    (
                        m.name.clone(),
                        matches!(m.turn_state(), crate::node::TurnState::Idle),
                    )
                })
                .collect()
        };
        {
            let mut st = s.state.lock().unwrap();
            if let NodeState::Evacuating { pending, .. } = &mut *st {
                *pending = candidates.iter().map(|(n, _)| n.clone()).collect();
            }
        }
        if candidates.is_empty() {
            let _ = inner.store.record_event(
                NODE_AGENT,
                "evacuated",
                json!({ "to": to, "moved": done, "skipped": skipped }),
            );
            let mut st = s.state.lock().unwrap();
            if matches!(*st, NodeState::Evacuating { .. }) {
                *st = NodeState::Ready;
            }
            return;
        }
        let next = candidates
            .iter()
            .find(|(_, idle)| *idle)
            .map(|(n, _)| n.clone());
        let Some(name) = next else {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            continue;
        };
        let Some(mesh) = inner.mesh() else { return };
        let result = mesh
            .api_call(
                &to,
                "session_pull",
                &name,
                json!({ "from": me, "mode": "move" }),
                std::time::Duration::from_secs(600),
            )
            .await;
        let outcome: Result<(), String> = match result {
            Ok(v) if v.get("error").is_none() => Ok(()),
            Ok(v) => Err(v["error"].to_string()),
            Err(e) => Err(e.to_string()),
        };
        {
            let mut st = s.state.lock().unwrap();
            if let NodeState::Evacuating { done, skipped, .. } = &mut *st {
                match outcome {
                    Ok(()) => done.push(name.clone()),
                    Err(e) => skipped.push((name.clone(), e)),
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

/// Check the release channel now (blocking network; run on a blocking
/// thread). Records the result, announces a newer version once (event +
/// hint to peers), and returns what it found.
pub fn check(inner: &Arc<NodeInner>) -> Result<ReleaseInfo> {
    let s = &inner.servicing;
    let ch = release::channel();
    let res = release::fetch(&ch, None);
    let mut lc = s.last_check.lock().unwrap();
    match &res {
        Ok(r) => {
            *lc = Some(CheckResult {
                at: now_epoch(),
                ok: true,
                error: None,
            });
            drop(lc);
            *s.available.lock().unwrap() = Some(r.clone());
            if release::is_newer(&r.version, &s.current)
                && s.announced.lock().unwrap().insert(r.version.clone())
                && !already_announced(inner, &r.version)
            {
                let _ = inner.store.record_event(
                    NODE_AGENT,
                    "update_available",
                    json!({ "version": r.version, "tag": r.tag, "current": s.current }),
                );
                hint_peers(inner, r);
            }
        }
        Err(e) => {
            *lc = Some(CheckResult {
                at: now_epoch(),
                ok: false,
                error: Some(format!("{e:#}")),
            });
        }
    }
    res
}

/// Was `update_available` for this version already recorded by an earlier
/// daemon process (the in-memory set only covers this one)?
fn already_announced(inner: &Arc<NodeInner>, version: &str) -> bool {
    let now = now_epoch();
    inner
        .store
        .events(now - 30.0 * 86400.0, now, Some(NODE_AGENT), 500)
        .unwrap_or_default()
        .iter()
        .any(|e| e.kind == "update_available" && e.detail["version"].as_str() == Some(version))
}

/// Tell linked peers a release exists. A hint, never authority: the peer
/// checks the channel itself.
fn hint_peers(inner: &Arc<NodeInner>, r: &ReleaseInfo) {
    let Some(mesh) = inner.mesh() else { return };
    let payload = json!({ "t": "update_hint", "version": r.version, "tag": r.tag });
    let peers: Vec<String> = mesh.links.lock().unwrap().keys().cloned().collect();
    for p in peers {
        let _ = mesh.send_to(&p, &payload);
    }
}

/// A peer said a release exists. Worth a look if it claims something newer
/// and we haven't checked in the last minute.
pub fn on_hint(inner: &Arc<NodeInner>, version: &str) {
    let s = &inner.servicing;
    if !release::is_newer(version, &s.current) {
        return;
    }
    tracing::info!(
        version,
        "update hint from a peer; checking the release channel"
    );
    let recent = s
        .last_check
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|c| now_epoch() - c.at < HINT_MIN_GAP_SECS);
    if !recent {
        s.check_now.notify_one();
    }
}

/// Policy: if auto, a newer release is known, it isn't snoozed, and it has
/// soaked, request a quiet drain. Idempotent.
fn evaluate_policy(inner: &Arc<NodeInner>) {
    let s = &inner.servicing;
    if !matches!(s.state(), NodeState::Ready) {
        return;
    }
    let policy = inner
        .data_dir
        .as_deref()
        .map(crate::settings::load)
        .unwrap_or_default()
        .update;
    if !policy.auto() {
        return;
    }
    let Some(r) = s.newer() else { return };
    if policy.skip.as_deref() == Some(r.version.as_str()) || !soaked(&r, &policy) {
        return;
    }
    let _ = request(inner, "quiet", "policy");
}

/// One drain tick: refresh what we're waiting on; launch when clear.
fn drain_tick(inner: &Arc<NodeInner>) {
    let s = &inner.servicing;
    consume_outcome(inner);
    // An updater that died before stopping us: back to ready, with its
    // reason (it writes the outcome file on failure).
    {
        let mut child = s.updater.lock().unwrap();
        if let Some(c) = child.as_mut() {
            if let Ok(Some(status)) = c.try_wait() {
                *child = None;
                drop(child);
                let mut st = s.state.lock().unwrap();
                if let NodeState::Updating { target, by, since } = &*st {
                    let o = Outcome {
                        from: s.current.clone(),
                        to: target.clone(),
                        ok: false,
                        rolled_back: false,
                        error: Some(format!("the updater ended early ({status})")),
                        trigger: by.clone(),
                        started_at: *since,
                        finished_at: now_epoch(),
                        recorded: false,
                    };
                    *st = NodeState::Ready;
                    drop(st);
                    if let Some(d) = inner.data_dir.as_deref() {
                        failed_unless_told(d, o);
                    }
                    consume_outcome(inner);
                }
            }
        }
    }
    let st = s.state();
    let NodeState::Draining {
        since,
        by,
        when,
        target,
        ..
    } = st
    else {
        evaluate_policy(inner);
        return;
    };
    let policy = inner
        .data_dir
        .as_deref()
        .map(crate::settings::load)
        .unwrap_or_default()
        .update;
    let force = when == "now";
    let past = now_epoch() - since >= crate::fleet_notice::URGENT_WAIT_SECS;
    let mut waiting = if when == "urgent" && past {
        runtime_gate(inner)
    } else {
        quiet_gate(inner, force)
    };
    if !force && by == "policy" && !policy.in_window_now() {
        waiting.push(format!(
            "outside update window {}",
            policy.window.as_deref().unwrap_or("")
        ));
    }
    if waiting.is_empty() {
        inner
            .measure
            .since(&crate::measure::UPDATE_WAITED, &[], since);
        launch_updater(inner, &by, &target);
        return;
    }
    let overdue = now_epoch() - since > OVERDUE_SECS;
    let mut cur = s.state.lock().unwrap();
    if let NodeState::Draining {
        waiting_on,
        overdue: o,
        ..
    } = &mut *cur
    {
        *waiting_on = waiting;
        *o = overdue;
    }
}

/// Auto-start as the node sees it (PROPOSALS-2026-09-C.md §3): the marker
/// `aspen autostart enable` leaves in the data dir, and whether the running
/// daemon was started by the supervisor (its own daemon.json says so).
/// Cheap — files only — so the fleet views can carry it; the CLI's
/// `autostart status` asks the platform.
pub fn autostart_json(inner: &Arc<NodeInner>) -> Value {
    let Some(dd) = inner.data_dir.as_deref() else {
        return json!({ "supported": false, "enabled": false, "supervised": false });
    };
    let marker: Option<Value> = std::fs::read_to_string(dd.join("autostart.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    let supervisor = std::fs::read_to_string(dd.join("daemon.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| {
            v.get("supervisor")
                .and_then(|x| x.as_str())
                .map(str::to_owned)
        });
    let supported = marker.is_some()
        || cfg!(windows)
        || cfg!(target_os = "macos")
        || (cfg!(target_os = "linux") && std::path::Path::new("/run/systemd/system").exists());
    let kind = marker
        .as_ref()
        .and_then(|m| m.get("kind").and_then(|k| k.as_str()).map(str::to_owned))
        .or_else(|| {
            if cfg!(windows) {
                Some("schtasks".into())
            } else if cfg!(target_os = "macos") {
                Some("launchd".into())
            } else if supported {
                Some("systemd".into())
            } else {
                None
            }
        });
    json!({
        "supported": supported,
        "kind": kind,
        "enabled": marker.is_some(),
        "unit": marker.as_ref().and_then(|m| m.get("unit").cloned()),
        "path": marker.as_ref().and_then(|m| m.get("path").cloned()),
        "supervised": supervisor.is_some(),
        "supervisor": supervisor,
    })
}

/// This binary's CLI against `data_dir`, set up to outlive the daemon: a
/// new session (process group on Windows, no window), output to
/// aspen.log. Shared by launch_cli and the updater, which carried two
/// copies of it (the 2026-10 quality pass).
fn detached_cli(
    exe: &std::path::Path,
    data_dir: &std::path::Path,
    args: &[&str],
) -> std::process::Command {
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("aspen.log"));
    let mut cmd = std::process::Command::new(exe); // quiet: CREATE_NO_WINDOW below
    cmd.arg("--data-dir")
        .arg(data_dir)
        .args(args)
        .env_remove("ASPEN_DETACHED")
        .stdin(std::process::Stdio::null());
    match log {
        Ok(f) => {
            if let Ok(e) = f.try_clone() {
                cmd.stdout(f).stderr(e);
            }
        }
        Err(_) => {
            cmd.stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
        cmd.creation_flags(0x0000_0008 | 0x0000_0200 | 0x0800_0000);
    }
    cmd
}

/// Run this binary's CLI against this node's data dir, detached from the
/// daemon (a new session, output to aspen.log) — for operations that stop
/// and start the daemon itself, which cannot run inside it.
pub fn launch_cli(inner: &Arc<NodeInner>, args: &[&str]) -> anyhow::Result<u32> {
    let s = &inner.servicing;
    let (Some(exe), Some(data_dir)) = (s.exe.clone(), inner.data_dir.clone()) else {
        anyhow::bail!("this node does not know its own binary or data dir");
    };
    let mut cmd = detached_cli(&exe, &data_dir, args);
    let child = cmd.spawn()?;
    let _ = inner
        .store
        .record_event(NODE_AGENT, "cli_launched", json!({ "args": args }));
    Ok(child.id())
}

/// Spawn `aspen update --restart --unattended` detached, output to
/// aspen.log, and move to `updating`. The child stops this daemon.
fn launch_updater(inner: &Arc<NodeInner>, by: &str, target: &str) {
    let s = &inner.servicing;
    let (Some(exe), Some(data_dir)) = (s.exe.clone(), inner.data_dir.clone()) else {
        let _ = cancel(inner, "system");
        return;
    };
    let version = format!("v{target}");
    let mut cmd = detached_cli(
        &exe,
        &data_dir,
        &[
            "update",
            "--restart",
            "--unattended",
            "--trigger",
            by,
            "--version",
            &version,
        ],
    );
    match cmd.spawn() {
        Ok(child) => {
            if by == ORG {
                crate::fleet_notice::launched(inner);
            }
            *s.updater.lock().unwrap() = Some(child);
            *s.state.lock().unwrap() = NodeState::Updating {
                since: now_epoch(),
                by: by.to_owned(),
                target: target.to_owned(),
            };
            let _ = inner.store.record_event(
                NODE_AGENT,
                "update_started",
                json!({ "to": target, "by": by, "from": s.current }),
            );
            tracing::info!(
                target,
                by,
                "update: updater launched; this daemon will be stopped"
            );
        }
        Err(e) => {
            *s.state.lock().unwrap() = NodeState::Ready;
            let _ = inner.store.record_event(
                NODE_AGENT,
                "update_failed",
                json!({ "to": target, "error": format!("could not launch updater: {e}") }),
            );
        }
    }
}

/// Pick up `update-outcome.json` if the updater has written one we haven't
/// recorded. Idempotent; called at start and from the drain ticker — the
/// updater writes the file *after* it health-checks the new daemon, i.e.
/// after that daemon has already started.
pub fn consume_outcome(inner: &Arc<NodeInner>) {
    let Some(dir) = inner.data_dir.as_deref() else {
        return;
    };
    let Some(mut o) = read_outcome(dir) else {
        return;
    };
    if !o.recorded {
        let kind = if o.rolled_back {
            "update_rolled_back"
        } else if o.ok {
            "update_applied"
        } else {
            "update_failed"
        };
        let how = if o.rolled_back {
            "rolled_back"
        } else if o.ok {
            "updated"
        } else {
            "failed"
        };
        inner
            .measure
            .count(&crate::measure::UPDATE_ENDED, &["aspen", how]);
        let _ = inner.store.record_event(
            NODE_AGENT,
            kind,
            json!({
                "from": o.from, "to": o.to, "trigger": o.trigger,
                "error": o.error, "now_running": inner.servicing.current,
            }),
        );
        if o.trigger == ORG {
            tell_of_org_update(inner, &o);
        }
        o.recorded = true;
        let _ = write_outcome(dir, &o);
    }
    let mut cur = inner.servicing.last_outcome.lock().unwrap();
    let changed = cur.as_ref().is_none_or(|c| c.finished_at != o.finished_at);
    if changed {
        *cur = Some(o);
    }
}

/// Tell the owner what an organization's update did, and why it ran.
fn tell_of_org_update(inner: &Arc<NodeInner>, o: &Outcome) {
    let node = inner.node_name();
    let why = crate::fleet_notice::last_try(inner, "aspen").unwrap_or_default();
    let org = match why.org_name.as_str() {
        "" => "Your organization",
        n => n,
    };
    let title = if o.rolled_back {
        format!(
            "{org} asked for Aspen {} on {node}; it didn't start, so {node} is back on {}",
            o.to, o.from
        )
    } else if o.ok {
        format!("{org} updated Aspen on {node} from {} to {}", o.from, o.to)
    } else {
        format!("{org}'s update of Aspen on {node} to {} failed", o.to)
    };
    let note = (!why.note.is_empty()).then(|| format!("Their note: {}", why.note));
    let body = o.error.clone().filter(|_| !o.ok).or(note);
    crate::notify::raise(
        inner,
        "",
        "org_update",
        &title,
        body.as_deref(),
        Some("/mesh?view=machines"),
    );
}

/// At daemon start: report what the previous updater did (once).
pub fn on_start(inner: &Arc<NodeInner>) {
    consume_outcome(inner);
}

/// The two loops: periodic/hinted release checks, and the drain ticker.
pub fn spawn_loops(inner: Arc<NodeInner>) {
    let checker = inner.clone();
    tokio::spawn(async move {
        // A beat after start so the listener is up before we talk out.
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        loop {
            let policy = checker
                .data_dir
                .as_deref()
                .map(crate::settings::load)
                .unwrap_or_default()
                .update;
            if policy.checks() {
                let c = checker.clone();
                let _ = tokio::task::spawn_blocking(move || check(&c)).await;
                evaluate_policy(&checker);
            }
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(check_interval_secs())) => {}
                _ = checker.servicing.check_now.notified() => {}
            }
        }
    });
    let drainer = inner.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(10)) => {}
                _ = drainer.servicing.wake.notified() => {}
            }
            crate::fleet_notice::tick(&drainer).await;
            drain_tick(&drainer);
        }
    });
}

/// Force a check from an API call; returns the result.
pub async fn check_async(inner: Arc<NodeInner>) -> Result<ReleaseInfo> {
    let i = inner.clone();
    let r = tokio::task::spawn_blocking(move || check(&i))
        .await
        .map_err(|e| anyhow!("{e}"))??;
    evaluate_policy(&inner);
    Ok(r)
}

/// The daemon log grows past this, and the node trims it.
pub const LOG_MAX: u64 = 64 * 1024 * 1024;
/// What a trim keeps of it, in aspen.log.1.
pub const LOG_KEEP: u64 = 16 * 1024 * 1024;

/// The last `max` bytes of a file, starting at a line.
fn read_tail(path: &Path, max: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let from = len.saturating_sub(max);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::with_capacity((len - from) as usize);
    f.take(max).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    Some(match (from > 0, text.find('\n')) {
        (true, Some(i)) => text[i + 1..].to_string(),
        _ => text,
    })
}

/// Keep aspen.log a ring of sorts: past LOG_MAX, its newest LOG_KEEP
/// bytes go to aspen.log.1 (replacing the last one) and it starts empty.
/// Every writer opens it to append, so they carry on at the new end.
/// Returns the bytes freed.
pub fn trim_log(data_dir: &Path) -> u64 {
    let log = data_dir.join("aspen.log");
    let Ok(len) = std::fs::metadata(&log).map(|m| m.len()) else {
        return 0;
    };
    if len <= LOG_MAX {
        return 0;
    }
    let Some(tail) = read_tail(&log, LOG_KEEP) else {
        return 0;
    };
    if std::fs::write(data_dir.join("aspen.log.1"), tail.as_bytes()).is_err() {
        return 0;
    }
    match std::fs::OpenOptions::new()
        .write(true)
        .open(&log)
        .and_then(|f| f.set_len(0))
    {
        Ok(()) => len,
        Err(_) => 0,
    }
}

/// Trim the log at start and every ten minutes.
pub fn spawn_log_trim(inner: Arc<NodeInner>) {
    let Some(dir) = inner.data_dir.clone() else {
        return;
    };
    tokio::spawn(async move {
        loop {
            let d = dir.clone();
            if let Ok(freed) = tokio::task::spawn_blocking(move || trim_log(&d)).await {
                if freed > 0 {
                    tracing::info!(
                        mb = freed / (1024 * 1024),
                        "trimmed aspen.log; its newest lines are in aspen.log.1"
                    );
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(600)).await;
        }
    });
}

/// Tail this node's daemon log. Reads only the end of the file (it once
/// read all of it, which a runaway log made gigabytes), and the previous
/// log too when a trim just emptied this one.
pub fn tail_log(data_dir: &Path, lines: usize) -> Vec<String> {
    let lines = lines.clamp(1, 2000);
    let budget = (lines as u64) * 2048;
    let mut text = read_tail(&data_dir.join("aspen.log"), budget).unwrap_or_default();
    if text.lines().count() < lines {
        if let Some(prev) = read_tail(&data_dir.join("aspen.log.1"), budget) {
            text = prev + &text;
        }
    }
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    all[start..]
        .iter()
        .map(|s| redact_tokens(&strip_ansi(s)))
        .collect()
}

/// `token=<value>` shown as `token=…`: logs written before v0.49.5
/// printed the console URL with the node token, and these lines are
/// served to peers (the 2026-10 quality pass).
pub(crate) fn redact_tokens(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("token=") {
        out.push_str(&rest[..i + 6]);
        let after = &rest[i + 6..];
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(after.len());
        if end > 0 {
            out.push('…');
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// Logs written before color was turned off for detached daemons carry
/// escape codes; the console wants plain text.
pub(crate) fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

// ------------------------------------------------------------- fleet rollout

/// Rolling update of every linked peer, then this node. Serial, health
/// gated: a peer that doesn't come back on the target stops the rollout.
pub fn start_rollout(inner: &Arc<NodeInner>, when: &str) -> Result<Rollout> {
    let s = &inner.servicing;
    let target = s
        .newer()
        .map(|r| r.version)
        .ok_or_else(|| anyhow!("no newer release known — check first"))?;
    {
        let cur = s.rollout.lock().unwrap();
        if cur.as_ref().is_some_and(|r| !r.finished) {
            return Err(anyhow!("a rollout is already in progress"));
        }
    }
    let mesh = inner.mesh();
    let me = mesh
        .as_ref()
        .map(|m| m.identity.node.clone())
        .unwrap_or_else(|| "this node".into());
    let mut order: Vec<String> = mesh
        .as_ref()
        .map(|m| {
            // Nodes only: an attached console is a link too, and the
            // rollout stalled waiting for it to update (the 2026-10
            // quality pass).
            let mut v: Vec<String> = m
                .links
                .lock()
                .unwrap()
                .keys()
                .filter(|k| !k.starts_with("console-"))
                .cloned()
                .collect();
            v.sort();
            v
        })
        .unwrap_or_default();
    order.push(me.clone());
    let when = if when == "now" { "now" } else { "quiet" }.to_owned();
    let r = Rollout {
        target: target.clone(),
        when: when.clone(),
        order: order.clone(),
        started_at: now_epoch(),
        ..Default::default()
    };
    *s.rollout.lock().unwrap() = Some(r.clone());
    s.rollout_cancel.store(false, Ordering::SeqCst);
    let _ = inner.store.record_event(
        NODE_AGENT,
        "rollout_started",
        json!({ "to": target, "when": when, "order": order }),
    );
    let inner = inner.clone();
    tokio::spawn(async move { run_rollout(inner, order, me, target, when).await });
    Ok(r)
}

pub fn stop_rollout(inner: &Arc<NodeInner>) -> bool {
    let s = &inner.servicing;
    let active = s
        .rollout
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|r| !r.finished);
    if active {
        s.rollout_cancel.store(true, Ordering::SeqCst);
    }
    active
}

fn rollout_update(inner: &Arc<NodeInner>, f: impl FnOnce(&mut Rollout)) {
    if let Some(r) = inner.servicing.rollout.lock().unwrap().as_mut() {
        f(r);
    }
}

async fn run_rollout(
    inner: Arc<NodeInner>,
    order: Vec<String>,
    me: String,
    target: String,
    when: String,
) {
    const COMEBACK_SECS: f64 = 10.0 * 60.0;
    let finish = |inner: &Arc<NodeInner>, stopped: bool, failed: Option<(String, String)>| {
        rollout_update(inner, |r| {
            r.finished = true;
            r.stopped = stopped;
            r.failed = failed.clone();
            r.current = None;
            r.finished_at = Some(now_epoch());
        });
        let _ = inner.store.record_event(
            NODE_AGENT,
            "rollout_finished",
            json!({ "to": target, "stopped": stopped, "failed": failed }),
        );
    };
    for node in order {
        if inner.servicing.rollout_cancel.load(Ordering::SeqCst) {
            finish(&inner, true, None);
            return;
        }
        rollout_update(&inner, |r| r.current = Some(node.clone()));
        if node == me {
            // Last: ourselves. Request and return — the updater stops us,
            // so the rollout stays "▶ me" (draining, with what it waits
            // on) until then; it was wrongly marked done here before,
            // which read as "the fleet updated but not this node" while
            // this node sat draining.
            if let Err(e) = request(&inner, &when, "rollout") {
                finish(&inner, false, Some((node, e.to_string())));
            }
            return;
        }
        let Some(mesh) = inner.mesh() else {
            finish(&inner, false, Some((node, "not in a mesh".into())));
            return;
        };
        // Already there? Skip.
        let peer_version = |m: &crate::federation::MeshState| {
            m.health
                .lock()
                .unwrap()
                .get(&node)
                .and_then(|h| h.version.clone())
        };
        if peer_version(&mesh).as_deref() == Some(target.as_str()) {
            rollout_update(&inner, |r| r.done.push(node.clone()));
            continue;
        }
        let res = mesh
            .api_call(
                &node,
                "node_update",
                "",
                json!({ "when": when, "by": format!("rollout:{me}") }),
                std::time::Duration::from_secs(30),
            )
            .await;
        if let Err(e) = res {
            finish(
                &inner,
                false,
                Some((node, format!("update request failed: {e}"))),
            );
            return;
        }
        // Wait: while the peer drains (no timeout — the operator can stop
        // the rollout), then up to COMEBACK_SECS for it to report the
        // target version.
        let mut left_draining_at: Option<f64> = None;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            if inner.servicing.rollout_cancel.load(Ordering::SeqCst) {
                finish(&inner, true, None);
                return;
            }
            let Some(mesh) = inner.mesh() else { break };
            let (state, version) = {
                let h = mesh.health.lock().unwrap();
                let e = h.get(&node);
                (
                    e.and_then(|h| h.service_state.clone()),
                    e.and_then(|h| h.version.clone()),
                )
            };
            if version.as_deref() == Some(target.as_str()) && mesh.link_up(&node) {
                break;
            }
            let draining = mesh.link_up(&node) && state.as_deref() == Some("draining");
            if draining {
                left_draining_at = None;
                continue;
            }
            let t = *left_draining_at.get_or_insert_with(now_epoch);
            if now_epoch() - t > COMEBACK_SECS {
                finish(
                    &inner,
                    false,
                    Some((
                        node,
                        format!(
                            "did not come back on {target} within {} min (last seen v{})",
                            COMEBACK_SECS as u64 / 60,
                            version.unwrap_or_else(|| "?".into())
                        ),
                    )),
                );
                return;
            }
        }
        rollout_update(&inner, |r| r.done.push(node.clone()));
    }
    finish(&inner, false, None);
}

#[cfg(test)]
mod redact_tests {
    #[test]
    fn a_long_log_is_trimmed_and_still_tails() {
        use super::{tail_log, trim_log, LOG_KEEP, LOG_MAX};
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("aspen.log");
        // Under the limit: left alone.
        std::fs::write(&log, "one\ntwo\n").unwrap();
        assert_eq!(trim_log(tmp.path()), 0);
        assert_eq!(tail_log(tmp.path(), 1), vec!["two".to_string()]);
        // Over it: emptied, its newest lines kept in aspen.log.1.
        let line = "x".repeat(1023) + "\n";
        let f = std::fs::File::create(&log).unwrap();
        f.set_len(LOG_MAX).unwrap();
        drop(f);
        let mut tail = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        use std::io::Write;
        for _ in 0..4 {
            tail.write_all(line.as_bytes()).unwrap();
        }
        writeln!(tail, "newest").unwrap();
        assert!(trim_log(tmp.path()) > LOG_MAX);
        assert_eq!(std::fs::metadata(&log).unwrap().len(), 0);
        assert!(
            std::fs::metadata(tmp.path().join("aspen.log.1"))
                .unwrap()
                .len()
                <= LOG_KEEP
        );
        // The writer carries on at the new end.
        writeln!(tail, "after").unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "after\n");
        assert_eq!(
            tail_log(tmp.path(), 2),
            vec!["newest".to_string(), "after".to_string()]
        );
    }

    #[test]
    fn tokens_in_log_lines_are_hidden() {
        assert_eq!(
            super::redact_tokens(
                "[aspen] node up: http://0.0.0.0:7420/?token=abcDEF123_x-y and more"
            ),
            "[aspen] node up: http://0.0.0.0:7420/?token=… and more"
        );
        assert_eq!(super::redact_tokens("no secrets here"), "no secrets here");
    }

    #[test]
    fn a_failure_never_leaves_an_older_outcome_in_its_place() {
        let d = tempfile::tempdir().unwrap();
        let o = |to: &str, ok, started_at, finished_at| super::Outcome {
            from: "0.77.0".into(),
            to: to.into(),
            ok,
            rolled_back: false,
            error: None,
            trigger: "operator".into(),
            started_at,
            finished_at,
            recorded: false,
        };
        let kept = || super::read_outcome(d.path()).unwrap().to;
        super::failed_unless_told(d.path(), o("0.77.1", false, 10.0, 11.0));
        assert_eq!(kept(), "0.77.1");
        // A later try that ended without a word.
        super::failed_unless_told(d.path(), o("0.77.2", false, 20.0, 21.0));
        assert_eq!(kept(), "0.77.2");
        // The updater said how this one ended.
        super::write_outcome(d.path(), &o("0.77.3", true, 30.0, 32.0)).unwrap();
        super::failed_unless_told(d.path(), o("0.77.4", false, 30.0, 33.0));
        assert_eq!(kept(), "0.77.3");
    }
}
