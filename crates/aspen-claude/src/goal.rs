//! A session's goal (Claude Code's `/goal`), read from its transcript.
//!
//! Claude Code writes every goal change as an attachment of type
//! `goal_status`:
//!
//! - `/goal <condition>`: `{met: false, sentinel: true, condition}`
//! - each Stop-hook check: `{met: false, condition, reason}`
//! - the goal met: `{met: true, condition, reason, iterations, durationMs, tokens}`
//! - `/goal clear`: `{met: true, sentinel: true, condition}`
//!
//! A goal is active while the latest entry says `met: false`. A goal keeps
//! its turn from ending, so the node reads this on a timer, not only at
//! turn ends; the reader keeps its place per transcript and reads only
//! what was added since.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Goal {
    /// The goal's text, as given to `/goal`.
    pub condition: String,
    /// The latest entry says not met.
    pub active: bool,
    /// When it was set (the transcript's ISO timestamp).
    pub set_at: Option<String>,
    /// Stop-hook checks since it was set.
    pub checks: u32,
    /// The last check's reason, and when.
    pub last_reason: Option<String>,
    pub last_check_at: Option<String>,
    /// How it ended: "met" or "cleared"; None while active.
    pub ended: Option<String>,
    pub ended_at: Option<String>,
    /// From the met entry.
    pub duration_ms: Option<u64>,
    pub tokens: Option<u64>,
    pub iterations: Option<u64>,
}

/// Fold one transcript line into the goal. Lines without a `goal_status`
/// attachment leave it as it is.
pub fn apply_line(goal: &mut Option<Goal>, line: &str) {
    if !line.contains("goal_status") {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return;
    };
    let Some(a) = v.get("attachment").filter(|a| a["type"] == "goal_status") else {
        return;
    };
    let ts = v
        .get("timestamp")
        .and_then(|t| t.as_str())
        .map(str::to_owned);
    let condition = a["condition"].as_str().unwrap_or("").to_owned();
    let met = a["met"].as_bool().unwrap_or(false);
    let sentinel = a["sentinel"].as_bool().unwrap_or(false);
    let reason = a["reason"].as_str().map(str::to_owned);
    match (met, sentinel) {
        // Claude Code writes the set entry again after a compaction: the
        // same goal, still active, keeps when it was set and its checks.
        (false, true)
            if goal
                .as_ref()
                .is_some_and(|g| g.active && g.condition == condition) => {}
        // Set (a new goal replaces any before it).
        (false, true) => {
            *goal = Some(Goal {
                condition,
                active: true,
                set_at: ts,
                ..Default::default()
            });
        }
        // A check that said not yet.
        (false, false) => {
            let g = goal.get_or_insert_with(|| Goal {
                condition: condition.clone(),
                active: true,
                ..Default::default()
            });
            g.condition = condition;
            g.active = true;
            g.ended = None;
            g.ended_at = None;
            g.checks += 1;
            g.last_reason = reason;
            g.last_check_at = ts;
        }
        // Met, or cleared.
        (true, _) => {
            let g = goal.get_or_insert_with(|| Goal {
                condition: condition.clone(),
                ..Default::default()
            });
            g.condition = condition;
            g.active = false;
            g.ended = Some(if sentinel { "cleared" } else { "met" }.into());
            g.ended_at = ts.clone();
            if !sentinel {
                g.checks += 1;
                g.last_reason = reason;
                g.last_check_at = ts;
                g.duration_ms = a["durationMs"].as_u64();
                g.tokens = a["tokens"].as_u64();
                g.iterations = a["iterations"].as_u64();
            }
        }
    }
}

struct Place {
    offset: u64,
    /// A line cut off at the end of the last read.
    partial: String,
    goal: Option<Goal>,
}

fn places() -> &'static Mutex<std::collections::HashMap<PathBuf, Place>> {
    static P: OnceLock<Mutex<std::collections::HashMap<PathBuf, Place>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// The goal in a transcript file, reading only what was added since the
