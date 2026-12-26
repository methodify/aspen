//! Forget an agent (w-0c31): take one that is finished off the lists for
//! good. What it did stays (History, messages, notices), and so do its
//! transcript, its repo, and any worktree; what goes is the agent itself
//! and what only it uses. Starting an agent on the transcript brings the
//! conversation back under a new name.

use std::sync::Arc;

use anyhow::{bail, Result};
use serde::Serialize;
use serde_json::{json, Value};

use crate::node::{Node, NodeInner};

/// What forgetting an agent would do.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub name: String,
    pub repo: String,
    /// Its conversation is on disk, and stays there.
    pub transcript: bool,
    /// Projects it leaves.
    pub projects: Vec<String>,
    /// Unfinished work items that go back to nobody, as `id title`.
    pub work: Vec<String>,
    /// Messages that wait for it, and are dropped.
    pub waiting: usize,
    /// Earlier points it kept, whose transcripts also stay.
    pub earlier: usize,
    /// Reasons it can't happen; empty when it can.
    pub blockers: Vec<String>,
}

pub fn plan(node: &Node, name: &str) -> Result<Plan> {
    let inner = &node.inner;
    let row = node.agent_row(name)?;
    let addr = format!("{name}@{}", inner.node_name());
    let is_it = |a: &str| a == name || a == addr;
    let (earlier, waiting) = inner.store.agent_leftovers(name)?;
    let mut blockers = Vec::new();
    if inner.live(name).is_some() {
        blockers.push(format!("@{name} is running; stop it first"));
    }
    Ok(Plan {
        name: name.to_owned(),
        repo: row.repo.to_string_lossy().into_owned(),
        transcript: row
            .session_id
            .as_deref()
            .is_some_and(|s| inner.store_for(row.harness).exists(&row.repo, s)),
        projects: crate::projects::of_agent(inner, name)
            .into_iter()
            .map(|b| b.name)
            .collect(),
        work: crate::work::assigned(inner, &is_it)?
            .into_iter()
            .map(|w| format!("{} {}", w.id, w.title))
            .collect(),
        waiting,
        earlier,
        blockers,
    })
}

pub fn run(node: &Node, name: &str) -> Result<Value> {
    let inner = &node.inner;
    let p = plan(node, name)?;
    if let Some(b) = p.blockers.first() {
        bail!("{b}");
    }
    let me = inner.node_name();
    let addr = format!("{name}@{me}");
    crate::projects::leave_others(inner, "", name)?;
    crate::work::reassign(inner, &|a| a == name || a == addr, None)?;
    inner.store.forget_agent(name, Some(&me))?;
    let _ = inner.store.record_event(
        name,
        "forgotten",
        json!({ "repo": p.repo, "projects": p.projects, "by": crate::caller::by(inner) }),
    );
    crate::asking::tidy(inner);
    crate::federation::broadcast_roster(inner);
    Ok(json!({ "forgotten": p }))
}

/// Agents an earlier version moved and kept in the list: finish each move.
/// Returns how many.
pub fn finish_old_moves(inner: &Arc<NodeInner>) -> usize {
    let me = inner.node_name();
    let mut n = 0;
    for (old, to) in inner.store.unfinished_moves().unwrap_or_default() {
        match inner.store.finish_move(&old, &to, Some(&me)) {
            Ok(_) => n += 1,
            Err(e) => {
                tracing::warn!(agent = %old, to = %to, err = %e, "an earlier move isn't finished")
            }
        }
    }
    n
}
