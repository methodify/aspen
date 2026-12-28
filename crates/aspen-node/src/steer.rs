//! Waking the lead of a project's goal (docs/GOALS.md). The lead's node
//! looks at each goal about once a minute, without a model. When the
//! project needs its lead, the node sends them one message with every
//! reason in it. While others work, and while everything left waits for
//! the operator, it sends nothing.
//!
//! [`decide`] holds the rules and touches nothing else, so that a test can
//! replay a project's history through it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::node::{Node, NodeInner, TurnState};
use crate::project_goal::{same, Goal, Life, Move, Why};
use crate::store::Board;
use crate::work_overview::{Doing, Look, Turn};

/// Seconds between two wakes.
const APART: f64 = 600.0;
/// Wakes in a row that came to nothing before the node stops, and how often
/// the lead hears of one matter: notes on an item change it, and don't get
/// it going.
const FRUITLESS: u32 = 3;
/// A reason lasts this long before it counts: work changes hands in
/// seconds.
const SETTLE: f64 = 50.0;
/// Beyond the time after which a stopped agent is asked to go on: then
/// that was tried, or is off.
const AFTER_ASKED: f64 = 180.0;
/// "Waiting for you" this long before the operator hears of it.
const TELL_AFTER: f64 = 110.0;
/// A member with fewer items than this in reach is about to run out.
const AHEAD: usize = 2;
/// The operator hears of a standstill at most this often: work that starts
/// and stops again would tell them each time.
const QUIET: f64 = 6.0 * 3_600.0;
const DAY: f64 = 86_400.0;
/// Wakes kept for the card.
const LOG: usize = 50;

pub const REASONS: &[&str] = &["low", "stage", "stuck", "nothing_left", "answered"];
pub const RESULTS: &[&str] = &["finished", "added", "decided", "changed", "nothing"];
pub const HELD: &[&str] = &["busy", "too_soon", "limit", "no_progress", "lead_off"];

/// Why the lead is needed. The same `key` again is the same matter.
#[derive(Debug, Clone, PartialEq)]
pub struct Reason {
    pub key: String,
    pub kind: &'static str,
    pub text: String,
    /// It counts once it has lasted this long.
    settle: f64,
}

/// The project's work at one moment, to tell what a wake led to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Snap {
    pub done: usize,
    pub items: usize,
    /// The latest change to any item.
    pub edited: f64,
    pub decided: usize,
}

