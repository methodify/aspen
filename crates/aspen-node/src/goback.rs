//! What a backup has of the mesh's projects, against what's here now
//! (docs/BACKUP.md): fill in what's missing, or go back.
//!
//! Every node takes the newest version of a record, so an old copy put in
//! place would be replaced within seconds. Here each old record is written
//! again as a new version, and what was made since gets a mark that it's
//! deleted, as if a person had done all of it by hand.
//!
//! `steps` works out what to do for one project. The plan shows them, and
//! `Doing::project` does them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::caller::By;
use crate::library::Row;
use crate::node::NodeInner;
use crate::projfiles::FileEntry;
use crate::store::{Board, BusStore};
use crate::work::WorkItem;

/// Why something is on the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    /// The backup has it, and it's gone here.
    Gone,
    /// It reads otherwise here.
    Changed,
    /// It was made since the backup.
    Added,
}

/// What's done about it.
enum Act {
    /// Fields of the project's own record.
    Fields(serde_json::Map<String, Value>),
    /// An entry of one of its sets (`decisions`, `memory`, `pins`, `agents`).
    Entry(&'static str, Value),
    Item(Box<WorkItem>),
    /// A file as the backup has it, over the entry held.
    File(Box<FileEntry>, Option<Box<FileEntry>>),
    FileGone(Box<FileEntry>),
    Row(Box<Row>),
}

pub struct Step {
    pub why: Why,
    /// `brief`, `item`, `file`, and so on: the console has the words.
    pub what: &'static str,
    pub name: String,
    act: Act,
}

/// One project's part of a plan.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub id: String,
    pub name: String,
    pub library: bool,
    /// `here`, `deleted`, `missing`, or `elsewhere`: it's another mesh's
    /// now, and only a copy of it can come back.
    pub state: &'static str,
    /// The mesh it belongs to, when that's `elsewhere`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh: Option<String>,
    pub steps: Vec<Line>,
    /// Files whose content isn't in the backup, nor here.
    pub lost: Vec<String>,
    /// What it was worked out from. Going back asks for the same one.
    pub mark: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub why: Why,
    pub what: &'static str,
    pub name: String,
}

/// A project's records, from the backup's database or from this node's.
#[derive(Default, Clone)]
pub(crate) struct Records {
    pub board: Option<Board>,
    pub items: Vec<WorkItem>,
    pub files: Vec<FileEntry>,
    pub rows: Vec<Row>,
}

pub(crate) fn records(store: &BusStore, id: &str) -> Result<Records> {
    Ok(Records {
        board: store.boards(true)?.into_iter().find(|b| b.id == id),
        items: store.work_items(Some(id))?,
        files: store.file_entries(Some(id))?,
        rows: store.standard_rows(Some(id))?,
    })
}

/// The fields a project goes back to. The folders it serves and keeps in
/// step (`roots`, `links`) are about machines, and stay as they are.
const FIELDS: &[(&str, &str)] = &[
    ("name", "name"),
    ("charter", "brief"),
    ("goal", "goal"),
    ("notes", "notes"),
    ("status", "status"),
    ("settings", "settings"),
    ("query", "query"),
];
const SETS: &[(&str, &str)] = &[
    ("agents", "agent"),
    ("decisions", "decision"),
    ("memory", "memory"),
    ("pins", "pin"),
];

pub(crate) fn cut(s: &str) -> String {
    let line = s.trim().lines().next().unwrap_or("");
    match line.char_indices().nth(120) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.to_owned(),
    }
}

/// An entry without the marks of who wrote it and when.
fn plain(v: &Value, drop: &[&str]) -> Value {
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        o.retain(|k, _| !drop.contains(&k.as_str()));
    }
    v
}

/// Whether an entry of a set counts as there.
pub(crate) fn live(set: &str, e: &Value) -> bool {
    e["removed"].as_bool() != Some(true) && (set != "decisions" || e["pinned"] != json!(false))
}

pub(crate) fn entry_name(set: &str, e: &Value) -> String {
    let s = |k: &str| e[k].as_str().unwrap_or_default();
    match set {
        "agents" => format!("@{}", s("agent")),
        "memory" => cut(s("key")),
        "pins" => cut(s("path")),
        _ => cut(s("text")),
    }
}

