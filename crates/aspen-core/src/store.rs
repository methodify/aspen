//! The session store seam (PROPOSALS-HARNESSES.md §3.4): where a harness
//! keeps sessions on disk and how Aspen reads them — enumeration,
//! rehydration, lineage, files to carry, usage, activity, the project's
//! directories. Claude's is a JSONL transcript per session under
//! `~/.claude/projects/<slug>/`; Codex's is a rollout per thread under
//! `$CODEX_HOME/sessions/`. Everything above the seam asks this trait.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::harness::Harness;

/// One session found on disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub session_id: String,
    pub title: Option<String>,
    /// Which program wrote it (Claude: the `entrypoint` stamp; Codex: the
    /// `originator`).
    pub entrypoint: Option<String>,
    pub modified_epoch: f64,
    pub user_messages: usize,
    #[serde(default)]
    pub harness: Harness,
}

/// Where a session came from and who writes it now.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionOrigin {
    /// (parent session id, last copied message ref) when forked.
    pub forked_from: Option<(String, Option<String>)>,
    /// The first conversation line's ref (shared with the parent if a fork).
    pub first_ref: Option<String>,
    /// The writer of the newest line.
    pub last_entrypoint: Option<String>,
    /// The newest line's timestamp (epoch seconds).
    pub last_ts: Option<f64>,
}

/// A harness's per-project directories, for migration sentinels, the
/// artifact viewer's jail, memory convergence.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectDirs {
    /// The per-project directory (Claude: `<home>/projects/<slug>`).
    pub project_dir: Option<PathBuf>,
    /// The harness's per-project memory directory, when it has one.
    pub memory_dir: Option<PathBuf>,
    /// Roots the artifact viewer may serve from besides the repo.
    pub artifact_roots: Vec<PathBuf>,
    /// The encoded project name used in paths (for migration sentinels).
    pub encoded: Option<String>,
    /// The harness home (for migration sentinels).
    pub home: Option<PathBuf>,
}

pub trait SessionStore: Send + Sync {
    fn harness(&self) -> Harness;
    /// Does a session with this id exist on disk for the repo?
    fn exists(&self, repo: &Path, session_id: &str) -> bool;
    /// When the session's main file was last written, epoch seconds.
    fn modified(&self, repo: &Path, session_id: &str) -> Option<f64>;
    fn enumerate(&self, repo: &Path) -> Result<Vec<SessionInfo>>;
    /// Sessions the runtime keeps itself that `enumerate` can't see, for
    /// the console's session list only: listing them may start the
    /// runtime, so scans and search don't call this. Answers from a cache
    /// and refreshes in the background (agy, PROPOSALS-2026-12-S §S4).
    fn enumerate_outside(&self, _repo: &Path) -> Vec<SessionInfo> {
        Vec::new()
    }
    /// The whole conversation as rehydrated items (the console's HistoryItem shape).
    fn rehydrate(&self, repo: &Path, session_id: &str) -> Result<Vec<Value>>;
    /// Items after the user message with this ref, and whether it was found.
    fn rehydrate_after(
        &self,
        repo: &Path,
        session_id: &str,
        after: &str,
    ) -> Result<(Vec<Value>, bool)>;
    /// Rehydrate any transcript file of this harness's format (a replica,
    /// a subagent's).
    fn rehydrate_file(&self, path: &Path) -> Result<Vec<Value>>;
    /// Items from a slice of a transcript file that starts at a line and
    /// ends at one: the search index reads files as they grow
    /// (PROPOSALS-2026-12-I §I1). None: this store reads whole files only.
    fn rehydrate_slice(&self, _path: &Path, _text: &str) -> Option<Vec<Value>> {
        None
    }
    /// The last page of a transcript, read from the end of its file
    /// (PROPOSALS-2026-10-Q.md Q-3): items, and the byte offset the page
    /// starts at when there is more before it. None: this store reads
    /// whole files only (the caller pages the items).
    fn rehydrate_tail(
        &self,
        _path: &Path,
        _before: Option<u64>,
        _window: u64,
        _floor: u64,
    ) -> Option<Result<(Vec<Value>, Option<u64>)>> {
        None
    }
    /// The history from the line carrying `uuid` on, read from the end;
    /// `Some(Ok(None))` when that line is not within `window` bytes.
    fn rehydrate_from_uuid(
        &self,
        _path: &Path,
        _uuid: &str,
        _window: u64,
    ) -> Option<Result<Option<Vec<Value>>>> {
        None
    }
    fn origin(&self, repo: &Path, session_id: &str) -> Option<SessionOrigin>;
    /// Every file that makes up the session, as `(rel, path)` — for
    /// replication and migration. `rel` is the path under the project dir.
    fn files(&self, repo: &Path, session_id: &str) -> Vec<(String, PathBuf)>;
    /// The session's main file's path (may not exist yet).
    fn main_path(&self, repo: &Path, session_id: &str) -> PathBuf;
    fn usage(&self, repo: &Path, session_id: &str) -> Value;
    /// What the session's usage depends on (its files' sizes and times):
    /// while the stamp stays the same, so does [`SessionStore::usage`].
    fn usage_stamp(&self, repo: &Path, session_id: &str) -> Option<String> {
        let m = std::fs::metadata(self.main_path(repo, session_id)).ok()?;
        let t = m
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some(format!("{}:{}", m.len(), t.as_secs_f64()))
    }
    /// What a store that reads its files piece by piece needs to go on after
    /// a restart, and taking it back.
    fn usage_state(&self) -> Option<Value> {
        None
    }
    fn restore_usage_state(&self, _saved: Value) {}
    /// The total cost the runtime saved last for a session. A process that
    /// resumes or forks the session counts on from it. `None`: it saved
    /// none, so a new process counts from zero.
    fn saved_cost(&self, _repo: &Path, _session_id: &str) -> Option<f64> {
        None
    }
    /// Every total the runtime saved for a session, oldest first, each
    /// with the time (RFC 3339) of the line before it. `None`: the session
    /// can't be read here.
    fn saved_costs(&self, _repo: &Path, _session_id: &str) -> Option<Vec<(String, f64)>> {
        None
    }
    /// The activity ledger (docs/ACTIVITY.md), settled before `since`.
    fn activities(&self, repo: &Path, session_id: &str, since: Option<f64>) -> Vec<Value>;
    fn activity_counts(&self, repo: &Path, session_id: Option<&str>, since: Option<f64>) -> Value;
    /// A subagent's transcript, rehydrated.
    fn subagent(&self, repo: &Path, session_id: &str, agent_id: &str) -> Result<Vec<Value>>;
    /// One workflow run (PROPOSALS-2026-09-O §2.3): phases, agents,
    /// results, logs — from the harness's files, or from `progress` (the
    /// latest streamed `workflow_progress`) when the run is live. None for
    /// a harness without workflows.
    fn workflow(
        &self,
        _repo: &Path,
        _session_id: &str,
        _run_id: &str,
        _progress: Option<&Value>,
    ) -> Option<Value> {
        None
    }
    fn project_dirs(&self, repo: &Path) -> ProjectDirs;
    /// Repos this harness has sessions for on this machine (discovery).
    fn discover_repos(&self) -> Vec<(PathBuf, usize)>;
}
