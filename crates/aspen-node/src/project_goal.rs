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
use crate::work::WorkItem;
use crate::work_overview::{Look, Turn};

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
    /// The operator said to go on after the stages that had ended then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_ok_at: Option<f64>,
    #[serde(default)]
    pub life: Life,
    /// The lead says that it's met.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<Claim>,
    #[serde(default)]
    pub set_at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<f64>,
}

/// What the lead said when they called the goal met.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub at: f64,
    /// What shows it: one for each of the goal's lines, or one in all.
    #[serde(default)]
    pub evidence: Vec<String>,
    /// The operator says it isn't met yet, and what is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

impl Goal {
    fn said_met(&self) -> bool {
        self.claim.as_ref().is_some_and(|c| c.refused.is_none())
    }

    /// When the lead's word was refused, and what is missing.
    pub fn not_met(&self) -> Option<(f64, &str)> {
        let c = self.claim.as_ref()?;
        Some((c.at, c.refused.as_deref()?.trim()))
    }
}

/// The stages that ended since the goal was set, or since the operator
/// last said to go on.
pub fn stages_ended<'a>(g: &Goal, items: &'a [WorkItem]) -> Vec<&'a WorkItem> {
    let from = g.stage_ok_at.unwrap_or(0.0).max(g.set_at);
    items
        .iter()
        .filter(|w| w.parent.is_none() && w.status == "done" && w.parts(items) > 0)
        .filter(|w| crate::work_overview::closed_at(w) > from)
        .collect()
}

/// Members take nothing new until the operator has looked at a stage.
pub fn waits_at_stage(inner: &Arc<NodeInner>, b: &Board) -> bool {
    of(b).is_some_and(|g| {
        g.life == Life::Active
            && g.stage_waits
            && !stages_ended(&g, &crate::work::items(inner, &b.id)).is_empty()
    })
}

