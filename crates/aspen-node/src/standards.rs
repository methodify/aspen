//! How a project's agents get the standards it uses, and how the project
//! hears of a new version (w-82e4; docs/LIBRARIES.md). The records are in
//! library.rs.
//!
//! - An agent's start instructions name the standards, in one line. The
//!   rest is read when it's needed: `standards_list` and `standards_get`.
//! - A standard's files are written under `.aspen/standards/` in the
//!   agent's repo, which Git leaves out. Aspen's own tools don't ask for
//!   permission, so they don't touch the repo's source: the agent copies
//!   what it needs with its own tools, which do ask.
//! - A new version is one work item on each project that uses the
//!   standard. Every node that holds both the project and the library makes
//!   the same item, with the same id and the same stamps, so they merge
//!   into one. It closes with an answer, never with a plain close.
//! - An organization's project home makes it too, so that it's there while
//!   every member's machine is off (w-b917). The home speaks for no one: it
//!   makes the item for a version in the signed catalog, and leaves every
//!   change to the members' nodes. They take nothing else that it wrote.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use aspen_wire::standard::{self, Files};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::authz::Cap;
use crate::catalog::{Catalogs, Says};
use crate::collections::Copy;
use crate::library::{self, FileRef, Row, Use, Version};
use crate::node::NodeInner;
use crate::store::Board;
use crate::work::{self, WorkItem};

/// The most text of a difference that an answer carries.
const DIFF_MAX: usize = 60_000;
/// Lines of changed files an item lists.
const LISTED: usize = 40;

