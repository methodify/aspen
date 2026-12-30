//! Joining a project of a person's own mesh to an organization
//! (docs/JOIN.md): the organization's project is a copy with a new id, and
//! the original stays whole.
//!
//! This part only works things out, and writes nothing. [`copy`] makes the
//! copy's records from the original's. [`Baseline`] keeps what the original
//! held then. [`late`] compares the original with it, and says what a
//! machine sent after the copy was made: what to write into the copy, and
//! what a person has to choose, because the copy changed there too.
//!
//! Every machine that is in both meshes may do this for the same record, so
//! everything here is calculated from the records alone: the same ids, the
//! same revisions, and the original's own stamps.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::goback::{cut, entry_name, live, row_gone, row_name, Records};
use crate::library::Row;
use crate::projfiles::FileEntry;
use crate::store::Board;
use crate::work::WorkItem;

/// Where the baseline is kept, in the files of the original.
pub const KEPT: &str = ".aspen/join.json";

/// The fields of a project's record that come along.
const FIELDS: &[&str] = &["charter", "goal", "notes", "settings"];
/// Its sets. Agents aren't here: each machine moves its own.
const SETS: &[&str] = &["decisions", "memory", "pins", "code"];
/// The fields of an item that a person decides about when both sides
/// changed one. For the others, the later change stands.
const ASKED: &[&str] = &["title", "body", "status"];

/// Where a copy goes, and as whose.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct To {
    /// The original's id.
    pub was: String,
    pub id: String,
    pub mesh: String,
    pub name: String,
    /// The person, as the organization knows them.
    pub person: String,
    pub person_name: String,
    /// Their ids in their own mesh.
    pub was_person: Vec<String>,
    /// Libraries that joined already: the old id, and the new one.
    #[serde(default)]
    pub libraries: BTreeMap<String, String>,
}

// ------------------------------------------------------------- the record

/// The entry on the original that says where it goes. One for a project:
/// a later join writes over the one that was undone.
pub const OUT: &str = "out";

/// Where a project goes, or went (`Board.joins`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Out {
    pub id: String,
    /// `joining`, `joined`, or `undone`.
    pub state: String,
    /// The organization's mesh, and its name as people read it.
    pub mesh: String,
    pub org: String,
    /// The copy's id, once the organization gave one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to: String,
    /// The person, by their id in the organization, and the machine that
    /// does it.
    pub person: String,
    pub node: String,
    pub at: f64,
    pub edited: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_by: Option<crate::caller::By>,
    /// The project's status before, for an undo.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub status: Value,
    /// Machines that the person said are gone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<String>,
}

/// Where the project goes or went, unless that was undone.
pub fn out(b: &Board) -> Option<Out> {
    entry(b).filter(|o| matches!(o.state.as_str(), "joining" | "joined"))
}

/// Whether a peer may make this change to a `joins` entry (merging,
/// federation.rs). That a project joined archives it and moves agents, so
/// only a machine of its mesh's owner says it, and `owner` is whether the
/// peer is one. That a late change is settled needs what any other change to
/// the project needs.
pub fn entry_allowed(new: &Value, owner: bool, may_admin: bool) -> bool {
    match new["id"].as_str() {
        Some(OUT) => owner,
        _ => owner || may_admin,
    }
}

/// The entry, whatever its state.
pub fn entry(b: &Board) -> Option<Out> {
    b.joins
        .as_ref()?
        .as_array()?
        .iter()
        .find(|e| e["id"] == OUT && e["removed"] != true)
        .and_then(|e| serde_json::from_value(e.clone()).ok())
}

/// Refuse a change to a project that joins an organization, or did: it
/// would be missing in the copy, or be carried there behind the back of
/// whoever works in it. What a peer sends is merged all the same.
pub fn writable(b: &Board) -> Result<()> {
    let Some(o) = out(b) else { return Ok(()) };
    let name = &b.name;
    if o.state == "joined" {
        anyhow::bail!(
            "\u{201c}{name}\u{201d} joined {}, and goes on there. This one is kept as it was",
            o.org
        );
    }
    anyhow::bail!(
        "\u{201c}{name}\u{201d} is joining {}, so nothing in it can change until that's done. Try again in a few minutes",
        o.org
    )
}

/// The projects that join an organization, or did.
pub fn away(inner: &crate::node::NodeInner) -> BTreeSet<String> {
    inner
        .store
        .boards(false)
        .unwrap_or_default()
        .iter()
        .filter(|b| out(b).is_some())
        .map(|b| b.id.clone())
        .collect()
}

// --------------------------------------------------------------- the copy

