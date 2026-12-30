//! What a node does when a project of its person's own mesh joined an
//! organization (join.rs, docs/JOIN.md): write the copy's records, move
//! this machine's own agents to it, and carry what arrives late.
//!
//! The entry that says a project joined comes from another machine, and
//! permits nothing. Before a node acts on it, it checks for itself
//! ([`stands`]): this machine is in that organization, the organization's
//! signed role list lets its own person administer the copy, and that
//! person wrote the entry in a mesh of their own.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::goback::{records, Records};
use crate::join::{self, Baseline, Choice, Look, Out};
use crate::library::Row;
use crate::node::NodeInner;
use crate::projfiles;
use crate::store::Board;

const FILE: &str = "joins.json";
/// The mark on the copy for a change that was carried, or decided about.
const LATE: &str = "late/";

/// What this machine moved for a project, for an undo.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Moved {
    /// The copy.
    to: String,
    /// The join it was done for: a later one moves again. 0: it's being
    /// done, and `shown` says what may be visible already.
    at: f64,
    agents: Vec<String>,
    /// Repositories that the organization sees since: (path, mesh).
    #[serde(default)]
    shown: Vec<(String, String)>,
}

fn load(inner: &NodeInner) -> BTreeMap<String, Moved> {
    inner
        .data_dir
        .as_deref()
        .and_then(|d| std::fs::read(d.join(FILE)).ok())
        .and_then(|t| serde_json::from_slice(&t).ok())
        .unwrap_or_default()
}

fn save(inner: &NodeInner, m: &BTreeMap<String, Moved>) -> Result<()> {
    let Some(d) = inner.data_dir.as_deref() else {
        return Ok(());
    };
    aspen_core::wholefile::write(&d.join(FILE), serde_json::to_vec_pretty(m)?)?;
    Ok(())
}

// ---------------------------------------------------------- what to look at

/// Projects whose records changed since the last look. None: look at all.
fn dirty() -> &'static Mutex<Option<BTreeSet<String>>> {
    static D: OnceLock<Mutex<Option<BTreeSet<String>>>> = OnceLock::new();
    D.get_or_init(Default::default)
}

/// A record of `project` came from another machine.
pub fn poke(project: &str) {
    if let Some(s) = dirty().lock().unwrap().as_mut() {
        s.insert(project.to_owned());
    }
}

/// Since when late changes to a copy wait, and for what.
#[derive(Debug, Clone, Serialize)]
pub struct Waits {
    since: f64,
    why: String,
    /// The machine that holds them: this one.
    node: String,
}

fn waiting() -> &'static Mutex<BTreeMap<String, Waits>> {
    static W: OnceLock<Mutex<BTreeMap<String, Waits>>> = OnceLock::new();
    W.get_or_init(Default::default)
}

/// What late changes to project `copy` wait for, once that took long enough
/// to say.
pub fn waits(copy: &str) -> Option<Waits> {
    let w = waiting().lock().unwrap().get(copy).cloned()?;
    (crate::store::now_epoch() - w.since > 600.0).then_some(w)
}

/// Look at every project that joined, for what isn't a record's change: a
/// role list, or a mesh that this machine is in now.
pub fn look_again() {
    *dirty().lock().unwrap() = None;
}

// -------------------------------------------------------------- the check

/// This machine's person owns mesh `mesh`.
pub(crate) fn own(inner: &NodeInner, mesh: &str) -> bool {
    if inner.mesh().is_none_or(|m| m.mesh_name() == mesh) {
        return crate::caller::local(inner).mesh_owner;
    }
    crate::authz::owner_in_mesh(inner, mesh)
}

/// The person's ids in a mesh of their own.
pub(crate) fn ids_in(inner: &NodeInner, mesh: &str) -> Vec<String> {
    ["owner".to_owned()]
        .into_iter()
        .chain(crate::holders::me(inner, mesh).person)
        .collect()
}

/// This machine's person wrote the entry, about a project of a mesh of their
/// own.
fn wrote(inner: &NodeInner, was: &Board, o: &Out) -> Result<()> {
    let old = crate::boards::mesh_of(inner, was);
    if old == o.mesh || !own(inner, &old) {
        anyhow::bail!("the project isn't in a mesh of this person's own");
    }
    let by = o.edited_by.as_ref().map_or("", |b| b.person.as_str());
    if !ids_in(inner, &old).iter().any(|p| p == by) {
        anyhow::bail!("somebody else wrote the entry about the join");
    }
    Ok(())
}

