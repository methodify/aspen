//! Runtime versions, and updating them from the console
//! (PROPOSALS-2026-12-M).
//!
//! A machine has more than one version of a runtime: the one installed,
//! and the ones its running agents started with. This module reads the
//! first with the runtime's own `--version`, remembers the second for each
//! agent, and sends both to peers with the roster.
//!
//! An update runs the runtime's own update command, with fixed arguments
//! and no shell. How it ended is judged by reading the version again, not
//! by the exit code, and the run is on disk, so a restart can't lose it.
//! Running agents keep their version until they start again; "start idle
//! agents again" does that for the ones with nothing going on.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Result};
use aspen_core::Harness;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;

use crate::node::{ManagedSession, Node, NodeInner, TurnState};
use crate::store::now_epoch;

/// How often a node reads its versions again.
const CHECK_SECS: u64 = 60 * 60;
/// How often it asks npm and agy's release server for the newest.
const NEWEST_SECS: f64 = 24.0 * 3600.0;
/// An update still running after this is stopped.
const UPDATE_SECS: u64 = 10 * 60;
/// How long `--version` may take.
const READ_SECS: u64 = 60;
/// Agents starting together share one reading.
const SHARE_SECS: f64 = 60.0;
/// The last lines of an update's output that are kept, and their length.
const KEEP_LINES: usize = 12;
const LINE_CHARS: usize = 300;

/// The event a finished update leaves, and the kind of its notice.
pub const EVENT: &str = "runtime_update";

const RUNS_FILE: &str = "runtime-updates.json";
const AGENTS_FILE: &str = "runtime-agents.json";

const ALL: [Harness; 3] = [Harness::Claude, Harness::Codex, Harness::Agy];

pub fn name_of(harness: &str) -> &'static str {
    match harness {
        "codex" => "Codex",
        "agy" => "agy",
        _ => "Claude",
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    /// The version changed.
    Updated,
    /// The command succeeded and the version is the same.
    AlreadyNewest,
    Failed,
    TimedOut,
    /// The node stopped in the middle.
    Interrupted,
}

impl RunState {
    /// An ending a person should look at.
    pub fn bad(self) -> bool {
        matches!(
            self,
            RunState::Failed | RunState::TimedOut | RunState::Interrupted
        )
    }
}

/// One update of one runtime on one node.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Run {
    pub id: String,
    pub harness: String,
    pub state: RunState,
    pub from: Option<String>,
    /// The version read after the command ended.
    #[serde(default)]
    pub to: Option<String>,
    /// The last lines the command printed.
    #[serde(default)]
    pub output: Vec<String>,
    pub started_at: f64,
    #[serde(default)]
    pub finished_at: Option<f64>,
    pub by: String,
    /// Someone dismissed a bad ending from Needs you.
    #[serde(default)]
    pub seen: bool,
}

/// How many running agents started with a version. `None`: not known.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Running {
    pub version: Option<String>,
    pub agents: usize,
}

/// "Start idle agents again", as it goes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Again {
    pub started_at: f64,
    #[serde(default)]
    pub finished_at: Option<f64>,
    /// Agents started again.
    pub done: Vec<String>,
    /// Agents left as they were, and why.
    pub left: Vec<Left>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Left {
    pub agent: String,
    pub why: String,
}

/// One runtime on one node, as the roster carries it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RuntimeStatus {
    pub harness: String,
    pub installed: bool,
    /// The installed version. `None` with `installed`: it doesn't answer.
    pub version: Option<String>,
    /// It was installed after the node started, which looks for runtimes
    /// only then.
    #[serde(default)]
    pub needs_restart: bool,
    /// It comes with the container's image: an update would be gone at the
    /// next start.
    #[serde(default)]
    pub from_image: bool,
    pub checked_at: f64,
    #[serde(default)]
    pub running: Vec<Running>,
    /// The update running, or the last one.
    #[serde(default)]
    pub run: Option<Run>,
    #[serde(default)]
    pub again: Option<Again>,
}

#[derive(Debug, Clone, Default)]
struct Reading {
    installed: bool,
    version: Option<String>,
    needs_restart: bool,
    at: f64,
}

/// The version an agent's process started with.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Started {
    pid: u32,
    version: String,
}

/// The newest version a runtime's publisher has.
#[derive(Debug, Clone, Serialize)]
pub struct Newest {
    pub version: String,
    pub at: f64,
}

/// "Update all", one machine at a time. It lives on the node that runs it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct UpdateAll {
    pub harness: String,
    pub order: Vec<String>,
    pub done: Vec<String>,
    pub current: Option<String>,
    /// The machine it stopped at, and why.
    pub failed: Option<(String, String)>,
    pub stopped: bool,
    pub started_at: f64,
    pub finished_at: Option<f64>,
}

#[derive(Default)]
pub struct RuntimeBook {
    readings: Mutex<HashMap<Harness, Reading>>,
    /// One reading of a runtime at a time.
    reading: tokio::sync::Mutex<()>,
    agents: Mutex<HashMap<String, Started>>,
    runs: Mutex<HashMap<String, Run>>,
    again: Mutex<HashMap<String, Again>>,
    peers: Mutex<HashMap<String, Vec<RuntimeStatus>>>,
    newest: Mutex<HashMap<String, Newest>>,
    /// Why published versions couldn't be read, the last time.
    newest_error: Mutex<Option<String>>,
    asked_at: Mutex<f64>,
    all: Mutex<Option<UpdateAll>>,
    all_stop: AtomicBool,
}

impl RuntimeBook {
    pub fn record(&self, peer: &str, list: Vec<RuntimeStatus>) {
        self.peers.lock().unwrap().insert(peer.to_owned(), list);
    }
    fn set_run(&self, inner: &NodeInner, run: Run) {
        let mut runs = self.runs.lock().unwrap();
        runs.insert(run.harness.clone(), run);
        save(inner, RUNS_FILE, &*runs);
    }
}

