//! The work ledger (PROPOSALS-2026-12-G §G1): one list of a project's work
//! that every member and the operator read and change, on every node.
//!
//! Items live in their own table (`project_work`), synced like project
//! files: a digest rides the roster and a peer whose digest differs is
//! pulled. Two edits merge field by field by their stamps, as boards do.
//! A claim is the exception: two claims made apart keep the earlier one,
//! and the agent that lost is told.
//!
//! The model follows Beads (deps that gate readiness, claims, deferral,
//! ids short enough to say), kept small: only `blocks` and `parent` affect
//! readiness.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::node::NodeInner;
use crate::store::Board;

pub const STATUSES: &[&str] = &["open", "in_progress", "blocked", "deferred", "done"];
pub const KINDS: &[&str] = &["task", "bug", "question"];

/// The kind a request from another project carries until a member accepts
/// it (PROPOSALS-2026-12-I §I3). Never ready; nobody takes it.
pub const REQUEST: &str = "request";

/// Who asked, from where, and what became of it: `metadata.request` on a
/// request and on the item it became.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct RequestInfo {
    /// The sender: an agent's key on `node`, or `operator`.
    pub from: String,
    /// The node it was sent from; that node tells the sender.
    pub node: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_project_name: Option<String>,
    /// `open`, `accepted` or `declined`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl RequestInfo {
    /// The sender as people read it: `@ana@web@node-b` or `the operator`.
    pub fn sender(&self) -> String {
        if self.from == "operator" {
            "the operator".into()
        } else {
            format!("@{}@{}", self.from, self.node)
        }
    }
}

/// The fields an item merges one by one. The claim (`assignee`,
/// `claimed_on`, `claimed_at`) moves as one group under `assignee`.
pub(crate) const FIELDS: &[&str] = &[
    "title",
    "body",
    "kind",
    "priority",
    "status",
    "reason",
    "assignee",
    "blocks",
    "parent",
    "found_from",
    "defer_until",
    "labels",
    "metadata",
    "deleted",
];

/// The label of an item that is planned and not ready to work on. A label,
/// so that nodes with an earlier version keep it.
pub const OUTLINE: &str = "outline";

fn default_kind() -> String {
    "task".into()
}
fn default_status() -> String {
    "open".into()
}
fn default_priority() -> u8 {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkItem {
    pub id: String,
    pub project: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    /// 0 (most urgent) to 3.
    #[serde(default = "default_priority")]
    pub priority: u8,
    #[serde(default = "default_status")]
    pub status: String,
    /// Why it was closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// An agent's address or `operator`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    /// The node that granted the claim, and when (a claim, not an
    /// assignment, has `claimed_at`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<f64>,
    /// Items this one waits on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The item it came out of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defer_until: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub metadata: Value,
    pub by: String,
    pub at: f64,
    #[serde(default)]
    pub edited: f64,
    /// Who made the last change: person, console, and node
    /// (PROPOSALS-2026-12-I Part 2 §5.2). Part 2 T5 checks it on merge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_by: Option<crate::caller::By>,
    #[serde(default)]
    pub stamps: BTreeMap<String, f64>,
    #[serde(default)]
    pub deleted: bool,
}

impl WorkItem {
    /// The request it is or came from, if any.
    pub fn request(&self) -> Option<RequestInfo> {
        serde_json::from_value(self.metadata.get("request")?.clone()).ok()
    }

    /// A request that no one has answered: all that a role which only
    /// allows requests can add.
    pub fn is_open_request(&self) -> bool {
        self.kind == REQUEST
            && self.status == "open"
            && !self.deleted
            && self.request().is_some_and(|r| r.state == "open")
    }

    fn set_request(&mut self, r: &RequestInfo) {
        if !self.metadata.is_object() {
            self.metadata = json!({});
        }
        self.metadata["request"] = serde_json::to_value(r).unwrap_or_default();
    }

    /// Whether a part of it isn't done: then it's a heading over its parts,
    /// and not work itself.
    pub fn has_open_parts(&self, all: &[WorkItem]) -> bool {
        all.iter()
            .any(|c| c.parent.as_deref() == Some(&self.id) && !c.deleted && c.status != "done")
    }

    /// How many parts it has.
    pub fn parts(&self, all: &[WorkItem]) -> usize {
        all.iter()
            .filter(|c| c.parent.as_deref() == Some(&self.id) && !c.deleted)
            .count()
    }

    /// Planned, and without the detail to work from. Once it has parts,
    /// they hold the detail.
    pub fn is_outline(&self, all: &[WorkItem]) -> bool {
        self.labels.iter().any(|l| l == OUTLINE) && self.parts(all) == 0
    }

    /// Whether it can be worked on now, by `who` (None: by anyone).
    pub fn ready(&self, all: &[WorkItem], now: f64, who: Option<&str>) -> bool {
        if self.deleted || self.status != "open" || self.kind == REQUEST {
            return false;
        }
        if self.defer_until.is_some_and(|t| t > now) {
            return false;
        }
        if let Some(a) = &self.assignee {
            if who != Some(a.as_str()) {
                return false;
            }
        }
        if self.has_open_parts(all) || self.is_outline(all) {
            return false;
        }
        !self.blocks.iter().any(|b| {
            all.iter()
                .find(|x| &x.id == b)
                .is_some_and(|x| !x.deleted && x.status != "done")
        })
    }

    /// Whether it's assigned to `who`, an agent of `node`. An item that was
    /// given from another node names this one too (`name@repo@node`), and
    /// one that was given here doesn't.
    pub fn is_for(&self, who: &str, node: &str) -> bool {
        self.assignee
            .as_deref()
            .is_some_and(|a| a == who || crate::addr::strip_node(a, node) == who)
    }

    /// One line for an agent: `w-3f9a [open p1 task] Title (@x)`.
    pub fn line(&self) -> String {
        let who = self
            .assignee
            .as_deref()
            .map(|a| format!(" (@{a})"))
            .unwrap_or_default();
        format!(
            "{} [{} p{} {}] {}{who}",
            self.id, self.status, self.priority, self.kind, self.title
        )
    }
}

pub(crate) fn stamp(item: &Value, f: &str) -> f64 {
    item.get("stamps")
        .and_then(|s| s.get(f))
        .and_then(|t| t.as_f64())
        .or_else(|| item.get("edited").and_then(|t| t.as_f64()))
        .or_else(|| item.get("at").and_then(|t| t.as_f64()))
        .unwrap_or(0.0)
}

/// The fields a field name stands for in the JSON (the claim is a group).
pub(crate) fn parts(f: &str) -> &'static [&'static str] {
    match f {
        "assignee" => &["assignee", "claimed_on", "claimed_at"],
        "title" => &["title"],
        "body" => &["body"],
        "kind" => &["kind"],
        "priority" => &["priority"],
        "status" => &["status"],
        "reason" => &["reason"],
        "blocks" => &["blocks"],
        "parent" => &["parent"],
        "found_from" => &["found_from"],
        "defer_until" => &["defer_until"],
        "labels" => &["labels"],
        "metadata" => &["metadata"],
        "deleted" => &["deleted"],
        _ => &[],
    }
}

/// The field's group as JSON text, for the tie-break.
fn group(v: &Value, f: &str) -> String {
    Value::Array(
        parts(f)
            .iter()
            .map(|p| v.get(*p).cloned().unwrap_or(Value::Null))
            .collect(),
    )
    .to_string()
}