/// Whether what the entry says holds for this machine. The error says what
/// is missing, which may still come.
fn stands(inner: &Arc<NodeInner>, was: &Board, o: &Out) -> Result<Board> {
    let mesh = inner.mesh().context("this machine is in no mesh")?;
    wrote(inner, was, o)?;
    if !mesh.mesh_names().contains(&o.mesh) {
        anyhow::bail!("this machine isn't in {}", o.org);
    }
    let me = crate::holders::me(inner, &o.mesh)
        .person
        .context("this machine has no person there")?;
    let list = mesh
        .role_list(&o.to)
        .filter(|l| l.org == o.mesh)
        .context("no role list for the copy yet")?;
    let admin = crate::authz::Cap::ProjectAdmin.name();
    if me != o.person || !list.allows(&me, admin, crate::mesh::now_secs()) {
        anyhow::bail!("this person doesn't administer the copy");
    }
    crate::boards::find(inner, &o.to)
        .filter(|b| !b.deleted && b.mesh.as_deref() == Some(o.mesh.as_str()))
        .context("the copy isn't here yet")
}

// --------------------------------------------------------------- the copy

/// The contents that records name, with the node each was written on.
fn contents(r: &Records) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = r
        .files
        .iter()
        .filter(|f| !f.deleted)
        .map(|f| (f.sha.clone(), f.node.clone()))
        .collect();
    for row in &r.rows {
        v.extend(
            row.files()
                .iter()
                .map(|f| (f.sha.clone(), row.node().to_owned())),
        );
    }
    v.sort();
    v.dedup_by(|a, b| a.0 == b.0);
    v
}

pub(crate) fn shas(r: &Records) -> Vec<String> {
    contents(r).into_iter().map(|(sha, _)| sha).collect()
}

/// The contents of project `id` that this machine doesn't have.
pub(crate) fn lacking(inner: &NodeInner, id: &str, r: &Records) -> Vec<(String, String, String)> {
    contents(r)
        .into_iter()
        .filter(|(sha, _)| !projfiles::project_has_blob(inner, id, sha))
        .map(|(sha, node)| (id.to_owned(), sha, node))
        .collect()
}

/// Write records into the copy. Nobody works in it yet, so this writes over
/// what an earlier try left there.
pub(crate) fn write(inner: &Arc<NodeInner>, c: &Records) -> Result<()> {
    let b = c.board.as_ref().context("the copy has no record")?;
    for sha in shas(c) {
        inner.store.add_project_blob(&b.id, &sha)?;
    }
    crate::boards::upsert_and_notify(inner, b)?;
    for w in &c.items {
        inner.store.put_work(w)?;
    }
    for f in &c.files {
        inner.store.put_file_entry(f)?;
    }
    for r in &c.rows {
        inner.store.put_standard_row(r)?;
    }
    projfiles::wake();
    crate::federation::broadcast_roster(inner);
    Ok(())
}

/// Write the join's entry on the original.
pub(crate) fn say(inner: &Arc<NodeInner>, project: &str, mut o: Out) -> Result<()> {
    o.id = join::OUT.into();
    o.edited = inner.store.hlc_now();
    // The person's own word, whatever console it came through.
    let mut by = crate::caller::by(inner);
    if let Some(b) = crate::boards::find(inner, project) {
        let old = b
            .mesh
            .unwrap_or_else(|| inner.mesh().map(|m| m.mesh_name()).unwrap_or_default());
        if own(inner, &old) && crate::caller::current().is_none_or(|c| c.owner) {
            by.person = "owner".into();
        }
    }
    o.edited_by = Some(by);
    crate::boards::put_back(inner, &json!({ "id": project, "joins": [o] }))?;
    crate::federation::broadcast_roster(inner);
    poke(project);
    Ok(())
}

// ----------------------------------------------------- this machine's part

/// Do this machine's part for every project that joined, or whose join was
/// undone. Called by the watchdog's tick; with nothing changed since the
/// last one, it reads nothing.
pub async fn tend(inner: &Arc<NodeInner>) {
    let changed = dirty().lock().unwrap().replace(BTreeSet::new());
    if changed.as_ref().is_some_and(|s| s.is_empty()) {
        return;
    }
    let look = |only: Option<BTreeSet<String>>, sure: BTreeSet<String>| {
        let i = inner.clone();
        async move {
            tokio::task::spawn_blocking(move || pass(&i, only.as_ref(), &sure))
                .await
                .unwrap_or_default()
        }
    };
    let mut left = look(changed, BTreeSet::new()).await;
    // Something late is to be written. What the copy holds decides how, so
    // first make sure that this machine has all of it.
    for (was, copy, from) in std::mem::take(&mut left.unsure) {
        match crate::joinrun::current(inner, &copy, &from).await {
            // Right away: the answer is about now.
            Ok(()) => {
                waiting().lock().unwrap().remove(&copy);
                let one = BTreeSet::from([was]);
                let more = look(Some(one.clone()), one).await;
                left.again.extend(more.again);
                left.wants.extend(more.wants);
            }
            Err(e) => {
                let why = format!("{e:#}");
                tracing::debug!(project = %was, reason = %why, "late changes wait");
                let mut w = waiting().lock().unwrap();
                w.entry(copy)
                    .or_insert_with(|| Waits {
                        since: crate::store::now_epoch(),
                        why: String::new(),
                        node: inner.node_name(),
                    })
                    .why = why;
                left.again.insert(was);
            }
        }
    }
    for (project, sha, node) in left.wants.into_iter().take(50) {
        if let Err(e) = projfiles::fetch_blob(inner, &project, &sha, Some(&node)).await {
            tracing::debug!(project, sha, error = %e, "a joined project's file isn't here yet");
        }
    }
    let mut d = dirty().lock().unwrap();
    if let Some(s) = d.as_mut() {
        s.extend(left.again);
    }
}