/// last call for the same file.
pub fn goal_in(path: &Path) -> Option<Goal> {
    let mut map = places().lock().unwrap();
    let place = map.entry(path.to_owned()).or_insert(Place {
        offset: 0,
        partial: String::new(),
        goal: None,
    });
    let Ok(mut f) = std::fs::File::open(path) else {
        return place.goal.clone();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len < place.offset {
        // Rewritten from the start: read it again.
        place.offset = 0;
        place.partial.clear();
        place.goal = None;
    }
    if len > place.offset && f.seek(SeekFrom::Start(place.offset)).is_ok() {
        let mut buf = Vec::with_capacity((len - place.offset) as usize);
        if f.take(len - place.offset).read_to_end(&mut buf).is_ok() {
            place.offset += buf.len() as u64;
            let mut text = std::mem::take(&mut place.partial);
            text.push_str(&String::from_utf8_lossy(&buf));
            let complete = text.ends_with('\n');
            let mut lines: Vec<&str> = text.split('\n').collect();
            if !complete {
                place.partial = lines.pop().unwrap_or("").to_owned();
            }
            for l in lines {
                apply_line(&mut place.goal, l);
            }
        }
    }
    if map.len() > 128 {
        let victim = map.keys().find(|k| k.as_path() != path).cloned();
        if let Some(k) = victim {
            map.remove(&k);
        }
    }
    map.get(path).and_then(|p| p.goal.clone())
}

/// The goal of a Claude session, by repo and session id.
pub fn goal(project_path: &Path, session_id: &str) -> Option<Goal> {
    goal_in(&crate::transcript::transcript_path(
        project_path,
        session_id,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(ts: &str, a: &str) -> String {
        format!(
            r#"{{"type":"attachment","timestamp":"{ts}","attachment":{{"type":"goal_status",{a}}}}}"#
        )
    }

    #[test]
    fn set_check_met() {
        let mut g = None;
        apply_line(
            &mut g,
            &line("t1", r#""met":false,"sentinel":true,"condition":"ship it""#),
        );
        assert_eq!(g.as_ref().map(|g| (g.active, g.checks)), Some((true, 0)));
        apply_line(
            &mut g,
            &line(
                "t2",
                r#""met":false,"condition":"ship it","reason":"not yet""#,
            ),
        );
        apply_line(
            &mut g,
            r#"{"type":"user","message":{"content":"goal_status is a word here"}}"#,
        );
        let x = g.clone().unwrap();
        assert!(x.active);
        assert_eq!(x.checks, 1);
        assert_eq!(x.last_reason.as_deref(), Some("not yet"));
        apply_line(
            &mut g,
            &line(
                "t3",
                r#""met":true,"condition":"ship it","reason":"done","iterations":1,"durationMs":5000,"tokens":99"#,
            ),
        );
        let x = g.unwrap();
        assert!(!x.active);
        assert_eq!(x.ended.as_deref(), Some("met"));
        assert_eq!(
            (x.duration_ms, x.tokens, x.checks),
            (Some(5000), Some(99), 2)
        );
        assert_eq!(x.set_at.as_deref(), Some("t1"));
    }

    #[test]
    fn a_compaction_repeats_the_set_entry() {
        let mut g = None;
        apply_line(
            &mut g,
            &line("t1", r#""met":false,"sentinel":true,"condition":"a""#),
        );
        apply_line(
            &mut g,
            &line("t2", r#""met":false,"condition":"a","reason":"no""#),
        );
        apply_line(
            &mut g,
            &line("t3", r#""met":false,"sentinel":true,"condition":"a""#),
        );
        let x = g.unwrap();
        assert_eq!((x.set_at.as_deref(), x.checks), (Some("t1"), 1));
    }

    #[test]
    fn clear_and_a_new_goal() {
        let mut g = None;
        apply_line(
            &mut g,
            &line("t1", r#""met":false,"sentinel":true,"condition":"a""#),
        );
        apply_line(
            &mut g,
            &line("t2", r#""met":true,"sentinel":true,"condition":"a""#),
        );
        assert_eq!(
            g.as_ref().and_then(|g| g.ended.clone()).as_deref(),
            Some("cleared")
        );
        apply_line(
            &mut g,
            &line("t3", r#""met":false,"sentinel":true,"condition":"b""#),
        );
        let x = g.unwrap();
        assert!(x.active);
        assert_eq!(x.condition, "b");
        assert_eq!(x.ended, None);
    }

    #[test]
    fn reads_only_what_was_added() {
        let dir = std::env::temp_dir().join(format!("aspen-goal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.jsonl");
        std::fs::write(
            &p,
            format!(
                "{}\n",
                line("t1", r#""met":false,"sentinel":true,"condition":"c""#)
            ),
        )
        .unwrap();
        assert!(goal_in(&p).unwrap().active);
        // A half-written line, then the rest of it.
        let full = line("t2", r#""met":true,"condition":"c","reason":"ok""#);
        let (a, b) = full.split_at(20);
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        use std::io::Write;
        write!(f, "{a}").unwrap();
        assert!(goal_in(&p).unwrap().active);
        writeln!(f, "{b}").unwrap();
        let g = goal_in(&p).unwrap();
        assert_eq!(g.ended.as_deref(), Some("met"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod real_file {
    /// `ASPEN_GOAL_FILE=<transcript> cargo test -p aspen-claude real_transcript -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_transcript() {
        let p = std::env::var("ASPEN_GOAL_FILE").expect("ASPEN_GOAL_FILE");
        let t = std::time::Instant::now();
        let g = super::goal_in(std::path::Path::new(&p));
        println!("{:?} in {:?}", g, t.elapsed());
        let t = std::time::Instant::now();
        let _ = super::goal_in(std::path::Path::new(&p));
        println!("second read in {:?}", t.elapsed());
    }
}