/// The same item as a person sees it, whoever holds it.
fn item_plain(w: &WorkItem) -> Value {
    let v = serde_json::to_value(w).unwrap_or_default();
    plain(
        &v,
        &["stamps", "edited", "edited_by", "claimed_on", "claimed_at"],
    )
}

fn row_plain(r: &Row) -> Value {
    let v = serde_json::to_value(r).unwrap_or_default();
    plain(&v, &["edited", "edited_by", "read_at", "at", "by"])
}

pub(crate) fn row_gone(r: &Row) -> bool {
    match r {
        Row::Draft(d) => d.deleted,
        Row::Note(n) => n.deleted,
        Row::Use(u) => u.removed,
        Row::Source(s) => s.removed,
        Row::WhyNot(a) => a.removed,
        Row::Version(_) | Row::Origin(_) | Row::Order(_) => false,
    }
}

pub(crate) fn row_name(r: &Row) -> (&'static str, String) {
    match r {
        Row::Version(v) => ("version", format!("{} v{}", v.name, v.version)),
        Row::Draft(d) => ("draft", d.name.clone()),
        Row::Use(u) => ("pattern", u.name.clone()),
        Row::Source(s) => ("source", s.name.clone()),
        Row::Note(n) => ("note", cut(&n.text)),
        Row::Origin(o) => ("origin", o.name.clone()),
        Row::WhyNot(a) => ("answer", a.name.clone()),
        Row::Order(_) => ("order", String::new()),
    }
}

/// The row as a new version. None for one that never changes: a published
/// version stands, whatever the project goes back to.
fn row_again(r: &Row, t: f64, by: &By, gone: bool) -> Option<Row> {
    let mut r = r.clone();
    match &mut r {
        Row::Draft(d) => (d.edited, d.edited_by, d.deleted) = (t, by.clone(), gone),
        Row::Note(n) => {
            (n.edited, n.edited_by, n.deleted) = (t, by.clone(), gone);
            if let Some(a) = &mut n.answer {
                a.at = t;
            }
        }
        Row::Use(u) => (u.edited, u.edited_by, u.removed) = (t, by.clone(), gone),
        Row::Source(s) => (s.edited, s.edited_by, s.removed) = (t, by.clone(), gone),
        Row::WhyNot(a) => (a.edited, a.edited_by, a.removed) = (t, by.clone(), gone),
        Row::Order(o) if !gone => (o.at, o.by) = (t, by.clone()),
        Row::Version(_) | Row::Origin(_) if !gone => {}
        _ => return None,
    }
    Some(r)
}