/// A file in the data folder, replaced whole: a crash leaves the old one.
fn save<T: Serialize>(inner: &NodeInner, file: &str, v: &T) {
    let Some(d) = inner.data_dir.as_deref() else {
        return;
    };
    let ok = serde_json::to_vec_pretty(v)
        .map_err(std::io::Error::other)
        .and_then(|t| aspen_core::wholefile::write(&d.join(file), t));
    if let Err(e) = ok {
        tracing::warn!(%e, file, "couldn't write a runtime file");
    }
}

fn load<T: for<'a> Deserialize<'a> + Default>(inner: &NodeInner, file: &str) -> T {
    inner
        .data_dir
        .as_deref()
        .and_then(|d| std::fs::read_to_string(d.join(file)).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

// ---------------------------------------------------------------- versions

/// `2.1.355` from `2.1.355 (Claude Code)`.
fn bare(v: &str) -> Option<String> {
    v.split_whitespace()
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))
        .map(str::to_owned)
}

/// The version in a runtime's path, for a runtime that keeps each version
/// in a place of its own: `…/claude/versions/2.1.336`,
/// `…/releases/0.179.0-x86_64-unknown-linux-musl/bin/codex`.
fn version_in_path(harness: Harness, path: &str) -> Option<String> {
    if !path.contains(harness.as_str()) {
        return None;
    }
    path.rsplit(['/', '\\']).find_map(|part| {
        let v: String = part
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let nums: Vec<&str> = v.split('.').collect();
        (nums.len() == 3 && nums.iter().all(|n| !n.is_empty())).then_some(v)
    })
}

/// The program a process runs, where the system says so cheaply.
fn exe_of(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// Is a file by this name on PATH?
fn on_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|d| {
        [
            name.to_owned(),
            format!("{name}.exe"),
            format!("{name}.cmd"),
        ]
        .iter()
        .any(|n| d.join(n).is_file())
    })
}

/// Whether a runtime the node didn't find at its start is there now.
fn appeared(h: Harness) -> bool {
    let over = |k: &str| std::env::var(k).ok().filter(|b| !b.trim().is_empty());
    match h {
        Harness::Codex => {
            let bin = over("ASPEN_CODEX_BIN").unwrap_or_else(|| "codex".into());
            aspen_codex::adapter::resolve(bin.trim()).is_some()
        }
        Harness::Agy => aspen_acp::adapter::resolve(over("ASPEN_AGY_BIN").as_deref()).is_some(),
        _ => false,
    }
}

/// Read a runtime's installed version, unless it was read less than
/// `max_age` seconds ago.
async fn read(inner: &Arc<NodeInner>, h: Harness, max_age: f64) -> Reading {
    let _one = inner.runtimes.reading.lock().await;
    if let Some(r) = inner.runtimes.readings.lock().unwrap().get(&h) {
        if now_epoch() - r.at < max_age {
            return r.clone();
        }
    }
    // Off the workers: `--version` takes seconds on Windows, and so does a
    // walk along PATH on WSL, where Windows folders are on it.
    let adapter = inner.adapters.get(&h).cloned();
    let known = adapter.is_some();
    let work = tokio::task::spawn_blocking(move || match adapter {
        Some(a) => {
            let version = a.read_version().and_then(|v| bare(&v));
            // Codex and agy are adapters only when they were found.
            let installed = version.is_some() || h != Harness::Claude || on_path(a.binary());
            (installed, version)
        }
        None => (appeared(h), None),
    });
    let (installed, version) = tokio::time::timeout(Duration::from_secs(READ_SECS), work)
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or((known, None));
    let r = Reading {
        installed,
        version,
        needs_restart: installed && !known,
        at: now_epoch(),
    };
    inner.runtimes.readings.lock().unwrap().insert(h, r.clone());
    r
}

/// Read every runtime's version now, and tell peers when one changed.
pub async fn refresh(inner: &Arc<NodeInner>) {
    let sum = |inner: &NodeInner| -> Vec<(Harness, bool, Option<String>)> {
        let r = inner.runtimes.readings.lock().unwrap();
        ALL.iter()
            .filter_map(|h| r.get(h).map(|x| (*h, x.installed, x.version.clone())))
            .collect()
    };
    let before = sum(inner);
    for h in ALL {
        read(inner, h, 0.0).await;
    }
    if sum(inner) != before {
        crate::federation::broadcast_roster(inner);
    }
}

/// An agent's process is up: remember the version it runs. Called for a
/// new process and for one taken back from its host.
pub fn on_up(inner: &Arc<NodeInner>, sess: &Arc<ManagedSession>) {
    let Some(pid) = sess.handle.pid() else { return };
    if inner
        .runtimes
        .agents
        .lock()
        .unwrap()
        .get(&sess.name)
        .is_some_and(|s| s.pid == pid)
    {
        return;
    }
    let (inner, name, h) = (inner.clone(), sess.name.clone(), sess.harness);
    let fresh = now_epoch() - sess.spawned_at < SHARE_SECS;
    tokio::spawn(async move {
        // The process's own program is the best witness. Without one, a
        // process that started this moment runs what is installed; an
        // older one (from before Aspen kept this) stays unknown.
        let version = match exe_of(pid).and_then(|p| version_in_path(h, &p)) {
            Some(v) => Some(v),
            None if fresh => read(&inner, h, SHARE_SECS).await.version,
            None => None,
        };
        let Some(version) = version else { return };
        {
            // Every agent on record, running or not: at a start, this
            // runs while others are still being taken back.
            let known: HashSet<String> = inner
                .store
                .agents()
                .unwrap_or_default()
                .into_iter()
                .map(|a| a.name)
                .collect();
            let mut a = inner.runtimes.agents.lock().unwrap();
            a.retain(|n, _| known.contains(n));
            a.insert(name, Started { pid, version });
            save(&inner, AGENTS_FILE, &*a);
        }
        crate::federation::broadcast_roster(&inner);
    });
}

/// The version a running agent started with, when known.
pub(crate) fn started_with(inner: &NodeInner, s: &ManagedSession) -> Option<String> {
    let pid = s.handle.pid()?;
    inner
        .runtimes
        .agents
        .lock()
        .unwrap()
        .get(&s.name)
        .filter(|a| a.pid == pid)
        .map(|a| a.version.clone())
}