/// The standards a project uses, by name.
pub fn uses(inner: &NodeInner, project: &str) -> Vec<Use> {
    let mut v: Vec<Use> = inner
        .store
        .standard_rows(Some(project))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| match r {
            Row::Use(u) if !u.removed => Some(u),
            _ => None,
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// A later version than the one the project uses, when this node holds the
/// library.
fn newer(inner: &NodeInner, u: &Use) -> Option<Version> {
    library::newest_for_use(inner, &u.library, &u.name).filter(|n| n.version > u.version)
}

/// Why agents don't get what the project uses: the organization's catalog
/// doesn't list it.
fn blocked(inner: &NodeInner, b: &Board, u: &Use) -> Option<String> {
    Catalogs::load(inner).blocks(&crate::boards::mesh_of(inner, b), u)
}

/// One line for each project of the agent's that uses standards.
pub fn for_agent(inner: &Arc<NodeInner>, agent: &str) -> String {
    crate::projects::of_agent(inner, agent)
        .iter()
        .filter(|b| crate::projects::status(b) != "archived")
        .map(|b| line(inner, b))
        .collect()
}

/// The names of the standards a project uses, or nothing.
pub fn line(inner: &NodeInner, b: &Board) -> String {
    let now = crate::store::now_epoch();
    let names: Vec<String> = uses(inner, &b.id)
        .iter()
        .map(|u| {
            // With work items on, an item says so.
            let news = (!crate::projects::work_on(b))
                .then(|| newer(inner, u).filter(|n| library::to_review(u, n, now)))
                .flatten();
            match news {
                Some(n) => format!("{} (version {} is out)", u.name, n.version),
                None => u.name.clone(),
            }
        })
        .collect();
    if names.is_empty() {
        return String::new();
    }
    format!(
        "\n\nThe project \u{201c}{}\u{201d} builds on these standards: {}. To read one and get its files, call standards_get.",
        b.name,
        names.join(", ")
    )
}

/// Tell the project's members on this node what it uses now. Their start
/// instructions are from before, also those of a stopped one: Claude keeps
/// the first ones when it resumes. A stopped one hears at its next start.
pub fn tell(inner: &Arc<NodeInner>, before: Option<&Row>, after: &Row) {
    let Row::Use(u) = after else { return };
    let old = match before {
        Some(Row::Use(o)) if !o.removed => Some(o),
        _ => None,
    };
    let what = match old {
        None if !u.removed => format!(
            "builds on the standard {} now: {} To read it and get its files, call standards_get.",
            u.name, u.description
        ),
        Some(_) if u.removed => format!("no longer uses the standard {}.", u.name),
        Some(o) if o.version != u.version => format!(
            "uses version {} of the standard {} now, not version {}.",
            u.version, u.name, o.version
        ),
        _ => return,
    };
    let Some(b) = crate::boards::find(inner, &u.project) else {
        return;
    };
    for m in crate::topology::board_panes(inner, &b) {
        work::tell(
            inner,
            &m,
            format!("[project] \u{201c}{}\u{201d} {what}", b.name),
            &b.id,
        );
    }
}

// ------------------------------------------------------------- what changed

/// A file that isn't the same in two versions.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Changed {
    pub path: String,
    /// `added`, `removed`, or `changed`.
    pub how: &'static str,
}

fn changed(a: &[FileRef], b: &[FileRef]) -> Vec<Changed> {
    let map = |l: &[FileRef]| -> BTreeMap<String, String> {
        l.iter().map(|f| (f.path.clone(), f.sha.clone())).collect()
    };
    let (old, new) = (map(a), map(b));
    let mut paths: Vec<&String> = old.keys().chain(new.keys()).collect();
    paths.sort();
    paths.dedup();
    paths
        .into_iter()
        .filter_map(|p| {
            let how = match (old.get(p), new.get(p)) {
                (None, _) => "added",
                (_, None) => "removed",
                (Some(x), Some(y)) if x != y => "changed",
                _ => return None,
            };
            Some(Changed {
                path: p.clone(),
                how,
            })
        })
        .collect()
}

/// Where the bytes of the newer side are.
#[derive(Clone, Copy)]
enum Side<'a> {
    /// In the store, of this project.
    Kept(&'a str),
    /// In a copy from a collection.
    Sent(&'a Files),
}

/// The files that aren't the same in two folders, and their difference; the
/// last one says that some were too long to show.
fn compare(
    inner: &NodeInner,
    (from, a): (&str, &[FileRef]),
    (to, b): (Side, &[FileRef]),
) -> Result<(Vec<Changed>, String, bool)> {
    let files = changed(a, b);
    let read = |project: &str, files: &[FileRef], path: &str| -> Result<Option<Vec<u8>>> {
        if !files.iter().any(|f| f.path == path) {
            return Ok(None);
        }
        library::bytes(inner, project, files, path).map(Some)
    };
    let mut diff = String::new();
    let mut cut = false;
    for c in &files {
        let old = read(from, a, &c.path)?.unwrap_or_default();
        let new = match to {
            Side::Kept(p) => read(p, b, &c.path)?,
            Side::Sent(f) => f.get(&c.path).cloned(),
        }
        .unwrap_or_default();
        let part = match (std::str::from_utf8(&old), std::str::from_utf8(&new)) {
            (Ok(x), Ok(y)) if !x.contains('\0') && !y.contains('\0') => {
                let p = diffy::create_patch(x, y).to_string();
                // Its two header lines name nothing; ours say which file.
                let body: Vec<&str> = p.lines().skip(2).collect();
                format!(
                    "--- {}\n+++ {}\n{}\n",
                    if c.how == "added" {
                        "/dev/null"
                    } else {
                        &c.path
                    },
                    if c.how == "removed" {
                        "/dev/null"
                    } else {
                        &c.path
                    },
                    body.join("\n")
                )
            }
            _ => format!("{} {} (not text)\n", c.path, c.how),
        };
        if diff.len() + part.len() > DIFF_MAX {
            cut = true;
            diff.push_str(&format!("{} {} (too long to show here)\n", c.path, c.how));
        } else {
            diff.push_str(&part);
        }
    }
    Ok((files, diff, cut))
}

/// What a library's draft changes in the newest version of its standard.
pub fn draft_changes(inner: &Arc<NodeInner>, lib: &str, id: &str) -> Result<Value> {
    let d = library::shown(inner, lib)
        .into_iter()
        .find_map(|r| match r {
            Row::Draft(d) if d.id == id => Some(d),
            _ => None,
        })
        .ok_or_else(|| anyhow!("no draft {id:?} here"))?;
    let v = library::newest(inner, lib, &d.name)
        .ok_or_else(|| anyhow!("the library has no published version of {}", d.name))?;
    let (files, diff, cut) = compare(inner, (lib, &v.files), (Side::Kept(lib), &d.files))?;
    Ok(json!({ "from": v.version, "files": files, "diff": diff, "cut": cut }))
}

/// The difference between a project's copy of a standard and the newest
/// version, from the library.
pub fn changes(inner: &Arc<NodeInner>, project: &str, lib: &str, name: &str) -> Result<Value> {
    changes_with(inner, project, lib, name, None)
}

/// [`changes`], with the newest version from a collection when the library
/// isn't here.
pub fn changes_with(
    inner: &Arc<NodeInner>,
    project: &str,
    lib: &str,
    name: &str,
    copy: Option<Copy>,
) -> Result<Value> {
    let u = uses(inner, project)
        .into_iter()
        .find(|u| u.library == lib && u.name == name)
        .ok_or_else(|| anyhow!("no standard {name:?} is used here from that library"))?;
    if copy.is_none() && (!holds(inner, lib) || !crate::authz::may_read_project(inner, lib)) {
        bail!(
            "the library \u{201c}{}\u{201d} isn't on this node, or you can't read it",
            u.library_name
        );
    }
    let n = match &copy {
        Some(c) => Some(c.version.clone()).filter(|n| n.version > u.version),
        None => newer(inner, &u),
    };
    let n = n.ok_or_else(|| anyhow!("the project uses the newest version of {name}"))?;
    let to = match &copy {
        Some(c) => Side::Sent(&c.files),
        None => Side::Kept(lib),
    };
    let (files, diff, cut) = compare(inner, (project, &u.files), (to, &n.files))?;
    let notes = match &copy {
        Some(_) if n.note.is_empty() => vec![],
        Some(_) => vec![(n.version, n.note.clone())],
        None => notes(inner, &u, &n),
    };
    Ok(json!({
        "name": u.name, "title": n.title, "library": lib, "library_name": u.library_name,
        "from": u.version, "to": n.version, "notes": notes,
        "files": files, "diff": diff, "cut": cut,
    }))
}

/// What the publisher said about each version since the project's.
fn notes(inner: &NodeInner, u: &Use, n: &Version) -> Vec<(u32, String)> {
    let mut v: Vec<(u32, String)> = inner
        .store
        .standard_rows(Some(&u.library))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| match r {
            Row::Version(v)
                if v.name == u.name
                    && v.version > u.version
                    && v.version <= n.version
                    && v.withdrawn.is_none()
                    && !v.note.is_empty() =>
            {
                Some((v.version, v.note))
            }
            _ => None,
        })
        .collect();
    v.sort_by_key(|x| x.0);
    v
}

fn holds(inner: &NodeInner, lib: &str) -> bool {
    inner
        .store
        .boards(false)
        .unwrap_or_default()
        .iter()
        .any(|b| b.id == lib)
}

// ---------------------------------------------------------- the update item

/// What an item about a new version says it's about.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct About {
    pub library: String,
    pub name: String,
    pub version: u32,
    /// Closed because a later version came. If that one is withdrawn, the
    /// item is open again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replaced: bool,
}