/// Merge an incoming copy of an item over the held one, field by field:
/// the later stamp wins, a tie goes to the larger value so every node
/// picks the same. Two claims (both with `claimed_at`, by different
/// agents) keep the earlier claim, whatever the stamps say.
pub fn merge(cur: &WorkItem, inc: &WorkItem) -> WorkItem {
    let c = serde_json::to_value(cur).unwrap_or_default();
    let i = serde_json::to_value(inc).unwrap_or_default();
    let mut out = c.clone();
    let mut stamps = BTreeMap::new();
    for &f in FIELDS {
        let (cs, is) = (stamp(&c, f), stamp(&i, f));
        let (cg, ig) = (group(&c, f), group(&i, f));
        let take_inc = if f == "assignee" && both_claims(cur, inc) {
            inc.claimed_at < cur.claimed_at
                || (inc.claimed_at == cur.claimed_at && inc.assignee > cur.assignee)
        } else {
            is > cs || (is == cs && ig > cg)
        };
        if take_inc {
            for p in parts(f) {
                match i.get(*p) {
                    Some(v) if !v.is_null() => out[*p] = v.clone(),
                    _ => {
                        if let Some(o) = out.as_object_mut() {
                            o.remove(*p);
                        }
                    }
                }
            }
        }
        stamps.insert(f.to_owned(), if take_inc { is } else { cs });
    }
    let edited = stamps.values().copied().fold(0.0_f64, f64::max);
    out["stamps"] = json!(stamps);
    out["edited"] = json!(edited);
    // The last change's author goes with the later version.
    if inc.edited > cur.edited {
        out["edited_by"] = json!(inc.edited_by);
    }
    serde_json::from_value(out).unwrap_or_else(|_| cur.clone())
}

fn both_claims(a: &WorkItem, b: &WorkItem) -> bool {
    a.claimed_at.is_some()
        && b.claimed_at.is_some()
        && a.assignee.is_some()
        && b.assignee.is_some()
        && a.assignee != b.assignee
}

/// A new id: `w-` and hex from a hash, lengthened until it is free.
pub fn new_id(taken: &dyn Fn(&str) -> bool, seed: &str) -> String {
    let h: String = Sha256::digest(seed.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    for n in 4..=h.len() {
        let id = format!("w-{}", &h[..n]);
        if !taken(&id) {
            return id;
        }
    }
    format!("w-{h}")
}

/// An item with every field stamped `t`.
pub(crate) fn stamped(mut item: WorkItem, t: f64) -> WorkItem {
    stamp_all(&mut item, t);
    item
}

fn stamp_all(item: &mut WorkItem, t: f64) {
    for f in FIELDS {
        item.stamps.insert((*f).to_owned(), t);
    }
    item.edited = t;
}

pub(crate) fn touch(item: &mut WorkItem, fields: &[&str], t: f64) {
    for f in fields {
        item.stamps.insert((*f).to_owned(), t);
    }
    item.edited = t;
}

// ------------------------------------------------------------------ reads

pub fn items(inner: &Arc<NodeInner>, project: &str) -> Vec<WorkItem> {
    inner
        .store
        .work_items(Some(project))
        .unwrap_or_default()
        .into_iter()
        .filter(|w| !w.deleted)
        .collect()
}

/// Find an item by id in a project (a bare hex works too).
pub fn find(inner: &Arc<NodeInner>, project: &str, id: &str) -> Result<WorkItem> {
    // The id as given (an imported Beads id keeps its own prefix), else
    // with `w-` added to bare hex.
    let id = id.trim();
    let all = items(inner, project);
    if let Some(w) = all.iter().find(|w| w.id == id) {
        return Ok(w.clone());
    }
    let want = format!("w-{id}");
    // The id it had before the project joined an organization: people and
    // agents still say it, and old text has it.
    let had = |w: &WorkItem| crate::join::was_id(w).is_some_and(|i| i == id || i == want);
    if let Some(w) = all.iter().find(|w| had(w)) {
        return Ok(w.clone());
    }
    all.into_iter()
        .find(|w| w.id == want)
        .ok_or_else(|| anyhow!("no item {id} in this project"))
}

/// Ready items, best first: priority, then oldest.
pub fn ready(inner: &Arc<NodeInner>, project: &str, who: Option<&str>) -> Vec<WorkItem> {
    let all = items(inner, project);
    let now = crate::store::now_epoch();
    let node = inner.node_name();
    let mut r: Vec<WorkItem> = all
        .iter()
        .filter(|w| {
            // Its own spelling of `who`, which may name the node.
            let own = who.filter(|x| w.is_for(x, &node));
            w.ready(&all, now, own.and(w.assignee.as_deref()).or(who))
        })
        .cloned()
        .collect();
    r.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.at.total_cmp(&b.at)));
    r
}

/// What an item is part of, the outermost first. A parent that isn't known
/// here ends it, and so does a loop that two nodes made at once.
pub fn above<'a>(id: &str, all: &'a [WorkItem]) -> Vec<&'a WorkItem> {
    let get = |id: &str| all.iter().find(|w| w.id == id);
    let mut out: Vec<&WorkItem> = Vec::new();
    let mut at = get(id);
    while let Some(up) = at.and_then(|w| w.parent.as_deref()).and_then(get) {
        if up.id == id || out.iter().any(|w| w.id == up.id) {
            break;
        }
        out.push(up);
        at = Some(up);
    }
    out.reverse();
    out
}

/// How an item stands to the others: what it's part of, its parts, what it
/// waits on, what it holds up, what it came out of, and what came of it.
pub fn links(w: &WorkItem, all: &[WorkItem]) -> Value {
    let row = |x: &WorkItem| json!({ "id": x.id, "title": x.title, "status": x.status, "assignee": x.assignee });
    let those = |f: &dyn Fn(&WorkItem) -> bool| -> Vec<Value> {
        let mut l: Vec<&WorkItem> = all.iter().filter(|x| f(x)).collect();
        l.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.at.total_cmp(&b.at)));
        l.into_iter().map(row).collect()
    };
    json!({
        "part_of": above(&w.id, all).into_iter().map(row).collect::<Vec<_>>(),
        "parts": those(&|x| x.parent.as_deref() == Some(&w.id)),
        "waits_on": those(&|x| w.blocks.contains(&x.id)),
        "holds_up": those(&|x| x.blocks.contains(&w.id)),
        "came_from": those(&|x| w.found_from.as_deref() == Some(&x.id)),
        "led_to": those(&|x| x.found_from.as_deref() == Some(&w.id)),
    })
}

/// The next item `who` should take: assigned to it first, then (unless
/// `assigned_only`) unassigned ready items.
pub fn next_for(
    inner: &Arc<NodeInner>,
    project: &str,
    who: &str,
    assigned_only: bool,
) -> Option<WorkItem> {
    let r = ready(inner, project, Some(who));
    r.iter()
        .find(|w| w.is_for(who, &inner.node_name()))
        .or_else(|| {
            (!assigned_only)
                .then(|| r.iter().find(|w| w.assignee.is_none()))
                .flatten()
        })
        .cloned()
}

// ----------------------------------------------------------------- writes

