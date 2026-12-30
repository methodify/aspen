//! Work across projects (docs/WORK.md): every open item of the projects
//! the caller may read, each with whose turn it is, and what was finished.
//!
//! A status says what was recorded; `turn` says who has to act for the
//! item to move. It's worked out from the item, what it waits on, and what
//! its agent is doing, and never stored.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::Serialize;
use serde_json::{json, Value};

use crate::attention::Viewer;
use crate::authz::Cap;
use crate::node::{NodeInner, TurnState};
use crate::store::Board;
use crate::work::{WorkItem, REQUEST};

const DAY: f64 = 86_400.0;
/// How many days of finished work the shape of a project covers.
pub const DAYS: usize = 28;
/// An agent that has been idle this long isn't between two turns.
pub(crate) const IDLE: f64 = 300.0;

/// Who has to act next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Turn {
    /// The viewer.
    You,
    /// Somebody should, and nobody will without a change.
    Nobody,
    /// Someone is at it.
    Going,
    /// An agent takes it by itself.
    Next,
    /// Something else comes first.
    Waiting,
}

/// What an agent is doing, as this node knows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Doing {
    Works,
    /// Nothing runs; since when, if known.
    Idle(Option<f64>),
    Stopped,
    /// No node that is linked now has it.
    Unknown,
}

/// What one project adds to the decision.
pub struct About<'a> {
    pub now: f64,
    /// The assignees that mean the viewer.
    pub you: &'a [String],
    /// The viewer may answer requests here.
    pub answers: bool,
    /// The items of every readable project, by id, deleted ones left out.
    pub all: &'a HashMap<&'a str, &'a WorkItem>,
    pub doing: &'a dyn Fn(&str) -> Doing,
    /// The agent takes work by itself on this project.
    pub takes: &'a dyn Fn(&str) -> bool,
    /// A running member takes items that nobody is on.
    pub taker: bool,
}

fn has_parts(w: &WorkItem, a: &About) -> bool {
    a.all.values().any(|c| c.parent.as_deref() == Some(&w.id))
}

/// Whose turn an open item is, and why, as a word the console puts in a
/// sentence.
pub fn turn(w: &WorkItem, a: &About) -> (Turn, &'static str) {
    if w.kind == REQUEST {
        return if a.answers {
            (Turn::You, "request")
        } else {
            (Turn::Waiting, "answer")
        };
    }
    if w.defer_until.is_some_and(|t| t > a.now) {
        return (Turn::Waiting, "date");
    }
    if w.status == "deferred" {
        // Nothing sets it back to open when its date comes.
        return match w.defer_until {
            Some(_) => (Turn::Nobody, "due"),
            None => (Turn::Waiting, "deferred"),
        };
    }
    if !waits(w, a.all).is_empty() {
        return (Turn::Waiting, "items");
    }
    if a.all
        .values()
        .any(|c| c.parent.as_deref() == Some(&w.id) && c.status != "done")
    {
        return (Turn::Waiting, "parts");
    }
    let who = w.assignee.as_deref();
    // Also a blocked one: agents hand an item over and leave it blocked.
    if who.is_some_and(|x| a.you.iter().any(|y| y == x)) {
        return (Turn::You, "assigned");
    }
    if w.status == "open" && w.labels.iter().any(|l| l == crate::work::OUTLINE) && !has_parts(w, a)
    {
        return (Turn::Waiting, "outline");
    }
    if w.status == "blocked" {
        // Its items may be done while its agent still waits for an answer.
        let asks = last_note(&w.body).is_some_and(|(_, t)| names_operator(&t));
        return if w.blocks.is_empty() || asks {
            (Turn::Waiting, "said")
        } else {
            (Turn::Nobody, "unblocked")
        };
    }
    let Some(who) = who else {
        return match (w.status.as_str(), a.taker) {
            ("open", true) => (Turn::Next, "anyone"),
            _ => (Turn::Nobody, "unassigned"),
        };
    };
    if who == "operator" || who.starts_with("person:") {
        return (Turn::Waiting, "person");
    }
    match (w.status == "in_progress", (a.doing)(who)) {
        (_, Doing::Stopped) => (Turn::Nobody, "stopped"),
        (_, Doing::Unknown) => (Turn::Nobody, "unknown"),
        (true, Doing::Works) => (Turn::Going, "works"),
        (true, Doing::Idle(Some(t))) if a.now - t >= IDLE => (Turn::Nobody, "idle"),
        (true, Doing::Idle(_)) => (Turn::Going, "between"),
        (false, _) if (a.takes)(who) => (Turn::Next, "assigned"),
        (false, _) => (Turn::Nobody, "not_started"),
    }
}