/// The version an item is about, if it's one of these.
pub(crate) fn about(w: &WorkItem) -> Option<About> {
    serde_json::from_value(w.metadata.get("standard")?.clone()).ok()
}

/// The latest version that an open item here asks about, by a catalog that
/// lists it. For a node without the library.
pub fn asked(inner: &NodeInner, project: &str, lib: &str, name: &str) -> Option<u32> {
    let (catalogs, mesh) = (
        Catalogs::load(inner),
        crate::catalog::mesh_of(inner, project),
    );
    inner
        .store
        .work_items(Some(project))
        .ok()?
        .iter()
        .filter(|w| !w.deleted && w.status != "done")
        .filter_map(about)
        .filter(|a| a.library == lib && a.name == name)
        .filter(|a| catalogs.stands(&mesh, lib, name, a.version) == Some(true))
        .map(|a| a.version)
        .max()
}

/// Whether `w`, which a project home wrote itself, is what a home may
/// write: an open question about a version that the organization's catalog
/// lists.
pub fn a_home_may_write(inner: &NodeInner, w: &WorkItem) -> bool {
    let Some(a) = about(w) else { return false };
    w.id == item_id(&w.project, &a.library, &a.name, a.version)
        && w.status == "open"
        && w.kind == "task"
        && !w.deleted
        && !a.replaced
        && Catalogs::load(inner).stands(
            &crate::catalog::mesh_of(inner, &w.project),
            &a.library,
            &a.name,
            a.version,
        ) == Some(true)
}

pub(crate) fn item_id(project: &str, lib: &str, name: &str, version: u32) -> String {
    let h = Sha256::digest(format!("standard\n{project}\n{lib}\n{name}\n{version}").as_bytes());
    let hex: String = h.iter().take(5).map(|b| format!("{b:02x}")).collect();
    format!("w-{hex}")
}

fn item(inner: &NodeInner, u: &Use, n: &Version) -> WorkItem {
    let day = crate::when::day(n.at as i64).unwrap_or_default();
    let mut body = format!(
        "\u{201c}{}\u{201d} published version {} of **{}** ({}) on {day}. This project uses version {}.",
        u.library_name, n.version, n.name, n.title, u.version
    );
    for (v, note) in notes(inner, u, n) {
        body.push_str(&format!("\n\n**Version {v}:** {note}"));
    }
    let files = changed(&u.files, &n.files);
    body.push_str("\n\nFiles that aren't the same:\n");
    for c in files.iter().take(LISTED) {
        body.push_str(&format!("\n- `{}` {}", c.path, c.how));
    }
    if files.len() > LISTED {
        body.push_str(&format!("\n- and {} more", files.len() - LISTED));
    }
    body.push_str(&format!(
        "\n\nAn agent sees every line that changed with `standards_get` (`name`: `{}`, `changes`: true), and answers with `standards_review`. The answer is one word, with a note if it helps:\n\n- `taken`: the project uses the new version.\n- `later`: it stays on its version. With a date, the question comes back then.\n- `differs`: it goes another way.",
        n.name
    ));
    // The stamps are the publication's, on every node that makes it. A
    // change anyone makes to the item is later than all of them.
    work::stamped(
        WorkItem {
            id: item_id(&u.project, &u.library, &u.name, n.version),
            project: u.project.clone(),
            title: format!("Version {} of the standard {} is out", n.version, n.name),
            body,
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
            labels: vec!["standard".into()],
            metadata: json!({ "standard": About {
                library: u.library.clone(), name: u.name.clone(), version: n.version, replaced: false,
            } }),
            by: "aspen".into(),
            at: n.at,
            edited: n.at,
            edited_by: None,
            stamps: Default::default(),
            deleted: false,
        },
        n.at,
    )
}

/// Make, close, and put off the items about new versions, as the records
/// say. Called when a record changes here, and by the watchdog's tick for
/// what came from other nodes and for dates that came.
pub fn tend(inner: &Arc<NodeInner>) {
    let rows = inner.store.standard_rows(None).unwrap_or_default();
    let all: Vec<&Use> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Use(u) => Some(u),
            _ => None,
        })
        .collect();
    if all.is_empty() {
        return;
    }
    let boards = inner.store.boards(false).unwrap_or_default();
    let catalogs = Catalogs::load(inner);
    let now = crate::store::now_epoch();
    // Someone who answers in the home's console has their own role there.
    let person = crate::caller::current()
        .unwrap_or_else(|| crate::caller::local(inner))
        .person
        .is_some();
    for u in all {
        let Some(b) = boards
            .iter()
            .find(|b| b.id == u.project && crate::join::out(b).is_none())
        else {
            continue;
        };
        if crate::projects::status(b) == "archived"
            || !crate::projects::work_on(b)
            || library::may(inner, &b.id, Cap::WorkWrite).is_err()
        {
            continue;
        }
        let mesh = crate::boards::mesh_of(inner, b);
        let home = !person && crate::holders::me(inner, &mesh).service;
        if home && !catalogs.holds(&mesh, &u.library) {
            continue;
        }
        if let Err(e) = tend_one(inner, &rows, (&catalogs, &mesh), u, now, home) {
            tracing::warn!(project = %b.id, name = %u.name, error = %e, "the item about a new version wasn't kept");
        }
    }
}

