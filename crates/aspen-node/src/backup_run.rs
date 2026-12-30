//! A node's own backups (docs/BACKUP.md): one every night, one when someone
//! asks, and how they went. Making one is `backup`.
//!
//! Each node saves its own part. The nodes of one person are asked together
//! by whichever of them the person talks to (`everywhere`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use aspen_wire::recovery::RecoveryPublic;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Digest as _;

use crate::backup::{self, Config, From, Report};
use crate::backup_store;
use crate::node::NodeInner;
use crate::place::{Cloud, Place};
use crate::store::{now_epoch, BusStore};

/// The hour, in the machine's own time, a night's backup is due.
const HOUR: i8 = 3;

/// The backup this node is making, and one that's open.
#[derive(Default)]
pub struct Live {
    running: Mutex<Option<Running>>,
    pub desk: crate::backup_open::Desk,
    /// What's in a place that isn't a folder, for a while: asking takes
    /// several requests each time.
    seen: Mutex<Option<(Instant, Seen)>>,
}

/// What this node's backups are, where they go.
#[derive(Debug, Clone, Default)]
struct Seen {
    there: bool,
    /// Why it can't be read.
    error: Option<String>,
    history: Vec<Value>,
    size: Option<u64>,
    others: Vec<Value>,
}

fn look(inner: &Arc<NodeInner>, cfg: &Config, part: &str) -> Seen {
    let made = cfg.place(Some(inner)).and_then(|root| {
        if let Place::Folder(d) = &root {
            if !d.is_dir() {
                return Ok(Seen::default());
            }
        }
        let mine = root.join(part);
        let notes = backup_store::notes(&mine)?;
        let history = notes.iter().rev().map(|(id, n)| {
            let at = backup::made_at(id).map(|t| t.as_second());
            let mut v = json!({ "id": id, "at": at });
            if let Some(n) = n {
                v["files"] = json!(n.files);
                v["bytes"] = json!(n.bytes);
                v["written"] = json!(n.written);
                v["missing"] = json!(n.missing);
                v["why"] = json!(n.why);
            }
            v
        });
        Ok(Seen {
            there: true,
            error: None,
            history: history.collect(),
            size: Some(backup_store::size(&mine)?),
            others: crate::backup_open::others(&root, part),
        })
    });
    made.unwrap_or_else(|e| Seen {
        error: Some(format!("{e:#}")),
        ..Default::default()
    })
}

#[derive(Clone)]
struct Running {
    run: String,
    since: f64,
    done: Arc<AtomicU64>,
}

/// Work that's only on this machine, as the last backup found it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Work {
    pub path: String,
    pub uncommitted: u32,
    pub unpushed: u32,
    /// It's in the backup.
    pub included: bool,
}

/// How the last backup went.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Last {
    /// What the caller who started it was told.
    pub run: String,
    pub at: f64,
    pub took: f64,
    /// `None` when it didn't work.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub files: usize,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub written: u64,
    #[serde(default)]
    pub same_disk: bool,
    /// What it doesn't have, and why.
    #[serde(default)]
    pub missing: Vec<(String, String)>,
    /// Projects an organization has, which its own project home backs up.
    #[serde(default)]
    pub theirs: Vec<(String, String)>,
    #[serde(default)]
    pub work: Vec<Work>,
}

/// `backup-state.json` in the data folder.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    last: Option<Last>,
    /// When one last worked, to this folder and for this key.
    #[serde(default)]
    good: Option<f64>,
    #[serde(default)]
    tried: f64,
    /// The owner heard that they don't work.
    #[serde(default)]
    told: bool,
    /// What was last brought back from a backup.
    #[serde(default)]
    restored: Option<crate::backup_open::Restored>,
}

/// Write down how a restore went.
pub(crate) fn restored(inner: &NodeInner, r: crate::backup_open::Restored) -> Result<()> {
    let dir = data_dir(inner)?;
    let mut s = State::load(dir);
    s.restored = Some(r);
    s.save(dir)
}

