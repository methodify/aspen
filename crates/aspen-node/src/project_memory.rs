//! Project memory (PROPOSALS-2026-12-G §G2): keyed notes on the project
//! that every member carries in its start instructions, within a byte
//! budget. Stored on the board (`Board.memory`), a set merged by id like
//! the decisions; a note's id is its key, so the same key remembered on
//! two nodes is one note.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::node::NodeInner;
use crate::store::Board;

/// The bytes of notes a member's start instructions carry, unless the
/// project's settings say otherwise (`memory_budget`).
pub const BUDGET_DEFAULT: usize = 4000;
/// The longest a note may be.
pub const NOTE_MAX: usize = 2000;
pub const TYPES: &[&str] = &["project", "feedback", "reference"];

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub key: String,
    pub text: String,
    pub kind: String,
    pub by: String,
    pub at: f64,
    pub edited: f64,
}

impl Note {
    fn from(v: &Value) -> Option<Note> {
        if v.get("removed").and_then(|r| r.as_bool()).unwrap_or(false) {
            return None;
        }
        let at = v.get("at").and_then(|t| t.as_f64()).unwrap_or(0.0);
        Some(Note {
            key: v.get("key").or_else(|| v.get("id"))?.as_str()?.to_owned(),
            text: v.get("text")?.as_str()?.to_owned(),
            kind: v
                .get("type")
                .and_then(|t| t.as_str())
                .unwrap_or("project")
                .to_owned(),
            by: v
                .get("by")
                .and_then(|t| t.as_str())
                .unwrap_or("?")
                .to_owned(),
            at,
            edited: v.get("edited").and_then(|t| t.as_f64()).unwrap_or(at),
        })
    }

    /// `- key (type, @by): text`
    pub fn line(&self) -> String {
        let by = if self.by == "operator" {
            "the operator".to_owned()
        } else {
            format!("@{}", crate::addr::bare(&self.by))
        };
        format!("- {} ({}, {by}): {}", self.key, self.kind, self.text)
    }

    pub fn json(&self) -> Value {
        json!({ "key": self.key, "text": self.text, "type": self.kind, "by": self.by, "at": self.at, "edited": self.edited })
    }
}

/// A key as stored: trimmed, lower case, inner spaces as dashes.
pub fn norm_key(k: &str) -> String {
    k.trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
}

