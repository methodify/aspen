//! Queued messages (PROPOSALS-2026-12-F §F3): what the operator lines up
//! for an agent's next turn. The queue lives on the node, so it survives
//! the console closing and reads the same from every device. When the
//! agent finishes a turn and stays idle, the node sends the first queued
//! message as its own turn; then the next, one per turn. A paused agent
//! (a usage limit) holds its queue until the pause clears.

use std::sync::Arc;

use anyhow::{anyhow, Result};

use crate::node::{ManagedSession, Node, NodeInner, TurnState};
use crate::store::QueuedInput;

/// After a turn ends, wait this long before sending the next queued
/// message: held mid-turn input and bus mail go first, and either may
/// start a turn of its own.
const AFTER_TURN_MS: u64 = 2500;

/// Keep the session's queued count (the fleet views read it) in step.
pub fn recount(inner: &Arc<NodeInner>, sess: &ManagedSession) {
    let n = inner.store.queue(&sess.name).map(|q| q.len()).unwrap_or(0);
    sess.summary.lock().unwrap().queued = n;
}

/// The turn ended (or the session started): send the next queued message
/// once the agent has stayed idle a moment.
pub fn after_turn(inner: Arc<NodeInner>, sess: Arc<ManagedSession>) {
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(AFTER_TURN_MS)).await;
        match deliver_next(&inner, &sess.name).await {
            // Nothing queued: the next work item, if it takes work (§G4).
            Ok(false) => {
                if let Err(e) = crate::take::after_idle(&inner, &sess.name).await {
                    tracing::warn!(agent = %sess.name, err = %e, "next work item not sent");
                }
            }
            Ok(true) => {}
            Err(e) => tracing::warn!(agent = %sess.name, err = %e, "queued message not sent"),
        }
    });
}

/// Send the first queued message if the agent is idle and not paused.
/// Returns whether one was sent.
pub async fn deliver_next(inner: &Arc<NodeInner>, name: &str) -> Result<bool> {
    let Some(sess) = inner.live(name) else {
        return Ok(false);
    };
    if sess.turn_state() == TurnState::Busy || sess.summary.lock().unwrap().limit.is_some() {
        return Ok(false);
    }
    if !settled(inner, &sess) {
        return Ok(false);
    }
    // One sender at a time per agent (a turn end and an add can race).
    if !inner.queue_sending.lock().unwrap().insert(name.to_owned()) {
        return Ok(false);
    }
    let _guard = Sending {
        inner: inner.clone(),
        name: name.to_owned(),
    };
    let Some(first) = inner.store.queue(name)?.into_iter().next() else {
        return Ok(false);
    };
    let node = Node {
        inner: inner.clone(),
    };
    node.send_operator_message(name, first.text.clone()).await?;
    inner.store.queue_remove(name, &first.id)?;
    recount(inner, &sess);
    crate::federation::broadcast_roster(inner);
    Ok(true)
}

/// Idle for a moment, with nothing the harness still holds: Claude keeps
/// a message written during a turn for its next request, and takes it up
/// on its own when the turn ends. Sending then would join that turn. The
/// turn it starts ends with another `after_turn`.
pub(crate) fn settled(inner: &Arc<NodeInner>, sess: &ManagedSession) -> bool {
    let now = crate::store::now_epoch();
    let Some(idle) = sess.summary.lock().unwrap().idle_since else {
        return false;
    };
    if now - idle < (AFTER_TURN_MS as f64 / 1000.0) - 0.5 {
        return false;
    }
    if sess.harness != aspen_core::Harness::Claude {
        return true;
    }
    let inputs = inner
        .store
        .inputs_since(&sess.name, now - 600.0)
        .unwrap_or_default();
    let held = inputs
        .iter()
        .any(|i| i.acked_at.is_none() && i.source != "boundary");
    let taken_up = inputs.iter().any(|i| i.acked_at.is_some_and(|a| a > idle));
    !held && !taken_up
}

struct Sending {
    inner: Arc<NodeInner>,
    name: String,
}

impl Drop for Sending {
    fn drop(&mut self) {
        self.inner.queue_sending.lock().unwrap().remove(&self.name);
    }
}

/// What the console can do to a queue.
pub async fn act(
    inner: &Arc<NodeInner>,
    name: &str,
    body: &serde_json::Value,
) -> Result<Vec<QueuedInput>> {
    let sess = inner
        .live(name)
        .ok_or_else(|| anyhow!("no running agent named @{name}"))?;
    let s = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("");
    let action = s("action");
    let id = s("id");
    match action {
        "add" => {
            let text = s("text").trim();
            if text.is_empty() {
                return Err(anyhow!("nothing to queue"));
            }
            inner.store.queue_add(name, text)?;
        }
        "edit" => {
            let text = s("text").trim();
            if text.is_empty() {
                return Err(anyhow!(
                    "a queued message can't be empty; remove it instead"
                ));
            }
            if !inner.store.queue_edit(name, id, text)? {
                return Err(anyhow!("that message has already been sent"));
            }
        }
        "remove" => {
            inner.store.queue_remove(name, id)?;
        }
        "move" => {
            let by = body.get("by").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            inner.store.queue_move(name, id, by)?;
        }
        "send" => {
            // Send now: steer it into the running turn (or start one).
            let item = inner
                .store
                .queue_remove(name, id)?
                .ok_or_else(|| anyhow!("that message has already been sent"))?;
            let node = Node {
                inner: inner.clone(),
            };
            node.send_operator_message(name, item.text).await?;
        }
        other => return Err(anyhow!("unknown queue action '{other}'")),
    }
    recount(inner, &sess);
    crate::federation::broadcast_roster(inner);
    if action == "add" {
        // Idle already (the turn ended while it was being typed): send it
        // once the agent has settled.
        after_turn(inner.clone(), sess.clone());
    }
    inner.store.queue(name)
}
