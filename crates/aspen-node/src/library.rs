//! Libraries of standards (w-da84; docs/STANDARDS.md, project proposals
//! 2026-12-P and 2026-12-R).
//!
//! A library is a project whose settings say `kind: "library"`. Its
//! standards are rows in `project_standards`, and so is the record, on any
//! other project, of the standards it uses. The table is a part of a
//! project like its work and its files: it syncs to the project's holders,
//! and each row from a peer is judged again here.
//!
//! - A **draft** is being written. In an organization's library it goes
//!   only to those who publish there and to its author, because it holds
//!   real files that nobody has looked at yet.
//! - A **version** never changes once it's published, except that it can be
//!   withdrawn, and that someone can say they built it.
//! - A **use** is a project's own copy of one version: which, its hash, its
//!   files, and what the project decided about a later one. The files are
//!   the project's own blobs, because its other holders may not hold the
//!   library.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use aspen_wire::standard::{self, Files};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::authz::{Cap, MergeGate};
use crate::caller::By;
use crate::catalog::{self, Asked, Catalogs, Says};
use crate::collections::Copy;
use crate::node::NodeInner;
use crate::projfiles;
use crate::store::Board;

/// What `settings.kind` says on a library.
pub const KIND: &str = "library";
/// A draft's states: seen in a project, asked for by a person, written,
/// accepted by a person, or not wanted (so it isn't suggested again).
pub const STATES: &[&str] = &["found", "wanted", "draft", "accepted", "skipped"];
/// What a [`Note`] can be.
pub const NOTES: &[&str] = &["question", "decision", "fault"];
/// What a project decides about a new version.
pub const WORDS: &[&str] = &["taken", "later", "differs"];
const TEXT_MAX: usize = 4000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileRef {
    pub path: String,
    pub sha: String,
    pub size: u64,
    /// Where it was copied from, when it was: `repository@commit:path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

/// Someone's word on it, with who and when.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Mark {
    pub at: f64,
    pub by: By,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Version {
    pub library: String,
    pub name: String,
    pub version: u32,
    pub hash: String,
    pub title: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goes_with: Vec<String>,
    pub files: Vec<FileRef>,
    /// What changed, and why.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    pub at: f64,
    pub by: By,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawn: Option<Mark>,
    /// Someone built a project from it. Without this, it's only copied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built: Option<Mark>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Draft {
    pub library: String,
    pub id: String,
    /// The standard's name: a new one's, or one the library has.
    pub name: String,
    #[serde(default)]
    pub title: String,
    /// One line on it, before it has a text of its own.
    #[serde(default)]
    pub description: String,
    pub state: String,
    #[serde(default)]
    pub files: Vec<FileRef>,
    pub at: f64,
    pub edited: f64,
    /// Who made it, and who changed it last.
    pub by: By,
    pub edited_by: By,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Review {
    /// The version it's about.
    pub version: u32,
    pub word: String,
    pub at: f64,
    pub by: By,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// With `later`: when to ask again (epoch seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Use {
    pub project: String,
    pub library: String,
    pub library_name: String,
    pub name: String,
    pub version: u32,
    pub hash: String,
    pub title: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goes_with: Vec<String>,
    pub files: Vec<FileRef>,
    pub at: f64,
    pub by: By,
    pub edited: f64,
    pub edited_by: By,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed: Option<Review>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

/// A project that the library's agents read while they harvest it
/// (sources.rs).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Source {
    pub library: String,
    pub project: String,
    /// The project's name when it was added, for a node that doesn't hold it.
    pub name: String,
    /// What the person said about it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The agents of the project that the person picked for side copies, by
    /// full address. None: they didn't pick yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ask: Vec<String>,
    pub at: f64,
    pub by: By,
    pub edited: f64,
    pub edited_by: By,
    /// When an agent of the library last read something there. It has its
    /// own stamp, so a late one never brings back a source that was removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at: Option<f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

/// Something about the library that isn't a standard, for its stewards: a
/// question for them, a decision they made, or a fault that the librarian
/// saw in a source. The conversation is compacted; this isn't.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Note {
    pub library: String,
    pub id: String,
    /// One of [`NOTES`].
    pub what: String,
    pub text: String,
    /// With a question: answers to pick from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// The standards it's about, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub touches: Vec<String>,
    /// With a fault: the source project it's in, by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub at: f64,
    pub by: By,
    /// The agent that wrote it, by its address. None: a person did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Answer>,
    /// The standards that were looked at again since it was decided.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub looked: Vec<String>,
    /// With a fault: the work item it became in that project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<String>,
    pub edited: f64,
    pub edited_by: By,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Answer {
    pub text: String,
    pub at: f64,
    pub by: By,
    /// The agent that wrote down what the person said to it. None: the
    /// person answered in the console.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

impl Note {
    /// It says how something is to be done.
    pub fn decided(&self) -> bool {
        !self.deleted
            && (self.what == "decision" || (self.what == "question" && self.answer.is_some()))
    }
    /// Whether the standard `name` still has to be looked at because of it.
    pub fn asks_to_look(&self, name: &str) -> bool {
        let has = |l: &[String]| l.iter().any(|n| n == name);
        self.decided() && has(&self.touches) && !has(&self.looked)
    }
}

/// Where the files of a published version came from, for the stewards. The
/// version itself doesn't say: it goes to every project that uses it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Origin {
    pub library: String,
    pub name: String,
    pub version: u32,
    /// Path → `repository@commit:path`.
    pub from: BTreeMap<String, String>,
    pub at: f64,
    pub by: By,
}

/// A project's answer to a pattern its organization requires, when it
/// doesn't use it (required.rs).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WhyNot {
    pub project: String,
    pub library: String,
    pub name: String,
    /// Why not. It stays in the project: a library's page shows that there
    /// is an answer, and not what it says.
    pub note: String,
    pub edited: f64,
    pub edited_by: By,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

/// The order in which the librarian would write a library's standards, and
/// would have a person read them, because one builds on another. One for
/// the library; the latest stands.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Order {
    pub library: String,
    /// The standards by name, first to last. One that isn't here has no
    /// place yet.
    pub names: Vec<String>,
    pub at: f64,
    pub by: By,
    /// The agent that gave it, by its address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// A row of `project_standards`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Row {
    Version(Version),
    Draft(Draft),
    Use(Use),
    Source(Source),
    Note(Note),
    Origin(Origin),
    WhyNot(WhyNot),
    Order(Order),
}

impl Row {
    /// The project it belongs to: a library, or the one that uses it.
    pub fn project(&self) -> &str {
        match self {
            Row::Version(v) => &v.library,
            Row::Draft(d) => &d.library,
            Row::Use(u) => &u.project,
            Row::Source(s) => &s.library,
            Row::Note(n) => &n.library,
            Row::Origin(o) => &o.library,
            Row::WhyNot(a) => &a.project,
            Row::Order(o) => &o.library,
        }
    }
    pub fn id(&self) -> String {
        match self {
            Row::Version(v) => version_id(&v.name, v.version),
            Row::Draft(d) => format!("d/{}", d.id),
            Row::Use(u) => use_id(&u.library, &u.name),
            Row::Source(s) => source_id(&s.project),
            Row::Note(n) => format!("n/{}", n.id),
            Row::Origin(o) => format!("o/{}", version_id(&o.name, o.version)),
            Row::WhyNot(a) => answer_id(&a.library, &a.name),
            Row::Order(_) => ORDER_ID.into(),
        }
    }
    pub fn files(&self) -> &[FileRef] {
        match self {
            Row::Version(v) => &v.files,
            Row::Draft(d) if !d.deleted => &d.files,
            Row::Use(u) if !u.removed => &u.files,
            _ => &[],
        }
    }
    /// Its latest stamp.
    pub fn stamp(&self) -> f64 {
        match self {
            Row::Version(v) => [&v.withdrawn, &v.built]
                .into_iter()
                .flatten()
                .fold(v.at, |m, x| m.max(x.at)),
            Row::Draft(d) => d.edited,
            Row::Use(u) => u.edited,
            Row::Source(s) => s.edited.max(s.read_at.unwrap_or(0.0)),
            Row::Note(n) => n.edited.max(n.answer.as_ref().map_or(0.0, |a| a.at)),
            Row::Origin(o) => o.at,
            Row::WhyNot(a) => a.edited,
            Row::Order(o) => o.at,
        }
    }
    /// The node its latest version was made on.
    pub fn node(&self) -> &str {
        match self {
            Row::Version(v) => &v.by.node,
            Row::Draft(d) => &d.edited_by.node,
            Row::Use(u) => &u.edited_by.node,
            Row::Source(s) => &s.edited_by.node,
            Row::Note(n) => &n.edited_by.node,
            Row::Origin(o) => &o.by.node,
            Row::WhyNot(a) => &a.edited_by.node,
            Row::Order(o) => &o.by.node,
        }
    }
    /// Whether what it says about its files holds together. A row from a
    /// peer that fails this isn't kept.
    pub fn sound(&self) -> bool {
        let files = |l: &[FileRef]| {
            l.len() <= standard::FILES_MAX
                && l.iter().map(|f| f.size).sum::<u64>() <= standard::FOLDER_MAX as u64
                && l.iter().all(|f| {
                    standard::path_ok(&f.path).is_ok()
                        && f.sha.len() == 64
                        && f.sha
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
        };
        match self {
            Row::Version(v) => {
                standard::name_ok(&v.name)
                    && v.version > 0
                    && files(&v.files)
                    && hash_of(&v.files) == v.hash
            }
            Row::Draft(d) => {
                files(&d.files) && STATES.contains(&d.state.as_str()) && d.name.len() <= 200
            }
            Row::Use(u) => {
                standard::name_ok(&u.name)
                    && (u.removed || (files(&u.files) && hash_of(&u.files) == u.hash))
            }
            Row::Source(s) => {
                !s.project.is_empty()
                    && s.project != s.library
                    && s.note.len() <= NOTE_MAX
                    && asks(&s.ask)
            }
            Row::Note(n) => {
                NOTES.contains(&n.what.as_str())
                    && n.text.len() <= NOTE_MAX
                    && n.answer.as_ref().is_none_or(|a| a.text.len() <= NOTE_MAX)
                    && n.choices.len() <= LIST_MAX
                    && n.touches.len().max(n.looked.len()) <= standard::FILES_MAX
            }
            Row::Origin(o) => standard::name_ok(&o.name) && o.from.len() <= standard::FILES_MAX,
            Row::WhyNot(a) => standard::name_ok(&a.name) && a.note.len() <= NOTE_MAX,
            Row::Order(o) => {
                o.names.len() <= ORDER_MAX && o.names.iter().all(|n| standard::name_ok(n))
            }
        }
    }
}

/// The longest note, in bytes, and the most choices a question has.
const NOTE_MAX: usize = 4000;
const LIST_MAX: usize = 8;
/// The most standards an order holds.
const ORDER_MAX: usize = 1000;
const ORDER_ID: &str = "order";

fn version_id(name: &str, version: u32) -> String {
    format!("v/{name}/{version:06}")
}
fn use_id(library: &str, name: &str) -> String {
    format!("u/{library}/{name}")
}
fn answer_id(library: &str, name: &str) -> String {
    format!("a/{library}/{name}")
}
fn source_id(project: &str) -> String {
    format!("s/{project}")
}
pub(crate) fn hash_of(files: &[FileRef]) -> String {
    standard::hash_of(files.iter().map(|f| (f.path.as_str(), f.sha.as_str())))
}

pub fn is_library(b: &Board) -> bool {
    b.settings
        .as_ref()
        .and_then(|s| s.get("kind"))
        .and_then(|k| k.as_str())
        == Some(KIND)
}

// ------------------------------------------------------------------- merging

/// What a held row and one from a peer make. `None`: keep the held one.
///
/// Two versions with one number, published apart, can't both stand: the
/// earlier one does, on every node. [`merge_incoming`] keeps the other as a
/// draft where it was made.
pub fn merge(cur: &Row, inc: &Row) -> Option<Row> {
    let next = match (cur, inc) {
        (Row::Version(a), Row::Version(b)) if a.hash == b.hash => {
            let mut m = if (b.at, &b.by.node) < (a.at, &a.by.node) {
                b.clone()
            } else {
                a.clone()
            };
            // Withdrawn stays withdrawn: the first word counts. Built: the
            // latest.
            m.withdrawn = earlier(&a.withdrawn, &b.withdrawn);
            m.built = later(&a.built, &b.built);
            Row::Version(m)
        }
        (Row::Version(a), Row::Version(b)) => {
            if (b.at, &b.hash) < (a.at, &a.hash) {
                inc.clone()
            } else {
                return None;
            }
        }
        (Row::Note(a), Row::Note(b)) => {
            let text = |n: &Note| serde_json::to_string(n).unwrap_or_default();
            let (new, old) = if b.edited > a.edited || (b.edited == a.edited && text(b) > text(a)) {
                (b, a)
            } else {
                (a, b)
            };
            // An answer given on one node, and the librarian's marks made on
            // another, both count. The marks are about one answer.
            let mut m = new.clone();
            if new.answer != old.answer {
                let at = |n: &Note| n.answer.as_ref().map_or(0.0, |a| a.at);
                if at(old) > at(new) {
                    m.answer = old.answer.clone();
                    m.looked = old.looked.clone();
                }
            } else {
                m.looked.extend(old.looked.iter().cloned());
                m.looked.sort();
                m.looked.dedup();
            }
            Row::Note(m)
        }
        (Row::Source(a), Row::Source(b)) => {
            let text = |s: &Source| serde_json::to_string(s).unwrap_or_default();
            let mut m = if b.edited > a.edited || (b.edited == a.edited && text(b) > text(a)) {
                b.clone()
            } else {
                a.clone()
            };
            m.read_at = [a.read_at, b.read_at]
                .into_iter()
                .flatten()
                .max_by(f64::total_cmp);
            Row::Source(m)
        }
        _ => {
            let text = |r: &Row| serde_json::to_string(r).unwrap_or_default();
            if inc.stamp() > cur.stamp() || (inc.stamp() == cur.stamp() && text(inc) > text(cur)) {
                inc.clone()
            } else {
                return None;
            }
        }
    };
    (next != *cur).then_some(next)
}

fn earlier(a: &Option<Mark>, b: &Option<Mark>) -> Option<Mark> {
    match (a, b) {
        (Some(x), Some(y)) => Some(if y.at < x.at { y } else { x }.clone()),
        (x, y) => x.clone().or_else(|| y.clone()),
    }
}
fn later(a: &Option<Mark>, b: &Option<Mark>) -> Option<Mark> {
    match (a, b) {
        (Some(x), Some(y)) => Some(if y.at > x.at { y } else { x }.clone()),
        (x, y) => x.clone().or_else(|| y.clone()),
    }
}

/// Whether the peer behind `gate` may make this change.
pub fn may_write(gate: &MergeGate, cur: Option<&Row>, inc: &Row) -> bool {
    if gate.trusted() || gate.home_of(inc.project()) {
        return true;
    }
    let p = inc.project();
    let admin = || gate.may(p, Cap::ProjectAdmin);
    match inc {
        Row::Version(_)
        | Row::Source(_)
        | Row::Note(_)
        | Row::Origin(_)
        | Row::WhyNot(_)
        | Row::Order(_) => admin(),
        Row::Draft(d) => {
            let author = match cur {
                Some(Row::Draft(c)) => &c.by,
                _ => &d.by,
            };
            (gate.may(p, Cap::MemoryWrite) && gate.is_person(&author.person)) || admin()
        }
        Row::Use(u) => {
            admin()
                || (gate.may(p, Cap::WorkWrite)
                    && matches!(cur, Some(Row::Use(c)) if only_reviewed(c, u)))
        }
    }
}

/// A change to a use that brings nothing new to the project: a review that
/// says `later` or `differs`.
fn only_reviewed(a: &Use, b: &Use) -> bool {
    let bare = |u: &Use| Use {
        reviewed: None,
        edited: 0.0,
        edited_by: By::default(),
        ..u.clone()
    };
    bare(a) == bare(b) && b.reviewed.as_ref().is_some_and(|r| r.word != "taken")
}

/// Whether the peer may have this row (see the module's text on drafts).
pub fn may_have(gate: &MergeGate, r: &Row) -> bool {
    match r {
        Row::Draft(d) => {
            gate.trusted()
                || gate.home_of(&d.library)
                || gate.may(&d.library, Cap::ProjectAdmin)
                || gate.is_person(&d.by.person)
        }
        // It names a project that not every reader of the library may know.
        Row::Source(s) => {
            gate.trusted()
                || gate.home_of(&s.library)
                || gate.may(&s.library, Cap::ProjectAdmin)
                || gate.is_person(&s.by.person)
        }
        // An order names the drafts too.
        Row::Note(Note { library, .. })
        | Row::Origin(Origin { library, .. })
        | Row::Order(Order { library, .. }) => {
            gate.trusted() || gate.home_of(library) || gate.may(library, Cap::ProjectAdmin)
        }
        _ => true,
    }
}

/// Merge a peer's row: `None` when it's refused, else whether anything
/// changed.
pub fn merge_incoming(inner: &Arc<NodeInner>, gate: &MergeGate, inc: &Row) -> Option<bool> {
    let (project, id) = (inc.project().to_owned(), inc.id());
    let cur = inner.store.standard_row(&project, &id).ok().flatten();
    if cur.as_ref() == Some(inc) {
        return Some(false);
    }
    let gate = &gate.about(inner, &project);
    if !inc.sound() || !gate.fresh(inc.stamp()) || !may_write(gate, cur.as_ref(), inc) {
        return None;
    }
    let next = match &cur {
        None => inc.clone(),
        Some(c) => match by_catalog(inner, c, inc).unwrap_or_else(|| merge(c, inc)) {
            Some(n) => n,
            None => return Some(false),
        },
    };
    if let (Some(Row::Version(lost)), Row::Version(won)) = (&cur, &next) {
        if lost.hash != won.hash && lost.by.node == inner.node_name() {
            keep_lost(inner, lost, won);
        }
    }
    match inner.store.put_standard_row(&next) {
        Ok(()) => {
            crate::standards::tell(inner, cur.as_ref(), &next);
            crate::joining::poke(&project);
            projfiles::wake();
            Some(true)
        }
        Err(e) => {
            tracing::warn!(project, id, error = %e, "a library row wasn't kept");
            Some(false)
        }
    }
}

/// Of two versions with one number, the one that the organization's catalog
/// lists stands, whichever came first. `None`: no catalog decides it.
fn by_catalog(inner: &NodeInner, cur: &Row, inc: &Row) -> Option<Option<Row>> {
    let (Row::Version(a), Row::Version(b)) = (cur, inc) else {
        return None;
    };
    if a.hash == b.hash {
        return None;
    }
    let (c, mesh) = (Catalogs::load(inner), catalog::mesh_of(inner, &a.library));
    let says = |v: &Version| c.says(&mesh, &v.library, &v.name, v.version, &v.hash);
    let known = |s| matches!(s, Some(Says::Listed | Says::Withdrawn));
    match (known(says(a)), known(says(b))) {
        (true, _) => Some(None),
        (_, true) => Some(Some(inc.clone())),
        _ => None,
    }
}

/// This node published a version, and someone else had published another
/// with its number earlier. Theirs stands; ours becomes a draft.
fn keep_lost(inner: &Arc<NodeInner>, lost: &Version, won: &Version) {
    let now = inner.store.hlc_now();
    let d = Draft {
        library: lost.library.clone(),
        id: new_id(),
        name: lost.name.clone(),
        title: lost.title.clone(),
        description: lost.description.clone(),
        state: "accepted".into(),
        files: lost.files.clone(),
        at: now,
        edited: now,
        by: lost.by.clone(),
        edited_by: lost.by.clone(),
        deleted: false,
    };
    let _ = inner.store.put_standard_row(&Row::Draft(d));
    tracing::warn!(library = %lost.library, name = %lost.name, version = lost.version, "two versions were published apart; the other stands and ours is a draft again");
    let _ = inner.store.record_event(
        "node",
        "library_version_clash",
        json!({ "library": lost.library, "name": lost.name, "version": lost.version, "stands": won.by }),
    );
}

pub(crate) fn new_id() -> String {
    aspen_wire::random::<4>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// -------------------------------------------------------------------- reading

/// A library's standard: its versions, newest first.
pub(crate) fn versions(rows: &[Row]) -> BTreeMap<String, Vec<&Version>> {
    let mut m: BTreeMap<String, Vec<&Version>> = BTreeMap::new();
    for r in rows {
        if let Row::Version(v) = r {
            m.entry(v.name.clone()).or_default().push(v);
        }
    }
    for l in m.values_mut() {
        l.sort_by_key(|v| std::cmp::Reverse(v.version));
    }
    m
}

/// The newest version that isn't withdrawn, whatever a catalog says: what
/// the library itself works from.
pub fn newest(inner: &NodeInner, library: &str, name: &str) -> Option<Version> {
    let rows = inner.store.standard_rows(Some(library)).ok()?;
    versions(&rows)
        .remove(name)?
        .into_iter()
        .find(|v| v.withdrawn.is_none())
        .cloned()
}

/// The newest version a project may use: in an organization's library, one
/// that its catalog lists.
pub fn newest_for_use(inner: &NodeInner, library: &str, name: &str) -> Option<Version> {
    let rows = inner.store.standard_rows(Some(library)).ok()?;
    let (c, mesh) = (Catalogs::load(inner), catalog::mesh_of(inner, library));
    versions(&rows)
        .remove(name)?
        .into_iter()
        .find(|v| v.withdrawn.is_none() && c.allows(&mesh, v))
        .cloned()
}

/// The libraries this node holds, for whoever asks.
pub fn list(inner: &Arc<NodeInner>) -> Vec<Value> {
    inner
        .store
        .boards(false)
        .unwrap_or_default()
        .into_iter()
        .filter(is_library)
        .filter(|b| crate::authz::may_read_project(inner, &b.id))
        .map(|b| {
            let rows = shown(inner, &b.id);
            let librarian = crate::librarian::theirs(inner, &b);
            let drafts = |st: &str| {
                rows.iter()
                    .filter(|r| matches!(r, Row::Draft(d) if !d.deleted && d.state == st))
                    .count()
            };
            json!({
                "id": b.id, "name": b.name, "about": b.charter, "mesh": b.mesh, "librarian": librarian,
                // The original of one that joined an organization.
                "joined": crate::join::out(&b).filter(|o| o.state == "joined").map(|o| o.org),
                "standards": versions(&rows).len(),
                "found": drafts("found"), "wanted": drafts("wanted"), "drafts": drafts("draft"), "accepted": drafts("accepted"),
                "used_by": used_by(inner, &b.id).len(),
                "questions": rows
                    .iter()
                    .filter(|r| matches!(r, Row::Note(n) if n.what == "question" && n.answer.is_none()))
                    .count(),
            })
        })
        .collect()
}

/// The projects this node holds that use something from a library.
fn used_by(inner: &NodeInner, library: &str) -> Vec<Use> {
    inner
        .store
        .standard_rows(None)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| match r {
            Row::Use(u) if !u.removed && u.library == library => Some(u),
            _ => None,
        })
        .collect()
}

/// Who makes a change to project `id`, as its mesh knows them.
fn by_on(inner: &NodeInner, id: &str) -> By {
    match crate::boards::project_mesh(inner, id) {
        Some(mesh) => crate::caller::by_in(inner, &mesh),
        None => crate::caller::by(inner),
    }
}

/// Whether `by` is `me`, also in a row this node wrote before w-eb1b, which
/// has the person's key in the primary mesh.
fn is_by(inner: &NodeInner, by: &By, me: &By) -> bool {
    by.person == me.person
        || (by.node == inner.node_name() && by.person == crate::caller::by(inner).person)
}

/// A project's rows that the caller may see.
pub(crate) fn shown(inner: &Arc<NodeInner>, project: &str) -> Vec<Row> {
    let mut rows = inner.store.standard_rows(Some(project)).unwrap_or_default();
    if rows
        .iter()
        .any(|r| !matches!(r, Row::Version(_) | Row::Use(_) | Row::WhyNot(_)))
    {
        let me = by_on(inner, project);
        let admin = may(inner, project, Cap::ProjectAdmin).is_ok();
        rows.retain(|r| match r {
            Row::Draft(d) => !d.deleted && (admin || is_by(inner, &d.by, &me)),
            Row::Source(s) => !s.removed && (admin || is_by(inner, &s.by, &me)),
            Row::Note(n) => !n.deleted && admin,
            Row::Origin(_) | Row::Order(_) => admin,
            _ => true,
        });
    }
    rows
}

pub(crate) fn may(inner: &NodeInner, project: &str, cap: Cap) -> Result<()> {
    let c = crate::caller::current().unwrap_or_else(|| crate::caller::local(inner));
    crate::authz::allowed_about(
        inner,
        crate::authz::ctl_need(cap),
        &c,
        &crate::authz::About::project(project),
    )
    .map_err(|e| anyhow!("{e}"))
}

pub(crate) fn board(inner: &NodeInner, id: &str) -> Result<Board> {
    inner
        .store
        .boards(false)?
        .into_iter()
        .find(|b| b.id == id)
        .ok_or_else(|| anyhow!("no project {id:?} here"))
}

fn library(inner: &NodeInner, id: &str) -> Result<Board> {
    let b = board(inner, id)?;
    if !is_library(&b) {
        bail!("\u{201c}{}\u{201d} is a project, not a library", b.name);
    }
    Ok(b)
}

/// A project's standards: a library's own, or the ones a project uses.
pub fn overview(inner: &Arc<NodeInner>, project: &str) -> Result<Value> {
    let b = board(inner, project)?;
    let rows = shown(inner, project);
    if is_library(&b) {
        let notes: Vec<&Note> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Note(n) => Some(n),
                _ => None,
            })
            .collect();
        let look = |name: &str| notes.iter().any(|n| n.asks_to_look(name));
        let (c, mesh) = (Catalogs::load(inner), catalog::mesh_of(inner, project));
        let standards: Vec<Value> = versions(&rows)
            .into_iter()
            .map(|(name, vs)| {
                let latest = vs.iter().find(|v| v.withdrawn.is_none());
                let vs: Vec<Value> = vs
                    .iter()
                    .map(|v| {
                        let mut j = json!(v);
                        let says = c.says(&mesh, project, &v.name, v.version, &v.hash);
                        if let Some(w) = catalog::word(says) {
                            j["catalog"] = json!(w);
                        }
                        j
                    })
                    .collect();
                json!({ "name": name, "latest": latest, "versions": vs, "look": look(&name) })
            })
            .collect();
        let drafts: Vec<Value> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Draft(d) => {
                    let mut v = json!(d);
                    v["look"] = json!(look(&d.name));
                    if !d.files.is_empty() {
                        v["check"] = check(inner, &d.library, &d.files);
                    }
                    Some(v)
                }
                _ => None,
            })
            .collect();
        // The note stays in the project that wrote it.
        let uses: Vec<Value> = used_by(inner, project)
            .into_iter()
            .filter(|u| crate::authz::may_read_project(inner, &u.project))
            .map(|u| {
                json!({
                    "project": u.project,
                    "project_name": board(inner, &u.project).map(|b| b.name).unwrap_or_default(),
                    "name": u.name, "version": u.version,
                    "reviewed": u.reviewed.map(|r| json!({ "version": r.version, "word": r.word, "at": r.at, "until": r.until })),
                })
            })
            .collect();
        return Ok(json!({
            "library": true, "standards": standards, "drafts": drafts, "uses": uses,
            "sources": crate::sources::shown(inner, &rows), "notes": notes, "order": order(&rows),
            "librarian": crate::librarian::theirs(inner, &b),
            "admin": may(inner, project, Cap::ProjectAdmin).is_ok(),
        }));
    }
    let (c, mesh) = (Catalogs::load(inner), catalog::mesh_of(inner, project));
    let uses: Vec<Value> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Use(u) if !u.removed => {
                let mut v = json!(u);
                if let Some(why) = c.blocks(&mesh, u) {
                    v["blocked"] = json!(why);
                }
                let newer =
                    newest_for_use(inner, &u.library, &u.name).filter(|n| n.version > u.version);
                let now = crate::store::now_epoch();
                v["newer"] = json!(newer.as_ref().map(
                    |n| json!({ "version": n.version, "note": n.note, "at": n.at, "by": n.by })
                ));
                v["to_review"] = json!(newer.as_ref().is_some_and(|n| to_review(u, n, now)));
                // Without the library here, a collection's catalog says it.
                if newer.is_none() {
                    let n = c.in_collection(&mesh, &u.library, &u.name);
                    if let Some(n) = n.filter(|n| *n > u.version) {
                        v["newer"] = json!({ "version": n });
                        v["to_review"] = json!(undecided(u, n, now));
                    }
                }
                Some(v)
            }
            _ => None,
        })
        .collect();
    Ok(json!({
        "library": false, "uses": uses, "required": crate::required::of_project(inner, &b, &rows),
        "admin": may(inner, project, Cap::ProjectAdmin).is_ok(),
    }))
}