pub(crate) fn save(inner: &Arc<NodeInner>, item: &WorkItem) -> Result<()> {
    if let Some(b) = crate::boards::find(inner, &item.project) {
        crate::join::writable(&b)?;
    }
    let mut stamped = item.clone();
    stamped.edited_by = Some(match crate::boards::project_mesh(inner, &item.project) {
        Some(mesh) => crate::caller::by_in(inner, &mesh),
        None => crate::caller::by(inner),
    });
    inner.store.put_work(&stamped)?;
    // Something may have become ready for an idle member (§G4).
    if item.status != "in_progress" {
        crate::take::poke_project(inner, &item.project);
    }
    let _ = inner.store.record_event(
        &format!("project:{}", item.project),
        "work_changed",
        json!({ "id": item.id, "title": item.title, "status": item.status, "assignee": item.assignee }),
    );
    crate::federation::broadcast_roster(inner);
    Ok(())
}

/// Give an agent's unfinished items to another address (it moved), or to
/// nobody (it was forgotten). Returns the items changed.
pub(crate) fn reassign(
    inner: &Arc<NodeInner>,
    is_it: &dyn Fn(&str) -> bool,
    to: Option<&str>,
) -> Result<Vec<WorkItem>> {
    let mut out = Vec::new();
    for mut item in assigned(inner, is_it)? {
        let t = inner.store.hlc_now();
        item.assignee = to.map(str::to_owned);
        let mut changed = vec!["assignee"];
        if to.is_none() {
            item.claimed_on = None;
            item.claimed_at = None;
            if item.status == "in_progress" {
                item.status = "open".into();
                changed.push("status");
            }
        }
        touch(&mut item, &changed, t);
        save(inner, &item)?;
        out.push(item);
    }
    Ok(out)
}

/// The unfinished items assigned to an agent, in every project here. Not
/// in one that joined an organization: its copy there has them.
pub(crate) fn assigned(
    inner: &Arc<NodeInner>,
    is_it: &dyn Fn(&str) -> bool,
) -> Result<Vec<WorkItem>> {
    let away = crate::join::away(inner);
    Ok(inner
        .store
        .work_items(None)?
        .into_iter()
        .filter(|w| !w.deleted && w.status != "done" && !away.contains(&w.project))
        .filter(|w| w.assignee.as_deref().is_some_and(is_it))
        .collect())
}

/// Whether `to` is who writes, `by`: the caller, when that's a person.
fn is_writer(inner: &NodeInner, b: &Board, by: &str, to: &str) -> bool {
    if by != "operator" {
        return to == by;
    }
    let mesh = crate::boards::mesh_of(inner, b);
    let you = crate::attention::Viewer::current_in(inner, &mesh);
    to == by || you.assignees().iter().any(|y| y == to)
}

