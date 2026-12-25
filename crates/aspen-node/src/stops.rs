//! When a node stops without being asked (w-560a). On Windows nothing else
//! starts it again, so `aspen up -d` leaves a small keeper beside it
//! (`aspen/src/keeper.rs`). The keeper writes what happened here, and the
//! node tells you when it's back.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::node::NodeInner;

/// Stops in this many seconds count together.
pub const WINDOW: f64 = 600.0;
/// So many of them, or so many tries after one, and the keeper gives up.
pub const TRIES: usize = 3;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Stop {
    /// When the keeper saw it (epoch seconds).
    pub at: f64,
    /// The log line that says why, when there's one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// How often the keeper tried to start the node again.
    #[serde(default)]
    pub tries: usize,
    #[serde(default)]
    pub gave_up: bool,
    /// The node has raised its notice.
    #[serde(default)]
    pub told: bool,
}

fn file(dir: &Path) -> PathBuf {
    dir.join("stops.json")
}

pub fn read(dir: &Path) -> Vec<Stop> {
    std::fs::read(file(dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Keeps the newest 20.
pub fn write(dir: &Path, stops: &[Stop]) {
    let new = &stops[stops.len().saturating_sub(20)..];
    if let Ok(b) = serde_json::to_vec(new) {
        let _ = aspen_core::wholefile::write(&file(dir), b);
    }
}

/// `aspen down` is stopping the node with this pid, by force if it must:
/// the keeper leaves it stopped.
pub fn ask(dir: &Path, pid: u32) {
    let _ = std::fs::write(dir.join("stop-asked"), pid.to_string());
}

pub fn asked(dir: &Path) -> Option<u32> {
    let t = std::fs::read_to_string(dir.join("stop-asked")).ok()?;
    t.trim().parse().ok()
}

/// A new node runs, or the stop didn't work.
pub fn forget_ask(dir: &Path) {
    let _ = std::fs::remove_file(dir.join("stop-asked"));
}

/// The newest line of the node's log that says why a process ended.
pub fn why(dir: &Path) -> Option<String> {
    crate::servicing::tail_log(dir, 40)
        .into_iter()
        .rev()
        .find(|l| {
            [
                "memory allocation of",
                "panicked at",
                "stack overflow",
                "fatal",
            ]
            .iter()
            .any(|k| l.contains(k))
        })
        .map(|l| l.trim().chars().take(300).collect())
}

/// At the node's start: a notice for each stop you haven't heard of.
pub fn tell(inner: &Arc<NodeInner>) {
    let Some(dir) = inner.data_dir.as_deref() else {
        return;
    };
    let mut stops = read(dir);
    if stops.iter().all(|s| s.told) {
        return;
    }
    for s in stops.iter_mut().filter(|s| !s.told) {
        let (title, body) = words(&inner.node_name(), s);
        let _ = inner.store.record_event(
            crate::servicing::NODE_AGENT,
            "node_stopped",
            serde_json::json!({ "at": s.at, "why": s.why, "tries": s.tries, "gave_up": s.gave_up }),
        );
        crate::notify::raise(
            inner,
            "",
            "node_stopped",
            &title,
            Some(&body),
            Some("/mesh?view=machines"),
        );
        s.told = true;
    }
    write(dir, &stops);
}

fn words(node: &str, s: &Stop) -> (String, String) {
    let at = crate::when::local_time(s.at as i64).unwrap_or_default();
    let title = format!("{node} stopped unexpectedly and is running again");
    let mut body = format!("It stopped at {at}.");
    if s.gave_up {
        body += " Aspen couldn't keep it running and stopped trying, until it was started again.";
    }
    if let Some(w) = &s.why {
        body += &format!(" Its log says: {w}");
    }
    (title, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_says_when_and_why() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(why(d.path()), None);
        std::fs::write(
            d.path().join("aspen.log"),
            "started\nmemory allocation of 3613598 bytes failed\nlast words\n",
        )
        .unwrap();
        let mut s = Stop {
            at: 1.0,
            why: why(d.path()),
            ..Default::default()
        };
        let (_, body) = words("anindor", &s);
        assert!(body.ends_with("Its log says: memory allocation of 3613598 bytes failed"));
        s.gave_up = true;
        assert!(words("anindor", &s).1.contains("stopped trying"));
        write(d.path(), &vec![s.clone(); 25]);
        assert_eq!(read(d.path()).len(), 20);
        ask(d.path(), 7);
        assert_eq!(asked(d.path()), Some(7));
        forget_ask(d.path());
        assert_eq!(asked(d.path()), None);
    }
}
