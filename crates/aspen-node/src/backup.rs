//! What a node's backup holds, and making one (docs/BACKUP.md). Where it's
//! kept, and how it's sealed, is `backup_store`.
//!
//! ```text
//! data/<path>            the data folder, except what the node makes again
//! db/bus.db              a copy of the database, as of one moment
//! claude/<folder>/…      Claude's transcripts and memory for a repository
//! codex/<path>           Codex's sessions
//! work/<n>/changes.patch    uncommitted work, for a repository the owner
//! work/<n>/commits.bundle   picked, with the commits no remote has and the
//! work/<n>/files/<path>     files git doesn't know
//! ```

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use aspen_core::{Harness, SessionStore};
use aspen_wire::recovery::RecoveryPublic;
use serde::{Deserialize, Serialize};

use crate::backup_store::{Saved, Sent, Writer};
use crate::gitstate::quiet_command;
use crate::migrate::PathCtx;
use crate::place::{Cloud, Place};
use crate::store::BusStore;

/// What this node was told about its backups: `backup.json` in its data
/// folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Where the backups go (`Place`): a folder's path, `s3://bucket/folder`,
    /// `azure://account/container/folder`, or `node:name`. Each node has its
    /// own folder in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// The keys of cloud storage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud: Option<Cloud>,
    /// The public half of the recovery key. It seals a backup and can't
    /// open one.
    #[serde(
        default,
        with = "aspen_wire::b64",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub key: Vec<u8>,
    /// The repositories whose uncommitted and unpushed work goes along.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub work: BTreeSet<String>,
    /// When this node was given the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_at: Option<f64>,
    /// Off only when someone turned it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nightly: Option<bool>,
    /// The newest backup of each of this many days, and of this many weeks,
    /// is kept.
    #[serde(default = "seven")]
    pub days: u32,
    #[serde(default = "four")]
    pub weeks: u32,
}

fn seven() -> u32 {
    7
}
fn four() -> u32 {
    4
}

impl Default for Config {
    fn default() -> Self {
        Self {
            dir: None,
            cloud: None,
            key: Vec::new(),
            work: BTreeSet::new(),
            key_at: None,
            nightly: None,
            days: seven(),
            weeks: four(),
        }
    }
}

impl Config {
    /// It knows where to and for which key.
    pub fn ready(&self) -> bool {
        self.dir.is_some() && !self.key.is_empty()
    }

    /// Where they go, and this node's own part there. `inner`: the running
    /// node, for backups on another machine.
    pub fn place(&self, inner: Option<&std::sync::Arc<crate::node::NodeInner>>) -> Result<Place> {
        let dir = self.dir.as_deref().context("no backup folder is set")?;
        Place::at(dir, self.cloud.as_ref(), inner)
    }

    pub fn nightly(&self) -> bool {
        self.ready() && self.nightly != Some(false)
    }

    fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("backup.json")
    }

    /// A file that can't be read is an error: a node that forgot its
    /// backups without a word would be worse.
    pub fn load(data_dir: &Path) -> Result<Self> {
        let path = Self::path(data_dir);
        match std::fs::read(&path) {
            Ok(b) => {
                serde_json::from_slice(&b).with_context(|| format!("reading {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        aspen_core::wholefile::write_private(
            &Self::path(data_dir),
            serde_json::to_vec_pretty(self)?,
        )?;
        Ok(())
    }
}

/// The parts of the data folder a backup leaves out: what the node makes
/// again, what's true only while it runs, and what lets someone in. A name
/// that isn't here is saved, so a file a later version adds isn't forgotten.
const LEFT_OUT: &[&str] = &[
    // Lets a caller in.
    "api-token",
    "push_vapid.json",
    // This run of the node, on this machine.
    "aspen.pid",
    "autostart.json",
    "backup.lock",
    "daemon.json",
    "hosts",
    "node.lock",
    "resume.json",
    "side",
    "stop-agents-on-exit",
    "stops.json",
    "update-outcome.json",
    // Logs.
    "aspen.log",
    "aspen.log.1",
    "relaunch.log",
    // Made again or downloaded again.
    "aspen.db",
    "backup-peers.json",
    "backup-sent.json",
    "backup-state.json",
    "exports",
    "imports",
    "mesh-ca.crt",
    "plugins",
    "runtime-agents.json",
    "runtime-updates.json",
    "skills",
    "staging",
    "usage-cache.json",
];

fn left_out(name: &str) -> bool {
    LEFT_OUT.contains(&name)
        || name == crate::datadir::FILE
        // The databases are copied on their own; the index is made again.
        || name.starts_with("bus.db")
        || name.starts_with(".bus.db")
        || name.starts_with("index.db")
}

/// A repository, as it was: enough to clone it again and know what a clone
/// doesn't have.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Repo {
    pub path: String,
    /// Claude's folder for it, under `claude/`.
    pub claude: String,
    #[serde(default)]
    pub git: bool,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub commit: Option<String>,
    /// Files changed or added and not committed.
    #[serde(default)]
    pub uncommitted: u32,
    /// Commits on a branch that no remote has.
    #[serde(default)]
    pub unpushed: u32,
    /// The folder isn't there any more.
    #[serde(default)]
    pub gone: bool,
    /// Where its work is, under `work/`, when it was picked.
    #[serde(default)]
    pub work: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub name: String,
    pub repo: String,
    pub harness: Harness,
    #[serde(default)]
    pub session: Option<String>,
}

/// What a backup says about itself, sealed with it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct About {
    pub node: String,
    /// The node's signing key: who it was, whatever it's called.
    #[serde(with = "aspen_wire::b64")]
    pub node_key: Vec<u8>,
    pub at: f64,
    pub aspen: String,
    /// This machine's paths, to change them for another one. `repo` and
    /// what follows from it are empty.
    pub paths: PathCtx,
    pub claude_home: String,
    pub data_dir: String,
    /// The meshes this node holds the root key of.
    pub roots: Vec<String>,
    pub repos: Vec<Repo>,
    pub agents: Vec<Agent>,
    /// What the backup doesn't have, and why.
    pub missing: Vec<(String, String)>,
    /// Projects of an organization's: it backs them up itself. By name, with
    /// the mesh.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub theirs: Vec<(String, String)>,
}

/// The projects here that an organization has: a mesh with a controller, or
/// with keys that sign for its root, is one's. A project home of its own
/// backs them up, so they stay in there, and a machine with a mesh's root
/// key has that mesh for its own.
fn theirs(from: &From) -> Result<Vec<(crate::store::Board, String)>> {
    let files = crate::mesh::MeshFiles::new(from.data_dir);
    let Some(own) = files.load_mesh()?.map(|m| m.mesh) else {
        return Ok(vec![]);
    };
    let me = files.load_identity()?;
    let root = files.load_root()?.map(|r| r.mesh);
    let home = |mesh: &str| {
        let cert = me.as_ref().and_then(|i| i.cert_for(mesh));
        cert.is_some_and(|c| c.kind() == "service")
    };
    let orgs: HashSet<String> = files
        .load_all_meshes()?
        .into_iter()
        .filter(|m| (m.controller.is_some() || !m.issuers.is_empty()) && !home(&m.mesh))
        .filter(|m| root.as_ref() != Some(&m.mesh))
        .map(|m| m.mesh)
        .collect();
    Ok(from
        .store
        .boards(true)?
        .into_iter()
        .filter_map(|b| {
            let mesh = b.mesh.clone().unwrap_or_else(|| own.clone());
            orgs.contains(&mesh).then_some((b, mesh))
        })
        .collect())
}

/// What only these projects have in the data folder.
fn only_theirs(from: &From, ids: &[String]) -> Result<HashSet<PathBuf>> {
    let mut out: HashSet<PathBuf> = ids
        .iter()
        .flat_map(|id| ["projects", "project-replicas"].map(|d| from.data_dir.join(d).join(id)))
        .collect();
    let (mut mine, mut other) = (HashSet::new(), HashSet::new());
    let mut note = |project: &str, sha: String| {
        if ids.iter().any(|i| i == project) {
            other.insert(sha);
        } else {
            mine.insert(sha);
        }
    };
    if !ids.is_empty() {
        for f in from.store.file_entries(None)? {
            note(&f.project, f.sha);
            for h in f.history {
                note(&f.project, h.sha);
            }
        }
        for r in from.store.standard_rows(None)? {
            for f in r.files() {
                note(r.project(), f.sha.clone());
            }
        }
    }
    for sha in other.difference(&mine).filter(|s| s.len() == 64) {
        out.insert(from.data_dir.join("blobs").join(&sha[..2]).join(sha));
    }
    Ok(out)
}