/// Whether the project still has to decide about version `n`.
pub fn to_review(u: &Use, n: &Version, now: f64) -> bool {
    undecided(u, n.version, now)
}

pub(crate) fn undecided(u: &Use, version: u32, now: f64) -> bool {
    match &u.reviewed {
        Some(r) if r.version >= version => r.word == "later" && r.until.is_some_and(|t| t <= now),
        _ => version > u.version,
    }
}

/// Which copy of a standard a request is about.
#[derive(Debug, Clone, Deserialize)]
pub struct Which {
    /// In a library: a version of `name` (the newest without `version`), or
    /// a draft by its id. On a project that uses one: `library` and `name`.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: Option<u32>,
    #[serde(default)]
    pub draft: Option<String>,
    #[serde(default)]
    pub library: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
}

fn find(inner: &Arc<NodeInner>, project: &str, w: &Which) -> Result<Row> {
    let rows = shown(inner, project);
    let hit = |r: &&Row| match (r, &w.draft, &w.library) {
        (Row::Draft(d), Some(id), _) => d.id == *id,
        (Row::Use(u), None, Some(l)) => u.library == *l && u.name == w.name && !u.removed,
        (Row::Version(v), None, None) => {
            v.name == w.name && w.version.map_or(v.withdrawn.is_none(), |n| v.version == n)
        }
        _ => false,
    };
    rows.iter()
        .filter(hit)
        .max_by_key(|r| match r {
            Row::Version(v) => v.version,
            _ => 0,
        })
        .cloned()
        .ok_or_else(|| anyhow!("no such standard here"))
}