impl State {
    fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("backup-state.json")
    }
    /// One that can't be read is no reason to stop backing up.
    fn load(data_dir: &Path) -> Self {
        std::fs::read(Self::path(data_dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    fn save(&self, data_dir: &Path) -> Result<()> {
        aspen_core::wholefile::write_private(
            &Self::path(data_dir),
            serde_json::to_vec_pretty(self)?,
        )?;
        Ok(())
    }
}

/// The node's name and key, and the meshes it has the root key of. A node
/// that never joined a mesh goes by its machine and folder.
pub fn who(data_dir: &Path) -> Result<(String, Vec<u8>, Vec<String>)> {
    let files = crate::mesh::MeshFiles::new(data_dir);
    let roots = files.load_root()?.map(|r| r.mesh).into_iter().collect();
    Ok(match files.load_identity()? {
        Some(id) => (id.node, id.ed_public, roots),
        None => {
            let name = crate::federation::hostname().unwrap_or_else(|| "node".into());
            let real = dunce::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_owned());
            let key = sha2::Sha256::digest(format!("{name}\n{}", real.display()));
            (name, key.to_vec(), roots)
        }
    })
}

/// Make a backup and write down how it went. Both the node and the command
/// line use this.
pub fn run(
    data_dir: &Path,
    store: &BusStore,
    inner: Option<&Arc<NodeInner>>,
    run: &str,
    why: Option<&str>,
    done: Option<Arc<AtomicU64>>,
) -> Result<Report> {
    let (node, node_key, roots) = who(data_dir)?;
    let Some(_lock) = backup::lock(data_dir)? else {
        bail!("{node} is making a backup already");
    };
    let at = now_epoch();
    let made = Config::load(data_dir).and_then(|cfg| {
        backup::save(
            &From {
                data_dir,
                store,
                node: &node,
                node_key: &node_key,
                roots,
                done,
                why,
                inner,
            },
            &cfg,
        )
    });
    let mut state = State::load(data_dir);
    state.tried = now_epoch();
    let mut last = Last {
        run: run.to_owned(),
        at,
        took: state.tried - at,
        ..Default::default()
    };
    match &made {
        Ok(r) => {
            state.good = Some(at);
            state.told = false;
            last = Last {
                id: Some(r.saved.id.clone()),
                folder: Some(r.folder.clone()),
                files: r.saved.files,
                bytes: r.saved.bytes,
                written: r.saved.written,
                same_disk: r.same_disk,
                missing: r.about.missing.clone(),
                theirs: r.about.theirs.clone(),
                work: r
                    .about
                    .repos
                    .iter()
                    .filter(|x| x.uncommitted > 0 || x.unpushed > 0)
                    .map(|x| Work {
                        path: x.path.clone(),
                        uncommitted: x.uncommitted,
                        unpushed: x.unpushed,
                        included: x.work.is_some(),
                    })
                    .collect(),
                ..last
            };
        }
        Err(e) => last.error = Some(format!("{e:#}")),
    }
    state.last = Some(last);
    state.save(data_dir)?;
    made
}

fn data_dir(inner: &NodeInner) -> Result<&Path> {
    inner
        .data_dir
        .as_deref()
        .ok_or_else(|| anyhow!("node has no data dir"))
}

/// Start a backup and answer at once. `run` names it: it's done when `last`
/// has the same one.
pub fn start(inner: &Arc<NodeInner>, why: Option<String>) -> Result<Value> {
    let dir = data_dir(inner)?.to_owned();
    if !Config::load(&dir)?.ready() {
        bail!("pick a backup folder and make a recovery key first");
    }
    let mut live = inner.backup.running.lock().unwrap();
    if let Some(r) = &*live {
        return Ok(json!({ "run": r.run, "already": true }));
    }
    let r = Running {
        run: aspen_wire::identity::random_id(),
        since: now_epoch(),
        done: Default::default(),
    };
    *live = Some(r.clone());
    drop(live);
    let name = r.run.clone();
    let inner = inner.clone();
    let rt = tokio::runtime::Handle::current();
    // A thread of its own: the node doesn't wait for it when it stops.
    std::thread::Builder::new()
        .name("backup".into())
        .spawn(move || {
            let _rt = rt.enter();
            let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run(
                    &dir,
                    &inner.store,
                    Some(&inner),
                    &r.run,
                    why.as_deref(),
                    Some(r.done),
                )
            }));
            match made {
                Ok(Ok(rep)) => tracing::info!(
                    id = rep.saved.id,
                    written = rep.saved.written,
                    "backup made"
                ),
                Ok(Err(e)) => tracing::warn!("backup: {e:#}"),
                Err(_) => tracing::error!("the backup stopped"),
            }
            *inner.backup.seen.lock().unwrap() = None;
            *inner.backup.running.lock().unwrap() = None;
        })?;
    Ok(json!({ "run": name }))
}