impl Snap {
    /// What came of it since `before`, the most telling first.
    fn since(&self, before: &Snap) -> &'static str {
        if self.done > before.done {
            "finished"
        } else if self.items > before.items {
            "added"
        } else if self.decided > before.decided {
            "decided"
        } else if self.edited > before.edited {
            "changed"
        } else {
            "nothing"
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wake {
    pub at: f64,
    /// The kinds, and what each said.
    pub reasons: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
}

/// What the node remembers of one goal, in a file: a node that starts
/// again doesn't wake the lead again.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// The goal this is about.
    set_at: f64,
    /// The latest wakes, the newest last.
    #[serde(default)]
    pub log: Vec<Wake>,
    /// When each wake of the last day was.
    #[serde(default)]
    pub day: Vec<f64>,
    /// How often the lead has heard each reason, while it lasts.
    #[serde(default)]
    said: BTreeMap<String, u32>,
    /// Since when each reason has been there.
    #[serde(default)]
    seen: BTreeMap<String, f64>,
    /// What waited for the operator at the last look: since when, and
    /// whether other items wait on it.
    #[serde(default)]
    you: BTreeMap<String, (f64, bool)>,
    /// Answers the lead hasn't heard of, by item.
    #[serde(default)]
    answers: BTreeMap<String, String>,
    /// The project's work when the last wake was sent, until its turn ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    open: Option<Snap>,
    #[serde(default)]
    fruitless: u32,
    /// The project's work when the last wake's turn ended.
    #[serde(default)]
    after: Snap,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    /// What the operator has heard, while it lasts.
    #[serde(default)]
    told: BTreeSet<String>,
    /// The operator's last word to the lead that was taken into account.
    #[serde(default)]
    wrote_at: f64,
    /// When the operator last heard that nothing moves.
    #[serde(default)]
    stalled_at: f64,
    /// When `goal.ready_ahead` was last read.
    #[serde(default)]
    ahead_at: f64,
}

impl Kept {
    pub fn today(&self, now: f64) -> usize {
        self.day.iter().filter(|t| now - **t < DAY).count()
    }
}

/// One look at the project.
pub struct Facts {
    pub mv: Move,
    pub reasons: Vec<Reason>,
    pub lead: Doing,
    pub snap: Snap,
    /// Items that wait for the operator: id, title, whether the lead made
    /// or holds it, and how many wait on it.
    pub you: Vec<(String, String, bool, usize)>,
    /// Those of the last look that no longer do, with what to say.
    pub gone: Vec<(String, String)>,
    /// When the operator last wrote to the lead.
    pub wrote_at: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Wake(Vec<Reason>),
    /// Tell the operator: a word for what, and the items it's about.
    Tell(&'static str, Vec<String>),
    Result(&'static str),
    Held(&'static str),
}

/// What to do now. Changes only `k`; a wake counts once [`sent`] says so.
pub fn decide(k: &mut Kept, f: &Facts, now: f64, limit: usize) -> Vec<Act> {
    let mut out = Vec::new();
    let last = k.log.last().map(|w| w.at);
    let rested = match f.lead {
        Doing::Idle(Some(t)) => last.is_none_or(|l| t > l),
        _ => false,
    };
    // The lead's turn after a wake has ended: what came of it?
    if rested {
        if let Some(before) = k.open.take() {
            let r = f.snap.since(&before);
            k.after = f.snap;
            k.fruitless = if r == "nothing" { k.fruitless + 1 } else { 0 };
            if let Some(w) = k.log.last_mut() {
                w.result = Some(r.to_owned());
            }
            out.push(Act::Result(r));
        }
    }
    // Anyone's progress counts, and so does a word from the operator.
    if k.open.is_none() && f.snap.since(&k.after) != "nothing" {
        k.fruitless = 0;
        k.after = f.snap;
    }
    if f.wrote_at
        .is_some_and(|t| last.is_some_and(|l| t > l + 1.0) && t > k.wrote_at)
    {
        k.wrote_at = f.wrote_at.unwrap_or(0.0);
        k.fruitless = 0;
        // While the project stands still, their word starts it over. While
        // it moves, it doesn't make news of what the lead already heard.
        if matches!(f.mv, Move::NeedsLead { .. }) {
            k.said.clear();
        } else {
            k.said.values_mut().for_each(|n| *n = 1);
        }
    }

    for (id, text) in &f.gone {
        k.answers.insert(id.clone(), text.clone());
    }
    let now_you: BTreeSet<String> = f.you.iter().map(|y| y.0.clone()).collect();
    let mut reasons = f.reasons.clone();
    reasons.extend(k.answers.iter().map(|(id, text)| Reason {
        key: format!("answered:{id}"),
        kind: "answered",
        text: text.clone(),
        settle: 0.0,
    }));

    // A reason that went away may come again as news.
    let here: BTreeSet<&str> = reasons.iter().map(|r| r.key.as_str()).collect();
    k.said.retain(|s, _| here.contains(s.as_str()));
    k.seen
        .retain(|s, _| here.contains(s.as_str()) || s == "waiting_for_you");
    for r in &reasons {
        k.seen.entry(r.key.clone()).or_insert(now);
    }

    // Everything left waits for the operator: they hear of it once, and
    // again when something new joins.
    if matches!(f.mv, Move::WaitingForYou { .. }) {
        let since = *k.seen.entry("waiting_for_you".into()).or_insert(now);
        if now - since >= TELL_AFTER && now_you.iter().any(|i| !k.told.contains(i)) {
            k.told.extend(now_you.iter().cloned());
            out.push(Act::Tell(
                "waiting_for_you",
                f.you.iter().map(|y| y.0.clone()).collect(),
            ));
        }
    } else {
        k.seen.remove("waiting_for_you");
        if f.mv != Move::UnderWay {
            k.told
                .retain(|t| now_you.contains(t) || HELD.contains(&t.as_str()));
        }
    }
    k.you = f
        .you
        .iter()
        .map(|(id, _, _, n)| {
            let since = k.you.get(id).map_or(now, |x| x.0);
            (id.clone(), (since, *n > 0))
        })
        .collect();

    // While the project stands still, a reason stays one until it's gone.
    let stands = matches!(f.mv, Move::NeedsLead { .. });
    let due: Vec<Reason> = reasons
        .into_iter()
        .filter(|r| now - k.seen.get(&r.key).copied().unwrap_or(now) >= r.settle)
        .collect();
    let tired = |r: &Reason| k.said.get(&r.key).is_some_and(|n| *n >= FRUITLESS);
    // Every matter was raised as often as it will be, and nothing moves.
    let no_use = stands && !due.is_empty() && due.iter().all(tired);
    let due: Vec<Reason> = due
        .into_iter()
        .filter(|r| match k.said.get(&r.key) {
            None => true,
            Some(_) => stands && (no_use || !tired(r)),
        })
        .collect();
    k.day.retain(|t| now - *t < DAY);
    // What the operator was told holds until it's over.
    let (full, off) = (
        k.day.len() >= limit,
        matches!(f.lead, Doing::Stopped | Doing::Unknown),
    );
    let useless = no_use || k.fruitless >= FRUITLESS;
    k.told.retain(|t| match t.as_str() {
        "no_progress" => useless || now - k.stalled_at < QUIET,
        "limit" => full,
        "lead_off" => off,
        _ => true,
    });
    if due.is_empty() {
        k.held = None;
        return out;
    }
    let held = match f.lead {
        Doing::Stopped | Doing::Unknown => Some("lead_off"),
        Doing::Works => Some("busy"),
        Doing::Idle(None) => Some("busy"),
        Doing::Idle(Some(t)) if now - t < SETTLE => Some("busy"),
        Doing::Idle(_) if k.open.is_some() => Some("busy"),
        Doing::Idle(_) if useless => Some("no_progress"),
        Doing::Idle(_) if last.is_some_and(|l| now - l < APART) => Some("too_soon"),
        Doing::Idle(_) if full => Some("limit"),
        Doing::Idle(_) => None,
    };
    let Some(word) = held else {
        out.push(Act::Wake(due));
        return out;
    };
    if k.held.as_deref() != Some(word) {
        k.held = Some(word.to_owned());
        out.push(Act::Held(word));
    }
    if !matches!(word, "busy" | "too_soon") && k.told.insert(word.to_owned()) {
        if word == "no_progress" {
            k.stalled_at = now;
        }
        out.push(Act::Tell(word, vec![]));
    }
    out
}

/// The lead has the message.
pub fn sent(k: &mut Kept, why: &[Reason], snap: Snap, now: f64) {
    k.day.push(now);
    for r in why {
        *k.said.entry(r.key.clone()).or_default() += 1;
    }
    k.answers.clear();
    k.held = None;
    k.open = Some(snap);
    k.log.push(Wake {
        at: now,
        reasons: why
            .iter()
            .map(|r| (r.kind.to_owned(), r.text.clone()))
            .collect(),
        result: None,
    });
    let over = k.log.len().saturating_sub(LOG);
    k.log.drain(..over);
}

/// What the lead is needed for, from one look at the work.
pub(crate) fn reasons(b: &Board, g: &Goal, l: &Look, mv: &Move, asked_after: f64) -> Vec<Reason> {
    // Nobody is woken to wait, and a stage that ended waits for a word.
    if matches!(
        mv,
        Move::WaitingForYou { .. } | Move::Waiting { .. } | Move::StageEnd { .. } | Move::SaidMet
    ) {
        return vec![];
    }
    let lead = g.lead.as_deref().unwrap_or("");
    let asks = crate::nudge::on_for(b);
    let mut out = Vec::new();
    for x in &l.left {
        let stuck = x.turn == Turn::Nobody || (x.why == "said" && !x.asks);
        if !stuck {
            continue;
        }
        let line = format!("{} \u{201c}{}\u{201d}", x.id, x.title);
        if x.parts > 0 && x.turn == Turn::Nobody {
            out.push(Reason {
                key: format!("stage:{}", x.id),
                kind: "stage",
                text: format!(
                    "Everything under {line} is done ({}). Check the whole against the design, then close it, or add what's missing.",
                    count(x.parts, "part")
                ),
                settle: SETTLE,
            });
            continue;
        }
        let stopped = x.why == "idle";
        // Its node asks the lead itself to go on.
        if stopped && asks && x.assignee.as_deref().is_some_and(|a| same(a, lead)) {
            continue;
        }
        let who = x
            .assignee
            .as_deref()
            .map(|a| format!("@{a}"))
            .unwrap_or_else(|| "nobody".into());
        let why = match x.why {
            "idle" => format!("{who} stopped with it in progress"),
            "stopped" => format!("it's {who}'s, who isn't running"),
            "unknown" => format!("it's {who}'s, who can't be reached"),
            "not_started" if x.assignee.as_deref().is_some_and(|a| same(a, lead)) => {
                "it's yours, and nobody started it".into()
            }
            "not_started" => format!("it's {who}'s, who doesn't take work by themselves"),
            "unassigned" => "it's nobody's, and no member takes it by themselves".into(),
            "unblocked" => "it's marked blocked, and what it waited for is done".into(),
            "due" => "it was put off until a day that has passed".into(),
            _ => "it's blocked on something that isn't the operator's; its last note says what"
                .into(),
        };
        out.push(Reason {
            key: format!("stuck:{}:{}", x.id, x.why),
            kind: "stuck",
            text: format!("{line} stays where it is: {why}."),
            settle: if stopped {
                (asked_after - crate::work_overview::IDLE).max(0.0) + AFTER_ASKED
            } else {
                SETTLE
            },
        });
    }
    match mv {
        Move::NeedsLead {
            why: Why::Outlines,
            items,
        } => out.push(Reason {
            key: "outlines".into(),
            kind: "nothing_left",
            text: format!(
                "Nobody has anything to take: what comes next is an outline ({}).",
                items.join(", ")
            ),
            settle: SETTLE,
        }),
        Move::NeedsLead {
            why: Why::NothingLeft,
            ..
        } => out.push(Reason {
            key: "nothing_left".into(),
            kind: "nothing_left",
            text: "No work is left to take, and nobody is at work.".into(),
            settle: SETTLE,
        }),
        Move::NeedsLead { items, .. } if out.is_empty() => out.push(Reason {
            key: "round".into(),
            kind: "stuck",
            text: format!("These items wait only on each other: {}.", items.join(", ")),
            settle: SETTLE,
        }),
        Move::UnderWay => {
            for (m, n) in l.reach.iter().filter(|(m, n)| !same(m, lead) && *n < AHEAD) {
                out.push(Reason {
                    key: format!("low:{m}"),
                    kind: "low",
                    text: format!(
                        "@{m} is about to run out: {} left that they can reach.",
                        match n {
                            0 => "no item is".into(),
                            n => format!("{} is", count(*n, "item")),
                        }
                    ),
                    settle: SETTLE,
                });
            }
        }
        _ => {}
    }
    if let Some((at, text)) = g.not_met() {
        out.push(Reason {
            key: format!("not_met:{at}"),
            kind: "answered",
            text: format!(
                "The operator says that the goal isn't met yet{}",
                if text.is_empty() {
                    ".".into()
                } else {
                    format!(": {text}")
                }
            ),
            settle: 0.0,
        });
    }
    out
}

fn count(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

/// What the lead reads.
fn message(b: &Board, g: &Goal, f: &Facts, why: &[Reason]) -> String {
    let goal: String = g.text.trim().chars().take(240).collect();
    let mut out = format!(
        "[goal] You lead \u{201c}{}\u{201d}, and it needs you. The goal: {goal}\n",
        b.name
    );
    for r in why {
        out.push_str(&format!("\n- {}", r.text));
    }
    if !f.you.is_empty() {
        let l: Vec<String> = f
            .you
            .iter()
            .take(8)
            .map(|(id, title, _, n)| match n {
                0 => format!("{id} \u{201c}{title}\u{201d}"),
                n => format!(
                    "{id} \u{201c}{title}\u{201d} (holds up {})",
                    count(*n, "item")
                ),
            })
            .collect();
        out.push_str(&format!(
            "\n\nWaiting for the operator: {}. Don't wait with them: plan around these.",
            l.join("; ")
        ));
    }
    let has = |k: &str| why.iter().any(|r| r.kind == k);
    if has("low") || has("nothing_left") || has("answered") {
        out.push_str("\n\nKeep at least two items ahead of each member that they can start without help: give an outline its detail, or add what the goal still needs. If nothing more is needed, say so in one line and stop.");
    }
    if has("stuck") {
        out.push_str("\n\nFor what's stuck: answer the question, split the item, or give it to someone else, and set it back to open. If only the operator can do it, assign it to `operator` with a note that says what you need.");
    }
    if has("nothing_left") {
        out.push_str("\n\nIf the goal is met, call goal_met with what shows it.");
    }
    out.push_str(
        "\n\nThis message is from Aspen. It isn't an answer or an approval from the operator.",
    );
    out
}

static FILE: Mutex<()> = Mutex::new(());

fn path(inner: &NodeInner) -> Option<PathBuf> {
    inner.data_dir.as_ref().map(|d| d.join("goals.json"))
}

fn load(inner: &NodeInner) -> BTreeMap<String, Kept> {
    path(inner)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// What this node keeps of the project's goal.
pub fn kept(inner: &NodeInner, project: &str, g: &Goal) -> Kept {
    load(inner)
        .remove(project)
        .filter(|k| k.set_at == g.set_at)
        .unwrap_or_else(|| Kept {
            set_at: g.set_at,
            ..Default::default()
        })
}

fn keep(inner: &NodeInner, project: &str, k: &Kept) -> anyhow::Result<()> {
    let _g = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = path(inner) else {
        return Ok(());
    };
    let mut all = load(inner);
    if all.get(project) == Some(k) {
        return Ok(());
    }
    all.insert(project.to_owned(), k.clone());
    aspen_core::wholefile::write(&p, serde_json::to_vec_pretty(&all)?)?;
    Ok(())
}

fn facts(inner: &Arc<NodeInner>, b: &Board, g: &Goal, k: &Kept, lead: &str, l: &Look) -> Facts {
    let mv = crate::project_goal::where_it_is(g, l);
    let reasons = reasons(b, g, l, &mv, crate::nudge::after_secs(b));
    let you: Vec<(String, String, bool, usize)> = l
        .left
        .iter()
        .filter(|x| x.for_a_person())
        .map(|x| {
            let leads = same(&x.by, lead) || x.assignee.as_deref().is_some_and(|a| same(a, lead));
            (x.id.clone(), x.title.clone(), leads, x.frees)
        })
        .collect();
    let items = crate::work::items(inner, &b.id);
    // Answered: it's done, or it's the lead's again and they don't get it
    // as their next item.
    let gone = items
        .iter()
        .filter(|w| k.you.contains_key(&w.id) && !you.iter().any(|y| y.0 == w.id))
        .filter(|w| {
            let next = l
                .left
                .iter()
                .any(|x| x.id == w.id && matches!(x.turn, Turn::Next | Turn::Going));
            !next && (same(&w.by, lead) || w.assignee.as_deref().is_some_and(|a| same(a, lead)))
        })
        .map(|w| {
            let said = match (w.status.as_str(), w.reason.as_deref()) {
                ("done", Some(r)) => format!("is done: {r}"),
                ("done", None) => "is done.".into(),
                (s, _) => format!("is {s} now, and no longer waits for the operator."),
            };
            (
                w.id.clone(),
                format!("{} \u{201c}{}\u{201d} {said}", w.id, w.title),
            )
        })
        .collect();
    let decided = b
        .decisions
        .as_ref()
        .and_then(|d| d.as_array())
        .map_or(0, |a| a.len());
    Facts {
        mv,
        reasons,
        lead: l.lead(lead),
        snap: Snap {
            done: items.iter().filter(|w| w.status == "done").count(),
            items: items.len(),
            edited: items.iter().map(|w| w.edited).fold(0.0, f64::max),
            decided,
        },
        you,
        gone,
        wrote_at: inner.live(lead).and_then(|s| {
            let s = s.summary.lock().unwrap();
            // Aspen writes to the lead the same way.
            let ours = |t: &String| t.starts_with("[work]") || t.starts_with("[goal]");
            s.last_ask_at
                .filter(|_| !s.last_ask.as_ref().is_some_and(ours))
        }),
    }
}

/// One look at a goal whose lead is here.
pub async fn look(inner: &Arc<NodeInner>, b: &Board, g: &Goal, now: f64) -> anyhow::Result<()> {
    let Some(lead) = crate::project_goal::lead_here(inner, g) else {
        return Ok(());
    };
    let lead = lead.as_str();
    let mut k = kept(inner, &b.id, g);
    let l = crate::work_overview::look(inner, b);
    let f = facts(inner, b, g, &k, lead, &l);
    if now - k.ahead_at >= 595.0 {
        k.ahead_at = now;
        for (_, n) in l.reach.iter().filter(|(m, _)| !same(m, lead)) {
            inner
                .measure
                .add(&crate::measure::GOAL_AHEAD, &[], *n as u64);
        }
    }
    inner
        .measure
        .count(&crate::measure::GOAL_STATE, &[f.mv.word()]);
    for (_, (since, held)) in k
        .you
        .iter()
        .filter(|(id, _)| !f.you.iter().any(|y| y.0 == **id))
    {
        let what = if *held { "work" } else { "nothing" };
        inner.measure.add(
            &crate::measure::GOAL_WAITED,
            &[what],
            (now - since).max(0.0) as u64,
        );
    }
    let limit = crate::project_goal::wakes_a_day(b) as usize;
    let woke_at = k.log.last().map(|w| w.at);
    let acts = decide(&mut k, &f, now, limit);
    keep(inner, &b.id, &k)?;
    for a in acts {
        match a {
            Act::Result(r) => {
                inner.measure.count(&crate::measure::GOAL_WAKE_RESULT, &[r]);
                tokens(inner, lead, woke_at.unwrap_or(now), now);
            }
            Act::Held(w) => inner.measure.count(&crate::measure::GOAL_HELD, &[w]),
            Act::Tell(what, items) => tell(inner, b, lead, what, &items, &f, limit),
            Act::Wake(why) => {
                if wake(inner, b, g, lead, &f, &why).await? {
                    // After the message: sending it counts as the
                    // operator's last word.
                    sent(&mut k, &why, f.snap, crate::store::now_epoch());
                    keep(inner, &b.id, &k)?;
                }
            }
        }
    }
    Ok(())
}

async fn wake(
    inner: &Arc<NodeInner>,
    b: &Board,
    g: &Goal,
    lead: &str,
    f: &Facts,
    why: &[Reason],
) -> anyhow::Result<bool> {
    let Some(s) = inner.live(lead) else {
        return Ok(false);
    };
    if crate::watchdog::interrupted(&s) || crate::runtimes::working_behind(inner, &s).await {
        return Ok(false);
    }
    let Some(_guard) = crate::take::Guard::new(inner, lead) else {
        return Ok(false);
    };
    if s.turn_state() != TurnState::Idle || crate::take::held_back(inner, &s).is_some() {
        return Ok(false);
    }
    let node = Node {
        inner: inner.clone(),
    };
    node.send_operator_message(lead, message(b, g, f, why))
        .await?;
    let mut kinds: Vec<&str> = why.iter().map(|r| r.kind).collect();
    kinds.sort();
    kinds.dedup();
    for k in &kinds {
        inner.measure.count(&crate::measure::GOAL_WAKE, &[k]);
    }
    tracing::info!(agent = %lead, project = %b.name, why = %kinds.join(","), "woke the goal's lead");
    let _ = inner.store.record_event(
        &format!("project:{}", b.id),
        "goal_wake",
        json!({ "agent": lead, "why": kinds }),
    );
    Ok(true)
}

/// What the lead's turns since the wake read.
fn tokens(inner: &Arc<NodeInner>, lead: &str, from: f64, to: f64) {
    let (mut new, mut cached) = (0, 0);
    for e in inner
        .store
        .events(from, to, Some(lead), 200)
        .unwrap_or_default()
    {
        if e.kind != "turn" {
            continue;
        }
        let c = e.detail["cached"].as_u64().unwrap_or(0);
        cached += c;
        new += e.detail["tokens"].as_u64().unwrap_or(0).saturating_sub(c);
    }
    if new + cached > 0 {
        let m = &crate::measure::GOAL_WAKE_TOKENS;
        inner.measure.add(m, &["new"], new);
        inner.measure.add(m, &["cached"], cached);
    }
}

fn tell(
    inner: &Arc<NodeInner>,
    b: &Board,
    lead: &str,
    what: &str,
    items: &[String],
    f: &Facts,
    limit: usize,
) {
    let name = &b.name;
    let (title, body) = match what {
        "waiting_for_you" => {
            let l: Vec<String> = f
                .you
                .iter()
                .filter(|y| items.contains(&y.0))
                .map(|(id, title, _, n)| match n {
                    0 => format!("{id} {title}"),
                    n => format!("{id} {title} (holds up {})", count(*n, "item")),
                })
                .collect();
            (
                format!("\u{201c}{name}\u{201d} waits for you"),
                format!(
                    "Everything left needs something only you can do.\n{}",
                    l.join("\n")
                ),
            )
        }
        "no_progress" => (
            format!("\u{201c}{name}\u{201d} makes no progress"),
            format!("Aspen woke @{lead} {FRUITLESS} times about the same thing, and it didn't get further. Aspen stops until something changes or you write to @{lead}."),
        ),
        "limit" => (
            format!("\u{201c}{name}\u{201d} reached its limit for today"),
            format!("Aspen woke @{lead} {limit} times in 24 hours. You can raise the limit in Settings \u{2192} Projects."),
        ),
        _ => (
            format!("\u{201c}{name}\u{201d} needs @{lead}, who isn't running"),
            "Start the agent, or choose another lead on the project's Brief.".into(),
        ),
    };
    crate::notify::raise(
        inner,
        lead,
        "project_quiet",
        &title,
        Some(&body),
        Some(&format!("/board/{}?view=brief", b.id)),
    );
}

/// Whether the goal's own notices take the place of "the project went
/// quiet": its lead is somewhere this node can see.
pub fn watched(inner: &Arc<NodeInner>, b: &Board) -> bool {
    let Some(g) = crate::project_goal::of(b) else {
        return false;
    };
    match (g.life, g.lead.as_deref()) {
        (Life::Active, Some(lead)) => {
            crate::projects::work_on(b)
                && !matches!(
                    crate::work_overview::look(inner, b).lead(lead),
                    Doing::Stopped | Doing::Unknown
                )
        }
        _ => false,
    }
}

/// For the card: the wakes, the newest first, and what holds the next.
pub fn view(inner: &NodeInner, b: &Board, g: &Goal) -> Value {
    let k = kept(inner, &b.id, g);
    let log: Vec<&Wake> = k.log.iter().rev().take(20).collect();
    json!({
        "log": log,
        "today": k.today(crate::store::now_epoch()),
        "held": k.held.filter(|h| !matches!(h.as_str(), "busy" | "too_soon")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::WorkItem;
    use std::collections::HashMap;

    const LIMIT: usize = 24;

    fn reason(key: &str) -> Reason {
        Reason {
            key: key.into(),
            kind: "stuck",
            text: key.into(),
            settle: SETTLE,
        }
    }

    fn facts(mv: Move, keys: &[&str], lead: Doing, edited: f64) -> Facts {
        Facts {
            mv,
            reasons: keys.iter().map(|k| reason(k)).collect(),
            lead,
            snap: Snap {
                edited,
                ..Default::default()
            },
            you: vec![],
            gone: vec![],
            wrote_at: None,
        }
    }

    fn stands() -> Move {
        Move::NeedsLead {
            why: Why::Stuck,
            items: vec![],
        }
    }

    fn woke(a: &[Act]) -> bool {
        a.iter().any(|x| matches!(x, Act::Wake(_)))
    }

    /// One look; a wake counts as sent, and the lead's turn ends 30 s later.
    fn step(k: &mut Kept, f: &Facts, now: f64, limit: usize) -> Vec<Act> {
        let a = decide(k, f, now, limit);
        for x in &a {
            if let Act::Wake(why) = x {
                sent(k, why, f.snap, now);
            }
        }
        a
    }

    fn idle(since: f64) -> Doing {
        Doing::Idle(Some(since))
    }

    #[test]
    fn a_reason_wakes_once_while_others_work() {
        let mut k = Kept::default();
        let f = |t: f64| facts(Move::UnderWay, &["low:a"], idle(t), 0.0);
        assert!(!woke(&step(&mut k, &f(0.0), 1000.0, LIMIT)));
        assert!(woke(&step(&mut k, &f(0.0), 1060.0, LIMIT)));
        for m in 2..60 {
            assert!(!woke(&step(
                &mut k,
                &f(1090.0),
                1000.0 + 60.0 * m as f64,
                LIMIT
            )));
        }
        // It went away, and came again.
        step(
            &mut k,
            &facts(Move::UnderWay, &[], idle(1090.0), 0.0),
            5000.0,
            LIMIT,
        );
        step(&mut k, &f(1090.0), 5060.0, LIMIT);
        assert!(woke(&step(&mut k, &f(1090.0), 5120.0, LIMIT)));
    }

    #[test]
    fn three_wakes_for_nothing_and_it_stops() {
        let mut k = Kept::default();
        let (mut wakes, mut told, mut idle_at) = (vec![], 0, 0.0);
        let mut run = |k: &mut Kept, from: usize, to: usize, edited: f64, wrote: Option<f64>| {
            for m in from..to {
                let now = m as f64 * 60.0;
                let mut f = facts(stands(), &["nothing_left"], idle(idle_at), edited);
                f.wrote_at = wrote;
                for a in step(k, &f, now, LIMIT) {
                    match a {
                        Act::Wake(_) => {
                            wakes.push(m);
                            idle_at = now + 30.0;
                        }
                        Act::Tell(w, _) => {
                            assert_eq!(w, "no_progress");
                            told += 1;
                        }
                        _ => {}
                    }
                }
            }
            (wakes.clone(), told)
        };
        let (w, t) = run(&mut k, 10, 500, 1.0, None);
        assert_eq!((w.len(), t), (3, 1), "{w:?}");
        assert!(w.windows(2).all(|p| p[1] - p[0] >= 10));
        // The operator writes to the lead: it starts again.
        let (w, t) = run(&mut k, 500, 900, 1.0, Some(499.0 * 60.0));
        assert_eq!((w.len(), t), (6, 2));
    }

    /// Seen on a real project (2026-12-26): each note to the lead brought
    /// the same blocked item up again two minutes later.
    #[test]
    fn a_word_from_the_operator_makes_no_news_while_work_goes_on() {
        let mut k = Kept::default();
        let mut f = facts(Move::UnderWay, &["stuck"], idle(0.0), 1.0);
        let mut wakes = 0;
        for m in 10..300 {
            let now = m as f64 * 60.0;
            if m % 50 == 0 {
                f.wrote_at = Some(now);
                f.lead = idle(now);
            }
            for a in step(&mut k, &f, now, LIMIT) {
                if matches!(a, Act::Wake(_)) {
                    wakes += 1;
                    f.lead = idle(now + 30.0);
                }
            }
        }
        assert_eq!(wakes, 1);
    }

    #[test]
    fn progress_keeps_it_going_up_to_the_limit() {
        let mut k = Kept::default();
        let (mut n, mut told) = (0, vec![]);
        let mut idle_at = 0.0;
        for m in 10..1000 {
            let now = m as f64 * 60.0;
            for a in step(
                &mut k,
                &facts(stands(), &[&format!("x{n}")], idle(idle_at), now),
                now,
                5,
            ) {
                match a {
                    Act::Wake(_) => {
                        n += 1;
                        idle_at = now + 30.0;
                    }
                    Act::Tell(w, _) => told.push(w),
                    _ => {}
                }
            }
        }
        assert_eq!((n, told), (5, vec!["limit"]));
    }

    #[test]
    fn notes_alone_dont_make_it_endless() {
        let mut k = Kept::default();
        let (mut n, mut told, mut idle_at) = (0, vec![], 0.0);
        for m in 10..1000 {
            let now = m as f64 * 60.0;
            // Each of the lead's turns changes an item.
            let f = facts(stands(), &["x"], idle(idle_at), idle_at);
            for a in step(&mut k, &f, now, LIMIT) {
                match a {
                    Act::Wake(_) => {
                        n += 1;
                        idle_at = now + 30.0;
                    }
                    Act::Tell(w, _) => told.push(w),
                    _ => {}
                }
            }
        }
        assert_eq!((n, told), (3, vec!["no_progress"]));
    }

    #[test]
    fn anyones_progress_starts_it_again() {
        let mut k = Kept {
            fruitless: FRUITLESS,
            ..Default::default()
        };
        let f = |e: f64| facts(stands(), &["x"], idle(0.0), e);
        assert!(!woke(&step(&mut k, &f(0.0), 1000.0, LIMIT)));
        assert!(!woke(&step(&mut k, &f(0.0), 2000.0, LIMIT)));
        assert!(woke(&step(&mut k, &f(5.0), 3000.0, LIMIT)));
    }

    #[test]
    fn waiting_for_you_uses_no_turns_and_says_so_once() {
        let mut k = Kept::default();
        let mv = || Move::WaitingForYou { items: vec![] };
        let f = |ids: &[&str]| {
            let mut f = facts(mv(), &[], idle(0.0), 0.0);
            f.you = ids
                .iter()
                .map(|i| ((*i).into(), "t".into(), true, 0))
                .collect();
            f
        };
        let mut told = vec![];
        for m in 0..300 {
            let ids: &[&str] = match m {
                0..100 => &["a", "b"],
                100..200 => &["b"],
                _ => &["b", "c"],
            };
            let acts = step(&mut k, &f(ids), m as f64 * 60.0, LIMIT);
            assert!(!woke(&acts));
            told.extend(acts.iter().map(|_| m));
        }
        // At first, and when `c` joined; not when `a` was answered.
        assert_eq!(told, [2, 200]);
        // An answer the lead was waiting for.
        let mut after = f(&["c"]);
        after.gone = vec![("b".into(), "b is done: yes".into())];
        assert!(woke(&step(&mut k, &after, 20_000.0, LIMIT)));
        assert!(!woke(&step(&mut k, &f(&["c"]), 21_000.0, LIMIT)));
    }

    #[test]
    fn a_lead_who_works_or_isnt_there_gets_nothing() {
        for (lead, word) in [(Doing::Works, "busy"), (Doing::Stopped, "lead_off")] {
            let mut k = Kept::default();
            let mut acts = vec![];
            for m in 0..30 {
                acts.extend(step(
                    &mut k,
                    &facts(stands(), &["x"], lead, 0.0),
                    m as f64 * 60.0,
                    LIMIT,
                ));
            }
            assert!(!woke(&acts));
            assert_eq!(acts[0], Act::Held(word));
            assert_eq!(acts.len(), if word == "busy" { 1 } else { 2 });
        }
    }

    fn item(v: Value) -> WorkItem {
        let mut o = json!({ "project": "p", "title": "t", "by": "lead@r", "at": 1.0 });
        for (key, x) in v.as_object().unwrap() {
            o[key] = x.clone();
        }
        serde_json::from_value(o).unwrap()
    }

    fn board() -> Board {
        serde_json::from_value(json!({
            "id": "p", "name": "P", "updated_at": 0.0,
            "settings": { "work": true, "take_work": true },
            "goal": { "text": "Done.", "lead": "lead@r@n1", "decide": "undoable", "life": "active", "set_at": 1.0 },
        }))
        .unwrap()
    }

    fn at(items: Vec<WorkItem>, main: Doing) -> (Move, Vec<(&'static str, String)>) {
        let b = board();
        let g = crate::project_goal::of(&b).unwrap();
        let team = ["lead@r".to_owned(), "main@r".to_owned()];
        let states = HashMap::from([
            ("lead@r".to_owned(), idle(0.0)),
            ("main@r".to_owned(), main),
        ]);
        let l = crate::work_overview::look_at(&b, &team, &items, states, 10_000.0);
        let mv = crate::project_goal::where_it_is(&g, &l);
        let r = reasons(&b, &g, &l, &mv, 300.0);
        (mv, r.into_iter().map(|r| (r.kind, r.key)).collect())
    }

    #[test]
    fn what_the_lead_is_needed_for() {
        let going = || item(json!({ "id": "a", "status": "in_progress", "assignee": "main@r" }));
        // One more in reach, through the one in hand; the outline isn't.
        let next = item(json!({ "id": "b", "assignee": "main@r", "blocks": ["a"] }));
        let outline = item(json!({ "id": "c", "assignee": "main@r", "labels": ["outline"] }));
        let (mv, r) = at(vec![going(), next.clone(), outline.clone()], Doing::Works);
        assert_eq!(mv, Move::UnderWay);
        assert_eq!(r, [("low", "low:main@r".to_owned())]);
        let more = item(json!({ "id": "d", "assignee": "main@r", "blocks": ["b"] }));
        assert_eq!(at(vec![going(), next, outline, more], Doing::Works).1, []);
        // A heading that nobody takes, with its part done.
        let top = item(json!({ "id": "top", "status": "blocked", "blocks": ["x"] }));
        let part = item(json!({ "id": "x", "status": "done", "parent": "top" }));
        let (_, r) = at(vec![top, part], idle(9_990.0));
        assert_eq!(r, [("stage", "stage:top".to_owned())]);
        // What only the operator can do: nobody is woken.
        let you = item(json!({ "id": "q", "assignee": "operator" }));
        let (mv, r) = at(vec![you], idle(0.0));
        assert!(matches!(mv, Move::WaitingForYou { .. }));
        assert_eq!(r, []);
        assert_eq!(at(vec![], idle(0.0)).1[0].0, "nothing_left");
    }

    /// How often a real history would have woken its lead. Run by hand:
    /// `ASPEN_REPLAY=<file> cargo test -p aspen-node replay -- --ignored --nocapture`,
    /// with `{board, lead, team, items, events: [[ts, id, status, assignee]],
    /// turns: [[agent, from, to]]}`. The lead's wakes change nothing here.
    #[test]
    #[ignore]
    fn replay() {
        let v: Value =
            serde_json::from_slice(&std::fs::read(std::env::var("ASPEN_REPLAY").unwrap()).unwrap())
                .unwrap();
        let mut b = board();
        b.id = v["board"].as_str().unwrap().into();
        let lead = v["lead"].as_str().unwrap();
        b.goal.as_mut().unwrap()["lead"] = json!(lead);
        let g = crate::project_goal::of(&b).unwrap();
        let team: Vec<String> = serde_json::from_value(v["team"].clone()).unwrap();
        let last: HashMap<String, WorkItem> = v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| serde_json::from_value::<WorkItem>(w.clone()).unwrap())
            .map(|w| (w.id.clone(), w))
            .collect();
        let events = v["events"].as_array().unwrap();
        let turns = v["turns"].as_array().unwrap();
        let (mut items, mut k) = (HashMap::<String, WorkItem>::new(), Kept::default());
        let (mut e, mut why, mut states_n) = (0, BTreeMap::new(), BTreeMap::new());
        let (from, to) = (
            events[0][0].as_f64().unwrap(),
            events.last().unwrap()[0].as_f64().unwrap(),
        );
        let (mut now, mut results, mut told) = (from, BTreeMap::new(), BTreeMap::new());
        let mut woke_idle = 0.0;
        while now < to {
            while e < events.len() && events[e][0].as_f64().unwrap() <= now {
                let x = &events[e];
                e += 1;
                let Some(mut w) = last.get(x[1].as_str().unwrap()).cloned() else {
                    continue;
                };
                w.status = x[2].as_str().unwrap().into();
                w.assignee = x[3].as_str().map(str::to_owned);
                w.edited = x[0].as_f64().unwrap();
                w.stamps.insert("status".into(), w.edited);
                items.insert(w.id.clone(), w);
            }
            let states: HashMap<String, Doing> = team
                .iter()
                .map(|m| {
                    let mine = turns.iter().filter(|t| t[0].as_str() == Some(m));
                    let mut d = idle(from);
                    let mut end = from;
                    for t in mine {
                        let (a, z) = (t[1].as_f64().unwrap(), t[2].as_f64().unwrap());
                        if a <= now && now < z {
                            d = Doing::Works;
                            break;
                        }
                        if z <= now && z > end {
                            end = z;
                            d = idle(end);
                        }
                    }
                    if let (true, Doing::Idle(Some(t))) = (m == lead, d) {
                        d = idle(t.max(woke_idle));
                    }
                    (m.clone(), d)
                })
                .collect();
            let all: Vec<WorkItem> = items.values().cloned().collect();
            let l = crate::work_overview::look_at(&b, &team, &all, states, now);
            let mv = crate::project_goal::where_it_is(&g, &l);
            *states_n.entry(mv.word()).or_insert(0) += 1;
            let f = Facts {
                reasons: reasons(&b, &g, &l, &mv, 300.0),
                mv,
                lead: l.lead(lead),
                snap: Snap {
                    done: all.iter().filter(|w| w.status == "done").count(),
                    items: all.len(),
                    edited: all.iter().map(|w| w.edited).fold(0.0, f64::max),
                    decided: 0,
                },
                you: l
                    .left
                    .iter()
                    .filter(|x| x.for_a_person())
                    .map(|x| (x.id.clone(), x.title.clone(), false, x.frees))
                    .collect(),
                gone: vec![],
                wrote_at: None,
            };
            for a in step(&mut k, &f, now, LIMIT) {
                match a {
                    Act::Wake(rs) => {
                        // Its turn ends 3 minutes later.
                        woke_idle = now + 170.0;
                        for r in rs {
                            *why.entry(r.kind).or_insert(0) += 1;
                        }
                        *results.entry("wakes").or_insert(0) += 1;
                    }
                    Act::Result(r) => *results.entry(r).or_insert(0) += 1,
                    Act::Tell(w, _) => *told.entry(w).or_insert(0) += 1,
                    Act::Held(_) => {}
                }
            }
            now += 60.0;
        }
        println!("days {:.1}, items {}", (to - from) / DAY, items.len());
        println!(
            "minutes {states_n:?}\nwoken for {why:?}\nwakes and results {results:?}\ntold {told:?}"
        );
    }
}
