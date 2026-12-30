//! Joining projects of a person's own mesh to an organization: the run
//! (docs/JOIN.md). A person selects projects, reads what will happen, and
//! approves once at the organization's controller. The node does the rest:
//! it goes on with the console closed, and after a restart, from the step
//! it had reached.
//!
//! One project at a time. Each has its own entry on its record (join.rs)
//! and its own undo. When one fails, the run stops there, and the person
//! says whether to try again, skip it, or stop.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::goback::{records, row_gone};
use crate::grove;
use crate::grove::Controller;
use crate::join::{self, Baseline, Out, To};
use crate::joining;
use crate::library::{self, Row};
use crate::node::NodeInner;
use crate::store::{now_epoch, Board, ProjectDigest};

const FILE: &str = "join-run.json";
/// The most projects in one selection: the controller takes as many.
pub const MOST: usize = 100;
/// How long a permit lasts at the controller.
const PERMIT: f64 = 7.0 * 86400.0;
/// How long a step waits for another machine before the run stops there.
const PATIENCE: f64 = 600.0;
const HOME_TIMEOUT: Duration = Duration::from_secs(30);

/// What's next for one project.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Check it again, and hold it.
    #[default]
    Hold,
    /// Ask the controller for the new project.
    Make,
    /// Wait until this machine and the home know it.
    Known,
    Copy,
    /// List a library's versions in the catalog.
    List,
    /// Wait until the home holds the copy.
    Home,
    /// Say that it joined, and archive the original.
    Record,
    Done,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Item {
    pub source: String,
    pub name: String,
    pub library: bool,
    pub step: Step,
    /// The copy.
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub to_name: String,
    /// `waiting`, `joining`, `joined`, `failed`, `skipped`, or `undone`.
    pub state: String,
    /// What it waits for, or why it failed.
    #[serde(default)]
    pub why: String,
    /// Since when it waits for the same thing.
    #[serde(default)]
    since: f64,
    #[serde(default)]
    pub at: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    /// The organization's mesh, its name, and the person's own mesh.
    pub org: String,
    pub org_name: String,
    pub from: String,
    /// `approval`, `backup`, `missing` (the backup lacks a part),
    /// `running`, `stopped` (one failed), `done`, or `ended`.
    pub state: String,
    #[serde(default)]
    pub permit: String,
    #[serde(default)]
    pub approve_uri: String,
    /// Whether the permit was ended, once the run was over.
    #[serde(default)]
    withdrawn: bool,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub backup: String,
    #[serde(default)]
    pub missing: Vec<(String, String)>,
    /// Whether a notice said that it waits for an answer, or that it's done.
    #[serde(default)]
    pub told: bool,
    /// Machines that the person says are gone.
    #[serde(default)]
    pub gone: Vec<String>,
    pub at: f64,
    pub items: Vec<Item>,
}

impl Run {
    pub fn over(&self) -> bool {
        matches!(self.state.as_str(), "done" | "ended")
    }
}

// ----------------------------------------------------------------- its file

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn load(inner: &NodeInner) -> Option<Run> {
    let d = inner.data_dir.as_deref()?;
    serde_json::from_slice(&std::fs::read(d.join(FILE)).ok()?).ok()
}

/// Change the run in its file. None: there's no such run any more.
fn change(inner: &NodeInner, id: &str, f: impl FnOnce(&mut Run)) -> Result<Option<Run>> {
    let _one = lock();
    let Some(mut r) = load(inner).filter(|r| r.id == id) else {
        return Ok(None);
    };
    f(&mut r);
    write(inner, &r)?;
    Ok(Some(r))
}

fn write(inner: &NodeInner, r: &Run) -> Result<()> {
    let d = inner
        .data_dir
        .as_deref()
        .context("this node has no data folder")?;
    aspen_core::wholefile::write(&d.join(FILE), serde_json::to_vec_pretty(r)?)?;
    Ok(())
}

fn wake() -> &'static tokio::sync::Notify {
    static W: OnceLock<tokio::sync::Notify> = OnceLock::new();
    W.get_or_init(tokio::sync::Notify::new)
}

// -------------------------------------------------------------- the meshes

/// An organization that this machine is in, and its controller.
#[derive(Clone)]
struct Org {
    mesh: String,
    name: String,
    ctl: Controller,
}

fn orgs(inner: &NodeInner) -> Vec<Org> {
    let Some(m) = inner.mesh() else { return vec![] };
    m.configs()
        .into_iter()
        .filter_map(|c| {
            let ctl = c.controller.filter(|c| c.stopped.is_none())?;
            // A home and a workspace have no mesh of a person's own.
            let me = crate::holders::me(inner, &c.mesh);
            (me.person.is_some() && !me.service).then(|| Org {
                name: if ctl.name.is_empty() {
                    c.mesh.clone()
                } else {
                    ctl.name.clone()
                },
                mesh: c.mesh,
                ctl,
            })
        })
        .collect()
}

fn org(inner: &NodeInner, mesh: &str) -> Result<Org> {
    orgs(inner)
        .into_iter()
        .find(|o| o.mesh == mesh)
        .with_context(|| match mesh {
            "" => "say which organization: org is missing".to_owned(),
            m => format!("this machine isn't signed in to {m}"),
        })
}

/// The person's own mesh: the one that no organization runs. With the
/// fingerprint of its root key, as the controller gets it.
fn own_mesh(inner: &NodeInner) -> Option<(String, String)> {
    let m = inner.mesh()?;
    m.configs()
        .into_iter()
        .filter(|c| c.controller.is_none())
        .find(|c| joining::own(inner, &c.mesh))
        .map(|c| (c.mesh.clone(), grove::fingerprint(&c.root_public)))
}

async fn ask(inner: &Arc<NodeInner>, o: &Org, what: &'static str, body: Value) -> Result<Value> {
    let mesh = inner.mesh().context("this machine is in no mesh")?;
    let o = o.clone();
    tokio::task::spawn_blocking(move || {
        grove::join(&o.ctl.api, &mesh.identity, &o.mesh, what, body)
    })
    .await?
    .map_err(|e| match grove::refusal(&e) {
        Some(r) if r.status == 404 && r.code != "no_such_permit" && r.code != "no_such_project" && r.code != "not_in_permit" => {
            anyhow!("the organization's controller doesn't know joins yet. Ask an administrator to update it")
        }
        _ => e,
    })
}