/// How the last backup went.
pub(crate) fn last(inner: &NodeInner) -> Option<Last> {
    State::load(data_dir(inner).ok()?).last
}

pub(crate) fn running(inner: &NodeInner) -> bool {
    inner.backup.running.lock().unwrap().is_some()
}

/// What this node's backups are like now. It reads the backup folder, which
/// may be slow: not on an async thread.
pub fn status(inner: &Arc<NodeInner>) -> Result<Value> {
    let dir = data_dir(inner)?;
    let cfg = Config::load(dir)?;
    let state = State::load(dir);
    let (node, node_key, roots) = who(dir)?;
    let running = inner.backup.running.lock().unwrap().clone();
    let part = backup::part(&node, &node_key);
    let far = cfg.dir.as_deref().is_some_and(crate::place::is_far);
    let seen = if cfg.dir.is_none() {
        None
    } else if far {
        let had = inner.backup.seen.lock().unwrap().clone();
        let had = had.filter(|(at, _)| at.elapsed() < Duration::from_secs(300));
        Some(had.map(|h| h.1).unwrap_or_else(|| {
            let s = look(inner, &cfg, &part);
            *inner.backup.seen.lock().unwrap() = Some((Instant::now(), s.clone()));
            s
        }))
    } else {
        Some(look(inner, &cfg, &part))
    };
    let cloud = cfg
        .cloud
        .as_ref()
        .filter(|_| far)
        .map(|c| json!({ "endpoint": c.endpoint, "region": c.region, "id": c.id }));
    Ok(json!({
        "node": node,
        // An administrator sets this one up, and can't look at its folders.
        "home": crate::holders::is_home(inner),
        "dir": cfg.dir,
        "cloud": cloud,
        "there": seen.as_ref().map(|s| s.there),
        "place_error": seen.as_ref().and_then(|s| s.error.clone()),
        "same_disk": cfg.dir.as_deref().map(|d| !far && backup::same_disk(dir, d)),
        "key": RecoveryPublic::from_bytes(&cfg.key).ok().map(|k| k.id()),
        // Not a secret: another of the owner's nodes may be given it.
        "public": base64::engine::general_purpose::STANDARD.encode(&cfg.key),
        "key_at": cfg.key_at,
        "nightly": cfg.nightly != Some(false),
        "days": cfg.days,
        "weeks": cfg.weeks,
        "work": cfg.work,
        "roots": roots,
        "good": state.good,
        "last": state.last,
        "running": running.map(|r| json!({
            "run": r.run,
            "since": r.since,
            "bytes": r.done.load(Ordering::Relaxed),
        })),
        "history": seen.as_ref().map(|s| s.history.clone()).unwrap_or_default(),
        "size": seen.as_ref().and_then(|s| s.size),
        "others": seen.map(|s| s.others).unwrap_or_default(),
        "restoring": crate::backup_open::doing(inner),
        "restored": state.restored,
    }))
}