fn hex(seed: &str, n: usize) -> String {
    let h: String = Sha256::digest(seed.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    h[..n].to_owned()
}

/// The id of item `old` in project `project`: the same on every machine.
/// Longer than usual, because nothing looks whether it's taken.
pub fn item_id(project: &str, old: &str) -> String {
    format!("w-{}", hex(&format!("join\n{project}\n{old}"), 12))
}

/// The id a copied item had in the original.
pub fn was_id(w: &WorkItem) -> Option<&str> {
    w.metadata.get("was")?.as_str()
}

impl To {
    fn library<'a>(&'a self, id: &'a str) -> &'a str {
        if id == self.was {
            return &self.id;
        }
        self.libraries.get(id).map_or(id, |s| s.as_str())
    }

    /// The new id of an item. One about a pattern's version has an id that
    /// says which, and keeps it, or the node would make another.
    fn item(&self, w: &WorkItem) -> String {
        if let Some(a) = crate::standards::about(w) {
            let id = |p: &str, l: &str| crate::standards::item_id(p, l, &a.name, a.version);
            if w.id == id(&self.was, &a.library) {
                return id(&self.id, self.library(&a.library));
            }
        }
        item_id(&self.id, &w.id)
    }

    /// Who wrote something, as the organization knows them. In a mesh of
    /// one's own that says `owner`, which would be somebody else there.
    fn people(&self, v: &mut Value) {
        match v {
            Value::Object(o) => {
                let by = o.contains_key("node") && o.contains_key("name");
                let theirs = o
                    .get("person")
                    .and_then(|p| p.as_str())
                    // A node from before people wrote itself as the owner.
                    .is_some_and(|p| {
                        p.starts_with("owner@") || self.was_person.iter().any(|w| w == p)
                    });
                if by && theirs {
                    o.insert("person".into(), json!(self.person));
                    o.insert("name".into(), json!(self.person_name));
                    o.remove("serial");
                }
                o.values_mut().for_each(|x| self.people(x));
            }
            Value::Array(l) => l.iter_mut().for_each(|x| self.people(x)),
            _ => {}
        }
    }

    fn typed<T: Serialize + serde::de::DeserializeOwned>(&self, x: &T) -> Result<T> {
        let mut v = serde_json::to_value(x)?;
        self.people(&mut v);
        Ok(serde_json::from_value(v)?)
    }

    fn to_item(&self, w: &WorkItem, ids: &HashMap<String, String>) -> Result<WorkItem> {
        let to = |i: &String| ids.get(i).cloned().unwrap_or_else(|| item_id(&self.id, i));
        // Its metadata is what a request or an importer put there. Only who
        // changed the item is a person here.
        let mut n = w.clone();
        n.edited_by = w.edited_by.as_ref().map(|b| self.typed(b)).transpose()?;
        n.id = self.item(w);
        n.project = self.id.clone();
        n.blocks = w.blocks.iter().map(to).collect();
        n.parent = w.parent.as_ref().map(to);
        n.found_from = w.found_from.as_ref().map(to);
        if !n.metadata.is_object() {
            n.metadata = json!({});
        }
        n.metadata["was"] = json!(w.id);
        if let Some(a) = crate::standards::about(w) {
            n.metadata["standard"]["library"] = json!(self.library(&a.library));
        }
        Ok(n)
    }

    /// The file as it is, without its earlier contents: a person who took
    /// something out of a file didn't mean to give it to an organization.
    fn to_file(&self, f: &FileEntry) -> Result<FileEntry> {
        let mut f = f.clone();
        f.edited_by = f.edited_by.as_ref().map(|b| self.typed(b)).transpose()?;
        f.project = self.id.clone();
        f.history = vec![];
        Ok(f)
    }

    /// A row of a library, or of a project's patterns. None for a source
    /// that isn't in the organization: its name is nobody's business there.
    fn to_row(&self, r: &Row) -> Result<Option<Row>> {
        if matches!(r, Row::Source(s) if !self.libraries.contains_key(&s.project)) {
            return Ok(None);
        }
        let mut v = serde_json::to_value(r)?;
        self.people(&mut v);
        for k in ["project", "library"] {
            if let Some(id) = v[k].as_str().map(str::to_owned) {
                v[k] = json!(self.library(&id));
            }
        }
        Ok(Some(serde_json::from_value(v)?))
    }

    fn to_field(&self, b: &Value, f: &str) -> Value {
        let mut v = b[f].clone();
        if f == "settings" {
            // A new project would get these two turned on.
            if !v.is_object() {
                v = json!({});
            }
            for k in ["work", "memory"] {
                if v[k].is_null() {
                    v[k] = json!(false);
                }
            }
        }
        self.people(&mut v);
        v
    }

    fn to_entry(&self, e: &Value) -> Value {
        let mut e = e.clone();
        self.people(&mut e);
        e
    }
}

/// A stamp as text, to compare: to a tenth of the clock's step, because a
/// number that was written and read again can differ in its last digit.
fn mark(t: f64) -> String {
    format!("{t:.4}")
}

fn when(e: &Value) -> f64 {
    e["edited"]
        .as_f64()
        .or_else(|| e["at"].as_f64())
        .unwrap_or(0.0)
}

/// The entries of a set that this is about, by id. A machine that offers a
/// part of the project's code says so again once it's in the copy.
fn entries(b: &Value, set: &str) -> BTreeMap<String, Value> {
    b[set]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| set != "code" || e["of"].as_str().unwrap_or("").is_empty())
        .filter_map(|e| Some((e["id"].as_str()?.to_owned(), e.clone())))
        .collect()
}

fn field_stamp(b: &Value, f: &str) -> f64 {
    b["stamps"][f]
        .as_f64()
        .or_else(|| b["updated_at"].as_f64())
        .unwrap_or(0.0)
}

fn map(to: &To, items: &[WorkItem]) -> HashMap<String, String> {
    items.iter().map(|w| (w.id.clone(), to.item(w))).collect()
}