/// Tell a local agent about an item, as an ambient notice.
pub(crate) fn tell(inner: &Arc<NodeInner>, agent: &str, body: String, project: &str) {
    // A person: a notice for them; the item is in their Needs you (§5.6).
    if agent.starts_with("person:") {
        // In their words: names, not `@person:<id>` or `@operator`.
        let mut text = body.replacen(
            "@operator",
            &crate::attention::sender_display(inner, "operator"),
            1,
        );
        if let Some(name) = crate::attention::name_on(inner, project, agent) {
            text = text.replace(&format!("@{agent}"), &name);
        }
        // This node's person reads their notices by their id in its first
        // mesh, which is another one than in the project's.
        let mesh = crate::boards::project_mesh(inner, project);
        let theirs = mesh.and_then(|m| crate::holders::me(inner, &m).person);
        let me = if theirs.as_deref() == agent.strip_prefix("person:") {
            let p = inner.mesh().and_then(|m| m.my_person());
            p.map(|p| format!("person:{}", p.id))
        } else {
            Some(agent.to_owned())
        };
        crate::notify::raise_for(
            inner,
            me.as_deref(),
            "work",
            "work",
            "Work for you",
            Some(&text),
            Some(&format!("/project/{project}?view=work")),
        );
        return;
    }
    let local = inner.store.agents().unwrap_or_default();
    if !local.iter().any(|a| a.name == agent) {
        return;
    }
    let display = format!("@{}", crate::addr::bare(agent));
    if inner
        .store
        .insert_message(
            "operator",
            agent,
            &display,
            "ambient",
            &body,
            Some(&format!("project:{project}")),
            None,
            None,
        )
        .is_ok()
    {
        inner.tick_delivery(agent);
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct NewItem {
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub priority: Option<u8>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub blocks: Option<Vec<String>>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub found_from: Option<String>,
    #[serde(default)]
    pub labels: Option<Vec<String>>,
    #[serde(default)]
    pub defer_until: Option<f64>,
}

fn check_kind(k: &str) -> Result<()> {
    if !KINDS.contains(&k) {
        bail!("kind must be one of {}, not {k:?}", KINDS.join(", "));
    }
    Ok(())
}

fn check_status(s: &str) -> Result<()> {
    if !STATUSES.contains(&s) {
        bail!("status must be one of {}, not {s:?}", STATUSES.join(", "));
    }
    Ok(())
}

pub fn add(inner: &Arc<NodeInner>, b: &Board, by: &str, n: NewItem) -> Result<WorkItem> {
    add_with(inner, b, by, n, |_| {})
}

fn add_with(
    inner: &Arc<NodeInner>,
    b: &Board,
    by: &str,
    n: NewItem,
    shape: impl FnOnce(&mut WorkItem),
) -> Result<WorkItem> {
    let title = n.title.trim();
    if title.is_empty() {
        bail!("an item needs a title");
    }
    let kind = n.kind.unwrap_or_else(default_kind);
    check_kind(&kind)?;
    let at = inner.store.hlc_now();
    let node = inner.node_name();
    let existing = inner.store.work_items(None).unwrap_or_default();
    let id = new_id(
        &|id| existing.iter().any(|w| w.id == id),
        &format!("{}\n{node}\n{at}\n{title}", b.id),
    );
    let mut item = WorkItem {
        id,
        project: b.id.clone(),
        title: title.to_owned(),
        body: n.body.unwrap_or_default(),
        kind,
        priority: n.priority.unwrap_or(2).min(3),
        status: "open".into(),
        reason: None,
        assignee: match n.assignee.filter(|a| !a.trim().is_empty()) {
            Some(a) => Some(crate::attention::assignee(inner, b, &a).map_err(|e| anyhow!(e))?),
            None => None,
        },
        claimed_on: None,
        claimed_at: None,
        blocks: n.blocks.unwrap_or_default(),
        parent: n.parent,
        found_from: n.found_from,
        defer_until: n.defer_until,
        labels: n.labels.unwrap_or_default(),
        metadata: Value::Null,
        by: by.to_owned(),
        at,
        edited: at,
        edited_by: None,
        stamps: BTreeMap::new(),
        deleted: false,
    };
    shape(&mut item);
    stamp_all(&mut item, at);
    save(inner, &item)?;
    news(inner, None, &item);
    if let Some(a) = item
        .assignee
        .as_deref()
        .filter(|a| !is_writer(inner, b, by, a))
    {
        tell(
            inner,
            a,
            format!(
                "[work] @{by} added {} to \u{201c}{}\u{201d} and assigned it to you.",
                item.line(),
                b.name
            ),
            &b.id,
        );
    }
    Ok(item)
}

/// A change to an item: any field present is set.
#[derive(Debug, Default, Deserialize)]
pub struct Patch {
    pub title: Option<String>,
    pub body: Option<String>,
    /// Appended to the body, with who and when.
    pub note: Option<String>,
    pub kind: Option<String>,
    pub priority: Option<u8>,
    pub status: Option<String>,
    pub reason: Option<String>,
    /// `""` clears it.
    pub assignee: Option<String>,
    pub blocks: Option<Vec<String>>,
    /// `""` clears it.
    pub parent: Option<String>,
    pub labels: Option<Vec<String>>,
    /// 0 clears it.
    pub defer_until: Option<f64>,
    pub deleted: Option<bool>,
}

pub fn update(inner: &Arc<NodeInner>, b: &Board, by: &str, id: &str, p: Patch) -> Result<WorkItem> {
    let mut item = find(inner, &b.id, id)?;
    if item.kind == REQUEST && (p.kind.is_some() || p.status.is_some() || p.assignee.is_some()) {
        bail!(
            "{} is a request from another project: accept it (work_accept) or decline it (work_decline) first",
            item.id
        );
    }
    if p.status.as_deref() == Some("done")
        && item.status != "done"
        && crate::standards::about(&item).is_some()
    {
        bail!(
            "{} closes with an answer about the new version: taken, later, or differs. An agent answers with standards_review, and you answer on the item",
            item.id
        );
    }
    let mut before = item.clone();
    let t = inner.store.hlc_now();
    let mut changed: Vec<&str> = Vec::new();
    if let Some(v) = p
        .title
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
    {
        item.title = v;
        changed.push("title");
    }
    if let Some(v) = p.body {
        item.body = v;
        changed.push("body");
    }
    if let Some(v) = p
        .note
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
    {
        let when = crate::store::now_epoch();
        let sep = if item.body.trim().is_empty() {
            ""
        } else {
            "\n\n"
        };
        item.body = format!(
            "{}{sep}— @{by} ({}): {v}",
            item.body.trim_end(),
            stamp_text(when)
        );
        changed.push("body");
    }
    if let Some(v) = p.kind {
        check_kind(&v)?;
        item.kind = v;
        changed.push("kind");
    }
    if let Some(v) = p.priority {
        item.priority = v.min(3);
        changed.push("priority");
    }
    if let Some(v) = p.status {
        check_status(&v)?;
        if v != "done" {
            item.reason = None;
            changed.push("reason");
        }
        item.status = v;
        changed.push("status");
    }
    if let Some(v) = p.reason {
        item.reason = Some(v).filter(|r| !r.trim().is_empty());
        changed.push("reason");
    }
    if let Some(v) = p.assignee {
        let v = v.trim().trim_start_matches('@').to_owned();
        let v = if v.is_empty() {
            v
        } else {
            crate::attention::assignee(inner, b, &v).map_err(|e| anyhow!(e))?
        };
        item.assignee = (!v.is_empty()).then_some(v);
        item.claimed_on = None;
        item.claimed_at = None;
        changed.push("assignee");
    }
    if let Some(v) = p.blocks {
        item.blocks = v
            .into_iter()
            .map(|x| x.trim().to_owned())
            .filter(|x| !x.is_empty() && *x != item.id)
            .collect();
        changed.push("blocks");
    }
    if let Some(v) = p.parent {
        let v = Some(v.trim().to_owned()).filter(|x| !x.is_empty());
        if let Some(up) = v.as_deref().filter(|_| v != item.parent) {
            let all = items(inner, &b.id);
            if !all.iter().any(|w| w.id == up) {
                bail!("no item {up} in \u{201c}{}\u{201d}", b.name);
            }
            if up == item.id || above(up, &all).iter().any(|w| w.id == item.id) {
                bail!(
                    "{} can't be part of {up}, which is {} or a part of it",
                    item.id,
                    item.id
                );
            }
        }
        item.parent = v;
        changed.push("parent");
    }
    if let Some(v) = p.labels {
        item.labels = v;
        changed.push("labels");
    }
    if let Some(v) = p.defer_until {
        item.defer_until = (v > 0.0).then_some(v);
        changed.push("defer_until");
    }
    if let Some(v) = p.deleted {
        item.deleted = v;
        changed.push("deleted");
    }
    if changed.is_empty() {
        bail!("nothing to change");
    }
    // Who `operator` meant goes by the last change, which is now this one.
    if !changed.contains(&"assignee") {
        let named = crate::attention::meant(inner, &crate::boards::mesh_of(inner, b), &before);
        if named != item.assignee {
            before.assignee = named.clone();
            item.assignee = named;
            changed.push("assignee");
        }
    }
    touch(&mut item, &changed, t);
    save(inner, &item)?;
    news(inner, Some(&before), &item);
    if item.assignee != before.assignee {
        if let Some(a) = item
            .assignee
            .as_deref()
            .filter(|a| !is_writer(inner, b, by, a))
        {
            tell(
                inner,
                a,
                format!(
                    "[work] @{by} assigned {} in \u{201c}{}\u{201d} to you.",
                    item.line(),
                    b.name
                ),
                &b.id,
            );
        }
    }
    Ok(item)
}

/// Claim an item (or `next`, the best ready one): in progress, on `who`.
pub fn claim(inner: &Arc<NodeInner>, b: &Board, who: &str, id: &str) -> Result<WorkItem> {
    let mut item = if id.trim() == "next" {
        next_for(inner, &b.id, who, crate::take::assigned_only(b))
            .ok_or_else(|| anyhow!("nothing is ready for you in \u{201c}{}\u{201d}", b.name))?
    } else {
        find(inner, &b.id, id)?
    };
    if item.status == "done" {
        bail!("{} is done", item.id);
    }
    if item.kind == REQUEST {
        bail!(
            "{} is a request from another project; a member accepts it (work_accept) before anyone takes it",
            item.id
        );
    }
    if item.status == "in_progress" {
        if let Some(a) = item.assignee.as_deref() {
            if !item.is_for(who, &inner.node_name()) {
                bail!("{} is already in progress with @{a}", item.id);
            }
        }
    }
    let t = inner.store.hlc_now();
    item.assignee = Some(who.to_owned());
    item.claimed_on = Some(inner.node_name());
    item.claimed_at = Some(t);
    item.status = "in_progress".into();
    touch(&mut item, &["assignee", "status"], t);
    save(inner, &item)?;
    Ok(item)
}

pub fn close(
    inner: &Arc<NodeInner>,
    b: &Board,
    by: &str,
    id: &str,
    reason: &str,
) -> Result<WorkItem> {
    update(
        inner,
        b,
        by,
        id,
        Patch {
            status: Some("done".into()),
            reason: Some(reason.to_owned()),
            ..Default::default()
        },
    )
}

// --------------------------------------------------------------- requests

/// Ask another project for work (PROPOSALS-2026-12-I §I3). It lands in
/// `to`'s ledger as a request: never ready until a member of `to`, or the
/// operator, accepts it.
pub fn request(
    inner: &Arc<NodeInner>,
    to: &Board,
    from: &str,
    from_project: Option<&Board>,
    title: &str,
    body: &str,
) -> Result<WorkItem> {
    if !crate::projects::work_on(to) {
        bail!(
            "\u{201c}{}\u{201d} doesn't use work items, so it takes no requests",
            to.name
        );
    }
    if crate::projects::status(to) == "archived" {
        bail!("\u{201c}{}\u{201d} is archived", to.name);
    }
    // A contributor asks the project they're on (w-6204).
    let c = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
    if from_project.is_some_and(|f| f.id == to.id)
        && crate::authz::allowed_about(
            inner,
            crate::authz::ctl_need(crate::authz::Cap::WorkWrite),
            &c,
            &crate::authz::About::project(&to.id),
        )
        .is_ok()
    {
        bail!("that is your own project: add the item with work_add");
    }
    let info = RequestInfo {
        from: from.to_owned(),
        node: inner.node_name(),
        from_project: from_project.map(|b| b.id.clone()),
        from_project_name: from_project.map(|b| b.name.clone()),
        state: "open".into(),
        decided_by: None,
        reason: None,
    };
    add_with(
        inner,
        to,
        from,
        NewItem {
            title: title.to_owned(),
            body: Some(body.to_owned()),
            ..Default::default()
        },
        |w| {
            w.kind = REQUEST.into();
            w.set_request(&info);
        },
    )
}

/// A request on behalf of a sender on another node: a message to an agent
/// from someone not on its project arrives as one (Part 2 §5.5). `node`
/// is the sender's node, which tells them what became of it.
pub fn request_from(
    inner: &Arc<NodeInner>,
    to: &Board,
    from: &str,
    node: &str,
    title: &str,
    body: &str,
) -> Result<WorkItem> {
    if !crate::projects::work_on(to) {
        bail!(
            "\u{201c}{}\u{201d} doesn't use work items, so it takes no requests",
            to.name
        );
    }
    let info = RequestInfo {
        from: from.to_owned(),
        node: node.to_owned(),
        from_project: None,
        from_project_name: None,
        state: "open".into(),
        decided_by: None,
        reason: None,
    };
    add_with(
        inner,
        to,
        from,
        NewItem {
            title: title.to_owned(),
            body: Some(body.to_owned()),
            ..Default::default()
        },
        |w| {
            w.kind = REQUEST.into();
            w.set_request(&info);
        },
    )
}

/// Accept a request: it becomes an ordinary task (or `kind`), ready for
/// the team.
pub fn accept(
    inner: &Arc<NodeInner>,
    b: &Board,
    by: &str,
    id: &str,
    kind: Option<String>,
    priority: Option<u8>,
    assignee: Option<String>,
) -> Result<WorkItem> {
    let mut item = find(inner, &b.id, id)?;
    let mut r = item
        .request()
        .filter(|_| item.kind == REQUEST)
        .ok_or_else(|| anyhow!("{} isn't an open request", item.id))?;
    let kind = kind.unwrap_or_else(default_kind);
    check_kind(&kind)?;
    let before = item.clone();
    let t = inner.store.hlc_now();
    r.state = "accepted".into();
    r.decided_by = Some(by.to_owned());
    item.kind = kind;
    item.set_request(&r);
    let mut changed = vec!["kind", "metadata"];
    if let Some(p) = priority {
        item.priority = p.min(3);
        changed.push("priority");
    }
    if let Some(a) = assignee
        .map(|a| a.trim().trim_start_matches('@').to_owned())
        .filter(|a| !a.is_empty())
    {
        item.assignee = Some(crate::attention::assignee(inner, b, &a).map_err(|e| anyhow!(e))?);
        changed.push("assignee");
    }
    touch(&mut item, &changed, t);
    save(inner, &item)?;
    news(inner, Some(&before), &item);
    Ok(item)
}

/// Decline a request, with a reason the sender reads.
pub fn decline(
    inner: &Arc<NodeInner>,
    b: &Board,
    by: &str,
    id: &str,
    reason: &str,
) -> Result<WorkItem> {
    let reason = reason.trim();
    if reason.is_empty() {
        bail!("say why, so the sender knows");
    }
    let mut item = find(inner, &b.id, id)?;
    let mut r = item
        .request()
        .filter(|_| item.kind == REQUEST)
        .ok_or_else(|| anyhow!("{} isn't an open request", item.id))?;
    let before = item.clone();
    let t = inner.store.hlc_now();
    r.state = "declined".into();
    r.decided_by = Some(by.to_owned());
    r.reason = Some(reason.to_owned());
    item.set_request(&r);
    item.status = "done".into();
    item.reason = Some(format!("declined: {reason}"));
    touch(&mut item, &["metadata", "status", "reason"], t);
    save(inner, &item)?;
    news(inner, Some(&before), &item);
    Ok(item)
}

/// Requests `from` sent (from this node), newest first, any project.
pub fn sent_by(inner: &Arc<NodeInner>, from: &str) -> Vec<WorkItem> {
    let me = inner.node_name();
    let mut v: Vec<WorkItem> = inner
        .store
        .work_items(None)
        .unwrap_or_default()
        .into_iter()
        .filter(|w| !w.deleted)
        .filter(|w| w.request().is_some_and(|r| r.from == from && r.node == me))
        .collect();
    v.sort_by(|a, b| b.at.total_cmp(&a.at));
    v
}

/// Requests that `project` sent to others, newest first, as far as this
/// node holds them.
pub fn sent_from(inner: &Arc<NodeInner>, project: &str) -> Vec<WorkItem> {
    let mut v: Vec<WorkItem> = inner
        .store
        .work_items(None)
        .unwrap_or_default()
        .into_iter()
        .filter(|w| !w.deleted && w.project != project)
        .filter(|w| {
            w.request()
                .is_some_and(|r| r.from_project.as_deref() == Some(project))
        })
        .collect();
    v.sort_by(|a, b| b.at.total_cmp(&a.at));
    v
}

/// Where a request stands, in words: "waiting", "accepted, in progress
/// with @x", "declined: …", "done: …".
pub fn request_state(w: &WorkItem) -> String {
    let Some(r) = w.request() else {
        return w.status.clone();
    };
    match r.state.as_str() {
        "declined" => format!("declined: {}", r.reason.unwrap_or_default()),
        "accepted" if w.status == "done" => {
            format!("done: {}", w.reason.clone().unwrap_or_default())
        }
        "accepted" => match (&w.status[..], &w.assignee) {
            ("in_progress", Some(a)) => format!("accepted, in progress with @{a}"),
            (s, _) => format!("accepted, {}", s.replace('_', " ")),
        },
        _ => "waiting for the project to answer".into(),
    }
}

/// Tell the people a request concerns what happened to it: a new request
/// reaches the target's members on this node (and the operator, from the
/// node it was sent on); the sender hears, from its own node, when it is
/// accepted or declined and when an accepted one is closed. Every node
/// runs this on every change; each says only its own part, so nobody is
/// told twice.
fn news(inner: &Arc<NodeInner>, before: Option<&WorkItem>, after: &WorkItem) {
    let Some(r) = after.request() else {
        return;
    };
    let was = before.and_then(|b| b.request());
    let me = inner.node_name();
    let Some(b) = crate::boards::find(inner, &after.project) else {
        return;
    };
    let from_where = r
        .from_project_name
        .as_deref()
        .map(|n| format!(" on \u{201c}{n}\u{201d}"))
        .unwrap_or_default();
    // New to this node. A node syncing the ledger for the first time
    // doesn't announce old requests.
    let fresh = crate::store::now_epoch() - after.at < 86_400.0;
    if before.is_none() && r.state == "open" && !after.deleted && fresh {
        // The line reaches members from the node, not from the asker, so
        // it names who to answer.
        let ask = if r.from == "operator" {
            String::new()
        } else {
            format!(
                " To ask {} about it, message that address with bus_send.",
                r.sender()
            )
        };
        let text = format!(
            "[work] {}{from_where} asks \u{201c}{}\u{201d}: {}. It isn't ready until a member accepts it (work_accept) or declines it with a reason (work_decline).{ask}",
            r.sender(),
            b.name,
            after.line()
        );
        for m in crate::topology::board_panes(inner, &b) {
            if m != r.from {
                tell(inner, &m, text.clone(), &b.id);
            }
        }
        if r.node == me {
            crate::notify::raise(
                inner,
                "work",
                "work_request",
                &format!("Request to \u{201c}{}\u{201d}: {}", b.name, after.title),
                Some(&format!(
                    "From {}{from_where}. A member, or you, accepts or declines it.",
                    r.sender()
                )),
                Some(&format!("/project/{}?view=work&item={}", b.id, after.id)),
            );
        }
        return;
    }
    // The sender's part, said by the node it sent from.
    if r.node != me {
        return;
    }
    let decided = was.as_ref().is_some_and(|w| w.state == "open") && r.state != "open";
    let closed = r.state == "accepted"
        && after.status == "done"
        && before.is_some_and(|b| b.status != "done");
    let what = if decided && r.state == "accepted" {
        format!(
            "{} accepted your request {} in \u{201c}{}\u{201d}. You'll hear again when it's closed.",
            match r.decided_by.as_deref() {
                Some("operator") => "The operator".to_owned(),
                Some(d) => format!("@{}", crate::addr::bare(d)),
                None => "A member".into(),
            },
            after.line(),
            b.name
        )
    } else if decided && r.state == "declined" {
        format!(
            "\u{201c}{}\u{201d} declined your request {}: {}",
            b.name,
            after.id,
            r.reason.as_deref().unwrap_or("no reason given")
        )
    } else if closed {
        format!(
            "Your request {} in \u{201c}{}\u{201d} is done: {}",
            after.line(),
            b.name,
            after.reason.as_deref().unwrap_or("closed")
        )
    } else {
        return;
    };
    if r.from == "operator" {
        crate::notify::raise(
            inner,
            "work",
            "work_request",
            &what,
            None,
            Some(&format!("/project/{}?view=work&item={}", b.id, after.id)),
        );
    } else {
        let home = r.from_project.clone().unwrap_or_else(|| b.id.clone());
        tell(inner, &r.from, format!("[work] {what}"), &home);
    }
}

fn stamp_text(t: f64) -> String {
    let secs = t as i64;
    let days = secs.div_euclid(86_400);
    let (y, m, d) = civil(days);
    let rem = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        (rem % 3600) / 60
    )
}

/// A civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

// ------------------------------------------------------------------- sync

/// A peer's copy of an item: merged over ours. True when ours changed. A
/// local agent whose claim lost to an earlier one is told.
pub fn merge_incoming(inner: &Arc<NodeInner>, inc: &WorkItem) -> bool {
    inner.store.hlc_observe(inc.edited.max(inc.at));
    let cur = inner.store.work_item(&inc.id).ok().flatten();
    let merged = match &cur {
        None => inc.clone(),
        Some(c) => merge(c, inc),
    };
    if cur.as_ref() == Some(&merged) {
        return false;
    }
    if inner.store.put_work(&merged).is_err() {
        return false;
    }
    news(inner, cur.as_ref(), &merged);
    if let Some(c) = &cur {
        if c.claimed_at.is_some() && c.assignee != merged.assignee {
            if let Some(lost) = c.assignee.as_deref() {
                let to = merged.assignee.as_deref().unwrap_or("nobody");
                tell(
                    inner,
                    lost,
                    format!(
                        "[work] {} went to @{to}, who claimed it first. It is not yours; take another with work_claim next.",
                        merged.line()
                    ),
                    &merged.project,
                );
            }
        }
        // Assigned to one of ours from elsewhere.
        if merged.assignee != c.assignee && merged.claimed_at.is_none() {
            if let Some(a) = merged.assignee.as_deref() {
                tell(
                    inner,
                    a,
                    format!("[work] {} is assigned to you.", merged.line()),
                    &merged.project,
                );
            }
        }
    }
    true
}

// ---------------------------------------------------------- Beads interop

/// Items from Beads JSONL (`.beads/issues.jsonl`): one issue per line.
/// Ids are kept as Beads gave them, so its `blocks` links still resolve.
/// Returns how many were added and updated.
pub fn import_beads(
    inner: &Arc<NodeInner>,
    b: &Board,
    by: &str,
    jsonl: &str,
) -> Result<(usize, usize)> {
    crate::join::writable(b)?;
    let mut added = 0;
    let mut updated = 0;
    for (n, line) in jsonl.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: Value =
            serde_json::from_str(line).map_err(|e| anyhow!("line {}: not JSON ({e})", n + 1))?;
        let mut item = from_beads(&v, b, by, inner.store.hlc_now())
            .ok_or_else(|| anyhow!("line {}: no id or title", n + 1))?;
        item.edited_by = Some(crate::caller::by_in(
            inner,
            &crate::boards::mesh_of(inner, b),
        ));
        match inner.store.work_item(&item.id)? {
            Some(cur) if cur.project != b.id => {
                bail!("{} already belongs to another project", item.id)
            }
            Some(cur) => {
                let m = merge(&cur, &item);
                if m != cur {
                    inner.store.put_work(&m)?;
                    updated += 1;
                }
            }
            None => {
                inner.store.put_work(&item)?;
                added += 1;
            }
        }
    }
    if added + updated > 0 {
        let _ = inner.store.record_event(
            &format!("project:{}", b.id),
            "work_imported",
            json!({ "added": added, "updated": updated }),
        );
        crate::federation::broadcast_roster(inner);
    }
    Ok((added, updated))
}