/// Change only what the body has: `dir`, `key` (the public half, base64),
/// `nightly`, `days`, `weeks`, `work` (the whole list).
pub fn change(inner: &Arc<NodeInner>, body: &Value) -> Result<()> {
    let dir = data_dir(inner)?;
    let had = Config::load(dir)?;
    let mut cfg = had.clone();
    for (k, v) in body.as_object().context("not an object")? {
        match k.as_str() {
            "dir" => {
                cfg.dir = match v.as_str().map(str::trim) {
                    None | Some("") => None,
                    Some(d) => {
                        let d = PathBuf::from(d);
                        if crate::place::is_far(&d) {
                            Some(d)
                        } else if !d.is_absolute() {
                            bail!("give the folder's full path");
                        } else {
                            backup::usable(dir, &d)?;
                            Some(d)
                        }
                    }
                }
            }
            "cloud" => {
                let mut c: Option<Cloud> =
                    serde_json::from_value(v.clone()).context("that isn't a storage's keys")?;
                // The secret never leaves this node, so a console that
                // changes something else can't send it along.
                if let (Some(c), Some(h)) = (&mut c, &had.cloud) {
                    if c.secret.is_empty() && c.id == h.id && c.endpoint == h.endpoint {
                        c.secret = h.secret.clone();
                    }
                }
                cfg.cloud = c;
            }
            "key" => {
                let b = base64::engine::general_purpose::STANDARD
                    .decode(v.as_str().context("the key isn't text")?)
                    .context("the key isn't base64")?;
                RecoveryPublic::from_bytes(&b)?;
                cfg.key = b;
            }
            "nightly" => cfg.nightly = Some(v.as_bool().context("nightly is on or off")?),
            "days" | "weeks" => {
                let n = v
                    .as_u64()
                    .filter(|n| (1..=520).contains(n))
                    .context("keep at least 1 and at most 520")? as u32;
                if k == "days" {
                    cfg.days = n;
                } else {
                    cfg.weeks = n;
                }
            }
            "work" => {
                cfg.work =
                    serde_json::from_value(v.clone()).context("work is a list of folders")?;
                let known = inner.store.repos()?;
                for w in &cfg.work {
                    if !known.iter().any(|r| r.path.to_string_lossy() == *w) {
                        bail!("{w} isn't one of this machine's repositories");
                    }
                }
            }
            other => bail!("no backup setting is called {other}"),
        }
    }
    let far = cfg.dir.as_deref().is_some_and(crate::place::is_far);
    if !far {
        cfg.cloud = None;
    } else if (&cfg.dir, &cfg.cloud) != (&had.dir, &had.cloud) {
        let (node, node_key, _) = who(dir)?;
        let part = backup::part(&node, &node_key);
        cfg.place(Some(inner))?.join(&part).try_out()?;
    }
    *inner.backup.seen.lock().unwrap() = None;
    apply(dir, &had, cfg)
}

/// Save a changed config. Backups elsewhere, or for another key, don't count
/// for tonight's.
pub fn apply(data_dir: &Path, had: &Config, mut cfg: Config) -> Result<()> {
    if cfg.key != had.key {
        cfg.key_at = Some(now_epoch());
    }
    if cfg.key != had.key || cfg.dir != had.dir {
        let mut s = State::load(data_dir);
        (s.good, s.tried, s.told) = (None, 0.0, false);
        s.save(data_dir)?;
    }
    cfg.save(data_dir)
}

/// The repositories with work that's only here, and whether it's included.
/// It asks git about each: not on an async thread.
pub fn work(inner: &NodeInner) -> Result<Value> {
    let cfg = Config::load(data_dir(inner)?)?;
    let mut out = Vec::new();
    for r in inner.store.repos()? {
        let s = backup::repo_state(&r.path);
        if s.git {
            out.push(Work {
                included: cfg.work.contains(&s.path),
                path: s.path,
                uncommitted: s.uncommitted,
                unpushed: s.unpushed,
            });
        }
    }
    Ok(json!({ "repos": out }))
}