fn live_of(inner: &NodeInner, harness: &str) -> Vec<Arc<ManagedSession>> {
    let mut v: Vec<Arc<ManagedSession>> = inner
        .sessions
        .lock()
        .unwrap()
        .values()
        .filter(|s| s.harness.as_str() == harness)
        .cloned()
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// This node's runtimes, for the roster and the console.
pub fn mine(inner: &NodeInner) -> Vec<RuntimeStatus> {
    let readings = inner.runtimes.readings.lock().unwrap().clone();
    let from_image = crate::workspace::is_workspace(inner);
    ALL.iter()
        .filter_map(|h| {
            let r = readings.get(h)?;
            let harness = h.as_str();
            let mut running: Vec<Running> = Vec::new();
            for s in live_of(inner, harness) {
                let version = started_with(inner, &s);
                match running.iter_mut().find(|x| x.version == version) {
                    Some(x) => x.agents += 1,
                    None => running.push(Running { version, agents: 1 }),
                }
            }
            running.sort_by(|a, b| b.agents.cmp(&a.agents).then(b.version.cmp(&a.version)));
            Some(RuntimeStatus {
                harness: harness.to_owned(),
                installed: r.installed,
                version: r.version.clone(),
                needs_restart: r.needs_restart,
                from_image,
                checked_at: r.at,
                running,
                run: inner.runtimes.runs.lock().unwrap().get(harness).cloned(),
                again: inner.runtimes.again.lock().unwrap().get(harness).cloned(),
            })
        })
        .collect()
}

/// Every node's, this one's included.
pub fn all(inner: &NodeInner) -> HashMap<String, Vec<RuntimeStatus>> {
    let mut m = inner.runtimes.peers.lock().unwrap().clone();
    m.insert(inner.node_name(), mine(inner));
    m
}

pub fn status_json(inner: &NodeInner) -> Value {
    json!({ "node": inner.node_name(), "runtimes": mine(inner) })
}

// ------------------------------------------------------------- the newest

/// Where agy's installer reads the current release: one manifest for each
/// platform, `<base>/<os>_<arch>.json` (https://antigravity.google/cli/install.sh).
/// Every platform gets the same version, so one of them is enough.
const AGY_MANIFESTS: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";

/// The npm package a runtime is published as. agy isn't on npm.
fn package(harness: &str) -> Option<&'static str> {
    match harness {
        "claude" => Some("@anthropic-ai/claude-code"),
        "codex" => Some("@openai/codex"),
        _ => None,
    }
}

/// `var`'s value, or `default` when it's unset or empty; no slash at the end.
fn base_url(var: &str, default: &str) -> String {
    std::env::var(var)
        .ok()
        .filter(|b| !b.trim().is_empty())
        .unwrap_or_else(|| default.into())
        .trim()
        .trim_end_matches('/')
        .to_owned()
}

/// Who says what a runtime's newest version is, and the address to ask.
fn source(harness: &str) -> (String, String) {
    match package(harness) {
        Some(pkg) => (
            format!("npm didn't answer for {pkg}"),
            format!(
                "{}/{}/latest",
                base_url("ASPEN_NPM_REGISTRY", "https://registry.npmjs.org"),
                pkg.replace('/', "%2f")
            ),
        ),
        None => (
            "agy's release server didn't answer".into(),
            format!(
                "{}/linux_amd64.json",
                base_url("ASPEN_AGY_MANIFESTS", AGY_MANIFESTS)
            ),
        ),
    }
}

/// The version in npm's answer or in agy's manifest: both call it `version`.
fn version_in(v: &Value) -> Option<String> {
    v.get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| v.len() <= 64 && v.starts_with(|c: char| c.is_ascii_digit()))
        .map(str::to_owned)
}

fn fetch_newest(harness: &str) -> Result<String> {
    let (silent, url) = source(harness);
    let v: Value = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(15))
        .build()
        .get(&url)
        .set("User-Agent", "aspen")
        .call()
        .map_err(|e| anyhow!("{silent}: {e}"))?
        .into_json()
        .map_err(|e| anyhow!("{silent} with JSON: {e}"))?;
    version_in(&v).ok_or_else(|| anyhow!("{silent} with a version"))
}

/// Whether something beyond the mesh says what a runtime's newest version
/// is. agy's address is its installer's own and could move: until it has
/// answered, nothing is known, and agy's updater is asked instead.
fn published(inner: &NodeInner, harness: &str) -> bool {
    package(harness).is_some() || inner.runtimes.newest.lock().unwrap().contains_key(harness)
}

/// Ask npm and agy's release server for the newest versions. The requests
/// say nothing of the mesh.
pub async fn check_newest(inner: &Arc<NodeInner>) {
    *inner.runtimes.asked_at.lock().unwrap() = now_epoch();
    let got =
        tokio::task::spawn_blocking(|| ALL.map(|h| (h.as_str(), fetch_newest(h.as_str())))).await;
    let Ok(got) = got else { return };
    let mut errors = Vec::new();
    for (h, r) in got {
        match r {
            Ok(version) => {
                inner.runtimes.newest.lock().unwrap().insert(
                    h.to_owned(),
                    Newest {
                        version,
                        at: now_epoch(),
                    },
                );
            }
            Err(e) => errors.push(format!("{e:#}")),
        }
    }
    *inner.runtimes.newest_error.lock().unwrap() = (!errors.is_empty()).then(|| errors.join("\n"));
}

/// The newest version known: the publisher's, or a newer one seen on any
/// machine.
pub fn newest(inner: &NodeInner, harness: &str) -> Option<String> {
    let theirs = inner
        .runtimes
        .newest
        .lock()
        .unwrap()
        .get(harness)
        .map(|n| n.version.clone());
    let seen = all(inner)
        .into_values()
        .flatten()
        .filter(|r| r.harness == harness)
        .filter_map(|r| r.version);
    theirs.into_iter().chain(seen).reduce(|a, b| {
        if crate::release::is_newer(&b, &a) {
            b
        } else {
            a
        }
    })
}