/// How a backup went, for the person who asked.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub folder: String,
    #[serde(flatten)]
    pub saved: Saved,
    pub about: About,
    /// The folder is on the same disk as the node, as far as Aspen can
    /// tell: it doesn't help when the disk fails.
    pub same_disk: bool,
    /// The older backups it removed.
    pub removed: Vec<String>,
}

/// What `save` needs of the node.
pub struct From<'a> {
    pub data_dir: &'a Path,
    pub store: &'a BusStore,
    pub node: &'a str,
    pub node_key: &'a [u8],
    pub roots: Vec<String>,
    /// Counts the bytes as they go, for whoever waits.
    pub done: Option<Arc<AtomicU64>>,
    /// Why it's made, when that isn't the usual reason (`Note::why`).
    pub why: Option<&'a str>,
    /// The running node, for a backup that goes to another machine.
    pub inner: Option<&'a Arc<crate::node::NodeInner>>,
}

/// A node's own folder in a backup folder: its name for people, and the
/// start of its key, so that two nodes with one name don't share it.
pub fn part(node: &str, node_key: &[u8]) -> String {
    let name: String = node
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    let id: String = node_key
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{name}-{id}")
}

/// One backup at a time: the node and the command line can each start one.
/// `None` when one is being made.
pub fn lock(data_dir: &Path) -> Result<Option<std::fs::File>> {
    let path = data_dir.join("backup.lock");
    let f = std::fs::File::create(&path).with_context(|| format!("writing {}", path.display()))?;
    match f.try_lock() {
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        // A file system without locks: go on, as before.
        _ => Ok(Some(f)),
    }
}

/// Save this node's part, with `lock` held. It reads and writes for a while:
/// not on an async thread.
pub fn save(from: &From, cfg: &Config) -> Result<Report> {
    let root = cfg.place(from.inner)?;
    if cfg.key.is_empty() {
        bail!("no recovery key is set");
    }
    let to = RecoveryPublic::from_bytes(&cfg.key)?;
    let (here, mut there) = (real(from.data_dir), PathBuf::new());
    if let Place::Folder(dir) = &root {
        usable(from.data_dir, dir)?;
        there = real(dir);
    }
    let place = root.join(&part(from.node, from.node_key));
    if let Place::Folder(d) = &place {
        std::fs::create_dir_all(d).with_context(|| format!("making {}", d.display()))?;
    }

    let sent_path = from.data_dir.join("backup-sent.json");
    let mut sent = Sent::load(&sent_path);
    let now = crate::store::now_epoch();
    let id = new_id(now, &place)?;
    let mut w = Writer::new(&place, &id, to, &mut sent)?;
    w.done = from.done.clone();
    let about = gather(from, cfg, now, &there, &mut w);
    let saved = about.and_then(|mut about| {
        about.missing.extend(w.missed().iter().cloned());
        let v = serde_json::to_value(&about)?;
        Ok((w.finish(v, from.why)?, about))
    });
    // What reached the folder counts even if the backup stopped halfway.
    sent.save(&sent_path)?;
    let (saved, about) = saved?;
    // The backup is made: old ones that can't be removed don't undo that.
    let removed = clean(&place, cfg, now).unwrap_or_else(|e| {
        tracing::warn!("removing old backups: {e:#}");
        Vec::new()
    });
    Ok(Report {
        removed,
        folder: place.label(),
        saved,
        about,
        same_disk: matches!(place, Place::Folder(_)) && same_disk(&here, &there),
    })
}

/// Whether backups can go to a folder. It isn't made: a disk that isn't
/// connected would otherwise become a folder on this one.
pub fn usable(data_dir: &Path, dir: &Path) -> Result<()> {
    if !dir.is_dir() {
        bail!("the backup folder {} isn't there", dir.display());
    }
    if real(dir).starts_with(real(data_dir)) {
        bail!(
            "the backup folder can't be inside Aspen's own folder, {}",
            data_dir.display()
        );
    }
    Ok(())
}

