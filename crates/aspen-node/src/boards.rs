//! Projects on the node (PROPOSALS-2026-11-A; boards grown up): the write
//! paths, and what the members are told.
//!
//! A project is a team (BOARDS.md §9): its desk's session panes and its
//! bench are each other's neighborhood; the charter says so at spawn and
//! `bus_status` on demand. This is the push. When a project's membership,
//! charter or status changes, every *local* member it concerns gets one
//! **ambient** notice (A-3): it never wakes the agent, and is read with the
//! next thing written to it. Layout-only edits send nothing; a paused
//! project sends nothing at all. Each change is also an event on
//! `project:<id>`, for the project's activity.

use std::collections::BTreeSet;
use std::sync::Arc;

use anyhow::Result;
use serde_json::{json, Value};

use crate::node::NodeInner;
use crate::store::Board;

/// The most of a charter a notice carries.
const CHARTER_NOTICE_MAX: usize = 8 * 1024;

pub fn find(inner: &Arc<NodeInner>, id: &str) -> Option<Board> {
    inner
        .store
        .boards(true)
        .unwrap_or_default()
        .into_iter()
        .find(|x| x.id == id)
}

/// Merge a board from a peer (field by field) and notify. Returns whether
/// the stored row changed.
pub fn upsert_and_notify(inner: &Arc<NodeInner>, b: &Board) -> Result<bool> {
    let before = find(inner, &b.id).filter(|x| !x.deleted);
    let changed = inner.store.upsert_board(b)?;
    if changed {
        if let Some(after) = find(inner, &b.id) {
            notify(inner, before.as_ref(), &after);
        }
    }
    Ok(changed)
}

/// The mesh a project belongs to (Proposal J §4.1): the one it records,
/// else (a project from before J2) this node's primary mesh. None for a
/// project this node doesn't hold.
pub fn project_mesh(inner: &NodeInner, id: &str) -> Option<String> {
    let b = inner
        .store
        .boards(true)
        .ok()?
        .into_iter()
        .find(|b| b.id == id)?;
    Some(mesh_of(inner, &b))
}

/// Every held project's mesh, by id.
pub fn project_meshes(inner: &NodeInner) -> std::collections::HashMap<String, String> {
    inner
        .store
        .boards(true)
        .unwrap_or_default()
        .into_iter()
        .map(|b| {
            let m = mesh_of(inner, &b);
            (b.id, m)
        })
        .collect()
}

/// The mesh a held project belongs to.
pub fn mesh_of(inner: &NodeInner, b: &Board) -> String {
    b.mesh
        .clone()
        .or_else(|| inner.mesh().map(|m| m.mesh_name()))
        .unwrap_or_default()
}

/// Merge the console's patch (the fields the operator changed) and notify.
/// A new project records its mesh: the one the patch names, which must be
/// one this node is in, else the primary. An existing project's mesh never
/// changes.
pub fn patch_and_notify(inner: &Arc<NodeInner>, patch: &Value) -> Result<bool> {
    let id = patch
        .get("id")
        .and_then(|i| i.as_str())
        .unwrap_or("")
        .to_owned();
    let held = inner.store.boards(true)?.into_iter().any(|b| b.id == id);
    let before = find(inner, &id).filter(|x| !x.deleted);
    // Who made it (PROPOSALS-2026-12-I Part 2 §5.2).
    let mut patch = patch.clone();
    if let Some(o) = patch.as_object_mut() {
        let asked = o.remove("mesh").and_then(|m| m.as_str().map(str::to_owned));
        o.remove("creator");
        if !held {
            if let Some(mesh) = inner.mesh() {
                let names = mesh.mesh_names();
                let m = match asked {
                    Some(m) if names.contains(&m) => m,
                    Some(m) => anyhow::bail!("this node isn't in a mesh named {m:?}"),
                    None => mesh.mesh_name(),
                };
                // Who made it: until it has a role list, only their nodes
                // hold it (Proposal J §4.2).
                let creator = crate::caller::current()
                    .and_then(|c| c.person.map(|p| p.id))
                    .or_else(|| crate::holders::me(inner, &m).person);
                if let Some(c) = creator {
                    o.insert("creator".into(), Value::String(c));
                }
                o.insert("mesh".into(), Value::String(m));
            }
        }
        o.insert(
            "edited_by".into(),
            serde_json::json!(crate::caller::by(inner)),
        );
    }
    let changed = inner.store.upsert_board_from_console(&patch)?;
    if changed {
        if let Some(after) = find(inner, &id) {
            notify(inner, before.as_ref(), &after);
        }
    }
    Ok(changed)
}

