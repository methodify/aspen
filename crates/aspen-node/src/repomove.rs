//! Move an agent to another repo on this node, with its history
//! (PROPOSALS-2026-12-I §I4).
//!
//! Session move (MIGRATION.md) carries a session to the same repo on
//! another machine, and rewrites every mention of the repo's path to fit.
//! For another repo that would make the history false: it would claim the
//! agent edited files in the new repo that exist only in the old one. So
//! this move rewrites nothing. Tested on 2026-12-20:
//!
//! - Claude finds a session by folder (`~/.claude/projects/<slug>/`), and
//!   resumes a transcript copied there unchanged: old lines keep the old
//!   `cwd`, new lines carry the new one. The move copies the transcript
//!   and its session folder (subagents, tool results); the copies at the
//!   old folder stay, so every path in the history still points at a real
//!   file.
//! - Codex finds a rollout by id and resumes in whatever folder it's given;
//!   nothing is copied.
//! - agy (ACP) keeps the folder on its side and lists sessions by it; not
//!   tested, so refused for now.
//!
//! The rest is as a node-to-node move: the new address under the target
//! repo's handle, a tombstone with the pointer at the old address, waiting
//! messages re-addressed, the project kept, and the session restarted at
//! the source if anything fails after it stops. The old repo becomes a
//! served folder for the agent (and, for Claude, an added folder it may
//! read), and the agent is told of the move at its next turn.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use serde_json::{json, Value};

use aspen_core::Harness;

use crate::node::{Node, NodeInner};

/// What a move would do, before anything happens.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub from: String,
    /// The new address (`name@<target handle>`).
    pub to: String,
    pub old_repo: String,
    pub new_repo: String,
    pub harness: Harness,
    /// Files in the agent's memory (Claude), carried when asked.
    pub memory_files: usize,
    /// Of those, files the new repo's memory already has under the same
    /// name with other text. Carried, each lands beside its namesake as
    /// `<name>.from-<old handle>` and shows as a memory conflict.
    pub memory_clashes: usize,
    /// Uncommitted changes in the old repo; they stay there.
    pub dirty: u32,
    pub live: bool,
    pub warnings: Vec<String>,
    /// Reasons it can't happen; empty when it can.
    pub blockers: Vec<String>,
}

fn same(a: &Path, b: &Path) -> bool {
    crate::node::normalize_repo(a) == crate::node::normalize_repo(b)
}

/// Check a move to `new_repo` and say what it would do.
pub fn plan(
    inner: &Arc<NodeInner>,
    name: &str,
    new_repo: &Path,
    as_name: Option<&str>,
) -> Result<Plan> {
    let rows = inner.store.agents()?;
    let row = rows
        .iter()
        .find(|a| a.name == name)
        .ok_or_else(|| anyhow!("no agent named @{name} here"))?;
    let new_repo = crate::node::normalize_repo(new_repo);
    let handle = crate::repobundle::target_handle(&inner.store, &new_repo);
    let bare = as_name
        .map(|n| n.trim().trim_start_matches('@'))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| crate::addr::bare(name));
    let bare = bare.split('@').next().unwrap_or(bare).to_owned();
    let to = format!("{bare}@{handle}");
    let mut blockers = Vec::new();
    let mut warnings = Vec::new();
    if let Some(m) = &row.moved_to {
        blockers.push(format!("@{name} already moved; it is now @{m}"));
    }
    if !new_repo.is_dir() {
        blockers.push(format!(
            "{} isn't a folder on this node",
            new_repo.display()
        ));
    } else if same(&row.repo, &new_repo) {
        blockers.push(format!("@{name} already works in {}", new_repo.display()));
    }
    match row.harness {
        Harness::Claude | Harness::Codex => {}
        other => blockers.push(format!(
            "moving a {} agent to another repo isn't supported yet: resuming it from a new folder hasn't been tested",
            other.as_str()
        )),
    }
    match row.session_id.as_deref() {
        Some(sid) if inner.store_for(row.harness).exists(&row.repo, sid) => {}
        Some(_) => blockers.push(format!(
            "@{name} has no transcript yet; give it a first prompt, or start a new agent in the other repo"
        )),
        None => blockers.push(format!("@{name} has no session to move")),
    }
    if same(&row.repo, &new_repo) {
        // Said above.
    } else if to == name {
        blockers.push(format!(
            "the new repo has the same handle as the old one (#{handle}); give the agent another name there"
        ));
    } else if rows.iter().any(|a| a.name == to && a.moved_to.is_none()) {
        blockers.push(format!(
            "@{to} already exists; choose another name for the agent there"
        ));
    }
    let dirty = crate::gitstate::get(&row.repo)
        .map(|g| g.dirty)
        .unwrap_or(0);
    if dirty > 0 {
        warnings.push(format!(
            "{dirty} uncommitted change{} in {} stay there",
            if dirty == 1 { "" } else { "s" },
            row.repo.display()
        ));
    }
    let live = inner.live(name).is_some();
    if live
        && inner
            .live(name)
            .is_some_and(|s| s.turn_state() == crate::node::TurnState::Busy)
    {
        warnings.push(format!(
            "@{name} is in the middle of a turn; the move stops it"
        ));
    }
    let (memory_files, memory_clashes) = if row.harness == Harness::Claude {
        (
            crate::memory::read_dir_files(&crate::memory::memory_dir(&row.repo)).len(),
            memory_clashes(
                &crate::memory::memory_dir(&row.repo),
                &crate::memory::memory_dir(&new_repo),
            ),
        )
    } else {
        (0, 0)
    };
    Ok(Plan {
        from: name.to_owned(),
        to,
        old_repo: row.repo.to_string_lossy().into_owned(),
        new_repo: new_repo.to_string_lossy().into_owned(),
        harness: row.harness,
        memory_files,
        memory_clashes,
        dirty,
        live,
        warnings,
        blockers,
    })
}

