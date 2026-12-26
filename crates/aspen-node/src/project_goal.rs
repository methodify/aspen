//! A project's goal (docs/GOALS.md): what must be true when the work is
//! done, who leads, and how the team decides without the operator.
//!
//! Whose move it is comes from the work items and the team, by the rules in
//! [`whose_move`], and never from a model: a goal costs nothing while the
//! others work, or while everything waits for the operator.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::node::NodeInner;
use crate::store::{now_epoch, Board};
use crate::work_overview::Turn;

/// Wakes a day, unless the project's settings say otherwise.
pub const WAKES: u64 = 24;
/// The most of a goal that start instructions carry.
const TEXT_MAX: usize = 4000;

/// How the team treats an open question.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decide {
    /// The item waits for the operator.
    AskFirst,
    /// Decide what can be undone, and note it.
    #[default]
    Undoable,
    /// Decide everything that isn't on the operator's list.
    AllButList,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Life {
    #[default]
    Active,
    Paused,
    /// Closed as met.
    Met,
    /// Ended without being met.
    Stopped,
}

/// The project record's `goal`, replaced whole like the charter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Goal {
    /// What must be true when it's done.
    pub text: String,
    /// How we'll know: lines that can each be shown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<String>,
    /// The member who steers, by address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    #[serde(default)]
    pub decide: Decide,
    /// What the team always asks the operator about.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub always_ask: String,
    /// At the end of a stage, wait for the operator.
    #[serde(default)]
    pub stage_waits: bool,
    #[serde(default)]
    pub life: Life,
    #[serde(default)]
    pub set_at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<f64>,
}

/// The project's goal, whatever became of it.
pub fn of(b: &Board) -> Option<Goal> {
    let g: Goal = serde_json::from_value(b.goal.clone()?).ok()?;
    (!g.text.trim().is_empty()).then_some(g)
}

/// The goal is paused: members finish what they have, and take nothing new.
pub fn paused(b: &Board) -> bool {
    of(b).is_some_and(|g| g.life == Life::Paused)
}

fn setting<'a>(b: &'a Board, key: &str) -> Option<&'a serde_json::Value> {
    b.settings.as_ref().and_then(|s| s.get(key))
}

/// The lead may close the goal too, and not only the operators.
pub fn lead_may_close(b: &Board) -> bool {
    setting(b, "goal_close").and_then(|v| v.as_str()) == Some("lead")
}

/// How often a day the lead is woken at most.
pub fn wakes_a_day(b: &Board) -> u64 {
    setting(b, "goal_wakes")
        .and_then(|v| v.as_u64())
        .filter(|n| *n > 0)
        .unwrap_or(WAKES)
}

/// Where the project is with its goal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum Move {
    /// Someone is at work, or takes an item by themselves.
    UnderWay,
    /// Only the lead can get it going.
    NeedsLead { why: Why, items: Vec<String> },
    /// Everything left waits for something only a person can do. What holds
    /// up the most comes first.
    WaitingForYou { items: Vec<String> },
    /// Everything left waits for a date.
    Waiting { items: Vec<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// No open item is left that anybody could do.
    NothingLeft,
    /// What comes next is an outline.
    Outlines,
    /// An item stays where it is until something changes.
    Stuck,
}

/// An open item, as the Work page sees it.
pub struct Left {
    pub id: String,
    pub turn: Turn,
    pub why: &'static str,
    /// Its last note names the operator.
    pub asks: bool,
    /// Another item comes before it.
    pub waits_itself: bool,
    /// How many open items wait on it.
    pub frees: usize,
}

/// Whose move it is. `works`: a member is in a turn, or something of
/// theirs runs in the background, on an item or not.
///
/// What the lead can do comes before what waits for a person: a question
/// that is open for the operator never holds up the rest.
pub fn whose_move(mut left: Vec<Left>, works: bool) -> Move {
    if works
        || left
            .iter()
            .any(|l| matches!(l.turn, Turn::Going | Turn::Next))
    {
        return Move::UnderWay;
    }
    left.sort_by(|a, b| b.frees.cmp(&a.frees).then(a.id.cmp(&b.id)));
    let pick = |f: &dyn Fn(&Left) -> bool| -> Vec<String> {
        left.iter().filter(|l| f(l)).map(|l| l.id.clone()).collect()
    };
    let person = |l: &Left| l.turn == Turn::You || l.why == "person" || (l.why == "said" && l.asks);
    let stuck = pick(&|l| l.turn == Turn::Nobody || (l.why == "said" && !l.asks));
    if !stuck.is_empty() {
        return Move::NeedsLead {
            why: Why::Stuck,
            items: stuck,
        };
    }
    let outlines = pick(&|l| l.why == "outline" && !l.waits_itself);
    if !outlines.is_empty() {
        return Move::NeedsLead {
            why: Why::Outlines,
            items: outlines,
        };
    }
    let you = pick(&person);
    if !you.is_empty() {
        return Move::WaitingForYou { items: you };
    }
    let dated = pick(&|l| l.why == "date");
    if !dated.is_empty() {
        return Move::Waiting { items: dated };
    }
    // Items that wait only on each other never get done by themselves.
    let round = pick(&|l| matches!(l.why, "items" | "parts"));
    if !round.is_empty() {
        return Move::NeedsLead {
            why: Why::Stuck,
            items: round,
        };
    }
    Move::NeedsLead {
        why: Why::NothingLeft,
        items: vec![],
    }
}