/// One of the calls, by its op's name.
pub async fn serve(inner: &Arc<NodeInner>, op: &str, body: &Value) -> Result<Value> {
    let i = inner.clone();
    match op {
        "node_backup" => tokio::task::spawn_blocking(move || status(&i)).await?,
        "node_backup_work" => tokio::task::spawn_blocking(move || work(&i)).await?,
        "node_backup_set" => {
            let body = body.clone();
            tokio::task::spawn_blocking(move || change(&i, &body)).await??;
            Ok(json!({ "ok": true }))
        }
        "node_backup_open" | "node_backup_plan" | "node_backup_restore" => {
            let (op, body) = (op.to_owned(), body.clone());
            let caller = crate::caller::current().unwrap_or_else(|| crate::caller::local(&i));
            tokio::task::spawn_blocking(move || {
                crate::caller::scope_sync(caller, || match op.as_str() {
                    "node_backup_open" => crate::backup_open::open(&i, &body),
                    "node_backup_plan" => crate::backup_open::plan(&i, &body),
                    _ => crate::backup_open::start(&i, &body),
                })
            })
            .await?
        }
        "node_backup_keep" => {
            let body = body.clone();
            let caller = crate::caller::current().context("only another machine asks this")?;
            tokio::task::spawn_blocking(move || {
                crate::caller::scope_sync(caller, || crate::place::keep_for(&i, &body))
            })
            .await?
        }
        "node_backup_close" => {
            crate::backup_open::close(inner);
            Ok(json!({ "ok": true }))
        }
        "node_backup_now" => start(inner, body["why"].as_str().map(str::to_owned)),
        _ => bail!("unknown remote op {op:?}"),
    }
}

/// What a peer last said, for when it's off: `backup-peers.json`.
type Peers = BTreeMap<String, Value>;

fn peers_path(dir: &Path) -> PathBuf {
    dir.join("backup-peers.json")
}

/// Ask every node of the mesh at once: `node_backup`, or `node_backup_now`.
/// A node that's off is there with what it last said, and one that's another
/// person's says so. A project home answers for itself: the other machines
/// aren't its organization's to back up.
pub async fn everywhere(inner: &Arc<NodeInner>, op: &'static str, body: Value) -> Result<Value> {
    let here = inner.node_name();
    let mut asks = tokio::task::JoinSet::new();
    let mut nodes: BTreeMap<String, Value> = BTreeMap::new();
    let home = crate::holders::is_home(inner);
    if let Some(mesh) = inner.mesh().filter(|_| !home) {
        for p in mesh.peers() {
            let name = p.cert.node.clone();
            if mesh.is_console(&name) {
                continue;
            }
            if !mesh.link_up(&name) {
                nodes.insert(name, json!({ "up": false }));
                continue;
            }
            let (mesh, body) = (mesh.clone(), body.clone());
            asks.spawn(async move {
                let r = mesh
                    .api_call(&name, op, "", body, Duration::from_secs(20))
                    .await;
                (name, r)
            });
        }
    }
    let mine = serve(inner, op, &body).await;
    let said = |r: Result<Value>| match r {
        Ok(v) => json!({ "up": true, "said": v }),
        Err(e) => json!({ "up": true, "error": format!("{e:#}") }),
    };
    while let Some(r) = asks.join_next().await {
        let (name, r) = r?;
        nodes.insert(name, said(r));
    }
    if op == "node_backup" {
        if let Ok(dir) = data_dir(inner) {
            remember(dir, &mut nodes);
        }
    }
    if let Some(mesh) = inner.mesh() {
        for p in mesh.peers() {
            if let Some(v) = nodes.get_mut(&p.cert.node) {
                v["whose"] = json!(mesh.whose(&p.cert));
            }
        }
    }
    let mut list = vec![with(&here, true, said(mine))];
    list.extend(nodes.iter().map(|(n, v)| with(n, false, v.clone())));
    Ok(json!({ "node": here, "nodes": list }))
}