fn tend_one(
    inner: &Arc<NodeInner>,
    rows: &[Row],
    (catalogs, mesh): (&Catalogs, &str),
    u: &Use,
    now: f64,
    // A project home: it makes the item, and changes none.
    home: bool,
) -> Result<()> {
    let version = |k: u32| {
        rows.iter().find_map(|r| match r {
            Row::Version(v) if v.library == u.library && v.name == u.name && v.version == k => {
                Some(v)
            }
            _ => None,
        })
    };
    let n = rows
        .iter()
        .filter_map(|r| match r {
            Row::Version(v)
                if v.library == u.library
                    && v.name == u.name
                    && v.withdrawn.is_none()
                    && catalogs.allows(mesh, v) =>
            {
                Some(v)
            }
            _ => None,
        })
        .max_by_key(|v| v.version)
        .filter(|v| v.version > u.version);
    let mine: Vec<(WorkItem, About)> = inner
        .store
        .work_items(Some(&u.project))?
        .into_iter()
        .filter_map(|w| about(&w).map(|a| (w, a)))
        .filter(|(_, a)| a.library == u.library && a.name == u.name)
        .collect();
    let stands = |k: u32| catalogs.stands(mesh, &u.library, &u.name, k);
    // The version to decide about. Without the library here, the latest
    // that an item asks about and the catalog still lists.
    let library_here = rows
        .iter()
        .any(|r| matches!(r, Row::Version(v) if v.library == u.library && v.name == u.name));
    let top = match n {
        None if !library_here => mine
            .iter()
            .filter(|(w, a)| !w.deleted && stands(a.version) == Some(true))
            .map(|(_, a)| a.version)
            .max()
            .filter(|k| *k > u.version),
        n => n.map(|n| n.version),
    };
    for (w, a) in mine.iter().filter(|_| !home) {
        if w.deleted {
            continue;
        }
        let k = a.version;
        let latest = !u.removed && top == Some(k);
        if w.status == "done" {
            // The version that replaced it was withdrawn. A date it was put
            // off to still counts.
            let until = u
                .reviewed
                .as_ref()
                .filter(|r| r.version == k && r.word == "later")
                .and_then(|r| r.until)
                .filter(|t| *t > now);
            let asks = top.is_some_and(|n| library::undecided(u, n, now)) || until.is_some();
            if latest && a.replaced && asks {
                set(inner, w, a, "open", None, until, false)?;
            }
            continue;
        }
        let review = u.reviewed.as_ref().filter(|r| r.version == k);
        let because = if u.removed {
            Some("The project stopped using this standard.".to_owned())
        } else if u.version >= k {
            let note = review.map(|r| r.note.as_str()).unwrap_or("");
            Some(said("Taken", note))
        } else if let Some(r) = review.filter(|r| r.word == "differs") {
            Some(said("Differs", &r.note))
        } else if let Some(r) = review.filter(|r| r.word == "later" && r.until.is_none()) {
            Some(said("Later", &r.note))
        } else if let Some(r) = u
            .reviewed
            .as_ref()
            .filter(|r| r.version > k && !library::undecided(u, k, now) && r.until.is_none())
        {
            // The answer about a later version was on its way when this
            // item was made.
            Some(said(
                &format!("Answered with version {}", r.version),
                &r.note,
            ))
        } else if let Some(n) = top.filter(|n| *n > k) {
            set(
                inner,
                w,
                a,
                "done",
                Some(format!("Version {n} came after it.")),
                None,
                true,
            )?;
            continue;
        } else if version(k).is_some_and(|v| {
            v.withdrawn.is_some()
                || catalogs.says(mesh, &v.library, &v.name, k, &v.hash) == Some(Says::Withdrawn)
        }) || (!library_here && stands(k) == Some(false))
        {
            Some(format!("Version {k} was withdrawn."))
        } else {
            None
        };
        if let Some(r) = because {
            set(inner, w, a, "done", Some(r), None, false)?;
        } else if let Some(t) = review.and_then(|r| r.until) {
            if t > now && w.defer_until.is_none_or(|d| (d - t).abs() >= 1.0) {
                set(inner, w, a, "open", None, Some(t), false)?;
            }
        }
    }
    let Some(n) = n.filter(|n| !u.removed && library::to_review(u, n, now)) else {
        return Ok(());
    };
    let w = item(inner, u, n);
    if inner.store.work_item(&w.id)?.is_none() {
        work::save(inner, &w)?;
    }
    Ok(())
}

fn said(word: &str, note: &str) -> String {
    match note.trim() {
        "" => format!("{word}."),
        n => format!("{word}: {n}"),
    }
}

/// Change an item as the records say, with no one's claim left on it.
fn set(
    inner: &Arc<NodeInner>,
    w: &WorkItem,
    a: &About,
    status: &str,
    reason: Option<String>,
    until: Option<f64>,
    replaced: bool,
) -> Result<()> {
    let mut w = w.clone();
    w.status = status.to_owned();
    w.reason = reason;
    w.defer_until = until;
    let mut fields = vec!["status", "reason", "defer_until"];
    if status == "open" {
        w.assignee = None;
        w.claimed_on = None;
        w.claimed_at = None;
        fields.push("assignee");
    }
    if a.replaced != replaced {
        w.metadata["standard"] = json!(About {
            replaced,
            ..a.clone()
        });
        fields.push("metadata");
    }
    work::touch(&mut w, &fields, inner.store.hlc_now());
    work::save(inner, &w)
}