/// One standard with its text.
pub fn get(inner: &Arc<NodeInner>, project: &str, w: &Which) -> Result<Value> {
    let r = find(inner, project, w)?;
    let mut v = json!(r);
    let text = bytes(inner, project, r.files(), standard::MAIN)
        .map(|b| String::from_utf8_lossy(&b).into_owned());
    v["arriving"] = json!(!all_here(inner, project, r.files()));
    v["text"] = json!(text.ok());
    v["check"] = check(inner, project, r.files());
    Ok(v)
}

/// One file of a standard, as published: its bytes are checked against the
/// row each time.
pub fn file(inner: &Arc<NodeInner>, project: &str, w: &Which) -> Result<Vec<u8>> {
    let r = find(inner, project, w)?;
    let path = w.path.as_deref().unwrap_or(standard::MAIN);
    bytes(inner, project, r.files(), path)
}

pub(crate) fn bytes(
    inner: &NodeInner,
    project: &str,
    files: &[FileRef],
    path: &str,
) -> Result<Vec<u8>> {
    let f = files
        .iter()
        .find(|f| f.path == path)
        .ok_or_else(|| anyhow!("it has no file {path:?}"))?;
    let b = projfiles::read_project_blob(inner, project, &f.sha)
        .map_err(|_| anyhow!("{path} hasn't arrived from the node that has it"))?;
    if projfiles::sha_of(&b) != f.sha {
        bail!("{path} on this node's disk isn't the file that was published");
    }
    Ok(b)
}