fn with(node: &str, here: bool, mut v: Value) -> Value {
    v["node"] = json!(node);
    v["self"] = json!(here);
    v
}

fn remember(dir: &Path, nodes: &mut BTreeMap<String, Value>) {
    let path = peers_path(dir);
    let mut had: Peers = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let before = had.clone();
    had.retain(|n, _| nodes.contains_key(n));
    for (name, v) in nodes.iter_mut() {
        if let Some(s) = v.get("said") {
            had.insert(
                name.clone(),
                json!({ "good": s["good"], "dir": s["dir"], "key": s["key"] }),
            );
        } else if let Some(k) = had.get(name) {
            v["known"] = k.clone();
        }
    }
    if had != before {
        let _ = aspen_core::wholefile::write_private(&path, json!(had).to_string());
    }
}

/// Whether a night's backup is due: none has worked since the last time it
/// was 03:00 here, and the last try is an hour ago. A machine that was off
/// at night makes it when it's back.
fn due(s: &State, now: f64, tz: &jiff::tz::TimeZone) -> bool {
    let Some(night) = last_night(now, tz) else {
        return false;
    };
    s.good.is_none_or(|g| g < night) && now - s.tried >= 3600.0
}

fn last_night(now: f64, tz: &jiff::tz::TimeZone) -> Option<f64> {
    let z = jiff::Timestamp::from_second(now as i64)
        .ok()?
        .to_zoned_datetime(tz.clone());
    let today = z
        .date()
        .at(HOUR, 0, 0, 0)
        .to_zoned_datetime(tz.clone())
        .ok()?;
    let night = if today <= z {
        today
    } else {
        let d = z.date().yesterday().ok()?;
        d.at(HOUR, 0, 0, 0).to_zoned_datetime(tz.clone()).ok()?
    };
    Some(night.timestamp().as_second() as f64)
}

/// Make the night's backup, and say so once when they stop working.
pub fn spawn_loop(inner: Arc<NodeInner>) {
    tokio::spawn(async move {
        if let Some(dir) = &inner.data_dir {
            crate::backup_open::clear(dir);
        }
        // The node starts first.
        tokio::time::sleep(Duration::from_secs(90)).await;
        loop {
            let i = inner.clone();
            if let Ok(Err(e)) = tokio::task::spawn_blocking(move || tick(&i)).await {
                tracing::warn!("nightly backup: {e:#}");
            }
            tokio::time::sleep(Duration::from_secs(300)).await;
        }
    });
}