/// The live notes, oldest change first.
pub fn notes(b: &Board) -> Vec<Note> {
    let mut v: Vec<Note> = b
        .memory
        .as_ref()
        .and_then(|m| m.as_array())
        .into_iter()
        .flatten()
        .filter_map(Note::from)
        .collect();
    v.sort_by(|a, b| {
        a.edited
            .partial_cmp(&b.edited)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    v
}

pub fn budget(b: &Board) -> usize {
    b.settings
        .as_ref()
        .and_then(|s| s.get("memory_budget"))
        .and_then(|n| n.as_u64())
        .map(|n| n as usize)
        .unwrap_or(BUDGET_DEFAULT)
}

/// What the start instructions carry: the newest notes that fit the
/// budget, oldest first; how many were left out; and the bytes all the
/// notes take.
pub fn carried(b: &Board) -> (Vec<Note>, usize, usize) {
    let all = notes(b);
    let total: usize = all.iter().map(|n| n.line().len() + 1).sum();
    let cap = budget(b);
    let mut used = 0;
    let mut keep = Vec::new();
    for n in all.iter().rev() {
        let l = n.line().len() + 1;
        if used + l > cap {
            break;
        }
        used += l;
        keep.push(n.clone());
    }
    keep.reverse();
    let left = all.len() - keep.len();
    (keep, left, total)
}

/// The notes as a block for a member's instructions, or "" with none.
pub fn instructions(b: &Board) -> String {
    if !crate::projects::memory_on(b) {
        return String::new();
    }
    let (keep, left, _) = carried(b);
    if keep.is_empty() && left == 0 {
        return String::new();
    }
    let mut out = format!(
        "\n\nThe project \u{201c}{}\u{201d} remembers (its memory; project_remember adds to it, project_recall reads it all):",
        b.name
    );
    for n in &keep {
        out.push('\n');
        out.push_str(&n.line());
    }
    if left > 0 {
        out.push_str(&format!(
            "\n({left} older note{} left out here; project_recall finds them.)",
            if left == 1 { "" } else { "s" }
        ));
    }
    out
}

/// The notes of every project the agent is on, for its start instructions.
pub fn for_agent(inner: &Arc<NodeInner>, agent: &str) -> String {
    crate::projects::of_agent(inner, agent)
        .iter()
        .filter(|b| crate::projects::status(b) != "archived")
        .map(instructions)
        .collect()
}

/// The notes matching a word (in the key or the text), or all of them.
pub fn recall(b: &Board, word: Option<&str>) -> Vec<Note> {
    let w = word
        .map(|w| w.trim().to_lowercase())
        .filter(|w| !w.is_empty());
    notes(b)
        .into_iter()
        .filter(|n| match &w {
            None => true,
            Some(w) => n.key.contains(w.as_str()) || n.text.to_lowercase().contains(w.as_str()),
        })
        .collect()
}

/// Remember a note (the same key replaces it). Returns whether it
/// replaced one.
pub fn remember(
    inner: &Arc<NodeInner>,
    b: &Board,
    by: &str,
    key: &str,
    text: &str,
    kind: Option<&str>,
) -> Result<bool, String> {
    let key = norm_key(key);
    let text = text.trim();
    if key.is_empty() {
        return Err("a note needs a key, a short name for it".into());
    }
    if text.is_empty() {
        return Err("a note needs text".into());
    }
    if text.len() > NOTE_MAX {
        return Err(format!(
            "a note is at most {NOTE_MAX} bytes; this one is {}. Keep the lesson, and put the detail in a project file.",
            text.len()
        ));
    }
    let kind = kind.unwrap_or("project");
    if !TYPES.contains(&kind) {
        return Err(format!("type must be one of {}", TYPES.join(", ")));
    }
    let old = notes(b).into_iter().find(|n| n.key == key);
    let now = inner.store.hlc_now();
    let at = old.as_ref().map(|n| n.at).unwrap_or(now);
    let note = json!({ "id": key, "key": key, "text": text, "type": kind, "by": by, "at": at, "edited": now,
                       "edited_by": crate::caller::by(inner) });
    save(inner, b, note)?;
    Ok(old.is_some())
}

/// Forget a note by its key.
pub fn forget(inner: &Arc<NodeInner>, b: &Board, by: &str, key: &str) -> Result<Note, String> {
    let key = norm_key(key);
    let Some(old) = notes(b).into_iter().find(|n| n.key == key) else {
        return Err(format!("the project has no note {key:?}"));
    };
    let note = json!({
        "id": key, "key": key, "text": old.text, "type": old.kind, "by": by,
        "at": old.at, "edited": inner.store.hlc_now(), "removed": true,
        "edited_by": crate::caller::by(inner),
    });
    save(inner, b, note)?;
    Ok(old)
}

fn save(inner: &Arc<NodeInner>, b: &Board, note: Value) -> Result<(), String> {
    crate::boards::patch_and_notify(inner, &json!({ "id": b.id, "memory": [note] }))
        .map_err(|e| e.to_string())?;
    crate::federation::broadcast_roster(inner);
    Ok(())
}

/// What changed between two copies of the notes: (who made the change,
/// notice line).
pub fn changes(before: &Board, after: &Board) -> Vec<(String, String)> {
    let old = notes(before);
    let new = notes(after);
    let mut out = Vec::new();
    for n in &new {
        match old.iter().find(|o| o.key == n.key) {
            None => out.push((
                n.by.clone(),
                format!("added {}", n.line().trim_start_matches("- ")),
            )),
            Some(o) if o.text != n.text || o.kind != n.kind => out.push((
                n.by.clone(),
                format!("changed {}", n.line().trim_start_matches("- ")),
            )),
            _ => {}
        }
    }
    for o in &old {
        if !new.iter().any(|n| n.key == o.key) {
            // The removed record says who forgot it.
            let by = after
                .memory
                .as_ref()
                .and_then(|m| m.as_array())
                .into_iter()
                .flatten()
                .find(|v| {
                    v.get("key")
                        .or_else(|| v.get("id"))
                        .and_then(|k| k.as_str())
                        == Some(o.key.as_str())
                })
                .and_then(|v| v.get("by").and_then(|b| b.as_str()))
                .unwrap_or("?")
                .to_owned();
            out.push((by, format!("forgot {}", o.key)));
        }
    }
    out
}

/// Whether two addresses name one agent: name@repo, with or without a node.
pub fn same_agent(a: &str, b: &str) -> bool {
    let key = |x: &str| x.splitn(3, '@').take(2).collect::<Vec<_>>().join("@");
    key(a) == key(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(memory: Value, settings: Option<Value>) -> Board {
        serde_json::from_value(json!({
            "id": "p", "name": "P", "layout": {}, "updated_at": 0.0,
            "memory": memory, "settings": settings,
        }))
        .unwrap()
    }

    #[test]
    fn changes_say_who_made_them() {
        let before = board(
            json!([
                { "id": "a", "key": "a", "text": "one", "by": "x@r", "at": 1.0 },
                { "id": "b", "key": "b", "text": "two", "by": "x@r", "at": 1.0 },
            ]),
            None,
        );
        let after = board(
            json!([
                { "id": "a", "key": "a", "text": "one!", "by": "y@r@n", "at": 1.0, "edited": 2.0 },
                { "id": "b", "key": "b", "text": "two", "by": "z@r", "at": 1.0, "edited": 3.0, "removed": true },
                { "id": "c", "key": "c", "text": "three", "by": "x@r", "at": 4.0 },
            ]),
            None,
        );
        let c = changes(&before, &after);
        let by: Vec<&str> = c.iter().map(|(b, _)| b.as_str()).collect();
        assert_eq!(by, ["y@r@n", "x@r", "z@r"]);
        assert!(c[2].1.starts_with("forgot b"));
        assert!(same_agent("y@r@n", "y@r"));
        assert!(!same_agent("y@r", "y@s"));
    }

    #[test]
    fn keys_normalize() {
        assert_eq!(norm_key("  Staging  Deploy "), "staging-deploy");
    }

    #[test]
    fn removed_notes_are_gone_and_order_is_by_change() {
        let b = board(
            json!([
                {"id": "b", "key": "b", "text": "two", "by": "x", "at": 1.0, "edited": 5.0},
                {"id": "a", "key": "a", "text": "one", "by": "x", "at": 2.0},
                {"id": "c", "key": "c", "text": "gone", "by": "x", "at": 3.0, "removed": true},
            ]),
            None,
        );
        let n: Vec<String> = notes(&b).into_iter().map(|n| n.key).collect();
        assert_eq!(n, vec!["a", "b"]);
    }

    #[test]
    fn the_budget_leaves_the_oldest_out() {
        let b = board(
            json!([
                {"id": "old", "key": "old", "text": "x".repeat(60), "by": "o", "at": 1.0},
                {"id": "new", "key": "new", "text": "y".repeat(60), "by": "o", "at": 2.0},
            ]),
            Some(json!({ "memory": true, "memory_budget": 100 })),
        );
        let (keep, left, total) = carried(&b);
        assert_eq!(keep.len(), 1);
        assert_eq!(keep[0].key, "new");
        assert_eq!(left, 1);
        assert!(total > 100);
        assert!(instructions(&b).contains("1 older note left out"));
        // Memory off for the project: nothing in the instructions.
        let mut off = b.clone();
        off.settings = Some(json!({ "memory_budget": 100 }));
        assert!(instructions(&off).is_empty());
    }

    #[test]
    fn a_merge_of_two_nodes_keeps_the_later_edit() {
        let a =
            json!([{"id": "k", "key": "k", "text": "first", "by": "x", "at": 1.0, "edited": 1.0}]);
        let b =
            json!([{"id": "k", "key": "k", "text": "second", "by": "y", "at": 1.0, "edited": 2.0}]);
        let m = crate::store::merge_decisions(&a, &b);
        assert_eq!(m[0]["text"], "second");
        let f = json!([{"id": "k", "key": "k", "text": "second", "by": "y", "at": 1.0, "edited": 3.0, "removed": true}]);
        let m = crate::store::merge_decisions(&m, &f);
        assert!(notes(&board(m, None)).is_empty());
    }

    #[test]
    fn changes_name_what_moved() {
        let a = board(
            json!([{"id": "k", "key": "k", "text": "one", "by": "x", "at": 1.0}]),
            None,
        );
        let b = board(
            json!([
                {"id": "k", "key": "k", "text": "two", "by": "x", "at": 1.0, "edited": 2.0},
                {"id": "n", "key": "n", "text": "new", "by": "x", "at": 3.0},
            ]),
            None,
        );
        let c = changes(&a, &b);
        assert_eq!(c.len(), 2);
        assert!(c[0].1.starts_with("changed k"));
        assert!(c[1].1.starts_with("added n"));
        assert_eq!(
            changes(&b, &a)
                .iter()
                .filter(|l| l.1.starts_with("forgot n"))
                .count(),
            1
        );
    }
}