/// The records of the copy. Every stamp and revision is the original's, so
/// what a machine writes later, from its own copy of the original, compares
/// with it.
pub(crate) fn copy(was: &Records, to: &To) -> Result<Records> {
    let old = was.board.as_ref().context("there is no such project")?;
    let v = serde_json::to_value(old)?;
    let mut b = crate::boards::listed_board(&to.id, &to.name, &to.mesh, None);
    b.creator = Some(to.person.clone());
    let mut n = serde_json::to_value(&b)?;
    let mut stamps = serde_json::Map::new();
    let mut latest = b.updated_at;
    for f in FIELDS.iter().chain(SETS) {
        let val = if SETS.contains(f) {
            let l: Vec<Value> = entries(&v, f)
                .values()
                .filter(|e| live(f, e))
                .map(|e| to.to_entry(e))
                .collect();
            if l.is_empty() {
                Value::Null
            } else {
                json!(l)
            }
        } else {
            to.to_field(&v, f)
        };
        if val.is_null() {
            continue;
        }
        n[f] = val;
        let t = field_stamp(&v, f);
        latest = latest.max(t);
        stamps.insert((*f).to_owned(), json!(t));
    }
    // The name is the organization's, from its role list.
    stamps.insert("name".into(), json!(b.updated_at));
    n["stamps"] = Value::Object(stamps);
    n["updated_at"] = json!(latest);
    let board: Board = serde_json::from_value(n)?;

    let ids = map(to, &was.items);
    Ok(Records {
        board: Some(board),
        items: was
            .items
            .iter()
            .filter(|w| !w.deleted)
            .map(|w| to.to_item(w, &ids))
            .collect::<Result<_>>()?,
        files: was
            .files
            .iter()
            .filter(|f| !f.deleted && f.path != KEPT)
            .map(|f| to.to_file(f))
            .collect::<Result<_>>()?,
        rows: was
            .rows
            .iter()
            .filter(|r| !row_gone(r))
            .filter_map(|r| to.to_row(r).transpose())
            .collect::<Result<_>>()?,
    })
}

/// What the original held when it was copied: a stamp or a revision for
/// everything that can change by itself. Late means that it isn't in here,
/// whatever its time says: a laptop that was closed at 09:00 can send
/// something from 08:55 after a copy that was made at 10:00.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Baseline {
    pub to: To,
    marks: BTreeMap<String, String>,
    /// Each item's text: how long it was, and its hash.
    bodies: BTreeMap<String, (usize, String)>,
}

impl Baseline {
    /// The items that were copied, or that were deleted then.
    pub fn items(&self) -> usize {
        self.bodies.len()
    }

    pub(crate) fn of(was: &Records, to: &To) -> Result<Baseline> {
        let mut marks = BTreeMap::new();
        let v = serde_json::to_value(&was.board)?;
        for f in FIELDS {
            marks.insert(format!("field/{f}"), mark(field_stamp(&v, f)));
        }
        for set in SETS {
            for (id, e) in entries(&v, set) {
                marks.insert(format!("{set}/{id}"), mark(when(&e)));
            }
        }
        let mut bodies = BTreeMap::new();
        for w in &was.items {
            let i = serde_json::to_value(w)?;
            for f in crate::work::FIELDS {
                let t = crate::work::stamp(&i, f);
                marks.insert(format!("item/{}/{f}", w.id), mark(t));
            }
            bodies.insert(w.id.clone(), (w.body.len(), hex(&w.body, 64)));
        }
        for f in was.files.iter().filter(|f| f.path != KEPT) {
            marks.insert(format!("file/{}", f.path), f.rev.clone());
        }
        for r in &was.rows {
            marks.insert(format!("row/{}", r.id()), mark(r.stamp()));
        }
        Ok(Baseline {
            to: to.clone(),
            marks,
            bodies,
        })
    }

    /// What was added at the end of an item's text since, as lines of its
    /// own. A note is that. More words on the last line aren't: a person
    /// decides about those.
    fn added<'a>(&self, w: &'a WorkItem) -> Option<&'a str> {
        let (n, sha) = self.bodies.get(&w.id)?;
        let (was, end) = (w.body.get(..*n)?, w.body.get(*n..)?);
        let own = was.is_empty() || was.ends_with('\n') || end.starts_with(['\n', '\r']);
        (own && hex(was, 64) == *sha && !end.trim().is_empty()).then_some(end.trim())
    }
}

/// Whether `text` has `part` in it as whole lines. A note that says "done"
/// isn't in a text that says "half done".
fn has_lines(text: &str, part: &str) -> bool {
    text.match_indices(part).any(|(at, _)| {
        let (before, after) = (&text[..at], &text[at + part.len()..]);
        (before.is_empty() || before.ends_with('\n'))
            && (after.is_empty() || after.starts_with(['\n', '\r']))
    })
}

/// Something that changed in the original after it was copied, and in the
/// copy too. The copy keeps its own until a person takes this one.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Choice {
    /// Names this one change: settling it settles no later one.
    pub key: String,
    /// `item`, `file`, `brief`, and so on: the console has the words.
    pub what: &'static str,
    pub name: String,
    /// What the original says, when it's text.
    pub text: String,
}

/// What to write into the copy, and what to ask.
#[derive(Default)]
pub(crate) struct Late {
    /// The project's own record: fields with their stamps, and entries.
    pub fields: Vec<(&'static str, Value, f64)>,
    pub entries: Vec<(&'static str, Value)>,
    pub items: Vec<WorkItem>,
    pub files: Vec<FileEntry>,
    pub rows: Vec<Row>,
    pub choices: Vec<Choice>,
    /// The changes that are in the copy once this is written. The copy's
    /// record keeps them: after a later edit there, nothing else tells.
    pub done: Vec<String>,
}

impl Late {
    pub fn nothing(&self) -> bool {
        self.fields.is_empty()
            && self.entries.is_empty()
            && self.items.is_empty()
            && self.files.is_empty()
            && self.rows.is_empty()
    }
}

/// How one thing stands.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Now {
    /// It isn't late, or the copy has it.
    Nothing,
    /// The copy still has what was copied.
    Carry,
    /// A person took the original's: it's a new change to the copy.
    Taken,
    /// Both changed.
    Both,
}

pub(crate) struct Look<'a> {
    pub base: &'a Baseline,
    pub to: &'a To,
    /// Changes that were carried, or that a person decided about.
    pub settled: &'a BTreeSet<String>,
    /// Changes that a person takes now.
    pub take: &'a BTreeSet<String>,
    /// The stamp for what isn't as either side wrote it.
    pub now: f64,
    /// When the project joined: nobody worked in the copy before that.
    pub at: f64,
}