/// What it takes to make `now` read as `was`.
fn steps(was: &Records, now: &Records, t: f64, by: &By) -> Result<Vec<Step>> {
    let mut out = Vec::new();
    let mut add = |why, what, name: String, act| {
        out.push(Step {
            why,
            what,
            name,
            act,
        })
    };
    let old = serde_json::to_value(
        was.board
            .as_ref()
            .context("the backup has no such project")?,
    )?;
    let there = now.board.as_ref().filter(|b| !b.deleted);
    let cur = now
        .board
        .as_ref()
        .map(serde_json::to_value)
        .transpose()?
        .unwrap_or_default();

    let mut fields = serde_json::Map::new();
    if there.is_none() {
        fields.insert("deleted".into(), json!(false));
        for f in ["mesh", "creator", "roots", "links"] {
            if !old[f].is_null() && cur[f].is_null() {
                fields.insert(f.into(), old[f].clone());
            }
        }
    }
    let mut words = Vec::new();
    for &(f, what) in FIELDS {
        // Nobody clears these to nothing at all, so nodes don't take that
        // (`merge_board_json`): an empty one says the same.
        let empty = match f {
            "charter" | "notes" => json!(""),
            "settings" => json!({}),
            "goal" => json!({ "text": "" }),
            "status" => json!("active"),
            _ => Value::Null,
        };
        let or = |v: &Value| {
            if v.is_null() {
                empty.clone()
            } else {
                v.clone()
            }
        };
        let (a, b) = (or(&old[f]), or(&cur[f]));
        if a != b || there.is_none() {
            let a = match (f, a) {
                // A new record would get these two turned on.
                ("settings", mut a) if now.board.is_none() => {
                    for k in ["work", "memory"] {
                        if a[k].is_null() {
                            a[k] = json!(false);
                        }
                    }
                    a
                }
                (_, a) => a,
            };
            fields.insert(f.into(), a);
            words.push(what);
        }
    }
    if there.is_none() {
        let name = was.board.as_ref().map_or(String::new(), |b| b.name.clone());
        add(Why::Gone, "project", name, Act::Fields(fields));
    } else {
        for (f, v) in fields {
            let what = FIELDS.iter().find(|x| x.0 == f).map_or("settings", |x| x.1);
            let one = serde_json::Map::from_iter([(f, v)]);
            add(Why::Changed, what, String::new(), Act::Fields(one));
        }
    }

    for &(set, what) in SETS {
        let list = |v: &Value| -> BTreeMap<String, Value> {
            v[set]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| Some((e["id"].as_str()?.to_owned(), e.clone())))
                .collect()
        };
        let (a, b) = (list(&old), list(&cur));
        let marks = ["edited", "edited_by", "removed"];
        for (id, e) in a.iter().filter(|(_, e)| live(set, e)) {
            let held = b.get(id).filter(|h| live(set, h));
            if held.is_some_and(|h| plain(h, &marks) == plain(e, &marks)) {
                continue;
            }
            let mut e = e.clone();
            e["edited"] = json!(t);
            e["edited_by"] = json!(by);
            let why = if held.is_some() {
                Why::Changed
            } else {
                Why::Gone
            };
            let name = entry_name(set, &e);
            add(why, what, name, Act::Entry(set, e));
        }
        for (id, e) in b.iter().filter(|(_, e)| live(set, e)) {
            if a.get(id).is_some_and(|x| live(set, x)) {
                continue;
            }
            let mut e = e.clone();
            e["edited"] = json!(t);
            e["edited_by"] = json!(by);
            if set == "decisions" {
                e["pinned"] = json!(false);
            } else {
                e["removed"] = json!(true);
            }
            let name = entry_name(set, &e);
            add(Why::Added, what, name, Act::Entry(set, e));
        }
    }

    let held: HashMap<&str, &WorkItem> = now.items.iter().map(|w| (w.id.as_str(), w)).collect();
    let had: BTreeSet<&str> = was
        .items
        .iter()
        .filter(|w| !w.deleted)
        .map(|w| w.id.as_str())
        .collect();
    let named = |w: &WorkItem| format!("{} {}", w.id, cut(&w.title));
    for w in was.items.iter().filter(|w| !w.deleted) {
        let h = held.get(w.id.as_str()).filter(|h| !h.deleted);
        if h.is_some_and(|h| item_plain(h) == item_plain(w)) {
            continue;
        }
        let mut w = w.clone();
        // Whoever was at it then isn't now, and an earlier claim would win
        // over a later version (`work::merge`).
        (w.claimed_at, w.claimed_on) = (None, None);
        if w.status == "in_progress" {
            w.status = "open".into();
        }
        w.edited_by = Some(by.clone());
        let why = if h.is_some() { Why::Changed } else { Why::Gone };
        let w = crate::work::stamped(w, t);
        add(why, "item", named(&w), Act::Item(Box::new(w)));
    }
    for w in &now.items {
        if !w.deleted && !had.contains(w.id.as_str()) {
            let mut w = w.clone();
            w.deleted = true;
            w.edited_by = Some(by.clone());
            crate::work::touch(&mut w, &["deleted"], t);
            add(Why::Added, "item", named(&w), Act::Item(Box::new(w)));
        }
    }

    let held: HashMap<&str, &FileEntry> = now.files.iter().map(|f| (f.path.as_str(), f)).collect();
    let had: BTreeSet<&str> = was
        .files
        .iter()
        .filter(|f| !f.deleted)
        .map(|f| f.path.as_str())
        .collect();
    for f in was.files.iter().filter(|f| !f.deleted) {
        let h = held.get(f.path.as_str()).copied();
        let same = h.filter(|h| !h.deleted);
        if same.is_some_and(|h| h.sha == f.sha) {
            continue;
        }
        let why = if same.is_some() {
            Why::Changed
        } else {
            Why::Gone
        };
        add(
            why,
            "file",
            f.path.clone(),
            Act::File(Box::new(f.clone()), h.cloned().map(Box::new)),
        );
    }
    for f in &now.files {
        if !f.deleted && !had.contains(f.path.as_str()) {
            let act = Act::FileGone(Box::new(f.clone()));
            add(Why::Added, "file", f.path.clone(), act);
        }
    }

    let held: HashMap<String, &Row> = now.rows.iter().map(|r| (r.id(), r)).collect();
    let had: BTreeSet<String> = was
        .rows
        .iter()
        .filter(|r| !row_gone(r))
        .map(Row::id)
        .collect();
    for r in was.rows.iter().filter(|r| !row_gone(r)) {
        let h = held.get(&r.id()).filter(|h| !row_gone(h));
        if h.is_some_and(|h| matches!(r, Row::Version(_)) || row_plain(h) == row_plain(r)) {
            continue;
        }
        let (what, name) = row_name(r);
        let why = if h.is_some() { Why::Changed } else { Why::Gone };
        if let Some(r) = row_again(r, t, by, false) {
            add(why, what, name, Act::Row(Box::new(r)));
        }
    }
    for r in &now.rows {
        if !row_gone(r) && !had.contains(&r.id()) {
            let (what, name) = row_name(r);
            if let Some(r) = row_again(r, t, by, true) {
                add(Why::Added, what, name, Act::Row(Box::new(r)));
            }
        }
    }
    Ok(out)
}