fn clean(place: &Place, cfg: &Config, now: f64) -> Result<Vec<String>> {
    let notes = crate::backup_store::notes(place)?;
    let all: Vec<(String, bool)> = notes
        .into_iter()
        .map(|(id, n)| (id, n.is_some_and(|n| n.why.is_some())))
        .collect();
    let keep = keep(&all, now, cfg, &jiff::tz::TimeZone::system());
    crate::backup_store::prune(place, &keep)
}

/// When a backup was made, from its id.
pub fn made_at(id: &str) -> Option<jiff::Timestamp> {
    jiff::civil::DateTime::strptime("%Y%m%dT%H%M%SZ", id)
        .ok()?
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .ok()
        .map(|z| z.timestamp())
}

/// Which backups to keep: the newest of each of the last `days` days that
/// have one, the same for weeks, everything from the last day, and one made
/// for a reason of its own (`true`) for a month. Days are the machine's own.
fn keep(
    all: &[(String, bool)],
    now: f64,
    cfg: &Config,
    tz: &jiff::tz::TimeZone,
) -> HashSet<String> {
    let mut out = HashSet::new();
    let (mut days, mut weeks) = (HashSet::new(), HashSet::new());
    let mut newest: Vec<_> = all.iter().collect();
    newest.sort_by(|a, b| b.0.cmp(&a.0));
    for (id, special) in newest {
        let Some(at) = made_at(id) else {
            out.insert(id.clone()); // not one of ours to judge
            continue;
        };
        let day = at.to_zoned_datetime(tz.clone()).date();
        let week = day.iso_week_date();
        let age = now - at.as_second() as f64;
        // Both are asked, so both count.
        let of_day = days.len() < cfg.days as usize && days.insert(day);
        let of_week = weeks.len() < cfg.weeks as usize && weeks.insert((week.year(), week.week()));
        if of_day || of_week || age < 86_400.0 || (*special && age < 30.0 * 86_400.0) {
            out.insert(id.clone());
        }
    }
    out
}

/// A backup's id is when it was made, in UTC.
fn new_id(now: f64, place: &Place) -> Result<String> {
    let taken = crate::backup_store::list(place)?;
    let mut t = now as i64;
    loop {
        let id = jiff::Timestamp::from_second(t)
            .unwrap_or_default()
            .strftime("%Y%m%dT%H%M%SZ")
            .to_string();
        if !taken.contains(&id) {
            return Ok(id);
        }
        t += 1;
    }
}

fn real(p: &Path) -> PathBuf {
    dunce::canonicalize(p).unwrap_or_else(|_| p.to_owned())
}

#[cfg(unix)]
pub fn same_disk(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev(),
        _ => false,
    }
}
#[cfg(not(unix))]
pub fn same_disk(a: &Path, b: &Path) -> bool {
    a.components().next() == b.components().next()
}