impl Look<'_> {
    /// `orig` and `copy` are stamps or revisions. `copy` is None when the
    /// copy has nothing there.
    fn at(&self, name: &str, orig: &str, copy: Option<&str>) -> (Now, String) {
        let key = format!("{name}@{orig}");
        let base = self.base.marks.get(name).map(String::as_str);
        let now = if base == Some(orig) || copy == Some(orig) {
            Now::Nothing
        } else if self.take.contains(&key) {
            Now::Taken
        } else if self.settled.contains(&key) {
            Now::Nothing
        } else if copy.is_none() || copy == base {
            Now::Carry
        } else {
            Now::Both
        };
        (now, key)
    }
}

pub(crate) fn late(orig: &Records, copy: &Records, look: &Look) -> Result<Late> {
    let mut out = Late::default();
    let to = look.to;
    let a = serde_json::to_value(&orig.board)?;
    let b = serde_json::to_value(&copy.board)?;

    for f in FIELDS {
        let (t, c) = (field_stamp(&a, f), mark(field_stamp(&b, f)));
        // With nothing there, the stamp tells whether somebody cleared it
        // since the join, or nobody ever wrote it.
        let cleared = b["stamps"][f].as_f64().is_some_and(|t| t > look.at);
        let c = (!b[f].is_null() || cleared).then_some(c.as_str());
        let (now, key) = look.at(&format!("field/{f}"), &mark(t), c);
        let val = to.to_field(&a, f);
        if val.is_null() {
            continue;
        }
        match now {
            Now::Nothing => continue,
            Now::Both if val == b[f] => {}
            Now::Both => {
                out.choices.push(Choice {
                    key,
                    what: match *f {
                        "charter" => "brief",
                        x => x,
                    },
                    name: String::new(),
                    text: match &val {
                        Value::String(s) => s.clone(),
                        v => v["text"].as_str().unwrap_or_default().to_owned(),
                    },
                });
                continue;
            }
            Now::Carry => out.fields.push((f, val, t)),
            Now::Taken => out.fields.push((f, val, look.now)),
        }
        out.done.push(key);
    }

    for set in SETS {
        let theirs = entries(&b, set);
        for (id, e) in entries(&a, set) {
            let c = theirs.get(&id);
            let stamp = c.map(|c| mark(when(c)));
            let (now, key) = look.at(&format!("{set}/{id}"), &mark(when(&e)), stamp.as_deref());
            if now == Now::Nothing || (c.is_none() && !live(set, &e)) {
                continue;
            }
            let mut n = to.to_entry(&e);
            let asked = matches!(*set, "decisions" | "memory");
            if now == Now::Both && asked {
                out.choices.push(Choice {
                    key,
                    what: if *set == "memory" {
                        "memory"
                    } else {
                        "decision"
                    },
                    name: entry_name(set, &e),
                    text: if live(set, &e) {
                        e["text"].as_str().unwrap_or_default().to_owned()
                    } else {
                        String::new()
                    },
                });
                continue;
            }
            if now == Now::Taken {
                n["edited"] = json!(look.now);
            }
            out.done.push(key);
            // The set's own merge keeps the later of the two.
            if now != Now::Both || c.is_some_and(|c| when(&e) > when(c)) {
                out.entries.push((set, n));
            }
        }
    }

    items(orig, copy, look, &mut out)?;

    let theirs: HashMap<&str, &FileEntry> =
        copy.files.iter().map(|f| (f.path.as_str(), f)).collect();
    for f in orig.files.iter().filter(|f| f.path != KEPT) {
        let c = theirs.get(f.path.as_str()).copied();
        let (now, key) = look.at(
            &format!("file/{}", f.path),
            &f.rev,
            c.map(|c| c.rev.as_str()),
        );
        let has = c.is_some_and(|c| c.ancestors.contains(&f.rev));
        if now == Now::Nothing || (has && now != Now::Taken) || (c.is_none() && f.deleted) {
            continue;
        }
        let same = c.is_some_and(|c| (c.deleted, &c.sha) == (f.deleted, &f.sha));
        match (now, c) {
            (Now::Both | Now::Taken, _) if same => {}
            (Now::Both, _) => {
                out.choices.push(Choice {
                    key,
                    what: if f.deleted { "file_gone" } else { "file" },
                    name: f.path.clone(),
                    text: String::new(),
                });
                continue;
            }
            (Now::Taken, Some(c)) => {
                let mut n = to.to_file(f)?;
                n.ancestors = [c.rev.clone(), f.rev.clone()]
                    .into_iter()
                    .chain(c.ancestors.iter().cloned())
                    .take(crate::projfiles::ANCESTORS)
                    .collect();
                n.rev = hex(&format!("join\n{}\n{}", c.rev, f.rev), 32);
                n.at = look.now;
                out.files.push(n);
            }
            _ => out.files.push(to.to_file(f)?),
        }
        out.done.push(key);
    }

    let theirs: HashMap<String, &Row> = copy.rows.iter().map(|r| (r.id(), r)).collect();
    for r in &orig.rows {
        let Some(n) = to.to_row(r)? else { continue };
        let c = theirs.get(&n.id()).copied();
        let stamp = c.map(|c| mark(c.stamp()));
        let (now, key) = look.at(
            &format!("row/{}", r.id()),
            &mark(r.stamp()),
            stamp.as_deref(),
        );
        if now == Now::Nothing || (c.is_none() && row_gone(r)) {
            continue;
        }
        let (what, name) = row_name(r);
        if now == Now::Both && matches!(r, Row::Draft(_) | Row::Use(_) | Row::Note(_)) {
            out.choices.push(Choice {
                key,
                what,
                name,
                text: String::new(),
            });
            continue;
        }
        let n = if now == Now::Taken {
            restamped(n, look.now)
        } else {
            n
        };
        // What the store keeps of the two is the library's own rule.
        let merged = match c {
            Some(c) if now != Now::Carry => crate::library::merge(c, &n),
            _ => Some(n),
        };
        out.rows.extend(merged);
        out.done.push(key);
    }
    Ok(out)
}