/// What the Machines page shows beside the machines.
pub fn overview(inner: &NodeInner) -> Value {
    let newest: HashMap<&str, Option<String>> = ALL
        .iter()
        .map(|h| (h.as_str(), newest(inner, h.as_str())))
        .collect();
    let known: Vec<&str> = ALL
        .iter()
        .map(|h| h.as_str())
        .filter(|h| published(inner, h))
        .collect();
    json!({
        "newest": newest,
        "published": known,
        "asked_at": *inner.runtimes.asked_at.lock().unwrap(),
        "newest_error": *inner.runtimes.newest_error.lock().unwrap(),
        "update_all": *inner.runtimes.all.lock().unwrap(),
    })
}

// -------------------------------------------------------------- an update

fn adapter_for(
    inner: &NodeInner,
    harness: &str,
) -> Result<(Harness, Arc<dyn aspen_core::AgentAdapter>)> {
    let node = inner.node_name();
    let h = ALL
        .into_iter()
        .find(|h| h.as_str() == harness)
        .ok_or_else(|| anyhow!("there is no runtime named {harness:?}"))?;
    if crate::workspace::is_workspace(inner) {
        return Err(anyhow!(
            "{node} is a workspace: {} comes with its image, so update the image",
            name_of(harness)
        ));
    }
    let a = inner
        .adapters
        .get(&h)
        .cloned()
        .ok_or_else(|| anyhow!("{} isn't installed on {node}", name_of(harness)))?;
    Ok((h, a))
}

/// Start updating a runtime here. Answers at once; the run goes on, and an
/// ask while one is running answers with that one.
pub async fn update(inner: &Arc<NodeInner>, harness: &str, by: &str) -> Result<Run> {
    let (h, adapter) = adapter_for(inner, harness)?;
    if !inner.servicing.accepting_spawns() {
        return Err(anyhow!(
            "{} is updating Aspen or moving its agents; update {} after that",
            inner.node_name(),
            name_of(harness)
        ));
    }
    let cmd = adapter
        .update_command()
        .ok_or_else(|| anyhow!("{} has no update command", name_of(harness)))?;
    let from = read(inner, h, 0.0).await;
    if !from.installed {
        return Err(anyhow!(
            "{} isn't installed on {}",
            name_of(harness),
            inner.node_name()
        ));
    }
    let run = Run {
        id: uuid::Uuid::new_v4().simple().to_string(),
        harness: harness.to_owned(),
        state: RunState::Running,
        from: from.version,
        to: None,
        output: Vec::new(),
        started_at: now_epoch(),
        finished_at: None,
        by: by.to_owned(),
        seen: false,
    };
    {
        // Look and take in one step: two asks at once start one update.
        let mut runs = inner.runtimes.runs.lock().unwrap();
        if let Some(r) = runs.get(harness).filter(|r| r.state == RunState::Running) {
            return Ok(r.clone());
        }
        runs.insert(harness.to_owned(), run.clone());
        save(inner, RUNS_FILE, &*runs);
    }
    // What "start idle agents again" did belongs to the update before.
    inner.runtimes.again.lock().unwrap().remove(harness);
    tracing::info!(harness, from = ?run.from, by, "runtime update started");
    crate::federation::broadcast_roster(inner);
    let caller = json!(crate::caller::by(inner));
    let (inner2, run2) = (inner.clone(), run.clone());
    tokio::spawn(async move { drive(inner2, h, run2, cmd, caller).await });
    Ok(run)
}

/// How the command itself ended.
enum Ended {
    Ok,
    Failed(String),
    TimedOut,
}

/// The ending, from the versions before and after. The command's own word
/// counts only when the version didn't change.
fn verdict(from: Option<&str>, to: Option<&str>, ended: &Ended) -> RunState {
    match (to, ended) {
        (None, Ended::TimedOut) => RunState::TimedOut,
        // The runtime no longer answers, whatever the command said.
        (None, _) => RunState::Failed,
        (Some(t), _) if from != Some(t) => RunState::Updated,
        (_, Ended::Ok) => RunState::AlreadyNewest,
        (_, Ended::TimedOut) => RunState::TimedOut,
        (_, Ended::Failed(_)) => RunState::Failed,
    }
}

/// The last lines of what a program printed, fit to show: no escape codes,
/// no progress bars, no tokens.
fn tail(raw: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(raw);
    let lines: Vec<String> = text
        .split('\n')
        // A progress line rewrites itself after each return: keep its end.
        .map(|l| l.trim_end_matches('\r').rsplit('\r').next().unwrap_or(""))
        .map(|l| crate::servicing::redact_tokens(&crate::servicing::strip_ansi(l)))
        .map(|l| l.trim().chars().take(LINE_CHARS).collect::<String>())
        .filter(|l| !l.is_empty())
        .collect();
    lines[lines.len().saturating_sub(KEEP_LINES)..].to_vec()
}

/// Keep the newest bytes a program prints.
async fn drain(mut from: impl tokio::io::AsyncRead + Unpin, into: Arc<Mutex<Vec<u8>>>) {
    const MAX: usize = 64 * 1024;
    let mut buf = [0u8; 4096];
    while let Ok(n) = from.read(&mut buf).await {
        if n == 0 {
            return;
        }
        let mut b = into.lock().unwrap();
        b.extend_from_slice(&buf[..n]);
        let over = b.len().saturating_sub(MAX);
        b.drain(..over);
    }
}