/// The items it waits on that aren't done.
fn waits(w: &WorkItem, all: &HashMap<&str, &WorkItem>) -> Vec<String> {
    w.blocks
        .iter()
        .filter(|b| all.get(b.as_str()).is_some_and(|x| x.status != "done"))
        .cloned()
        .collect()
}

/// How many open items wait on each, directly or through another.
fn frees(all: &HashMap<&str, &WorkItem>) -> HashMap<String, usize> {
    let mut n: HashMap<String, usize> = HashMap::new();
    for w in all.values().filter(|w| w.status != "done") {
        let mut todo = waits(w, all);
        let mut seen: Vec<String> = Vec::new();
        while let Some(b) = todo.pop() {
            if b == w.id || seen.contains(&b) {
                continue;
            }
            if let Some(x) = all.get(b.as_str()) {
                todo.extend(waits(x, all));
            }
            seen.push(b);
        }
        for b in seen {
            *n.entry(b).or_default() += 1;
        }
    }
    n
}

/// The last note on an item (`work::update` writes them at the body's
/// end): who wrote it, and its first line.
pub fn last_note(body: &str) -> Option<(String, String)> {
    let at = if body.starts_with("\u{2014} @") {
        body.rfind("\n\n\u{2014} @").map(|i| i + 2).unwrap_or(0)
    } else {
        body.rfind("\n\n\u{2014} @")? + 2
    };
    let rest = &body[at..];
    let head = rest.strip_prefix("\u{2014} @")?;
    let (by, tail) = head.split_once(" (")?;
    let (_, text) = tail.split_once("): ")?;
    if by.contains(char::is_whitespace) {
        return None;
    }
    let line = text.lines().next().unwrap_or("").trim();
    Some((by.to_owned(), cut(line, 280)))
}

fn cut(s: &str, n: usize) -> String {
    let mut out: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        out.push('\u{2026}');
    }
    out
}

/// When a finished item was closed: a later note or label changes `edited`.
pub(crate) fn closed_at(w: &WorkItem) -> f64 {
    w.stamps.get("status").copied().unwrap_or(w.edited)
}

/// How many were finished on each of the last [`DAYS`] days, oldest first.
fn per_day<'a>(items: impl Iterator<Item = &'a WorkItem>, now: f64) -> Vec<u32> {
    let mut d = vec![0; DAYS];
    for w in items.filter(|w| w.status == "done") {
        let ago = ((now - closed_at(w)).max(0.0) / DAY) as usize;
        if ago < DAYS {
            d[DAYS - 1 - ago] += 1;
        }
    }
    d
}

/// An item without its body, which can be long.
fn slim(w: &WorkItem) -> Value {
    let mut v = json!(w);
    if let Some(o) = v.as_object_mut() {
        for k in ["body", "stamps", "deleted"] {
            o.remove(k);
        }
    }
    v
}

/// The items it's part of, the outermost first, with their titles.
fn part_of(w: &WorkItem, all: &[WorkItem]) -> Value {
    if w.parent.is_none() {
        return json!([]);
    }
    crate::work::above(&w.id, all)
        .into_iter()
        .map(|x| json!({ "id": x.id, "title": x.title }))
        .collect()
}