// --------------------------------------------------------------- the check

/// One of the person's machines that isn't ready, and why.
#[derive(Debug, Clone, Serialize)]
pub struct Machine {
    pub name: String,
    /// `not_in` (it hasn't signed in to the organization), `old` (its
    /// Aspen doesn't know joins), or `off` (it's off, which is fine).
    pub why: &'static str,
    /// The person may say that it's gone.
    pub blocks: bool,
}

/// What looks like a secret, and where.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Secret {
    pub place: String,
    pub line: usize,
    pub what: &'static str,
}

/// What one project would bring, and what's in the way.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Check {
    pub id: String,
    pub name: String,
    pub library: bool,
    /// Why it can't join now. Empty: it's ready.
    pub blocked: Vec<String>,
    pub agents: Vec<Value>,
    pub items: usize,
    pub files: usize,
    pub bytes: u64,
    pub decisions: usize,
    pub memory: usize,
    pub versions: usize,
    /// Libraries whose patterns it uses that aren't in the organization.
    pub uses: Vec<String>,
    pub secrets: Vec<Secret>,
    /// Files whose content isn't on this machine yet.
    pub away: usize,
}

/// Projects of the person's own mesh that could join.
fn candidates(inner: &NodeInner, own: &str) -> Vec<Board> {
    let primary = inner.mesh().map(|m| m.mesh_name()).unwrap_or_default();
    let mut v: Vec<Board> = inner
        .store
        .boards(false)
        .unwrap_or_default()
        .into_iter()
        .filter(|b| b.query.is_none() && b.mesh.as_deref().unwrap_or(&primary) == own)
        .filter(|b| crate::projects::status(b) != "archived")
        .collect();
    v.sort_by_key(|b| (!library::is_library(b), b.name.to_lowercase()));
    v
}

fn blocked(b: &Board, run: Option<&str>) -> Vec<String> {
    let mut v = vec![];
    if b.deleted {
        v.push("It was deleted.".to_owned());
    }
    match join::out(b) {
        Some(o) if o.state == "joined" => v.push(format!("It joined {} already.", o.org)),
        Some(o) if run.is_none() => v.push(format!("It's joining {} now, from {}.", o.org, o.node)),
        _ => {}
    }
    if crate::projects::status(b) == "archived" {
        v.push("It's archived. To join it, restore it first.".to_owned());
    }
    v
}