fn gather(from: &From, cfg: &Config, now: f64, folder: &Path, w: &mut Writer) -> Result<About> {
    // The database first: files it names are written before it does, so
    // they're there when their turn comes.
    let staging = crate::migrate::staging_root(from.data_dir);
    std::fs::create_dir_all(&staging)?;
    let tmp = tempfile::Builder::new()
        .prefix("backup-")
        .tempdir_in(&staging)
        .context("making a folder for the backup's work")?;
    let aside = crate::store::aside(from.data_dir, "backup-")?;
    let db = aside.path().join("bus.db");
    let theirs = theirs(from)?;
    let ids: Vec<String> = theirs.iter().map(|(b, _)| b.id.clone()).collect();
    from.store.copy_to(&db, &ids)?;
    let mut skip = only_theirs(from, &ids)?;
    skip.insert(folder.to_owned());
    let skip = &skip;
    w.file("db/bus.db", &db)?;

    for e in std::fs::read_dir(from.data_dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if left_out(&name) {
            continue;
        }
        tree(w, &e.path(), &format!("data/{name}"), skip)?;
    }

    let agents: Vec<Agent> = from
        .store
        .agents()?
        .into_iter()
        .map(|a| Agent {
            name: a.name,
            repo: a.repo.to_string_lossy().into_owned(),
            harness: a.harness,
            session: a.session_id,
        })
        .collect();
    let mut paths: BTreeSet<PathBuf> = from.store.repos()?.into_iter().map(|r| r.path).collect();
    paths.extend(agents.iter().map(|a| PathBuf::from(&a.repo)));

    let claude_home = aspen_claude::transcript::claude_home();
    let codex = aspen_codex::CodexStore::new();
    let mut folders = HashSet::new();
    let mut rollouts = BTreeMap::new();
    let mut repos = Vec::new();
    for path in &paths {
        let ctx = PathCtx::local(path);
        if folders.insert(ctx.encoded.clone()) {
            let dir = Path::new(&ctx.project_dir);
            if dir.is_dir() {
                tree(w, dir, &format!("claude/{}", ctx.encoded), skip)?;
            }
        }
        for s in codex.enumerate(path).unwrap_or_default() {
            rollouts.extend(codex.files(path, &s.session_id));
        }
        let mut r = repo_state(path);
        r.claude = ctx.encoded;
        if cfg.work.contains(&r.path) && r.git {
            let n = repos.len();
            work(w, path, n, tmp.path())?;
            r.work = Some(n);
        }
        repos.push(r);
    }
    for (rel, p) in &rollouts {
        w.file(&format!("codex/{rel}"), p)?;
    }

    // An agent whose transcript isn't where its runtime keeps it.
    let mut missing = Vec::new();
    for a in &agents {
        let Some(sid) = &a.session else { continue };
        let there = match a.harness {
            Harness::Codex => codex.exists(Path::new(&a.repo), sid),
            Harness::Claude => {
                aspen_claude::transcript::transcript_path(Path::new(&a.repo), sid).is_file()
            }
            // agy keeps its conversations itself; the backup has Aspen's
            // record of them.
            _ => {
                missing.push((
                    format!("@{}", a.name),
                    "agy keeps this conversation itself: the backup has Aspen's record of it, \
                     and the agent can't go on from there"
                        .into(),
                ));
                continue;
            }
        };
        if !there {
            missing.push((format!("@{}", a.name), "its transcript isn't there".into()));
        }
    }

    let paths = PathCtx {
        repo: String::new(),
        project_dir: String::new(),
        encoded: String::new(),
        ..PathCtx::local(Path::new(""))
    };
    Ok(About {
        node: from.node.to_owned(),
        node_key: from.node_key.to_vec(),
        at: now,
        aspen: env!("CARGO_PKG_VERSION").into(),
        paths,
        claude_home: claude_home.to_string_lossy().into_owned(),
        data_dir: from.data_dir.to_string_lossy().into_owned(),
        roots: from.roots.clone(),
        repos,
        agents,
        missing,
        theirs: theirs
            .into_iter()
            .filter(|(b, _)| !b.deleted)
            .map(|(b, m)| (b.name, m))
            .collect(),
    })
}

/// Save a file, or everything under a folder. Links aren't followed, and
/// the backup folder itself isn't saved.
fn tree(w: &mut Writer, path: &Path, name: &str, skip: &HashSet<PathBuf>) -> Result<()> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(()); // it went away meanwhile
    };
    if skip.contains(path) {
        return Ok(());
    }
    if meta.is_file() {
        return w.file(name, path);
    }
    if !meta.is_dir() {
        return Ok(());
    }
    let entries = match std::fs::read_dir(path) {
        Ok(d) => d,
        Err(e) => {
            w.miss(name, &e.to_string());
            return Ok(());
        }
    };
    for e in entries.flatten() {
        let child = e.file_name();
        let Some(child) = child.to_str() else {
            w.miss(
                &format!("{name}/{}", child.to_string_lossy()),
                "its name isn't text that every system can write",
            );
            continue;
        };
        tree(w, &e.path(), &format!("{name}/{child}"), skip)?;
    }
    Ok(())
}

