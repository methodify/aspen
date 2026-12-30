//! Repo git state for the fleet view: branch, dirty count, ahead/behind.
//! Checked in the background, because git status can be slow on big trees,
//! and only for the folders that something shows (w-175d). A folder whose
//! check is slow is checked less often, and so is every folder while the
//! machine is busy.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, serde::Serialize)]
pub struct GitState {
    pub branch: Option<String>,
    pub dirty: u32,
    pub ahead: u32,
    pub behind: u32,
    pub checked_at: f64,
}

/// The least time between two checks of a folder.
const EVERY: Duration = Duration::from_secs(30);
/// The same while the machine is busy.
const EVERY_BUSY: Duration = Duration::from_secs(120);
/// The most, however long a check takes.
const EVERY_MOST: Duration = Duration::from_secs(300);
/// A check takes at most this share of the time: one in a hundred.
const SHARE: u32 = 100;
/// The machine is busy when its processors are, in percent.
const BUSY_CPU: f64 = 80.0;
/// How long a folder is kept current after something last showed it.
const SHOWN_FOR: Duration = Duration::from_secs(60);

/// A folder that something has shown.
struct Entry {
    state: Option<GitState>,
    shown: Instant,
    /// When to check it again; None is now.
    next: Option<Instant>,
}

static CACHE: OnceLock<Mutex<HashMap<PathBuf, Entry>>> = OnceLock::new();
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

fn cache() -> &'static Mutex<HashMap<PathBuf, Entry>> {
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The last reading, for something that shows it. Asking is what keeps a
/// folder current: one that nobody shows isn't checked. The first answer
/// can be None, or as old as the last time it was shown; the next has the
/// new reading.
pub fn shown(path: &Path) -> Option<GitState> {
    let now = Instant::now();
    let mut c = cache().lock().unwrap();
    let e = c.entry(path.to_owned()).or_insert(Entry {
        state: None,
        shown: now,
        next: None,
    });
    e.shown = now;
    if e.next.is_none_or(|t| t <= now) {
        WAKE.notify_one();
    }
    e.state.clone()
}

/// The last reading, without asking for a new one.
pub fn last(path: &Path) -> Option<GitState> {
    cache().lock().unwrap().get(path)?.state.clone()
}

/// A reading taken now, for a decision that rests on it. It waits for git.
pub fn fresh(path: &Path) -> Option<GitState> {
    let multi = tokio::runtime::Handle::try_current()
        .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
    if multi {
        tokio::task::block_in_place(|| probe(path))
    } else {
        probe(path)
    }
}

/// How long to leave a folder after a check that took `took`.
fn pause(took: Duration, busy: bool) -> Duration {
    let least = if busy { EVERY_BUSY } else { EVERY };
    (took * SHARE).clamp(least, EVERY_MOST)
}

/// Whether `path` is in a git repository, told without starting git: on
/// Windows a start costs as much as the check does.
fn in_repo(path: &Path) -> bool {
    path.ancestors().any(|d| d.join(".git").exists())
}

/// The folders to check now. Those nothing has shown for a while wait
/// until something does.
fn due(c: &HashMap<PathBuf, Entry>, now: Instant) -> Vec<PathBuf> {
    c.iter()
        .filter(|(_, e)| now.duration_since(e.shown) < SHOWN_FOR)
        .filter(|(_, e)| e.next.is_none_or(|t| t <= now))
        .map(|(p, _)| p.clone())
        .collect()
}

/// A child process the daemon runs quietly. On Windows a detached daemon
/// has no console, so every child would pop a console window of its own
/// (a dozen repos → a dozen flashes every refresh) unless suppressed.
pub fn quiet_command(program: &str) -> std::process::Command {
    aspen_core::quiet_command(program)
}

/// Blocking probe. `git status --porcelain=v2 --branch`. It takes no lock:
/// git would otherwise lock the index to store what it learned, and a git
/// command that someone runs meanwhile fails.
fn probe(path: &Path) -> Option<GitState> {
    if !in_repo(path) {
        return None;
    }
    let out = quiet_command("git")
        .args(["--no-optional-locks", "-C"])
        .arg(path)
        .args([
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=normal",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut st = GitState {
        branch: None,
        dirty: 0,
        ahead: 0,
        behind: 0,
        checked_at: crate::store::now_epoch(),
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            st.branch = Some(rest.trim().to_owned()).filter(|b| b != "(detached)");
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            for tok in rest.split_whitespace() {
                if let Some(n) = tok.strip_prefix('+') {
                    st.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = tok.strip_prefix('-') {
                    st.behind = n.parse().unwrap_or(0);
                }
            }
        } else if !line.starts_with('#') && !line.is_empty() {
            st.dirty += 1;
        }
    }
    Some(st)
}

/// Check the folders that something shows, each when it's due.
pub fn spawn_refresher(inner: Arc<crate::node::NodeInner>) {
    tokio::spawn(async move {
        loop {
            let paths = due(&cache().lock().unwrap(), Instant::now());
            for p in paths {
                let asked = p.clone();
                let began = Instant::now();
                let state = tokio::task::spawn_blocking(move || probe(&asked))
                    .await
                    .unwrap_or_default();
                let busy = inner
                    .host
                    .latest(&inner.node_name())
                    .is_some_and(|h| h.cpu >= BUSY_CPU);
                let next = Instant::now() + pause(began.elapsed(), busy);
                if let Some(e) = cache().lock().unwrap().get_mut(&p) {
                    e.state = state;
                    e.next = Some(next);
                }
            }
            // Something shows a folder that's due, which it does again and
            // again while it's on screen.
            WAKE.notified().await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        assert!(quiet_command("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap()
            .status
            .success());
    }

    #[test]
    fn a_slow_check_or_a_busy_machine_waits_longer() {
        let ms = Duration::from_millis;
        assert_eq!(pause(ms(80), false), EVERY);
        assert_eq!(pause(ms(80), true), EVERY_BUSY);
        assert_eq!(pause(ms(1000), false), Duration::from_secs(100));
        assert_eq!(pause(ms(3600), true), EVERY_MOST);
    }

    #[test]
    fn only_a_folder_that_is_shown_and_due_is_checked() {
        let now = Instant::now() + Duration::from_secs(1000);
        let ago = |s| now - Duration::from_secs(s);
        let e = |shown, next| Entry {
            state: None,
            shown,
            next,
        };
        let c = HashMap::from([
            ("new".into(), e(now, None)),
            ("due".into(), e(ago(5), Some(ago(1)))),
            ("early".into(), e(now, Some(now + EVERY))),
            ("unseen".into(), e(ago(90), Some(ago(60)))),
        ]);
        let mut d = due(&c, now);
        d.sort();
        assert_eq!(d, [PathBuf::from("due"), PathBuf::from("new")]);
    }

    #[test]
    fn a_check_reads_the_changes_and_leaves_the_index() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path();
        assert!(fresh(dir).is_none(), "not a repository");
        git(dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a"), "one").unwrap();
        git(dir, &["add", "a"]);
        let index = || std::fs::read(dir.join(".git/index")).unwrap();
        // The same content with another time: git would store the new time.
        std::fs::write(dir.join("a"), "one").unwrap();
        let before = index();
        std::fs::create_dir(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/b"), "two").unwrap();
        let s = fresh(&dir.join("sub")).unwrap();
        assert_eq!((s.branch.as_deref(), s.dirty), (Some("main"), 2));
        assert_eq!(index(), before);
    }
}