fn tick(inner: &Arc<NodeInner>) -> Result<()> {
    crate::backup_open::close_idle(inner);
    let Ok(dir) = data_dir(inner) else {
        return Ok(());
    };
    if !Config::load(dir)?.nightly() || inner.backup.running.lock().unwrap().is_some() {
        return Ok(());
    }
    let mut s = State::load(dir);
    if let (Some(e), false) = (s.last.as_ref().and_then(|l| l.error.clone()), s.told) {
        s.told = true;
        s.save(dir)?;
        let node = inner.node_name();
        crate::notify::raise(
            inner,
            "",
            "backup",
            &format!("{node} couldn't make its backup"),
            Some(&e),
            Some("/settings/backup"),
        );
    }
    if due(&s, now_epoch(), &jiff::tz::TimeZone::system()) {
        start(inner, None)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::recovery::RecoveryKey;

    #[test]
    fn a_night_that_was_missed_is_made_up_for() {
        let tz = jiff::tz::TimeZone::fixed(jiff::tz::offset(-5));
        let at = |h: f64| 1_798_156_800.0 + (h + 5.0) * 3600.0; // 2026-12-25, there
        let s = |good: Option<f64>, tried: f64| State {
            good,
            tried,
            ..Default::default()
        };
        // Yesterday's at 03:01 is good until 03:00.
        let y = s(Some(at(-20.9)), at(-20.9));
        assert!(!due(&y, at(2.9), &tz));
        assert!(due(&y, at(3.0), &tz));
        // The machine was off until 09:30.
        assert!(due(&y, at(9.5), &tz));
        assert!(!due(&s(Some(at(9.5)), at(9.5)), at(23.0), &tz));
        // One that failed is tried again an hour later.
        assert!(!due(&s(None, at(9.0)), at(9.5), &tz));
        assert!(due(&s(None, at(9.0)), at(10.0), &tz));
    }

    #[tokio::test]
    async fn a_node_backs_itself_up_and_says_how_it_went() {
        let t = tempfile::tempdir().unwrap();
        let to = t.path().join("to");
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let n = &node.inner;
        let dir = n.data_dir.clone().unwrap();
        assert!(start(n, None).is_err(), "nothing is set");
        assert!(change(n, &json!({ "dir": "here" })).is_err());
        assert!(change(n, &json!({ "dir": to })).is_err(), "not there");
        assert!(change(n, &json!({ "key": "AAAA" })).is_err());
        assert!(change(n, &json!({ "color": 1 })).is_err());
        assert!(change(n, &json!({ "work": ["/nowhere"] })).is_err());
        std::fs::create_dir(&to).unwrap();
        let key = base64::engine::general_purpose::STANDARD
            .encode(RecoveryKey::create().public().bytes());
        change(n, &json!({ "dir": to, "key": key, "days": 3 })).unwrap();
        let v = status(n).unwrap();
        assert_eq!((&v["days"], &v["nightly"]), (&json!(3), &json!(true)));
        assert!(v["last"].is_null() && v["key"].is_string());

        let wait = |run: Value| async move {
            for _ in 0..200 {
                let v = status(n).unwrap();
                if v["last"]["run"] == run && v["running"].is_null() {
                    return v;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("it never finished");
        };
        // The first is due at once.
        tick(n).unwrap();
        let run = start(n, None).unwrap()["run"].clone();
        let v = wait(run).await;
        assert_eq!(v["history"].as_array().unwrap().len(), 1);
        assert_eq!(v["history"][0]["id"], v["last"]["id"]);
        assert_eq!(v["last"]["missing"], json!([]));
        assert!(v["size"].as_u64().unwrap() > 0 && v["good"].is_f64());
        tick(n).unwrap();
        assert!(status(n).unwrap()["running"].is_null(), "not due again");

        // The disk is gone: it says so, once.
        std::fs::rename(&to, t.path().join("away")).unwrap();
        let v = wait(start(n, None).unwrap()["run"].clone()).await;
        assert!(v["last"]["error"].as_str().unwrap().contains("isn't there"));
        assert_eq!(v["there"], false);
        let notices = || {
            let all = n.store.notices_since(0, 50).unwrap();
            all.iter().filter(|x| x.kind == "backup").count()
        };
        tick(n).unwrap();
        tick(n).unwrap();
        assert_eq!(notices(), 1);

        // Another folder starts over.
        change(n, &json!({ "dir": t.path().join("away") })).unwrap();
        assert!(due(
            &State::load(&dir),
            now_epoch(),
            &jiff::tz::TimeZone::UTC
        ));
    }

    #[test]
    fn a_peer_that_is_off_is_shown_with_what_it_last_said() {
        let t = tempfile::tempdir().unwrap();
        let mut n = BTreeMap::from([(
            "b".to_owned(),
            json!({ "up": true, "said": { "good": 5.0, "dir": "/x", "key": "k" } }),
        )]);
        remember(t.path(), &mut n);
        let mut n = BTreeMap::from([
            ("b".to_owned(), json!({ "up": false })),
            ("c".to_owned(), json!({ "up": false })),
        ]);
        remember(t.path(), &mut n);
        assert_eq!(n["b"]["known"]["good"], 5.0);
        assert!(n["c"].get("known").is_none());
    }
}