fn from_beads(v: &Value, b: &Board, by: &str, t: f64) -> Option<WorkItem> {
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_owned);
    let id = s("id")?;
    let title = s("title")?;
    let status = match s("status").as_deref() {
        Some("closed") => "done",
        Some("in_progress") => "in_progress",
        Some("blocked") => "blocked",
        Some("deferred") => "deferred",
        _ => "open",
    }
    .to_owned();
    let kind = match s("issue_type").as_deref() {
        Some("bug") => "bug",
        _ => "task",
    }
    .to_owned();
    let mut blocks = Vec::new();
    let mut parent = None;
    let mut found_from = None;
    for d in v
        .get("dependencies")
        .and_then(|d| d.as_array())
        .into_iter()
        .flatten()
    {
        let on = d
            .get("depends_on_id")
            .and_then(|x| x.as_str())
            .map(str::to_owned);
        match (d.get("type").and_then(|x| x.as_str()), on) {
            (Some("blocks"), Some(o)) => blocks.push(o),
            (Some("parent-child"), Some(o)) => parent = Some(o),
            (Some("discovered-from"), Some(o)) => found_from = Some(o),
            _ => {}
        }
    }
    let at = s("created_at").as_deref().and_then(epoch_of).unwrap_or(t);
    let mut body = s("description").unwrap_or_default();
    for (k, head) in [
        ("design", "Design"),
        ("acceptance_criteria", "Acceptance"),
        ("notes", "Notes"),
    ] {
        if let Some(x) = s(k).filter(|x| !x.trim().is_empty()) {
            body.push_str(&format!("\n\n## {head}\n\n{x}"));
        }
    }
    let mut item = WorkItem {
        id,
        project: b.id.clone(),
        title,
        body: body.trim().to_owned(),
        kind,
        priority: v
            .get("priority")
            .and_then(|p| p.as_u64())
            .map(|p| p.min(3) as u8)
            .unwrap_or(2),
        status,
        reason: s("close_reason"),
        assignee: s("assignee").filter(|a| !a.is_empty()),
        claimed_on: None,
        claimed_at: None,
        blocks,
        parent,
        found_from,
        defer_until: s("defer_until").as_deref().and_then(epoch_of),
        labels: v
            .get("labels")
            .and_then(|l| l.as_array())
            .map(|l| {
                l.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        metadata: json!({ "beads": true }),
        by: by.to_owned(),
        at,
        edited: t,
        edited_by: None,
        stamps: BTreeMap::new(),
        deleted: false,
    };
    stamp_all(&mut item, t);
    Some(item)
}

/// The project's items as Beads JSONL.
pub fn export_beads(inner: &Arc<NodeInner>, project: &str) -> String {
    let mut out = String::new();
    for w in items(inner, project) {
        let mut deps: Vec<Value> = w
            .blocks
            .iter()
            .map(|o| json!({ "issue_id": w.id, "depends_on_id": o, "type": "blocks" }))
            .collect();
        if let Some(p) = &w.parent {
            deps.push(json!({ "issue_id": w.id, "depends_on_id": p, "type": "parent-child" }));
        }
        if let Some(f) = &w.found_from {
            deps.push(json!({ "issue_id": w.id, "depends_on_id": f, "type": "discovered-from" }));
        }
        let status = match w.status.as_str() {
            "done" => "closed",
            s => s,
        };
        let mut v = json!({
            "id": w.id,
            "title": w.title,
            "description": w.body,
            "status": status,
            "priority": w.priority,
            "issue_type": if w.kind == "bug" { "bug" } else { "task" },
            "created_at": rfc3339(w.at),
            "updated_at": rfc3339(w.edited.max(w.at)),
        });
        if let Some(a) = &w.assignee {
            v["assignee"] = json!(a);
        }
        if let Some(r) = &w.reason {
            v["close_reason"] = json!(r);
        }
        if !w.labels.is_empty() {
            v["labels"] = json!(w.labels);
        }
        if !deps.is_empty() {
            v["dependencies"] = json!(deps);
        }
        out.push_str(&v.to_string());
        out.push('\n');
    }
    out
}

fn rfc3339(t: f64) -> String {
    let secs = t as i64;
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// RFC 3339 as epoch seconds (fractions and offsets allowed).
fn epoch_of(t: &str) -> Option<f64> {
    let n = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, s) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let mut rest = t.get(19..).unwrap_or("");
    if let Some(r) = rest.strip_prefix('.') {
        let digits = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
        rest = &r[digits..];
    }
    let offset = match rest {
        "Z" | "z" | "" => 0,
        o if o.len() == 6 => {
            let sign = if o.starts_with('-') { -1 } else { 1 };
            sign * (o.get(1..3)?.parse::<i64>().ok()? * 3600
                + o.get(4..6)?.parse::<i64>().ok()? * 60)
        }
        _ => return None,
    };
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + h * 3600 + mi * 60 + s - offset) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, t: f64) -> WorkItem {
        let mut w = WorkItem {
            id: id.into(),
            project: "p".into(),
            title: "T".into(),
            body: String::new(),
            kind: "task".into(),
            priority: 2,
            status: "open".into(),
            reason: None,
            assignee: None,
            claimed_on: None,
            claimed_at: None,
            blocks: vec![],
            parent: None,
            found_from: None,
            defer_until: None,
            labels: vec![],
            metadata: Value::Null,
            by: "operator".into(),
            at: t,
            edited: t,
            edited_by: None,
            stamps: BTreeMap::new(),
            deleted: false,
        };
        stamp_all(&mut w, t);
        w
    }

    #[test]
    fn a_request_is_never_ready_until_accepted() {
        let mut w = item("w-1", 1.0);
        w.kind = REQUEST.into();
        w.set_request(&RequestInfo {
            from: "ana@web".into(),
            node: "n1".into(),
            from_project: Some("a".into()),
            from_project_name: Some("Site".into()),
            state: "open".into(),
            decided_by: None,
            reason: None,
        });
        assert!(!w.ready(&[w.clone()], 10.0, None));
        assert_eq!(w.request().unwrap().sender(), "@ana@web@n1");
        assert_eq!(request_state(&w), "waiting for the project to answer");
        // Accepted, it is an ordinary task and ready.
        let mut r = w.request().unwrap();
        r.state = "accepted".into();
        w.set_request(&r);
        w.kind = "task".into();
        assert!(w.ready(&[w.clone()], 10.0, None));
        assert_eq!(request_state(&w), "accepted, open");
        w.status = "done".into();
        w.reason = Some("shipped".into());
        assert_eq!(request_state(&w), "done: shipped");
    }

    #[test]
    fn fields_merge_by_stamp() {
        let base = item("w-1", 1.0);
        let mut a = base.clone();
        a.title = "A title".into();
        touch(&mut a, &["title"], 2.0);
        let mut b = base.clone();
        b.priority = 0;
        touch(&mut b, &["priority"], 3.0);
        let ab = merge(&a, &b);
        let ba = merge(&b, &a);
        assert_eq!(ab.title, "A title");
        assert_eq!(ab.priority, 0);
        assert_eq!(ab, ba, "both orders converge");
    }

    #[test]
    fn the_earlier_claim_wins() {
        let base = item("w-1", 1.0);
        let mut a = base.clone();
        a.assignee = Some("x@r".into());
        a.claimed_at = Some(5.0);
        a.status = "in_progress".into();
        touch(&mut a, &["assignee", "status"], 5.0);
        let mut b = base.clone();
        b.assignee = Some("y@r".into());
        b.claimed_at = Some(6.0);
        b.status = "in_progress".into();
        touch(&mut b, &["assignee", "status"], 6.0);
        assert_eq!(merge(&a, &b).assignee.as_deref(), Some("x@r"));
        assert_eq!(merge(&b, &a).assignee.as_deref(), Some("x@r"));
    }

    #[test]
    fn links_say_how_items_fit_together() {
        let w = |id: &str, up: Option<&str>| {
            let mut w = item(id, 1.0);
            w.parent = up.map(str::to_owned);
            w
        };
        let mut c = w("c", Some("b"));
        c.blocks = vec!["d".into()];
        c.found_from = Some("a".into());
        let all = [w("a", None), w("b", Some("a")), c, w("d", Some("gone"))];
        let ids = |v: &Value, k: &str| -> Vec<String> {
            let l = v[k].as_array().unwrap();
            l.iter().map(|x| x["id"].as_str().unwrap().into()).collect()
        };
        let l = links(&all[2], &all);
        assert_eq!(ids(&l, "part_of"), ["a", "b"]);
        assert_eq!(
            (ids(&l, "waits_on"), ids(&l, "came_from")),
            (vec!["d".into()], vec!["a".into()])
        );
        assert_eq!(ids(&links(&all[0], &all), "parts"), ["b"]);
        assert_eq!(ids(&links(&all[0], &all), "led_to"), ["c"]);
        assert_eq!(ids(&links(&all[3], &all), "holds_up"), ["c"]);
        assert!(ids(&links(&all[3], &all), "part_of").is_empty());
        // Two nodes can make a loop at once. It ends.
        let round = [w("x", Some("y")), w("y", Some("x"))];
        assert_eq!(above("x", &round).len(), 1);
    }

    #[tokio::test]
    async fn an_item_is_never_part_of_itself() {
        let dir = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&dir.path().join("data")).unwrap();
        let n = &node.inner;
        crate::boards::patch_and_notify(
            n,
            &json!({ "id": "app", "name": "App", "settings": { "work": true } }),
        )
        .unwrap();
        let b = crate::boards::find(n, "app").unwrap();
        for id in ["w-1", "w-2"] {
            let mut w = item(id, 1.0);
            w.project = "app".into();
            save(n, &w).unwrap();
        }
        let set = |id: &str, up: &str| {
            let p = Patch {
                parent: Some(up.into()),
                ..Default::default()
            };
            update(n, &b, "operator", id, p).map(|w| w.parent)
        };
        assert_eq!(set("w-2", "w-1").unwrap().as_deref(), Some("w-1"));
        assert!(set("w-1", "w-2").is_err());
        assert!(set("w-1", "w-1").is_err());
        assert!(set("w-1", "w-9").is_err());
        assert_eq!(set("w-2", "").unwrap(), None);
    }

    /// Seen on a real project (2026-12-26): an item given from another node
    /// names this one, and its agent sat idle for a day beside six of them.
    #[tokio::test]
    async fn an_item_given_from_another_node_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&dir.path().join("data")).unwrap();
        let n = &node.inner;
        let set = json!({ "id": "app", "name": "App",
            "settings": { "work": true, "take": "assigned_only" } });
        crate::boards::patch_and_notify(n, &set).unwrap();
        let b = crate::boards::find(n, "app").unwrap();
        let mut w = item("w-1", 1.0);
        w.project = "app".into();
        w.assignee = Some("d@r@elsewhere".into());
        save(n, &w).unwrap();
        assert!(next_for(n, "app", "d@r", true).is_none());

        w.assignee = Some(format!("d@r@{}", n.node_name()));
        touch(&mut w, &["assignee"], 2.0);
        save(n, &w).unwrap();
        assert_eq!(next_for(n, "app", "d@r", true).unwrap().id, "w-1");
        assert!(next_for(n, "app", "e@r", true).is_none());
        assert!(ready(n, "app", None).is_empty());

        // In progress under the long name: still its own.
        w.status = "in_progress".into();
        touch(&mut w, &["status"], 3.0);
        save(n, &w).unwrap();
        let held = |who| crate::nudge::in_hand(&items(n, "app"), who, &n.node_name()).len();
        assert_eq!((held("d@r"), held("e@r")), (1, 0));
        assert!(claim(n, &b, "e@r", "w-1").is_err());
        assert_eq!(
            claim(n, &b, "d@r", "w-1").unwrap().assignee.as_deref(),
            Some("d@r")
        );
    }

    #[test]
    fn an_assignment_after_a_claim_wins() {
        let base = item("w-1", 1.0);
        let mut a = base.clone();
        a.assignee = Some("x@r".into());
        a.claimed_at = Some(5.0);
        touch(&mut a, &["assignee"], 5.0);
        let mut b = a.clone();
        b.assignee = Some("y@r".into());
        b.claimed_at = None;
        touch(&mut b, &["assignee"], 7.0);
        assert_eq!(merge(&a, &b).assignee.as_deref(), Some("y@r"));
        assert_eq!(merge(&a, &b).claimed_at, None);
    }

    #[test]
    fn readiness() {
        let a = item("w-a", 1.0);
        let mut b = item("w-b", 2.0);
        b.blocks = vec!["w-a".into()];
        let mut c = item("w-c", 3.0);
        c.assignee = Some("x@r".into());
        let mut d = item("w-d", 4.0);
        d.defer_until = Some(100.0);
        let all = vec![a.clone(), b.clone(), c.clone(), d.clone()];
        assert!(a.ready(&all, 50.0, None));
        assert!(!b.ready(&all, 50.0, None), "blocked by an open item");
        assert!(!c.ready(&all, 50.0, None));
        assert!(c.ready(&all, 50.0, Some("x@r")));
        assert!(!d.ready(&all, 50.0, None));
        assert!(d.ready(&all, 150.0, None));
        let mut a2 = a.clone();
        a2.status = "done".into();
        let all = vec![a2, b.clone()];
        assert!(b.ready(&all, 50.0, None), "its blocker is done");
    }

    #[test]
    fn a_heading_is_ready_once_its_parts_are_done() {
        let mut top = item("w-top", 1.0);
        top.assignee = Some("x@r".into());
        let mut p = item("w-p", 2.0);
        p.parent = Some("w-top".into());
        let mut q = item("w-q", 3.0);
        q.parent = Some("w-top".into());
        let ready = |all: &[WorkItem]| all[0].ready(all, 50.0, Some("x@r"));
        assert!(!ready(&[top.clone(), p.clone(), q.clone()]));
        p.status = "done".into();
        q.status = "deferred".into();
        assert!(!ready(&[top.clone(), p.clone(), q.clone()]));
        q.status = "done".into();
        assert!(ready(&[top.clone(), p.clone(), q.clone()]));
        // A part that was removed doesn't count.
        q.status = "open".into();
        q.deleted = true;
        assert!(ready(&[top, p, q]));
    }

    #[test]
    fn an_outline_isnt_ready_until_it_has_detail() {
        let mut o = item("w-o", 1.0);
        o.labels = vec![OUTLINE.into()];
        assert!(!o.ready(std::slice::from_ref(&o), 50.0, None));
        let mut plain = o.clone();
        plain.labels.clear();
        assert!(plain.ready(std::slice::from_ref(&plain), 50.0, None));
        // Split into parts: they are the work, and then the whole is.
        let mut p = item("w-p", 2.0);
        p.parent = Some("w-o".into());
        let all = [o.clone(), p.clone()];
        assert!(!o.ready(&all, 50.0, None));
        assert!(p.ready(&all, 50.0, None));
        p.status = "done".into();
        assert!(o.ready(&[o.clone(), p], 50.0, None));
    }

    #[test]
    fn ids_grow_on_collision() {
        let first = new_id(&|_| false, "seed");
        assert_eq!(first.len(), 6);
        let second = new_id(&|id| id == first, "seed");
        assert_eq!(second.len(), 7);
        assert!(second.starts_with(&first));
    }

    #[test]
    fn dates_round_trip() {
        assert_eq!(rfc3339(0.0), "1970-01-01T00:00:00Z");
        assert_eq!(epoch_of("2026-12-20T01:18:35Z"), Some(1_797_729_515.0));
        assert_eq!(epoch_of(&rfc3339(1_797_729_515.0)), Some(1_797_729_515.0));
    }
}