/// Whose move it is for this goal.
pub(crate) fn where_it_is(g: &Goal, l: &Look) -> Move {
    if g.said_met() {
        return Move::SaidMet;
    }
    if g.stage_waits && !l.works {
        let ended: Vec<String> = stages_ended(g, &l.items)
            .iter()
            .map(|w| w.id.clone())
            .collect();
        if !ended.is_empty() {
            return Move::StageEnd { items: ended };
        }
    }
    whose_move(l.left.clone(), l.works)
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

/// Someone else on the project leads its goal, and hears when `agent`
/// stops.
pub fn led_by_another(b: &Board, agent: &str) -> bool {
    of(b).is_some_and(|g| {
        g.life == Life::Active && g.lead.as_deref().is_some_and(|l| !same(l, agent))
    })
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
    /// A stage ended, and the goal waits there for the operator.
    StageEnd { items: Vec<String> },
    /// The lead says that the goal is met.
    SaidMet,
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
#[derive(Debug, Clone)]
pub struct Left {
    pub id: String,
    pub title: String,
    pub by: String,
    pub assignee: Option<String>,
    /// How many parts it has, done or not.
    pub parts: usize,
    pub turn: Turn,
    pub why: &'static str,
    /// Its last note names the operator.
    pub asks: bool,
    /// Another item comes before it.
    pub waits_itself: bool,
    /// How many open items wait on it.
    pub frees: usize,
}

impl Left {
    /// It waits for something only a person can do.
    pub fn for_a_person(&self) -> bool {
        self.turn == Turn::You || self.why == "person" || (self.why == "said" && self.asks)
    }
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
    let you = pick(&Left::for_a_person);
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
        Some(l) if same(l, agent) => out.push_str(
            "\nYou lead: you plan the next work before the others run out, check each stage when its items are done, and help whoever is stuck. Keep all of it in the work items, so that someone else could take over. Aspen writes to you when the project needs one of these: don't poll, and don't set a /goal or a loop to watch the others. When every line can be shown, call goal_met.",
        ),
        Some(l) => out.push_str(&format!(
            "\n@{l} leads: ask them, not the operator, about the design and what comes next."
        )),
        None => {}
    }
    out.push('\n');
    out.push_str(match g.decide {
        Decide::AskFirst => "When a question is the operator's to decide, ask, set the item to blocked with a note that says what you need from the operator, and go on with other work.",
        Decide::Undoable => "When a question comes up, don't stop to wait for the operator. If the choice can be undone, make it, record it with goal_decide, and go on: the operator looks at it later. If it can't be undone, ask, and go on with other work.",
        Decide::AllButList => "The operator is away. When a question comes up, make the choice, record it with goal_decide, and go on: the operator looks at it later.",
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
    "stage_end",
    "said_met",
    "paused",
];

impl Move {
    pub(crate) fn word(&self) -> &'static str {
        match self {
            Move::UnderWay => "under_way",
            Move::NeedsLead { .. } => "needs_lead",
            Move::WaitingForYou { .. } => "waiting_for_you",
            Move::Waiting { .. } => "waiting",
            Move::StageEnd { .. } => "stage_end",
            Move::SaidMet => "said_met",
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
    lead_here(inner, g).is_some()
}

/// The lead's name on this node, if they live here.
pub fn lead_here(inner: &Arc<NodeInner>, g: &Goal) -> Option<String> {
    let lead = g.lead.as_deref()?;
    let name = crate::addr::strip_node(lead, &inner.node_name()).to_owned();
    let all = inner.store.agents().unwrap_or_default();
    all.iter().any(|a| a.name == name).then_some(name)
}

/// Two addresses of one agent, with its node or without.
pub(crate) fn same(a: &str, b: &str) -> bool {
    use crate::addr::{home_node, strip_node};
    match (home_node(a), home_node(b)) {
        (Some(_), Some(_)) | (None, None) => a == b,
        (Some(n), None) => strip_node(a, n) == b,
        (None, Some(n)) => a == strip_node(b, n),
    }
}

/// The lead says that the goal is met, with what shows it. Closes it if the
/// project lets its lead do that; otherwise the operator is asked.
pub fn met(
    inner: &Arc<NodeInner>,
    b: &Board,
    me: &str,
    evidence: Vec<String>,
) -> anyhow::Result<String> {
    let Some(mut g) = of(b).filter(|g| g.life == Life::Active) else {
        anyhow::bail!("\u{201c}{}\u{201d} has no goal under way", b.name);
    };
    if !g.lead.as_deref().is_some_and(|l| same(l, me)) {
        anyhow::bail!(
            "only the goal's lead can say that it's met{}",
            g.lead.map(|l| format!(": ask @{l}")).unwrap_or_default()
        );
    }
    let evidence: Vec<String> = evidence
        .into_iter()
        .map(|e| e.trim().to_owned())
        .filter(|e| !e.is_empty())
        .collect();
    let need = g.lines.len().max(1);
    if evidence.len() != need {
        anyhow::bail!(
            "say what shows it, once for each line of the goal, in their order: {need} needed, {} given",
            evidence.len()
        );
    }
    let open: Vec<String> = crate::work::items(inner, &b.id)
        .iter()
        .filter(|w| !matches!(w.status.as_str(), "done" | "deferred"))
        .map(|w| w.id.clone())
        .collect();
    if !open.is_empty() {
        anyhow::bail!(
            "these items are still open: {}. Finish them, or close or defer the ones that the goal doesn't need",
            open.join(", ")
        );
    }
    let at = now_epoch();
    let closes = lead_may_close(b);
    g.claim = Some(Claim {
        at,
        evidence: evidence.clone(),
        refused: None,
    });
    if closes {
        g.life = Life::Met;
        g.ended_at = Some(at);
    }
    crate::boards::patch_and_notify(inner, &json!({ "id": b.id, "goal": g }))?;
    crate::federation::broadcast_roster(inner);
    let (title, tail) = if closes {
        (format!("The goal of \u{201c}{}\u{201d} is met", b.name), "")
    } else {
        (
            format!(
                "@{} says that the goal of \u{201c}{}\u{201d} is met",
                crate::addr::bare(me),
                b.name
            ),
            "\nClose it, or say what's missing, on the project's Brief.",
        )
    };
    crate::notify::raise(
        inner,
        me,
        "project_quiet",
        &title,
        Some(&format!("{}{tail}", evidence.join("\n"))),
        Some(&format!("/board/{}?view=brief", b.id)),
    );
    Ok(if closes {
        "The goal is closed as met.".into()
    } else {
        "The operator is asked to close the goal. Nothing more is needed from you until they answer: Aspen writes to you if something is missing.".into()
    })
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
        if g.life == Life::Paused {
            inner
                .measure
                .count(&crate::measure::GOAL_STATE, &["paused"]);
            continue;
        }
        if !crate::projects::work_on(&b) {
            continue;
        }
        let inner = inner.clone();
        tokio::spawn(async move {
            if let Err(e) = crate::steer::look(&inner, &b, &g, now).await {
                tracing::warn!(project = %b.name, err = %e, "the goal's lead wasn't woken");
            }
        });
    }
}

/// How hard a choice is to undo.
pub const UNDO: &[&str] = &["easy", "some_work", "hard"];

/// A choice the team made without the operator (`goal_decide`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Choice {
    /// The question it answers.
    #[serde(default)]
    pub question: String,
    /// What else was possible.
    #[serde(default)]
    pub instead_of: Vec<String>,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub undo: String,
    /// The work items that rely on it.
    #[serde(default)]
    pub items: Vec<String>,
}

/// Make a choice that the operator looks at later. It holds for the team
/// from now on, as a decision marked `for_now`.
pub fn choose(
    inner: &Arc<NodeInner>,
    b: &Board,
    me: &str,
    text: &str,
    c: Choice,
) -> anyhow::Result<String> {
    let Some(g) = of(b).filter(|g| g.life == Life::Active) else {
        anyhow::bail!(
            "\u{201c}{}\u{201d} has no goal under way, so the operator decides",
            b.name
        );
    };
    if g.decide == Decide::AskFirst {
        anyhow::bail!("on this goal the operator decides: put the question on a work item, and assign it to operator");
    }
    if text.trim().is_empty() || c.why.trim().is_empty() {
        anyhow::bail!("say what you chose, and why");
    }
    if !UNDO.contains(&c.undo.as_str()) {
        anyhow::bail!("undo is one of {}, not {:?}", UNDO.join(", "), c.undo);
    }
    if g.decide == Decide::Undoable && c.undo == "hard" {
        anyhow::bail!("a choice that's hard to undo is the operator's on this goal: assign the item to operator with the question, and go on with other work");
    }
    let d = json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "at": inner.store.hlc_now(),
        "by": me,
        "edited_by": crate::caller::by(inner),
        "text": text.trim(),
        "pinned": true,
        "for_now": c,
    });
    crate::boards::patch_and_notify(inner, &json!({ "id": b.id, "decisions": [d] }))?;
    crate::federation::broadcast_roster(inner);
    inner
        .measure
        .count(&crate::measure::GOAL_CHOICE, &[c.undo.as_str()]);
    for m in crate::topology::board_panes(inner, b) {
        if m != me {
            crate::work::tell(
                inner,
                &m,
                format!(
                    "[project] @{me} decided for now on \u{201c}{}\u{201d}: {}",
                    b.name,
                    text.trim()
                ),
                &b.id,
            );
        }
    }
    Ok("Recorded. It holds for the team until the operator says otherwise, so go on.".into())
}