fn copy_dir(src: &Path, dst: &Path) -> Result<usize> {
    let mut n = 0;
    if !src.is_dir() {
        return Ok(0);
    }
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let p = e.path();
        let t = dst.join(e.file_name());
        let ft = e.file_type()?;
        if ft.is_dir() {
            n += copy_dir(&p, &t)?;
        } else if ft.is_file() {
            std::fs::copy(&p, &t)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Files `carry_memory` would put beside a namesake: the same name in
/// both folders, other bytes.
fn memory_clashes(old: &Path, new: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(old) else {
        return 0;
    };
    rd.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| {
            let dst = new.join(e.file_name());
            dst.is_file() && std::fs::read(e.path()).ok() != std::fs::read(&dst).ok()
        })
        .count()
}

/// Copy memory, keeping both where the target already holds a different
/// file. Returns (copied, kept beside).
fn carry_memory(old: &Path, new: &Path, from_handle: &str) -> Result<(usize, Vec<String>)> {
    let mut n = 0;
    let mut beside = Vec::new();
    if !old.is_dir() {
        return Ok((0, beside));
    }
    std::fs::create_dir_all(new)?;
    for e in std::fs::read_dir(old)? {
        let e = e?;
        if !e.file_type()?.is_file() {
            continue;
        }
        let src = e.path();
        let mut dst = new.join(e.file_name());
        if dst.exists() {
            if std::fs::read(&src)? == std::fs::read(&dst)? {
                continue;
            }
            let stem = src
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let ext = src
                .extension()
                .map(|x| format!(".{}", x.to_string_lossy()))
                .unwrap_or_default();
            dst = new.join(format!("{stem}.from-{from_handle}{ext}"));
            beside.push(dst.to_string_lossy().into_owned());
        }
        std::fs::copy(&src, &dst)?;
        n += 1;
    }
    Ok((n, beside))
}

/// What the agent reads at its next turn.
pub fn moved_text(old_repo: &str, new_repo: &str) -> String {
    format!(
        "You moved from the repo {old_repo} to {new_repo}. Your working folder is now {new_repo}. \
Paths in earlier messages are in {old_repo}, not relative to the new folder; you can still read \
them there. Uncommitted changes in the old repo stayed there."
    )
}

/// Move `name` to `new_repo` on this node. `memory`: carry the agent's
/// memory (Claude) to the new repo, or start it clean there.
pub async fn run(
    node: &Node,
    name: &str,
    new_repo: &Path,
    memory: bool,
    as_name: Option<&str>,
) -> Result<Value> {
    let inner = node.inner.clone();
    let p = plan(&inner, name, new_repo, as_name)?;
    if let Some(b) = p.blockers.first() {
        bail!("{b}");
    }
    let row = node.agent_row(name)?;
    let sid = row
        .session_id
        .clone()
        .ok_or_else(|| anyhow!("@{name} has no session"))?;
    let old_repo = row.repo.clone();
    let new_repo = PathBuf::from(&p.new_repo);
    let handle = p.to.split('@').nth(1).unwrap_or_default().to_owned();
    let old_handle = row.channel.clone();
    let was_live = inner.live(name).is_some();
    if was_live {
        node.shutdown_agent(name).await?;
        // Let the process close its transcript.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    // From here, a failure starts the session again where it was.
    let inner_r = inner.clone();
    let restore = |why: anyhow::Error| {
        let inner = inner_r.clone();
        let node = Node {
            inner: inner.clone(),
        };
        let name = name.to_owned();
        async move {
            if was_live {
                let _ = inner.store.set_agent_live(&name, true);
                let _ = node
                    .revive_agent(&name, true, Some("in_place".into()))
                    .await;
                anyhow!("{why:#}; @{name} was started again in its old repo")
            } else {
                why
            }
        }
    };
    // 1. The files the runtime needs in the new folder.
    let mut copied = 0usize;
    let mut beside = Vec::new();
    if row.harness == Harness::Claude {
        let root = aspen_claude::transcript::claude_home().join("projects");
        let from = root.join(aspen_claude::transcript::project_slug(&old_repo));
        let to = root.join(aspen_claude::transcript::project_slug(&new_repo));
        let mut step = || -> Result<()> {
            std::fs::create_dir_all(&to)?;
            let t = format!("{sid}.jsonl");
            std::fs::copy(from.join(&t), to.join(&t))?;
            copied += 1;
            copied += copy_dir(&from.join(&sid), &to.join(&sid))?;
            if memory {
                let (n, b) = carry_memory(
                    &crate::memory::memory_dir(&old_repo),
                    &crate::memory::memory_dir(&new_repo),
                    &old_handle,
                )?;
                copied += n;
                beside = b;
            }
            Ok(())
        };
        if let Err(e) = step() {
            return Err(restore(e.context("copying the session to the new folder")).await);
        }
    }
    // 2. The new address. Claude may read the old repo (an added folder).
    let mut extra = row.extra_args.clone().unwrap_or_default();
    if row.harness == Harness::Claude {
        let add = format!(
            "--add-dir {}",
            shell_words::quote(&old_repo.to_string_lossy())
        );
        if !extra.contains(&add) {
            extra = format!("{} {add}", extra.trim()).trim().to_owned();
        }
    }
    let to = p.to.clone();
    let reg = inner.store.register_agent(
        &to,
        &new_repo,
        &handle,
        &sid,
        row.charter.as_deref(),
        Some(&extra).filter(|e| !e.is_empty()).map(|s| s.as_str()),
        row.harness,
    );
    if let Err(e) = reg {
        return Err(restore(e.context("registering the agent in the new repo")).await);
    }
    if let Some(t) = &row.title {
        let _ = inner.store.set_agent_title(&to, Some(t));
    }
    for b in inner.store.bookmarks(name).unwrap_or_default() {
        let _ = inner.store.add_bookmark(
            &to,
            &b.session_id,
            b.message_uuid.as_deref(),
            b.label.as_deref(),
            &b.reason,
        );
    }
    // 3. The old repo stays readable from the console.
    if let Err(e) = node.set_served_root(&to, &old_repo.to_string_lossy(), "agent", true) {
        tracing::warn!(agent = %to, err = %e, "the old repo isn't a served folder");
    }
    // 4. The old address points here; waiting messages follow; the
    //    project keeps it at its new address.
    let me = inner.node_name();
    let bare_new = to.clone();
    if let Err(e) = node.session_moved(name, &me, &bare_new) {
        let _ = inner.store.delete_agent_row(&to);
        return Err(restore(e.context("marking the old address")).await);
    }
    // 5. Tell the agent, at its next turn.
    let text = moved_text(&old_repo.to_string_lossy(), &new_repo.to_string_lossy());
    if inner
        .store
        .insert_message(
            "operator",
            &to,
            &format!("@{}", crate::addr::bare(&to)),
            "ambient",
            &text,
            None,
            None,
            None,
        )
        .is_ok()
    {
        inner.tick_delivery(&to);
    }
    let _ = inner.store.record_event(
        &to,
        "moved_repo",
        json!({ "from": name, "old_repo": old_repo, "new_repo": new_repo, "memory": memory, "files": copied }),
    );
    // 6. Start it again if it was running.
    let revive_note = if was_live {
        let _ = inner.store.set_agent_live(&to, true);
        match node.revive_agent(&to, true, Some("in_place".into())).await {
            Ok(_) => None,
            Err(e) => Some(format!("moved, but not started: {e:#}")),
        }
    } else {
        None
    };
    Ok(json!({
        "name": to,
        "from": name,
        "node": me,
        "repo": new_repo,
        "old_repo": old_repo,
        "session_id": sid,
        "files": copied,
        "memory": memory,
        "memory_kept_beside": beside,
        "warnings": p.warnings,
        "revived": was_live && revive_note.is_none(),
        "revive_note": revive_note,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_keeps_both_when_they_differ() {
        let t = std::env::temp_dir().join(format!("aspen-repomove-{}", std::process::id()));
        let (a, b) = (t.join("a"), t.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("MEMORY.md"), "old").unwrap();
        std::fs::write(a.join("same.md"), "x").unwrap();
        std::fs::write(b.join("MEMORY.md"), "new").unwrap();
        std::fs::write(b.join("same.md"), "x").unwrap();
        let clashes = memory_clashes(&a, &b);
        let (n, beside) = carry_memory(&a, &b, "hub").unwrap();
        assert_eq!(clashes, beside.len());
        assert_eq!(n, 1);
        assert_eq!(std::fs::read_to_string(b.join("MEMORY.md")).unwrap(), "new");
        assert_eq!(
            std::fs::read_to_string(b.join("MEMORY.from-hub.md")).unwrap(),
            "old"
        );
        assert_eq!(beside.len(), 1);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn the_agent_hears_where_its_old_paths_are() {
        let s = moved_text("/src/hub", "/src/grove");
        assert!(s.contains("working folder is now /src/grove"));
        assert!(s.contains("Paths in earlier messages are in /src/hub"));
    }
}