/// The contents a step needs, by SHA-256.
fn needs(s: &Step) -> Vec<(String, String)> {
    match &s.act {
        Act::File(f, _) => vec![(f.sha.clone(), f.path.clone())],
        Act::Row(r) if s.why != Why::Added => r
            .files()
            .iter()
            .map(|f| (f.sha.clone(), format!("{}/{}", s.name, f.path)))
            .collect(),
        _ => vec![],
    }
}

/// Where a content comes from when it isn't here: the backup.
pub type Fetch<'a> = dyn FnMut(&str) -> Option<Vec<u8>> + 'a;

/// Every project of a backup's database.
pub fn projects(was: &BusStore) -> Result<Vec<Board>> {
    Ok(was
        .boards(false)?
        .into_iter()
        // A desk that shows a query is a view, with nothing of its own.
        .filter(|b| b.query.is_none())
        .collect())
}

/// Work out one project's plan. `in_backup` says whether the backup has a
/// content.
pub fn plan(
    inner: &NodeInner,
    was: &BusStore,
    old: &Board,
    in_backup: &dyn Fn(&str) -> bool,
) -> Result<Plan> {
    let now = records(&inner.store, &old.id)?;
    let mut p = Plan {
        id: old.id.clone(),
        name: old.name.clone(),
        library: crate::library::is_library(old),
        state: match &now.board {
            None => "missing",
            Some(b) if b.deleted => "deleted",
            Some(_) => "here",
        },
        mesh: None,
        steps: vec![],
        lost: vec![],
        mark: String::new(),
    };
    if let Some(m) = elsewhere(inner, old, now.board.as_ref())? {
        p.state = "elsewhere";
        p.mesh = Some(m);
        return Ok(p);
    }
    let by = crate::caller::by(inner);
    let list = steps(&records(was, &old.id)?, &now, 0.0, &by)?;
    p.mark = mark(&now)?;
    for s in &list {
        for (sha, name) in needs(s) {
            if !in_backup(&sha) && !crate::projfiles::has_blob(inner, &sha) {
                p.lost.push(name);
            }
        }
    }
    p.steps = list
        .into_iter()
        .map(|s| Line {
            why: s.why,
            what: s.what,
            name: s.name,
        })
        .collect();
    Ok(p)
}