/// The fields of a finished item that a list shows. There are many of them.
const LISTED: &[&str] = &[
    "id",
    "project",
    "title",
    "kind",
    "priority",
    "status",
    "assignee",
    "by",
    "at",
    "edited",
    "labels",
    "metadata",
    "parent",
    "claimed_at",
];

/// The projects that have work and that the caller may read.
fn projects(inner: &Arc<NodeInner>) -> Vec<Board> {
    let mut l: Vec<Board> = crate::boards::served_boards(inner, false)
        .unwrap_or_default()
        .into_iter()
        .filter(|b| crate::projects::work_on(b) && crate::projects::status(b) != "archived")
        .filter(|b| crate::authz::may_read_project(inner, &b.id))
        .collect();
    l.sort_by_key(|b| b.name.to_lowercase());
    l
}

fn by_project(inner: &NodeInner, boards: &[Board]) -> BTreeMap<String, Vec<WorkItem>> {
    let mut m: BTreeMap<String, Vec<WorkItem>> =
        boards.iter().map(|b| (b.id.clone(), vec![])).collect();
    let meshes: HashMap<&str, String> = boards
        .iter()
        .map(|b| (b.id.as_str(), crate::boards::mesh_of(inner, b)))
        .collect();
    for mut w in inner.store.work_items(None).unwrap_or_default() {
        if w.deleted {
            continue;
        }
        if let Some(l) = m.get_mut(&w.project) {
            w.assignee = crate::attention::meant(inner, &meshes[w.project.as_str()], &w);
            l.push(w);
        }
    }
    m
}

/// `name@repo`, without the node.
fn key(agent: &str) -> &str {
    match agent.match_indices('@').nth(1) {
        Some((i, _)) => &agent[..i],
        None => agent,
    }
}

/// What every agent on the mesh is doing, by `name@repo`. The liveliest
/// wins when two nodes have the name.
fn doing(inner: &Arc<NodeInner>) -> HashMap<String, Doing> {
    let rank = |d: &Doing| match d {
        Doing::Works => 3,
        Doing::Idle(_) => 2,
        Doing::Stopped => 1,
        Doing::Unknown => 0,
    };
    let mut m: HashMap<String, Doing> = HashMap::new();
    let mut put = |name: &str, d: Doing| {
        let e = m.entry(key(name).to_owned()).or_insert(Doing::Unknown);
        if rank(&d) > rank(e) {
            *e = d;
        }
    };
    for a in inner.store.agents().unwrap_or_default() {
        let d = match inner.live(&a.name) {
            None => Doing::Stopped,
            Some(s) => {
                let behind = crate::node::works_behind(&s.activity_counts.lock().unwrap());
                if behind || s.turn_state() == TurnState::Busy {
                    Doing::Works
                } else {
                    Doing::Idle(s.summary.lock().unwrap().idle_since)
                }
            }
        };
        put(&a.name, d);
    }
    let remote = inner
        .mesh()
        .map(|m| m.remote_snapshot())
        .unwrap_or_default();
    for (_, agents) in &remote {
        for a in agents {
            let behind = a.activities.as_ref().is_some_and(crate::node::works_behind);
            let d = if !a.live {
                Doing::Stopped
            } else if behind || a.turn_state.as_deref() == Some("busy") {
                Doing::Works
            } else {
                let since = a.summary.as_ref().and_then(|s| s["idle_since"].as_f64());
                Doing::Idle(since)
            };
            put(&a.name, d);
        }
    }
    m
}

