//! A project as its members see it (PROPOSALS-2026-11-A §A-4, §5): which
//! projects an agent is on, the team (role, node, state), the team thread
//! and the decisions. Shared by the agent tools and the operator's API.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::node::{NodeInner, TurnState};
use crate::store::Board;

pub fn status(b: &Board) -> &str {
    b.status
        .as_ref()
        .and_then(|s| s.as_str())
        .unwrap_or("active")
}

pub fn charter(b: &Board) -> Option<&str> {
    b.charter
        .as_ref()
        .and_then(|c| c.as_str())
        .map(str::trim)
        .filter(|c| !c.is_empty())
}

/// The projects an agent is on (archived ones are no one's).
pub fn of_agent(inner: &Arc<NodeInner>, me: &str) -> Vec<Board> {
    inner
        .store
        .boards(false)
        .unwrap_or_default()
        .into_iter()
        .filter(|b| {
            crate::topology::board_panes(inner, b)
                .iter()
                .any(|p| p == me)
        })
        .collect()
}

/// One of the agent's projects, by id or name (any case); none needed
/// when it is on exactly one.
pub fn pick(inner: &Arc<NodeInner>, me: &str, which: Option<&str>) -> Result<Board, String> {
    let mine = of_agent(inner, me);
    let which = which.map(str::trim).filter(|w| !w.is_empty());
    match which {
        None => match mine.as_slice() {
            [one] => Ok(one.clone()),
            [] => Err("you are on no project".into()),
            many => Err(format!(
                "you are on several projects; say which: {}",
                many.iter()
                    .map(|b| format!("\u{201c}{}\u{201d}", b.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        },
        Some(w) => {
            let wl = w.to_lowercase();
            mine.iter()
                .find(|b| b.id == w)
                .or_else(|| mine.iter().find(|b| b.name.to_lowercase() == wl))
                .cloned()
                .ok_or_else(|| {
                    format!("you are not on a project called {w:?}; project_list lists yours")
                })
        }
    }
}

/// The first line of a charter: a member's role.
pub fn role_line(charter: &str) -> String {
    let line = charter
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .trim_start_matches('#')
        .trim();
    line.chars().take(140).collect()
}

/// The team: `{agent, role, node, state, benched}` per member.
pub fn team(inner: &Arc<NodeInner>, b: &Board) -> Vec<Value> {
    // Benched on the desk of whoever asks (Proposal J §4.4).
    let key = crate::boards::desk_key(inner, crate::caller::current().as_ref());
    let seen = crate::boards::served(inner, b.clone(), &key);
    let benched = crate::topology::bench_agents(&seen);
    let local = inner.store.agents().unwrap_or_default();
    let me_node = inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_else(|| "this node".into());
    let remote = inner
        .mesh()
        .map(|m| m.remote_snapshot())
        .unwrap_or_default();
    crate::topology::board_panes(inner, b)
        .into_iter()
        .map(|m| {
            let is_benched = benched.iter().any(|x| {
                x == &m || x.strip_suffix(&format!("@{me_node}")) == Some(m.as_str())
            });
            if let Some(a) = local.iter().find(|a| a.name == m) {
                let live = inner.live(&a.name);
                let background = live
                    .as_ref()
                    .is_some_and(|s| crate::node::works_behind(&s.activity_counts.lock().unwrap()));
                let state = match live {
                    None => "stopped",
                    Some(s) => match s.turn_state() {
                        TurnState::Busy => "running",
                        TurnState::Idle => "idle",
                    },
                };
                let role = a
                    .charter
                    .as_deref()
                    .map(role_line)
                    .filter(|r| !r.is_empty())
                    .or_else(|| a.title.clone());
                return json!({ "agent": m, "role": role, "node": me_node, "state": state, "background": background, "benched": is_benched });
            }
            let (node, key) = match m.rfind('@') {
                Some(i) if m[..i].contains('@') => (m[i + 1..].to_owned(), m[..i].to_owned()),
                _ => (String::new(), m.clone()),
            };
            let ra = remote
                .iter()
                .find(|(n, _)| *n == node)
                .and_then(|(_, v)| v.iter().find(|a| a.name == key));
            let state = match ra {
                None => "unknown",
                Some(a) if !a.live => "stopped",
                Some(a) if a.turn_state.as_deref() == Some("busy") => "running",
                Some(_) => "idle",
            };
            json!({
                "agent": m,
                "role": ra.and_then(|a| a.role.clone().or_else(|| a.title.clone())),
                "node": node,
                "state": state,
                "background": ra.is_some_and(|a| {
                    a.live && a.activities.as_ref().is_some_and(crate::node::works_behind)
                }),
                "benched": is_benched,
            })
        })
        .collect()
}

fn setting_on(b: &Board, key: &str) -> bool {
    b.settings
        .as_ref()
        .and_then(|s| s.get(key))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Work items are on for the project (PROPOSALS-2026-12-G §G1). Off for a
/// project from before v0.67 until the operator turns them on.
pub fn work_on(b: &Board) -> bool {
    setting_on(b, "work")
}

/// Project memory is on for the project (§G2), as `work_on`.
pub fn memory_on(b: &Board) -> bool {
    setting_on(b, "memory")
}

/// Pinned decisions, oldest first.
pub fn decisions(b: &Board) -> Vec<Value> {
    b.decisions
        .as_ref()
        .and_then(|d| d.as_array())
        .into_iter()
        .flatten()
        .filter(|d| d.get("pinned").and_then(|p| p.as_bool()).unwrap_or(true))
        .cloned()
        .collect()
}

/// Add a decision (pinned) to the project, as `by`.
pub fn add_decision(inner: &Arc<NodeInner>, b: &Board, by: &str, text: &str) -> Result<(), String> {
    let at = inner.store.hlc_now();
    let d = json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "at": at,
        "by": by,
        "edited_by": crate::caller::by(inner),
        "text": text,
        "pinned": true,
    });
    crate::boards::patch_and_notify(inner, &json!({ "id": b.id, "decisions": [d] }))
        .map_err(|e| e.to_string())?;
    crate::federation::broadcast_roster(inner);
    Ok(())
}

/// Post to the whole team on the project's thread (never ambient). The
/// sender may be a member or the operator.
pub fn post(
    inner: &Arc<NodeInner>,
    from: &str,
    b: &Board,
    body: &str,
    urgency: &str,
    decision: bool,
) -> Result<Vec<String>, String> {
    if body.trim().is_empty() {
        return Err("refusing to post an empty message".into());
    }
    if !["normal", "notice", "gating"].contains(&urgency) {
        return Err(format!(
            "urgency must be normal|notice|gating, not {urgency:?}"
        ));
    }
    if status(b) == "archived" {
        return Err("the project is archived".into());
    }
    let members = crate::topology::board_panes(inner, b);
    if from != "operator" && !members.iter().any(|m| m == from) {
        return Err("you are not on that project".into());
    }
    let others: Vec<String> = members.into_iter().filter(|m| m != from).collect();
    let thread = format!("project:{}", b.id);
    let post = uuid::Uuid::new_v4().to_string();
    let display = format!("project \u{201c}{}\u{201d}", b.name);
    let body = if decision {
        format!("[decision] {body}")
    } else {
        body.to_owned()
    };
    let mut notes = Vec::new();
    for r in &others {
        inner
            .store
            .insert_message(
                from,
                r,
                &display,
                urgency,
                &body,
                Some(&thread),
                None,
                Some(&post),
            )
            .map_err(|e| e.to_string())?;
        inner.tick_delivery(r);
    }
    if others.is_empty() {
        // No one else on it yet: the post still lands in the project's
        // activity, addressed to the operator's record.
        inner
            .store
            .insert_message(
                from,
                "operator",
                &display,
                "notice",
                &body,
                Some(&thread),
                None,
                Some(&post),
            )
            .map_err(|e| e.to_string())?;
        notes.push("no one else is on the project yet; recorded in its activity".into());
    } else {
        notes.push(format!(
            "posted to {} on \u{201c}{}\u{201d}: {}",
            if others.len() == 1 {
                "1 member"
            } else {
                "the team"
            },
            b.name,
            others
                .iter()
                .map(|o| format!("@{}", crate::addr::bare(o)))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if decision {
        let text = body.trim_start_matches("[decision] ");
        add_decision(inner, b, from, text)?;
        notes.push("pinned as a decision".into());
    }
    Ok(notes)
}

/// Put a local agent on a project's desk (PROPOSALS-2026-11-B §B-3): the
/// first empty pane, else a new pane to the right. Returns whether the
/// project changed (false: already on it).
pub fn place_member(inner: &Arc<NodeInner>, board_id: &str, key: &str) -> anyhow::Result<bool> {
    let b = crate::boards::served_boards(inner, false)?
        .into_iter()
        .find(|b| b.id == board_id)
        .ok_or_else(|| anyhow::anyhow!("no project {board_id:?}"))?;
    if b.query.is_some() {
        anyhow::bail!("a dynamic board has no members to add");
    }
    if status(&b) == "archived" {
        anyhow::bail!("the project is archived");
    }
    if crate::topology::board_panes(inner, &b)
        .iter()
        .any(|m| m == key)
    {
        return Ok(false);
    }
    let addr = match inner.mesh() {
        Some(m) => format!("{key}@{}", m.identity.node),
        None => key.to_owned(),
    };
    let short = uuid::Uuid::new_v4().simple().to_string();
    let pane = json!({ "kind": "session", "id": format!("p{}", &short[..8]), "agent": addr });
    fn fill(n: &mut Value, pane: &Value) -> bool {
        match n.get("kind").and_then(|k| k.as_str()) {
            Some("empty") => {
                let id = n.get("id").cloned().unwrap_or(Value::Null);
                *n = pane.clone();
                n["id"] = id;
                true
            }
            Some("split") => n
                .get_mut("children")
                .and_then(|c| c.as_array_mut())
                .is_some_and(|cs| cs.iter_mut().any(|c| fill(c, pane))),
            _ => false,
        }
    }
    let mut layout = b.layout.clone();
    if !fill(&mut layout, &pane) {
        layout = json!({
            "kind": "split",
            "id": format!("s{}", &short[8..16]),
            "dir": "row",
            "sizes": [50, 50],
            "children": [layout, pane],
        });
    }
    crate::boards::patch_and_notify(inner, &json!({ "id": b.id, "layout": layout }))?;
    Ok(true)
}

/// A layout without the panes `gone` says to drop; a split left with one
/// child becomes that child, and one left with none goes too.
fn strip_panes(n: &Value, gone: &dyn Fn(&Value) -> bool) -> Option<Value> {
    if n.get("kind").and_then(|k| k.as_str()) != Some("split") {
        return (!gone(n)).then(|| n.clone());
    }
    let kids = n
        .get("children")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();
    let sizes = n
        .get("sizes")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    let mut kept = Vec::new();
    let mut kept_sizes = Vec::new();
    for (i, c) in kids.iter().enumerate() {
        if let Some(k) = strip_panes(c, gone) {
            kept.push(k);
            kept_sizes.push(sizes.get(i).and_then(|v| v.as_f64()).unwrap_or(50.0));
        }
    }
    match kept.len() {
        0 => None,
        1 => kept.pop(),
        _ => {
            let total: f64 = kept_sizes.iter().sum::<f64>().max(1.0);
            let mut out = n.clone();
            out["children"] = Value::Array(kept);
            out["sizes"] = json!(kept_sizes
                .iter()
                .map(|s| s / total * 100.0)
                .collect::<Vec<_>>());
            Some(out)
        }
    }
}

/// One project per agent (PROPOSALS-2026-12-H §H1): take a local agent
/// off every laid-out project but `keep` (its panes, bench entry, tab and
/// pairs). Returns the names of the projects it left.
pub fn leave_others(inner: &Arc<NodeInner>, keep: &str, key: &str) -> anyhow::Result<Vec<String>> {
    let addr = match inner.mesh() {
        Some(m) => format!("{key}@{}", m.identity.node),
        None => key.to_owned(),
    };
    let is_it = |a: &str| a == key || a == addr;
    let mut left = Vec::new();
    for b in crate::boards::served_boards(inner, false)? {
        if b.id == keep || b.query.is_some() {
            continue;
        }
        let mut on = Vec::new();
        crate::topology::layout_agents(&b.layout, &mut on);
        on.extend(crate::topology::bench_agents(&b));
        if !on.iter().any(|a| is_it(a)) {
            continue;
        }
        let mut gone_ids: Vec<String> = Vec::new();
        let gone = |p: &Value| {
            p.get("kind").and_then(|k| k.as_str()) == Some("session")
                && p.get("agent").and_then(|a| a.as_str()).is_some_and(is_it)
        };
        fn ids(n: &Value, gone: &dyn Fn(&Value) -> bool, out: &mut Vec<String>) {
            if let Some(cs) = n.get("children").and_then(|c| c.as_array()) {
                cs.iter().for_each(|c| ids(c, gone, out));
            } else if gone(n) {
                out.extend(n.get("id").and_then(|i| i.as_str()).map(str::to_owned));
            }
        }
        ids(&b.layout, &gone, &mut gone_ids);
        let short = uuid::Uuid::new_v4().simple().to_string();
        let layout = strip_panes(&b.layout, &gone)
            .unwrap_or_else(|| json!({ "kind": "empty", "id": format!("p{}", &short[..8]) }));
        let mut patch = json!({ "id": b.id, "layout": layout });
        if let Some(Value::Array(bench)) = &b.bench {
            let kept: Vec<&Value> = bench
                .iter()
                .filter(|e| !e.get("agent").and_then(|a| a.as_str()).is_some_and(is_it))
                .collect();
            patch["bench"] = json!(kept);
        }
        if let Some(Value::Array(tabs)) = &b.tab_order {
            let kept: Vec<&Value> = tabs
                .iter()
                .filter(|t| {
                    let t = t.as_str().unwrap_or("");
                    match t.strip_prefix("pane:") {
                        Some(id) => !gone_ids.iter().any(|g| g == id),
                        None => !is_it(t),
                    }
                })
                .collect();
            patch["tab_order"] = json!(kept);
        }
        if let Some(Value::Array(pairs)) = &b.pairs {
            let kept: Vec<&Value> = pairs
                .iter()
                .filter(|p| {
                    !p.as_array()
                        .into_iter()
                        .flatten()
                        .any(|x| x.as_str().is_some_and(|x| gone_ids.iter().any(|g| g == x)))
                })
                .collect();
            patch["pairs"] = json!(kept);
        }
        crate::boards::patch_and_notify(inner, &patch)?;
        left.push(b.name.clone());
    }
    Ok(left)
}

/// After a local agent moves to another node, its projects name the new
/// address (PROPOSALS-2026-12-H: it stays on its project). Returns the
/// names of the projects changed.
pub fn readdress(inner: &Arc<NodeInner>, key: &str, new_full: &str) -> anyhow::Result<Vec<String>> {
    let addr = match inner.mesh() {
        Some(m) => format!("{key}@{}", m.identity.node),
        None => key.to_owned(),
    };
    let is_it = |a: &str| a == key || a == addr;
    fn walk(n: &mut Value, is_it: &dyn Fn(&str) -> bool, to: &str) -> bool {
        if let Some(cs) = n.get_mut("children").and_then(|c| c.as_array_mut()) {
            let mut any = false;
            for c in cs {
                any |= walk(c, is_it, to);
            }
            return any;
        }
        if n.get("agent").and_then(|a| a.as_str()).is_some_and(is_it) {
            n["agent"] = json!(to);
            return true;
        }
        false
    }
    let mut changed = Vec::new();
    for b in crate::boards::served_boards(inner, false)? {
        if b.query.is_some() {
            continue;
        }
        let mut layout = b.layout.clone();
        let mut hit = walk(&mut layout, &is_it, new_full);
        let mut patch = json!({ "id": b.id, "layout": layout });
        if let Some(Value::Array(bench)) = &b.bench {
            let mut bench = bench.clone();
            for e in bench.iter_mut() {
                if e.get("agent").and_then(|a| a.as_str()).is_some_and(is_it) {
                    e["agent"] = json!(new_full);
                    hit = true;
                }
            }
            patch["bench"] = json!(bench);
        }
        if let Some(Value::Array(tabs)) = &b.tab_order {
            let tabs: Vec<Value> = tabs
                .iter()
                .map(|t| match t.as_str() {
                    Some(s) if is_it(s) => json!(new_full),
                    _ => t.clone(),
                })
                .collect();
            patch["tab_order"] = json!(tabs);
        }
        if hit {
            crate::boards::patch_and_notify(inner, &patch)?;
            changed.push(b.name.clone());
        }
    }
    crate::work::reassign(inner, &is_it, Some(new_full))?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_collapses_splits() {
        let layout = json!({
            "kind": "split", "id": "s1", "dir": "row", "sizes": [50, 25, 25],
            "children": [
                { "kind": "session", "id": "a", "agent": "x@r@n" },
                { "kind": "split", "id": "s2", "dir": "col", "sizes": [50, 50], "children": [
                    { "kind": "session", "id": "b", "agent": "me@r@n" },
                    { "kind": "view", "id": "c" },
                ]},
                { "kind": "session", "id": "d", "agent": "me@r@n" },
            ],
        });
        let gone = |p: &Value| p["agent"] == "me@r@n";
        let out = strip_panes(&layout, &gone).unwrap();
        // s2 collapses to its view; d goes; sizes rescale to 100.
        assert_eq!(out["children"][0]["id"], "a");
        assert_eq!(out["children"][1]["id"], "c");
        assert_eq!(out["children"].as_array().unwrap().len(), 2);
        let sizes: f64 = out["sizes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .sum();
        assert!((sizes - 100.0).abs() < 1e-9);
        // A layout of only that agent goes entirely.
        let solo = json!({ "kind": "session", "id": "z", "agent": "me@r@n" });
        assert!(strip_panes(&solo, &gone).is_none());
    }
}
