//! Start instructions that changed while an agent was stopped (w-7dfa).
//! Claude and Codex keep the instructions a session started with, and use
//! that copy when it resumes; the new ones count only after the next
//! compaction. So the node remembers what each agent's session has been
//! given, and when it resumes one with other instructions, sends the
//! difference: to Codex as a developer message in the thread, to Claude as
//! a message that waits for its next turn. Neither starts a turn.
//! agy takes the new instructions by itself.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

use aspen_core::Harness;
use serde::{Deserialize, Serialize};

use crate::node::NodeInner;

/// The most of each part in one message; the rest is a `bus_status` or
/// `project_get` away.
const PART_MAX: usize = 6000;

/// What an agent's session has been given.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Given {
    session: String,
    /// The runtime names the session later (a fork, and every new Codex
    /// session), so the next resume may name another than this.
    #[serde(default)]
    renamed: bool,
    text: String,
    at: f64,
}

static FILE: Mutex<()> = Mutex::new(());

fn path(inner: &NodeInner) -> Option<PathBuf> {
    inner.data_dir.as_ref().map(|d| d.join("instructions.json"))
}

/// An agent starts with `text`, in a new session or a resumed one. Keeps
/// it, and answers with the difference when the session has others.
pub fn started(
    inner: &NodeInner,
    agent: &str,
    harness: Harness,
    resume: Option<&str>,
    session: &str,
    fork: bool,
    text: &str,
) -> anyhow::Result<Option<String>> {
    let Some(p) = path(inner) else {
        return Ok(None);
    };
    let now = crate::store::now_epoch();
    let before = {
        let _g = FILE.lock().unwrap_or_else(|e| e.into_inner());
        let mut all: BTreeMap<String, Given> = std::fs::read(&p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let before = resume.and_then(|from| given(&all, agent, from).cloned());
        all.insert(
            agent.to_owned(),
            Given {
                session: session.to_owned(),
                renamed: fork || (resume.is_none() && harness == Harness::Codex),
                text: text.to_owned(),
                at: now,
            },
        );
        aspen_core::wholefile::write_private(&p, serde_json::to_vec_pretty(&all)?)?;
        before
    };
    let Some(before) = before.filter(|_| matches!(harness, Harness::Claude | Harness::Codex))
    else {
        return Ok(None);
    };
    // What a notice has told it already, or is about to.
    let told: Vec<String> = inner
        .store
        .messages_between(before.at, now, 5000)?
        .into_iter()
        .filter(|m| m.recipient == agent && m.sender == "operator")
        .map(|m| m.body)
        .collect();
    Ok(difference(&before.text, text, &told))
}

/// Give the resumed session the difference.
pub async fn tell(
    inner: &NodeInner,
    agent: &str,
    handle: &dyn aspen_core::SessionHandle,
    body: &str,
) -> anyhow::Result<()> {
    tracing::info!(agent, "resumed with other start instructions");
    if handle.harness() == Harness::Codex {
        match handle.add_instructions(body).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                tracing::warn!(agent, err = %e, "instructions not added to the thread; sending them as a message")
            }
        }
    }
    inner.store.insert_message(
        "operator",
        agent,
        &format!("@{}", crate::addr::bare(agent)),
        "ambient",
        body,
        None,
        None,
        None,
    )?;
    Ok(())
}

/// What the session `from` was given: by this agent, or by the one that a
/// new agent was split from.
fn given<'a>(all: &'a BTreeMap<String, Given>, agent: &str, from: &str) -> Option<&'a Given> {
    all.get(agent)
        .filter(|g| g.session == from || g.renamed)
        .or_else(|| all.values().find(|g| g.session == from))
}

/// The lines that are new and the lines that are gone, as a message.
/// Nothing when notices (`told`) said all of it.
fn difference(old: &str, new: &str, told: &[String]) -> Option<String> {
    let part = |of: &str, not_in: &str| -> String {
        let have: HashSet<&str> = not_in.lines().map(str::trim).collect();
        let lines: Vec<&str> = of
            .lines()
            .filter(|l| !l.trim().is_empty() && !have.contains(l.trim()))
            .filter(|l| {
                let l = l.trim().trim_start_matches("- ");
                !told.iter().any(|t| t.contains(l))
            })
            .collect();
        let mut s = lines.join("\n");
        if s.len() > PART_MAX {
            let mut end = PART_MAX;
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            s.truncate(end);
            s.push('\u{2026}');
        }
        s
    };
    let (added, gone) = (part(new, old), part(old, new));
    if added.is_empty() && gone.is_empty() {
        return None;
    }
    let mut out = String::from(
        "[aspen] Your start instructions changed while you were stopped. This session still has the earlier ones, so go by what follows.",
    );
    if !added.is_empty() {
        out.push_str(&format!("\n\nThey now say:\n{added}"));
    }
    if !gone.is_empty() {
        out.push_str(&format!("\n\nThey no longer say:\n{gone}"));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_difference_in_lines() {
        let old = "You are a@r.\n\nYour charter:\nThe color is amber.\n- key (x): old";
        assert_eq!(difference(old, old, &[]), None);
        let new = "You are a@r.\n\nYour charter:\nThe color is teal.";
        let d = difference(old, new, &[]).unwrap();
        assert!(d.contains("now say:\nThe color is teal."));
        assert!(d.contains("no longer say:\nThe color is amber.\n- key (x): old"));
        assert!(!d.contains("You are a@r"));
    }

    #[test]
    fn what_a_notice_said_is_not_repeated() {
        let old = "One.";
        let new = "One.\n- key (reference, @b@r): use the rig";
        let told = vec!["- added key (reference, @b@r): use the rig".to_owned()];
        assert_eq!(difference(old, new, &told), None);
        assert!(difference(old, new, &[]).is_some());
    }

    #[test]
    fn whose_instructions_a_session_has() {
        let g = |session: &str, renamed: bool| Given {
            session: session.into(),
            renamed,
            text: String::new(),
            at: 0.0,
        };
        let all: BTreeMap<String, Given> = [
            ("a@r".into(), g("s1", false)),
            ("b@r".into(), g("s2", true)),
        ]
        .into();
        assert_eq!(given(&all, "a@r", "s1").unwrap().session, "s1");
        // A session it never had here.
        assert!(given(&all, "a@r", "s9").is_none());
        // The session's own id arrived later.
        assert_eq!(given(&all, "b@r", "s3").unwrap().session, "s2");
        // Split from another agent.
        assert_eq!(given(&all, "c@r", "s1").unwrap().session, "s1");
    }
}