/// Each open item of a project with whose turn it is, and why.
#[allow(clippy::too_many_arguments)]
fn turns<'a>(
    b: &Board,
    team: &[String],
    mine: &'a [WorkItem],
    all: &HashMap<&str, &WorkItem>,
    state: &dyn Fn(&str) -> Doing,
    you: &[String],
    answers: bool,
    now: f64,
) -> Vec<(&'a WorkItem, Turn, &'static str)> {
    let takes = |a: &str| {
        crate::take::on_for(b, a)
            || team
                .iter()
                .any(|m| key(m) == key(a) && crate::take::on_for(b, m))
    };
    let taker = !crate::take::assigned_only(b)
        && team.iter().any(|m| {
            crate::take::on_for(b, m) && matches!(state(m), Doing::Works | Doing::Idle(_))
        });
    let about = About {
        now,
        you,
        answers,
        all,
        doing: state,
        takes: &takes,
        taker,
    };
    mine.iter()
        .filter(|w| w.status != "done")
        .map(|w| {
            let (t, why) = turn(w, &about);
            (w, t, why)
        })
        .collect()
}

/// One look at a project's work and its team, the same for whoever asks:
/// what waits for a person is `Turn::You`, whoever may answer.
pub(crate) struct Look {
    pub left: Vec<crate::project_goal::Left>,
    /// A member is in a turn, or something of theirs runs.
    pub works: bool,
    /// For each member who takes work and has had some here: how many open
    /// items they reach without anyone's help.
    pub reach: Vec<(String, usize)>,
    pub items: Vec<WorkItem>,
    states: HashMap<String, Doing>,
}

impl Look {
    pub fn lead(&self, lead: &str) -> Doing {
        self.states
            .get(key(lead))
            .copied()
            .unwrap_or(Doing::Unknown)
    }
}

pub(crate) fn look(inner: &Arc<NodeInner>, b: &Board) -> Look {
    let every = inner.store.work_items(None).unwrap_or_default();
    look_at(
        b,
        &crate::topology::board_panes(inner, b),
        &every,
        doing(inner),
        crate::store::now_epoch(),
    )
}

/// The project's items that wait for something only a person can do, with
/// the last note on each. What holds up the most comes first.
pub(crate) fn needs_a_person(inner: &Arc<NodeInner>, b: &Board) -> Vec<Value> {
    if !crate::projects::work_on(b) {
        return vec![];
    }
    let l = look(inner, b);
    let mut out: Vec<_> = l.left.iter().filter(|x| x.for_a_person()).collect();
    out.sort_by(|a, b| b.frees.cmp(&a.frees).then(a.id.cmp(&b.id)));
    out.into_iter()
        .map(|x| {
            let body = l
                .items
                .iter()
                .find(|w| w.id == x.id)
                .map(|w| w.body.as_str());
            let note = last_note(body.unwrap_or("")).map(|(by, t)| json!({ "by": by, "text": t }));
            json!({ "id": x.id, "title": x.title, "frees": x.frees, "note": note })
        })
        .collect()
}

/// [`look`], from the items of every project and what each agent does.
pub(crate) fn look_at(
    b: &Board,
    team: &[String],
    every: &[WorkItem],
    states: HashMap<String, Doing>,
    now: f64,
) -> Look {
    let all: HashMap<&str, &WorkItem> = every
        .iter()
        .filter(|w| !w.deleted)
        .map(|w| (w.id.as_str(), w))
        .collect();
    let mut items: Vec<WorkItem> = all
        .values()
        .filter(|w| w.project == b.id)
        .map(|w| (*w).clone())
        .collect();
    items.sort_by(|a, b| a.at.total_cmp(&b.at).then(a.id.cmp(&b.id)));
    let state = |a: &str| states.get(key(a)).copied().unwrap_or(Doing::Unknown);
    let frees = frees(&all);
    let people = items.iter().filter_map(|w| w.assignee.clone());
    let you: Vec<String> = people
        .filter(|a| a == "operator" || a.starts_with("person:"))
        .collect();
    let turned = turns(b, team, &items, &all, &state, &you, true, now);
    let reach = reach(b, team, &items, &turned, &all, &state);
    let left = turned
        .into_iter()
        .map(|(w, turn, why)| crate::project_goal::Left {
            id: w.id.clone(),
            title: w.title.clone(),
            by: w.by.clone(),
            assignee: w.assignee.clone(),
            parts: w.parts(&items),
            turn,
            why,
            asks: last_note(&w.body).is_some_and(|(_, t)| names_operator(&t)),
            waits_itself: !waits(w, &all).is_empty(),
            frees: frees.get(&w.id).copied().unwrap_or(0),
        })
        .collect();
    let works = team.iter().any(|m| state(m) == Doing::Works);
    Look {
        left,
        works,
        reach,
        items,
        states,
    }
}