#[derive(Default)]
struct Left {
    /// Projects to look at again on the next tick.
    again: BTreeSet<String>,
    wants: Vec<(String, String, String)>,
    /// Originals with something to write into the copy, before it's known
    /// that this machine has all of the copy: the original, the copy, and
    /// the machine that ran the join.
    unsure: Vec<(String, String, String)>,
}

/// `sure`: the originals whose copy is known to be complete here.
fn pass(
    inner: &Arc<NodeInner>,
    changed: Option<&BTreeSet<String>>,
    sure: &BTreeSet<String>,
) -> Left {
    let mut left = Left::default();
    let mut moved = load(inner);
    for b in inner.store.boards(false).unwrap_or_default() {
        let Some(o) = join::entry(&b) else { continue };
        if changed.is_some_and(|c| !c.contains(&b.id) && !c.contains(&o.to)) {
            continue;
        }
        let r = match o.state.as_str() {
            "joined" => {
                let sure = sure.contains(&b.id);
                joined(inner, &b, &o, &mut moved, sure, &mut left)
            }
            "undone" => undone(inner, &b, &o, &mut moved),
            _ => Ok(()),
        };
        if let Err(e) = r {
            tracing::debug!(project = %b.id, reason = %e, "not this machine's part of a join yet");
            left.again.insert(b.id.clone());
        }
    }
    left
}

fn joined(
    inner: &Arc<NodeInner>,
    was: &Board,
    o: &Out,
    moved: &mut BTreeMap<String, Moved>,
    sure: bool,
    left: &mut Left,
) -> Result<()> {
    let copy = stands(inner, was, o)?;
    if moved.get(&was.id).is_none_or(|m| m.at != o.at) {
        move_agents(inner, was, &copy, o, moved)?;
    }
    carry(inner, was, &copy, o, sure, left)
}

/// This machine's agents on the original, by their names here.
fn own_agents(inner: &NodeInner, was: &Board) -> Vec<String> {
    let here: BTreeSet<String> = inner
        .store
        .agents()
        .unwrap_or_default()
        .into_iter()
        .map(|a| a.name)
        .collect();
    let node = inner.node_name();
    let listed = match &was.agents {
        Some(a) => crate::store::live_agents(Some(a)),
        None => crate::store::panes_and_bench(&was.layout, was.bench.as_ref()),
    };
    let mut v: Vec<String> = listed
        .iter()
        .map(|a| match a.rsplit_once('@') {
            Some((key, n)) if n == node => key.to_owned(),
            _ => a.clone(),
        })
        .filter(|a| here.contains(a))
        .collect();
    v.sort();
    v.dedup();
    v
}

fn entry_of(inner: &NodeInner, agent: &str, person: &str) -> Value {
    let addr = format!("{agent}@{}", inner.node_name());
    crate::store::agent_entry(&addr, person, person, inner.store.hlc_now())
}