/// Run an update command to its end or `limit`. Its output is what both
/// pipes carried, in the order it arrived.
async fn run_command(cmd: std::process::Command, limit: Duration) -> (Ended, Vec<String>) {
    let mut cmd = tokio::process::Command::from(cmd);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        // Not the node's own folder, which may be a repo with settings.
        if Path::new(&home).is_dir() {
            cmd.current_dir(PathBuf::from(home));
        }
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let why = format!("couldn't start the update command: {e}");
            return (Ended::Failed(why.clone()), vec![why]);
        }
    };
    let out = Arc::new(Mutex::new(Vec::new()));
    let mut readers = Vec::new();
    if let Some(o) = child.stdout.take() {
        readers.push(tokio::spawn(drain(o, out.clone())));
    }
    if let Some(e) = child.stderr.take() {
        readers.push(tokio::spawn(drain(e, out.clone())));
    }
    let pid = child.id();
    let mut before_stop = None;
    let ended = match tokio::time::timeout(limit, child.wait()).await {
        Ok(Ok(s)) if s.success() => Ended::Ok,
        Ok(Ok(s)) => Ended::Failed(format!("the update command ended with {s}")),
        Ok(Err(e)) => Ended::Failed(format!("the update command was lost: {e}")),
        Err(_) => {
            // What it said on its own, before the stop makes it complain.
            before_stop = Some(tail(&out.lock().unwrap()));
            // The command and what it started (an npm, a download).
            if let Some(pid) = pid {
                let _ = tokio::task::spawn_blocking(move || crate::procs::terminate(pid)).await;
            }
            let _ = child.kill().await;
            Ended::TimedOut
        }
    };
    // Something it left running may hold the pipes: don't wait for that.
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        for r in readers.iter_mut() {
            let _ = r.await;
        }
    })
    .await;
    readers.iter().for_each(|r| r.abort());
    let mut lines = before_stop.unwrap_or_else(|| tail(&out.lock().unwrap()));
    if lines.is_empty() {
        if let Ended::Failed(why) = &ended {
            lines.push(why.clone());
        }
    }
    (ended, lines)
}

async fn drive(
    inner: Arc<NodeInner>,
    h: Harness,
    mut run: Run,
    cmd: std::process::Command,
    caller: Value,
) {
    let (ended, output) = run_command(cmd, Duration::from_secs(UPDATE_SECS)).await;
    let to = read(&inner, h, 0.0).await.version;
    run.state = verdict(run.from.as_deref(), to.as_deref(), &ended);
    run.to = to;
    run.output = output;
    let up = live_of(&inner, h.as_str()).len();
    if cfg!(windows) && run.state == RunState::Failed && up > 0 {
        run.output.push(format!(
            "Windows can't replace a program that is running, and {up} {} agent{} here. If that is why, stop them, then update again.",
            name_of(h.as_str()),
            if up == 1 { " runs" } else { "s run" }
        ));
    }
    finish(&inner, run, caller);
}

/// The ending in words, as History and the notice say it.
pub fn words(run: &Run, node: &str) -> String {
    let who = name_of(&run.harness);
    let v = |v: &Option<String>| v.clone().unwrap_or_else(|| "an unknown version".into());
    match run.state {
        RunState::Running => format!("{who} is updating on {node}"),
        RunState::Updated => format!(
            "updated {who} on {node} from {} to {}",
            v(&run.from),
            v(&run.to)
        ),
        RunState::AlreadyNewest => format!(
            "{who} on {node} is already the newest its updater offers, {}",
            v(&run.to)
        ),
        RunState::Failed if run.to.is_none() => {
            format!("{who} on {node} doesn't answer after its update")
        }
        RunState::Failed => format!(
            "{who}'s update on {node} failed; it is still {}",
            v(&run.to)
        ),
        RunState::TimedOut => format!(
            "{who}'s update on {node} didn't end in {} minutes, so {node} stopped it",
            UPDATE_SECS / 60
        ),
        RunState::Interrupted => format!(
            "{node} stopped during {who}'s update; {who} there is {}",
            v(&run.to)
        ),
    }
}

/// Keep the ending, put it in History, and raise a notice for a bad one.
fn finish(inner: &Arc<NodeInner>, mut run: Run, caller: Value) {
    run.finished_at = Some(now_epoch());
    let node = inner.node_name();
    let said = words(&run, &node);
    tracing::info!(harness = %run.harness, state = ?run.state, from = ?run.from, to = ?run.to, "runtime update ended");
    let _ = inner.store.record_event(
        crate::servicing::NODE_AGENT,
        EVENT,
        json!({
            "harness": run.harness, "state": run.state, "from": run.from, "to": run.to,
            "by": run.by, "said": said, "caller": caller,
        }),
    );
    let how = match run.state {
        RunState::Running => "running",
        RunState::Updated => "updated",
        RunState::AlreadyNewest => "already_newest",
        RunState::Failed => "failed",
        RunState::TimedOut => "timed_out",
        RunState::Interrupted => "interrupted",
    };
    inner
        .measure
        .count(&crate::measure::UPDATE_ENDED, &[&run.harness, how]);
    inner.runtimes.set_run(inner, run.clone());
    if run.state.bad() {
        crate::notify::raise(
            inner,
            "runtime",
            EVENT,
            &said,
            run.output.last().map(String::as_str),
            Some("/mesh?view=machines"),
        );
    } else if run.by == crate::fleet_notice::ORG && run.state == RunState::Updated {
        // The owner didn't ask for it, so say who did and why.
        let why = crate::fleet_notice::last_try(inner, &run.harness).unwrap_or_default();
        let note = (!why.note.is_empty()).then(|| format!("Their note: {}", why.note));
        crate::notify::raise(
            inner,
            "",
            "org_update",
            &format!("{}: {said}", why.org_name),
            note.as_deref(),
            Some("/mesh?view=machines"),
        );
    }
    crate::federation::broadcast_roster(inner);
}

/// Someone has seen a bad ending: it leaves Needs you.
pub fn dismiss(inner: &Arc<NodeInner>, harness: &str) {
    let run = inner.runtimes.runs.lock().unwrap().get(harness).cloned();
    if let Some(mut r) = run.filter(|r| r.state.bad() && !r.seen) {
        r.seen = true;
        inner.runtimes.set_run(inner, r);
        crate::federation::broadcast_roster(inner);
    }
}

/// An update is running here: a restart of the node would cut it off.
pub fn updating(inner: &NodeInner) -> Vec<&'static str> {
    inner
        .runtimes
        .runs
        .lock()
        .unwrap()
        .values()
        .filter(|r| r.state == RunState::Running)
        .map(|r| name_of(&r.harness))
        .collect()
}

