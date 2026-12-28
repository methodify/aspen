//! Agents take ready work when idle (PROPOSALS-2026-12-G §G4). Off unless
//! the project turns it on (`settings.take_work`), with a per-agent choice
//! of on, off, or as the project says (`settings.take_agents`), and what
//! members take (`settings.take`): assigned, then ready (the default), or
//! assigned only. When such an agent goes idle (not paused, not asking
//! the operator, nothing queued from slate F), the node claims its next
//! item and sends it as an ordinary message. One item in progress per
//! agent; permission prompts apply as always.

use std::sync::Arc;

use anyhow::Result;
use serde_json::{json, Value};

use crate::node::{ManagedSession, Node, NodeInner, TurnState};
use crate::store::Board;

/// The per-agent choice on a project: Some(on/off), or None (as the
/// project says).
pub fn agent_choice(b: &Board, agent: &str) -> Option<bool> {
    b.settings
        .as_ref()
        .and_then(|s| s.get("take_agents"))
        .and_then(|m| m.get(agent))
        .and_then(|v| v.as_bool())
}

/// Whether the agent takes ready work on this project.
pub fn on_for(b: &Board, agent: &str) -> bool {
    if !crate::projects::work_on(b) || crate::project_goal::paused(b) {
        return false;
    }
    agent_choice(b, agent).unwrap_or_else(|| {
        b.settings
            .as_ref()
            .and_then(|s| s.get("take_work"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    })
}

/// Members take only items assigned to them.
pub fn assigned_only(b: &Board) -> bool {
    b.settings
        .as_ref()
        .and_then(|s| s.get("take"))
        .and_then(|v| v.as_str())
        == Some("assigned_only")
}

/// The agent's take state across its projects, for the console:
/// `{choice: "on"|"off"|"project", on: bool}` (on: it takes work on any).
pub fn state_json(inner: &Arc<NodeInner>, agent: &str) -> Value {
    let boards: Vec<Board> = crate::projects::of_agent(inner, agent)
        .into_iter()
        .filter(|b| crate::projects::status(b) == "active" && crate::projects::work_on(b))
        .collect();
    if boards.is_empty() {
        return Value::Null;
    }
    let choices: Vec<Option<bool>> = boards.iter().map(|b| agent_choice(b, agent)).collect();
    let choice = match choices.first().copied().flatten() {
        _ if choices.windows(2).any(|w| w[0] != w[1]) => "mixed",
        Some(true) => "on",
        Some(false) => "off",
        None => "project",
    };
    json!({ "choice": choice, "on": boards.iter().any(|b| on_for(b, agent)) })
}

/// Set the agent's choice on every project it is on: "on", "off", or
/// "project" (as the project says).
pub fn set_choice(inner: &Arc<NodeInner>, agent: &str, choice: &str) -> Result<usize> {
    let v = match choice {
        "on" => Value::Bool(true),
        "off" => Value::Bool(false),
        "project" => Value::Null,
        other => anyhow::bail!("choice must be on, off or project, not {other:?}"),
    };
    let mut n = 0;
    for b in crate::projects::of_agent(inner, agent) {
        let mut settings = b.settings.clone().unwrap_or_else(|| json!({}));
        if !settings.is_object() {
            settings = json!({});
        }
        let map = settings
            .as_object_mut()
            .expect("an object")
            .entry("take_agents")
            .or_insert_with(|| json!({}));
        if !map.is_object() {
            *map = json!({});
        }
        let m = map.as_object_mut().expect("an object");
        if v.is_null() {
            m.remove(agent);
        } else {
            m.insert(agent.to_owned(), v.clone());
        }
        crate::boards::patch_and_notify(inner, &json!({ "id": b.id, "settings": settings }))?;
        n += 1;
    }
    crate::federation::broadcast_roster(inner);
    if choice != "off" {
        poke_agent(inner.clone(), agent.to_owned());
    }
    Ok(n)
}

/// The text an agent gets with its next item.
fn message(b: &Board, w: &crate::work::WorkItem, parts: usize) -> String {
    let mut out = format!(
        "[work] Your next item on the project \u{201c}{}\u{201d}: {} \u{2014} {} (priority {}, {}).",
        b.name, w.id, w.title, w.priority, w.kind
    );
    if !w.body.trim().is_empty() {
        out.push_str("\n\n");
        out.push_str(w.body.trim());
    }
    if crate::standards::about(w).is_some() {
        out.push_str("\n\nIt is now in progress and assigned to you. It closes when you answer with standards_review.");
        return out;
    }
    if parts > 0 {
        out.push_str(&format!(
            "\n\nThis is a heading, and everything under it is done ({parts} {}). Check the whole against what it says. If it's all there, close it with work_close and a short reason. If something is missing, add it with work_add and this item as its parent, and set this one back to open: you get it again when those are done.\n\nIt is now in progress and assigned to you.",
            if parts == 1 { "part" } else { "parts" }
        ));
        return out;
    }
    out.push_str(
        "\n\nIt is now in progress and assigned to you. When it is done, close it with work_close and a short reason. If you can't finish it, say why with work_update (a note) and set it back to open or blocked.",
    );
    out
}

/// The agent went idle (after the queue had its turn): take the next
/// item if it should. Returns whether it sent one.
pub async fn after_idle(inner: &Arc<NodeInner>, name: &str) -> Result<bool> {
    take_next(inner, name, true).await
}

/// Take the next item if the agent should; `say_why` logs what held it
/// back (the sweep looks every tick and stays quiet).
async fn take_next(inner: &Arc<NodeInner>, name: &str, say_why: bool) -> Result<bool> {
    let Some(sess) = inner.live(name) else {
        return Ok(false);
    };
    let boards: Vec<Board> = crate::projects::of_agent(inner, name)
        .into_iter()
        .filter(|b| crate::projects::status(b) == "active" && on_for(b, name))
        .filter(|b| !crate::project_goal::waits_at_stage(inner, b))
        .collect();
    if boards.is_empty() {
        return Ok(false);
    }
    // One item in progress per agent, across its projects. A heading over
    // items that aren't done is not one (w-80f3).
    let holding = crate::projects::of_agent(inner, name).iter().any(|b| {
        !crate::nudge::in_hand(&crate::work::items(inner, &b.id), name, &inner.node_name())
            .is_empty()
    });
    let why = if holding {
        Some("it has an item in progress")
    } else {
        held_back(inner, &sess)
    };
    if let Some(why) = why {
        // Say why when there is work it would have taken, so a missed
        // hand-off can be read from the log (2026-12-20: one turn end
        // sent nothing and left no trace).
        if say_why
            && boards
                .iter()
                .any(|b| crate::work::next_for(inner, &b.id, name, assigned_only(b)).is_some())
        {
            tracing::info!(agent = %name, why, "ready work not taken yet");
        }
        return Ok(false);
    }
    // One sender at a time per agent: the queue's guard.
    let Some(_guard) = Guard::new(inner, name) else {
        return Ok(false);
    };
    for b in boards {
        let Some(next) = crate::work::next_for(inner, &b.id, name, assigned_only(&b)) else {
            continue;
        };
        let item = crate::work::claim(inner, &b, name, &next.id)?;
        let node = Node {
            inner: inner.clone(),
        };
        let parts = item.parts(&crate::work::items(inner, &b.id));
        if let Err(e) = node
            .send_operator_message(name, message(&b, &item, parts))
            .await
        {
            // Not sent: give the item back.
            let _ = crate::work::update(
                inner,
                &b,
                name,
                &item.id,
                crate::work::Patch {
                    status: Some("open".into()),
                    assignee: Some(String::new()),
                    ..Default::default()
                },
            );
            return Err(e);
        }
        inner.measure.count(
            &crate::measure::WORK_GIVEN,
            &[if parts > 0 { "heading" } else { "item" }],
        );
        let _ = inner.store.record_event(
            name,
            "work_taken",
            json!({ "project": b.id, "id": item.id, "title": item.title }),
        );
        return Ok(true);
    }
    Ok(false)
}

/// What holds the agent back from a new item, if anything: busy, paused,
/// asking the operator, recapping, something queued, or not yet settled.
pub(crate) fn held_back(inner: &Arc<NodeInner>, sess: &ManagedSession) -> Option<&'static str> {
    if sess.turn_state() == TurnState::Busy {
        return Some("busy");
    }
    if sess.summary.lock().unwrap().limit.is_some() {
        return Some("paused by a usage limit");
    }
    if sess
        .broker
        .as_ref()
        .is_some_and(|b| !b.open_prompts().is_empty())
    {
        return Some("asking the operator");
    }
    if sess.recap.lock().unwrap().is_some() {
        return Some("recapping");
    }
    if !inner
        .store
        .queue(&sess.name)
        .map(|q| q.is_empty())
        .unwrap_or(false)
    {
        return Some("messages queued");
    }
    if !crate::queue::settled(inner, sess) {
        return Some("not settled");
    }
    None
}

/// The watchdog's tick: look again for idle agents that take work and
/// have been idle a while, in case a turn end or a change was missed.
pub fn sweep(inner: &Arc<NodeInner>, now: f64) {
    let sessions: Vec<Arc<ManagedSession>> =
        inner.sessions.lock().unwrap().values().cloned().collect();
    for s in sessions {
        if s.turn_state() != TurnState::Idle {
            continue;
        }
        let idle = s.summary.lock().unwrap().idle_since;
        if !idle.is_some_and(|t| now - t >= SWEEP_IDLE_SECS) {
            continue;
        }
        let on = crate::projects::of_agent(inner, &s.name)
            .iter()
            .any(|b| crate::projects::status(b) == "active" && on_for(b, &s.name));
        if on {
            let inner = inner.clone();
            tokio::spawn(async move {
                if let Err(e) = take_next(&inner, &s.name, false).await {
                    tracing::warn!(agent = %s.name, err = %e, "next work item not sent");
                }
            });
        }
    }
}

/// How long an agent stays idle before the sweep looks for it.
const SWEEP_IDLE_SECS: f64 = 60.0;

pub(crate) struct Guard {
    inner: Arc<NodeInner>,
    name: String,
}

impl Guard {
    /// `None` while another sender has the agent.
    pub(crate) fn new(inner: &Arc<NodeInner>, name: &str) -> Option<Self> {
        inner
            .queue_sending
            .lock()
            .unwrap()
            .insert(name.to_owned())
            .then(|| Guard {
                inner: inner.clone(),
                name: name.to_owned(),
            })
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.inner.queue_sending.lock().unwrap().remove(&self.name);
    }
}

/// Look again for one agent, a moment from now.
pub fn poke_agent(inner: Arc<NodeInner>, name: String) {
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        if let Err(e) = after_idle(&inner, &name).await {
            tracing::warn!(agent = %name, err = %e, "next work item not sent");
        }
    });
}