/// How far each member gets without help. An item is in reach when a
/// member takes it by themselves, and what it waits for is done, being
/// done, or in reach too.
fn reach(
    b: &Board,
    team: &[String],
    items: &[WorkItem],
    turned: &[(&WorkItem, Turn, &'static str)],
    all: &HashMap<&str, &WorkItem>,
    state: &dyn Fn(&str) -> Doing,
) -> Vec<(String, usize)> {
    let taking: Vec<&String> = team
        .iter()
        .filter(|m| crate::take::on_for(b, m) && matches!(state(m), Doing::Works | Doing::Idle(_)))
        .collect();
    let own = |w: &WorkItem, m: &str| w.assignee.as_deref().is_some_and(|a| key(a) == key(m));
    let anyones = |w: &WorkItem| w.assignee.is_none() && !crate::take::assigned_only(b);
    let takeable = |w: &WorkItem| {
        w.status == "open"
            && w.kind != REQUEST
            && w.defer_until.is_none()
            && !w.is_outline(items)
            && (anyones(w) && !taking.is_empty() || taking.iter().any(|m| own(w, m)))
    };
    let going: Vec<&str> = turned
        .iter()
        .filter(|(_, t, _)| *t == Turn::Going)
        .map(|(w, _, _)| w.id.as_str())
        .collect();
    let mut got: Vec<&str> = going.clone();
    loop {
        let more: Vec<&str> = items
            .iter()
            .filter(|w| !got.contains(&w.id.as_str()) && takeable(w))
            .filter(|w| waits(w, all).iter().all(|x| got.contains(&x.as_str())))
            .filter(|w| {
                items
                    .iter()
                    .filter(|c| c.parent.as_deref() == Some(&w.id) && c.status != "done")
                    .all(|c| got.contains(&c.id.as_str()))
            })
            .map(|w| w.id.as_str())
            .collect();
        if more.is_empty() {
            break;
        }
        got.extend(more);
    }
    taking
        .into_iter()
        // Someone who never had an item here isn't running out of them.
        .filter(|m| {
            items
                .iter()
                .any(|w| own(w, m) && matches!(w.status.as_str(), "done" | "in_progress"))
        })
        .map(|m| {
            let n = items
                .iter()
                .filter(|w| got.contains(&w.id.as_str()) && !going.contains(&w.id.as_str()))
                // The check of a heading isn't work to go on with.
                .filter(|w| w.parts(items) == 0 && (own(w, m) || anyones(w)))
                .count();
            (m.clone(), n)
        })
        .collect()
}

/// GET /api/work: the open items with whose turn each is, and the shape of
/// each project.
pub fn open(inner: &Arc<NodeInner>) -> Value {
    let now = crate::store::now_epoch();
    let boards = projects(inner);
    let held = by_project(inner, &boards);
    let all: HashMap<&str, &WorkItem> = held
        .values()
        .flatten()
        .map(|w| (w.id.as_str(), w))
        .collect();
    let frees = frees(&all);
    let states = doing(inner);
    let state = |a: &str| states.get(key(a)).copied().unwrap_or(Doing::Unknown);
    let mut items = Vec::new();
    let mut shapes = Vec::new();
    for b in &boards {
        let mine = &held[&b.id];
        let viewer = Viewer::current_in(inner, &crate::boards::mesh_of(inner, b));
        let you = viewer.assignees();
        let writes = crate::library::may(inner, &b.id, Cap::WorkWrite).is_ok();
        let team = crate::topology::board_panes(inner, b);
        for (w, t, why) in turns(b, &team, mine, &all, &state, &you, writes, now) {
            let mut v = slim(w);
            v["part_of"] = part_of(w, mine);
            v["turn"] = json!(t);
            v["why"] = json!(why);
            v["yours"] = json!(w.assignee.as_ref().is_some_and(|a| you.contains(a)));
            v["waits"] = json!(waits(w, &all));
            v["frees"] = json!(frees.get(&w.id).copied().unwrap_or(0));
            let parts: Vec<&WorkItem> = mine
                .iter()
                .filter(|c| c.parent.as_deref() == Some(&w.id))
                .collect();
            if !parts.is_empty() {
                let done = parts.iter().filter(|c| c.status == "done").count();
                v["parts"] = json!({ "done": done, "total": parts.len() });
            }
            if let Some((by, text)) = last_note(&w.body) {
                // Agents write what they wait for in a note, and leave the
                // item as theirs.
                v["asks_operator"] = json!(
                    why == "said"
                        && names_operator(&text)
                        && crate::attention::named_in_note(inner, b, &viewer, w, &by)
                );
                v["note"] = json!({ "by": by, "text": text });
            }
            items.push(v);
        }
        let days = per_day(mine.iter(), now);
        shapes.push(json!({
            "id": b.id,
            "name": b.name,
            "writes": writes,
            "take_work": b.settings.as_ref().and_then(|s| s["take_work"].as_bool()).unwrap_or(false),
            "team": team.iter().map(|m| key(m)).collect::<std::collections::BTreeSet<_>>(),
            "days": days,
            "finished": mine.iter().filter(|w| w.status == "done").count(),
            "added_7d": mine.iter().filter(|w| now - w.at < 7.0 * DAY).count(),
        }));
    }
    json!({ "now": now, "projects": shapes, "items": items })
}

fn names_operator(note: &str) -> bool {
    note.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w == "operator")
}

/// GET /api/work/finished?days=: what was closed in the last days, newest
/// first, with its reason.
pub fn finished(inner: &Arc<NodeInner>, days: u32) -> Value {
    let now = crate::store::now_epoch();
    let since = now - f64::from(days.clamp(1, 366)) * DAY;
    let boards = projects(inner);
    let held = by_project(inner, &boards);
    let mut l: Vec<(f64, &WorkItem)> = held
        .values()
        .flatten()
        .filter(|w| w.status == "done")
        .map(|w| (closed_at(w), w))
        .collect();
    let older = l.iter().filter(|(t, _)| *t < since).count();
    l.retain(|(t, _)| *t >= since);
    l.sort_by(|a, b| b.0.total_cmp(&a.0));
    let items: Vec<Value> = l
        .into_iter()
        .map(|(t, w)| {
            let mut v = slim(w);
            if let Some(o) = v.as_object_mut() {
                o.retain(|k, _| LISTED.contains(&k.as_str()));
            }
            // The whole reason comes with the item.
            v["reason"] = json!(w.reason.as_deref().map(|r| cut(r, 300)));
            v["closed_at"] = json!(t);
            v["part_of"] = held.get(&w.project).map_or(json!([]), |l| part_of(w, l));
            v
        })
        .collect();
    json!({
        "now": now, "older": older, "items": items,
        "projects": boards.iter().map(|b| json!({ "id": b.id, "name": b.name })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(v: Value) -> WorkItem {
        let mut base = json!({ "project": "p", "title": "T", "by": "operator", "at": 1.0 });
        for (k, x) in v.as_object().unwrap() {
            base[k] = x.clone();
        }
        serde_json::from_value(base).unwrap()
    }

    struct Case {
        items: Vec<WorkItem>,
        doing: Doing,
        takes: bool,
        taker: bool,
        answers: bool,
    }
    impl Case {
        fn of(items: Vec<Value>) -> Case {
            Case {
                items: items.into_iter().map(item).collect(),
                doing: Doing::Works,
                takes: false,
                taker: false,
                answers: true,
            }
        }
        /// The turn of the first item.
        fn turn(&self) -> (Turn, &'static str) {
            let all: HashMap<&str, &WorkItem> =
                self.items.iter().map(|w| (w.id.as_str(), w)).collect();
            turn(
                &self.items[0],
                &About {
                    now: 1000.0,
                    you: &["operator".to_owned()],
                    answers: self.answers,
                    all: &all,
                    doing: &|_| self.doing,
                    takes: &|_| self.takes,
                    taker: self.taker,
                },
            )
        }
    }
    fn one(v: Value) -> Case {
        Case::of(vec![v])
    }

    #[test]
    fn what_is_yours_is_your_turn_also_when_an_agent_left_it_blocked() {
        let you = json!({ "id": "a", "assignee": "operator" });
        assert_eq!(one(you).turn(), (Turn::You, "assigned"));
        let b = json!({ "id": "a", "assignee": "operator", "status": "blocked" });
        assert_eq!(one(b).turn(), (Turn::You, "assigned"));
        // Not while something else comes first.
        let c = Case::of(vec![
            json!({ "id": "a", "assignee": "operator", "blocks": ["b"] }),
            json!({ "id": "b" }),
        ]);
        assert_eq!(c.turn(), (Turn::Waiting, "items"));
        let mut r = one(json!({ "id": "a", "kind": "request" }));
        assert_eq!(r.turn(), (Turn::You, "request"));
        r.answers = false;
        assert_eq!(r.turn(), (Turn::Waiting, "answer"));
    }

    #[test]
    fn work_in_progress_follows_its_agent() {
        let mut c = one(json!({ "id": "a", "assignee": "x@r", "status": "in_progress" }));
        assert_eq!(c.turn(), (Turn::Going, "works"));
        c.doing = Doing::Idle(Some(990.0));
        assert_eq!(c.turn(), (Turn::Going, "between"));
        c.doing = Doing::Idle(Some(100.0));
        assert_eq!(c.turn(), (Turn::Nobody, "idle"));
        c.doing = Doing::Stopped;
        assert_eq!(c.turn(), (Turn::Nobody, "stopped"));
        c.doing = Doing::Unknown;
        assert_eq!(c.turn(), (Turn::Nobody, "unknown"));
    }

    #[test]
    fn open_work_is_next_only_when_an_agent_takes_it_by_itself() {
        let mut c = one(json!({ "id": "a" }));
        assert_eq!(c.turn(), (Turn::Nobody, "unassigned"));
        c.taker = true;
        assert_eq!(c.turn(), (Turn::Next, "anyone"));
        let mut c = one(json!({ "id": "a", "assignee": "x@r" }));
        assert_eq!(c.turn(), (Turn::Nobody, "not_started"));
        c.takes = true;
        assert_eq!(c.turn(), (Turn::Next, "assigned"));
        c.doing = Doing::Stopped;
        assert_eq!(c.turn(), (Turn::Nobody, "stopped"));
        let c = one(json!({ "id": "a", "assignee": "person:ana" }));
        assert_eq!(c.turn(), (Turn::Waiting, "person"));
    }

    #[test]
    fn waiting_ends_when_what_it_waited_for_came() {
        let blocked = json!({ "id": "a", "assignee": "x@r", "status": "blocked" });
        assert_eq!(one(blocked).turn(), (Turn::Waiting, "said"));
        let b = json!({ "id": "a", "status": "blocked", "blocks": ["b"] });
        let c = Case::of(vec![b.clone(), json!({ "id": "b" })]);
        assert_eq!(c.turn(), (Turn::Waiting, "items"));
        let c = Case::of(vec![b, json!({ "id": "b", "status": "done" })]);
        assert_eq!(c.turn(), (Turn::Nobody, "unblocked"));
        let asks = json!({ "id": "a", "status": "blocked", "blocks": ["b"],
            "body": "X\n\n\u{2014} @x@r (2026-12-23 10:20 UTC): Waiting for the operator." });
        let c = Case::of(vec![asks, json!({ "id": "b", "status": "done" })]);
        assert_eq!(c.turn(), (Turn::Waiting, "said"));
        let d = json!({ "id": "a", "status": "deferred", "defer_until": 2000.0 });
        assert_eq!(one(d).turn(), (Turn::Waiting, "date"));
        let d = json!({ "id": "a", "status": "deferred", "defer_until": 500.0 });
        assert_eq!(one(d).turn(), (Turn::Nobody, "due"));
        let d = json!({ "id": "a", "status": "deferred" });
        assert_eq!(one(d).turn(), (Turn::Waiting, "deferred"));
        // A heading waits on its parts.
        let c = Case::of(vec![
            json!({ "id": "a" }),
            json!({ "id": "b", "parent": "a" }),
        ]);
        assert_eq!(c.turn(), (Turn::Waiting, "parts"));
        // An outline waits for detail; once it has parts, for them.
        let o = json!({ "id": "a", "assignee": "x@r", "labels": ["outline"] });
        assert_eq!(one(o.clone()).turn(), (Turn::Waiting, "outline"));
        let mut c = Case::of(vec![
            o,
            json!({ "id": "b", "parent": "a", "status": "done" }),
        ]);
        c.takes = true;
        assert_eq!(c.turn(), (Turn::Next, "assigned"));
    }

    #[test]
    fn counts_what_an_item_frees_through_others_once() {
        let l: Vec<WorkItem> = [
            json!({ "id": "a" }),
            json!({ "id": "b", "blocks": ["a"] }),
            json!({ "id": "c", "blocks": ["a", "b"] }),
            json!({ "id": "d", "blocks": ["c"], "status": "done" }),
            // A circle doesn't hang it.
            json!({ "id": "e", "blocks": ["f"] }),
            json!({ "id": "f", "blocks": ["e"] }),
        ]
        .into_iter()
        .map(item)
        .collect();
        let n = frees(&l.iter().map(|w| (w.id.as_str(), w)).collect());
        assert_eq!(
            (n.get("a"), n.get("b"), n.get("c")),
            (Some(&2), Some(&1), None)
        );
        assert_eq!((n.get("e"), n.get("f")), (Some(&1), Some(&1)));
    }

    #[test]
    fn reads_the_last_note() {
        let b = "What to do.\n\n\u{2014} @x@r (2026-12-23 10:20 UTC): First.\n\n\u{2014} @operator (2026-12-24 10:20 UTC): Waiting for\nmore";
        assert_eq!(
            last_note(b),
            Some(("operator".into(), "Waiting for".into()))
        );
        let only = "\u{2014} @x@r (2026-12-23 10:20 UTC): Alone (yes).";
        assert_eq!(last_note(only), Some(("x@r".into(), "Alone (yes).".into())));
        assert_eq!(last_note("From.\n\n\u{2014} @ me, by hand"), None);
        assert_eq!(last_note("Nothing here"), None);
        assert!(names_operator("Waiting for the operator's word."));
        assert!(!names_operator("The operators are overloaded in C++."));
    }

    #[test]
    fn counts_a_day_by_when_it_was_closed() {
        let now = 100.0 * DAY;
        let mut a = item(json!({ "id": "a", "status": "done", "edited": now }));
        a.stamps.insert("status".into(), now - 1.5 * DAY);
        let b = item(json!({ "id": "b", "status": "done", "edited": now - 60.0 }));
        let old = item(json!({ "id": "c", "status": "done", "edited": 1.0 }));
        let d = per_day([&a, &b, &old].into_iter(), now);
        assert_eq!(d.len(), DAYS);
        assert_eq!((d[DAYS - 1], d[DAYS - 2]), (1, 1));
        assert_eq!(d.iter().sum::<u32>(), 2);
    }
}