fn git(repo: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let o = quiet_command("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    o.status.success().then_some(o.stdout)
}

fn git_line(repo: &Path, args: &[&str]) -> Option<String> {
    let s = String::from_utf8(git(repo, args)?).ok()?;
    Some(s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// What git says about a repository now.
pub fn repo_state(path: &Path) -> Repo {
    let mut r = Repo {
        path: path.to_string_lossy().into_owned(),
        gone: !path.is_dir(),
        ..Default::default()
    };
    if r.gone || git_line(path, &["rev-parse", "--git-dir"]).is_none() {
        return r;
    }
    r.git = true;
    r.origin = crate::migrate::git_origin(path);
    r.branch = git_line(path, &["symbolic-ref", "--short", "-q", "HEAD"]);
    r.commit = git_line(path, &["rev-parse", "-q", "--verify", "HEAD"]);
    r.uncommitted = git(path, &["status", "--porcelain", "-z", "--no-renames"]).map_or(0, |o| {
        o.split(|b| *b == 0).filter(|l| !l.is_empty()).count() as u32
    });
    r.unpushed = git_line(
        path,
        &[
            "rev-list",
            "--count",
            "--branches",
            "HEAD",
            "--not",
            "--remotes",
        ],
    )
    .and_then(|n| n.parse().ok())
    .unwrap_or(0);
    r
}

/// The work a clone wouldn't have.
fn work(w: &mut Writer, repo: &Path, n: usize, tmp: &Path) -> Result<()> {
    let name = |s: &str| format!("work/{n}/{s}");
    let now = crate::store::now_epoch();
    match git(
        repo,
        &["diff", "--binary", "--no-ext-diff", "--no-textconv", "HEAD"],
    ) {
        Some(d) if d.is_empty() => {}
        Some(d) => w.bytes(&name("changes.patch"), &d, now)?,
        // No commit yet: every file is one git doesn't know, or is staged.
        None => w.miss(&name("changes.patch"), "git couldn't list the changes"),
    }
    let bundle = tmp.join(format!("{n}.bundle"));
    let unpushed = git_line(
        repo,
        &[
            "rev-list",
            "--count",
            "--branches",
            "HEAD",
            "--not",
            "--remotes",
        ],
    );
    if unpushed.is_some_and(|c| c != "0") {
        let to = bundle.to_string_lossy();
        let made = git(
            repo,
            &[
                "bundle",
                "create",
                "-q",
                &to,
                "--branches",
                "HEAD",
                "--not",
                "--remotes",
            ],
        );
        match made {
            Some(_) => w.file(&name("commits.bundle"), &bundle)?,
            None => w.miss(&name("commits.bundle"), "git couldn't pack the commits"),
        }
        let _ = std::fs::remove_file(&bundle);
    }
    let others = git(repo, &["ls-files", "--others", "--exclude-standard", "-z"]);
    for rel in others.unwrap_or_default().split(|b| *b == 0) {
        if rel.is_empty() {
            continue;
        }
        let Ok(rel) = std::str::from_utf8(rel) else {
            w.miss(
                &name(&format!("files/{}", String::from_utf8_lossy(rel))),
                "its name isn't text that every system can write",
            );
            continue;
        };
        let p = repo.join(rel);
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
            w.file(&name(&format!("files/{rel}")), &p)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup_store::{backups, Reader};
    use aspen_wire::recovery::RecoveryKey;

    fn git_do(repo: &Path, args: &[&str]) {
        let mut all = vec!["-c", "user.name=T", "-c", "user.email=t@example.com"];
        all.extend(args);
        assert!(git(repo, &all).is_some(), "git {args:?}");
    }

    #[test]
    fn a_part_has_what_the_node_needs_and_nothing_that_lets_someone_in() {
        let t = tempfile::tempdir().unwrap();
        let (data, to, repo) = (t.path().join("d"), t.path().join("to"), t.path().join("r"));
        for d in [&data.join("meshes/m"), &data.join("hosts"), &to, &repo] {
            std::fs::create_dir_all(d).unwrap();
        }
        let store = BusStore::open(&data.join("bus.db")).unwrap();
        store.add_repo(&repo, None).unwrap();
        for (f, text) in [
            ("root.key", "root"),
            ("api-token", "secret"),
            ("meshes/m/mesh.json", "m"),
            ("hosts/a.json", "h"),
            ("something-new.json", "n"),
        ] {
            std::fs::write(data.join(f), text).unwrap();
        }
        let me = aspen_wire::identity::NodeIdentity::create("a b");
        crate::mesh::MeshFiles::new(&data)
            .save_identity(&me)
            .unwrap();
        // One commit a remote has, one it doesn't, a change, a new file, and
        // one git ignores.
        git_do(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "ignored\n").unwrap();
        git_do(&repo, &["add", "."]);
        git_do(&repo, &["commit", "-qm", "one"]);
        git_do(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git_do(&repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        std::fs::write(repo.join("new.txt"), "new").unwrap();
        std::fs::write(repo.join("ignored"), "x").unwrap();

        let key = RecoveryKey::create();
        let mut cfg = Config {
            dir: Some(to.clone()),
            key: key.public().bytes().to_vec(),
            ..Default::default()
        };
        cfg.save(&data).unwrap();
        assert_eq!(Config::load(&data).unwrap(), cfg);
        let from = From {
            data_dir: &data,
            store: &store,
            node: "a b",
            node_key: &[1, 2, 3, 4, 5],
            roots: vec!["m".into()],
            done: None,
            why: None,
            inner: None,
        };
        let r = save(&from, &cfg).unwrap();
        assert!(r.folder.ends_with("a-b-01020304"));
        assert!(r.same_disk);
        assert_eq!(r.saved.missed, []);
        let found = r.about.repos.iter().find(|x| x.git).unwrap();
        assert_eq!((found.uncommitted, found.unpushed), (2, 1));
        assert_eq!(found.branch.as_deref(), Some("main"));
        assert_eq!(found.work, None);

        // Its work goes along when it's picked, and nothing git ignores.
        cfg.work.insert(found.path.clone());
        let r = save(&from, &cfg).unwrap();
        let ids = backups(Path::new(&r.folder));
        assert_eq!(ids.len(), 2);
        let mut read = Reader::new(Path::new(&r.folder), key);
        let b = read.backup(&ids[1]).unwrap();
        let names: Vec<&str> = b.files.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            [
                "data/backup.json",
                "data/identity.json",
                "data/meshes/m/mesh.json",
                "data/root.key",
                "data/something-new.json",
                "db/bus.db",
                "work/0/changes.patch",
                "work/0/commits.bundle",
                "work/0/files/new.txt",
            ]
        );
        assert_eq!(read.check(&b), []);
        let about: About = serde_json::from_value(b.about.clone()).unwrap();
        assert_eq!((about.node.as_str(), about.roots.len()), ("a b", 1));

        // The database's copy opens, and has the repository.
        let copy = t.path().join("copy.db");
        read.read(
            &b.files["db/bus.db"],
            &mut std::fs::File::create(&copy).unwrap(),
        )
        .unwrap();
        assert_eq!(BusStore::open(&copy).unwrap().repos().unwrap().len(), 1);
        // Nothing is left behind.
        assert_eq!(std::fs::read_dir(data.join("staging")).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn an_organizations_projects_are_left_to_it() {
        let t = tempfile::tempdir().unwrap();
        let (data, to) = (t.path().join("d"), t.path().join("to"));
        std::fs::create_dir(&to).unwrap();
        let node = crate::node::Node::open(&data).unwrap();
        let n = &node.inner;
        let mesh = |name: &str, controller| crate::mesh::MeshConfig {
            mesh: name.into(),
            root_public: vec![],
            peers: vec![],
            relay: None,
            relays: vec![],
            policy: None,
            tls_ca: None,
            revocations: None,
            directory: None,
            roles: Default::default(),
            issuers: vec![],
            controller,
        };
        let files = crate::mesh::MeshFiles::new(&data);
        files.save_mesh(&mesh("home", None)).unwrap();
        let org = mesh("acme", Some(Default::default()));
        std::fs::create_dir_all(data.join("meshes")).unwrap();
        files.save_extra_mesh(&org).unwrap();
        let mut shas = vec![];
        for (id, mesh) in [("mine", "home"), ("work", "acme")] {
            let b = serde_json::json!({ "id": id, "name": id, "mesh": mesh, "status": "active" });
            crate::boards::put_back(n, &b).unwrap();
            for (path, text) in [("same", "same".to_owned()), ("own", format!("of {id}"))] {
                let f = crate::projfiles::write(n, id, path, text.as_bytes(), "operator");
                shas.push(f.unwrap().sha);
            }
        }
        std::fs::create_dir_all(data.join("projects/work")).unwrap();
        std::fs::write(data.join("projects/work/x"), "x").unwrap();

        let key = RecoveryKey::create();
        let cfg = Config {
            dir: Some(to),
            key: key.public().bytes().to_vec(),
            ..Default::default()
        };
        let from = From {
            data_dir: &data,
            store: &n.store,
            node: "a",
            node_key: &[1; 32],
            roots: vec![],
            done: None,
            why: None,
            inner: None,
        };
        let r = save(&from, &cfg).unwrap();
        assert_eq!(r.about.theirs, [("work".to_owned(), "acme".to_owned())]);
        let mut read = Reader::new(Path::new(&r.folder), key);
        let b = read.backup(&r.saved.id).unwrap();
        let has = |sha: &str| b.files.keys().any(|k| k.ends_with(sha));
        assert!(has(&shas[0]) && has(&shas[1]), "{:?}", b.files.keys());
        assert!(!has(&shas[3]));
        assert!(!b.files.keys().any(|k| k.contains("projects/work")));
        let copy = t.path().join("copy.db");
        let mut f = std::fs::File::create(&copy).unwrap();
        read.read(&b.files["db/bus.db"], &mut f).unwrap();
        let copy = BusStore::open(&copy).unwrap();
        assert_eq!(copy.boards(true).unwrap().len(), 1);
        assert!(copy.file_entries(Some("work")).unwrap().is_empty());
        // The node keeps them.
        assert_eq!(n.store.boards(true).unwrap().len(), 2);
    }

    #[test]
    fn a_folder_that_wont_do_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("d");
        std::fs::create_dir_all(data.join("in")).unwrap();
        let store = BusStore::open(&data.join("bus.db")).unwrap();
        let from = From {
            data_dir: &data,
            store: &store,
            node: "a",
            node_key: &[1; 32],
            roots: vec![],
            done: None,
            why: None,
            inner: None,
        };
        let mut cfg = Config {
            key: RecoveryKey::create().public().bytes().to_vec(),
            ..Default::default()
        };
        for (dir, why) in [
            (None, "no backup folder"),
            (Some(t.path().join("unplugged")), "isn't there"),
            (Some(data.join("in")), "inside"),
        ] {
            cfg.dir = dir;
            let e = save(&from, &cfg).unwrap_err().to_string();
            assert!(e.contains(why), "{e}");
        }
        cfg.key.clear();
        cfg.dir = Some(t.path().to_owned());
        assert!(save(&from, &cfg)
            .unwrap_err()
            .to_string()
            .contains("recovery key"));
        std::fs::write(data.join("backup.json"), "{").unwrap();
        assert!(Config::load(&data).is_err());
    }

    #[test]
    fn keeps_days_and_weeks() {
        let tz = jiff::tz::TimeZone::UTC;
        let day = |d: i64, h: i64| 1_798_156_800 + d * 86_400 + h * 3600; // 2026-12-25
        let id = |t: i64| {
            jiff::Timestamp::from_second(t)
                .unwrap()
                .strftime("%Y%m%dT%H%M%SZ")
                .to_string()
        };
        let now = day(0, 12) as f64;
        // Two a day for 60 days, one of them for a reason of its own.
        let mut all: Vec<(String, bool)> = (0..60)
            .flat_map(|d| [(id(day(-d, 3)), false), (id(day(-d, 9)), d == 20)])
            .collect();
        all.push(("odd".into(), false));
        let kept = keep(&all, now, &Config::default(), &tz);
        let mut kept: Vec<&str> = kept.iter().map(String::as_str).collect();
        kept.sort();
        assert_eq!(
            kept,
            [
                "20261205T090000Z", // for a reason of its own
                "20261206T090000Z", // the week of 30 November
                "20261213T090000Z", // the week of 7 December
                "20261219T090000Z",
                "20261220T090000Z", // the week of 14 December too
                "20261221T090000Z",
                "20261222T090000Z",
                "20261223T090000Z",
                "20261224T090000Z",
                "20261225T030000Z", // made in the last day
                "20261225T090000Z",
                "odd",
            ]
        );
    }
}