/// What `moved` says is written before a repository becomes visible, so an
/// undo knows of it also when this stops in the middle.
fn move_agents(
    inner: &Arc<NodeInner>,
    was: &Board,
    copy: &Board,
    o: &Out,
    moved: &mut BTreeMap<String, Moved>,
) -> Result<()> {
    let agents = own_agents(inner, was);
    let mut m = Moved {
        to: copy.id.clone(),
        at: 0.0,
        agents: vec![],
        // From an earlier try, or from a join whose undo this machine never
        // saw: those are visible because of a join too.
        shown: moved
            .get(&was.id)
            .map(|m| m.shown.clone())
            .unwrap_or_default(),
    };
    // Before anyone there can see the agents: a repository with none of its
    // meshes set is nobody's.
    let repos: BTreeMap<String, std::path::PathBuf> = inner
        .store
        .agents()?
        .into_iter()
        .map(|a| (a.name, a.repo))
        .collect();
    let mut show = BTreeMap::new();
    for repo in agents.iter().filter_map(|a| repos.get(a)) {
        let mut on = inner.store.exposed_meshes(repo)?;
        if !on.contains(&o.mesh) {
            on.push(o.mesh.clone());
            show.insert(repo, on);
            let it = (repo.to_string_lossy().into_owned(), o.mesh.clone());
            if !m.shown.contains(&it) {
                m.shown.push(it);
            }
        }
    }
    moved.insert(was.id.clone(), m.clone());
    save(inner, moved)?;
    for (repo, on) in show {
        inner.store.set_exposure(repo, &on)?;
    }
    if agents.is_empty() {
        m.at = o.at;
        moved.insert(was.id.clone(), m);
        return save(inner, moved);
    }
    // The person's own desk comes along, if the copy has none yet.
    let desk = crate::boards::desk_key(inner, None);
    if inner.store.desk(&copy.id, &desk).is_none() {
        if let Some(d) = inner.store.desk(&was.id, &desk) {
            inner.store.merge_desk(&copy.id, &desk, &d, false)?;
        }
    }
    let on = crate::store::live_agents(copy.agents.as_ref());
    let node = inner.node_name();
    let entries: Vec<Value> = agents
        .iter()
        .filter(|a| !on.contains(&format!("{a}@{node}")))
        .map(|a| entry_of(inner, a, &o.person))
        .collect();
    if !entries.is_empty() {
        crate::boards::put_back(inner, &json!({ "id": copy.id, "agents": entries }))?;
    }
    for a in &agents {
        tell(inner, a, &copy.id, &news(inner, a, was, copy, &o.org));
    }
    crate::federation::broadcast_roster(inner);
    tracing::info!(project = %was.id, to = %copy.id, agents = agents.len(), "moved this machine's agents to the organization's copy");
    (m.at, m.agents) = (o.at, agents);
    moved.insert(was.id.clone(), m);
    save(inner, moved)
}

fn tell(inner: &Arc<NodeInner>, agent: &str, project: &str, body: &str) {
    let display = format!("@{}", crate::addr::bare(agent));
    let thread = format!("project:{project}");
    match inner.store.insert_message(
        "operator",
        agent,
        &display,
        "ambient",
        body,
        Some(&thread),
        None,
        None,
    ) {
        Ok(_) => inner.tick_delivery(agent),
        Err(e) => tracing::warn!(agent, error = %e, "project notice not queued"),
    }
}

/// What an agent is told: its project is another one now, and so are the
/// ids of its work.
fn news(inner: &NodeInner, agent: &str, was: &Board, copy: &Board, org: &str) -> String {
    let mut s = format!(
        "[project] \u{201c}{}\u{201d} joined {org}, and its team goes on there, with you on it. The \
         Brief, the files, the decisions, and the memory are the same. Your conversation and your \
         folder didn't change.",
        was.name
    );
    let node = inner.node_name();
    let mine: Vec<String> = inner
        .store
        .work_items(Some(&copy.id))
        .unwrap_or_default()
        .iter()
        .filter(|w| !w.deleted && w.status != "done" && w.is_for(agent, &node))
        .filter_map(|w| {
            Some(format!(
                "- {} is now {}: {}",
                join::was_id(w)?,
                w.id,
                w.title
            ))
        })
        .collect();
    s.push_str(" Work items have new ids.");
    if !mine.is_empty() {
        s.push_str(" Yours:\n");
        s.push_str(&mine.join("\n"));
    }
    s
}

/// The join was undone. The original lists its agents still, so they're on it
/// again. The copy keeps its list: the controller archived it before anyone
/// wrote that the join was undone, so it has no team, and a machine that
/// changed it now would be alone with the change.
fn undone(
    inner: &Arc<NodeInner>,
    was: &Board,
    o: &Out,
    moved: &mut BTreeMap<String, Moved>,
) -> Result<()> {
    let Some(m) = moved.get(&was.id).cloned() else {
        return Ok(());
    };
    wrote(inner, was, o)?;
    // Only what the join showed. Another project of the organization can
    // have an agent in the same repository since.
    let used = shown_for_others(inner, &m);
    if hand_over(&m, &used, moved) {
        save(inner, moved)?;
    }
    for (path, mesh) in m.shown.iter().filter(|s| !used.contains_key(*s)) {
        let p = std::path::Path::new(path);
        let mut on = inner.store.exposed_meshes(p)?;
        on.retain(|x| x != mesh);
        inner.store.set_exposure(p, &on)?;
    }
    for a in &m.agents {
        tell(
            inner,
            a,
            &was.id,
            &format!(
                "[project] The join of \u{201c}{}\u{201d} was undone. You're on the project as it was \
                 before, with its work items and their earlier ids. Read the Brief and the work \
                 items again before you go on.",
                was.name
            ),
        );
    }
    moved.remove(&was.id);
    save(inner, moved)?;
    crate::federation::broadcast_roster(inner);
    Ok(())
}