/// Something changed on a project (an item became ready, a setting was
/// turned on): look again for its idle local members.
pub fn poke_project(inner: &Arc<NodeInner>, project: &str) {
    let Some(b) = crate::boards::find(inner, project) else {
        return;
    };
    if crate::projects::status(&b) != "active" {
        return;
    }
    for m in crate::topology::board_panes(inner, &b) {
        if !on_for(&b, &m) {
            continue;
        }
        if let Some(s) = inner.live(&m) {
            if s.turn_state() == TurnState::Idle {
                poke_agent(inner.clone(), m);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(settings: Value) -> Board {
        serde_json::from_value(json!({
            "id": "p", "name": "P", "layout": {}, "updated_at": 0.0, "settings": settings,
        }))
        .unwrap()
    }

    #[test]
    fn off_unless_turned_on() {
        assert!(!on_for(&board(json!({ "work": true })), "a@r"));
        assert!(on_for(
            &board(json!({ "work": true, "take_work": true })),
            "a@r"
        ));
        // Work items off for the project: nobody takes anything.
        assert!(!on_for(&board(json!({ "take_work": true })), "a@r"));
        assert!(!on_for(
            &board(json!({ "take_agents": { "a@r": true } })),
            "a@r"
        ));
    }

    #[test]
    fn the_agent_choice_wins() {
        let b = board(
            json!({ "work": true, "take_work": true, "take_agents": { "a@r": false, "b@r": true } }),
        );
        assert!(!on_for(&b, "a@r"));
        assert!(on_for(&b, "b@r"));
        assert!(on_for(&b, "c@r"));
        let b = board(json!({ "work": true, "take_agents": { "b@r": true } }));
        assert!(on_for(&b, "b@r"));
        assert!(!on_for(&b, "c@r"));
    }

    #[test]
    fn a_heading_asks_for_a_check_of_the_whole() {
        let w: crate::work::WorkItem = serde_json::from_value(json!({
            "id": "w-1", "project": "p", "title": "Stage 1", "by": "a@r", "at": 0.0,
        }))
        .unwrap();
        let b = board(json!({}));
        assert!(message(&b, &w, 3).contains("done (3 parts). Check the whole"));
        assert!(!message(&b, &w, 0).contains("heading"));
    }

    #[test]
    fn what_they_take() {
        assert!(!assigned_only(&board(json!({}))));
        assert!(assigned_only(&board(json!({ "take": "assigned_only" }))));
    }
}
