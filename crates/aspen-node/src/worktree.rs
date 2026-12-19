//! Worktrees made for a new agent (PROPOSALS-2026-12-F, F5): a sibling
//! folder `<parent>/<repo>-worktrees/<repo>-<name>` checked out on its own
//! branch, so the agent's edits stay off the operator's checkout. The node
//! registers the folder as a repo of its own; removing it is refused while
//! agents run there or it has uncommitted work.

use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};

use crate::gitstate::quiet_command;

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = quiet_command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A folder-safe form of a name: letters, digits, `-`, `_`, `.`.
fn slug(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    out.trim_matches(|c| c == '-' || c == '.').to_string()
}

/// Where the worktree for `name` in `repo` goes.
pub fn folder_for(repo: &Path, name: &str) -> Result<PathBuf> {
    let repo_name = repo
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow!("{} has no folder name", repo.display()))?;
    let parent = repo
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent folder", repo.display()))?;
    let n = slug(name);
    if n.is_empty() {
        bail!("name '{name}' has no letters or digits to name a folder with");
    }
    Ok(parent
        .join(format!("{repo_name}-worktrees"))
        .join(format!("{repo_name}-{n}")))
}

/// Whether `dir` is a linked worktree (not a main checkout).
pub fn is_worktree(dir: &Path) -> bool {
    dir.join(".git").is_file()
}

/// Make (or reuse) the worktree for `name`. A new branch `branch` is
/// created from HEAD unless one by that name exists, which is checked out.
pub fn add(repo: &Path, name: &str, branch: &str) -> Result<PathBuf> {
    let branch = branch.trim();
    if branch.is_empty() || branch.starts_with('-') {
        bail!("branch name '{branch}' is not valid");
    }
    git(repo, &["check-ref-format", "--branch", branch])
        .map_err(|_| anyhow!("branch name '{branch}' is not valid"))?;
    let folder = folder_for(repo, name)?;
    if folder.exists() {
        if is_worktree(&folder) {
            return Ok(folder);
        }
        bail!("{} already exists and is not a worktree", folder.display());
    }
    if let Some(p) = folder.parent() {
        std::fs::create_dir_all(p).with_context(|| format!("creating {}", p.display()))?;
    }
    let f = folder.to_string_lossy().to_string();
    let exists = git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .is_ok();
    if exists {
        git(repo, &["worktree", "add", &f, branch])?;
    } else {
        git(repo, &["worktree", "add", "-b", branch, &f])?;
    }
    Ok(folder)
}

/// Remove a worktree. Refused when it isn't one or has uncommitted work;
/// the branch is kept.
pub fn remove(dir: &Path) -> Result<()> {
    if !is_worktree(dir) {
        bail!("{} is not a linked worktree", dir.display());
    }
    if !git(dir, &["status", "--porcelain"])?.is_empty() {
        bail!(
            "{} has uncommitted changes; commit or discard them first",
            dir.display()
        );
    }
    // Run from the main checkout: git refuses to remove the cwd's worktree.
    let common = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let main = Path::new(&common)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| dir.to_path_buf());
    git(&main, &["worktree", "remove", &dir.to_string_lossy()])?;
    // The `<repo>-worktrees` folder goes too once nothing else is in it.
    if let Some(p) = dir.parent() {
        let _ = std::fs::remove_dir(p);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) {
        let ok = quiet_command("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            ok.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&ok.stderr)
        );
    }

    #[test]
    fn folder_names_are_siblings() {
        let f = folder_for(Path::new("/src/hub"), "fix auth@hub").unwrap();
        assert_eq!(f, Path::new("/src/hub-worktrees/hub-fix-auth-hub"));
        assert!(folder_for(Path::new("/src/hub"), "@@").is_err());
    }

    #[test]
    fn add_reuse_and_remove() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("r");
        std::fs::create_dir(&repo).unwrap();
        run(&repo, &["init", "-q", "-b", "main"]);
        run(
            &repo,
            &[
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "one",
            ],
        );
        let wt = add(&repo, "wren", "aspen/wren").unwrap();
        assert!(is_worktree(&wt));
        assert_eq!(
            git(&wt, &["branch", "--show-current"]).unwrap(),
            "aspen/wren"
        );
        // Asking again reuses it.
        assert_eq!(add(&repo, "wren", "aspen/wren").unwrap(), wt);
        assert!(add(&repo, "x", "-bad").is_err());
        // Dirty: refused; clean: removed, branch kept.
        std::fs::write(wt.join("f.txt"), "x").unwrap();
        assert!(remove(&wt).is_err());
        std::fs::remove_file(wt.join("f.txt")).unwrap();
        remove(&wt).unwrap();
        assert!(!wt.exists());
        assert!(!wt.parent().unwrap().exists());
        assert!(git(&repo, &["rev-parse", "--verify", "refs/heads/aspen/wren"]).is_ok());
        assert!(remove(&repo).is_err());
    }
}