/// A repository that stays visible because another project uses it. When that
/// one joined too, its own undo ends what this join began.
fn hand_over(m: &Moved, used: &Used, moved: &mut BTreeMap<String, Moved>) -> bool {
    let mut any = false;
    for s in &m.shown {
        let Some(by) = used.get(s) else { continue };
        for x in moved.values_mut().filter(|x| by.contains(&x.to)) {
            if !x.shown.contains(s) {
                x.shown.push(s.clone());
                any = true;
            }
        }
    }
    any
}

/// (path, mesh), and the projects of that mesh with an agent there.
type Used = BTreeMap<(String, String), BTreeSet<String>>;

/// Which repositories are in use by an agent on a project other than the
/// join's own copy.
fn shown_for_others(inner: &Arc<NodeInner>, m: &Moved) -> Used {
    let repos: BTreeMap<String, String> = inner
        .store
        .agents()
        .unwrap_or_default()
        .into_iter()
        .map(|a| (a.name, a.repo.to_string_lossy().into_owned()))
        .collect();
    let mut out = Used::new();
    for b in inner.store.boards(false).unwrap_or_default() {
        let Some(mesh) = b.mesh.clone().filter(|_| b.id != m.to) else {
            continue;
        };
        for a in crate::topology::board_panes(inner, &b) {
            if let Some(r) = repos.get(&a) {
                out.entry((r.clone(), mesh.clone()))
                    .or_default()
                    .insert(b.id.clone());
            }
        }
    }
    out
}

// ------------------------------------------------------------ late records

/// The changes that the copy's record says are settled.
fn settled(copy: &Board) -> BTreeSet<String> {
    copy.joins
        .as_ref()
        .and_then(|j| j.as_array())
        .into_iter()
        .flatten()
        .filter(|e| e["removed"] != true)
        .filter_map(|e| Some(e["id"].as_str()?.strip_prefix(LATE)?.to_owned()))
        .collect()
}

fn mark(inner: &NodeInner, keys: &[String]) -> Vec<Value> {
    keys.iter()
        .map(|k| json!({ "id": format!("{LATE}{k}"), "edited": inner.store.hlc_now() }))
        .collect()
}

/// The libraries of this person's that joined `org`: the old id, and the new
/// one.
pub(crate) fn libraries(inner: &NodeInner, org: &str) -> BTreeMap<String, String> {
    inner
        .store
        .boards(false)
        .unwrap_or_default()
        .iter()
        .filter(|b| crate::library::is_library(b))
        .filter_map(|b| {
            let o = join::out(b).filter(|o| o.state == "joined" && o.mesh == org)?;
            Some((b.id.clone(), o.to))
        })
        .collect()
}

/// A library joined after projects that use its patterns. Their records
/// name it by its old id, and so do the items about its versions.
pub(crate) fn relink(inner: &Arc<NodeInner>, org: &str, old: &str, new: &str) -> Result<()> {
    let copies: Vec<String> = inner
        .store
        .boards(false)?
        .iter()
        .filter_map(join::out)
        .filter(|o| o.state == "joined" && o.mesh == org && o.to != new)
        .map(|o| o.to)
        .collect();
    let t = inner.store.hlc_now();
    let by = crate::caller::by(inner);
    for id in copies {
        for r in inner.store.standard_rows(Some(&id))? {
            let mut n = r.clone();
            let mut gone = r;
            match (&mut n, &mut gone) {
                // With the stamp it had, so that a late change to the
                // original's still compares with it.
                (Row::Use(n), Row::Use(g)) if g.library == old && !g.removed => {
                    n.library = new.to_owned();
                    (g.removed, g.edited, g.edited_by) = (true, t, by.clone());
                }
                (Row::WhyNot(n), Row::WhyNot(g)) if g.library == old && !g.removed => {
                    n.library = new.to_owned();
                    (g.removed, g.edited, g.edited_by) = (true, t, by.clone());
                }
                _ => continue,
            }
            if inner.store.standard_row(&id, &n.id())?.is_none() {
                inner.store.put_standard_row(&n)?;
            }
            inner.store.put_standard_row(&gone)?;
        }
        for w in inner.store.work_items(Some(&id))? {
            let Some(a) = crate::standards::about(&w).filter(|a| a.library == old) else {
                continue;
            };
            if w.deleted {
                continue;
            }
            let mut n = w.clone();
            n.id = crate::standards::item_id(&id, new, &a.name, a.version);
            n.metadata["standard"]["library"] = json!(new);
            if inner.store.work_item(&n.id)?.is_none() {
                inner.store.put_work(&n)?;
            }
            let mut gone = w;
            gone.deleted = true;
            gone.edited_by = Some(by.clone());
            crate::work::touch(&mut gone, &["deleted"], t);
            inner.store.put_work(&gone)?;
        }
    }
    Ok(())
}