/// Idle agents are being started again here: one may be stopped now.
pub fn starting_again(inner: &NodeInner) -> bool {
    let a = inner.runtimes.again.lock().unwrap();
    a.values().any(|a| a.finished_at.is_none())
}

// ------------------------------------------------------ start agents again

/// Why an agent isn't idle, when it isn't.
fn occupied(s: &ManagedSession) -> Option<String> {
    if s.turn_state() == TurnState::Busy {
        return Some("it is working".into());
    }
    if s.broker
        .as_ref()
        .is_some_and(|b| !b.open_prompts().is_empty())
    {
        return Some("it is waiting for your answer".into());
    }
    if s.recap.lock().unwrap().is_some() {
        return Some("it is writing a recap".into());
    }
    if s.summary.lock().unwrap().limit.is_some() {
        return Some("it is paused, and its pause would be lost".into());
    }
    None
}

/// Whether an agent has background work, read from its transcript now: the
/// counts kept at the last turn's end can be moments behind. A reading
/// that failed counts as work, and so does a shell the runtime started for
/// a command and still runs, whether or not the ledger knows the command:
/// a restart would stop it.
pub(crate) async fn working_behind(inner: &Arc<NodeInner>, s: &ManagedSession) -> bool {
    let (_, counts) = crate::node::derive_activity(inner, s).await;
    if has_work(&counts) {
        return true;
    }
    let Some(pid) = s.handle.pid() else {
        return false;
    };
    tokio::task::spawn_blocking(move || {
        crate::procs::descendants(pid)
            .iter()
            .any(|p| crate::procs::is_command_shell(&p.cmdline))
    })
    .await
    .unwrap_or(true)
}

fn has_work(counts: &serde_json::Value) -> bool {
    counts["running"].as_u64() != Some(0)
}

/// Start the idle agents that run another version than the installed one
/// again, one after another, with their conversations. A busy agent is
/// never touched. Answers at once.
pub async fn start_idle_again(inner: &Arc<NodeInner>, harness: &str) -> Result<Again> {
    let (h, _) = adapter_for(inner, harness)?;
    if inner
        .runtimes
        .runs
        .lock()
        .unwrap()
        .get(harness)
        .is_some_and(|r| r.state == RunState::Running)
    {
        return Err(anyhow!(
            "{} is updating on {}; wait for it to end",
            name_of(harness),
            inner.node_name()
        ));
    }
    let installed = read(inner, h, 0.0).await.version.ok_or_else(|| {
        anyhow!(
            "{} doesn't answer on {}",
            name_of(harness),
            inner.node_name()
        )
    })?;
    let start = Again {
        started_at: now_epoch(),
        ..Default::default()
    };
    {
        let mut a = inner.runtimes.again.lock().unwrap();
        if let Some(cur) = a.get(harness).filter(|a| a.finished_at.is_none()) {
            return Ok(cur.clone());
        }
        a.insert(harness.to_owned(), start.clone());
    }
    crate::federation::broadcast_roster(inner);
    let (inner, harness) = (inner.clone(), harness.to_owned());
    tokio::spawn(async move {
        let note = |f: &dyn Fn(&mut Again)| {
            if let Some(a) = inner.runtimes.again.lock().unwrap().get_mut(&harness) {
                f(a);
            }
            crate::federation::broadcast_roster(&inner);
        };
        for s in live_of(&inner, &harness) {
            if started_with(&inner, &s).is_none_or(|v| v == installed) {
                continue;
            }
            match again(&inner, &s, None).await {
                Ok(()) => note(&|a| a.done.push(s.name.clone())),
                Err(e) => {
                    let why = format!("{e:#}");
                    note(&|a| {
                        a.left.push(Left {
                            agent: s.name.clone(),
                            why: why.clone(),
                        })
                    });
                }
            }
        }
        note(&|a| a.finished_at = Some(now_epoch()));
    });
    Ok(start)
}