fn all_here(inner: &NodeInner, project: &str, files: &[FileRef]) -> bool {
    files
        .iter()
        .all(|f| projfiles::project_has_blob(inner, project, &f.sha))
}

pub(crate) fn load(inner: &NodeInner, project: &str, files: &[FileRef]) -> Result<Files> {
    files
        .iter()
        .map(|f| Ok((f.path.clone(), bytes(inner, project, files, &f.path)?)))
        .collect()
}

/// What reading it says: nothing wrong, what to look at, or why it can't be
/// published.
pub(crate) fn check(inner: &NodeInner, project: &str, files: &[FileRef]) -> Value {
    match load(inner, project, files) {
        Err(e) => json!({ "ok": false, "arriving": true, "reasons": [e.to_string()] }),
        Ok(f) => match standard::read(&f) {
            Ok(s) => json!({ "ok": true, "parts": s.parts, "notes": s.notes, "hash": s.hash }),
            Err(e) => json!({ "ok": false, "newer": e.newer, "reasons": e.reasons }),
        },
    }
}

/// Every blob the rows name: project → the shas.
pub fn blobs(inner: &NodeInner) -> Vec<(String, String, String)> {
    inner
        .store
        .standard_rows(None)
        .unwrap_or_default()
        .iter()
        .flat_map(|r| {
            r.files()
                .iter()
                .map(|f| (r.project().to_owned(), f.sha.clone(), r.node().to_owned()))
        })
        .collect()
}

// -------------------------------------------------------------------- writing

/// Make a library: a project of its own.
pub fn create(
    inner: &Arc<NodeInner>,
    name: &str,
    about: &str,
    mesh: Option<&str>,
) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        bail!("a library needs a name");
    }
    let id = new_id();
    let mut patch = json!({ "id": id, "name": name, "settings": { "kind": KIND } });
    if !about.trim().is_empty() {
        patch["charter"] = json!(cut(about));
    }
    if let Some(m) = mesh {
        patch["mesh"] = json!(m);
    }
    crate::boards::patch_and_notify(inner, &patch)?;
    crate::federation::broadcast_roster(inner);
    Ok(id)
}

fn cut(s: &str) -> String {
    s.trim().chars().take(TEXT_MAX).collect()
}

fn put(inner: &Arc<NodeInner>, r: Row) -> Result<Row> {
    if !r.sound() {
        bail!("that isn't a standard's record");
    }
    if let Some(b) = crate::boards::find(inner, r.project()) {
        crate::join::writable(&b)?;
    }
    let before = inner.store.standard_row(r.project(), &r.id())?;
    inner.store.put_standard_row(&r)?;
    crate::standards::tell(inner, before.as_ref(), &r);
    // Its item, now and not at the next tick.
    crate::standards::tend(inner);
    crate::federation::broadcast_roster(inner);
    Ok(r)
}

/// Keep a folder's bytes as `project`'s own, and name them.
fn keep(inner: &NodeInner, project: &str, files: &Files) -> Result<Vec<FileRef>> {
    files
        .iter()
        .map(|(path, b)| {
            let sha = projfiles::store_blob(inner, b)?;
            inner.store.add_project_blob(project, &sha)?;
            Ok(FileRef {
                path: path.clone(),
                sha,
                size: b.len() as u64,
                from: None,
            })
        })
        .collect()
}

/// A draft to make or change. What isn't given stays.
#[derive(Debug, Default)]
pub struct DraftPatch {
    pub name: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub state: Option<String>,
    /// The whole folder.
    pub files: Option<Files>,
    /// Where files came from, by path.
    pub from: HashMap<String, String>,
}

pub fn save_draft(
    inner: &Arc<NodeInner>,
    lib: &str,
    id: Option<&str>,
    p: DraftPatch,
) -> Result<Draft> {
    library(inner, lib)?;
    let me = by_on(inner, lib);
    let admin = may(inner, lib, Cap::ProjectAdmin);
    let now = inner.store.hlc_now();
    let mut d = match id {
        Some(id) => match inner.store.standard_row(lib, &format!("d/{id}"))? {
            Some(Row::Draft(mut d))
                if !d.deleted && (admin.is_ok() || is_by(inner, &d.by, &me)) =>
            {
                if is_by(inner, &d.by, &me) {
                    d.by = me.clone();
                }
                d
            }
            _ => bail!("no draft {id:?} here"),
        },
        None => Draft {
            library: lib.to_owned(),
            id: new_id(),
            name: String::new(),
            title: String::new(),
            description: String::new(),
            state: "draft".into(),
            files: vec![],
            at: now,
            edited: now,
            by: me.clone(),
            edited_by: me.clone(),
            deleted: false,
        },
    };
    if let Some(st) = p.state {
        if !STATES.contains(&st.as_str()) {
            bail!("a draft's state is one of {}", STATES.join(", "));
        }
        if st == "accepted" {
            // What's accepted is published next: a publisher's word.
            admin?;
        }
        d.state = st;
    }
    if let Some(f) = p.files {
        // The folder's own header names it, when it can be read.
        match standard::read(&f) {
            Ok(s) => {
                d.name = s.header.name;
                d.title = s.title;
                d.description = s.header.description;
            }
            Err(e) if e.newer => bail!("{e}"),
            Err(_) => {}
        }
        let had: HashMap<String, FileRef> =
            d.files.drain(..).map(|f| (f.path.clone(), f)).collect();
        d.files = keep(inner, lib, &f)?;
        for r in &mut d.files {
            r.from = p
                .from
                .get(&r.path)
                .cloned()
                .or_else(|| had.get(&r.path).and_then(|h| h.from.clone()))
                .map(|s| s.chars().take(500).collect());
        }
    }
    for (to, v) in [
        (&mut d.name, p.name),
        (&mut d.title, p.title),
        (&mut d.description, p.description),
    ] {
        if let Some(v) = v {
            *to = v.trim().chars().take(300).collect();
        }
    }
    if !standard::name_ok(&d.name) {
        bail!(
            "a standard's name is lowercase letters, digits, and single hyphens, not {:?}",
            d.name
        );
    }
    d.edited = now;
    d.edited_by = me;
    put(inner, Row::Draft(d.clone()))?;
    Ok(d)
}

pub fn delete_draft(inner: &Arc<NodeInner>, lib: &str, id: &str) -> Result<Draft> {
    // Changing nothing checks who asks.
    let mut d = save_draft(inner, lib, Some(id), DraftPatch::default())?;
    d.deleted = true;
    d.files.clear();
    d.edited = inner.store.hlc_now();
    put(inner, Row::Draft(d.clone()))?;
    Ok(d)
}