/// The operator looked at a choice: keep it (`want` is `None`), or say what
/// they want instead. The lead gets an item for the change.
pub fn looked_at(
    inner: &Arc<NodeInner>,
    b: &Board,
    id: &str,
    want: Option<&str>,
) -> anyhow::Result<()> {
    let Some(mut d) = b
        .decisions
        .as_ref()
        .and_then(|d| d.as_array())
        .and_then(|a| a.iter().find(|d| d["id"].as_str() == Some(id)))
        .filter(|d| d["for_now"].is_object())
        .cloned()
    else {
        anyhow::bail!("no such decision waits for you");
    };
    let c: Choice = serde_json::from_value(d["for_now"].take()).unwrap_or_default();
    let (text, by) = (
        d["text"].as_str().unwrap_or("").to_owned(),
        d["by"].as_str().unwrap_or("").to_owned(),
    );
    let made = d["at"].as_f64().unwrap_or(0.0);
    let o = d.as_object_mut().expect("an object");
    o.remove("for_now");
    o.insert("was_for_now".into(), json!(c));
    o.insert("edited".into(), json!(inner.store.hlc_now()));
    o.insert("edited_by".into(), json!(crate::caller::by(inner)));
    let want = want.map(str::trim);
    if let Some(w) = want {
        if w.is_empty() {
            anyhow::bail!("say what you want instead");
        }
        o.insert("pinned".into(), json!(false));
        o.insert("instead".into(), json!(w));
    }
    crate::boards::patch_and_notify(inner, &json!({ "id": b.id, "decisions": [d] }))?;
    if let Some(w) = want {
        crate::projects::add_decision(inner, b, "operator", w).map_err(|e| anyhow::anyhow!(e))?;
        let relies = if c.items.is_empty() {
            "No item was named as relying on it: look for what does.".to_owned()
        } else {
            format!("These items rely on it: {}.", c.items.join(", "))
        };
        let short: String = text.chars().take(80).collect();
        crate::work::add(
            inner,
            b,
            "operator",
            crate::work::NewItem {
                title: format!("Change a decision: {short}"),
                body: Some(format!(
                    "@{by} decided: {text}\n\nThe operator wants this instead: {w}\n\n{relies} Reopen or add what has to change, then close this item."
                )),
                priority: Some(0),
                assignee: of(b).and_then(|g| g.lead).or(Some(by)),
                ..Default::default()
            },
        )?;
    }
    crate::federation::broadcast_roster(inner);
    inner.measure.since(
        &crate::measure::GOAL_DECIDED,
        &[if want.is_some() { "changed" } else { "kept" }],
        made,
    );
    Ok(())
}

