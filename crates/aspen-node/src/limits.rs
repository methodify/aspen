//! Usage limits (PROPOSALS-2026-12-F §F1): when a subscription's 5-hour
//! or weekly window runs out, every agent on that account stops at once.
//! The node marks each one paused until the reset, raises one notice for
//! all the agents one limit stopped, and, where the operator asked for
//! it, tells a paused agent to continue once the limit resets.

use std::sync::Arc;

use crate::node::{ManagedSession, Node, NodeInner, TurnState};

/// What the operator is told to send at the reset.
pub const CONTINUE_TEXT: &str = "Your usage limit has reset. Continue where you left off.";

/// Seconds after the reset before continuing (the provider's clock and
/// ours differ a little).
const AFTER_RESET: f64 = 60.0;

/// Seconds the node waits after the first agent stops, to gather the
/// others one limit stopped into one notice.
const GATHER: u64 = 20;

/// An agent a usage limit stopped.
#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct LimitState {
    /// The window, as the runtime names it (`five_hour`, `seven_day`, …).
    pub limit: String,
    /// When it resets, epoch seconds, when the runtime said.
    pub resets_at: Option<f64>,
    /// When the agent was stopped.
    pub since: f64,
    /// It was in the middle of work when it stopped.
    pub mid_turn: bool,
    /// Continue when the limit resets: from the project's setting, or
    /// asked for this pause from the console.
    pub continue_at_reset: bool,
    /// The project setting is why (so the console can say so).
    #[serde(default)]
    pub by_project: bool,
}

/// A limit's name for people: "Claude's 5-hour limit".
pub fn describe(harness: aspen_core::Harness, limit: &str) -> String {
    let who = match harness {
        aspen_core::Harness::Claude => "Claude",
        aspen_core::Harness::Codex => "Codex",
        aspen_core::Harness::Agy => "agy",
    };
    let what = match limit {
        "five_hour" => "5-hour limit".to_owned(),
        "seven_day" => "weekly limit".to_owned(),
        "seven_day_opus" => "weekly Opus limit".to_owned(),
        "seven_day_sonnet" => "weekly Sonnet limit".to_owned(),
        "usage" | "" => "usage limit".to_owned(),
        other => format!("{} limit", other.replace('_', " ")),
    };
    format!("{who}'s {what}")
}

/// "in 2h 10m" / "in 4m" / "now".
pub fn until(resets_at: f64, now: f64) -> String {
    let s = (resets_at - now).max(0.0) as u64;
    if s < 60 {
        "now".to_owned()
    } else if s < 3600 {
        format!("in {}m", s / 60)
    } else if s < 86400 {
        format!("in {}h {}m", s / 3600, (s % 3600) / 60)
    } else {
        format!("in {}d {}h", s / 86400, (s % 86400) / 3600)
    }
}

/// Whether any of the agent's projects asks to continue at the reset.
fn project_continues(inner: &Arc<NodeInner>, name: &str) -> bool {
    crate::projects::of_agent(inner, name).iter().any(|b| {
        b.settings
            .as_ref()
            .and_then(|s| s.get("continue_at_reset"))
            .and_then(|v| v.as_bool())
            == Some(true)
    })
}

/// The runtime reported a usage limit for this agent.
pub fn on_event(
    inner: &Arc<NodeInner>,
    sess: &Arc<ManagedSession>,
    limit: &str,
    blocked: bool,
    resets_at: Option<f64>,
) {
    if !blocked {
        if clear(sess) {
            crate::federation::broadcast_roster(inner);
            crate::queue::after_turn(inner.clone(), sess.clone());
        }
        return;
    }
    let now = crate::store::now_epoch();
    let state = {
        let mut s = sess.summary.lock().unwrap();
        // The same pause, reported again (each blocked reply repeats it).
        if let Some(cur) = s.limit.as_mut() {
            if cur.limit == limit && (resets_at.is_none() || cur.resets_at == resets_at) {
                return;
            }
            cur.limit = limit.to_owned();
            cur.resets_at = resets_at.or(cur.resets_at);
            cur.clone()
        } else {
            let by_project = project_continues(inner, &sess.name);
            let mid_turn = sess.turn_state() == TurnState::Busy;
            let st = LimitState {
                limit: limit.to_owned(),
                resets_at,
                since: now,
                mid_turn,
                continue_at_reset: continues_at_reset(by_project, mid_turn),
                by_project,
            };
            s.limit = Some(st.clone());
            st
        }
    };
    let _ = inner.store.record_event(
        &sess.name,
        "usage_limit",
        serde_json::json!({ "limit": state.limit, "resets_at": state.resets_at }),
    );
    crate::federation::broadcast_roster(inner);
    gather_notice(inner, sess.harness, &state);
    if let Some(at) = state.resets_at {
        schedule_continue(inner.clone(), sess.clone(), state.since, at);
    }
}

/// Whether a new pause continues at the reset by the project's setting:
/// only for an agent the limit stopped in the middle of work. One that was
/// idle stays idle, as the project menu says. (The operator can still turn
/// it on for one pause from the status line.)
fn continues_at_reset(by_project: bool, mid_turn: bool) -> bool {
    by_project && mid_turn
}