/// What a project is like now, to notice a change after the plan.
fn mark(now: &Records) -> Result<String> {
    use sha2::Digest as _;
    let all = json!([
        now.board,
        now.items,
        now.files,
        now.rows.iter().map(row_plain).collect::<Vec<_>>()
    ]);
    Ok(sha2::Sha256::digest(all.to_string())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// The mesh that has the project now, when a record from the backup can't
/// go into it: a project belongs to one mesh.
fn elsewhere(inner: &NodeInner, old: &Board, now: Option<&Board>) -> Result<Option<String>> {
    let was = crate::boards::mesh_of(inner, old);
    if let Some(b) = now {
        let m = crate::boards::mesh_of(inner, b);
        return Ok((m != was).then_some(m));
    }
    // It was taken off this node: its organization has it.
    let removed = inner.store.removed_projects()?;
    if let Some(r) = removed.into_iter().find(|r| r.id == old.id) {
        return Ok(Some(r.mesh));
    }
    let known = inner.mesh().is_none_or(|m| m.mesh_names().contains(&was));
    Ok((!known).then_some(was))
}

/// What the person picked.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Pick {
    pub id: String,
    /// Bring it back under a new id, beside whatever is there.
    #[serde(default)]
    pub copy: bool,
    /// `Plan::mark`, when the person confirmed a plan.
    #[serde(default)]
    pub mark: Option<String>,
}

/// How one project went.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Went {
    pub id: String,
    pub name: String,
    /// How many things were written.
    pub did: usize,
    #[serde(default)]
    pub lost: Vec<String>,
}

pub struct Doing<'a> {
    pub inner: &'a Arc<NodeInner>,
    pub was: &'a BusStore,
    pub by: By,
    /// When the backup was made, in words.
    pub when: String,
    /// Go back, or only fill in what's gone.
    pub back: bool,
}

impl Doing<'_> {
    /// Whether what a person confirmed is still so.
    pub fn check(&self, pick: &Pick) -> Result<()> {
        let old = self.old(&pick.id)?;
        let now = records(&self.inner.store, &pick.id)?;
        if pick.copy {
            return Ok(());
        }
        if let Some(m) = elsewhere(self.inner, &old, now.board.as_ref())? {
            bail!(
                "{} belongs to {m}, so only a copy of it can come back",
                old.name
            );
        }
        if pick
            .mark
            .as_ref()
            .is_some_and(|m| mark(&now).ok().as_ref() != Some(m))
        {
            bail!(
                "{} changed since you looked at the plan. Look again",
                old.name
            );
        }
        Ok(())
    }

    /// What the project was called.
    pub fn name(&self, id: &str) -> String {
        self.old(id).map_or_else(|_| id.to_owned(), |b| b.name)
    }

    fn old(&self, id: &str) -> Result<Board> {
        projects(self.was)?
            .into_iter()
            .find(|b| b.id == id)
            .with_context(|| format!("the backup has no project {id}"))
    }

    pub fn project(&self, pick: &Pick, fetch: &mut Fetch) -> Result<Went> {
        let inner = self.inner;
        let mut was = records(self.was, &pick.id)?;
        if pick.copy {
            was = copied(inner, was, &self.when)?;
        }
        let board = was
            .board
            .clone()
            .context("the backup has no such project")?;
        let id = board.id.clone();
        let now = records(&inner.store, &id)?;
        let here = now.board.as_ref().is_some_and(|b| !b.deleted);
        let t = inner.store.hlc_now();
        let mut went = Went {
            id: id.clone(),
            name: board.name.clone(),
            ..Default::default()
        };
        let mut patch = serde_json::Map::new();
        let mut sets: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
        for s in steps(&was, &now, t, &self.by)? {
            let wanted = match s.why {
                Why::Gone => true,
                Why::Changed => self.back || !here,
                Why::Added => self.back,
            };
            if !wanted {
                continue;
            }
            // Contents first, so nothing names one that nobody has.
            let mut whole = true;
            for (sha, name) in needs(&s) {
                if !crate::projfiles::has_blob(inner, &sha) {
                    match fetch(&sha) {
                        Some(b) if crate::projfiles::sha_of(&b) == sha => {
                            crate::projfiles::store_blob(inner, &b)?;
                        }
                        _ => {
                            whole = false;
                            went.lost.push(name);
                            continue;
                        }
                    }
                }
                inner.store.add_project_blob(&id, &sha)?;
            }
            if !whole {
                continue;
            }
            went.did += 1;
            match s.act {
                Act::Fields(f) => patch.extend(f),
                Act::Entry(set, e) => sets.entry(set).or_default().push(e),
                Act::Item(w) => inner.store.put_work(&w)?,
                Act::File(f, cur) => {
                    crate::projfiles::put_back(inner, &f, cur.as_deref(), &self.by)?
                }
                Act::FileGone(f) => crate::projfiles::take_away(inner, &f, &self.by)?,
                Act::Row(r) => inner.store.put_standard_row(&r)?,
            }
        }
        if !patch.is_empty() || !sets.is_empty() {
            for (set, list) in sets {
                patch.insert(set.into(), Value::Array(list));
            }
            patch.insert("id".into(), json!(id));
            patch.insert("edited_by".into(), json!(self.by));
            crate::boards::put_back(inner, &Value::Object(patch))?;
        }
        if went.did > 0 {
            self.tell(&id, here);
        }
        Ok(went)
    }

    /// The team hears of it: what they remember of the project isn't so
    /// any more.
    fn tell(&self, id: &str, here: bool) {
        let kind = if self.back && here {
            "project_went_back"
        } else {
            "project_filled_in"
        };
        let _ = self.inner.store.record_event(
            &format!("project:{id}"),
            kind,
            json!({ "backup": self.when, "by": self.by.name }),
        );
        if !(self.back && here) {
            return;
        }
        let Some(b) = crate::boards::find(self.inner, id) else {
            return;
        };
        let body = format!(
            "This project went back to how it was on {}. Its Brief, work items, files, decisions, \
             and memory read as they did then, and what was made since is gone from it. Your \
             conversation didn't change, so read the Brief and the work items again before you go \
             on. Repositories didn't change either.",
            self.when
        );
        let _ = crate::projects::post(self.inner, "operator", &b, &body, "notice", false);
    }
}