/// What a member's start instructions say of the goal.
pub fn instructions(b: &Board, agent: &str) -> Option<String> {
    let g = of(b).filter(|g| g.life == Life::Active)?;
    let mut out = format!("The project's goal: {}", cut(g.text.trim(), TEXT_MAX));
    if !g.lines.is_empty() {
        out.push_str("\nIt's met when each of these can be shown:");
        for l in &g.lines {
            out.push_str(&format!("\n- {l}"));
        }
    }
    match g.lead.as_deref() {
        Some(l) if l == agent => out.push_str(
            "\nYou lead: you plan the next work before the others run out, check each stage when its items are done, and help whoever is stuck. Keep all of it in the work items, so that someone else could take over.",
        ),
        Some(l) => out.push_str(&format!(
            "\n@{l} leads: ask them, not the operator, about the design and what comes next."
        )),
        None => {}
    }
    out.push('\n');
    out.push_str(match g.decide {
        Decide::AskFirst => "When a question is the operator's to decide, ask, set the item to blocked with a note that says what you need from the operator, and go on with other work.",
        Decide::Undoable => "When a question comes up, don't stop to wait for the operator. If the choice can be undone, make it, and record it on the project with project_post as a decision: what you chose, instead of what, and why. If it can't be undone, ask, and go on with other work.",
        Decide::AllButList => "The operator is away. When a question comes up, make the choice, and record it on the project with project_post as a decision: what you chose, instead of what, and why.",
    });
    if !g.always_ask.trim().is_empty() {
        out.push_str(&format!(
            "\nAlways ask the operator first about: {}",
            g.always_ask.trim()
        ));
    }
    Some(out)
}

fn cut(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}\u{2026}", &s[..i]),
        None => s.to_owned(),
    }
}

/// What `goal.state` counts.
pub const STATES: &[&str] = &[
    "under_way",
    "needs_lead",
    "waiting_for_you",
    "waiting",
    "paused",
];

impl Move {
    fn word(&self) -> &'static str {
        match self {
            Move::UnderWay => "under_way",
            Move::NeedsLead { .. } => "needs_lead",
            Move::WaitingForYou { .. } => "waiting_for_you",
            Move::Waiting { .. } => "waiting",
        }
    }
}

/// Whether a patch's goal can be kept.
pub fn check(g: &Value) -> anyhow::Result<()> {
    let g: Goal = serde_json::from_value(g.clone())
        .map_err(|e| anyhow::anyhow!("the goal can't be read: {e}"))?;
    if g.text.chars().count() > TEXT_MAX {
        anyhow::bail!("a goal is at most {TEXT_MAX} characters; put the rest in a project file");
    }
    if g.text.trim().is_empty() && g.set_at > 0.0 {
        anyhow::bail!("say what must be true when it's done");
    }
    Ok(())
}

/// What each member hears when the goal changes. Someone who starts later
/// has it in their instructions.
pub fn changed<'a>(
    before: Option<&Board>,
    after: &Board,
    members: impl Iterator<Item = &'a str>,
) -> Vec<(&'a str, String)> {
    let (old, new) = (before.and_then(of), of(after));
    if old == new {
        return vec![];
    }
    let name = &after.name;
    let was_on = old.as_ref().is_some_and(|g| g.life == Life::Active);
    members
        .filter_map(|m| {
            let body = match instructions(after, m) {
                Some(now) => {
                    if before.and_then(|b| instructions(b, m)).as_ref() == Some(&now) {
                        return None;
                    }
                    let what = if was_on { "changed" } else { "is set" };
                    format!("[project] The goal of \u{201c}{name}\u{201d} {what}.\n\n{now}")
                }
                None if !was_on => return None,
                None => match new.as_ref().map(|g| g.life) {
                    Some(Life::Met) => format!("[project] The goal of \u{201c}{name}\u{201d} is met, and closed."),
                    Some(Life::Paused) => format!("[project] The goal of \u{201c}{name}\u{201d} is paused. Finish what you have in progress, and take nothing new for it."),
                    _ => format!("[project] The goal of \u{201c}{name}\u{201d} ended. Its work items stay."),
                },
            };
            Some((m, body))
        })
        .collect()
}