// ------------------------------------------------------------ the agent tools

/// The tools `standards_list`, `standards_get`, and `standards_review`.
pub fn tool(
    inner: &Arc<NodeInner>,
    me: &str,
    b: &Board,
    name: &str,
    args: &Value,
    // A side copy writes nothing: it gets the text, and the names of the
    // other files.
    write: bool,
) -> Result<String> {
    let s = |k: &str| {
        args.get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    if library::is_library(b) {
        bail!(
            "\u{201c}{}\u{201d} is a library. These tools read the standards that a project uses",
            b.name
        );
    }
    if name == "standards_list" {
        return Ok(list(inner, b));
    }
    let which = s("name").ok_or_else(|| anyhow!("missing 'name'"))?;
    let lib = s("library");
    let u = uses(inner, &b.id).into_iter().find(|u| {
        u.name == which && lib.is_none_or(|l| l == u.library || same_name(l, &u.library_name))
    });
    let Some(u) = u else {
        // Not one of the project's: a collection's, which everyone reads.
        if name == "standards_get" {
            if let Some(text) = unused(inner, b, lib, which)? {
                return Ok(text);
            }
        }
        bail!(
            "\u{201c}{}\u{201d} doesn't use a standard called {which:?}; standards_list lists them",
            b.name
        );
    };
    match name {
        "standards_get" if args.get("changes").and_then(|v| v.as_bool()) == Some(true) => {
            let copy = if crate::collections::only_so(inner, &u.library) {
                let copy = crate::collections::fetch(inner, &u.library, &u.name, None);
                Some(crate::pins::block(copy)??)
            } else {
                None
            };
            let v = changes_with(inner, &b.id, &u.library, &u.name, copy)?;
            let mut out = format!(
                "{} from version {} to {}, in \u{201c}{}\u{201d}.\n",
                u.name, v["from"], v["to"], u.library_name
            );
            for n in v["notes"].as_array().into_iter().flatten() {
                out.push_str(&format!(
                    "\nVersion {}: {}\n",
                    n[0],
                    n[1].as_str().unwrap_or("")
                ));
            }
            out.push('\n');
            out.push_str(v["diff"].as_str().unwrap_or(""));
            Ok(out)
        }
        "standards_get" => get(inner, me, b, &u, write),
        "standards_review" => {
            let word = s("word").ok_or_else(|| anyhow!("missing 'word'"))?;
            answer(inner, me, b, &u, word, s("note").unwrap_or(""), s("until"))
        }
        other => bail!("unknown tool {other:?}"),
    }
}

fn list(inner: &Arc<NodeInner>, b: &Board) -> String {
    let l = uses(inner, &b.id);
    let more = offered(inner, b, &l);
    if l.is_empty() {
        return format!("\u{201c}{}\u{201d} uses no standards.{more}", b.name);
    }
    let mut out = format!("\u{201c}{}\u{201d} uses {} standard(s):", b.name, l.len());
    for u in &l {
        out.push_str(&format!(
            "\n- {} (version {}, from \u{201c}{}\u{201d}): {}",
            u.name, u.version, u.library_name, u.description
        ));
        if let Some(why) = blocked(inner, b, u) {
            out.push_str(&format!(" Not available: {why}"));
        }
        if let Some(n) = newer(inner, u) {
            out.push_str(&format!(" Version {} is out", n.version));
            match &u.reviewed {
                Some(r) if r.version == n.version => {
                    out.push_str(&format!("; the project answered {}.", r.word))
                }
                _ => out.push('.'),
            }
        }
    }
    out.push_str(&more);
    out
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The text of a collection's pattern that the project doesn't use: an agent
/// reads it as its person does, to say whether it fits. None when no
/// collection of the project's organization has it.
fn unused(
    inner: &Arc<NodeInner>,
    b: &Board,
    lib: Option<&str>,
    name: &str,
) -> Result<Option<String>> {
    let mesh = crate::boards::mesh_of(inner, b);
    let c = Catalogs::load(inner);
    let l: Vec<(&str, &str)> = c
        .offered(&mesh)
        .into_iter()
        .filter(|(_, _, names)| names.contains(&name))
        .map(|(id, n, _)| (id, n))
        .filter(|(id, n)| lib.is_none_or(|l| l == *id || same_name(l, n)))
        .collect();
    let (id, lib) = match l[..] {
        [] => return Ok(None),
        [one] => one,
        _ => bail!(
            "more than one library has {name:?}: {}. Give its name as `library`",
            l.iter()
                .map(|(_, n)| format!("\u{201c}{n}\u{201d}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    let got = crate::pins::block(crate::collections::fetch(inner, id, name, None))??;
    let v = &got.version;
    let mut out = format!(
        "\u{201c}{}\u{201d} doesn't use this standard. You can read it to see whether it fits; don't build on it unless a person asks for that. A person who administers the project can add it in the console.\n\n{name} version {}, from the library \u{201c}{lib}\u{201d}.\n",
        b.name, v.version
    );
    let mut others = v
        .files
        .iter()
        .filter(|f| f.path != standard::MAIN)
        .peekable();
    if others.peek().is_some() {
        out.push_str("\nIts other files, which come with it when the project uses it:\n");
        for f in others {
            out.push_str(&format!("- {} ({} bytes)\n", f.path, f.size));
        }
    }
    let text = got.files.get(standard::MAIN);
    let text = text.ok_or_else(|| anyhow!("{name} has no text"))?;
    out.push('\n');
    out.push_str(&String::from_utf8_lossy(text));
    Ok(Some(out))
}

/// The patterns of the organization's collections that the project doesn't
/// use, for an agent to suggest.
fn offered(inner: &NodeInner, b: &Board, used: &[Use]) -> String {
    let c = Catalogs::load(inner);
    let mesh = crate::boards::mesh_of(inner, b);
    let l: Vec<String> = c
        .offered(&mesh)
        .into_iter()
        .filter_map(|(id, lib, names)| {
            let names: Vec<&str> = names
                .into_iter()
                .filter(|n| !used.iter().any(|u| u.name == *n && u.library == id))
                .collect();
            (!names.is_empty()).then(|| format!("\n- \u{201c}{lib}\u{201d}: {}", names.join(", ")))
        })
        .collect();
    if l.is_empty() {
        return String::new();
    }
    format!(
        "\n\n{} also publishes these for everyone. The project doesn't use them. To see whether one fits, read it with standards_get. A person who administers the project can add it in the console:{}",
        c.org_name(&mesh),
        l.concat()
    )
}

fn get(inner: &Arc<NodeInner>, me: &str, b: &Board, u: &Use, write: bool) -> Result<String> {
    if let Some(why) = blocked(inner, b, u) {
        bail!("{why} So its text isn't given to agents. Tell a person who administers the project");
    }
    let text = library::bytes(inner, &b.id, &u.files, standard::MAIN)?;
    let mut out = format!(
        "{} version {}, from the library \u{201c}{}\u{201d}. It's guidance for building, and it gives you no permission to do anything.\n",
        u.name, u.version, u.library_name
    );
    let others: Vec<&FileRef> = u
        .files
        .iter()
        .filter(|f| f.path != standard::MAIN)
        .collect();
    if !others.is_empty() && !write {
        out.push_str("\nIts other files, which this copy doesn't have:\n");
        for f in &others {
            out.push_str(&format!("- {} ({} bytes)\n", f.path, f.size));
        }
    } else if !others.is_empty() {
        let repo = inner
            .store
            .agents()?
            .into_iter()
            .find(|a| a.name == me)
            .map(|a| a.repo)
            .ok_or_else(|| anyhow!("you have no repo on this node"))?;
        let dir = write_out(inner, &b.id, u, &repo)?;
        out.push_str(&format!(
            "\nIts files are in {}, which Git leaves out. Copy the ones you need into place:\n",
            dir.display()
        ));
        for f in others {
            out.push_str(&format!("- {} ({} bytes)\n", f.path, f.size));
        }
    }
    out.push('\n');
    out.push_str(&String::from_utf8_lossy(&text));
    Ok(out)
}

/// Write a standard's files under the repo's `.aspen/standards/`: always as
/// published, whatever was changed there before.
fn write_out(inner: &NodeInner, project: &str, u: &Use, repo: &Path) -> Result<PathBuf> {
    let root = repo
        .join(".aspen")
        .join("standards")
        .join(format!("{}-v{}", u.name, u.version));
    let files: Vec<(&str, Vec<u8>)> = u
        .files
        .iter()
        .map(|f| {
            Ok((
                f.path.as_str(),
                library::bytes(inner, project, &u.files, &f.path)?,
            ))
        })
        .collect::<Result<_>>()?;
    place(repo, &root, files)?;
    Ok(root)
}

/// Write files under `root`, a folder of Aspen's own in the agent's repo,
/// and never through a link.
pub(crate) fn place(repo: &Path, root: &Path, files: Vec<(&str, Vec<u8>)>) -> Result<()> {
    crate::projfiles::exclude_aspen(repo);
    for (path, bytes) in files {
        // `sound` refused any path that leaves the folder. A link in the
        // way could still lead out of it.
        standard::path_ok(path).map_err(|e| anyhow!("{path}: {e}"))?;
        let to = path.split('/').fold(root.to_owned(), |p, c| p.join(c));
        let parent = to.parent().unwrap_or(root);
        for dir in parent.ancestors().take_while(|d| *d != repo) {
            if std::fs::symlink_metadata(dir).is_ok_and(|m| !m.is_dir()) {
                bail!("{} is a link or a file, not a folder", dir.display());
            }
        }
        std::fs::create_dir_all(parent)?;
        match std::fs::symlink_metadata(&to) {
            Ok(m) if m.is_file() && std::fs::read(&to).is_ok_and(|b| b == bytes) => {}
            Ok(m) if m.is_dir() => bail!("{} is a folder", to.display()),
            Ok(_) => {
                std::fs::remove_file(&to)?;
                std::fs::write(&to, &bytes)?;
            }
            Err(_) => std::fs::write(&to, &bytes)?,
        }
        #[cfg(unix)]
        if standard::executable(&bytes) {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

/// An agent's answer about a new version. It can put the version off or go
/// another way. Taking it brings new files to every member, so for that it
/// asks a person who administers the project: the item goes to them.
fn answer(
    inner: &Arc<NodeInner>,
    me: &str,
    b: &Board,
    u: &Use,
    word: &str,
    note: &str,
    until: Option<&str>,
) -> Result<String> {
    let until = until
        .map(|d| {
            crate::when::day_start(d)
                .map(|t| t as f64)
                .ok_or_else(|| anyhow!("'until' is a date like 2027-01-15, not {d:?}"))
        })
        .transpose()?;
    if until.is_some() && word != "later" {
        bail!("'until' goes with 'later'");
    }
    if until.is_some_and(|t| t <= crate::store::now_epoch()) {
        bail!("'until' is a date that has passed");
    }
    if word != "taken" {
        // The record keeps the person; the note says which agent.
        let by = format!("@{}", crate::addr::bare(me));
        let note = match note.trim() {
            "" => format!("({by})"),
            n => format!("{n} ({by})"),
        };
        let u = library::review(inner, &b.id, &u.library, &u.name, word, &note, until)?;
        let v = u.reviewed.as_ref().map_or(0, |r| r.version);
        return Ok(format!(
            "Recorded {word} for version {v} of {}. The project stays on version {}.{}",
            u.name,
            u.version,
            match until {
                Some(t) => format!(
                    " The question comes back on {}.",
                    crate::when::day(t as i64).unwrap_or_default()
                ),
                None => String::new(),
            }
        ));
    }
    let n = newer(inner, u)
        .ok_or_else(|| anyhow!("there is no newer version of {} to review", u.name))?;
    let id = item_id(&b.id, &u.library, &u.name, n.version);
    if !crate::projects::work_on(b) || inner.store.work_item(&id)?.is_none() {
        bail!("a person who administers the project takes a new version. Ask them with bus_send");
    }
    let c = crate::caller::local(inner);
    let who = match &c.person {
        Some(p) if !c.mesh_owner && library::may(inner, &b.id, Cap::ProjectAdmin).is_ok() => {
            format!("person:{}", p.id)
        }
        _ => "operator".to_owned(),
    };
    let ask = match note.trim() {
        "" => format!("asks to take version {}.", n.version),
        t => format!("asks to take version {}. {t}", n.version),
    };
    work::update(
        inner,
        b,
        me,
        &id,
        work::Patch {
            note: Some(ask),
            status: Some("open".into()),
            assignee: Some(who),
            ..Default::default()
        },
    )?;
    Ok(format!(
        "Asked for version {} of {}: {id} is with the person who can take it. Until they do, the project stays on version {}.",
        n.version, u.name, u.version
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::DraftPatch;
    use standard::Files;

    fn folder(more: &str, script: Option<&str>) -> Files {
        let mut f = Files::new();
        f.insert(
            "SKILL.md".into(),
            format!("---\nname: sign-in\ndescription: When people sign in\n---\n\n# Sign-in\n\n## How\n\nUse `run.sh`.\n{more}\n").into_bytes(),
        );
        if let Some(s) = script {
            f.insert("files/run.sh".into(), s.as_bytes().to_vec());
        }
        f
    }

    fn publish(n: &Arc<NodeInner>, lib: &str, files: Files, note: &str) -> Version {
        let d = library::save_draft(
            n,
            lib,
            None,
            DraftPatch {
                files: Some(files),
                ..Default::default()
            },
        )
        .unwrap();
        library::publish(n, lib, &d.id, note).unwrap().0
    }

    fn items(n: &Arc<NodeInner>) -> Vec<WorkItem> {
        let mut v: Vec<WorkItem> = work::items(n, "app")
            .into_iter()
            .filter(|w| about(w).is_some())
            .collect();
        v.sort_by_key(|w| about(w).unwrap().version);
        v
    }

    fn setup(dir: &Path) -> (crate::node::Node, String) {
        let node = crate::node::Node::open(&dir.join("data")).unwrap();
        let n = &node.inner;
        let lib = library::create(n, "Rust apps", "", None).unwrap();
        crate::boards::patch_and_notify(
            n,
            &json!({ "id": "app", "name": "App", "settings": { "work": true } }),
        )
        .unwrap();
        publish(n, &lib, folder("one", Some("#!/bin/sh\n")), "first");
        library::choose(n, "app", &lib, "sign-in", None).unwrap();
        (node, lib)
    }

    fn app(n: &Arc<NodeInner>) -> Board {
        crate::boards::find(n, "app").unwrap()
    }

    #[tokio::test]
    async fn a_new_version_is_one_item_that_closes_with_an_answer() {
        let t = tempfile::tempdir().unwrap();
        let (node, lib) = setup(t.path());
        let n = &node.inner;
        assert!(items(n).is_empty());
        assert!(line(n, &app(n)).contains("builds on these standards: sign-in."));

        publish(n, &lib, folder("two", Some("#!/bin/sh\n")), "Safer tokens.");
        let l = items(n);
        assert_eq!(l.len(), 1);
        assert!(l[0].body.contains("**Version 2:** Safer tokens."));
        assert!(l[0].body.contains("`SKILL.md` changed"));
        assert!(!l[0].body.contains("run.sh"));
        // Looked at again, or made on another node: the same item.
        tend(n);
        assert_eq!(items(n), l);
        let u = &uses(n, "app")[0];
        assert_eq!(item(n, u, &newer(n, u).unwrap()).stamps, l[0].stamps);

        // A plain close leaves the question open.
        assert!(work::close(n, &app(n), "a@r", &l[0].id, "done").is_err());

        // Later, with a date: not ready before it, and the same item after.
        let soon = (crate::store::now_epoch() + 3600.0).round();
        library::review(n, "app", &lib, "sign-in", "later", "busy", Some(soon)).unwrap();
        let w = &items(n)[0];
        assert_eq!((w.status.as_str(), w.defer_until), ("open", Some(soon)));
        assert!(work::ready(n, "app", None).is_empty());

        // A third version replaces the question about the second.
        publish(n, &lib, folder("three", None), "No script.");
        let l = items(n);
        assert_eq!(
            (l[0].status.as_str(), l[1].status.as_str()),
            ("done", "open")
        );
        assert!(l[1].body.contains("**Version 2:**") && l[1].body.contains("**Version 3:**"));
        assert!(l[1].body.contains("`files/run.sh` removed"));

        // Withdrawn: the second is the question again.
        library::mark(n, &lib, "sign-in", 3, "withdrawn", "broken").unwrap();
        let l = items(n);
        assert_eq!(
            (l[0].status.as_str(), l[1].status.as_str()),
            ("open", "done")
        );
        assert_eq!(l[0].defer_until, Some(soon));
        assert_eq!(l[1].reason.as_deref(), Some("Version 3 was withdrawn."));

        library::review(n, "app", &lib, "sign-in", "taken", "for the fix", None).unwrap();
        let l = items(n);
        assert_eq!(l[0].reason.as_deref(), Some("Taken: for the fix"));
        assert_eq!(uses(n, "app")[0].version, 2);
        tend(n);
        assert_eq!(items(n), l);
    }

    #[tokio::test]
    async fn no_item_without_the_version_that_would_explain_it() {
        // Another node's item came before the version it's about: this node
        // can't say that it was withdrawn.
        let t = tempfile::tempdir().unwrap();
        let (node, lib) = setup(t.path());
        let n = &node.inner;
        let v2 = publish(n, &lib, folder("two", None), "");
        let u = &uses(n, "app")[0];
        let ghost = Version { version: 9, ..v2 };
        work::save(n, &item(n, u, &ghost)).unwrap();
        tend(n);
        assert!(items(n)
            .iter()
            .any(|w| about(w).unwrap().version == 9 && w.status == "open"));

        library::drop_use(n, "app", &lib, "sign-in").unwrap();
        assert!(items(n).iter().all(|w| w.status == "done"));
    }

    #[tokio::test]
    async fn an_agent_reads_answers_and_asks() {
        let t = tempfile::tempdir().unwrap();
        let (node, lib) = setup(t.path());
        let n = &node.inner;
        let b = app(n);
        let run = |name: &str, args: Value| tool(n, "a@r", &b, name, &args, true);
        assert!(run("standards_list", json!({}))
            .unwrap()
            .contains("version 1"));
        publish(n, &lib, folder("two", None), "Safer tokens.");
        assert!(run("standards_list", json!({}))
            .unwrap()
            .contains("Version 2 is out."));

        let d = run(
            "standards_get",
            json!({ "name": "sign-in", "changes": true }),
        )
        .unwrap();
        assert!(
            d.contains("-one\n+two") && d.contains("Safer tokens."),
            "{d}"
        );
        assert!(d.contains("--- files/run.sh\n+++ /dev/null"), "{d}");

        // It can't take the version: the item goes to the operator.
        let r = run(
            "standards_review",
            json!({ "name": "sign-in", "word": "taken", "note": "It fixes our bug." }),
        )
        .unwrap();
        assert!(r.contains("stays on version 1"), "{r}");
        let w = &items(n)[0];
        assert_eq!(w.assignee.as_deref(), Some("operator"));
        assert!(w.body.contains("asks to take version 2. It fixes our bug."));
        assert_eq!(uses(n, "app")[0].version, 1);

        for bad in [
            json!({ "name": "nope", "word": "later" }),
            json!({ "name": "sign-in", "word": "never" }),
            json!({ "name": "sign-in", "word": "later", "until": "soon" }),
            json!({ "name": "sign-in", "word": "later", "until": "2020-01-01" }),
            json!({ "name": "sign-in", "word": "differs", "until": "2999-01-01" }),
        ] {
            assert!(run("standards_review", bad.clone()).is_err(), "{bad}");
        }
        run(
            "standards_review",
            json!({ "name": "sign-in", "word": "differs", "note": "We use another." }),
        )
        .unwrap();
        assert_eq!(
            items(n)[0].reason.as_deref(),
            Some("Differs: We use another. (@a)")
        );
        assert!(run("standards_list", json!({}))
            .unwrap()
            .contains("answered differs"));
        assert!(run(
            "standards_review",
            json!({ "name": "sign-in", "word": "taken" })
        )
        .is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn files_are_written_as_published_and_never_through_a_link() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let (node, _) = setup(t.path());
        let n = &node.inner;
        let u = &uses(n, "app")[0];
        let repo = t.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let dir = write_out(n, "app", u, &repo).unwrap();
        let sh = dir.join("files/run.sh");
        assert_eq!(
            std::fs::metadata(&sh).unwrap().permissions().mode() & 0o111,
            0o111
        );
        std::fs::write(&sh, "changed").unwrap();
        write_out(n, "app", u, &repo).unwrap();
        assert_eq!(std::fs::read(&sh).unwrap(), b"#!/bin/sh\n");

        // A file that is a link: replaced, and what it pointed to stays.
        let out = t.path().join("outside");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("x"), "mine").unwrap();
        std::fs::remove_file(&sh).unwrap();
        std::os::unix::fs::symlink(out.join("x"), &sh).unwrap();
        write_out(n, "app", u, &repo).unwrap();
        assert_eq!(std::fs::read(out.join("x")).unwrap(), b"mine");
        assert_eq!(std::fs::read(&sh).unwrap(), b"#!/bin/sh\n");

        // A folder that is a link: refused.
        for at in [".aspen", ".aspen/standards"] {
            let repo = t.path().join(format!("r{}", at.len()));
            std::fs::create_dir_all(repo.join(at).parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&out, repo.join(at)).unwrap();
            assert!(write_out(n, "app", u, &repo).is_err());
        }
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
    }
}
