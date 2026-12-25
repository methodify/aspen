//! What an agent on a library works with (w-6182; docs/LIBRARIES.md).
//!
//! The list of patterns, the open questions, and what was decided are
//! records (library.rs), so nothing is lost when a long conversation is
//! compacted. The agent reads and changes them with the `library_*` tools.
//!
//! A draft's files are a folder in the agent's own repo while it works on
//! them, under `.aspen/library/`, which Git leaves out. It edits them with
//! its own tools, and `library_save` makes the draft of what's there. A
//! file that `library_copy` brought keeps where it came from, so that a
//! person can review what the librarian changed, and not the whole file.
//!
//! Accepting, publishing, and withdrawing are a person's: no tool does
//! them. When a person decides something in the console, the agent hears.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use aspen_wire::standard::{self, Files};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::library::{self, Draft, DraftPatch, Note, NotePatch, Row, Version, Which};
use crate::node::{Node, NodeInner};
use crate::placeholders;
use crate::sources;
use crate::store::Board;

/// Decisions and answers that the list shows in full.
const DECISIONS: usize = 30;
const LOOK_MAX: usize = 8000;

// --------------------------------------------------------------- the folder

/// What the folder was made from, beside it as `<name>.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Desk {
    /// The draft it's of, and that draft's last change that it knows.
    draft: Option<String>,
    edited: f64,
    /// The files' hash when they were written here or saved.
    hash: String,
    /// Path → `repo@node@commit:path`.
    #[serde(default)]
    from: BTreeMap<String, String>,
}

struct Folder {
    repo: PathBuf,
    /// The files.
    dir: PathBuf,
    desk: PathBuf,
}

impl Folder {
    fn of(inner: &NodeInner, me: &str, lib: &Board, name: &str) -> Result<Folder> {
        if !standard::name_ok(name) {
            bail!(
                "a standard's name is lowercase letters, digits, and single hyphens, not {name:?}"
            );
        }
        let repo = inner
            .store
            .agents()?
            .into_iter()
            .find(|a| a.name == me)
            .map(|a| a.repo)
            .ok_or_else(|| anyhow!("you have no repo on this node"))?;
        // By id: a library can be renamed while a draft is open.
        let at = repo.join(".aspen").join("library").join(&lib.id);
        Ok(Folder {
            dir: at.join(name),
            desk: at.join(format!("{name}.json")),
            repo,
        })
    }
    fn desk(&self) -> Option<Desk> {
        serde_json::from_slice(&std::fs::read(&self.desk).ok()?).ok()
    }
    fn keep(&self, d: &Desk) -> Result<()> {
        if let Some(p) = self.desk.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::write(&self.desk, serde_json::to_vec_pretty(d)?)?;
        Ok(())
    }
    fn is_there(&self) -> bool {
        std::fs::symlink_metadata(&self.dir).is_ok_and(|m| m.is_dir())
    }
    fn files(&self) -> Result<Files> {
        let mut f = Files::new();
        if self.is_there() {
            library::read_dir(&self.dir, &self.dir, &mut f)?;
        }
        Ok(f)
    }
    /// Whether the agent changed the files since they were written or saved.
    fn changed(&self) -> Result<bool> {
        let f = self.files()?;
        Ok(!f.is_empty() && self.desk().is_none_or(|d| d.hash != standard::hash(&f)))
    }
}

// ------------------------------------------------------------- the library

