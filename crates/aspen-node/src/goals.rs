//! Claude sessions' goals (`/goal`), kept in each session's summary
//! (`summary.goal`) so the console and peers see them. Read from the
//! transcript on the watchdog's tick: a goal keeps its turn from ending,
//! so turn ends alone would miss it. When a goal is met or cleared, the
//! operator gets a notice.

use std::sync::Arc;

use aspen_claude::goal::Goal;
use aspen_core::Harness;

use crate::node::{ManagedSession, NodeInner};

/// Read every live Claude session's goal; update summaries, tell the
/// operator of goals that ended, and push the roster if anything changed.
pub async fn refresh(inner: &Arc<NodeInner>, sessions: &[Arc<ManagedSession>]) {
    let rows = inner.store.agents().unwrap_or_default();
    let mut changed = false;
    for s in sessions.iter().filter(|s| s.harness == Harness::Claude) {
        let Some(sid) = rows
            .iter()
            .find(|a| a.name == s.name)
            .and_then(|a| a.session_id.clone())
        else {
            continue;
        };
        let repo = s.repo.clone();
        let now = tokio::task::spawn_blocking(move || aspen_claude::goal::goal(&repo, &sid))
            .await
            .unwrap_or(None);
        let before = {
            let mut sum = s.summary.lock().unwrap();
            if sum.goal == now {
                continue;
            }
            std::mem::replace(&mut sum.goal, now.clone())
        };
        changed = true;
        let t = crate::store::now_epoch();
        if let Some((title, body)) = ended_notice(&s.name, before.as_ref(), now.as_ref(), t) {
            crate::notify::raise(
                inner,
                &s.name,
                "goal",
                &title,
                Some(&body),
                Some(&format!("/session/{}", s.name)),
            );
        }
    }
    if changed {
        crate::federation::broadcast_roster(inner);
    }
}

/// A goal that ends this long before the node first sees it is still
/// news: one set and met between two reads (the tick is 30 s).
const RECENT_SECS: f64 = 90.0;

/// The notice for a goal that ended: met or cleared. Seen active before,
/// or first seen already ended within `RECENT_SECS` (a quick goal). None
/// for anything else, such as an old goal read again after a restart.
fn ended_notice(
    agent: &str,
    before: Option<&Goal>,
    now: Option<&Goal>,
    t: f64,
) -> Option<(String, String)> {
    let n = now?;
    if n.active {
        return None;
    }
    let seen_active = before.is_some_and(|b| b.active && b.condition == n.condition);
    let was_over = before.is_some_and(|b| !b.active && b.condition == n.condition);
    let recent = n
        .ended_at
        .as_deref()
        .and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok())
        .is_some_and(|e| t - (e.timestamp_millis() as f64 / 1000.0) < RECENT_SECS);
    if !(seen_active || (recent && !was_over)) {
        return None;
    }
    let bare = crate::addr::bare(agent);
    match n.ended.as_deref() {
        Some("met") => {
            let mut parts = Vec::new();
            if let Some(ms) = n.duration_ms {
                parts.push(duration(ms));
            }
            if let Some(t) = n.tokens {
                parts.push(format!("{} tokens", thousands(t)));
            }
            let took = if parts.is_empty() {
                String::new()
            } else {
                format!(" It took {}.", parts.join(" and "))
            };
            Some((
                format!("@{bare} met its goal"),
                format!(
                    "Goal: \u{201c}{}\u{201d}.{took}{}",
                    n.condition,
                    n.last_reason
                        .as_deref()
                        .map(|r| format!(" The check said: {r}"))
                        .unwrap_or_default()
                ),
            ))
        }
        Some("cleared") => Some((
            format!("@{bare}'s goal was cleared"),
            format!(
                "Goal: \u{201c}{}\u{201d}. It was cleared before it was met.",
                n.condition
            ),
        )),
        _ => None,
    }
}

fn duration(ms: u64) -> String {
    let m = ms / 60_000;
    match m {
        0 => "under a minute".into(),
        1..=59 => format!("{m} min"),
        _ => format!("{} h {} min", m / 60, m % 60),
    }
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// One line for the watchdog's quiet notice: a goal keeps this turn going.
pub fn driving(sess: &ManagedSession) -> Option<String> {
    let sum = sess.summary.lock().unwrap();
    let g = sum.goal.as_ref().filter(|g| g.active)?;
    Some(format!(
        "A goal keeps @{}'s turn going: \u{201c}{}\u{201d}.",
        crate::addr::bare(&sess.name),
        g.condition
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(active: bool, ended: Option<&str>) -> Goal {
        Goal {
            condition: "ship it".into(),
            active,
            ended: ended.map(str::to_owned),
            duration_ms: Some(3_900_000),
            tokens: Some(1_946_801),
            last_reason: Some("done".into()),
            ..Default::default()
        }
    }

    #[test]
    fn only_a_goal_seen_to_end_is_news() {
        let t0 = 2_000_000_000.0;
        let active = g(true, None);
        let met = g(false, Some("met"));
        let (t, b) = ended_notice("main@augrid", Some(&active), Some(&met), t0).unwrap();
        assert_eq!(t, "@main met its goal");
        assert!(b.contains("1 h 5 min and 1,946,801 tokens"), "{b}");
        let cleared = g(false, Some("cleared"));
        let (t, _) = ended_notice("a@r", Some(&active), Some(&cleared), t0).unwrap();
        assert!(t.contains("cleared"));
        // An old goal read after a start, or one already over: nothing.
        assert!(ended_notice("a@r", None, Some(&met), t0).is_none());
        assert!(ended_notice("a@r", Some(&met), Some(&met), t0).is_none());
        assert!(ended_notice("a@r", Some(&active), Some(&active), t0).is_none());
        // Set and met between two reads: first seen ended, a moment ago.
        let quick = Goal {
            ended_at: Some("2033-05-18T03:33:10.000Z".into()),
            ..met.clone()
        };
        let t1 = t0 + 30.0; // 2033-05-18T03:33:50Z
        assert!(ended_notice("a@r", None, Some(&quick), t1).is_some());
        assert!(ended_notice("a@r", None, Some(&quick), t1 + 600.0).is_none());
    }
}