/// Count a goal that ended, once: every node of the project hears of it.
pub fn count_end(inner: &Arc<NodeInner>, old: Option<&Goal>, new: Option<&Goal>) {
    let (Some(old), Some(new)) = (old, new) else {
        return;
    };
    let how = match new.life {
        Life::Met => "met",
        Life::Stopped => "stopped",
        _ => return,
    };
    if matches!(old.life, Life::Met | Life::Stopped) || !leads_here(inner, new) {
        return;
    }
    inner.measure.count(&crate::measure::GOAL_ENDED, &[how]);
    let ran = new.ended_at.unwrap_or_else(now_epoch) - new.set_at;
    if new.set_at > 0.0 && ran > 0.0 {
        inner
            .measure
            .add(&crate::measure::GOAL_RAN, &[how], ran as u64);
    }
}

/// Whether the lead lives on this node: one node watches a goal.
fn leads_here(inner: &Arc<NodeInner>, g: &Goal) -> bool {
    let Some(lead) = g.lead.as_deref() else {
        return false;
    };
    inner
        .store
        .agents()
        .unwrap_or_default()
        .iter()
        .any(|a| a.name == lead)
}

/// A look at every goal whose lead is here, about once a minute.
pub fn sweep(inner: &Arc<NodeInner>, now: f64) {
    static LAST: Mutex<Option<HashMap<String, f64>>> = Mutex::new(None);
    for b in inner.store.boards(false).unwrap_or_default() {
        let Some(g) = of(&b).filter(|g| matches!(g.life, Life::Active | Life::Paused)) else {
            continue;
        };
        if crate::projects::status(&b) != "active" || !leads_here(inner, &g) {
            continue;
        }
        {
            let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
            let at = last.get_or_insert_with(HashMap::new);
            let key = format!("{}/{}", inner.node_name(), b.id);
            if at.get(&key).is_some_and(|t| now - t < 59.0) {
                continue;
            }
            at.insert(key, now);
        }
        let state = if g.life == Life::Paused {
            "paused"
        } else {
            crate::work_overview::whose_move(inner, &b).word()
        };
        inner.measure.count(&crate::measure::GOAL_STATE, &[state]);
    }
}