/// The agent is working again (a real reply, the runtime said allowed, or
/// the operator wrote to it): the pause is over.
pub fn clear(sess: &ManagedSession) -> bool {
    sess.summary.lock().unwrap().limit.take().is_some()
}

/// Continue at the reset for this pause, or not (the console's toggle).
pub fn set_continue(sess: &ManagedSession, on: bool) -> anyhow::Result<LimitState> {
    let mut s = sess.summary.lock().unwrap();
    let cur = s
        .limit
        .as_mut()
        .ok_or_else(|| anyhow::anyhow!("@{} is not paused by a usage limit", sess.name))?;
    cur.continue_at_reset = on;
    if !on {
        cur.by_project = false;
    }
    Ok(cur.clone())
}

/// One notice per limit and reset: the first agent it stops starts a
/// short wait; then every agent on this node paused by the same limit and
/// reset is named in one notice.
fn gather_notice(inner: &Arc<NodeInner>, harness: aspen_core::Harness, st: &LimitState) {
    let key = format!(
        "{}:{}:{}",
        harness.as_str(),
        st.limit,
        st.resets_at.map(|t| t as i64).unwrap_or(0)
    );
    {
        let mut seen = inner.limit_notices.lock().unwrap();
        if !seen.insert(key.clone()) {
            return;
        }
        // Bounded: old keys are worthless once their resets pass.
        if seen.len() > 256 {
            seen.clear();
            seen.insert(key);
        }
    }
    let inner = inner.clone();
    let st = st.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(GATHER)).await;
        let mut names: Vec<String> = inner
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter(|s| s.harness == harness)
            .filter(|s| {
                s.summary.lock().unwrap().limit.as_ref().is_some_and(|l| {
                    l.limit == st.limit && (l.resets_at == st.resets_at || st.resets_at.is_none())
                })
            })
            .map(|s| s.name.clone())
            .collect();
        if names.is_empty() {
            return;
        }
        names.sort();
        let what = describe(harness, &st.limit);
        let title = match names.len() {
            1 => format!("{what} stopped @{}", names[0]),
            n => format!("{what} stopped {n} agents"),
        };
        let mut body = match st.resets_at {
            Some(t) => format!("It resets {}.", until(t, crate::store::now_epoch())),
            None => "The runtime didn't say when it resets.".to_owned(),
        };
        if names.len() > 1 {
            let list: Vec<String> = names.iter().take(8).map(|n| format!("@{n}")).collect();
            body.push(' ');
            body.push_str(&list.join(", "));
            if names.len() > 8 {
                body.push_str(&format!(" and {} more", names.len() - 8));
            }
            body.push('.');
        }
        let link = format!("/session/{}", names[0]);
        crate::notify::raise(
            &inner,
            &names[0],
            "usage_limit",
            &title,
            Some(&body),
            Some(&link),
        );
    });
}

/// At the reset (plus a minute), continue the agent if it is the same
/// pause, it should continue, and it is idle.
fn schedule_continue(inner: Arc<NodeInner>, sess: Arc<ManagedSession>, since: f64, resets_at: f64) {
    tokio::spawn(async move {
        let wait = (resets_at + AFTER_RESET - crate::store::now_epoch()).max(1.0);
        tokio::time::sleep(std::time::Duration::from_secs_f64(wait)).await;
        // Still this process (not stopped and started again)?
        let same = inner
            .live(&sess.name)
            .is_some_and(|s| Arc::ptr_eq(&s, &sess));
        if !same {
            return;
        }
        let go = {
            let s = sess.summary.lock().unwrap();
            s.limit
                .as_ref()
                .is_some_and(|l| l.since == since && l.continue_at_reset)
        };
        if !go || sess.turn_state() == TurnState::Busy {
            return;
        }
        let node = Node {
            inner: inner.clone(),
        };
        match node
            .send_operator_message(&sess.name, CONTINUE_TEXT.to_owned())
            .await
        {
            Ok(_) => tracing::info!(agent = %sess.name, "continued at the usage limit's reset"),
            Err(e) => tracing::warn!(agent = %sess.name, err = %e, "not continued at the reset"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_work_stopped_mid_turn_continues_by_the_project() {
        assert!(continues_at_reset(true, true));
        assert!(!continues_at_reset(true, false));
        assert!(!continues_at_reset(false, true));
    }

    #[test]
    fn limits_read_as_people_say_them() {
        assert_eq!(
            describe(aspen_core::Harness::Claude, "five_hour"),
            "Claude's 5-hour limit"
        );
        assert_eq!(
            describe(aspen_core::Harness::Codex, "usage"),
            "Codex's usage limit"
        );
        assert_eq!(until(100.0 + 7800.0, 100.0), "in 2h 10m");
        assert_eq!(until(100.0 + 240.0, 100.0), "in 4m");
        assert_eq!(until(50.0, 100.0), "now");
    }
}