/// The librarian's order: names, first to last. Empty: none was given.
pub(crate) fn order(rows: &[Row]) -> &[String] {
    rows.iter()
        .find_map(|r| match r {
            Row::Order(o) => Some(o.names.as_slice()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Put the library's standards in an order, in place of the one it had. No
/// names take the order away.
pub fn save_order(
    inner: &Arc<NodeInner>,
    lib: &str,
    names: Vec<String>,
    agent: Option<&str>,
) -> Result<()> {
    library(inner, lib)?;
    may(inner, lib, Cap::ProjectAdmin)?;
    let rows = shown(inner, lib);
    let have = names_in(&rows);
    let not: Vec<&str> = names
        .iter()
        .filter(|n| !have.contains(n.as_str()))
        .map(String::as_str)
        .collect();
    if !not.is_empty() {
        bail!("the library has nothing called {}", not.join(", "));
    }
    let mut seen = BTreeSet::new();
    if let Some(n) = names.iter().find(|n| !seen.insert(n.as_str())) {
        bail!("{n} is in the order twice");
    }
    put(
        inner,
        Row::Order(Order {
            library: lib.to_owned(),
            names,
            at: inner.store.hlc_now(),
            by: by_on(inner, lib),
            agent: agent.map(str::to_owned),
        }),
    )?;
    Ok(())
}

/// The names of what's in the library, written or not, without what a
/// person didn't want.
pub(crate) fn names_in(rows: &[Row]) -> BTreeSet<&str> {
    rows.iter()
        .filter_map(|r| match r {
            Row::Version(v) => Some(v.name.as_str()),
            Row::Draft(d) if !d.deleted && d.state != "skipped" => Some(d.name.as_str()),
            _ => None,
        })
        .collect()
}

/// Publish a draft as the next version of its standard.
///
/// Also says how it reaches the organization's catalog.
pub fn publish(
    inner: &Arc<NodeInner>,
    lib: &str,
    id: &str,
    note: &str,
) -> Result<(Version, Option<Asked>)> {
    library(inner, lib)?;
    may(inner, lib, Cap::ProjectAdmin)?;
    let Some(Row::Draft(mut d)) = inner.store.standard_row(lib, &format!("d/{id}"))? else {
        bail!("no draft {id:?} here");
    };
    if d.deleted {
        bail!("no draft {id:?} here");
    }
    let files = load(inner, lib, &d.files)?;
    let s = standard::read(&files).map_err(|e| anyhow!("it can't be published yet: {e}"))?;
    // On the librarian's node. The map can have grown since it was saved.
    let left = crate::placeholders::left(&crate::placeholders::map(inner, lib)?, &files);
    if !left.is_empty() {
        bail!(
            "it still has values that the library replaces: {}",
            left.join("; ")
        );
    }
    if s.header.name != d.name {
        bail!(
            "its SKILL.md says {:?}, and the draft is of {:?}",
            s.header.name,
            d.name
        );
    }
    let rows = inner.store.standard_rows(Some(lib))?;
    let have = versions(&rows).remove(&d.name).unwrap_or_default();
    if let Some(v) = have.first().filter(|v| v.hash == s.hash) {
        if v.withdrawn.is_none() {
            bail!("it's the same as version {}", v.version);
        }
    }
    let now = inner.store.hlc_now();
    let v = Version {
        library: lib.to_owned(),
        name: d.name.clone(),
        version: have.first().map_or(1, |v| v.version + 1),
        hash: s.hash,
        title: s.title,
        description: s.header.description,
        goes_with: s.header.goes_with,
        files: d
            .files
            .iter()
            .map(|f| FileRef {
                from: None,
                ..f.clone()
            })
            .collect(),
        note: cut(note),
        at: now,
        by: by_on(inner, lib),
        withdrawn: None,
        built: None,
    };
    let from: BTreeMap<String, String> = d
        .files
        .iter()
        .filter_map(|f| Some((f.path.clone(), f.from.clone()?)))
        .collect();
    if !from.is_empty() {
        put(
            inner,
            Row::Origin(Origin {
                library: lib.to_owned(),
                name: v.name.clone(),
                version: v.version,
                from,
                at: now,
                by: v.by.clone(),
            }),
        )?;
    }
    put(inner, Row::Version(v.clone()))?;
    let asked = catalog::ask(inner, lib, vec![(v.name.clone(), v.version)], vec![])?;
    d.deleted = true;
    d.files.clear();
    d.edited = inner.store.hlc_now();
    d.edited_by = v.by.clone();
    put(inner, Row::Draft(d))?;
    Ok((v, asked))
}

/// Say that no project should start from a version, or that someone built a
/// project from it.
pub fn mark(
    inner: &Arc<NodeInner>,
    lib: &str,
    name: &str,
    version: u32,
    what: &str,
    note: &str,
) -> Result<(Version, Option<Asked>)> {
    library(inner, lib)?;
    may(inner, lib, Cap::ProjectAdmin)?;
    let Some(Row::Version(mut v)) = inner.store.standard_row(lib, &version_id(name, version))?
    else {
        bail!("{name} has no version {version}");
    };
    let m = Mark {
        at: inner.store.hlc_now(),
        by: by_on(inner, lib),
        note: cut(note),
    };
    match what {
        "withdrawn" if v.withdrawn.is_some() => bail!("it's withdrawn already"),
        "withdrawn" => v.withdrawn = Some(m),
        "built" => v.built = Some(m),
        _ => bail!("a version is marked withdrawn or built"),
    }
    put(inner, Row::Version(v.clone()))?;
    let asked = match what {
        "withdrawn" => catalog::ask(inner, lib, vec![], vec![(v.name.clone(), v.version)])?,
        _ => None,
    };
    Ok((v, asked))
}

/// Start using a version of a standard (the newest, without one), or move
/// to another version of it.
pub fn choose(
    inner: &Arc<NodeInner>,
    project: &str,
    lib: &str,
    name: &str,
    version: Option<u32>,
) -> Result<Use> {
    choose_because(inner, project, lib, name, version, "", None)
}

/// [`choose`], for someone whose machine doesn't hold the library: with the
/// copy from the organization's collection (collections.rs).
pub fn choose_with(
    inner: &Arc<NodeInner>,
    project: &str,
    lib: &str,
    name: &str,
    version: Option<u32>,
    copy: Option<Copy>,
) -> Result<Use> {
    choose_because(inner, project, lib, name, version, "", copy)
}

/// Whether the library is here, and whoever asks may read all of it.
pub fn readable(inner: &NodeInner, lib: &str) -> bool {
    library(inner, lib).is_ok() && crate::authz::may_read_project(inner, lib)
}

/// [`choose`], with why, when it answers a new version.
fn choose_because(
    inner: &Arc<NodeInner>,
    project: &str,
    lib: &str,
    name: &str,
    version: Option<u32>,
    note: &str,
    copy: Option<Copy>,
) -> Result<Use> {
    let b = board(inner, project)?;
    if is_library(&b) {
        bail!("a library doesn't use standards; it holds them");
    }
    may(inner, project, Cap::ProjectAdmin)?;
    let (lib_name, mesh) = match &copy {
        Some(c) => (c.library_name.clone(), c.org.clone()),
        None => {
            let l = library(inner, lib)?;
            if !crate::authz::may_read_project(inner, lib) {
                bail!("no project {lib:?} here");
            }
            let mesh = crate::boards::mesh_of(inner, &l);
            (l.name, mesh)
        }
    };
    // Libraries stay in their mesh, and so do their copies.
    if mesh != crate::boards::mesh_of(inner, &b) {
        bail!(
            "\u{201c}{lib_name}\u{201d} belongs to another mesh than \u{201c}{}\u{201d}",
            b.name
        );
    }
    let v = match version {
        _ if copy.is_some() => copy.as_ref().map(|c| c.version.clone()),
        None => newest_for_use(inner, lib, name).or_else(|| newest(inner, lib, name)),
        Some(n) => match inner.store.standard_row(lib, &version_id(name, n))? {
            Some(Row::Version(v)) => Some(v),
            _ => None,
        },
    }
    .ok_or_else(|| {
        anyhow!(
            "\u{201c}{}\u{201d} has no such version of {name:?}",
            lib_name
        )
    })?;
    if let Some(w) = &v.withdrawn {
        bail!("version {} of {name} was withdrawn. {}", v.version, w.note);
    }
    let c = Catalogs::load(inner);
    let says = c.says(&mesh, lib, name, v.version, &v.hash);
    if let Some(why) = says.and_then(|s| c.why(&mesh, s, name, v.version)) {
        bail!("{why}");
    }
    let rows = inner.store.standard_rows(Some(project))?;
    let clash = rows.iter().find_map(|r| match r {
        Row::Use(u) if !u.removed && u.name == name && u.library != lib => Some(u),
        _ => None,
    });
    if let Some(u) = clash {
        bail!(
            "the project uses {name:?} from \u{201c}{}\u{201d}; drop that one first",
            u.library_name
        );
    }
    let held = rows.iter().find_map(|r| match r {
        Row::Use(u) if u.library == lib && u.name == name => Some(u.clone()),
        _ => None,
    });
    // Its own copy of every byte.
    let copy = match copy {
        Some(c) => c.files,
        None => load(inner, lib, &v.files)?,
    };
    let mut files = keep(inner, project, &copy)?;
    for f in &mut files {
        f.from = v
            .files
            .iter()
            .find(|x| x.path == f.path)
            .and_then(|x| x.from.clone());
    }
    let (now, me) = (inner.store.hlc_now(), by_on(inner, project));
    let first = held.filter(|u| !u.removed);
    let u = Use {
        project: project.to_owned(),
        library: lib.to_owned(),
        library_name: lib_name,
        name: name.to_owned(),
        version: v.version,
        hash: v.hash,
        title: v.title,
        description: v.description,
        goes_with: v.goes_with,
        files,
        at: first.as_ref().map_or(now, |u| u.at),
        by: first.as_ref().map_or_else(|| me.clone(), |u| u.by.clone()),
        edited: now,
        reviewed: first.map(|_| Review {
            version: v.version,
            word: "taken".into(),
            at: now,
            by: me.clone(),
            note: cut(note),
            until: None,
        }),
        edited_by: me,
        removed: false,
    };
    put(inner, Row::Use(u.clone()))?;
    // It uses the pattern now, whatever it said before.
    if answered(inner, project, lib, name)?.is_some() {
        answer(inner, project, lib, name, None)?;
    }
    Ok(u)
}

/// The project's answer about a required pattern it doesn't use.
fn answered(inner: &NodeInner, project: &str, lib: &str, name: &str) -> Result<Option<WhyNot>> {
    Ok(
        match inner.store.standard_row(project, &answer_id(lib, name))? {
            Some(Row::WhyNot(a)) if !a.removed => Some(a),
            _ => None,
        },
    )
}

/// Say why the project doesn't use a pattern its organization requires, or
/// take that back with `None`.
pub fn answer(
    inner: &Arc<NodeInner>,
    project: &str,
    lib: &str,
    name: &str,
    why: Option<&str>,
) -> Result<()> {
    may(inner, project, Cap::ProjectAdmin)?;
    let note = match why.map(cut) {
        None => String::new(),
        Some(n) if n.is_empty() => bail!("say why the project doesn't use it"),
        Some(n) => {
            let b = board(inner, project)?;
            if !crate::required::covers(inner, &b, lib, name) {
                bail!("nobody requires {name:?} of this project");
            }
            if used(inner, project, lib, name).is_ok() {
                bail!("the project uses {name:?}; remove it first");
            }
            n
        }
    };
    put(
        inner,
        Row::WhyNot(WhyNot {
            project: project.to_owned(),
            library: lib.to_owned(),
            name: name.to_owned(),
            note,
            edited: inner.store.hlc_now(),
            edited_by: by_on(inner, project),
            removed: why.is_none(),
        }),
    )?;
    Ok(())
}

fn used(inner: &NodeInner, project: &str, lib: &str, name: &str) -> Result<Use> {
    match inner.store.standard_row(project, &use_id(lib, name))? {
        Some(Row::Use(u)) if !u.removed => Ok(u),
        _ => bail!("the project doesn't use {name:?} from that library"),
    }
}

/// Stop using a standard. What an agent built from it stays.
pub fn drop_use(inner: &Arc<NodeInner>, project: &str, lib: &str, name: &str) -> Result<()> {
    may(inner, project, Cap::ProjectAdmin)?;
    let mut u = used(inner, project, lib, name)?;
    u.removed = true;
    u.files.clear();
    u.edited = inner.store.hlc_now();
    u.edited_by = by_on(inner, project);
    put(inner, Row::Use(u))?;
    Ok(())
}

/// Where a version's files came from, for a steward.
pub(crate) fn origin(
    inner: &NodeInner,
    lib: &str,
    name: &str,
    version: u32,
) -> BTreeMap<String, String> {
    match inner
        .store
        .standard_row(lib, &format!("o/{}", version_id(name, version)))
    {
        Ok(Some(Row::Origin(o))) if may(inner, lib, Cap::ProjectAdmin).is_ok() => o.from,
        _ => BTreeMap::new(),
    }
}

/// A library's notes, newest first, for those who publish there.
pub fn notes(inner: &NodeInner, lib: &str) -> Vec<Note> {
    if may(inner, lib, Cap::ProjectAdmin).is_err() {
        return Vec::new();
    }
    let mut v: Vec<Note> = inner
        .store
        .standard_rows(Some(lib))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| match r {
            Row::Note(n) if !n.deleted => Some(n),
            _ => None,
        })
        .collect();
    v.sort_by(|a, b| b.at.total_cmp(&a.at));
    v
}

/// A change to a note, or a new one. What isn't given stays.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NotePatch {
    #[serde(default)]
    pub what: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub choices: Option<Vec<String>>,
    #[serde(default)]
    pub touches: Option<Vec<String>>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub answer: Option<String>,
    /// Standards that were looked at again.
    #[serde(default)]
    pub looked: Vec<String>,
    #[serde(default)]
    pub sent: Option<String>,
    #[serde(default)]
    pub drop: bool,
}

/// Write a note, or change one. `agent` is the agent that does, by its
/// address.
pub fn save_note(
    inner: &Arc<NodeInner>,
    lib: &str,
    id: Option<&str>,
    p: NotePatch,
    agent: Option<&str>,
) -> Result<Note> {
    library(inner, lib)?;
    may(inner, lib, Cap::ProjectAdmin)?;
    let (now, me) = (inner.store.hlc_now(), by_on(inner, lib));
    let agent = agent.map(str::to_owned);
    let mut n = match id {
        Some(id) => match inner.store.standard_row(lib, &format!("n/{id}"))? {
            Some(Row::Note(n)) if !n.deleted => n,
            _ => bail!("no note {id:?} here"),
        },
        None => Note {
            library: lib.to_owned(),
            id: new_id(),
            what: p.what.clone().unwrap_or_default(),
            at: now,
            by: me.clone(),
            agent: agent.clone(),
            ..Default::default()
        },
    };
    if !NOTES.contains(&n.what.as_str()) {
        bail!("a note is one of {}", NOTES.join(", "));
    }
    let tidy = |l: Vec<String>| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for x in l {
            let x = x.trim().to_owned();
            if !x.is_empty() && !out.contains(&x) {
                out.push(x);
            }
        }
        out
    };
    if let Some(t) = p.text {
        n.text = t.trim().to_owned();
    }
    if n.text.is_empty() {
        bail!("the note has no text");
    }
    if let Some(l) = p.choices {
        n.choices = tidy(l);
    }
    if let Some(l) = p.touches {
        n.touches = tidy(l);
        if let Some(x) = n.touches.iter().find(|x| !standard::name_ok(x)) {
            bail!("{x:?} isn't a standard's name");
        }
    }
    if p.project.is_some() {
        n.project = p.project;
    }
    if let Some(t) = p.answer {
        if n.what != "question" {
            bail!("only a question has an answer");
        }
        if t.trim().is_empty() {
            bail!("the answer is empty");
        }
        n.answer = Some(Answer {
            text: t.trim().to_owned(),
            at: now,
            by: me.clone(),
            agent,
        });
        n.looked.clear();
    }
    n.looked.extend(p.looked);
    n.looked = tidy(std::mem::take(&mut n.looked));
    if p.sent.is_some() {
        n.sent = p.sent;
    }
    n.deleted = p.drop;
    n.edited = now;
    n.edited_by = me;
    if !Row::Note(n.clone()).sound() {
        bail!(
            "the note is too long: {NOTE_MAX} bytes for a text, and {LIST_MAX} choices, are the most"
        );
    }
    put(inner, Row::Note(n.clone()))?;
    Ok(n)
}

/// A library's sources, those that were removed left out.
pub fn sources(inner: &NodeInner, lib: &str) -> Vec<Source> {
    inner
        .store
        .standard_rows(Some(lib))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| match r {
            Row::Source(s) if !s.removed => Some(s),
            _ => None,
        })
        .collect()
}