/// The baseline, from the original's files. None: its content isn't here.
pub(crate) fn baseline(inner: &NodeInner, was: &str) -> Result<Option<Baseline>> {
    let e = inner
        .store
        .file_entry(was, join::KEPT)?
        .filter(|e| !e.deleted)
        .context("the project has no record of what was copied")?;
    if !projfiles::project_has_blob(inner, was, &e.sha) {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&projfiles::read_blob(
        inner, &e.sha,
    )?)?))
}

fn carry(
    inner: &Arc<NodeInner>,
    was: &Board,
    copy: &Board,
    o: &Out,
    sure: bool,
    left: &mut Left,
) -> Result<()> {
    let Some(base) = baseline(inner, &was.id)? else {
        if let Some(e) = inner.store.file_entry(&was.id, join::KEPT)? {
            left.wants.push((was.id.clone(), e.sha, e.node));
        }
        left.again.insert(was.id.clone());
        return Ok(());
    };
    put(inner, was, copy, o, &base, &BTreeSet::new(), sure, left).map(|_| ())
}

/// Write what's late into the copy, and what a person takes. Returns what's
/// left to choose. Unless it's `sure` that this machine has all of the copy,
/// this writes nothing and says so in `left`: against an old copy, a change
/// would look like one that nobody else touched.
#[allow(clippy::too_many_arguments)]
fn put(
    inner: &Arc<NodeInner>,
    was: &Board,
    copy: &Board,
    o: &Out,
    base: &Baseline,
    take: &BTreeSet<String>,
    sure: bool,
    left: &mut Left,
) -> Result<Vec<Choice>> {
    if base.to.id != copy.id || base.to.was != was.id {
        anyhow::bail!("what was copied went to another project");
    }
    let orig = records(&inner.store, &was.id)?;
    let there = records(&inner.store, &copy.id)?;
    let settled = settled(copy);
    let mut to = base.to.clone();
    to.libraries = libraries(inner, &to.mesh);
    let mut l = join::late(
        &orig,
        &there,
        &Look {
            base,
            to: &to,
            settled: &settled,
            take,
            now: inner.store.hlc_now(),
            at: o.at,
        },
    )?;
    if l.nothing() && l.done.is_empty() {
        waiting().lock().unwrap().remove(&copy.id);
        return Ok(l.choices);
    }
    if !sure {
        left.unsure
            .push((was.id.clone(), copy.id.clone(), o.node.clone()));
        return Ok(l.choices);
    }
    // Contents first, so the copy names nothing that nobody there has. What
    // waits for one isn't settled.
    let mut waits = false;
    let mut here = |files: Vec<(String, String)>| -> Result<bool> {
        let mut all = true;
        for (sha, node) in files {
            if projfiles::project_has_blob(inner, &copy.id, &sha) {
                continue;
            }
            if projfiles::project_has_blob(inner, &was.id, &sha) {
                inner.store.add_project_blob(&copy.id, &sha)?;
            } else {
                left.wants.push((was.id.clone(), sha, node));
                (all, waits) = (false, true);
            }
        }
        Ok(all)
    };
    let mut held: Vec<String> = Vec::new();
    let mut files = Vec::new();
    for f in std::mem::take(&mut l.files) {
        if f.deleted || here(vec![(f.sha.clone(), f.node.clone())])? {
            files.push(f);
        } else {
            held.push(format!("file/{}@", f.path));
        }
    }
    let mut rows = Vec::new();
    for r in std::mem::take(&mut l.rows) {
        let need = r
            .files()
            .iter()
            .map(|f| (f.sha.clone(), r.node().to_owned()))
            .collect();
        if here(need)? {
            rows.push(r);
        } else {
            held.push("row/".into());
        }
    }
    (l.files, l.rows) = (files, rows);
    l.done.retain(|k| !held.iter().any(|h| k.starts_with(h)));
    if waits {
        left.again.insert(was.id.clone());
    }
    if l.nothing() && l.done.is_empty() {
        return Ok(l.choices);
    }

    for w in &l.items {
        inner.store.put_work(w)?;
    }
    for f in &l.files {
        inner.store.put_file_entry(f)?;
    }
    for r in &l.rows {
        inner.store.put_standard_row(r)?;
    }
    // Fields with the stamps they had, so two machines write the same.
    let mut b = serde_json::to_value(copy)?;
    for (f, v, t) in &l.fields {
        b[*f] = v.clone();
        b["stamps"][*f] = json!(t);
    }
    for (set, e) in &l.entries {
        b[*set] = crate::store::merge_decisions(&b[*set], &json!([e]));
    }
    b["joins"] = crate::store::merge_decisions(&b["joins"], &json!(mark(inner, &l.done)));
    crate::boards::upsert_and_notify(inner, &serde_json::from_value(b)?)?;
    let n = l.items.len() + l.files.len() + l.rows.len() + l.entries.len() + l.fields.len();
    if n > 0 {
        let _ = inner.store.record_event(
            &format!("project:{}", copy.id),
            "project_late",
            json!({ "changes": n }),
        );
        tracing::info!(project = %copy.id, changes = n, "carried late changes into the joined project");
    }
    projfiles::wake();
    crate::federation::broadcast_roster(inner);
    Ok(l.choices)
}