/// Tombstone the project and tell its members it is gone.
pub fn delete_and_notify(inner: &Arc<NodeInner>, id: &str) -> Result<()> {
    let before = find(inner, id).filter(|x| !x.deleted);
    inner.store.delete_board(id)?;
    if let (Some(b), Some(after)) = (before, find(inner, id)) {
        notify(inner, Some(&b), &after);
    }
    Ok(())
}

fn status(b: &Board) -> &str {
    b.status
        .as_ref()
        .and_then(|s| s.as_str())
        .unwrap_or("active")
}

fn charter(b: &Board) -> Option<&str> {
    b.charter
        .as_ref()
        .and_then(|c| c.as_str())
        .filter(|c| !c.trim().is_empty())
}

fn notify(inner: &Arc<NodeInner>, before: Option<&Board>, after: &Board) {
    let id = &after.id;
    let name = &after.name;
    let members = |b: &Board| -> BTreeSet<String> {
        if b.deleted {
            BTreeSet::new()
        } else {
            crate::topology::board_panes(inner, b).into_iter().collect()
        }
    };
    let old = before.map(members).unwrap_or_default();
    let new = members(after);
    let (st_old, st_new) = (before.map(status).unwrap_or("active"), status(after));
    let (ch_old, ch_new) = (before.and_then(charter), charter(after));
    // The activity's record, whatever the status.
    let record = |kind: &str, detail: Value| {
        let _ = inner
            .store
            .record_event(&format!("project:{id}"), kind, detail);
    };
    if let Some(b) = before {
        if b.name != after.name {
            record("project_renamed", json!({ "from": b.name, "to": name }));
        }
    }
    if st_old != st_new {
        record("project_status", json!({ "from": st_old, "to": st_new }));
    }
    if ch_old != ch_new {
        record("project_charter", json!({ "charter": ch_new }));
    }
    for m in new.difference(&old) {
        record("project_joined", json!({ "agent": m }));
    }
    for m in old.difference(&new) {
        record("project_left", json!({ "agent": m }));
    }
    if after.deleted {
        record("project_deleted", json!({}));
    }
    // Paused: the members stay, and hear nothing until it resumes.
    if st_new == "paused" && st_old == "paused" {
        return;
    }
    let local: BTreeSet<String> = inner
        .store
        .agents()
        .unwrap_or_default()
        .into_iter()
        .map(|a| a.name)
        .collect();
    let list = |v: &[&String]| {
        v.iter()
            .map(|m| format!("@{m}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let say = |agent: &str, body: String| {
        let display = format!("@{}", crate::addr::bare(agent));
        match inner.store.insert_message(
            "operator",
            agent,
            &display,
            "ambient",
            &body,
            Some(&format!("project:{id}")),
            None,
            None,
        ) {
            Ok(_) => inner.tick_delivery(agent),
            Err(e) => tracing::warn!(agent, err = %e, "project notice not queued"),
        }
    };
    // Status: told once, to whoever was or is a member.
    if st_old != st_new && !after.deleted {
        let line = match st_new {
            "paused" => format!("[project] The operator paused the project \u{201c}{name}\u{201d}: you stay on its team; nothing is needed from you for it until it resumes."),
            "archived" => format!("[project] The operator archived the project \u{201c}{name}\u{201d}: it is closed, and you are no longer on its team."),
            _ => format!("[project] The operator resumed the project \u{201c}{name}\u{201d}."),
        };
        for agent in old.union(&new).filter(|a| local.contains(*a)) {
            say(agent, line.clone());
        }
        // An archive ends the team; the status line said so.
        if st_new == "archived" {
            return;
        }
    }
    if st_new == "paused" {
        return;
    }
    // The charter: to every member, in full (capped).
    if ch_old != ch_new && !after.deleted {
        let body = match ch_new {
            Some(c) => {
                let c = if c.len() > CHARTER_NOTICE_MAX {
                    let mut end = CHARTER_NOTICE_MAX;
                    while !c.is_char_boundary(end) {
                        end -= 1;
                    }
                    format!("{}…", &c[..end])
                } else {
                    c.to_owned()
                };
                format!(
                    "[project] The charter of \u{201c}{name}\u{201d} changed. It now reads:\n\n{c}"
                )
            }
            None => {
                format!("[project] The project \u{201c}{name}\u{201d} no longer has a charter.")
            }
        };
        for agent in new
            .iter()
            .filter(|a| local.contains(*a) && old.contains(*a))
        {
            say(agent, body.clone());
        }
    }
    // Taking work turned on, or changed (§G4): idle members look again.
    if let Some(b) = before {
        let take = |x: &Board| {
            x.settings.as_ref().map(|s| {
                (
                    s.get("take_work").cloned(),
                    s.get("take").cloned(),
                    s.get("take_agents").cloned(),
                )
            })
        };
        if take(b) != take(after) {
            crate::take::poke_project(inner, &after.id);
        }
    }
    // The memory (§G2): what changed, to members who were already on it
    // (a new member reads it all in its briefing).
    if let Some(b) = before.filter(|_| !after.deleted && crate::projects::memory_on(after)) {
        let lines = crate::project_memory::changes(b, after);
        // Each member hears of the changes others made, not its own.
        for agent in new
            .iter()
            .filter(|a| local.contains(*a) && old.contains(*a))
        {
            let theirs: Vec<String> = lines
                .iter()
                .filter(|(by, _)| !crate::project_memory::same_agent(by, agent))
                .map(|(_, l)| format!("- {l}"))
                .collect();
            if theirs.is_empty() {
                continue;
            }
            say(
                agent,
                format!(
                    "[project] The memory of \u{201c}{name}\u{201d} changed:\n{}",
                    theirs.join("\n")
                ),
            );
        }
    }
    // Membership.
    for agent in old.union(&new) {
        if !local.contains(agent) {
            continue;
        }
        let was = old.contains(agent);
        let is = new.contains(agent);
        let mates_old: Vec<&String> = old.iter().filter(|m| *m != agent).collect();
        let mates_new: Vec<&String> = new.iter().filter(|m| *m != agent).collect();
        if was && is && mates_old == mates_new {
            continue;
        }
        let body = if !is {
            if after.deleted {
                format!("[project] The operator deleted the project \u{201c}{name}\u{201d}; you are no longer on its team.")
            } else {
                format!(
                    "[project] You are no longer on the operator's project \u{201c}{name}\u{201d}."
                )
            }
        } else if !was {
            let head = if mates_new.is_empty() {
                format!("[project] The operator put you on the project \u{201c}{name}\u{201d} (alone there so far).")
            } else {
                format!(
                    "[project] The operator put you on the project \u{201c}{name}\u{201d} with {}: they are your team for it.",
                    list(&mates_new)
                )
            };
            format!("{head}{}", briefing(inner, after, agent))
        } else {
            let joined: Vec<&String> = mates_new
                .iter()
                .filter(|m| !mates_old.contains(m))
                .cloned()
                .collect();
            let left: Vec<&String> = mates_old
                .iter()
                .filter(|m| !mates_new.contains(m))
                .cloned()
                .collect();
            let mut parts = Vec::new();
            if !joined.is_empty() {
                parts.push(format!("{} joined", list(&joined)));
            }
            if !left.is_empty() {
                parts.push(format!("{} left", list(&left)));
            }
            format!(
                "[project] On the operator's project \u{201c}{name}\u{201d}: {}. With you now: {}.",
                parts.join("; "),
                if mates_new.is_empty() {
                    "nobody".to_owned()
                } else {
                    list(&mates_new)
                }
            )
        };
        say(agent, body);
    }
}

/// What a new member needs to be up to speed without asking anyone
/// (PROPOSALS-2026-11-A §A-8): the charter, the team, the files and the
/// decisions so far.
fn briefing(inner: &Arc<NodeInner>, b: &Board, agent: &str) -> String {
    let mut out = String::new();
    if let Some(c) = charter(b) {
        let c = if c.len() > CHARTER_NOTICE_MAX {
            let mut end = CHARTER_NOTICE_MAX;
            while !c.is_char_boundary(end) {
                end -= 1;
            }
            format!("{}…", &c[..end])
        } else {
            c.to_owned()
        };
        out.push_str(&format!("\n\nIts charter:\n{c}"));
    }
    let team: Vec<String> = crate::projects::team(inner, b)
        .into_iter()
        .filter(|m| m["agent"].as_str() != Some(agent))
        .map(|m| {
            let role = m["role"]
                .as_str()
                .map(|r| format!(" — {r}"))
                .unwrap_or_default();
            format!(
                "- @{}{role} [{}]",
                crate::addr::bare(m["agent"].as_str().unwrap_or("?")),
                m["node"].as_str().unwrap_or("?")
            )
        })
        .collect();
    if !team.is_empty() {
        out.push_str(&format!("\n\nThe team:\n{}", team.join("\n")));
    }
    let decisions = crate::projects::decisions(b);
    if !decisions.is_empty() {
        out.push_str("\n\nDecided so far:");
        for d in decisions.iter().rev().take(10).rev() {
            out.push_str(&format!(
                "\n- {} (@{})",
                d["text"].as_str().unwrap_or(""),
                crate::addr::bare(d["by"].as_str().unwrap_or("?"))
            ));
        }
    }
    out.push_str(&crate::project_memory::instructions(b));
    let files = crate::projfiles::listing(inner, &b.id);
    let folder = crate::projfiles::folder_for(inner, agent, b);
    if !files.is_empty() || folder.is_some() {
        out.push_str("\n\nShared files");
        if let Some(f) = &folder {
            out.push_str(&format!(" ({f})"));
        }
        if files.is_empty() {
            out.push_str(": none yet.");
        } else {
            out.push(':');
            for e in files.iter().take(40) {
                out.push_str(&format!("\n- {}", e.path));
            }
            if files.len() > 40 {
                out.push_str(&format!(
                    "\n- and {} more (project_files)",
                    files.len() - 40
                ));
            }
        }
    }
    out.push_str("\n\nproject_post reaches the whole team; project_get shows all of this again.");
    out
}

/// Record this node's agents on every board by their full address
/// (PROPOSALS-2026-11-E): a pane or bench entry written `x@repo` by a console
/// attached here becomes `x@repo@<this node>`, so it still names the same
/// agent when the console attaches to another node. Membership is the same
/// either way, so no one is told anything. Only in a mesh (a solo node's
/// console names it by a hostname this node does not know). Returns how
/// many projects changed.
pub fn qualify_local_members(inner: &Arc<NodeInner>) -> usize {
    let Some(me) = inner.mesh().map(|m| m.identity.node.clone()) else {
        return 0;
    };
    let local: BTreeSet<String> = inner
        .store
        .agents()
        .unwrap_or_default()
        .into_iter()
        .map(|a| a.name)
        .collect();
    let qualify = |a: &str| -> Option<String> {
        (a.split('@').count() == 2 && local.contains(a)).then(|| format!("{a}@{me}"))
    };
    fn walk(n: &mut Value, q: &dyn Fn(&str) -> Option<String>) -> bool {
        let mut changed = false;
        match n.get("kind").and_then(|k| k.as_str()) {
            Some("split") => {
                if let Some(cs) = n.get_mut("children").and_then(|c| c.as_array_mut()) {
                    for c in cs {
                        changed |= walk(c, q);
                    }
                }
            }
            Some("session") | Some("view") => {
                if let Some(full) = n.get("agent").and_then(|a| a.as_str()).and_then(q) {
                    n["agent"] = Value::String(full);
                    changed = true;
                }
            }
            _ => {}
        }
        changed
    }
    let mut changed = 0;
    for b in inner.store.boards(false).unwrap_or_default() {
        if b.query.is_some() {
            continue;
        }
        let mut layout = b.layout.clone();
        let mut patch = serde_json::Map::new();
        if walk(&mut layout, &qualify) {
            patch.insert("layout".into(), layout);
        }
        if let Some(mut bench) = b.bench.clone() {
            let mut any = false;
            for e in bench.as_array_mut().into_iter().flatten() {
                if let Some(full) = e.get("agent").and_then(|a| a.as_str()).and_then(qualify) {
                    e["agent"] = Value::String(full);
                    any = true;
                }
            }
            if any {
                patch.insert("bench".into(), bench);
            }
        }
        if let Some(order) = b.tab_order.clone() {
            let mut any = false;
            let order: Vec<Value> = order
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| match v.as_str().and_then(qualify) {
                    Some(full) => {
                        any = true;
                        Value::String(full)
                    }
                    None => v.clone(),
                })
                .collect();
            if any {
                patch.insert("tab_order".into(), Value::Array(order));
            }
        }
        if !patch.is_empty() {
            patch.insert("id".into(), Value::String(b.id.clone()));
            if inner
                .store
                .upsert_board_from_console(&Value::Object(patch))
                .unwrap_or(false)
            {
                changed += 1;
            }
        }
    }
    changed
}