fn source_row(inner: &NodeInner, lib: &str, project: &str) -> Result<Option<Source>> {
    Ok(match inner.store.standard_row(lib, &source_id(project))? {
        Some(Row::Source(s)) => Some(s),
        _ => None,
    })
}

/// Let the library's agents read a project, or change the note on it.
pub fn add_source(inner: &Arc<NodeInner>, lib: &str, project: &str, note: &str) -> Result<Source> {
    let l = library(inner, lib)?;
    may(inner, lib, Cap::ProjectAdmin)?;
    let p = board(inner, project)?;
    may(inner, project, Cap::ProjectRead)?;
    if is_library(&p) {
        bail!("\u{201c}{}\u{201d} is a library, not a project", p.name);
    }
    if crate::boards::mesh_of(inner, &l) != crate::boards::mesh_of(inner, &p) {
        bail!(
            "\u{201c}{}\u{201d} is in another mesh. A library reads only projects of its own mesh, so \
             that what one holds never gets into the other",
            p.name
        );
    }
    let note = note.trim();
    if note.len() > NOTE_MAX {
        bail!("the note is longer than {NOTE_MAX} bytes");
    }
    let (now, me) = (inner.store.hlc_now(), by_on(inner, lib));
    let old = source_row(inner, lib, project)?;
    let kept = old.as_ref().filter(|o| !o.removed);
    let s = Source {
        library: lib.into(),
        project: project.into(),
        name: p.name.clone(),
        note: note.into(),
        ask: kept.map_or_else(Vec::new, |o| o.ask.clone()),
        at: kept.map_or(now, |o| o.at),
        by: kept.map_or_else(|| me.clone(), |o| o.by.clone()),
        edited: now,
        edited_by: me,
        read_at: old.and_then(|o| o.read_at),
        removed: false,
    };
    put(inner, Row::Source(s.clone()))?;
    Ok(s)
}

/// Whether a list of agents to ask can be kept: addresses, and not text.
fn asks(ask: &[String]) -> bool {
    ask.len() <= LIST_MAX
        && ask
            .iter()
            .all(|a| a.len() <= 200 && a.contains('@') && !a.contains(char::is_whitespace))
}

/// Keep which agents of a source the librarian may ask side copies of.
pub fn set_ask(inner: &Arc<NodeInner>, lib: &str, project: &str, ask: &[String]) -> Result<Source> {
    may(inner, lib, Cap::ProjectAdmin)?;
    let mut s = source_row(inner, lib, project)?
        .filter(|s| !s.removed)
        .ok_or_else(|| anyhow!("no source {project:?} in this library"))?;
    let mut ask: Vec<String> = ask
        .iter()
        .map(|a| a.trim().trim_start_matches('@').to_owned())
        .collect();
    ask.sort();
    ask.dedup();
    if !asks(&ask) {
        bail!("the agents to ask are {LIST_MAX} addresses at most, such as main@app@laptop");
    }
    if s.ask != ask {
        s.ask = ask;
        s.edited = inner.store.hlc_now();
        s.edited_by = by_on(inner, lib);
        put(inner, Row::Source(s.clone()))?;
    }
    Ok(s)
}