/// Start one idle agent again with its conversation, in `mode` when given.
/// The error says why it was left alone, or that it's stopped now.
pub(crate) async fn again(
    inner: &Arc<NodeInner>,
    s: &Arc<ManagedSession>,
    mode: Option<&str>,
) -> Result<()> {
    let node = Node {
        inner: inner.clone(),
    };
    let name = &s.name;
    // Looked at again right before the stop: an agent earlier in the list
    // took seconds, and this one may have started a turn since.
    if working_behind(inner, s).await {
        return Err(anyhow!("it has work running in the background"));
    }
    if let Some(why) = occupied(s) {
        return Err(anyhow!("{why}"));
    }
    let _ = tokio::time::timeout(Duration::from_secs(10), node.shutdown_for_restart(name)).await;
    for _ in 0..100 {
        if inner.live(name).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    node.revive_in(name, s.broker.is_some(), Some("in_place".into()), mode)
        .await
        .map_err(|e| anyhow!("it stopped and didn't start again: {e:#}"))?;
    Ok(())
}

// -------------------------------------------------------------- update all

/// The machines "update all" would take: this owner's, linked, with the
/// runtime installed and behind the newest known. With no newest known
/// beyond the mesh (agy, until its release server answers), every machine
/// that has it.
fn targets(inner: &NodeInner, harness: &str) -> Vec<String> {
    let me = inner.node_name();
    let newest = newest(inner, harness);
    let published = published(inner, harness);
    let mesh = inner.mesh();
    let mut v: Vec<String> = all(inner)
        .into_iter()
        .filter(|(n, _)| {
            *n == me
                || mesh
                    .as_ref()
                    .is_some_and(|m| m.link_up(n) && m.same_owner(n))
        })
        .filter(|(_, list)| {
            list.iter()
                .find(|r| r.harness == harness)
                .is_some_and(|r| wants(r, newest.as_deref(), published))
        })
        .map(|(n, _)| n)
        .collect();
    // This node last, as for Aspen's own rollout.
    v.sort_by_key(|n| (*n == me, n.clone()));
    v
}

fn wants(r: &RuntimeStatus, newest: Option<&str>, published: bool) -> bool {
    if !r.installed || r.needs_restart || r.from_image {
        return false;
    }
    match (&r.version, newest) {
        (Some(v), Some(n)) if published => crate::release::is_newer(n, v),
        _ => true,
    }
}

pub fn update_all(inner: &Arc<NodeInner>, harness: &str) -> Result<UpdateAll> {
    if !ALL.iter().any(|h| h.as_str() == harness) {
        return Err(anyhow!("there is no runtime named {harness:?}"));
    }
    let order = targets(inner, harness);
    if order.is_empty() {
        return Err(anyhow!("no machine has a {} to update", name_of(harness)));
    }
    let st = UpdateAll {
        harness: harness.to_owned(),
        order: order.clone(),
        started_at: now_epoch(),
        ..Default::default()
    };
    {
        let mut cur = inner.runtimes.all.lock().unwrap();
        if let Some(c) = cur.as_ref().filter(|c| c.finished_at.is_none()) {
            return Err(anyhow!(
                "{} is already being updated on every machine; wait for that to end",
                name_of(&c.harness)
            ));
        }
        *cur = Some(st.clone());
        inner.runtimes.all_stop.store(false, Ordering::SeqCst);
    }
    let (inner, harness) = (inner.clone(), harness.to_owned());
    // Peers check this node's owner, whose console asked.
    tokio::spawn(async move {
        let set = |f: &dyn Fn(&mut UpdateAll)| {
            if let Some(a) = inner.runtimes.all.lock().unwrap().as_mut() {
                f(a);
            }
        };
        let mut failed = None;
        for node in order {
            if inner.runtimes.all_stop.load(Ordering::SeqCst) {
                set(&|a| a.stopped = true);
                break;
            }
            set(&|a| a.current = Some(node.clone()));
            match update_on(&inner, &node, &harness).await {
                Ok(()) => set(&|a| a.done.push(node.clone())),
                Err(e) => {
                    failed = Some((node, format!("{e:#}")));
                    break;
                }
            }
        }
        set(&|a| {
            a.failed = failed.clone();
            a.current = None;
            a.finished_at = Some(now_epoch());
        });
    });
    Ok(st)
}

/// Stop "update all" after the machine it is on.
pub fn stop_all(inner: &NodeInner) -> bool {
    let on = inner
        .runtimes
        .all
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|a| a.finished_at.is_none());
    if on {
        inner.runtimes.all_stop.store(true, Ordering::SeqCst);
    }
    on
}