/// The person's machines in their own mesh against the organization's list,
/// by key: a machine has one key in every mesh.
fn machines(inner: &NodeInner, own: &str, known: &Value, gone: &[String]) -> Vec<Machine> {
    let Some(mesh) = inner.mesh() else {
        return vec![];
    };
    let there: BTreeSet<&str> = known["machines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["fingerprint"].as_str())
        .collect();
    let Some(cfg) = mesh.configs().into_iter().find(|c| c.mesh == own) else {
        return vec![];
    };
    let mut out = vec![];
    for p in &cfg.peers {
        let name = p.cert.node.clone();
        if mesh.is_console(&name) || p.cert.kind() == "service" || gone.contains(&name) {
            continue;
        }
        if !there.contains(grove::fingerprint(&p.cert.ed_public).as_str()) {
            out.push(Machine {
                name,
                why: "not_in",
                blocks: true,
            });
        } else if !mesh.link_up(&name) {
            out.push(Machine {
                name,
                why: "off",
                blocks: false,
            });
        } else if !mesh.lists(&name, "join") {
            out.push(Machine {
                name,
                why: "old",
                blocks: true,
            });
        }
    }
    out
}

fn look_at(inner: &Arc<NodeInner>, b: &Board, org: &str) -> Result<Check> {
    let r = records(&inner.store, &b.id)?;
    let primary = inner.mesh().map(|m| m.mesh_name()).unwrap_or_default();
    let live = |set: &str, v: &Option<Value>| {
        v.as_ref()
            .and_then(|x| x.as_array())
            .into_iter()
            .flatten()
            .filter(|e| crate::goback::live(set, e))
            .count()
    };
    let files: Vec<_> = r.files.iter().filter(|f| !f.deleted).collect();
    let repos: BTreeMap<String, String> = inner
        .store
        .agents()?
        .into_iter()
        .map(|a| (a.name, a.repo.to_string_lossy().into_owned()))
        .collect();
    let node = inner.node_name();
    let agents = crate::topology::board_panes(inner, b)
        .into_iter()
        .map(|a| match (repos.get(&a), a.rsplit_once('@')) {
            (Some(r), _) => json!({ "agent": a, "node": node, "repo": r }),
            (None, Some((key, n))) => json!({ "agent": key, "node": n }),
            (None, None) => json!({ "agent": a }),
        })
        .collect();
    let mut uses: Vec<String> = r
        .rows
        .iter()
        .filter_map(|x| match x {
            Row::Use(u) if !u.removed => Some(u),
            _ => None,
        })
        .filter(|u| {
            crate::boards::project_mesh(inner, &u.library).unwrap_or_else(|| primary.clone()) != org
        })
        .map(|u| u.library_name.clone())
        .collect();
    uses.sort();
    uses.dedup();
    Ok(Check {
        id: b.id.clone(),
        name: b.name.clone(),
        library: library::is_library(b),
        blocked: blocked(b, None),
        agents,
        items: r.items.iter().filter(|w| !w.deleted).count(),
        files: files.len(),
        bytes: files.iter().map(|f| f.size).sum(),
        decisions: live("decisions", &b.decisions),
        memory: live("memory", &b.memory),
        versions: r
            .rows
            .iter()
            .filter(|x| matches!(x, Row::Version(v) if v.withdrawn.is_none()))
            .count(),
        uses,
        secrets: secrets(inner, b, &r),
        away: joining::lacking(inner, &b.id, &r).len(),
    })
}

/// Where there's something that looks like a secret, in what would be copied:
/// the Brief, the memory, the decisions, the work items, and the files.
fn secrets(inner: &NodeInner, b: &Board, r: &crate::goback::Records) -> Vec<Secret> {
    const SIZE: u64 = 2 * 1024 * 1024;
    const MANY: usize = 50;
    let mut out: Vec<Secret> = vec![];
    let see = |out: &mut Vec<Secret>, place: &str, text: &str| {
        out.extend(like_secrets(text).into_iter().map(|(line, what)| Secret {
            place: place.to_owned(),
            line,
            what,
        }));
    };
    for (place, v) in [("the Brief", &b.charter), ("the notes", &b.notes)] {
        if let Some(t) = v.as_ref().and_then(|c| c.as_str()) {
            see(&mut out, place, t);
        }
    }
    for (set, v) in [("memory", &b.memory), ("decisions", &b.decisions)] {
        for e in v.as_ref().and_then(|x| x.as_array()).into_iter().flatten() {
            if !crate::goback::live(set, e) {
                continue;
            }
            let place = match set {
                "memory" => format!(
                    "the memory \u{201c}{}\u{201d}",
                    crate::goback::entry_name(set, e)
                ),
                _ => "a decision".to_owned(),
            };
            see(&mut out, &place, e["text"].as_str().unwrap_or(""));
        }
    }
    for w in r.items.iter().filter(|w| !w.deleted) {
        see(&mut out, &w.id, &format!("{}\n{}", w.title, w.body));
    }
    let of_files = r
        .files
        .iter()
        .filter(|f| !f.deleted)
        .map(|f| (f.path.clone(), f.sha.clone(), f.size));
    let of_rows = r.rows.iter().filter(|x| !row_gone(x)).flat_map(|x| {
        x.files()
            .iter()
            .map(|f| (f.path.clone(), f.sha.clone(), f.size))
    });
    let mut seen = BTreeSet::new();
    for (path, sha, size) in of_files.chain(of_rows) {
        if out.len() >= MANY {
            break;
        }
        if !seen.insert((path.clone(), sha.clone())) {
            continue;
        }
        if crate::sidecopy::secret(&path) {
            out.push(Secret {
                place: path,
                line: 0,
                what: "a file that usually holds secrets",
            });
        } else if size <= SIZE {
            if let Ok(t) = crate::projfiles::read_blob(inner, &sha) {
                if !t.contains(&0) {
                    see(&mut out, &path, &String::from_utf8_lossy(&t));
                }
            }
        }
    }
    out.truncate(MANY);
    out
}

/// The lines of `text` that look like a secret, and what kind. It names the
/// line and never the secret.
fn like_secrets(text: &str) -> Vec<(usize, &'static str)> {
    use regex_lite::Regex;
    static R: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let all = R.get_or_init(|| {
        [
            (r"-----BEGIN [A-Z ]*PRIVATE KEY", "a private key"),
            (r"\b(gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,})", "a GitHub token"),
            (r"\bglpat-[A-Za-z0-9_-]{18,}", "a GitLab token"),
            (r"\b(AKIA|ASIA)[A-Z0-9]{16}\b", "an AWS access key"),
            (r"\bsk-[A-Za-z0-9_-]{24,}", "an API key"),
            (r"\bxox[abprs]-[A-Za-z0-9-]{10,}", "a Slack token"),
            (r"\bAIza[A-Za-z0-9_-]{35}", "a Google API key"),
            (r"(?i)\b(AccountKey|SharedAccessKey)=[A-Za-z0-9+/=]{20,}", "an Azure key"),
            (r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.", "a signed token"),
            (r"[a-z][a-z0-9+]*://[^/\s:@]+:[^/\s:@{}<>$*]{6,}@", "an address with a password"),
            (
                r#"(?i)\b(password|passwd|secret|api[_-]?key|access[_-]?token)["']?\s*[:=]\s*["'][^"'\s{}<>$]{8,}["']"#,
                "a password or key",
            ),
        ]
        .into_iter()
        .map(|(r, w)| (Regex::new(r).expect("a pattern"), w))
        .collect()
    });
    text.lines()
        .enumerate()
        .filter_map(|(n, l)| {
            let hit = all.iter().find(|(r, _)| r.is_match(l))?;
            Some((n + 1, hit.1))
        })
        .collect()
}

/// What could join, for the console: the organizations this machine is in,
/// the person's own mesh, its projects, and the run.
pub fn status(inner: &Arc<NodeInner>) -> Result<Value> {
    let own = own_mesh(inner);
    let list: Vec<Value> = own
        .iter()
        .flat_map(|(m, _)| candidates(inner, m))
        .map(|b| {
            json!({
                "id": b.id, "name": b.name, "library": library::is_library(&b),
                "joined": join::out(&b),
            })
        })
        .collect();
    Ok(json!({
        "orgs": orgs(inner).iter().map(|o| json!({ "mesh": o.mesh, "name": o.name })).collect::<Vec<_>>(),
        "from": own.as_ref().map(|(m, f)| json!({ "mesh": m, "fingerprint": f })),
        "node": inner.node_name(),
        "projects": list,
        "most": MOST,
        "run": load(inner),
        "joined": joined(inner),
    }))
}

/// Projects that joined, for the list and the undo.
fn joined(inner: &NodeInner) -> Vec<Value> {
    inner
        .store
        .boards(false)
        .unwrap_or_default()
        .iter()
        .filter_map(|b| {
            let o = join::out(b)?;
            Some(
                json!({ "id": b.id, "name": b.name, "library": library::is_library(b), "join": o }),
            )
        })
        .collect()
}

fn picked(inner: &NodeInner, own: &str, body: &Value) -> Result<Vec<Board>> {
    let ids: BTreeSet<&str> = body["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
        .collect();
    if ids.is_empty() {
        bail!("select a project first");
    }
    if ids.len() > MOST {
        bail!("select at most {MOST} projects at once");
    }
    let l: Vec<Board> = candidates(inner, own)
        .into_iter()
        .filter(|b| ids.contains(b.id.as_str()))
        .collect();
    if l.len() != ids.len() {
        bail!("a selected project isn't in your own mesh any more. Look again");
    }
    Ok(l)
}

fn names(v: &Value) -> Vec<String> {
    serde_json::from_value(v.clone()).unwrap_or_default()
}

/// The checks for a selection, before a person confirms: `{org, projects,
/// gone?}`.
pub async fn check(inner: &Arc<NodeInner>, body: &Value) -> Result<Value> {
    let o = org(inner, body["org"].as_str().unwrap_or(""))?;
    let (own, print) = own_mesh(inner).context("this machine is in no mesh of your own")?;
    let picked = picked(inner, &own, body)?;
    let known = ask(inner, &o, "machines", json!({})).await?;
    let i = inner.clone();
    let mesh = o.mesh.clone();
    let checks = tokio::task::spawn_blocking(move || {
        picked
            .iter()
            .map(|b| look_at(&i, b, &mesh))
            .collect::<Result<Vec<_>>>()
    })
    .await??;
    let backup = inner
        .data_dir
        .as_deref()
        .and_then(|d| crate::backup::Config::load(d).ok())
        .is_some_and(|c| c.ready());
    Ok(json!({
        "org": { "mesh": o.mesh, "name": o.name },
        "from": { "mesh": own, "fingerprint": print },
        "machines": machines(inner, &own, &known, &names(&body["gone"])),
        "projects": checks,
        "backup": backup,
    }))
}

/// Start a run: `{org, projects, gone?}`. The person confirmed what the
/// check said. Answers with the address where they approve it.
pub async fn start(inner: &Arc<NodeInner>, body: &Value) -> Result<Run> {
    if load(inner).is_some_and(|r| !r.over()) {
        bail!("projects are joining already. Wait for them, or stop that first");
    }
    let c = check(inner, body).await?;
    if let Some(m) = c["machines"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| m["blocks"] == true)
    {
        bail!(
            "{} isn't ready. Look at the check again",
            m["name"].as_str().unwrap_or("")
        );
    }
    let o = org(inner, body["org"].as_str().unwrap_or(""))?;
    let (own, print) = own_mesh(inner).context("this machine is in no mesh of your own")?;
    let picked = picked(inner, &own, body)?;
    if let Some(b) = picked.iter().find(|b| !blocked(b, None).is_empty()) {
        bail!(
            "\u{201c}{}\u{201d} can't join: {}",
            b.name,
            blocked(b, None).join(" ")
        );
    }
    // This run's file replaces the last one's, and its permit with it.
    if let Some(r) = load(inner) {
        end_permit(inner, &r).await;
    }
    let projects: Vec<Value> = picked
        .iter()
        .map(|b| json!({ "id": b.id, "name": b.name, "library": library::is_library(b) }))
        .collect();
    let p = ask(
        inner,
        &o,
        "permit",
        json!({ "from": print, "projects": projects }),
    )
    .await?;
    let s = |k: &str| p[k].as_str().unwrap_or("").to_owned();
    let run = Run {
        id: aspen_wire::identity::random_id(),
        org: o.mesh,
        org_name: o.name,
        from: own,
        state: "approval".into(),
        permit: s("permit"),
        approve_uri: s("approve_uri"),
        gone: names(&body["gone"]),
        at: now_epoch(),
        items: picked
            .iter()
            .map(|b| Item {
                source: b.id.clone(),
                name: b.name.clone(),
                library: library::is_library(b),
                state: "waiting".into(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    if run.permit.is_empty() {
        bail!("the organization's controller gave no permit");
    }
    {
        let _one = lock();
        if load(inner).is_some_and(|r| !r.over()) {
            bail!("projects are joining already. Wait for them, or stop that first");
        }
        write(inner, &run)?;
    }
    wake().notify_one();
    Ok(run)
}

/// What a person says while it runs: `{what: again|skip|stop|accept}`.
pub async fn act(inner: &Arc<NodeInner>, body: &Value) -> Result<Run> {
    let run = load(inner)
        .filter(|r| !r.over())
        .context("nothing is joining now")?;
    let failed = run.items.iter().position(|i| i.state == "failed");
    let r = match body["what"].as_str().unwrap_or("") {
        "accept" if run.state == "missing" => change(inner, &run.id, |r| {
            r.state = "running".into();
            r.told = false;
        })?,
        "again" if run.state == "missing" => change(inner, &run.id, |r| {
            r.told = false;
            r.state = "backup".into();
            r.backup.clear();
        })?,
        "again" if run.state == "stopped" => change(inner, &run.id, |r| {
            r.state = "running".into();
            if let Some(i) = failed.and_then(|n| r.items.get_mut(n)) {
                i.state = "joining".into();
                i.why.clear();
                i.since = 0.0;
            }
        })?,
        "skip" if run.state == "stopped" => {
            if let Some(i) = failed.map(|n| &run.items[n]) {
                give_up(inner, &run, i).await?;
            }
            change(inner, &run.id, |r| {
                r.state = "running".into();
                if let Some(i) = failed.and_then(|n| r.items.get_mut(n)) {
                    i.state = "skipped".into();
                }
            })?
        }
        "stop" => {
            // First, so the loop starts no other project.
            change(inner, &run.id, |r| r.state = "ended".into())?;
            let _step = one_step().lock().await;
            let now = load(inner).unwrap_or_else(|| run.clone());
            for i in now
                .items
                .iter()
                .filter(|i| i.state == "joining" || i.state == "failed")
            {
                if let Err(e) = give_up(inner, &now, i).await {
                    // Not ended: the project would stay held.
                    change(inner, &run.id, |r| {
                        r.state = "stopped".into();
                        for x in r.items.iter_mut().filter(|x| x.source == i.source) {
                            x.state = "failed".into();
                            x.why = format!("Aspen couldn't undo it: {e:#}");
                        }
                    })?;
                    return Err(e);
                }
            }
            change(inner, &run.id, |r| {
                for i in r.items.iter_mut() {
                    if matches!(i.state.as_str(), "waiting" | "joining" | "failed") {
                        i.state = "skipped".into();
                    }
                }
            })?
        }
        x => bail!("nothing to {x} now"),
    };
    wake().notify_one();
    r.context("the run is gone")
}

/// End the permit of a run that's over, so nothing more is made under it:
/// after an undo, joining again needs a new approval. What was made stays.
/// False: the controller can't be reached now.
async fn end_permit(inner: &Arc<NodeInner>, run: &Run) -> bool {
    if run.withdrawn || run.permit.is_empty() || now_epoch() - run.at > PERMIT {
        return true;
    }
    let Ok(o) = org(inner, &run.org) else {
        // This machine left the organization.
        return true;
    };
    match ask(inner, &o, "withdraw", json!({ "permit": run.permit })).await {
        Ok(_) => {}
        Err(e) if grove::refusal(&e).is_none_or(|r| r.status == 429 || r.status >= 500) => {
            tracing::debug!(error = %e, "the permit for the joins isn't withdrawn yet");
            return false;
        }
        // It was denied, or it expired: there's nothing to end.
        Err(e) => tracing::debug!(error = %e, "the permit for the joins had ended"),
    }
    let _ = change(inner, &run.id, |r| r.withdrawn = true);
    true
}

/// End the join of one that isn't finished: the original goes on as before.
async fn give_up(inner: &Arc<NodeInner>, run: &Run, i: &Item) -> Result<()> {
    let b = crate::boards::find(inner, &i.source).context("the project is gone")?;
    match join::out(&b) {
        Some(_) => undo(inner, &i.source).await,
        // Nothing was held yet, but the copy may have been made.
        None if !i.to.is_empty() => {
            let o = org(inner, &run.org)?;
            ask(inner, &o, "undo", json!({ "project": i.to })).await?;
            Ok(())
        }
        None => Ok(()),
    }
}

/// What was made in a copy since the join, which an undo leaves there.
pub fn since(inner: &Arc<NodeInner>, source: &str) -> Result<Value> {
    let b = crate::boards::find(inner, source).context("no such project here")?;
    let o = join::out(&b).context("it isn't in an organization")?;
    let r = records(&inner.store, &o.to)?;
    let after = |t: f64| t > o.at;
    let set = |v: Option<&Value>| {
        v.and_then(|x| x.as_array())
            .into_iter()
            .flatten()
            .filter(|e| after(e["edited"].as_f64().or(e["at"].as_f64()).unwrap_or(0.0)))
            .count()
    };
    let c = r.board.as_ref();
    Ok(json!({
        "items": r.items.iter().filter(|w| after(w.edited)).count(),
        "files": r.files.iter().filter(|f| after(f.at)).count(),
        "decisions": set(c.and_then(|b| b.decisions.as_ref())),
        "memory": set(c.and_then(|b| b.memory.as_ref())),
    }))
}

/// Ask the controller for the role lists now, and keep the newer ones.
async fn learn_lists(inner: &Arc<NodeInner>, o: &Org) -> Result<()> {
    let mesh = inner.mesh().context("this machine is in no mesh")?;
    let (api, org) = (o.ctl.api.clone(), o.mesh.clone());
    let l = tokio::task::spawn_blocking(move || grove::roles(&api, &mesh.identity, &org)).await??;
    grove::learn_issuers(inner, &o.mesh, &l.iter().collect::<Vec<_>>()).await;
    crate::federation::take_roles_in(inner, &o.mesh, &l);
    Ok(())
}

/// Undo a join: the copy is archived at the controller, and the original
/// goes on as it was. Late records stay in the original, where they are.
pub async fn undo(inner: &Arc<NodeInner>, source: &str) -> Result<()> {
    let b = crate::boards::find(inner, source).context("no such project here")?;
    let o = join::out(&b).context("it isn't in an organization")?;
    // First, because it can fail: then nothing changed, and it can be asked
    // again. The controller answers the same twice.
    if !o.to.is_empty() {
        let og = org(inner, &o.mesh)?;
        ask(inner, &og, "undo", json!({ "project": o.to })).await?;
        // The copy's list says now that it's archived. Without it, this
        // machine learns that a little later.
        if let Err(e) = learn_lists(inner, &og).await {
            tracing::debug!(project = source, error = %e, "the role lists come later");
        }
    }
    let was = o.status.clone();
    joining::say(
        inner,
        source,
        Out {
            state: "undone".into(),
            ..o
        },
    )?;
    if crate::projects::status(&b) == "archived" {
        crate::boards::put_back(inner, &json!({ "id": source, "status": was }))?;
    }
    let _ = inner.store.record_event(
        &format!("project:{source}"),
        "project_join_undone",
        json!({}),
    );
    let id = load(inner).map(|r| r.id).unwrap_or_default();
    change(inner, &id, |r| {
        for i in r.items.iter_mut().filter(|i| i.source == source) {
            i.state = "undone".into();
        }
    })?;
    joining::tend(inner).await;
    crate::federation::broadcast_roster(inner);
    Ok(())
}

// ----------------------------------------------------------------- the run

/// One step at a time, and none while a person stops the run.
fn one_step() -> &'static tokio::sync::Mutex<()> {
    static M: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    &M
}

/// How a step went.
enum Went {
    On,
    /// Look again soon. The words say what it waits for.
    Wait(String),
    /// The same, for as long as it takes: an agent in a turn.
    Agent(String),
}

pub fn spawn_loop(inner: Arc<NodeInner>) {
    tokio::spawn(async move {
        loop {
            let soon = turn(&inner).await;
            let wait = match soon {
                Some(d) => d,
                None => Duration::from_secs(3600),
            };
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = wake().notified() => {}
            }
        }
    });
}

/// One look at the run. None: nothing to do until someone says something.
async fn turn(inner: &Arc<NodeInner>) -> Option<Duration> {
    let soon = look(inner).await;
    // The person can have closed the page: say what it waits for, once, and
    // that it's done.
    if let Some(r) = load(inner).filter(|r| !r.told) {
        let joined = r.items.iter().filter(|i| i.state == "joined").count();
        let of = r.items.len();
        let say = match r.state.as_str() {
            "missing" => Some((
                format!("Joining {} waits for your answer", r.org_name),
                "The backup of your mesh doesn't hold everything. Go on without it, or stop."
                    .to_owned(),
            )),
            "done" => Some((
                format!("Your projects joined {}", r.org_name),
                format!("{joined} of {of} joined."),
            )),
            _ => None,
        };
        if let Some((title, body)) = say {
            let _ = change(inner, &r.id, |r| r.told = true);
            let link = Some("/join");
            crate::notify::raise(inner, "", "join_waits", &title, Some(&body), link);
        }
    }
    soon
}

async fn look(inner: &Arc<NodeInner>) -> Option<Duration> {
    let _one = one_step().lock().await;
    let run = load(inner)?;
    if run.over() {
        let ended = end_permit(inner, &run).await;
        return (!ended).then_some(Duration::from_secs(60));
    }
    let soon = Some(Duration::from_secs(3));
    match run.state.as_str() {
        "approval" => match approved(inner, &run).await {
            Ok(done) => done.then_some(Duration::ZERO).or(soon),
            Err(e) => {
                let _ = change(inner, &run.id, |r| {
                    r.state = "ended".into();
                    r.why = format!("{e:#}");
                });
                Some(Duration::ZERO)
            }
        },
        "backup" => match backed_up(inner, &run) {
            Ok(done) => done.then_some(Duration::ZERO).or(soon),
            Err(e) => {
                let _ = change(inner, &run.id, |r| {
                    r.state = "missing".into();
                    r.missing = vec![("The backup".into(), format!("{e:#}"))];
                });
                None
            }
        },
        "running" => {
            let Some(n) = run
                .items
                .iter()
                .position(|i| matches!(i.state.as_str(), "waiting" | "joining"))
            else {
                let _ = change(inner, &run.id, |r| r.state = "done".into());
                return Some(Duration::ZERO);
            };
            let item = run.items[n].clone();
            let went = step(inner, &run, &item).await;
            settle(inner, &run, n, went)
        }
        _ => None,
    }
}

fn settle(
    inner: &Arc<NodeInner>,
    run: &Run,
    n: usize,
    went: Result<(Went, Item)>,
) -> Option<Duration> {
    let now = now_epoch();
    let mut stop = false;
    let mut soon = Duration::from_secs(3);
    let _ = change(inner, &run.id, |r| {
        let i = &mut r.items[n];
        let fail = |i: &mut Item, why: String| {
            i.state = "failed".into();
            i.why = why;
        };
        match went {
            Ok((Went::On, next)) => {
                *i = next;
                i.why.clear();
                i.since = 0.0;
                i.state = if i.step == Step::Done {
                    "joined"
                } else {
                    "joining"
                }
                .into();
                soon = Duration::ZERO;
            }
            Ok((w @ (Went::Wait(_) | Went::Agent(_)), next)) => {
                let since = if i.since > 0.0 { i.since } else { now };
                *i = next;
                i.since = since;
                let (why, ends) = match w {
                    Went::Wait(s) => (s, true),
                    Went::Agent(s) => (s, false),
                    Went::On => unreachable!("matched above"),
                };
                if ends && now - since > PATIENCE {
                    fail(i, format!("It waited 10 minutes: {why}"));
                    stop = true;
                } else {
                    i.why = why;
                }
            }
            Err(e) => {
                fail(i, format!("{e:#}"));
                stop = true;
            }
        }
        if stop && r.state == "running" {
            r.state = "stopped".into();
        }
    });
    if stop {
        crate::notify::raise(
            inner,
            "",
            "join_stopped",
            &format!(
                "\u{201c}{}\u{201d} didn't join {}",
                run.items[n].name, run.org_name
            ),
            Some("The others wait. Try again, skip it, or stop."),
            Some("/join"),
        );
        return None;
    }
    Some(soon)
}

async fn approved(inner: &Arc<NodeInner>, run: &Run) -> Result<bool> {
    let o = org(inner, &run.org)?;
    let v = match ask(inner, &o, "state", json!({ "permit": run.permit })).await {
        Ok(v) => v,
        // The controller can't be reached now. The permit has its own end.
        Err(e) if grove::refusal(&e).is_none_or(|r| r.status == 429 || r.status >= 500) => {
            return Ok(false)
        }
        Err(e) => return Err(e),
    };
    match v["status"].as_str().unwrap_or("") {
        "pending" => Ok(false),
        "approved" => {
            change(inner, &run.id, |r| r.state = "backup".into())?;
            Ok(true)
        }
        "denied" => bail!("You denied it at {}.", run.org_name),
        "expired" => bail!("Nobody approved it in time. Start again."),
        x => bail!("The permit is {x}."),
    }
}

/// The backup before the first project. An error says what's in the way.
fn backed_up(inner: &Arc<NodeInner>, run: &Run) -> Result<bool> {
    if run.backup.is_empty() {
        let v = crate::backup_run::start(inner, Some(format!("before joining {}", run.org_name)))?;
        // One that was running can have started before the last change.
        if v["already"] == true {
            return Ok(false);
        }
        let name = v["run"].as_str().unwrap_or("").to_owned();
        change(inner, &run.id, |r| r.backup = name)?;
        return Ok(false);
    }
    let Some(last) = crate::backup_run::last(inner).filter(|l| l.run == run.backup) else {
        if crate::backup_run::running(inner) {
            return Ok(false);
        }
        bail!("The backup stopped before it was done.");
    };
    if let Some(e) = last.error {
        bail!("{e}");
    }
    let whole = last.missing.is_empty();
    change(inner, &run.id, |r| {
        r.state = if whole { "running" } else { "missing" }.into();
        r.missing = last.missing;
    })?;
    Ok(whole)
}

/// Who on the project is in a turn, on any machine.
fn in_a_turn(inner: &Arc<NodeInner>, b: &Board) -> Vec<String> {
    let far: BTreeMap<String, bool> = inner
        .mesh()
        .map(|m| m.remote_snapshot())
        .unwrap_or_default()
        .into_iter()
        .flat_map(|(n, l)| {
            l.into_iter().map(move |a| {
                let busy = a.live && a.turn_state.as_deref() == Some("busy");
                (format!("{}@{n}", a.name), busy)
            })
        })
        .collect();
    crate::topology::board_panes(inner, b)
        .into_iter()
        .filter(|a| {
            inner
                .live(a)
                .is_some_and(|s| matches!(s.turn_state(), crate::node::TurnState::Busy))
                || far.get(a) == Some(&true)
        })
        .collect()
}

fn to_of(inner: &NodeInner, run: &Run, i: &Item) -> Result<To> {
    let me = crate::holders::me(inner, &run.org)
        .person
        .context("this machine has no person there")?;
    let name = inner
        .mesh()
        .and_then(|m| m.cert_for(&run.org))
        .and_then(|c| c.body())
        .and_then(|b| b.person)
        .map(|p| p.name)
        .unwrap_or_default();
    Ok(To {
        was: i.source.clone(),
        id: i.to.clone(),
        mesh: run.org.clone(),
        name: i.to_name.clone(),
        person: me,
        person_name: name,
        was_person: joining::ids_in(inner, &run.from),
        libraries: joining::libraries(inner, &run.org),
    })
}

async fn step(inner: &Arc<NodeInner>, run: &Run, i: &Item) -> Result<(Went, Item)> {
    let mut i = i.clone();
    let b = crate::boards::find(inner, &i.source)
        .filter(|b| !b.deleted)
        .context("The project isn't here any more.")?;
    let o = org(inner, &run.org)?;
    let held = join::out(&b);
    if i.step != Step::Hold && i.step != Step::Done && held.is_none() {
        bail!("Another machine ended this join.");
    }
    macro_rules! wait {
        ($($t:tt)*) => { return Ok((Went::Wait(format!($($t)*)), i)) };
    }
    match i.step {
        Step::Hold => {
            let why = blocked(&b, Some(&run.id));
            if !why.is_empty() {
                bail!("{}", why.join(" "));
            }
            let known = ask(inner, &o, "machines", json!({})).await?;
            if let Some(m) = machines(inner, &run.from, &known, &run.gone)
                .into_iter()
                .find(|m| m.blocks)
            {
                bail!("{}", machine_words(&m, &run.org_name));
            }
            let busy = in_a_turn(inner, &b);
            if !busy.is_empty() {
                let l: Vec<String> = busy.iter().map(|a| format!("@{a}")).collect();
                return Ok((Went::Agent(format!("{} to finish a turn", l.join(", "))), i));
            }
            // What the copy needs has to be on this machine.
            let r = records(&inner.store, &b.id)?;
            let away = joining::lacking(inner, &b.id, &r);
            if !away.is_empty() {
                let n = away.len();
                for (p, sha, node) in away.into_iter().take(50) {
                    let _ = crate::projfiles::fetch_blob(inner, &p, &sha, Some(&node)).await;
                }
                wait!("{n} files to come from your other machines");
            }
            joining::say(
                inner,
                &b.id,
                Out {
                    state: "joining".into(),
                    mesh: o.mesh.clone(),
                    org: o.name.clone(),
                    person: crate::holders::me(inner, &o.mesh)
                        .person
                        .unwrap_or_default(),
                    node: inner.node_name(),
                    at: now_epoch(),
                    status: b.status.clone().unwrap_or_else(|| json!("active")),
                    gone: run.gone.clone(),
                    ..Default::default()
                },
            )?;
            i.step = Step::Make;
        }
        Step::Make => {
            let v = match ask(
                inner,
                &o,
                "project",
                json!({ "permit": run.permit, "source": i.source }),
            )
            .await
            {
                Ok(v) => v,
                Err(e) if grove::refusal(&e).is_none_or(|r| r.status >= 500) => {
                    wait!("{} to answer", o.name)
                }
                Err(e) => return Err(e),
            };
            let p = &v["project"];
            i.to = p["id"]
                .as_str()
                .context("the controller named no project")?
                .to_owned();
            i.to_name = p["name"].as_str().unwrap_or(&i.name).to_owned();
            let held = held.context("Another machine ended this join.")?;
            joining::say(
                inner,
                &b.id,
                Out {
                    to: i.to.clone(),
                    ..held
                },
            )?;
            i.step = Step::Known;
        }
        Step::Known => {
            let known = |inner: &Arc<NodeInner>| {
                inner
                    .mesh()
                    .and_then(|m| m.role_list(&i.to))
                    .filter(|l| l.org == o.mesh)
            };
            if known(inner).is_none() {
                if let Err(e) = learn_lists(inner, &o).await {
                    wait!("the project's role list ({e:#})");
                }
            }
            let Some(list) = known(inner) else {
                wait!("the project's role list")
            };
            if crate::boards::find(inner, &i.to).is_none_or(|b| b.deleted) {
                crate::holders::adopt_listed(inner);
                wait!("the project's record")
            }
            for h in &list.service {
                match has_there(inner, &h.name, &i.to, None).await {
                    Ok(v) if v["holds"] == true => {}
                    Ok(_) => wait!("{} to learn of the project", h.name),
                    Err(e) => wait!("{} ({e:#})", h.name),
                }
            }
            i.step = Step::Copy;
        }
        Step::Copy => {
            let to = to_of(inner, run, &i)?;
            let inner2 = inner.clone();
            let source = b.id.clone();
            let left = tokio::task::spawn_blocking(move || copy(&inner2, &source, &to)).await??;
            if !left.is_empty() {
                let n = left.len();
                for (p, sha, node) in left.into_iter().take(50) {
                    let _ = crate::projfiles::fetch_blob(inner, &p, &sha, Some(&node)).await;
                }
                wait!("{n} files to come from your other machines");
            }
            i.step = if i.library { Step::List } else { Step::Home };
        }
        Step::List => match crate::catalog::ask_all(inner, &i.to)? {
            (0, _) => i.step = Step::Home,
            (n, _) => wait!("{} to list {n} of its versions in the catalog", o.name),
        },
        Step::Home => {
            let homes: Vec<String> = inner
                .mesh()
                .and_then(|m| m.role_list(&i.to))
                .map(|l| l.service.iter().map(|s| s.name.clone()).collect())
                .unwrap_or_default();
            for h in homes {
                let v = match has_there(inner, &h, &i.to, Some(inner)).await {
                    Ok(v) => v,
                    Err(e) => wait!("{h} ({e:#})"),
                };
                if v["same"] != true {
                    crate::federation::broadcast_roster(inner);
                    wait!("{h} to hold the copy");
                }
                let lacks = v["lacks"].as_u64().unwrap_or(0);
                if lacks > 0 {
                    wait!("{h} to fetch {lacks} files");
                }
            }
            i.step = Step::Record;
        }
        Step::Record => {
            let held = held.context("Another machine ended this join.")?;
            if held.state != "joined" {
                let at = inner.store.hlc_now();
                joining::say(
                    inner,
                    &b.id,
                    Out {
                        state: "joined".into(),
                        at,
                        ..held
                    },
                )?;
            }
            crate::boards::put_back(inner, &json!({ "id": b.id, "status": "archived" }))?;
            for (id, kind) in [(&b.id, "project_joined_org"), (&i.to, "project_came")] {
                let _ = inner.store.record_event(
                    &format!("project:{id}"),
                    kind,
                    json!({ "org": o.name, "from": run.from, "to": i.to }),
                );
            }
            if i.library {
                joining::relink(inner, &run.org, &b.id, &i.to)?;
            }
            joining::tend(inner).await;
            crate::federation::broadcast_roster(inner);
            i.at = now_epoch();
            i.step = Step::Done;
        }
        Step::Done => {}
    }
    Ok((Went::On, i))
}

fn machine_words(m: &Machine, org: &str) -> String {
    match m.why {
        "not_in" => format!("{} isn't signed in to {org}.", m.name),
        "old" => format!(
            "{} runs an Aspen that doesn't know joins. Update it.",
            m.name
        ),
        _ => format!("{} is off.", m.name),
    }
}

/// Copy the records, and then keep what was copied. Until that's kept, this
/// starts over: nobody works in the copy yet. Returns the contents that this
/// machine still lacks.
fn copy(inner: &Arc<NodeInner>, source: &str, to: &To) -> Result<Vec<(String, String, String)>> {
    let r = records(&inner.store, source)?;
    let left = joining::lacking(inner, source, &r);
    if !left.is_empty() {
        return Ok(left);
    }
    let c = join::copy(&r, to)?;
    joining::write(inner, &c)?;
    let base = serde_json::to_vec(&Baseline::of(&r, to)?)?;
    crate::projfiles::keep(inner, source, join::KEPT, &base)?;
    Ok(vec![])
}

// ---------------------------------------------------------------- the home

/// Ask machine `node` what it holds of project `id`. With `mine`, whether
/// that's the same as here.
async fn has_there(
    inner: &Arc<NodeInner>,
    node: &str,
    id: &str,
    mine: Option<&Arc<NodeInner>>,
) -> Result<Value> {
    let mesh = inner.mesh().context("this machine is in no mesh")?;
    if !mesh.link_up(node) {
        bail!("it isn't connected");
    }
    if !mesh.lists(node, "join") {
        bail!("its Aspen doesn't know joins; an administrator has to update it");
    }
    let mut body = json!({ "project": id });
    if let Some(i) = mine {
        let (i, p) = (i.clone(), id.to_owned());
        let (d, shas) = tokio::task::spawn_blocking(move || -> Result<_> {
            Ok((
                i.store.project_digests().remove(&p).unwrap_or_default(),
                joining::shas(&records(&i.store, &p)?),
            ))
        })
        .await??;
        body["digest"] = json!(d);
        body["shas"] = json!(shas);
    }
    mesh.api_call(node, "join_has", "", body, HOME_TIMEOUT)
        .await
}

/// Make sure that this machine has all of the organization's project `id`:
/// its homes hold the same. A project with no home is compared with `from`,
/// the machine that made it. The error says why that isn't known.
pub(crate) async fn current(inner: &Arc<NodeInner>, id: &str, from: &str) -> Result<()> {
    let mut with: Vec<String> = inner
        .mesh()
        .and_then(|m| m.role_list(id))
        .map(|l| l.service.iter().map(|s| s.name.clone()).collect())
        .unwrap_or_default();
    if with.is_empty() {
        if from == inner.node_name() {
            return Ok(());
        }
        with.push(from.to_owned());
    }
    for h in with {
        let v = has_there(inner, &h, id, Some(inner))
            .await
            .with_context(|| h.clone())?;
        if v["same"] != true {
            bail!("{h} holds something else");
        }
    }
    Ok(())
}

/// What this node holds of a project, for a machine that holds it too:
/// `{project, digest?, shas?}`.
pub fn has(inner: &Arc<NodeInner>, body: &Value) -> Result<Value> {
    let id = body["project"].as_str().context("missing project")?;
    let holds = crate::boards::find(inner, id).is_some_and(|b| !b.deleted)
        && crate::holders::i_hold(inner, id)
        && crate::caller::current()
            .is_none_or(|c| crate::holders::peer_holds(inner, &c.peer_name(), id));
    if !holds {
        return Ok(json!({ "holds": false }));
    }
    let mut out = json!({ "holds": true });
    if let Ok(d) = serde_json::from_value::<ProjectDigest>(body["digest"].clone()) {
        let mine = inner.store.project_digests().remove(id).unwrap_or_default();
        out["same"] = json!(mine == d);
        let lacks = names(&body["shas"])
            .iter()
            .filter(|s| !crate::projfiles::project_has_blob(inner, id, s))
            .count();
        out["lacks"] = json!(lacks);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_looks_like_a_secret_is_named_by_line() {
        let key = format!("AK{}IOSFODNN7EXAMPLE", "IA");
        let text = format!(
            "Use the proxy.\naws_id = {key}\npassword: ask Ana\napi_key = \"{{{{KEY}}}}\"\n\
             db: postgres://app:hunter2hunter2@db/app\npassword = \"correct horse\"\n\
             secret = 'k3k3k3k3k3k3'\n-----BEGIN {} KEY-----\n",
            "RSA PRIVATE"
        );
        assert_eq!(
            like_secrets(&text),
            [
                (2, "an AWS access key"),
                (5, "an address with a password"),
                (7, "a password or key"),
                (8, "a private key"),
            ]
        );
        assert!(like_secrets("https://example.com/a:b@c and w-1a2b, sk-learn").is_empty());
    }
}