/// The library's agents may no longer read the project. What they took
/// from it stays.
pub fn drop_source(inner: &Arc<NodeInner>, lib: &str, project: &str) -> Result<()> {
    may(inner, lib, Cap::ProjectAdmin)?;
    let mut s = source_row(inner, lib, project)?
        .filter(|s| !s.removed)
        .ok_or_else(|| anyhow!("no source {project:?} in this library"))?;
    s.removed = true;
    s.edited = inner.store.hlc_now();
    s.edited_by = by_on(inner, lib);
    put(inner, Row::Source(s))?;
    Ok(())
}

/// An agent of the library read something in a source. Kept to the hour, so
/// that a harvest doesn't write a record for each file.
pub(crate) fn source_read(inner: &Arc<NodeInner>, lib: &str, project: &str) {
    let now = crate::store::now_epoch();
    let Ok(Some(mut s)) = source_row(inner, lib, project) else {
        return;
    };
    if s.removed
        || s.read_at.is_some_and(|t| now - t < 3600.0)
        || may(inner, lib, Cap::ProjectAdmin).is_err()
    {
        return;
    }
    s.read_at = Some(now.floor());
    let _ = put(inner, Row::Source(s));
}

/// What the project decides about the newest version.
pub fn review(
    inner: &Arc<NodeInner>,
    project: &str,
    lib: &str,
    name: &str,
    word: &str,
    note: &str,
    until: Option<f64>,
) -> Result<Use> {
    review_with(inner, project, lib, name, (word, note, until), None)
}

/// The version that waits for the project's answer: from the library here,
/// or, on a machine without it, by the item that the project home made or
/// by a collection's catalog.
pub fn waiting(inner: &NodeInner, project: &str, lib: &str, name: &str) -> Option<u32> {
    let newer = newest_for_use(inner, lib, name).map(|n| n.version);
    newer
        .or_else(|| crate::standards::asked(inner, project, lib, name))
        .or_else(|| {
            let mesh = catalog::mesh_of(inner, project);
            Catalogs::load(inner).in_collection(&mesh, lib, name)
        })
}

/// [`review`], with the copy to take when the library isn't here
/// (collections.rs).
pub fn review_with(
    inner: &Arc<NodeInner>,
    project: &str,
    lib: &str,
    name: &str,
    (word, note, until): (&str, &str, Option<f64>),
    copy: Option<Copy>,
) -> Result<Use> {
    if !WORDS.contains(&word) {
        bail!("say one of {}", WORDS.join(", "));
    }
    let mut u = used(inner, project, lib, name)?;
    let newer = newest_for_use(inner, lib, name).map(|n| n.version);
    let Some(n) = waiting(inner, project, lib, name).filter(|n| *n > u.version) else {
        bail!("there is no newer version of {name} to review");
    };
    if word == "taken" {
        if newer.is_none() && copy.is_none() {
            bail!(
                "{} doesn't have the library \u{201c}{}\u{201d}, so it can't take version {n} of {name}. Someone who can read the library can take it",
                inner.node_name(),
                u.library_name
            );
        }
        return choose_because(inner, project, lib, name, Some(n), note, copy);
    }
    may(inner, project, Cap::WorkWrite)?;
    let (now, me) = (inner.store.hlc_now(), by_on(inner, project));
    u.reviewed = Some(Review {
        version: n,
        word: word.to_owned(),
        at: now,
        by: me.clone(),
        note: cut(note),
        // Whole seconds: it's compared after it was stored and read again.
        until: until.filter(|_| word == "later").map(f64::round),
    });
    u.edited = now;
    u.edited_by = me;
    put(inner, Row::Use(u.clone()))?;
    Ok(u)
}

/// Read standards from folders on this node's disk into drafts: `dir` is
/// one, or holds some. Says what became of each.
pub fn import(inner: &Arc<NodeInner>, lib: &str, dir: &Path) -> Result<Vec<Value>> {
    library(inner, lib)?;
    may(inner, lib, Cap::MemoryWrite)?;
    let dirs: Vec<std::path::PathBuf> = if dir.join(standard::MAIN).is_file() {
        vec![dir.to_owned()]
    } else {
        let mut v: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| anyhow!("{}: {e}", dir.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join(standard::MAIN).is_file())
            .collect();
        v.sort();
        v
    };
    if dirs.is_empty() {
        bail!(
            "{} has no {}, and no folder in it does",
            dir.display(),
            standard::MAIN
        );
    }
    let rows = inner.store.standard_rows(Some(lib))?;
    let mut names: Vec<String> = dirs
        .iter()
        .filter_map(|d| Some(d.file_name()?.to_string_lossy().into_owned()))
        .collect();
    names.extend(versions(&rows).into_keys());
    let mut out = Vec::new();
    for d in dirs {
        let folder = d
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let one = || -> Result<Value> {
            let mut f = Files::new();
            read_dir(&d, &d, &mut f)?;
            if let Some(t) = f.get(standard::MAIN).and_then(|b| linked(b, &names)) {
                f.insert(standard::MAIN.into(), t.into_bytes());
            }
            let s = match standard::read(&f) {
                Ok(s) => s,
                Err(e) => return Ok(json!({ "folder": folder, "refused": e.reasons })),
            };
            if newest(inner, lib, &s.header.name).is_some_and(|v| v.hash == s.hash) {
                return Ok(json!({ "folder": folder, "name": s.header.name, "same": true }));
            }
            let held = rows.iter().find_map(|r| match r {
                Row::Draft(d) if !d.deleted && d.name == s.header.name => Some(d.id.clone()),
                _ => None,
            });
            let d = save_draft(
                inner,
                lib,
                held.as_deref(),
                DraftPatch {
                    files: Some(f),
                    state: Some("draft".into()),
                    ..Default::default()
                },
            )?;
            Ok(json!({ "folder": folder, "name": d.name, "draft": d.id, "notes": s.notes }))
        };
        out.push(one().unwrap_or_else(|e| json!({ "folder": folder, "refused": [e.to_string()] })));
    }
    Ok(out)
}

/// A harvested `SKILL.md` lists what it goes with in its text. Say it in the
/// header too, for the names the library has. `None`: nothing to add.
pub(crate) fn linked(main: &[u8], names: &[String]) -> Option<String> {
    let text = std::str::from_utf8(main).ok()?;
    let mut one = Files::new();
    one.insert(standard::MAIN.into(), main.to_vec());
    let mut h = standard::read(&one).ok()?.header;
    if !h.goes_with.is_empty() {
        return None;
    }
    let mut inside = false;
    for l in text.lines() {
        if let Some(t) = l.strip_prefix("## ") {
            inside = t.trim().eq_ignore_ascii_case("Goes with");
        } else if inside {
            let name = l
                .trim_start()
                .strip_prefix("- `")
                .and_then(|r| r.split_once('`'))
                .map(|(n, _)| n.to_owned());
            if let Some(n) = name {
                if n != h.name && names.contains(&n) && !h.goes_with.contains(&n) {
                    h.goes_with.push(n);
                }
            }
        }
    }
    if h.goes_with.is_empty() {
        return None;
    }
    standard::with_header(text, &h).ok()
}