/// Update one machine and wait for its ending.
async fn update_on(inner: &Arc<NodeInner>, node: &str, harness: &str) -> Result<()> {
    let me = inner.node_name();
    let by = format!("update all from {me}");
    let id = if node == me {
        update(inner, harness, &by).await?.id
    } else {
        let mesh = inner.mesh().ok_or_else(|| anyhow!("{me} is in no mesh"))?;
        let v = mesh
            .api_call(
                node,
                "runtime_update",
                "",
                json!({ "harness": harness, "by": by }),
                Duration::from_secs(READ_SECS + 15),
            )
            .await?;
        v["run"]["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("{node} didn't say which update it started"))?
    };
    let until = now_epoch() + UPDATE_SECS as f64 + 120.0;
    while now_epoch() < until {
        tokio::time::sleep(Duration::from_secs(2)).await;
        // From the roster, which a node sends when an update ends. A node
        // that restarted in the middle sends the interrupted run.
        let run = all(inner)
            .remove(node)
            .unwrap_or_default()
            .into_iter()
            .find(|r| r.harness == harness)
            .and_then(|r| r.run)
            .filter(|r| r.id == id);
        match run {
            Some(r) if r.state.bad() => return Err(anyhow!("{}", words(&r, node))),
            Some(r) if r.state != RunState::Running => return Ok(()),
            _ => {}
        }
    }
    Err(anyhow!("{node} didn't say how its update ended"))
}

// ------------------------------------------------------------------ start

/// An update the last process of this node didn't see end: read the
/// version and say so.
async fn settle(inner: &Arc<NodeInner>) {
    let cut: Vec<Run> = inner
        .runtimes
        .runs
        .lock()
        .unwrap()
        .values()
        .filter(|r| r.state == RunState::Running)
        .cloned()
        .collect();
    for mut run in cut {
        let Some(h) = ALL.into_iter().find(|h| h.as_str() == run.harness) else {
            continue;
        };
        run.to = read(inner, h, SHARE_SECS).await.version;
        run.state = if run.to.is_some() && run.to != run.from {
            RunState::Updated
        } else {
            RunState::Interrupted
        };
        finish(inner, run, Value::Null);
    }
}

/// Load what was kept. Before any agent is taken back, so [`on_up`] knows
/// the versions they started with.
pub fn load_kept(inner: &NodeInner) {
    *inner.runtimes.runs.lock().unwrap() = load(inner, RUNS_FILE);
    *inner.runtimes.agents.lock().unwrap() = load(inner, AGENTS_FILE);
}

/// Read the versions now and every hour; ask npm once a day, unless this
/// node's owner turned Aspen's own release checks off.
pub fn spawn_loop(inner: Arc<NodeInner>) {
    tokio::spawn(async move {
        // First: until it is settled, the console shows it as running.
        settle(&inner).await;
        refresh(&inner).await;
        loop {
            let checks = inner
                .data_dir
                .as_deref()
                .map(crate::settings::load)
                .unwrap_or_default()
                .update
                .checks();
            let due = now_epoch() - *inner.runtimes.asked_at.lock().unwrap() > NEWEST_SECS;
            if checks && due && !crate::workspace::is_workspace(&inner) {
                check_newest(&inner).await;
            }
            tokio::time::sleep(Duration::from_secs(CHECK_SECS)).await;
            refresh(&inner).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_read_from_what_a_runtime_prints_and_where_it_lives() {
        assert_eq!(bare("2.1.355 (Claude Code)").as_deref(), Some("2.1.355"));
        assert_eq!(bare("0.179.0").as_deref(), Some("0.179.0"));
        assert_eq!(bare("no version"), None);
        let at = |h, p| version_in_path(h, p);
        assert_eq!(
            at(
                Harness::Claude,
                "/home/a/.local/share/claude/versions/2.1.336 (deleted)"
            )
            .as_deref(),
            Some("2.1.336")
        );
        assert_eq!(
            at(
                Harness::Codex,
                "/home/a/.codex/packages/standalone/releases/0.179.0-x86_64-unknown-linux-musl/bin/codex"
            )
            .as_deref(),
            Some("0.179.0")
        );
        // Node's version is not Claude's.
        assert_eq!(at(Harness::Claude, "/opt/node/20.1.0/bin/node"), None);
        assert_eq!(at(Harness::Agy, "/home/a/.local/bin/agy"), None);
    }

    #[test]
    fn the_version_decides_how_an_update_ended() {
        let bad = || Ended::Failed("exit 1".into());
        let v = |f, t, e: &Ended| verdict(f, t, e);
        use RunState::*;
        assert_eq!(v(Some("1.0.0"), Some("1.0.1"), &Ended::Ok), Updated);
        // It changed, whatever the command said.
        assert_eq!(v(Some("1.0.0"), Some("1.0.1"), &bad()), Updated);
        assert_eq!(v(Some("1.0.0"), Some("1.0.1"), &Ended::TimedOut), Updated);
        assert_eq!(v(Some("1.0.0"), Some("1.0.0"), &Ended::Ok), AlreadyNewest);
        assert_eq!(v(Some("1.0.0"), Some("1.0.0"), &bad()), Failed);
        assert_eq!(v(Some("1.0.0"), Some("1.0.0"), &Ended::TimedOut), TimedOut);
        // It no longer runs, though the command said all was well.
        assert_eq!(v(Some("1.0.0"), None, &Ended::Ok), Failed);
        // A broken one that the update repaired.
        assert_eq!(v(None, Some("1.0.0"), &Ended::Ok), Updated);
    }

    #[test]
    fn an_agent_is_idle_only_when_nothing_is_listed_as_running() {
        let c = |n: u64| serde_json::json!({ "running": n });
        assert!(!has_work(&c(0)));
        assert!(has_work(&c(1)));
        // The transcript couldn't be read: not known to be idle.
        assert!(has_work(&serde_json::Value::Null));
    }

    #[test]
    fn output_is_kept_short_and_plain() {
        let raw = b"\x1b[32mChecking\x1b[0m\r\n 10%\r 50%\r100%\n\nDone token=abc123\n";
        assert_eq!(tail(raw), ["Checking", "100%", "Done token=…"]);
        let many: String = (0..40).map(|i| format!("line {i}\n")).collect();
        let t = tail(many.as_bytes());
        assert_eq!(t.len(), KEEP_LINES);
        assert_eq!(t.last().map(String::as_str), Some("line 39"));
    }

    fn at(version: Option<&str>) -> RuntimeStatus {
        RuntimeStatus {
            harness: "claude".into(),
            installed: true,
            version: version.map(str::to_owned),
            needs_restart: false,
            from_image: false,
            checked_at: 0.0,
            running: Vec::new(),
            run: None,
            again: None,
        }
    }

    #[test]
    fn a_published_version_is_read_from_npm_and_from_agys_manifest() {
        let npm = json!({ "name": "@openai/codex", "version": "0.179.0" });
        assert_eq!(version_in(&npm).as_deref(), Some("0.179.0"));
        let agy = json!({ "version": "1.6.3", "url": "https://x/cli.tar.gz", "sha512": "f5" });
        assert_eq!(version_in(&agy).as_deref(), Some("1.6.3"));
        // Not a version: better none than a wrong one.
        assert_eq!(version_in(&json!({ "version": "latest" })), None);
        assert_eq!(version_in(&json!({ "error": "gone" })), None);
        assert!(source("agy").1.ends_with("/linux_amd64.json"));
        assert!(source("claude")
            .1
            .ends_with("/@anthropic-ai%2fclaude-code/latest"));
    }

    #[test]
    fn update_all_takes_machines_that_are_behind() {
        assert!(wants(&at(Some("2.1.355")), Some("2.1.356"), true));
        assert!(!wants(&at(Some("2.1.356")), Some("2.1.356"), true));
        // Installed and broken: an update may repair it.
        assert!(wants(&at(None), Some("2.1.356"), true));
        // Nothing says what is newest (agy's server never answered), so its
        // updater is asked.
        assert!(wants(&at(Some("1.6.1")), Some("1.6.1"), false));
        let mut r = at(Some("2.1.355"));
        r.from_image = true;
        assert!(!wants(&r, Some("2.1.356"), true));
        r.from_image = false;
        r.installed = false;
        assert!(!wants(&r, Some("2.1.356"), true));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_that_never_ends_is_stopped_with_what_it_started() {
        let mut c = aspen_core::quiet_command("sh");
        c.args(["-c", "echo started; sleep 61.25 & sleep 61.25"]);
        let t = std::time::Instant::now();
        let (ended, out) = run_command(c, Duration::from_millis(500)).await;
        assert!(matches!(ended, Ended::TimedOut));
        assert_eq!(out, ["started"]);
        assert!(t.elapsed() < Duration::from_secs(20));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_child_left_behind_doesnt_hold_the_ending() {
        let mut c = aspen_core::quiet_command("sh");
        c.args(["-c", "echo no rights >&2; sleep 5 & exit 3"]);
        let t = std::time::Instant::now();
        let (ended, out) = run_command(c, Duration::from_secs(30)).await;
        assert!(matches!(ended, Ended::Failed(_)));
        assert_eq!(out, ["no rights"]);
        assert!(t.elapsed() < Duration::from_secs(4));
        // Nothing printed: the exit code is what there is to say.
        let mut c = aspen_core::quiet_command("sh");
        c.args(["-c", "exit 3"]);
        let (_, out) = run_command(c, Duration::from_secs(30)).await;
        assert!(out[0].contains('3'), "{out:?}");
    }
}