fn restamped(mut r: Row, t: f64) -> Row {
    match &mut r {
        Row::Draft(d) => d.edited = t,
        Row::Use(u) => u.edited = t,
        Row::Note(n) => n.edited = t,
        _ => {}
    }
    r
}

fn items(orig: &Records, copy: &Records, look: &Look, out: &mut Late) -> Result<()> {
    let to = look.to;
    let ids = map(to, &orig.items);
    let theirs: HashMap<&str, &WorkItem> = copy.items.iter().map(|w| (w.id.as_str(), w)).collect();
    for w in &orig.items {
        let n = to.to_item(w, &ids)?;
        let known = look.base.bodies.contains_key(&w.id);
        let Some(c) = theirs.get(n.id.as_str()).copied() else {
            // New, or it was deleted when the copy was made and isn't now.
            let gone = look.base.marks.get(&format!("item/{}/deleted", w.id));
            let t = mark(crate::work::stamp(&serde_json::to_value(w)?, "deleted"));
            if !w.deleted && (!known || gone.is_some_and(|g| *g != t)) {
                out.items.push(n);
            }
            continue;
        };
        if !known {
            // It was made after the copy, and both hold it since. Its fields
            // merge as they do between any two nodes.
            let m = crate::work::merge(c, &n);
            if m != *c {
                out.items.push(m);
            }
            continue;
        }
        let (o, held) = (serde_json::to_value(&n)?, serde_json::to_value(c)?);
        let mut v = held.clone();
        let mut stamps = c.stamps.clone();
        let mut done = Vec::new();
        let mut wrote = false;
        for f in crate::work::FIELDS {
            // Why it was closed goes with the state it's in.
            if *f == "reason" && o["status"] != held["status"] {
                continue;
            }
            let (t, ct) = (crate::work::stamp(&o, f), crate::work::stamp(&held, f));
            let name = format!("item/{}/{f}", w.id);
            let (now, key) = look.at(&name, &mark(t), Some(&mark(ct)));
            let whole: &[&str] = match *f {
                "status" => &["status", "reason"],
                f => crate::work::parts(f),
            };
            let same = whole.iter().all(|p| o.get(*p) == held.get(*p));
            let stamp = match now {
                Now::Nothing => continue,
                Now::Carry => Some(t),
                Now::Taken => Some(look.now),
                Now::Both if same => None,
                Now::Both if *f == "body" && look.base.added(w).is_some() => {
                    let end = look.base.added(w).unwrap_or_default();
                    // Two machines can carry the same note.
                    if !has_lines(&c.body, end) {
                        let gap = if c.body.is_empty() { "" } else { "\n\n" };
                        v["body"] = json!(format!("{}{gap}{end}", c.body.trim_end()));
                        stamps.insert("body".into(), look.now);
                        wrote = true;
                    }
                    done.push(key);
                    continue;
                }
                Now::Both if ASKED.contains(f) => {
                    out.choices.push(Choice {
                        key,
                        what: match *f {
                            "title" => "item_title",
                            "body" => "item_text",
                            _ => "item_state",
                        },
                        name: format!("{} {}", n.id, cut(&c.title)),
                        text: o[*f].as_str().unwrap_or_default().to_owned(),
                    });
                    continue;
                }
                Now::Both => (t > ct).then_some(t),
            };
            done.push(key);
            let Some(stamp) = stamp else { continue };
            for p in whole {
                match o.get(*p) {
                    Some(x) => v[*p] = x.clone(),
                    None => {
                        v.as_object_mut().map(|m| m.remove(*p));
                    }
                }
                if crate::work::FIELDS.contains(p) {
                    stamps.insert((*p).to_owned(), stamp);
                }
            }
            wrote = true;
        }
        out.done.append(&mut done);
        if wrote {
            v["edited"] = json!(stamps.values().copied().fold(0.0_f64, f64::max));
            v["stamps"] = json!(stamps);
            if n.edited > c.edited {
                v["edited_by"] = json!(n.edited_by);
            }
            out.items.push(serde_json::from_value(v)?);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to() -> To {
        To {
            was: "old00001".into(),
            id: "new00001".into(),
            mesh: "acme".into(),
            name: "Atlas".into(),
            person: "p-ana".into(),
            person_name: "Ana".into(),
            was_person: vec!["owner".into()],
            libraries: BTreeMap::from([("lib-old".into(), "lib-new".into())]),
        }
    }

    fn by() -> Value {
        json!({ "person": "owner", "name": "me", "node": "desk", "serial": "77" })
    }

    fn item(id: &str, t: f64, more: Value) -> WorkItem {
        let mut v = json!({
            "id": id, "project": "old00001", "title": format!("do {id}"), "body": "first",
            "by": "ana@web", "at": t, "edited": t, "edited_by": by(),
        });
        for (k, x) in more.as_object().unwrap() {
            v[k] = x.clone();
        }
        crate::work::stamped(serde_json::from_value(v).unwrap(), t)
    }

    fn file(path: &str, rev: &str, sha: &str) -> FileEntry {
        serde_json::from_value(json!({
            "project": "old00001", "path": path, "rev": rev, "sha": sha, "size": 3, "by": "operator",
            "node": "desk", "at": 100.0, "edited_by": by(),
            "history": [{ "sha": "had-a-secret", "size": 3, "by": "operator", "at": 90.0 }],
        }))
        .unwrap()
    }

    fn uses(library: &str, version: u32, t: f64) -> Row {
        serde_json::from_value(json!({
            "kind": "use", "project": "old00001", "library": library, "library_name": "Ours",
            "name": "sign-in", "version": version, "hash": "h", "title": "Sign in",
            "description": "", "files": [], "at": t, "by": by(), "edited": t, "edited_by": by(),
        }))
        .unwrap()
    }

    fn orig() -> Records {
        let about = crate::standards::item_id("old00001", "lib-old", "sign-in", 2);
        Records {
            board: Some(
                serde_json::from_value(json!({
                    "id": "old00001", "name": "atlas", "updated_at": 120.0, "mesh": "mine",
                    "creator": "owner", "charter": "Ship it", "status": "paused",
                    "settings": { "work": true, "memory": true },
                    "agents": [{ "id": "a", "agent": "ana@web@desk", "at": 1.0 }],
                    "decisions": [
                        { "id": "d1", "text": "use tabs", "at": 50.0, "pinned": true, "edited_by": by() },
                        { "id": "d2", "text": "taken back", "at": 51.0, "pinned": false },
                    ],
                    "code": [
                        { "id": "c-1", "name": "web", "at": 1.0 },
                        { "id": "c-1@desk", "of": "c-1", "node": "desk", "at": 1.0 },
                    ],
                    "stamps": { "charter": 110.0, "decisions": 51.0, "settings": 5.0 },
                }))
                .unwrap(),
            ),
            items: vec![
                item("w-1", 100.0, json!({ "assignee": "ana@web@desk", "status": "in_progress" })),
                item("w-2", 101.0, json!({ "blocks": ["w-1"], "parent": "w-1", "found_from": "w-0" })),
                item("w-3", 102.0, json!({ "deleted": true })),
                item(
                    &about,
                    103.0,
                    json!({ "metadata": { "standard": { "library": "lib-old", "name": "sign-in", "version": 2 } } }),
                ),
            ],
            files: vec![file("a.md", "r1", "s1"), file(KEPT, "r9", "s9")],
            rows: vec![uses("lib-old", 1, 100.0)],
        }
    }

    fn again(
        o: &Records,
        c: &Records,
        base: &Baseline,
        settled: &[String],
        take: &[String],
    ) -> Late {
        let set = |l: &[String]| l.iter().cloned().collect::<BTreeSet<_>>();
        late(
            o,
            c,
            &Look {
                base,
                to: &to(),
                settled: &set(settled),
                take: &set(take),
                now: 900.0,
                at: 500.0,
            },
        )
        .unwrap()
    }

    /// Write what's late into the copy, as the node will.
    fn put(c: &mut Records, l: &Late) {
        for w in &l.items {
            c.items.retain(|x| x.id != w.id);
            c.items.push(w.clone());
        }
        for f in &l.files {
            c.files.retain(|x| x.path != f.path);
            c.files.push(f.clone());
        }
        for r in &l.rows {
            c.rows.retain(|x| x.id() != r.id());
            c.rows.push(r.clone());
        }
        let mut b = serde_json::to_value(&c.board).unwrap();
        for (f, v, t) in &l.fields {
            b[*f] = v.clone();
            b["stamps"][*f] = json!(t);
        }
        for (s, e) in &l.entries {
            b[*s] = crate::store::merge_decisions(&b[*s], &json!([e]));
        }
        c.board = serde_json::from_value(b).unwrap();
    }

    fn get<'a>(r: &'a mut Records, was: &str) -> &'a mut WorkItem {
        r.items
            .iter_mut()
            .find(|w| w.id == was || was_id(w) == Some(was))
            .unwrap()
    }

    fn edit(w: &mut WorkItem, f: &str, v: &str, t: f64) {
        match f {
            "body" => w.body = v.into(),
            "title" => w.title = v.into(),
            "status" => w.status = v.into(),
            _ => panic!("{f}"),
        }
        crate::work::touch(w, &[f], t);
    }

    fn start() -> (Records, Records, Baseline) {
        let o = orig();
        let c = copy(&o, &to()).unwrap();
        let b = Baseline::of(&o, &to()).unwrap();
        // As a file keeps it.
        let b = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
        (o, c, b)
    }

    #[test]
    fn a_copy_has_its_own_ids_and_its_own_person() {
        let (_, mut c, _) = start();
        assert_eq!(c.items.len(), 3, "a deleted item doesn't come along");
        let one = get(&mut c, "w-1").clone();
        assert_eq!(one.id, item_id("new00001", "w-1"));
        assert_eq!(one.project, "new00001");
        assert_eq!(one.assignee.as_deref(), Some("ana@web@desk"));
        assert_eq!(one.status, "in_progress");
        let two = get(&mut c, "w-2").clone();
        assert_eq!(
            (&two.blocks[0], two.parent.as_ref()),
            (&one.id, Some(&one.id))
        );
        assert_eq!(two.found_from, Some(item_id("new00001", "w-0")));
        let e = two.edited_by.unwrap();
        assert_eq!(
            (e.person.as_str(), e.name.as_str(), e.serial),
            ("p-ana", "Ana", None)
        );
        // The node knows the item about a version by its id.
        let about = c
            .items
            .iter()
            .find(|w| w.metadata.get("standard").is_some())
            .unwrap();
        assert_eq!(
            about.id,
            crate::standards::item_id("new00001", "lib-new", "sign-in", 2)
        );

        let b = serde_json::to_value(c.board.as_ref().unwrap()).unwrap();
        assert_eq!(
            (&b["name"], &b["mesh"], &b["creator"]),
            (&json!("Atlas"), &json!("acme"), &json!("p-ana"))
        );
        assert!(b["agents"].is_null() && b["status"].is_null());
        assert_eq!(b["decisions"].as_array().unwrap().len(), 1);
        assert_eq!(b["decisions"][0]["edited_by"]["person"], "p-ana");
        assert_eq!(
            b["code"].as_array().unwrap().len(),
            1,
            "machines offer their own"
        );
        assert_eq!(c.files.len(), 1);
        assert!(
            c.files[0].history.is_empty(),
            "earlier contents stay behind"
        );
        assert!(
            matches!(&c.rows[0], Row::Use(u) if u.library == "lib-new" && u.project == "new00001")
        );
    }

    #[test]
    fn nothing_is_late_right_after() {
        let (o, c, b) = start();
        let l = again(&o, &c, &b, &[], &[]);
        assert!(
            l.nothing() && l.choices.is_empty() && l.done.is_empty(),
            "{:?} {:?}",
            l.done,
            l.choices
        );
        // What was done in the copy isn't late either.
        let mut c = c;
        edit(get(&mut c, "w-1"), "title", "renamed", 500.0);
        let l = again(&o, &c, &b, &[], &[]);
        assert!(l.nothing() && l.choices.is_empty());
    }

    #[test]
    fn a_late_change_is_carried_once_whatever_its_time() {
        let (mut o, mut c, b) = start();
        // Later than the item's last change, and earlier than others that
        // were in the snapshot.
        edit(get(&mut o, "w-1"), "status", "done", 100.5);
        o.items
            .push(item("w-9", 60.0, json!({ "blocks": ["w-1"] })));
        o.files[0].rev = "r2".into();
        o.files[0].sha = "s2".into();
        o.files[0].ancestors = vec!["r1".into()];
        o.rows = vec![uses("lib-old", 2, 100.5)];
        let mut v = serde_json::to_value(&o.board).unwrap();
        v["decisions"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "id": "d3", "text": "late", "at": 49.0, "pinned": true }));
        v["charter"] = json!("Ship it well");
        v["stamps"]["charter"] = json!(110.5);
        o.board = serde_json::from_value(v).unwrap();

        let l = again(&o, &c, &b, &[], &[]);
        assert!(l.choices.is_empty(), "{:?}", l.choices);
        put(&mut c, &l);
        assert_eq!(get(&mut c, "w-1").status, "done");
        assert_eq!(get(&mut c, "w-9").blocks, [item_id("new00001", "w-1")]);
        assert_eq!((c.files.len(), c.files[0].sha.as_str()), (1, "s2"));
        assert!(matches!(&c.rows[..], [Row::Use(u)] if u.version == 2));
        let board = serde_json::to_value(&c.board).unwrap();
        assert_eq!(board["charter"], "Ship it well");
        assert_eq!(board["decisions"].as_array().unwrap().len(), 2);

        // Another machine, or this one again.
        let l2 = again(&o, &c, &b, &[], &[]);
        assert!(l2.nothing() && l2.choices.is_empty(), "{:?}", l2.choices);

        // Someone goes on with it in the copy. It isn't late again.
        edit(get(&mut c, "w-1"), "status", "open", 600.0);
        let l3 = again(&o, &c, &b, &l.done, &[]);
        assert!(l3.nothing() && l3.choices.is_empty(), "{:?}", l3.choices);
    }

    #[test]
    fn a_late_note_goes_at_the_end() {
        let (mut o, mut c, b) = start();
        edit(
            get(&mut o, "w-1"),
            "body",
            "first\n\n**ana:** half done",
            100.5,
        );
        edit(
            get(&mut c, "w-1"),
            "body",
            "first\n\n**bo:** I'm on it",
            600.0,
        );
        let l = again(&o, &c, &b, &[], &[]);
        assert!(l.choices.is_empty());
        put(&mut c, &l);
        let want = "first\n\n**bo:** I'm on it\n\n**ana:** half done";
        assert_eq!(get(&mut c, "w-1").body, want);
        // Another machine that doesn't know it was carried.
        let l = again(&o, &c, &b, &[], &[]);
        put(&mut c, &l);
        assert_eq!(get(&mut c, "w-1").body, want);
    }

    #[test]
    fn a_note_is_there_only_as_whole_lines() {
        assert!(has_lines("a\n\ndone\n\nb", "done"));
        assert!(has_lines("done", "done"));
        assert!(!has_lines("half done", "done"));
        assert!(!has_lines("done with it\nundone", "done"));

        let (mut o, mut c, b) = start();
        edit(get(&mut o, "w-1"), "body", "first\n\ndone", 100.5);
        edit(get(&mut c, "w-1"), "body", "first\n\nhalf done", 600.0);
        let l = again(&o, &c, &b, &[], &[]);
        put(&mut c, &l);
        assert_eq!(get(&mut c, "w-1").body, "first\n\nhalf done\n\ndone");

        // More words on the last line aren't a note.
        let (mut o, mut c, b) = start();
        edit(get(&mut o, "w-1"), "body", "first of all", 100.5);
        edit(get(&mut c, "w-1"), "body", "first\n\nmine", 600.0);
        let l = again(&o, &c, &b, &[], &[]);
        assert!(l.nothing());
        assert_eq!(l.choices[0].what, "item_text");
    }

    #[test]
    fn a_text_that_somebody_cleared_stays_cleared() {
        let late = |cleared_at: f64| {
            let (mut o, mut c, b) = start();
            let was = o.board.as_mut().unwrap();
            was.charter = Some(json!("late"));
            was.stamps.as_mut().unwrap()["charter"] = json!(101.0);
            let copy = c.board.as_mut().unwrap();
            copy.charter = None;
            copy.stamps.as_mut().unwrap()["charter"] = json!(cleared_at);
            again(&o, &c, &b, &[], &[])
        };
        // In the copy since the join, which was at 500: a person decides.
        let l = late(600.0);
        assert!(l.fields.is_empty());
        assert_eq!(l.choices[0].what, "brief");
        // From when the copy was made: nobody wrote it.
        let l = late(400.0);
        assert!(l.choices.is_empty());
        assert_eq!(l.fields[0].0, "charter");
    }

    #[test]
    fn a_person_chooses_when_both_changed() {
        let (mut o, mut c, b) = start();
        edit(get(&mut o, "w-1"), "status", "done", 100.5);
        edit(get(&mut o, "w-2"), "body", "rewritten", 101.5);
        edit(get(&mut c, "w-1"), "status", "blocked", 600.0);
        edit(get(&mut c, "w-2"), "body", "rewritten there", 600.0);
        (o.files[0].rev, o.files[0].sha) = ("r2".into(), "s2".into());
        (c.files[0].rev, c.files[0].sha) = ("r3".into(), "s3".into());
        c.files[0].ancestors = vec!["r1".into()];
        let l = again(&o, &c, &b, &[], &[]);
        assert!(l.nothing());
        let what: Vec<_> = l.choices.iter().map(|x| x.what).collect();
        assert_eq!(what, ["item_state", "item_text", "file"]);

        let keys: Vec<String> = l.choices.iter().map(|x| x.key.clone()).collect();
        let kept = again(&o, &c, &b, &keys, &[]);
        assert!(
            kept.nothing() && kept.choices.is_empty(),
            "the copy keeps its own"
        );

        let l = again(&o, &c, &b, &[], &keys);
        assert!(l.choices.is_empty());
        put(&mut c, &l);
        assert_eq!(get(&mut c, "w-1").status, "done");
        assert_eq!(
            get(&mut c, "w-1").stamps["status"],
            900.0,
            "later than the copy's own"
        );
        assert_eq!(get(&mut c, "w-2").body, "rewritten");
        assert_eq!(c.files[0].sha, "s2");
        assert_eq!(c.files[0].ancestors, ["r3", "r2", "r1"]);

        // A later change asks again.
        edit(get(&mut o, "w-1"), "status", "open", 100.7);
        assert_eq!(again(&o, &c, &b, &keys, &[]).choices.len(), 1);
    }

    #[test]
    fn what_was_deleted_stays_away() {
        let (mut o, mut c, b) = start();
        edit(get(&mut o, "w-3"), "title", "still gone", 102.5);
        assert!(again(&o, &c, &b, &[], &[]).nothing());
        // Deleted late, and brought back late.
        let w = get(&mut o, "w-3");
        w.deleted = false;
        crate::work::touch(w, &["deleted"], 103.0);
        let w = get(&mut o, "w-2");
        w.deleted = true;
        crate::work::touch(w, &["deleted"], 103.0);
        let l = again(&o, &c, &b, &[], &[]);
        put(&mut c, &l);
        assert!(!get(&mut c, "w-3").deleted);
        assert!(get(&mut c, "w-2").deleted);
    }

    fn say(n: &std::sync::Arc<crate::node::NodeInner>, state: &str) {
        let o = Out {
            id: OUT.into(),
            state: state.into(),
            org: "Acme".into(),
            edited: n.store.hlc_now(),
            ..Default::default()
        };
        crate::boards::put_back(n, &json!({ "id": "p", "joins": [o] })).unwrap();
    }

    #[tokio::test]
    async fn a_project_that_joins_takes_no_change_here_and_still_merges() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let n = &node.inner;
        let find = || crate::boards::find(n, "p").unwrap();
        crate::boards::patch_and_notify(n, &json!({ "id": "p", "name": "P" })).unwrap();
        assert!(
            !serde_json::to_string(&find()).unwrap().contains("joins"),
            "a node that doesn't know the field reads the same record"
        );
        let w = item("w-1", 100.0, json!({ "project": "p" }));
        crate::work::save(n, &w).unwrap();
        // A console can't say that a project joined.
        crate::boards::patch_and_notify(
            n,
            &json!({ "id": "p", "joins": [{ "id": "out", "state": "joined" }] }),
        )
        .unwrap();
        assert!(find().joins.is_none());

        say(n, "joining");
        let e = crate::work::save(n, &w).unwrap_err().to_string();
        assert!(e.contains("is joining Acme"), "{e}");
        assert!(crate::projfiles::write(n, "p", "a.md", b"a", "x").is_err());
        assert!(crate::boards::patch_and_notify(n, &json!({ "id": "p", "charter": "x" })).is_err());
        assert!(
            crate::boards::patch_and_notify(n, &json!({ "id": "p", "deleted": true })).is_err()
        );
        assert!(crate::boards::patch_and_notify(
            n,
            &json!({ "id": "p", "layout": { "kind": "empty", "id": "e9" } })
        )
        .is_ok());
        // What a machine sends that hadn't heard of it.
        let mut late = n.store.work_item("w-1").unwrap().unwrap();
        edit(&mut late, "title", "late", 101.0);
        assert!(crate::work::merge_incoming(n, &late));
        let mut b = find();
        b.charter = Some(json!("late"));
        b.stamps.as_mut().unwrap()["charter"] = json!(n.store.hlc_now());
        b.joins = None;
        assert!(crate::boards::upsert_and_notify(n, &b).unwrap());
        assert_eq!(find().charter, Some(json!("late")));
        assert!(out(&find()).is_some(), "an older record doesn't end it");

        say(n, "undone");
        assert!(out(&find()).is_none());
        crate::projfiles::write(n, "p", "a.md", b"a", "x").unwrap();
        assert!(crate::projfiles::delete(n, "p", "a.md", "x").is_ok());
        say(n, "joined");
        let e = crate::projfiles::write(n, "p", "b.md", b"a", "x").unwrap_err();
        assert!(e.to_string().contains("joined Acme"), "{e}");
        assert!(away(n).contains("p"));
    }
}