/// The project with a new id, for this node's own mesh.
fn copied(inner: &NodeInner, was: Records, when: &str) -> Result<Records> {
    let mut b = was.board.context("the backup has no such project")?;
    let old = std::mem::replace(
        &mut b.id,
        uuid::Uuid::new_v4().simple().to_string()[..8].to_owned(),
    );
    b.name = format!("{} (from {when})", b.name);
    b.mesh = inner.mesh().map(|m| m.mesh_name());
    b.creator = b
        .mesh
        .as_ref()
        .and_then(|m| crate::holders::me(inner, m).person);
    // Its agents are on the project it's a copy of.
    b.agents = None;
    b.roots = None;
    b.links = None;
    b.status = None;
    let ids: HashMap<String, String> = was
        .items
        .iter()
        .map(|w| {
            let taken = |i: &str| inner.store.work_item(i).ok().flatten().is_some();
            (
                w.id.clone(),
                crate::work::new_id(&taken, &format!("{}/{}", b.id, w.id)),
            )
        })
        .collect();
    let to = |i: &String| ids.get(i).cloned().unwrap_or_else(|| i.clone());
    let items = was
        .items
        .into_iter()
        .map(|mut w| {
            w.id = to(&w.id);
            w.project = b.id.clone();
            w.blocks = w.blocks.iter().map(to).collect();
            w.parent = w.parent.as_ref().map(to);
            w.found_from = w.found_from.as_ref().map(to);
            w.assignee = None;
            w
        })
        .collect();
    let files = was
        .files
        .into_iter()
        .map(|mut f| {
            f.project = b.id.clone();
            f
        })
        .collect();
    let rows = was
        .rows
        .into_iter()
        .map(|r| {
            let mut v = serde_json::to_value(&r)?;
            for k in ["project", "library"] {
                if v[k] == json!(old) {
                    v[k] = json!(b.id);
                }
            }
            Ok(serde_json::from_value(v)?)
        })
        .collect::<Result<_>>()?;
    Ok(Records {
        board: Some(b),
        items,
        files,
        rows,
    })
}
