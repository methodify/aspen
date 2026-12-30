//! The Changes view (PROPOSALS-2026-12-F §F4): a repo's changes as git
//! sees them, read-only. Two sources: what is uncommitted (against HEAD,
//! new files included), and the branch against its base (the merge base
//! with the default branch). Diffs load one file at a time, capped, so a
//! big change doesn't fill the relay. Every git call goes through
//! `quiet_command`.

use std::path::Path;

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

/// The most of one file's diff sent at once.
const DIFF_CAP: usize = 512 * 1024;
/// The most files listed.
const LIST_CAP: usize = 2000;

pub(crate) fn git(repo: &Path, args: &[&str]) -> Result<std::process::Output> {
    let out = crate::gitstate::quiet_command("git")
        .args(["--no-optional-locks", "-C"])
        .arg(repo)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| anyhow!("git: {e}"))?;
    Ok(out)
}

pub(crate) fn git_ok(repo: &Path, args: &[&str]) -> Result<String> {
    let out = git(repo, args)?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!("git {}: {}", args.join(" "), err.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The default branch to compare a branch with: origin's HEAD, else a
/// local `main` or `master`.
fn default_branch(repo: &Path) -> Option<String> {
    if let Ok(s) = git_ok(
        repo,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
    ) {
        let r = s.trim().trim_start_matches("refs/remotes/").to_owned();
        if !r.is_empty() {
            return Some(r);
        }
    }
    ["main", "master"]
        .iter()
        .find(|b| git_ok(repo, &["rev-parse", "--verify", "--quiet", b]).is_ok())
        .map(|b| (*b).to_owned())
}

/// The base a branch is compared with: the merge base of HEAD and the
/// default branch, and that branch's name.
fn branch_base(repo: &Path) -> Result<(String, String)> {
    let def = default_branch(repo).ok_or_else(|| {
        anyhow!("no default branch (origin/HEAD, main or master) to compare with")
    })?;
    let base = git_ok(repo, &["merge-base", "HEAD", &def])?
        .trim()
        .to_owned();
    Ok((base, def))
}

/// Parse `git diff --numstat -z` into path → (added, deleted, binary).
fn numstat(text: &str) -> std::collections::HashMap<String, (u64, u64, bool)> {
    let mut m = std::collections::HashMap::new();
    let mut parts = text.split('\0').peekable();
    while let Some(head) = parts.next() {
        if head.is_empty() {
            continue;
        }
        let mut f = head.splitn(3, '\t');
        let (a, d, p) = (
            f.next().unwrap_or(""),
            f.next().unwrap_or(""),
            f.next().unwrap_or(""),
        );
        let bin = a == "-" || d == "-";
        let (a, d) = (a.parse().unwrap_or(0), d.parse().unwrap_or(0));
        // A rename: the path is empty and the old and new names follow.
        let path = if p.is_empty() {
            let _old = parts.next();
            parts.next().unwrap_or("").to_owned()
        } else {
            p.to_owned()
        };
        m.insert(path, (a, d, bin));
    }
    m
}

/// Parse `git diff --name-status -z` into (status, path, old path).
fn name_status(text: &str) -> Vec<(String, String, Option<String>)> {
    let mut out = Vec::new();
    let mut parts = text.split('\0').filter(|s| !s.is_empty());
    while let Some(st) = parts.next() {
        let code = st.chars().next().unwrap_or('M').to_string();
        if code == "R" || code == "C" {
            let old = parts.next().unwrap_or("").to_owned();
            let new = parts.next().unwrap_or("").to_owned();
            out.push((code, new, Some(old)));
        } else {
            let p = parts.next().unwrap_or("").to_owned();
            out.push((code, p, None));
        }
    }
    out
}

fn lines_of(path: &Path) -> (u64, bool) {
    match std::fs::read(path) {
        Ok(b) if b.len() > 8 * 1024 * 1024 => (0, true),
        Ok(b) => {
            if b.iter().take(8000).any(|c| *c == 0) {
                (0, true)
            } else {
                (b.iter().filter(|c| **c == b'\n').count() as u64, false)
            }
        }
        Err(_) => (0, false),
    }
}

/// The changed files: `source` is `uncommitted` or `branch`.
pub fn list(repo: &Path, source: &str) -> Result<Value> {
    let branch = git_ok(repo, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_owned())
        .ok();
    let has_head = git_ok(repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok();
    let mut files: Vec<Value> = Vec::new();
    let mut base_name: Option<String> = None;
    match source {
        "uncommitted" => {
            let against = if has_head { "HEAD" } else { "--cached" };
            let ns = git_ok(repo, &["diff", against, "--name-status", "-z", "-M"])?;
            let counts = numstat(&git_ok(repo, &["diff", against, "--numstat", "-z", "-M"])?);
            for (st, p, old) in name_status(&ns) {
                let (a, d, bin) = counts.get(&p).copied().unwrap_or((0, 0, false));
                files.push(json!({ "path": p, "status": st, "old_path": old, "added": a, "deleted": d, "binary": bin }));
            }
            let untracked = git_ok(repo, &["ls-files", "--others", "--exclude-standard", "-z"])?;
            for p in untracked.split('\0').filter(|s| !s.is_empty()) {
                let (a, bin) = lines_of(&repo.join(p));
                files.push(
                    json!({ "path": p, "status": "?", "added": a, "deleted": 0, "binary": bin }),
                );
            }
        }
        "branch" => {
            let (base, def) = branch_base(repo)?;
            base_name = Some(def);
            let range = format!("{base}...HEAD");
            let ns = git_ok(repo, &["diff", &range, "--name-status", "-z", "-M"])?;
            let counts = numstat(&git_ok(repo, &["diff", &range, "--numstat", "-z", "-M"])?);
            for (st, p, old) in name_status(&ns) {
                let (a, d, bin) = counts.get(&p).copied().unwrap_or((0, 0, false));
                files.push(json!({ "path": p, "status": st, "old_path": old, "added": a, "deleted": d, "binary": bin }));
            }
        }
        other => return Err(anyhow!("unknown source '{other}': uncommitted or branch")),
    }
    let total = files.len();
    files.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    files.truncate(LIST_CAP);
    Ok(json!({
        "source": source,
        "branch": branch,
        "base": base_name,
        "files": files,
        "total": total,
    }))
}

/// One file's unified diff, capped.
pub fn diff(repo: &Path, source: &str, path: &str) -> Result<Value> {
    let p = Path::new(path);
    if path.is_empty()
        || p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(anyhow!("a path inside the repo, please"));
    }
    let out = match source {
        "uncommitted" => {
            let tracked = git(repo, &["ls-files", "--error-unmatch", "--", path])?
                .status
                .success();
            let has_head = git_ok(repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok();
            if tracked || !repo.join(path).exists() {
                let against = if has_head { "HEAD" } else { "--cached" };
                git(repo, &["diff", against, "-M", "--", path])?
            } else {
                // A new file: the whole file as added (exit 1 is normal).
                let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
                git(repo, &["diff", "--no-index", "--", null, path])?
            }
        }
        "branch" => {
            let (base, _) = branch_base(repo)?;
            git(repo, &["diff", &format!("{base}...HEAD"), "-M", "--", path])?
        }
        other => return Err(anyhow!("unknown source '{other}'")),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let truncated = text.len() > DIFF_CAP;
    let mut cut = text.len().min(DIFF_CAP);
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    Ok(json!({
        "path": path,
        "source": source,
        "diff": &text[..cut],
        "truncated": truncated,
        "size": text.len(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) {
        let ok = crate::gitstate::quiet_command("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn lists_and_diffs_uncommitted_and_branch_changes() {
        let dir = std::env::temp_dir().join(format!("aspen-changes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        run(&dir, &["init", "-q", "-b", "main"]);
        run(&dir, &["config", "user.email", "t@example.com"]);
        run(&dir, &["config", "user.name", "t"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        run(&dir, &["add", "."]);
        run(&dir, &["commit", "-q", "-m", "a"]);
        run(&dir, &["checkout", "-q", "-b", "work"]);
        std::fs::write(dir.join("b.txt"), "bee\n").unwrap();
        run(&dir, &["add", "."]);
        run(&dir, &["commit", "-q", "-m", "b"]);
        std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
        std::fs::write(dir.join("new.txt"), "x\ny\n").unwrap();

        let u = list(&dir, "uncommitted").unwrap();
        let files = u["files"].as_array().unwrap();
        let by = |p: &str| files.iter().find(|f| f["path"] == p).cloned().unwrap();
        assert_eq!(by("a.txt")["status"], "M");
        assert_eq!(
            (
                by("a.txt")["added"].as_u64(),
                by("a.txt")["deleted"].as_u64()
            ),
            (Some(2), Some(1))
        );
        assert_eq!(by("new.txt")["status"], "?");
        assert_eq!(by("new.txt")["added"], 2);
        assert_eq!(u["branch"], "work");

        let b = list(&dir, "branch").unwrap();
        assert_eq!(b["base"], "main");
        let bf = b["files"].as_array().unwrap();
        assert_eq!(bf.len(), 1);
        assert_eq!(bf[0]["path"], "b.txt");
        assert_eq!(bf[0]["status"], "A");

        let d = diff(&dir, "uncommitted", "a.txt").unwrap();
        assert!(d["diff"].as_str().unwrap().contains("+TWO"));
        let n = diff(&dir, "uncommitted", "new.txt").unwrap();
        assert!(n["diff"].as_str().unwrap().contains("+y"));
        assert!(diff(&dir, "uncommitted", "../etc/passwd").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