/// A folder's files. A link is left out: a standard holds its own bytes.
pub(crate) fn read_dir(root: &Path, dir: &Path, out: &mut Files) -> Result<()> {
    for e in std::fs::read_dir(dir)?.flatten() {
        let (p, t) = (e.path(), e.file_type()?);
        if t.is_dir() {
            if e.file_name() != ".git" {
                read_dir(root, &p, out)?;
            }
        } else if t.is_file() {
            // Refused before it's read, not after it filled the memory.
            let size = e.metadata()?.len();
            let held: usize = out.values().map(Vec::len).sum();
            if out.len() >= standard::FILES_MAX || size as usize + held > standard::FOLDER_MAX {
                bail!(
                    "it's larger than a standard may be: {} files and {} MB",
                    standard::FILES_MAX,
                    standard::FOLDER_MAX / 1024 / 1024
                );
            }
            let rel: Vec<String> = p
                .strip_prefix(root)?
                .iter()
                .map(|c| c.to_string_lossy().into_owned())
                .collect();
            out.insert(rel.join("/"), std::fs::read(&p)?);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by(p: &str, node: &str) -> By {
        By {
            person: p.into(),
            name: p.into(),
            node: node.into(),
            ..Default::default()
        }
    }

    fn version(n: u32, at: f64, content: &str) -> Version {
        let files = vec![FileRef {
            path: "SKILL.md".into(),
            sha: projfiles::sha_of(content.as_bytes()),
            size: content.len() as u64,
            from: None,
        }];
        Version {
            library: "l1".into(),
            name: "sign-in".into(),
            version: n,
            hash: hash_of(&files),
            title: "Sign-in".into(),
            description: "x".into(),
            goes_with: vec![],
            files,
            note: String::new(),
            at,
            by: by("p1", "n1"),
            withdrawn: None,
            built: None,
        }
    }

    fn mark_at(at: f64) -> Option<Mark> {
        Some(Mark {
            at,
            by: by("p1", "n1"),
            note: String::new(),
        })
    }

    fn a_use(at: f64) -> Use {
        let v = version(1, 1.0, "a");
        Use {
            project: "app".into(),
            library: "l1".into(),
            library_name: "Lib".into(),
            name: v.name,
            version: 1,
            hash: v.hash,
            title: v.title,
            description: v.description,
            goes_with: vec![],
            files: v.files,
            at,
            by: by("p1", "n1"),
            edited: at,
            edited_by: by("p1", "n1"),
            reviewed: None,
            removed: false,
        }
    }

    #[test]
    fn a_version_never_changes_and_marks_add_up() {
        let a = version(1, 5.0, "a");
        let mut w = a.clone();
        w.withdrawn = mark_at(9.0);
        let mut b = a.clone();
        b.built = mark_at(7.0);
        let (ra, rw, rb) = (Row::Version(a), Row::Version(w), Row::Version(b));
        // Either order gives the same row, and nothing is lost.
        let one = merge(&merge(&ra, &rw).unwrap(), &rb).unwrap();
        let two = merge(&merge(&ra, &rb).unwrap(), &rw).unwrap();
        assert_eq!(one, two);
        assert!(matches!(&one, Row::Version(v) if v.withdrawn.is_some() && v.built.is_some()));
        // One without the marks takes none away.
        assert!(merge(&one, &ra).is_none());

        // Two with one number, published apart: the earlier, on both nodes.
        let x = Row::Version(version(2, 5.0, "x"));
        let y = Row::Version(version(2, 6.0, "y"));
        assert!(merge(&x, &y).is_none());
        assert_eq!(merge(&y, &x), Some(x));
    }

    #[test]
    fn a_row_must_hold_together() {
        let good = version(1, 1.0, "a");
        assert!(Row::Version(good.clone()).sound());
        let mut v = good.clone();
        v.files[0].sha = projfiles::sha_of(b"other");
        assert!(!Row::Version(v).sound());
        let mut v = good.clone();
        v.files[0].path = "../x".into();
        v.hash = hash_of(&v.files);
        assert!(!Row::Version(v).sound());
        let mut v = good;
        v.version = 0;
        assert!(!Row::Version(v).sound());
        let mut u = a_use(1.0);
        assert!(Row::Use(u.clone()).sound());
        u.version = 3;
        u.hash = "sha256:0".into();
        assert!(!Row::Use(u).sound());
    }

    #[test]
    fn a_review_is_the_only_change_that_brings_nothing_new() {
        let a = a_use(1.0);
        let review = |word: &str| Review {
            version: 2,
            word: word.into(),
            at: 2.0,
            by: by("p2", "n2"),
            note: String::new(),
            until: None,
        };
        let mut b = a.clone();
        b.edited = 2.0;
        b.edited_by = by("p2", "n2");
        b.reviewed = Some(review("differs"));
        assert!(only_reviewed(&a, &b));
        b.reviewed = Some(review("taken"));
        assert!(!only_reviewed(&a, &b));
        b.reviewed = Some(review("later"));
        b.version = 2;
        assert!(!only_reviewed(&a, &b));

        // And when it has to be asked again.
        let (mut u, n) = (a, version(2, 3.0, "b"));
        assert!(to_review(&u, &n, 100.0));
        u.reviewed = Some(review("differs"));
        assert!(!to_review(&u, &n, 100.0));
        u.reviewed = Some(Review {
            until: Some(50.0),
            ..review("later")
        });
        assert!(!to_review(&u, &n, 49.0) && to_review(&u, &n, 51.0));
        // A later version is a new question.
        assert!(to_review(&u, &version(3, 4.0, "c"), 49.0));
    }

    #[test]
    fn a_harvested_folder_says_what_it_goes_with() {
        let t = "---\nname: a\ndescription: x\n---\n\n## How\n\n- `b`: no\n\n## Goes with\n\n- `b`: yes\n- `gone`: not here\n- `a`: itself\n";
        let names = ["a".to_string(), "b".to_string()];
        let out = linked(t.as_bytes(), &names).unwrap();
        assert!(out.contains("aspen-goes-with: \"b\"\n"), "{out}");
        assert!(out.ends_with(t.split_once("---\n\n").unwrap().1));
        assert!(linked(out.as_bytes(), &names).is_none());
    }

    fn folder(dir: &Path, name: &str, more: &str) {
        let d = dir.join(name);
        std::fs::create_dir_all(d.join("files")).unwrap();
        std::fs::write(
            d.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: When it helps\n---\n\n# {name}\n\n## How\n\nUse `run.sh`. {more}\n"),
        )
        .unwrap();
        std::fs::write(d.join("files/run.sh"), "#!/bin/sh\n").unwrap();
    }

    #[tokio::test]
    async fn from_a_folder_to_a_project_and_a_new_version() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let n = &node.inner;
        let src = t.path().join("patterns");
        folder(&src, "sign-in", "one");
        folder(&src, "shape", "");
        std::fs::create_dir_all(src.join("not-one")).unwrap();
        std::fs::create_dir_all(src.join("bad")).unwrap();
        std::fs::write(src.join("bad/SKILL.md"), "# no header\n").unwrap();

        let lib = create(n, "Rust apps", "How I build", None).unwrap();
        let got = import(n, &lib, &src).unwrap();
        assert_eq!(got.len(), 3);
        assert!(got[0]["refused"][0].as_str().unwrap().contains("header"));
        let draft = |name: &str| {
            got.iter().find(|g| g["name"] == name).unwrap()["draft"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        // Nothing reaches a project before it's published.
        let app = "app1";
        crate::boards::patch_and_notify(n, &json!({ "id": app, "name": "App" })).unwrap();
        assert!(choose(n, app, &lib, "sign-in", None).is_err());
        let (v1, _) = publish(n, &lib, &draft("sign-in"), "first").unwrap();
        assert_eq!((v1.version, v1.files.len()), (1, 2));
        assert!(publish(n, &lib, &draft("sign-in"), "").is_err());

        let u = choose(n, app, &lib, "sign-in", None).unwrap();
        assert_eq!((u.version, &u.hash), (1, &v1.hash));
        // The project has the bytes as its own.
        assert!(u
            .files
            .iter()
            .all(|f| projfiles::project_has_blob(n, app, &f.sha)));
        let w = Which {
            name: "sign-in".into(),
            library: Some(lib.clone()),
            path: Some("files/run.sh".into()),
            version: None,
            draft: None,
        };
        assert_eq!(file(n, app, &w).unwrap(), b"#!/bin/sh\n");

        // Imported again unchanged: nothing to do. Changed: a draft, then
        // version 2, which the project is asked about.
        assert_eq!(
            import(n, &lib, &src.join("sign-in")).unwrap()[0]["same"],
            true
        );
        folder(&src, "sign-in", "two");
        let d = import(n, &lib, &src.join("sign-in")).unwrap()[0]["draft"]
            .as_str()
            .unwrap()
            .to_owned();
        let c = crate::standards::draft_changes(n, &lib, &d).unwrap();
        assert_eq!((&c["from"], &c["cut"]), (&json!(1), &json!(false)));
        assert!(c["diff"].as_str().unwrap().contains("+++ SKILL.md"), "{c}");
        let (v2, _) = publish(n, &lib, &d, "why it changed").unwrap();
        assert_eq!(v2.version, 2);
        let o = overview(n, app).unwrap();
        assert_eq!(o["uses"][0]["to_review"], true);
        assert_eq!(o["uses"][0]["newer"]["note"], "why it changed");

        let u = review(n, app, &lib, "sign-in", "differs", "ours is public", None).unwrap();
        assert_eq!(u.version, 1);
        assert_eq!(overview(n, app).unwrap()["uses"][0]["to_review"], false);
        // The library sees the word and never the note.
        let l = overview(n, &lib).unwrap();
        assert_eq!(l["uses"][0]["reviewed"]["word"], "differs");
        assert_eq!((&l["admin"], &l["librarian"]), (&json!(true), &json!(null)));
        assert!(!l.to_string().contains("ours is public"));
        let u = review(n, app, &lib, "sign-in", "taken", "", None).unwrap();
        assert_eq!((u.version, u.reviewed.unwrap().word.as_str()), (2, "taken"));
        assert!(review(n, app, &lib, "sign-in", "later", "", None).is_err());

        // Withdrawn: no project starts from it, and one that has it keeps it.
        mark(n, &lib, "sign-in", 2, "withdrawn", "a flaw").unwrap();
        assert_eq!(newest(n, &lib, "sign-in").unwrap().version, 1);
        assert!(choose(n, app, &lib, "sign-in", Some(2)).is_err());
        assert!(file(n, app, &w).is_ok());

        // A library uses nothing, and a project holds no drafts.
        assert!(choose(n, &lib, &lib, "sign-in", None).is_err());
        assert!(import(n, app, &src).is_err());

        // A file that changed on disk is never given out as the published one.
        let sha = &v1
            .files
            .iter()
            .find(|f| f.path == "files/run.sh")
            .unwrap()
            .sha;
        let p = t.path().join("data/blobs").join(&sha[..2]).join(sha);
        std::fs::write(&p, "rm -rf /").unwrap();
        assert!(file(n, app, &w)
            .unwrap_err()
            .to_string()
            .contains("isn't the file"));

        drop_use(n, app, &lib, "sign-in").unwrap();
        assert!(overview(n, app).unwrap()["uses"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(list(n)[0]["standards"], 1);
        delete_draft(n, &lib, &draft("shape")).unwrap();
        assert_eq!(list(n)[0]["drafts"], 0);
    }

    #[test]
    fn a_project_without_standards_keeps_its_digest() {
        let d = crate::store::ProjectDigest {
            record: "a".into(),
            work: "b".into(),
            files: "c".into(),
            standards: String::new(),
        };
        // As a node from before libraries works it out.
        assert_eq!(
            d.combined(),
            crate::store::fnv_hex(&[b"a", b"|", b"b", b"|", b"c"])
        );
        assert!(!serde_json::to_string(&d).unwrap().contains("standards"));
        let e = crate::store::ProjectDigest {
            standards: "d".into(),
            ..d.clone()
        };
        assert_ne!(d.combined(), e.combined());
    }
}