/// `GET /api/boards/{id}/goal`: the goal, whose move it is, and its stages.
pub fn view(inner: &Arc<NodeInner>, b: &Board) -> Value {
    let Some(g) = of(b) else {
        return json!({ "goal": null });
    };
    let on = crate::projects::work_on(b);
    let mv = (on && g.life == Life::Active && crate::projects::status(b) == "active")
        .then(|| where_it_is(&g, &crate::work_overview::look(inner, b)));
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
        "needs_you": crate::work_overview::needs_a_person(inner, b),
        "wakes": leads_here(inner, &g).then(|| crate::steer::view(inner, b, &g)),
    })
}

/// [`view`], with the wakes from the lead's node when that is another one.
pub async fn view_from_lead(inner: &Arc<NodeInner>, b: &Board) -> Value {
    let mut v = view(inner, b);
    let node = v["goal"]["lead"]
        .as_str()
        .and_then(crate::addr::node_of)
        .map(str::to_owned);
    if let (Value::Null, Some(n), Some(m)) = (&v["wakes"], node, inner.mesh()) {
        if m.link_up(&n) {
            let ask = json!({ "project": b.id });
            let wait = std::time::Duration::from_secs(5);
            // A node from before goals has no answer.
            if let Ok(r) = m.api_call(&n, "project_goal", "", ask, wait).await {
                v["wakes"] = r["wakes"].clone();
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(id: &str, turn: Turn, why: &'static str) -> Left {
        Left {
            id: id.into(),
            title: id.into(),
            by: "operator".into(),
            assignee: None,
            parts: 0,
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

    fn setup(dir: &std::path::Path, decide: &str, close: &str) -> crate::node::Node {
        let node = crate::node::Node::open(&dir.join("data")).unwrap();
        crate::boards::patch_and_notify(
            &node.inner,
            &json!({
                "id": "p", "name": "P", "settings": { "work": true, "goal_close": close },
                "goal": { "text": "Done.", "lines": ["It runs"], "lead": "lead@r", "decide": decide, "life": "active", "set_at": 1.0 },
            }),
        )
        .unwrap();
        node
    }

    fn now(n: &Arc<NodeInner>) -> Board {
        crate::boards::find(n, "p").unwrap()
    }

    fn choice(undo: &str) -> Choice {
        Choice {
            why: "It's smaller.".into(),
            undo: undo.into(),
            items: vec!["w-1".into()],
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn a_choice_holds_until_it_is_kept_or_changed() {
        let dir = tempfile::tempdir().unwrap();
        let node = setup(dir.path(), "undoable", "operators");
        let n = &node.inner;
        let make = |t: &str, undo: &str| choose(n, &now(n), "main@r", t, choice(undo));
        make("Use SQLite", "easy").unwrap();
        make("One table", "some_work").unwrap();
        // Hard to undo: the operator's.
        assert!(make("Drop the data", "hard").is_err());
        assert!(make("Something", "maybe").is_err());
        let all = crate::projects::decisions(&now(n));
        assert_eq!(all.len(), 2);
        let id = |i: usize| all[i]["id"].as_str().unwrap().to_owned();

        looked_at(n, &now(n), &id(0), None).unwrap();
        assert!(looked_at(n, &now(n), &id(0), None).is_err(), "once");
        assert!(looked_at(n, &now(n), &id(1), Some(" ")).is_err());
        looked_at(n, &now(n), &id(1), Some("Two tables")).unwrap();
        let texts: Vec<String> = crate::projects::decisions(&now(n))
            .iter()
            .map(|d| d["text"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(texts, ["Use SQLite", "Two tables"]);
        // The lead changes what relied on it.
        let items = crate::work::items(n, "p");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].assignee.as_deref(), Some("lead@r"));
        assert!(items[0].body.contains("w-1") && items[0].body.contains("Two tables"));
    }

    #[tokio::test]
    async fn the_operator_decides_when_the_goal_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let node = setup(dir.path(), "ask_first", "operators");
        let n = &node.inner;
        assert!(choose(n, &now(n), "main@r", "Use SQLite", choice("easy")).is_err());
    }

    #[tokio::test]
    async fn the_lead_says_it_is_met() {
        for (close, life) in [("operators", Life::Active), ("lead", Life::Met)] {
            let dir = tempfile::tempdir().unwrap();
            let node = setup(dir.path(), "undoable", close);
            let n = &node.inner;
            let say = |who: &str, e: &[&str]| {
                met(n, &now(n), who, e.iter().map(|x| (*x).to_owned()).collect())
            };
            assert!(say("main@r", &["the test passes"]).is_err(), "not the lead");
            assert!(say("lead@r", &[]).is_err(), "no evidence");
            let w = crate::work::add(
                n,
                &now(n),
                "main@r",
                crate::work::NewItem {
                    title: "Left".into(),
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(say("lead@r", &["the test passes"]).is_err(), "work is open");
            crate::work::close(n, &now(n), "main@r", &w.id, "done").unwrap();
            say("lead@r", &["the test passes"]).unwrap();
            let g = of(&now(n)).unwrap();
            assert_eq!(g.life, life);
            let l = crate::work_overview::look(n, &now(n));
            assert_eq!(where_it_is(&g, &l), Move::SaidMet);
            // Refused: the goal goes on, and the lead hears why.
            let mut again = g.clone();
            again.claim.as_mut().unwrap().refused = Some("the page is empty".into());
            assert_eq!(again.not_met().unwrap().1, "the page is empty");
            assert_ne!(where_it_is(&again, &l), Move::SaidMet);
        }
    }

    #[tokio::test]
    async fn the_next_stage_waits_for_a_word() {
        let dir = tempfile::tempdir().unwrap();
        let node = setup(dir.path(), "undoable", "operators");
        let n = &node.inner;
        let add = |title: &str, parent: Option<String>| {
            crate::work::add(
                n,
                &now(n),
                "main@r",
                crate::work::NewItem {
                    title: title.into(),
                    parent,
                    ..Default::default()
                },
            )
            .unwrap()
            .id
        };
        let top = add("Stage 1", None);
        let part = add("Part", Some(top.clone()));
        for id in [&part, &top] {
            crate::work::close(n, &now(n), "main@r", id, "done").unwrap();
        }
        assert!(!waits_at_stage(n, &now(n)), "it goes on by default");
        let mut g = of(&now(n)).unwrap();
        g.stage_waits = true;
        crate::boards::patch_and_notify(n, &json!({ "id": "p", "goal": g })).unwrap();
        assert!(waits_at_stage(n, &now(n)));
        let l = crate::work_overview::look(n, &now(n));
        assert_eq!(where_it_is(&g, &l), Move::StageEnd { items: vec![top] });
        g.stage_ok_at = Some(now_epoch() + 1.0);
        crate::boards::patch_and_notify(n, &json!({ "id": "p", "goal": g })).unwrap();
        assert!(!waits_at_stage(n, &now(n)));
    }

    #[test]
    fn one_agent_with_or_without_its_node() {
        assert!(same("a@r@n", "a@r") && same("a@r", "a@r@n") && same("a@r@n", "a@r@n"));
        assert!(!same("a@r@n", "a@r@m") && !same("a@r@n", "b@r"));
    }
}