/// The library that the agent means: the one it names, or its only one.
fn lib_of(inner: &Arc<NodeInner>, me: &str, which: &str) -> Result<Board> {
    let mut mine: Vec<Board> = crate::projects::of_agent(inner, me)
        .into_iter()
        .filter(library::is_library)
        .collect();
    if !which.is_empty() {
        mine.retain(|b| b.id == which || b.name.eq_ignore_ascii_case(which));
    }
    match mine.len() {
        1 => Ok(mine.remove(0)),
        0 if which.is_empty() => bail!("you're on no library"),
        0 => bail!("you're on no library called {which:?}"),
        _ => bail!(
            "you're on several libraries; say which, with 'library': {}",
            mine.iter()
                .map(|b| b.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn draft(inner: &Arc<NodeInner>, lib: &str, name: &str) -> Option<Draft> {
    library::shown(inner, lib)
        .into_iter()
        .filter_map(|r| match r {
            Row::Draft(d) if d.name == name => Some(d),
            _ => None,
        })
        .max_by(|a, b| a.edited.total_cmp(&b.edited))
}

fn list(inner: &Arc<NodeInner>, lib: &Board) -> String {
    let rows = library::shown(inner, &lib.id);
    let notes = library::notes(inner, &lib.id);
    let look = |name: &str| -> String {
        let ids: Vec<&str> = notes
            .iter()
            .filter(|n| n.asks_to_look(name))
            .map(|n| n.id.as_str())
            .collect();
        if ids.is_empty() {
            String::new()
        } else {
            format!(" LOOK AGAIN, because of {}", ids.join(", "))
        }
    };
    let mut out = format!("Library \u{201c}{}\u{201d} (id {}).", lib.name, lib.id);
    if let Some(c) = crate::projects::charter(lib) {
        out.push_str(&format!("\nWhat belongs in it: {c}"));
    }
    let mut drafts: Vec<&Draft> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Draft(d) => Some(d),
            _ => None,
        })
        .collect();
    drafts.sort_by(|a, b| a.name.cmp(&b.name));
    let versions = library::versions(&rows);
    for (state, head) in [
        ("wanted", "Asked for by a person, to be written"),
        ("draft", "Drafts, for a person to review"),
        ("accepted", "Accepted, not published yet"),
        ("found", "Found, and not written"),
        ("skipped", "Not wanted: don't suggest these again"),
    ] {
        let l: Vec<&&Draft> = drafts.iter().filter(|d| d.state == state).collect();
        if l.is_empty() {
            continue;
        }
        out.push_str(&format!("\n\n{head}:"));
        for d in l {
            out.push_str(&format!("\n- {}: {}", d.name, d.description));
            if let Some(v) = versions.get(&d.name).and_then(|v| v.first()) {
                out.push_str(&format!(" (a change to version {})", v.version));
            }
            if state == "draft" || state == "accepted" {
                let c = library::check(inner, &lib.id, &d.files);
                for r in c["reasons"].as_array().into_iter().flatten() {
                    out.push_str(&format!(
                        "\n  can't be published: {}",
                        r.as_str().unwrap_or("")
                    ));
                }
            }
            if state != "skipped" {
                out.push_str(&look(&d.name));
            }
        }
    }
    let live: Vec<&&Version> = versions
        .values()
        .filter_map(|v| v.iter().find(|v| v.withdrawn.is_none()))
        .collect();
    if !live.is_empty() {
        out.push_str("\n\nPublished:");
        for v in live {
            out.push_str(&format!(
                "\n- {} (version {}): {}{}",
                v.name,
                v.version,
                v.description,
                look(&v.name)
            ));
        }
    }
    let (order, names) = (library::order(&rows), library::names_in(&rows));
    if !order.is_empty() {
        let at: Vec<&str> = order
            .iter()
            .map(String::as_str)
            .filter(|n| names.contains(n))
            .collect();
        out.push_str(&format!(
            "\n\nYour order, first to last: {}.",
            at.join(", ")
        ));
        let left: Vec<&str> = names.into_iter().filter(|n| !at.contains(n)).collect();
        if !left.is_empty() {
            out.push_str(&format!(
                " Without a place: {}. To place them, call library_order with the whole list.",
                left.join(", ")
            ));
        }
    }
    let line = |n: &Note| {
        let mut l = format!("\n- {}: {}", n.id, n.text);
        if !n.touches.is_empty() {
            l.push_str(&format!(" [{}]", n.touches.join(", ")));
        }
        if let Some(a) = &n.answer {
            l.push_str(&format!("\n  Answer: {}", a.text));
        }
        l
    };
    let open: Vec<&Note> = notes
        .iter()
        .filter(|n| n.what == "question" && n.answer.is_none())
        .collect();
    if !open.is_empty() {
        out.push_str("\n\nQuestions that wait for the person:");
        out.extend(open.iter().map(|n| line(n)));
    }
    // What still asks for work comes first, whatever its age.
    let (due, done): (Vec<&Note>, Vec<&Note>) = notes
        .iter()
        .filter(|n| n.decided())
        .partition(|n| n.touches.iter().any(|t| n.asks_to_look(t)));
    if !due.is_empty() || !done.is_empty() {
        out.push_str("\n\nDecided by the person, newest first:");
        let more = (due.len() + done.len()).saturating_sub(DECISIONS.max(due.len()));
        let room = DECISIONS.saturating_sub(due.len());
        out.extend(due.iter().chain(done.iter().take(room)).map(|n| line(n)));
        if more > 0 {
            out.push_str(&format!(
                "\n- and {more} older. To see those about one standard, call library_list with its name."
            ));
        }
    }
    let faults: Vec<&Note> = notes
        .iter()
        .filter(|n| n.what == "fault" && n.sent.is_none())
        .collect();
    if !faults.is_empty() {
        out.push_str("\n\nFaults you saw in the source projects:");
        out.extend(faults.iter().map(|n| line(n)));
    }
    out
}

/// One standard: its state, its files, and every decision about it.
fn one(inner: &Arc<NodeInner>, lib: &Board, name: &str) -> Result<String> {
    let d = draft(inner, &lib.id, name);
    let rows = library::shown(inner, &lib.id);
    let versions = library::versions(&rows).remove(name).unwrap_or_default();
    if d.is_none() && versions.is_empty() {
        bail!("the library has nothing called {name:?}; library_list names what it has");
    }
    let mut out = name.to_owned();
    if let Some(d) = &d {
        out.push_str(&format!("\n{}: {}", d.state, d.description));
        for f in &d.files {
            out.push_str(&format!("\n  {}", f.path));
            if let Some(from) = &f.from {
                out.push_str(&format!(" (from {from})"));
            }
        }
    }
    for v in versions {
        out.push_str(&format!(
            "\nversion {}{}: {}",
            v.version,
            if v.withdrawn.is_some() {
                ", withdrawn"
            } else {
                ""
            },
            v.note
        ));
    }
    for n in library::notes(inner, &lib.id) {
        if n.touches.iter().any(|t| t == name) {
            out.push_str(&format!("\n{} {}: {}", n.what, n.id, n.text));
            if let Some(a) = &n.answer {
                out.push_str(&format!("\n  Answer: {}", a.text));
            }
        }
    }
    Ok(out)
}

/// Put a draft's files, or a published version's, in the agent's folder.
fn open(inner: &Arc<NodeInner>, me: &str, lib: &Board, name: &str, over: bool) -> Result<String> {
    let f = Folder::of(inner, me, lib, name)?;
    if !over && f.changed()? {
        bail!(
            "{} has changes that aren't saved. Save them with library_save, or pass over: true to \
             lose them",
            f.dir.display()
        );
    }
    let d = draft(inner, &lib.id, name).filter(|d| !d.files.is_empty() || d.state != "draft");
    let (files, mut desk, what) = match d {
        Some(d) if !d.files.is_empty() => {
            let from = d
                .files
                .iter()
                .filter_map(|f| Some((f.path.clone(), f.from.clone()?)))
                .collect();
            let desk = Desk {
                draft: Some(d.id),
                edited: d.edited,
                from,
                ..Default::default()
            };
            (d.files, desk, format!("the draft ({})", d.state))
        }
        d => {
            let v = library::newest(inner, &lib.id, name);
            if v.is_none() && d.is_none() {
                bail!(
                    "the library has nothing called {name:?}. To start it, make {} with a SKILL.md \
                     in it, and call library_save",
                    f.dir.display()
                );
            }
            let desk = Desk {
                draft: d.as_ref().map(|d| d.id.clone()),
                edited: d.as_ref().map_or(0.0, |d| d.edited),
                from: v
                    .as_ref()
                    .map(|v| library::origin(inner, &lib.id, name, v.version))
                    .unwrap_or_default(),
                ..Default::default()
            };
            match v {
                Some(v) => (v.files, desk, format!("version {}", v.version)),
                None => (vec![], desk, "not written yet".to_owned()),
            }
        }
    };
    let bytes: Vec<(&str, Vec<u8>)> = files
        .iter()
        .map(|r| {
            Ok((
                r.path.as_str(),
                library::bytes(inner, &lib.id, &files, &r.path)?,
            ))
        })
        .collect::<Result<_>>()?;
    // A file that the draft no longer has must not come back with a save.
    if f.is_there() {
        std::fs::remove_dir_all(&f.dir)?;
    }
    crate::standards::place(&f.repo, &f.dir, bytes)?;
    std::fs::create_dir_all(&f.dir)?;
    desk.hash = standard::hash(&f.files()?);
    f.keep(&desk)?;
    let mut out = format!("{name}, {what}, is in {}", f.dir.display());
    for r in &files {
        out.push_str(&format!("\n- {}", r.path));
        if let Some(from) = desk.from.get(&r.path) {
            out.push_str(&format!(" (from {from})"));
        }
    }
    out.push_str("\n\nChange the files there with your own tools, then call library_save.");
    Ok(out)
}

/// Copy a file from a source's repository into the folder of a draft.
fn copy(
    inner: &Arc<NodeInner>,
    me: &str,
    lib: &Board,
    name: &str,
    repo: &str,
    path: &str,
    to: &str,
) -> Result<String> {
    let f = Folder::of(inner, me, lib, name)?;
    let to = if to.is_empty() {
        format!("files/{}", path.rsplit('/').next().unwrap_or(path))
    } else {
        to.replace('\\', "/")
    };
    standard::path_ok(&to).map_err(|e| anyhow!("{to}: {e}"))?;
    // A folder with nothing saved from it yet is a new one, unless the
    // library has the standard already.
    if !f.is_there() && draft(inner, &lib.id, name).is_some_and(|d| !d.files.is_empty()) {
        bail!("the library has a draft of {name}. Call library_open first");
    }
    let (bytes, from) = sources::copy(inner, me, repo, path)?;
    let size = bytes.len();
    let map = placeholders::map(inner, &lib.id)?;
    let (bytes, put) = match crate::projfiles::as_text(&bytes) {
        Some(t) => {
            let (t, put) = placeholders::apply(&map, t);
            (t.into_bytes(), put)
        }
        None => (bytes, BTreeMap::new()),
    };
    let left = placeholders::left(&map, &Files::from([(to.clone(), bytes.clone())]));
    crate::standards::place(&f.repo, &f.dir, vec![(to.as_str(), bytes)])?;
    let mut desk = match f.desk() {
        Some(d) => d,
        None => fresh(inner, lib, name),
    };
    desk.from.insert(to.clone(), from.clone());
    f.keep(&desk)?;
    let mut out = format!(
        "Copied {from} ({size} bytes) to {}.",
        f.dir.join(&to).display()
    );
    if !put.is_empty() {
        let l: Vec<String> = put.iter().map(|(p, n)| format!("{p} ({n})")).collect();
        out.push_str(&format!(" Placeholders put in: {}.", l.join(", ")));
    }
    if !left.is_empty() {
        out.push_str(&format!(
            " Still there, because it's in another case or in a name: {}.",
            left.join("; ")
        ));
    }
    out.push_str(
        " Look for what else is that project's own, such as names, addresses, and ids. Add each to the \
         map with library_placeholder, and change it in the file, before you call library_save.",
    );
    Ok(out)
}

/// `library_placeholder`: see the map, or change it.
fn placeholder(inner: &Arc<NodeInner>, lib: &Board, args: &Value) -> Result<String> {
    // Who may write in the library may say what stays out of it.
    library::may(inner, &lib.id, crate::authz::Cap::MemoryWrite)?;
    let s = |k: &str| {
        args.get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let drop = args.get("drop").and_then(|v| v.as_bool()) == Some(true);
    let (value, to) = match (s("value"), s("placeholder")) {
        (None, None) if !drop => {
            let m = placeholders::map(inner, &lib.id)?;
            if m.is_empty() {
                return Ok("The map is empty.".into());
            }
            let l: Vec<String> = m
                .iter()
                .map(|(v, p)| format!("- {v} \u{2192} {p}"))
                .collect();
            return Ok(format!(
                "Value \u{2192} placeholder. The values stay on this machine: don't write one in a \
                 standard, a note, or a message.\n{}",
                l.join("\n")
            ));
        }
        (Some(v), Some(p)) if !drop => (v, Some(p)),
        (Some(v), None) if drop => (v, None),
        _ => bail!("pass 'value' and 'placeholder', or 'value' and drop: true"),
    };
    let m = placeholders::set(inner, &lib.id, value, to)?;
    let Some(to) = to else {
        return Ok(format!("Taken out. The map has {} now.", m.len()));
    };
    // What was written before it was in the map.
    let one = placeholders::Map::from([(value.to_owned(), to.to_owned())]);
    let rows = library::shown(inner, &lib.id);
    let mut at = Vec::new();
    for r in &rows {
        if let Row::Draft(d) = r {
            if held(inner, &lib.id, &one, &d.files) {
                at.push(format!("the draft of {}", d.name));
            }
        }
    }
    for (name, vs) in library::versions(&rows) {
        if let Some(v) = vs.iter().find(|v| v.withdrawn.is_none()) {
            if held(inner, &lib.id, &one, &v.files) {
                at.push(format!(
                    "version {} of {name}, which is published",
                    v.version
                ));
            }
        }
    }
    let mut out = format!("In the map, which has {} now.", m.len());
    if !at.is_empty() {
        out.push_str(&format!(
            " The value is already in {}. Open each one, put {to} in, and save it. Tell the person \
             about a published one: they decide whether to withdraw it.",
            at.join(", and in ")
        ));
    }
    Ok(out)
}

fn held(
    inner: &NodeInner,
    lib: &str,
    m: &placeholders::Map,
    files: &[crate::library::FileRef],
) -> bool {
    library::load(inner, lib, files).is_ok_and(|f| !placeholders::left(m, &f).is_empty())
}

/// The record beside a folder that the agent started by itself.
fn fresh(inner: &Arc<NodeInner>, lib: &Board, name: &str) -> Desk {
    let d = draft(inner, &lib.id, name).filter(|d| d.files.is_empty());
    Desk {
        edited: d.as_ref().map_or(0.0, |d| d.edited),
        draft: d.map(|d| d.id),
        ..Default::default()
    }
}

/// Make the draft of what's in the folder. Without a folder, it's an entry
/// in the list: something found, or not wanted.
fn save(inner: &Arc<NodeInner>, me: &str, lib: &Board, args: &Value) -> Result<String> {
    let s = |k: &str| {
        args.get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let name = s("name").ok_or_else(|| anyhow!("missing 'name'"))?;
    let f = Folder::of(inner, me, lib, name)?;
    let held = draft(inner, &lib.id, name);
    let state = s("state");
    if let Some(st) = state {
        if !["found", "skipped", "draft"].contains(&st) {
            bail!("'state' is found, draft, or skipped. A person accepts and publishes, in the console");
        }
    }
    if held.as_ref().is_some_and(|d| d.state == "skipped") && state.is_none() {
        bail!(
            "a person said that the library doesn't want {name}. If they changed their mind, pass \
             state: \"draft\""
        );
    }
    let files = f.files()?;
    let only_listed = matches!(state, Some("found" | "skipped"));
    if files.is_empty() || only_listed {
        if state == Some("draft") || state.is_none() {
            bail!(
                "{} has no files. Write a SKILL.md there first, or pass state: \"found\" to put it in \
                 the list without a text",
                f.dir.display()
            );
        }
        let description = s("description");
        if held.is_none() && description.is_none() {
            bail!("say what it is in one line, with 'description'");
        }
        let d = library::save_draft(
            inner,
            &lib.id,
            held.as_ref().map(|d| d.id.as_str()),
            DraftPatch {
                name: Some(name.into()),
                title: s("title").map(str::to_owned),
                description: description.map(str::to_owned),
                state: state.map(str::to_owned),
                ..Default::default()
            },
        )?;
        let order = library::shown(inner, &lib.id);
        let order = library::order(&order);
        let unplaced = d.state == "found" && !order.is_empty() && !order.contains(&d.name);
        return Ok(format!(
            "{} is in the list as {}.{}",
            d.name,
            d.state,
            if unplaced {
                " It has no place in your order yet: see library_order."
            } else {
                ""
            }
        ));
    }
    let mut desk = f.desk().unwrap_or_else(|| fresh(inner, lib, name));
    if let Some(d) = &held {
        if desk.draft.as_deref() != Some(&d.id) || d.edited > desk.edited {
            bail!(
                "the draft of {name} was changed since you opened it, on {}. Copy what you changed \
                 to another place, call library_open with over: true, and put your changes in again",
                d.edited_by.node
            );
        }
    }
    let mut files = files;
    let rows = library::shown(inner, &lib.id);
    let names: Vec<String> = library::versions(&rows)
        .into_keys()
        .chain(rows.iter().filter_map(|r| match r {
            Row::Draft(d) => Some(d.name.clone()),
            _ => None,
        }))
        .collect();
    if let Some(t) = files
        .get(standard::MAIN)
        .and_then(|b| library::linked(b, &names))
    {
        files.insert(standard::MAIN.into(), t.into_bytes());
    }
    if let Ok(r) = standard::read(&files) {
        if r.header.name != name {
            bail!(
                "its SKILL.md says the name is {:?}, and the folder is {name:?}",
                r.header.name
            );
        }
        if library::newest(inner, &lib.id, name).is_some_and(|v| v.hash == r.hash) {
            return Ok(format!(
                "{name} is the same as the published version. Nothing was saved."
            ));
        }
    }
    let map = placeholders::map(inner, &lib.id)?;
    let left = placeholders::left(&map, &files);
    if !left.is_empty() {
        bail!(
            "{name} still has values from the library's map, so it isn't saved:\n- {}\nPut the \
             placeholder in each place. If a word there is meant as itself, take it out of the map with \
             library_placeholder.",
            left.join("\n- ")
        );
    }
    let unsaid = unsaid(&map, &files);
    desk.from.retain(|p, _| files.contains_key(p));
    let hash = standard::hash(&f.files()?);
    let d = library::save_draft(
        inner,
        &lib.id,
        held.as_ref().map(|d| d.id.as_str()),
        DraftPatch {
            name: Some(name.into()),
            title: s("title").map(str::to_owned),
            description: s("description").map(str::to_owned),
            // Also of an accepted one: what a person accepted was the text
            // before this.
            state: Some("draft".into()),
            files: Some(files),
            from: desk.from.clone().into_iter().collect(),
        },
    )?;
    desk.draft = Some(d.id.clone());
    desk.edited = d.edited;
    desk.hash = hash;
    f.keep(&desk)?;
    // It was looked at again by being written again.
    for n in library::notes(inner, &lib.id) {
        if n.asks_to_look(name) {
            looked(inner, me, &lib.id, &n.id, vec![name.to_owned()])?;
        }
    }
    let c = library::check(inner, &lib.id, &d.files);
    let mut out = format!(
        "Saved the draft of {name}, {} file(s). A person reviews it.",
        d.files.len()
    );
    if held.is_some_and(|d| d.state == "accepted") {
        out.push_str(" It was accepted before this change, so it waits for a person again.");
    }
    for r in c["reasons"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "\n- It can't be published yet: {}",
            r.as_str().unwrap_or("")
        ));
    }
    for n in c["notes"].as_array().into_iter().flatten() {
        out.push_str(&format!("\n- Note: {}", n.as_str().unwrap_or("")));
    }
    if !unsaid.is_empty() {
        out.push_str(&format!(
            "\n- Note: SKILL.md doesn't say what these stand for: {}",
            unsaid.join(", ")
        ));
    }
    Ok(out)
}

/// Placeholders of the map that are in the files, and not in the text.
fn unsaid(map: &placeholders::Map, files: &Files) -> Vec<String> {
    let has = |b: &[u8], p: &str| String::from_utf8_lossy(b).contains(p);
    let main = files.get(standard::MAIN).map_or(&[][..], |b| b.as_slice());
    let all: BTreeSet<&String> = map.values().collect();
    all.into_iter()
        .filter(|p| !has(main, p) && files.iter().any(|(n, b)| n != standard::MAIN && has(b, p)))
        .cloned()
        .collect()
}

fn looked(inner: &Arc<NodeInner>, me: &str, lib: &str, id: &str, names: Vec<String>) -> Result<()> {
    let p = NotePatch {
        looked: names,
        ..Default::default()
    };
    library::save_note(inner, lib, Some(id), p, Some(&address(inner, me))).map(|_| ())
}

fn address(inner: &NodeInner, me: &str) -> String {
    format!("{me}@{}", inner.node_name())
}

fn note(inner: &Arc<NodeInner>, me: &str, lib: &Board, args: &Value) -> Result<String> {
    let mut p: NotePatch =
        serde_json::from_value(args.clone()).map_err(|e| anyhow!("the arguments: {e}"))?;
    let id = args
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty());
    // Which work item a fault became is the console's to say.
    p.sent = None;
    if let Some(w) = p.project.take() {
        let b = sources::project(inner, me, &w)
            .ok_or_else(|| anyhow!("no source project is called {w:?}"))?;
        p.project = Some(b.id);
    }
    if id.is_none() && p.what.as_deref() == Some("fault") && p.project.is_none() {
        bail!("say which source project the fault is in, with 'project'");
    }
    let (drop, answered) = (p.drop, p.answer.is_some());
    let n = library::save_note(inner, &lib.id, id, p, Some(&address(inner, me)))?;
    let left: Vec<&str> = n
        .touches
        .iter()
        .filter(|t| n.asks_to_look(t))
        .map(String::as_str)
        .collect();
    let mut out = match (id, drop) {
        (_, true) => format!("Removed {} {}.", n.what, n.id),
        (None, _) => format!("Kept as {} {}.", n.what, n.id),
        _ if answered => format!("Kept the answer to {}.", n.id),
        _ => format!("Changed {} {}.", n.what, n.id),
    };
    if n.what == "question" && n.answer.is_none() && !drop {
        out.push_str(" It waits in the person's list, and you hear when they answer. Go on with what doesn't depend on it.");
    }
    if !left.is_empty() && !drop {
        out.push_str(&format!(
            " Still to look at because of it: {}. Saving a draft marks it; for one that needs no change, pass 'looked'.",
            left.join(", ")
        ));
    }
    Ok(out)
}

/// `library_guide`, `library_list`, `library_open`, `library_copy`, `library_save`,
/// `library_note`, `library_order`, and `library_placeholder`, for agent `me`.
pub fn tool(inner: &Arc<NodeInner>, me: &str, tool: &str, args: &Value) -> Result<String> {
    let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").trim();
    let need = |k: &str| match s(k) {
        "" => Err(anyhow!("missing '{k}'")),
        v => Ok(v),
    };
    let lib = lib_of(inner, me, s("library"))?;
    match tool {
        "library_list" => match s("name") {
            "" => Ok(list(inner, &lib)),
            name => one(inner, &lib, name),
        },
        "library_guide" => Ok(GUIDE.replace("{library}", &lib.name)),
        "library_open" => {
            let over = args.get("over").and_then(|v| v.as_bool()) == Some(true);
            open(inner, me, &lib, need("name")?, over)
        }
        "library_copy" => copy(
            inner,
            me,
            &lib,
            need("name")?,
            need("repo")?,
            need("path")?,
            s("to"),
        ),
        "library_save" => save(inner, me, &lib, args),
        "library_note" => note(inner, me, &lib, args),
        "library_order" => {
            let names: Vec<String> =
                serde_json::from_value(args.get("names").cloned().unwrap_or_default())
                    .map_err(|_| anyhow!("'names' is a list of the standards' names"))?;
            let n = names.len();
            library::save_order(inner, &lib.id, names, Some(&address(inner, me)))?;
            Ok(match n {
                0 => "The library has no order now.".into(),
                n => format!("In order: {n}. The person can sort the list by it."),
            })
        }
        "library_placeholder" => placeholder(inner, &lib, args),
        other => bail!("unknown tool {other:?}"),
    }
}

// ----------------------------------------------------------- for the console

/// The librarian: the agent on the library that runs on one of this
/// person's own nodes. In an organization's library, each steward has their
/// own. When a person put more agents there, `first` if it's one of them,
/// else the one that Aspen started, else any.
pub fn librarian(inner: &Arc<NodeInner>, lib: &Board, first: Option<&str>) -> Option<String> {
    let here = inner.node_name();
    let mesh = inner.mesh();
    let mine: BTreeSet<String> = crate::topology::board_panes(inner, lib)
        .into_iter()
        .filter(|p| match crate::addr::node_of(p) {
            Some(n) if n != here => mesh.as_ref().is_some_and(|m| m.same_owner(n)),
            _ => true,
        })
        .collect();
    let first = first.map(|f| crate::addr::strip_node(f, &here).to_owned());
    first
        .filter(|f| mine.contains(f))
        .or_else(|| {
            mine.iter()
                .find(|a| crate::addr::bare(a).starts_with(NAME))
                .cloned()
        })
        .or_else(|| mine.into_iter().next())
}

/// The librarian of whoever asks. Someone else at this node's console has
/// none here.
pub fn theirs(inner: &Arc<NodeInner>, lib: &Board) -> Option<String> {
    match crate::caller::current() {
        Some(c) if !c.owner => None,
        _ => librarian(inner, lib, None),
    }
}

/// Tell the librarian, in its conversation, what the person did in the
/// list. `normal` wakes it when it's idle; `ambient` goes with the next
/// thing it gets, so that twelve accepted drafts aren't twelve turns.
fn say(inner: &Arc<NodeInner>, lib: &Board, to: Option<&str>, text: &str, urgency: &str) {
    // Someone else at this node's console has no librarian here.
    if crate::caller::current().is_some_and(|c| !c.owner) {
        return;
    }
    let Some(a) = librarian(inner, lib, to) else {
        return;
    };
    let body = format!("[library \u{201c}{}\u{201d}] {text}", lib.name);
    let to = format!("@{a}");
    let sent = if urgency == "ambient" {
        let thread = format!("project:{}", lib.id);
        inner
            .store
            .insert_message(
                "operator",
                &a,
                &to,
                urgency,
                &body,
                Some(&thread),
                None,
                None,
            )
            .map(|_| inner.tick_delivery(&a))
            .map_err(|e| e.to_string())
    } else {
        crate::tools::send_message(inner, "operator", &to, &body, urgency, None, None).map(|_| ())
    };
    if let Err(e) = sent {
        tracing::warn!(library = %lib.id, agent = %a, error = %e, "the librarian wasn't told");
    }
}

fn board(inner: &Arc<NodeInner>, lib: &str) -> Result<Board> {
    crate::boards::find(inner, lib)
        .filter(library::is_library)
        .ok_or_else(|| anyhow!("no library {lib:?} here"))
}

// ------------------------------------------------- the agent, and a harvest

/// The name Aspen gives it, in a folder named after the library.
const NAME: &str = "librarian";
/// Its conversation is one that Aspen started, in a folder of Aspen's, so
/// it goes on in place and isn't taken for another program's.
const IN_PLACE: &str = "in_place";
const CALL: std::time::Duration = std::time::Duration::from_secs(60);

/// How a library's agent works. It's read with a tool and not sent at the
/// start: a runtime keeps its first instructions when it resumes, and this
/// changes with Aspen's versions.
const GUIDE: &str = include_str!("librarian.md");

/// How the librarian is started, when there is none.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Start {
    /// This node, without one.
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    /// Never ask before a command. Off unless the person chose it.
    #[serde(default)]
    pub skip_permissions: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Harvested {
    pub project: String,
    #[serde(default)]
    pub note: String,
    /// The agents to ask side copies of. Absent: as the library has it.
    #[serde(default)]
    pub ask: Option<Vec<String>>,
}

/// Agents by address, for a sentence.
pub fn names(ask: &[String]) -> String {
    ask.iter()
        .map(|a| format!("@{a}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A harvest, as the person asks for it.
#[derive(Debug, Clone, Deserialize)]
pub struct Harvest {
    pub projects: Vec<Harvested>,
    /// What to look for.
    #[serde(default)]
    pub look_for: String,
    /// Whether the librarian may ask side copies of the projects' agents.
    /// They use the person's plan.
    #[serde(default)]
    pub consult: bool,
    #[serde(default)]
    pub start: Start,
}

fn charter(lib: &Board) -> String {
    format!(
        "You're the librarian of the library \u{201c}{}\u{201d}: you find the technical patterns in a \
         person's projects and write them down as standards, which their next projects start from. \
         You do it in a conversation with them. Call library_guide before you start, and again \
         when your conversation was compacted.",
        lib.name
    )
}

/// The words that open a harvest in the conversation.
fn chapter(lib: &Board, projects: &[library::Source], h: &Harvest) -> String {
    let mut t = format!(
        "Harvest for the library \u{201c}{}\u{201d}.\n\nProjects:",
        lib.name
    );
    for s in projects {
        t.push_str(&format!("\n- {}", s.name));
        if !s.note.trim().is_empty() {
            t.push_str(&format!(": {}", s.note.trim()));
        }
        if h.consult && !s.ask.is_empty() {
            t.push_str(&format!("\n  Ask: {}", names(&s.ask)));
        }
    }
    if !h.look_for.trim().is_empty() {
        t.push_str(&format!("\n\nWhat to look for: {}", h.look_for.trim()));
    }
    t.push_str(if h.consult && projects.iter().any(|s| !s.ask.is_empty()) {
        "\n\nYou can ask side copies of the agents named there, and of no others, with agent_consult, also to read your drafts before I review them."
    } else if h.consult {
        "\n\nYou can ask side copies of these projects' agents, with agent_consult, also to read your drafts before I review them."
    } else {
        "\n\nDon't ask side copies of agents for this harvest."
    });
    t.push_str("\n\nCall library_guide first, then library_list, and go on from there.");
    t
}

/// Add the projects to the library's sources, and open a chapter in the
/// librarian's conversation. Starts the librarian when there is none, and
/// starts it again when it's stopped.
pub async fn harvest(node: &Node, lib: &str, h: Harvest) -> Result<Value> {
    let inner = &node.inner;
    let b = board(inner, lib)?;
    library::may(inner, lib, crate::authz::Cap::ProjectAdmin)?;
    if h.projects.is_empty() {
        bail!("pick a project to harvest");
    }
    if h.look_for.len() > LOOK_MAX {
        bail!("what to look for is longer than {LOOK_MAX} bytes");
    }
    let mut projects = Vec::new();
    let had = library::sources(inner, lib);
    for p in &h.projects {
        // No note this time leaves the one there is.
        let old = had.iter().find(|s| s.project == p.project);
        let note = match (p.note.trim(), old) {
            ("", Some(s)) => &s.note,
            _ => &p.note,
        };
        let mut s = library::add_source(inner, lib, &p.project, note)?;
        if let Some(ask) = &p.ask {
            s = library::set_ask(inner, lib, &p.project, ask)?;
        }
        projects.push(s);
    }
    let text = chapter(&b, &projects, &h);
    if let Some(a) = librarian(inner, &b, None) {
        reach(node, &a, &text, h.consult).await?;
        return Ok(json!({ "librarian": a, "started": false }));
    }
    let here = inner.node_name();
    let to = h.start.node.clone().filter(|n| *n != here);
    let mut body = json!({ "library": lib, "prompt": text, "consult": h.consult });
    for (k, v) in json!(h.start).as_object().into_iter().flatten() {
        body[k] = v.clone();
    }
    let v = match &to {
        None => serve_start(node, &body).await?,
        Some(n) => {
            let mesh = inner.mesh().ok_or_else(|| anyhow!("not in a mesh"))?;
            mesh.api_call(n, "librarian_start", "", body, CALL)
                .await
                .map_err(|e| older(n, e))?
        }
    };
    let key = v["name"].as_str().unwrap_or(NAME);
    let a = match &to {
        None => key.to_owned(),
        Some(n) => format!("{key}@{n}"),
    };
    Ok(json!({ "librarian": a, "started": true }))
}

/// The agents that the person picked, for each source project.
#[derive(Debug, Clone, Deserialize)]
pub struct Ask {
    pub ask: std::collections::BTreeMap<String, Vec<String>>,
}

/// What **Ask the projects** says to the librarian. The person picks the
/// agents; about which drafts, and what, is the librarian's to decide.
fn ask_text(picked: &[library::Source]) -> String {
    let mut t = "Let these agents read your drafts, as side copies, with agent_consult:".to_owned();
    for s in picked {
        t.push_str(&format!("\n- {}: {}", s.name, names(&s.ask)));
    }
    t.push_str(
        "\n\nYou decide what you ask them, and what you change. Then tell me what you learned.",
    );
    t
}

/// Ask the librarian to have the source projects' agents read its drafts.
/// It allows the librarian to consult, which the person agreed to by asking.
pub async fn ask_projects(node: &Node, lib: &str, ask: Ask) -> Result<Value> {
    let inner = &node.inner;
    let b = board(inner, lib)?;
    library::may(inner, lib, crate::authz::Cap::ProjectAdmin)?;
    if ask.ask.values().all(|a| a.is_empty()) {
        bail!("pick an agent to ask");
    }
    let a =
        librarian(inner, &b, None).ok_or_else(|| anyhow!("the library has no librarian yet"))?;
    let mut picked = Vec::new();
    for (project, who) in &ask.ask {
        let s = library::set_ask(inner, lib, project, who)?;
        if !s.ask.is_empty() {
            picked.push(s);
        }
    }
    reach(node, &a, &ask_text(&picked), true).await?;
    Ok(json!({ "librarian": a }))
}

fn older(node: &str, e: anyhow::Error) -> anyhow::Error {
    if crate::federation::is_unknown_op(&e.to_string()) {
        anyhow!("{node} runs an older version of Aspen, which can't do this. It needs an update")
    } else {
        e
    }
}

/// Send the person's words to a librarian on any of their nodes, also when
/// it's stopped.
async fn reach(node: &Node, a: &str, text: &str, consult: bool) -> Result<()> {
    let inner = &node.inner;
    let here = inner.node_name();
    let Some(n) = crate::addr::node_of(a).filter(|n| *n != here) else {
        let a = crate::addr::strip_node(a, &here);
        if consult && !inner.store.agent_consults(a) {
            crate::consult::allow(inner, a, true)?;
        }
        if inner.live(a).is_none() {
            node.revive_agent(a, true, Some(IN_PLACE.into())).await?;
        }
        node.send_operator_message(a, text.to_owned()).await?;
        return Ok(());
    };
    let mesh = inner.mesh().ok_or_else(|| anyhow!("not in a mesh"))?;
    if !mesh.link_up(n) {
        bail!("the librarian is on {n}, which is off, or has no link to {here}");
    }
    let key = crate::addr::strip_node(a, n);
    if consult {
        mesh.api_call(n, "set_consults", key, json!({ "on": true }), CALL)
            .await?;
    }
    let live = mesh
        .remote_snapshot()
        .into_iter()
        .any(|(x, l)| x == n && l.iter().any(|r| r.name == key && r.live));
    if !live {
        let body = json!({ "resume_choice": IN_PLACE });
        mesh.api_call(n, "revive", key, body, CALL).await?;
    }
    mesh.api_call(n, "message", key, json!({ "text": text }), CALL)
        .await?;
    Ok(())
}

/// The op `librarian_start`, on the node it's to run on.
pub async fn serve_start(node: &Node, body: &Value) -> Result<Value> {
    let inner = &node.inner;
    let s = |k: &str| {
        body.get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let id = s("library").ok_or_else(|| anyhow!("missing library"))?;
    // One made a moment ago arrives with the next roster.
    let mut b = board(inner, id);
    for _ in 0..40 {
        if b.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        b = board(inner, id);
    }
    let b = b.map_err(|_| anyhow!("the library hasn't reached {}", inner.node_name()))?;
    if let Some(a) = librarian(inner, &b, None) {
        bail!("the library has a librarian already: @{a}");
    }
    let dir = folder(inner, &b)?;
    let harness = match s("harness") {
        Some(h) => Some(aspen_core::Harness::parse(h).ok_or_else(|| anyhow!("no runtime {h:?}"))?),
        None => None,
    };
    let sess = node
        .spawn_agent(
            NAME,
            dir,
            crate::node::SpawnOpts {
                charter: Some(charter(&b)),
                model: s("model").map(str::to_owned),
                interactive: true,
                harness,
                // It writes in its own folder. A command asks first.
                posture: Some(aspen_core::Posture::Edits),
                // Kept with the folder, for its next start.
                skip_permissions: Some(
                    body.get("skip_permissions").and_then(|v| v.as_bool()) == Some(true),
                ),
                ..Default::default()
            },
        )
        .await?;
    let key = sess.name.clone();
    if body.get("consult").and_then(|v| v.as_bool()) == Some(true) {
        crate::consult::allow(inner, &key, true)?;
    }
    if let Some(e) = s("effort") {
        let _ = node.set_effort(&key, Some(e)).await;
    }
    // On the library at once, so that a second harvest finds it.
    crate::projects::place_member(inner, &b.id, &key)?;
    crate::federation::broadcast_roster(inner);
    node.after_start(&key, s("prompt").map(str::to_owned), Some(b.id.clone()));
    Ok(json!({ "name": key }))
}

/// Whether `repo` is a library's own folder, where a librarian works.
pub fn works_in(inner: &NodeInner, repo: &Path) -> bool {
    inner.data_dir.as_ref().is_some_and(|d| {
        let root = d.join("libraries");
        let root = crate::node::normalize_repo(&root);
        repo.parent() == Some(root.as_path())
    })
}

/// The library's own folder on this node, for its librarian to work in.
fn folder(inner: &NodeInner, b: &Board) -> Result<PathBuf> {
    let root = inner
        .data_dir
        .as_ref()
        .ok_or_else(|| anyhow!("this node keeps no data"))?
        .join("libraries");
    let slug = crate::projfiles::slugs(std::slice::from_ref(b))
        .remove(&b.id)
        .unwrap_or_else(|| b.id.clone());
    // Two libraries can have one name.
    for name in [slug.clone(), format!("{slug}-{}", b.id)] {
        let dir = root.join(name);
        let mark = dir.join(".library");
        if !dir.exists() {
            std::fs::create_dir_all(&dir)?;
            std::fs::write(&mark, &b.id)?;
        }
        if std::fs::read_to_string(&mark).is_ok_and(|t| t.trim() == b.id) {
            return Ok(dir);
        }
    }
    bail!(
        "the folder for the library in {} belongs to another one",
        root.display()
    )
}

/// A note from the console: a question's answer, a decision, or a change.
pub fn person_note(
    inner: &Arc<NodeInner>,
    lib: &str,
    id: Option<&str>,
    p: NotePatch,
) -> Result<Note> {
    let b = board(inner, lib)?;
    let (answered, drop) = (p.answer.is_some(), p.drop);
    let n = library::save_note(inner, lib, id, p, None)?;
    let asked = n.agent.as_deref();
    match &n.answer {
        Some(a) if answered => say(
            inner,
            &b,
            asked,
            &format!(
                "I answered {} ({}): {}\n(The library keeps this already, so don't note it again.)",
                n.id, n.text, a.text
            ),
            "normal",
        ),
        _ if drop => say(
            inner,
            &b,
            asked,
            &format!("I removed {} {}: {}", n.what, n.id, n.text),
            "ambient",
        ),
        _ if id.is_none() && n.what == "decision" => say(
            inner,
            &b,
            None,
            &format!(
                "I decided {}: {}\n(The library keeps this already, so don't note it again.)",
                n.id, n.text
            ),
            "normal",
        ),
        _ => {}
    }
    Ok(n)
}

/// A person's change to a draft, in the console. What changes its state is
/// said to the librarian.
pub fn person_draft(inner: &Arc<NodeInner>, lib: &str, id: &str, p: DraftPatch) -> Result<Draft> {
    let b = board(inner, lib)?;
    let before = library::shown(inner, lib)
        .into_iter()
        .find_map(|r| match r {
            Row::Draft(d) if d.id == id => Some(d.state),
            _ => None,
        });
    let d = library::save_draft(inner, lib, Some(id), p)?;
    if before.as_deref() != Some(&d.state) {
        let (text, urgency) = match d.state.as_str() {
            "wanted" => (format!("Write up {}.", d.name), "normal"),
            "accepted" => (format!("I accepted the draft of {}.", d.name), "ambient"),
            "skipped" => (
                format!(
                    "The library doesn't want {}. Don't suggest it again.",
                    d.name
                ),
                "ambient",
            ),
            "draft" if before.as_deref() == Some("accepted") => (
                format!(
                    "I took back my acceptance of {}. It's a draft again.",
                    d.name
                ),
                "ambient",
            ),
            _ if before.as_deref() == Some("skipped") => {
                (format!("I put {} back in the list.", d.name), "ambient")
            }
            _ => return Ok(d),
        };
        say(inner, &b, None, &text, urgency);
    }
    Ok(d)
}

/// A person deletes a draft, in the console.
pub fn person_delete(inner: &Arc<NodeInner>, lib: &str, id: &str) -> Result<()> {
    let b = board(inner, lib)?;
    let d = library::delete_draft(inner, lib, id)?;
    let text = format!("I deleted the draft of {}.", d.name);
    say(inner, &b, None, &text, "ambient");
    Ok(())
}

/// A person publishes a draft, in the console.
pub fn person_publish(
    inner: &Arc<NodeInner>,
    lib: &str,
    id: &str,
    note: &str,
) -> Result<(library::Version, Option<crate::catalog::Asked>)> {
    let b = board(inner, lib)?;
    let (v, asked) = library::publish(inner, lib, id, note)?;
    let text = format!("I published {} as version {}.", v.name, v.version);
    say(inner, &b, None, &text, "ambient");
    Ok((v, asked))
}

/// What a draft's file changed from the one it was copied from.
pub fn against_source(inner: &Arc<NodeInner>, lib: &str, w: &Which) -> Result<Value> {
    let b = board(inner, lib)?;
    library::may(inner, lib, crate::authz::Cap::ProjectAdmin)?;
    let path = w.path.as_deref().unwrap_or(standard::MAIN);
    let id = w.draft.as_deref().unwrap_or("");
    let d = library::shown(inner, lib)
        .into_iter()
        .find_map(|r| match r {
            Row::Draft(d) if d.id == id => Some(d),
            _ => None,
        })
        .ok_or_else(|| anyhow!("no draft {id:?} here"))?;
    let from = d
        .files
        .iter()
        .find(|f| f.path == path)
        .ok_or_else(|| anyhow!("no file {path:?} in it"))?
        .from
        .clone()
        .ok_or_else(|| anyhow!("{path} wasn't copied from a project"))?;
    let new = library::bytes(inner, lib, &d.files, path)?;
    let old = match sources::original(inner, &b, &from) {
        Ok(o) => o,
        // Known, and not an error of the page: a machine that's off.
        Err(e) => return Ok(json!({ "from": from, "unreadable": format!("{e:#}") })),
    };
    let diff = match (
        crate::projfiles::as_text(&old),
        crate::projfiles::as_text(&new),
    ) {
        (Some(a), Some(b)) => {
            let p = diffy::create_patch(a, b).to_string();
            Some(p.lines().skip(2).collect::<Vec<_>>().join("\n"))
        }
        _ => None,
    };
    Ok(json!({ "from": from, "same": old == new, "diff": diff }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "---\nname: sign-in\ndescription: When people sign in\n---\n\n# Sign-in\n\n## How\n\nUse `app.yml`.\n";

    struct Rig {
        _t: tempfile::TempDir,
        node: crate::node::Node,
        lib: String,
        desk: PathBuf,
    }

    /// A library with an agent, and a project it harvests, with a repository.
    fn rig() -> Rig {
        let t = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let n = &node.inner;
        let lib = library::create(n, "Rust apps", "", None).unwrap();
        for (agent, dir) in [("keeper@lib", "lib"), ("ana@app", "app")] {
            let at = t.path().join(dir);
            std::fs::create_dir_all(&at).unwrap();
            n.store
                .register_agent(
                    agent,
                    &at,
                    dir,
                    dir,
                    None,
                    None,
                    aspen_core::Harness::Claude,
                )
                .unwrap();
        }
        let app = t.path().join("app");
        std::fs::write(app.join("app.yml"), "name: orders\nport: 1\n").unwrap();
        for a in [
            vec!["init", "-q"],
            vec!["add", "-A"],
            vec![
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-qm",
                "x",
            ],
        ] {
            crate::changes::git_ok(&app, &a).unwrap();
        }
        let pane = |a: &str| json!({ "kind": "session", "id": "k", "agent": a });
        for p in [
            json!({ "id": "app", "name": "App", "layout": pane("ana@app") }),
            json!({ "id": lib, "layout": pane("keeper@lib") }),
        ] {
            crate::boards::patch_and_notify(n, &p).unwrap();
        }
        library::add_source(n, &lib, "app", "").unwrap();
        let desk = t.path().join("lib/.aspen/library").join(&lib);
        Rig {
            _t: t,
            node,
            lib,
            desk,
        }
    }

    impl Rig {
        fn call(&self, name: &str, args: Value) -> Result<String> {
            tool(&self.node.inner, "keeper@lib", name, &args)
        }
        fn draft(&self) -> Draft {
            draft(&self.node.inner, &self.lib, "sign-in").unwrap()
        }
        fn set(&self, state: &str) {
            let p = DraftPatch {
                state: Some(state.into()),
                ..Default::default()
            };
            person_draft(&self.node.inner, &self.lib, &self.draft().id, p).unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn from_found_to_published_with_where_each_file_came_from() {
        let r = rig();
        let n = &r.node.inner;
        r.call(
            "library_save",
            json!({ "name": "sign-in", "state": "found", "description": "Seen in App" }),
        )
        .unwrap();
        r.set("wanted");
        assert!(r
            .call("library_list", json!({}))
            .unwrap()
            .contains("Asked for by a person"));

        r.call(
            "library_copy",
            json!({ "name": "sign-in", "repo": "app", "path": "app.yml" }),
        )
        .unwrap();
        let dir = r.desk.join("sign-in");
        std::fs::write(dir.join("SKILL.md"), TEXT).unwrap();
        // The map is empty, so the file came in as it is. With the value in
        // the map, it isn't saved, and copied again it has the placeholder.
        let say = |v: Value| r.call("library_placeholder", v);
        say(json!({ "value": "orders", "placeholder": "myapp" })).unwrap();
        let e = r
            .call("library_save", json!({ "name": "sign-in" }))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("files/app.yml, line 1") && !e.contains("orders"),
            "{e}"
        );
        let c = r
            .call(
                "library_copy",
                json!({ "name": "sign-in", "repo": "app", "path": "app.yml" }),
            )
            .unwrap();
        assert!(c.contains("myapp (1)"), "{c}");
        assert_eq!(
            std::fs::read_to_string(dir.join("files/app.yml")).unwrap(),
            "name: myapp\nport: 1\n"
        );
        assert!(say(json!({})).unwrap().contains("orders"));
        assert!(say(json!({ "value": "orders" })).is_err());
        r.call("library_save", json!({ "name": "sign-in" }))
            .unwrap();
        let d = r.draft();
        assert_eq!((d.state.as_str(), d.files.len()), ("draft", 2));
        let w = Which {
            draft: Some(d.id.clone()),
            path: Some("files/app.yml".into()),
            ..serde_json::from_value(json!({})).unwrap()
        };
        let v = against_source(n, &r.lib, &w).unwrap();
        let diff = v["diff"].as_str().unwrap();
        assert!(
            diff.contains("-name: orders") && diff.contains("+name: myapp"),
            "{v}"
        );

        // An agent never accepts, and a change takes an accepted one back.
        assert!(r
            .call(
                "library_save",
                json!({ "name": "sign-in", "state": "accepted" })
            )
            .is_err());
        r.set("accepted");
        std::fs::write(dir.join("files/app.yml"), "name: myapp\nport: 2\n").unwrap();
        // The person's change came after the folder was saved.
        let e = r
            .call("library_save", json!({ "name": "sign-in" }))
            .unwrap_err();
        assert!(e.to_string().contains("changed since"), "{e}");
        assert!(r
            .call("library_open", json!({ "name": "sign-in" }))
            .is_err());
        r.call("library_open", json!({ "name": "sign-in", "over": true }))
            .unwrap();
        std::fs::write(dir.join("files/app.yml"), "name: myapp\nport: 2\n").unwrap();
        r.call("library_save", json!({ "name": "sign-in" }))
            .unwrap();
        let d = r.draft();
        assert_eq!(d.state, "draft");

        let (v, _) = library::publish(n, &r.lib, &d.id, "first").unwrap();
        // Only the stewards' own record says where it came from.
        assert!(v.files.iter().all(|f| f.from.is_none()));
        std::fs::remove_dir_all(&r.desk).unwrap();
        let out = r
            .call("library_open", json!({ "name": "sign-in" }))
            .unwrap();
        assert!(out.contains("files/app.yml (from app@"), "{out}");
        assert!(r
            .call("library_save", json!({ "name": "sign-in" }))
            .unwrap()
            .contains("Nothing was saved"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn its_order_holds_what_the_library_has_and_the_latest_stands() {
        let r = rig();
        let n = &r.node.inner;
        let found = |x: &str| {
            let a = json!({ "name": x, "state": "found", "description": "x" });
            r.call("library_save", a).unwrap()
        };
        let order = |l: Value| r.call("library_order", json!({ "names": l }));
        let list = || r.call("library_list", json!({})).unwrap();
        found("sign-in");
        assert!(!found("roles").contains("no place"));
        assert!(!list().contains("Your order"));
        for bad in [json!(["roles", "nope"]), json!(["roles", "roles"])] {
            assert!(order(bad).is_err());
        }
        assert!(r.call("library_order", json!({})).is_err());
        order(json!(["roles"])).unwrap();
        let l = list();
        assert!(
            l.contains("first to last: roles. Without a place: sign-in."),
            "{l}"
        );
        order(json!(["roles", "sign-in"])).unwrap();
        assert!(list().contains("first to last: roles, sign-in."));
        assert!(found("jobs").contains("no place in your order"));
        let v = library::overview(n, &r.lib).unwrap();
        assert_eq!(v["order"], json!(["roles", "sign-in"]));
        // One that the person doesn't want is no longer in it.
        let id = draft(n, &r.lib, "roles").unwrap().id;
        let p = DraftPatch {
            state: Some("skipped".into()),
            ..Default::default()
        };
        person_draft(n, &r.lib, &id, p).unwrap();
        assert!(list().contains("first to last: sign-in. Without a place: jobs."));
        order(json!([])).unwrap();
        assert!(!list().contains("Your order"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_hears_quietly_what_a_person_does_with_a_draft() {
        let r = rig();
        let n = &r.node.inner;
        r.call(
            "library_save",
            json!({ "name": "sign-in", "state": "found", "description": "x" }),
        )
        .unwrap();
        for state in ["accepted", "draft", "skipped", "found"] {
            let p = DraftPatch {
                state: Some(state.into()),
                ..Default::default()
            };
            person_draft(n, &r.lib, &r.draft().id, p).unwrap();
        }
        person_delete(n, &r.lib, &r.draft().id).unwrap();
        // Without the project's own notices.
        let quiet: Vec<String> = n
            .store
            .pending_for("keeper@lib")
            .unwrap()
            .into_iter()
            .filter(|m| m.body.starts_with("[library"))
            .map(|m| {
                assert_eq!(m.urgency, "ambient");
                m.body.split_once("] ").unwrap().1.to_owned()
            })
            .collect();
        assert_eq!(
            quiet,
            [
                "I accepted the draft of sign-in.",
                "I took back my acceptance of sign-in. It's a draft again.",
                "The library doesn't want sign-in. Don't suggest it again.",
                "I put sign-in back in the list.",
                "I deleted the draft of sign-in.",
            ]
        );
        // What the console shows as waiting: the same lines.
        let notes = crate::delivery::notes(n, "keeper@lib");
        let last: Vec<&str> = notes.iter().filter_map(|v| v["text"].as_str()).collect();
        assert!(last.ends_with(&quiet.iter().map(String::as_str).collect::<Vec<_>>()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_decision_asks_for_another_look_until_it_got_one() {
        let r = rig();
        let n = &r.node.inner;
        for x in ["sign-in", "roles"] {
            r.call(
                "library_save",
                json!({ "name": x, "state": "found", "description": "x" }),
            )
            .unwrap();
        }
        let out = r
            .call(
                "library_note",
                json!({ "what": "question", "text": "Share the roles?", "choices": ["Yes", "No"], "touches": ["sign-in", "roles"] }),
            )
            .unwrap();
        assert!(out.contains("you hear when they answer"), "{out}");
        let id = library::notes(n, &r.lib)[0].id.clone();
        assert_eq!(library::list(n)[0]["questions"], 1);
        let p = NotePatch {
            answer: Some("No".into()),
            ..Default::default()
        };
        let q = person_note(n, &r.lib, Some(&id), p).unwrap();
        assert!(q.answer.unwrap().agent.is_none());
        // The agent that asked is told, in its own mail.
        let mail = n.store.pending_for("keeper@lib").unwrap();
        assert!(mail.iter().any(|m| m.body.contains("I answered")));
        let list = r.call("library_list", json!({})).unwrap();
        assert_eq!(list.matches("LOOK AGAIN").count(), 2, "{list}");

        r.call("library_note", json!({ "id": id, "looked": ["roles"] }))
            .unwrap();
        let dir = r.desk.join("sign-in");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), TEXT).unwrap();
        r.call("library_save", json!({ "name": "sign-in" }))
            .unwrap();
        let list = r.call("library_list", json!({})).unwrap();
        assert!(!list.contains("LOOK AGAIN"), "{list}");

        // What isn't wanted stays that way without a word from the person.
        r.set("skipped");
        assert!(r
            .call("library_save", json!({ "name": "sign-in" }))
            .is_err());
        assert!(r
            .call(
                "library_note",
                json!({ "what": "fault", "text": "x", "project": "nope" })
            )
            .is_err());
        r.call(
            "library_note",
            json!({ "what": "fault", "text": "No timeout", "project": "App" }),
        )
        .unwrap();
        assert!(r
            .call("library_list", json!({}))
            .unwrap()
            .contains("No timeout"));
    }

    #[tokio::test]
    async fn a_library_has_a_folder_of_its_own_and_one_librarian() {
        let r = rig();
        let n = &r.node.inner;
        let lib = board(n, &r.lib).unwrap();
        let one = folder(n, &lib).unwrap();
        assert_eq!(folder(n, &lib).unwrap(), one);
        let same = library::create(n, "Rust apps", "", None).unwrap();
        assert_ne!(folder(n, &board(n, &same).unwrap()).unwrap(), one);

        assert_eq!(librarian(n, &lib, None).as_deref(), Some("keeper@lib"));
        assert_eq!(
            librarian(n, &lib, Some("ana@app")).as_deref(),
            Some("keeper@lib")
        );
        let e = serve_start(&r.node, &json!({ "library": r.lib })).await;
        assert!(e
            .unwrap_err()
            .to_string()
            .contains("has a librarian already"));

        let h = |consult| Harvest {
            projects: vec![],
            look_for: "Sign-in".into(),
            consult,
            start: Start::default(),
        };
        let mut s = library::add_source(n, &r.lib, "app", "the best one").unwrap();
        let ps = [s.clone()];
        let t = chapter(&lib, &ps, &h(true));
        assert!(t.contains("- App: the best one") && t.contains("What to look for: Sign-in"));
        assert!(t.contains("You can ask side copies"));
        assert!(chapter(&lib, &ps, &h(false)).contains("Don't ask side copies"));

        // The person's pick is kept, also when the note changes, and named.
        assert!(library::set_ask(n, &r.lib, "app", &["not an address".into()]).is_err());
        let who = ["@ana@app@one".to_owned(), "ana@app@one".to_owned()];
        library::set_ask(n, &r.lib, "app", &who).unwrap();
        s = library::add_source(n, &r.lib, "app", "still the best").unwrap();
        assert_eq!(s.ask, ["ana@app@one"]);
        let ps = [s];
        let t = chapter(&lib, &ps, &h(true));
        assert!(
            t.contains("Ask: @ana@app@one") && t.contains("no others"),
            "{t}"
        );
        assert!(!chapter(&lib, &ps, &h(false)).contains("@ana"));
        assert!(ask_text(&ps).contains("- App: @ana@app@one"));
        let me = "keeper@lib";
        let told = sources::for_library(n, me, &lib).join("\n");
        assert!(told.contains("agent_consult: @ana@app@one"), "{told}");
        let guide = r.call("library_guide", json!({})).unwrap();
        assert!(guide.contains("\"Rust apps\""));
    }

    /// What the guide tells an agent to write is what Aspen reads.
    #[test]
    fn the_guide_names_tools_and_a_header_that_exist() {
        for t in GUIDE.split('`').skip(1).step_by(2) {
            if ["library_", "source_", "project_", "work_", "agent_"]
                .iter()
                .any(|p| t.starts_with(p))
            {
                assert!(crate::authz::tool_need(t).is_some(), "{t}");
            }
        }
        let from = GUIDE.find("---\nname:").unwrap();
        let text = &GUIDE[from..GUIDE[from..].find("```").unwrap() + from];
        let mut f = Files::new();
        f.insert(
            standard::MAIN.into(),
            format!("{text}\n## How\n\nSo.\n").into_bytes(),
        );
        assert_eq!(standard::read(&f).unwrap().header.goes_with.len(), 2);
    }

    #[test]
    fn an_answer_and_a_mark_made_apart_both_count() {
        let base = Note {
            library: "l".into(),
            id: "1".into(),
            what: "question".into(),
            text: "?".into(),
            touches: vec!["a".into(), "b".into()],
            edited: 1.0,
            ..Default::default()
        };
        let answered = Note {
            answer: Some(library::Answer {
                text: "yes".into(),
                at: 5.0,
                by: Default::default(),
                agent: None,
            }),
            edited: 5.0,
            ..base.clone()
        };
        let reworded = Note {
            text: "??".into(),
            edited: 6.0,
            ..base
        };
        let look = |name: &str, at: f64| Note {
            looked: vec![name.into()],
            edited: at,
            ..answered.clone()
        };
        for (a, b, want) in [
            (answered.clone(), reworded, 0),
            (look("a", 7.0), look("b", 8.0), 2),
        ] {
            let (a, b) = (Row::Note(a), Row::Note(b));
            let one = library::merge(&a, &b).unwrap_or_else(|| a.clone());
            let two = library::merge(&b, &a).unwrap_or_else(|| b.clone());
            assert_eq!(one, two);
            let Row::Note(m) = one else { panic!() };
            assert!(m.answer.is_some());
            assert_eq!(m.looked.len(), want);
        }
    }
}
