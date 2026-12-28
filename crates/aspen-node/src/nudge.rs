//! An agent that stopped with work in hand hears from its node (w-2152).
//! Off unless the project turns it on (`settings.nudge`). When an agent has
//! an item in progress, has been idle for a while (`settings.nudge_min`),
//! and has nothing that would wake it, the node sends it one message: go
//! on, or say on the item what you're waiting for. If it stops again and
//! the item is as it was, the operator hears of it, and the node sends
//! nothing more until the operator writes to the agent or the item changes.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::node::{ManagedSession, Node, NodeInner, TurnState};
use crate::store::Board;
use crate::work::WorkItem;

/// Minutes an agent is idle before the message, unless the project says.
pub const AFTER_MIN: u64 = 5;
/// Messages in a row without a word from the operator, however much the
/// items change: an agent that writes "still waiting" on its item at each
/// message would otherwise be asked all night.
const IN_A_ROW: u32 = 3;
const READ_EVERY_SECS: f64 = 110.0;

pub fn on_for(b: &Board) -> bool {
    crate::projects::work_on(b)
        && b.settings
            .as_ref()
            .and_then(|s| s.get("nudge"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
}

pub(crate) fn after_secs(b: &Board) -> f64 {
    let min = b
        .settings
        .as_ref()
        .and_then(|s| s.get("nudge_min"))
        .and_then(|v| v.as_u64())
        .filter(|m| *m > 0)
        .unwrap_or(AFTER_MIN);
    (min * 60) as f64
}

/// What the node last did about an agent. Kept in a file, so a node that
/// starts again doesn't ask again.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Asked {
    /// The items it held, each with the time of its last change.
    items: Vec<(String, f64)>,
    at: f64,
    /// Messages since the operator last wrote.
    times: u32,
    /// The operator heard that it stopped again.
    told: bool,
}

#[derive(Debug, PartialEq)]
enum Next {
    Nothing,
    Ask { times: u32 },
    Tell,
}

/// What to do about an agent that has been idle long enough since
/// `idle_since` and holds `items`. `wrote_at`: when the operator last
/// wrote to it, if later than the node's own message.
fn next(
    before: Option<&Asked>,
    items: &[(String, f64)],
    idle_since: f64,
    wrote_at: Option<f64>,
) -> Next {
    let Some(b) = before else {
        return Next::Ask { times: 1 };
    };
    if wrote_at.is_some_and(|t| t > b.at) {
        return Next::Ask { times: 1 };
    }
    // The message didn't reach it, or its turn hasn't ended.
    if idle_since <= b.at {
        return Next::Nothing;
    }
    if b.items != items && b.times < IN_A_ROW {
        return Next::Ask { times: b.times + 1 };
    }
    if b.told {
        Next::Nothing
    } else {
        Next::Tell
    }
}

static FILE: Mutex<()> = Mutex::new(());

fn path(inner: &NodeInner) -> Option<PathBuf> {
    inner.data_dir.as_ref().map(|d| d.join("nudges.json"))
}

fn load(inner: &NodeInner) -> BTreeMap<String, Asked> {
    path(inner)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn keep(inner: &NodeInner, agent: &str, asked: Asked) -> anyhow::Result<()> {
    let _g = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = path(inner) else {
        return Ok(());
    };
    let mut all = load(inner);
    all.insert(agent.to_owned(), asked);
    aspen_core::wholefile::write(&p, serde_json::to_vec_pretty(&all)?)?;
    Ok(())
}

/// The items `agent` has in hand: in progress and its own. An item with a
/// part that isn't done is a heading over its parts, not work in hand.
pub fn in_hand(all: &[WorkItem], agent: &str, node: &str) -> Vec<WorkItem> {
    all.iter()
        .filter(|w| w.status == "in_progress" && w.is_for(agent, node))
        .filter(|w| !w.has_open_parts(all))
        .cloned()
        .collect()
}

fn message(items: &[WorkItem]) -> String {
    let which: Vec<String> = items
        .iter()
        .map(|w| format!("{} \u{2014} {}", w.id, w.title))
        .collect();
    let (them, it) = match items {
        [_] => ("this item", "the item"),
        _ => ("these items", "the item it's about"),
    };
    format!(
        "[work] You stopped with {them} in progress, and nothing is running that would wake you: {}.\n\nIf you can go on, go on now. If it's done, close it with work_close. If you're waiting for someone or something, say what with work_update (a note) and set {it} to blocked; when that arrives, set it back to in_progress.\n\nThis message is from Aspen. It isn't an answer or an approval from the operator.",
        which.join("; ")
    )
}

/// The watchdog's tick: look at each idle agent.
pub fn sweep(inner: &Arc<NodeInner>, now: f64) {
    let sessions: Vec<Arc<ManagedSession>> =
        inner.sessions.lock().unwrap().values().cloned().collect();
    for s in sessions {
        if s.turn_state() != TurnState::Idle {
            continue;
        }
        let Some(idle) = s.summary.lock().unwrap().idle_since else {
            continue;
        };
        if now - idle < 60.0 {
            continue;
        }
        let inner = inner.clone();
        tokio::spawn(async move {
            if let Err(e) = look(&inner, &s, idle, now).await {
                tracing::warn!(agent = %s.name, err = %e, "not told that it stopped with work in hand");
            }
        });
    }
}

async fn look(
    inner: &Arc<NodeInner>,
    s: &Arc<ManagedSession>,
    idle: f64,
    now: f64,
) -> anyhow::Result<()> {
    let name = s.name.as_str();
    let mut held: Vec<WorkItem> = Vec::new();
    for b in crate::projects::of_agent(inner, name) {
        if crate::projects::status(&b) == "active" && on_for(&b) && now - idle >= after_secs(&b) {
            held.extend(in_hand(
                &crate::work::items(inner, &b.id),
                name,
                &inner.node_name(),
            ));
        }
    }
    if held.is_empty() {
        return Ok(());
    }
    let mut key: Vec<(String, f64)> = held.iter().map(|w| (w.id.clone(), w.edited)).collect();
    key.sort_by(|a, b| a.0.cmp(&b.0));
    let before = load(inner).remove(name);
    let wrote_at = s.summary.lock().unwrap().last_ask_at;
    let next = next(before.as_ref(), &key, idle, wrote_at);
    if next == Next::Nothing
        || crate::take::held_back(inner, s).is_some()
        || crate::watchdog::interrupted(s)
        || !time_to_read(name, now)
        || wakes_itself(inner, s, now).await
        || crate::runtimes::working_behind(inner, s).await
    {
        return Ok(());
    }
    // One sender at a time for each agent, as for its queue. Looked at
    // again under it: the checks above took time.
    let Some(_guard) = crate::take::Guard::new(inner, name) else {
        return Ok(());
    };
    if crate::take::held_back(inner, s).is_some()
        || s.summary.lock().unwrap().idle_since != Some(idle)
    {
        return Ok(());
    }
    let first = &held[0];
    match next {
        Next::Nothing => {}
        Next::Ask { times } => {
            // Kept first: a message that fails isn't tried on every tick.
            let mut asked = Asked {
                items: key,
                at: now,
                times,
                told: false,
            };
            keep(inner, name, asked.clone())?;
            let node = Node {
                inner: inner.clone(),
            };
            node.send_operator_message(name, message(&held)).await?;
            // Sending counts as the operator's last word: start after it.
            asked.at = crate::store::now_epoch();
            keep(inner, name, asked)?;
            inner
                .measure
                .count(&crate::measure::WORK_STOPPED, &["asked"]);
            tracing::info!(agent = %name, item = %first.id, times, "told that it stopped with work in hand");
            let _ = inner.store.record_event(
                name,
                "work_nudged",
                json!({ "project": first.project, "id": first.id, "title": first.title }),
            );
        }
        Next::Tell => {
            // A goal's lead hears of it on their own node (steer.rs).
            let led = crate::boards::find(inner, &first.project)
                .is_some_and(|b| crate::project_goal::led_by_another(&b, name));
            inner.measure.count(
                &crate::measure::WORK_STOPPED,
                &[if led { "lead_told" } else { "operator_told" }],
            );
            let b = before.unwrap_or_default();
            keep(
                inner,
                name,
                Asked {
                    items: key,
                    told: true,
                    ..b
                },
            )?;
            if led {
                return Ok(());
            }
            crate::notify::raise(
                inner,
                name,
                "watch",
                &format!("@{name} stopped with {} in progress", first.id),
                Some(&format!(
                    "{}. Aspen asked it to go on, and it stopped again. Aspen won't ask again until you write to it or the item changes.",
                    first.title
                )),
                Some(&format!("/session/{name}")),
            );
        }
    }
    Ok(())
}

/// The last two checks read the agent's transcript, which can be long. An
/// agent that waits for its background work gets them every other minute.
fn time_to_read(agent: &str, now: f64) -> bool {
    static AT: Mutex<BTreeMap<String, f64>> = Mutex::new(BTreeMap::new());
    let mut at = AT.lock().unwrap_or_else(|e| e.into_inner());
    if at.get(agent).is_some_and(|t| now - t < READ_EVERY_SECS) {
        return false;
    }
    at.insert(agent.to_owned(), now);
    true
}

/// Whether the runtime holds a wake-up or a schedule for the agent.
async fn wakes_itself(inner: &Arc<NodeInner>, s: &ManagedSession, now: f64) -> bool {
    if s.harness != aspen_core::Harness::Claude {
        return false;
    }
    let Some(sid) = inner.store.agent_session(&s.name) else {
        return false;
    };
    let (repo, since) = (s.repo.clone(), s.spawned_at);
    tokio::task::spawn_blocking(move || {
        aspen_claude::transcript::wakes_itself(&repo, &sid, since, now)
    })
    .await
    .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(edited: f64) -> Vec<(String, f64)> {
        vec![("w-1".into(), edited)]
    }

    fn asked(edited: f64, at: f64, times: u32, told: bool) -> Asked {
        Asked {
            items: items(edited),
            at,
            times,
            told,
        }
    }

    #[test]
    fn once_for_each_stop_then_the_operator_hears() {
        // Never asked.
        assert_eq!(next(None, &items(1.0), 10.0, None), Next::Ask { times: 1 });
        // Asked; it hasn't stopped again.
        let a = asked(1.0, 20.0, 1, false);
        assert_eq!(next(Some(&a), &items(1.0), 10.0, Some(19.0)), Next::Nothing);
        // It stopped again on the same item: the operator, once.
        assert_eq!(next(Some(&a), &items(1.0), 30.0, Some(19.0)), Next::Tell);
        let told = asked(1.0, 20.0, 1, true);
        assert_eq!(next(Some(&told), &items(1.0), 30.0, None), Next::Nothing);
        // The item changed, or the operator wrote.
        assert_eq!(
            next(Some(&told), &items(2.0), 30.0, None),
            Next::Ask { times: 2 }
        );
        assert_eq!(
            next(Some(&told), &items(1.0), 30.0, Some(25.0)),
            Next::Ask { times: 1 }
        );
    }

    #[test]
    fn changes_to_the_item_dont_make_it_endless() {
        let a = asked(1.0, 20.0, IN_A_ROW, false);
        assert_eq!(next(Some(&a), &items(2.0), 30.0, None), Next::Tell);
        let a = asked(2.0, 20.0, IN_A_ROW, true);
        assert_eq!(next(Some(&a), &items(3.0), 40.0, None), Next::Nothing);
    }

    fn item(id: &str, status: &str, parent: Option<&str>) -> WorkItem {
        serde_json::from_value(json!({
            "id": id, "project": "p", "title": id, "status": status, "assignee": "a@r",
            "parent": parent, "by": "a@r", "at": 0.0,
        }))
        .unwrap()
    }

    #[test]
    fn a_heading_is_not_work_in_hand() {
        let ids = |all: &[WorkItem]| -> Vec<String> {
            in_hand(all, "a@r", "n").into_iter().map(|w| w.id).collect()
        };
        let top = item("top", "in_progress", None);
        assert_eq!(ids(std::slice::from_ref(&top)), ["top"]);
        assert!(ids(&[top.clone(), item("part", "open", Some("top"))]).is_empty());
        assert_eq!(
            ids(&[top.clone(), item("part", "in_progress", Some("top"))]),
            ["part"]
        );
        assert_eq!(ids(&[top, item("part", "done", Some("top"))]), ["top"]);
    }

    #[test]
    fn off_unless_turned_on() {
        let b = |s: serde_json::Value| -> Board {
            serde_json::from_value(
                json!({ "id": "p", "name": "P", "layout": {}, "updated_at": 0.0, "settings": s }),
            )
            .unwrap()
        };
        assert!(!on_for(&b(json!({ "work": true, "take_work": true }))));
        assert!(on_for(&b(json!({ "work": true, "nudge": true }))));
        assert!(!on_for(&b(json!({ "nudge": true }))));
        assert_eq!(after_secs(&b(json!({}))), 300.0);
        assert_eq!(after_secs(&b(json!({ "nudge_min": 15 }))), 900.0);
    }
}