/// `GET /api/boards/{id}/goal`: the goal, whose move it is, and its stages.
pub fn view(inner: &Arc<NodeInner>, b: &Board) -> Value {
    let Some(g) = of(b) else {
        return json!({ "goal": null });
    };
    let on = crate::projects::work_on(b);
    let mv = (on && g.life == Life::Active && crate::projects::status(b) == "active")
        .then(|| crate::work_overview::whose_move(inner, b));
    let items = crate::work::items(inner, &b.id);
    // The headings that are under no other item, in the order they were made.
    let mut stages: Vec<&crate::work::WorkItem> = items
        .iter()
        .filter(|w| w.parent.is_none() && w.parts(&items) > 0)
        .collect();
    stages.sort_by(|a, b| a.at.total_cmp(&b.at));
    let stages: Vec<Value> = stages
        .iter()
        .map(|w| {
            let parts = items.iter().filter(|c| c.parent.as_deref() == Some(&w.id));
            let done = parts.filter(|c| c.status == "done").count();
            json!({ "id": w.id, "title": w.title, "done": done, "total": w.parts(&items), "closed": w.status == "done" })
        })
        .collect();
    json!({
        "goal": g,
        "move": mv,
        "stages": stages,
        "work": on,
        "wakes_a_day": wakes_a_day(b),
        "lead_may_close": lead_may_close(b),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(id: &str, turn: Turn, why: &'static str) -> Left {
        Left {
            id: id.into(),
            turn,
            why,
            asks: false,
            waits_itself: false,
            frees: 0,
        }
    }

    #[test]
    fn nothing_happens_while_someone_works() {
        let l = || vec![left("a", Turn::Nobody, "stopped")];
        assert_eq!(whose_move(l(), true), Move::UnderWay);
        assert_eq!(whose_move(vec![], true), Move::UnderWay);
        let mut next = l();
        next.push(left("b", Turn::Next, "assigned"));
        assert_eq!(whose_move(next, false), Move::UnderWay);
        assert!(matches!(
            whose_move(l(), false),
            Move::NeedsLead {
                why: Why::Stuck,
                ..
            }
        ));
    }

    #[test]
    fn what_waits_for_you_never_holds_up_the_rest() {
        let mut ask = left("ask", Turn::Waiting, "said");
        ask.asks = true;
        let mut big = left("big", Turn::You, "assigned");
        big.frees = 9;
        let behind = left("z", Turn::Waiting, "items");
        assert_eq!(
            whose_move(vec![ask, big, behind], false),
            Move::WaitingForYou {
                items: vec!["big".into(), "ask".into()]
            }
        );
        // An outline can still be detailed; one behind another item can't.
        let you = || left("you", Turn::You, "assigned");
        let m = whose_move(vec![you(), left("o", Turn::Waiting, "outline")], false);
        assert_eq!(
            m,
            Move::NeedsLead {
                why: Why::Outlines,
                items: vec!["o".into()]
            }
        );
        // Blocked, and the note asks for something that isn't the operator's.
        let m = whose_move(vec![you(), left("s", Turn::Waiting, "said")], false);
        assert!(matches!(
            m,
            Move::NeedsLead {
                why: Why::Stuck,
                ..
            }
        ));
    }

    #[test]
    fn the_end_of_the_list() {
        assert!(matches!(
            whose_move(vec![], false),
            Move::NeedsLead {
                why: Why::NothingLeft,
                ..
            }
        ));
        // Put off without a date: nobody means to do it for this goal.
        let m = whose_move(vec![left("d", Turn::Waiting, "deferred")], false);
        assert!(matches!(
            m,
            Move::NeedsLead {
                why: Why::NothingLeft,
                ..
            }
        ));
        let m = whose_move(vec![left("d", Turn::Waiting, "date")], false);
        assert!(matches!(m, Move::Waiting { .. }));
        // Two items that wait on each other.
        let m = whose_move(
            vec![
                left("a", Turn::Waiting, "items"),
                left("b", Turn::Waiting, "items"),
            ],
            false,
        );
        assert!(matches!(
            m,
            Move::NeedsLead {
                why: Why::Stuck,
                ..
            }
        ));
    }

    fn board(goal: Value, settings: Value) -> Board {
        serde_json::from_value(json!({
            "id": "p", "name": "P", "updated_at": 0.0, "goal": goal, "settings": settings,
        }))
        .unwrap()
    }

    #[test]
    fn settings_have_their_defaults() {
        let b = board(json!(null), json!({}));
        assert!(of(&b).is_none());
        assert_eq!(wakes_a_day(&b), 24);
        assert!(!lead_may_close(&b));
        let b = board(
            json!({ "text": "Done." }),
            json!({ "goal_wakes": 60, "goal_close": "lead" }),
        );
        assert_eq!(of(&b).unwrap().decide, Decide::Undoable);
        assert_eq!(wakes_a_day(&b), 60);
        assert!(lead_may_close(&b));
    }

    #[test]
    fn members_hear_of_a_change_once() {
        let b = |g: Value| board(g, json!({ "work": true, "take_work": true }));
        let none = b(json!(null));
        let on = b(json!({ "text": "It runs.", "lead": "a@r" }));
        let m = || ["a@r", "b@r"].into_iter();
        assert!(changed(Some(&on), &on, m()).is_empty());
        let set = changed(Some(&none), &on, m());
        assert!(set.len() == 2 && set[0].1.contains("is set") && set[0].1.contains("You lead"));
        // Another date says nothing new to anyone.
        let later = b(json!({ "text": "It runs.", "lead": "a@r", "set_at": 9.0 }));
        assert!(changed(Some(&on), &later, m()).is_empty());
        let off = b(json!({ "text": "It runs.", "lead": "a@r", "life": "paused" }));
        assert!(changed(Some(&on), &off, m())[0]
            .1
            .contains("take nothing new"));
        assert!(paused(&off) && !crate::take::on_for(&off, "a@r"));
        assert!(!paused(&on) && crate::take::on_for(&on, "a@r"));
        let met = b(json!({ "text": "It runs.", "lead": "a@r", "life": "met" }));
        assert!(changed(Some(&on), &met, m())[1].1.contains("is met"));
        assert!(changed(Some(&off), &met, m()).is_empty());
    }

    #[test]
    fn each_member_is_told_its_part() {
        let g = json!({ "text": "It runs.", "lines": ["Tests pass"], "lead": "a@r", "always_ask": "spending money" });
        let b = board(g.clone(), json!({}));
        let lead = instructions(&b, "a@r").unwrap();
        assert!(lead.contains("You lead") && lead.contains("- Tests pass"));
        let other = instructions(&b, "b@r").unwrap();
        assert!(other.contains("@a@r leads") && other.contains("first about: spending money"));
        let mut paused = g;
        paused["life"] = json!("paused");
        assert!(instructions(&board(paused, json!({})), "a@r").is_none());
    }
}
