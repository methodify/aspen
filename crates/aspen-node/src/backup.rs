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

use anyhow::{bail, Context, Result};
use aspen_core::{Harness, SessionStore};
use aspen_wire::recovery::RecoveryPublic;
use serde::{Deserialize, Serialize};

use crate::backup_store::{Saved, Sent, Writer};
use crate::gitstate::quiet_command;
use crate::migrate::PathCtx;
use crate::store::BusStore;

/// What this node was told about its backups: `backup.json` in its data
/// folder.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// The folder the backups go to. Each node has its own folder in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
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
}

impl Config {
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
    "backup-sent.json",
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
}

/// How a backup went, for the person who asked.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub folder: PathBuf,
    #[serde(flatten)]
    pub saved: Saved,
    pub about: About,
    /// The folder is on the same disk as the node, as far as Aspen can
    /// tell: it doesn't help when the disk fails.
    pub same_disk: bool,
}

/// What `save` needs of the node.
pub struct From<'a> {
    pub data_dir: &'a Path,
    pub store: &'a BusStore,
    pub node: &'a str,
    pub node_key: &'a [u8],
    pub roots: Vec<String>,
}

/// A node's own folder in a backup folder: its name for people, and the
/// start of its key, so that two nodes with one name don't share it.
pub fn folder(dir: &Path, node: &str, node_key: &[u8]) -> PathBuf {
    let name: String = node
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_".contains(c) {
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
    dir.join(format!("{name}-{id}"))
}

/// Save this node's part. It reads and writes for a while: not on an async
/// thread.
pub fn save(from: &From, cfg: &Config) -> Result<Report> {
    // The node and the command line can each start one.
    let lock = from.data_dir.join("backup.lock");
    let one =
        std::fs::File::create(&lock).with_context(|| format!("writing {}", lock.display()))?;
    if matches!(one.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
        bail!("{} is making a backup already", from.node);
    }
    let dir = cfg.dir.as_deref().context("no backup folder is set")?;
    if cfg.key.is_empty() {
        bail!("no recovery key is set");
    }
    let to = RecoveryPublic::from_bytes(&cfg.key)?;
    // The folder isn't made: a disk that isn't connected would otherwise
    // become a folder on this one.
    if !dir.is_dir() {
        bail!("the backup folder {} isn't there", dir.display());
    }
    let (here, there) = (real(from.data_dir), real(dir));
    if there.starts_with(&here) {
        bail!(
            "the backup folder can't be inside Aspen's own folder, {}",
            from.data_dir.display()
        );
    }
    let to_dir = folder(dir, from.node, from.node_key);
    std::fs::create_dir_all(&to_dir).with_context(|| format!("making {}", to_dir.display()))?;

    let sent_path = from.data_dir.join("backup-sent.json");
    let mut sent = Sent::load(&sent_path);
    let now = crate::store::now_epoch();
    let id = new_id(now, &to_dir);
    let mut w = Writer::new(&to_dir, &id, to, &mut sent)?;
    let about = gather(from, cfg, now, &there, &mut w);
    let saved = about.and_then(|mut about| {
        about.missing.extend(w.missed().iter().cloned());
        let v = serde_json::to_value(&about)?;
        Ok((w.finish(v)?, about))
    });
    // What reached the folder counts even if the backup stopped halfway.
    sent.save(&sent_path)?;
    let (saved, about) = saved?;
    Ok(Report {
        folder: to_dir,
        saved,
        about,
        same_disk: same_disk(&here, &there),
    })
}

/// A backup's id is when it was made, in UTC.
fn new_id(now: f64, dir: &Path) -> String {
    let taken = crate::backup_store::backups(dir);
    let mut t = now as i64;
    loop {
        let id = jiff::Timestamp::from_second(t)
            .unwrap_or_default()
            .strftime("%Y%m%dT%H%M%SZ")
            .to_string();
        if !taken.contains(&id) {
            return id;
        }
        t += 1;
    }
}

fn real(p: &Path) -> PathBuf {
    dunce::canonicalize(p).unwrap_or_else(|_| p.to_owned())
}

#[cfg(unix)]
fn same_disk(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev(),
        _ => false,
    }
}
#[cfg(not(unix))]
fn same_disk(a: &Path, b: &Path) -> bool {
    a.components().next() == b.components().next()
}

fn gather(from: &From, cfg: &Config, now: f64, skip: &Path, w: &mut Writer) -> Result<About> {
    // The database first: files it names are written before it does, so
    // they're there when their turn comes.
    let staging = crate::migrate::staging_root(from.data_dir);
    std::fs::create_dir_all(&staging)?;
    let tmp = tempfile::Builder::new()
        .prefix("backup-")
        .tempdir_in(&staging)
        .context("making a folder for the database's copy")?;
    let db = tmp.path().join("bus.db");
    from.store.copy_to(&db)?;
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
        .filter(|a| a.moved_to.is_none())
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
    })
}

/// Save a file, or everything under a folder. Links aren't followed, and
/// the backup folder itself isn't saved.
fn tree(w: &mut Writer, path: &Path, name: &str, skip: &Path) -> Result<()> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(()); // it went away meanwhile
    };
    if meta.is_file() {
        return w.file(name, path);
    }
    if !meta.is_dir() || path == skip {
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
            ("identity.json", "id"),
            ("root.key", "root"),
            ("api-token", "secret"),
            ("meshes/m/mesh.json", "m"),
            ("hosts/a.json", "h"),
            ("something-new.json", "n"),
        ] {
            std::fs::write(data.join(f), text).unwrap();
        }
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
        let ids = backups(&r.folder);
        assert_eq!(ids.len(), 2);
        let mut read = Reader::new(&r.folder, key);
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
}