/// The original of a project that joined, if this machine holds it.
fn original(inner: &Arc<NodeInner>, copy: &str) -> Result<(Board, Board, Out)> {
    inner
        .store
        .boards(false)?
        .into_iter()
        .find_map(|b| {
            let o = join::out(&b).filter(|o| o.state == "joined" && o.to == copy)?;
            let c = stands(inner, &b, &o).ok()?;
            Some((b, c, o))
        })
        .context("the project didn't come from your own mesh, or this machine doesn't hold it")
}

/// What a person has to choose in the project `copy`.
pub fn choices(inner: &Arc<NodeInner>, copy: &str) -> Result<Vec<Choice>> {
    let Ok((was, copy, o)) = original(inner, copy) else {
        return Ok(vec![]);
    };
    let Some(base) = baseline(inner, &was.id)? else {
        return Ok(vec![]);
    };
    let mut to = base.to.clone();
    to.libraries = libraries(inner, &to.mesh);
    Ok(join::late(
        &records(&inner.store, &was.id)?,
        &records(&inner.store, &copy.id)?,
        &Look {
            base: &base,
            to: &to,
            settled: &settled(&copy),
            take: &BTreeSet::new(),
            now: 0.0,
            at: o.at,
        },
    )?
    .choices)
}

/// A person takes the original's version, or keeps the copy's. Returns what's
/// left to choose.
pub async fn choose(
    inner: &Arc<NodeInner>,
    copy: &str,
    key: &str,
    take: bool,
) -> Result<Vec<Choice>> {
    if take {
        let (_, c, o) = original(inner, copy)?;
        let mut tries = 0;
        while let Err(e) = crate::joinrun::current(inner, &c.id, &o.node).await {
            tries += 1;
            if tries == 4 {
                anyhow::bail!(
                    "nothing changed, because {} may not have all of \u{201c}{}\u{201d}: {e:#}. Try \
                     again in a minute",
                    inner.node_name(),
                    c.name
                );
            }
            // Somebody works in it right now: let the two meet.
            crate::federation::broadcast_roster(inner);
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }
    let (i, copy, key) = (inner.clone(), copy.to_owned(), key.to_owned());
    tokio::task::spawn_blocking(move || {
        settle(&i, &copy, &key, take)?;
        choices(&i, &copy)
    })
    .await?
}

fn settle(inner: &Arc<NodeInner>, copy: &str, key: &str, take: bool) -> Result<()> {
    if !choices(inner, copy)?.iter().any(|c| c.key == key) {
        anyhow::bail!("that was settled already, or it changed again. Look again");
    }
    let (was, c, o) = original(inner, copy)?;
    if !take {
        let marks = mark(inner, &[key.to_owned()]);
        crate::boards::put_back(inner, &json!({ "id": c.id, "joins": marks }))?;
        crate::federation::broadcast_roster(inner);
        return Ok(());
    }
    let base = baseline(inner, &was.id)?.context("the record of what was copied isn't here")?;
    let mut left = Left::default();
    let rest = put(
        inner,
        &was,
        &c,
        &o,
        &base,
        &BTreeSet::from([key.to_owned()]),
        true,
        &mut left,
    )?;
    if rest.iter().any(|c| c.key == key) || !left.wants.is_empty() {
        anyhow::bail!("the file's content isn't on this machine yet. Try again in a minute");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> (String, String) {
        (s.to_owned(), "acme".to_owned())
    }

    #[tokio::test]
    async fn what_a_join_shows_is_written_down_first_and_an_undo_ends_it() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let inner = &node.inner;
        let repo = t.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let path = repo.to_string_lossy().into_owned();
        inner
            .store
            .register_agent("a@web", &repo, "web", "s1", None, None, Default::default())
            .unwrap();
        let addr = format!("a@web@{}", inner.node_name());
        for (id, mesh) in [("p", None), ("c", Some("acme"))] {
            let mut b = json!({ "id": id, "name": "P", "mesh": mesh });
            if id == "p" {
                b["agents"] = json!([crate::store::agent_entry(&addr, "owner", "owner", 1.0)]);
            }
            crate::boards::put_back(inner, &b).unwrap();
        }
        let get = |id: &str| crate::boards::find(inner, id).unwrap();
        let o = Out {
            id: join::OUT.into(),
            state: "joined".into(),
            mesh: "acme".into(),
            to: "c".into(),
            person: "p-ana".into(),
            at: 7.0,
            ..Default::default()
        };
        // An earlier try stopped after the repository became visible.
        inner
            .store
            .set_exposure(&repo, &["acme".to_owned()])
            .unwrap();
        let half = Moved {
            to: "c".into(),
            shown: vec![n(&path)],
            ..Default::default()
        };
        let mut moved = BTreeMap::from([("p".to_owned(), half)]);
        move_agents(inner, &get("p"), &get("c"), &o, &mut moved).unwrap();
        assert_eq!(moved["p"].shown, [n(&path)], "it's still the join's");
        assert_eq!((moved["p"].at, moved["p"].agents.len()), (7.0, 1));
        assert_eq!(load(inner), moved);

        // Somebody else's word doesn't undo it.
        let mut e = o.clone();
        e.state = "undone".into();
        e.edited_by = Some(crate::caller::By {
            person: "p-bo".into(),
            ..crate::caller::by(inner)
        });
        assert!(undone(inner, &get("p"), &e, &mut moved).is_err());
        assert_eq!(inner.store.exposed_meshes(&repo).unwrap(), ["acme"]);
        e.edited_by.as_mut().unwrap().person = "owner".into();
        undone(inner, &get("p"), &e, &mut moved).unwrap();
        assert!(inner.store.exposed_meshes(&repo).unwrap().is_empty());
        assert!(load(inner).is_empty());
    }

    /// Two projects in one repository, both undone; and a machine that never
    /// saw the undo between two joins. Afterwards nothing is visible.
    #[tokio::test]
    async fn after_every_undo_the_organization_sees_no_repository() {
        for second in ["p2", "p1"] {
            let t = tempfile::tempdir().unwrap();
            let node = crate::node::Node::open(&t.path().join("data")).unwrap();
            let inner = &node.inner;
            let repo = t.path().join("repo");
            std::fs::create_dir_all(&repo).unwrap();
            for (a, p) in [("a@web", "p1"), ("b@web", "p2")] {
                inner
                    .store
                    .register_agent(a, &repo, "web", "s1", None, None, Default::default())
                    .unwrap();
                let addr = format!("{a}@{}", inner.node_name());
                let e = crate::store::agent_entry(&addr, "owner", "owner", 1.0);
                crate::boards::put_back(inner, &json!({ "id": p, "name": p, "agents": [e] }))
                    .unwrap();
            }
            for c in ["c1", "c2"] {
                crate::boards::put_back(inner, &json!({ "id": c, "name": c, "mesh": "acme" }))
                    .unwrap();
            }
            let get = |id: &str| crate::boards::find(inner, id).unwrap();
            let out = |to: &str, at: f64| Out {
                mesh: "acme".into(),
                to: to.into(),
                person: "p-ana".into(),
                at,
                edited_by: Some(crate::caller::By {
                    person: "owner".into(),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let mut moved = BTreeMap::new();
            move_agents(inner, &get("p1"), &get("c1"), &out("c1", 1.0), &mut moved).unwrap();
            if second == "p1" {
                // That join was undone, and this machine was off.
                crate::boards::put_back(inner, &json!({ "id": "c1", "status": "archived" }))
                    .unwrap();
            }
            let o2 = out("c2", 2.0);
            move_agents(inner, &get(second), &get("c2"), &o2, &mut moved).unwrap();
            let seen = || inner.store.exposed_meshes(&repo).unwrap();
            assert_eq!(seen(), ["acme"]);
            for (p, c, at) in [("p1", "c1", 1.0), (second, "c2", 2.0)] {
                if p == second && c == "c1" {
                    continue;
                }
                crate::boards::put_back(inner, &json!({ "id": c, "status": "archived" })).unwrap();
                undone(inner, &get(p), &out(c, at), &mut moved).unwrap();
            }
            assert!(seen().is_empty(), "the second join was of {second}");
        }
    }

    #[test]
    fn a_repository_that_two_joins_use_is_the_other_ones_after_an_undo() {
        let m = Moved {
            to: "c1".into(),
            shown: vec![n("/r"), n("/s")],
            ..Default::default()
        };
        let other = Moved {
            to: "c2".into(),
            ..Default::default()
        };
        let mut moved = BTreeMap::from([("p1".to_owned(), m.clone()), ("p2".to_owned(), other)]);
        let used = Used::from([(n("/r"), BTreeSet::from(["c2".to_owned()]))]);
        assert!(hand_over(&m, &used, &mut moved));
        assert_eq!(moved["p2"].shown, [n("/r")]);
        assert!(!hand_over(&m, &used, &mut moved), "once");
    }
}
