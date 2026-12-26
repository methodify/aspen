//! Bring a node back from its backup, on a new or wiped machine
//! (docs/BACKUP.md): its name, keys, agents, and transcripts.
//!
//! `plan` reads the backup and says what would happen. `apply` does it:
//!
//! 1. Everything goes to a folder beside the data folder first, each piece
//!    checked. A damaged backup or a full disk stops here, with nothing
//!    changed.
//! 2. Transcripts go where the runtimes keep them. One that's there already
//!    is never cut short or changed: it only grows.
//! 3. The data folder takes its place last, so a node starts with all of it
//!    or none of it. One that was there is set aside, not deleted.
//!
//! A restore that stopped halfway can be run again.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Serialize;

use crate::backup::{About, Repo};
use crate::backup_store::{Backup, Entry, Reader};
use crate::migrate::{canonicalize_str, localize_str, rewrite_text_bytes, PathCtx};

/// Where a folder of the old machine is on this one, given by the person.
pub type Moved = BTreeMap<String, PathBuf>;

/// This machine, and what the person said about it.
pub struct Here {
    pub data_dir: PathBuf,
    pub claude_home: PathBuf,
    pub codex_home: PathBuf,
    pub home: PathBuf,
    pub moved: Moved,
    /// The old machine was stolen: its keys don't come along.
    pub new_keys: bool,
}

/// The mesh a node with new keys was in, until it joins it again.
pub const REJOIN: &str = "rejoin.json";

/// The data folder's files that say who the node is, and what it may do.
/// Without them it's a node that has yet to join.
const KEYS: &[&str] = &[
    "identity.json",
    "mesh.json",
    "meshes",
    "root.key",
    "people.json",
    "certs.json",
    "tls.crt",
    "tls.key",
    "tls-ca.crt",
    "tls-ca.key",
];

impl Here {
    pub fn this_machine(data_dir: &Path, moved: Moved) -> Self {
        let p = PathCtx::local(Path::new(""));
        Self {
            data_dir: data_dir.to_owned(),
            claude_home: aspen_claude::transcript::claude_home(),
            codex_home: aspen_codex::codex_home(),
            home: PathBuf::from(p.home),
            moved,
            new_keys: false,
        }
    }

    fn ctx(&self, repo: &str) -> PathCtx {
        let local = PathCtx::local(Path::new(repo));
        let encoded = if repo.is_empty() {
            String::new()
        } else {
            local.encoded
        };
        PathCtx {
            project_dir: match encoded.as_str() {
                "" => String::new(),
                e => text(&self.claude_home.join("projects").join(e)),
            },
            encoded,
            home: text(&self.home),
            codex_home: text(&self.codex_home),
            ..local
        }
    }
}

fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// The old machine's paths, for one of its repositories.
fn old_ctx(a: &About, repo: Option<&Repo>) -> PathCtx {
    let mut c = a.paths.clone();
    if let Some(r) = repo {
        c.repo = r.path.clone();
        c.encoded = r.claude.clone();
        let sep = if c.os == "windows" { "\\" } else { "/" };
        c.project_dir = [a.claude_home.as_str(), "projects", &r.claude].join(sep);
    }
    c
}

/// The rest of `path` below `root`, in the old machine's way of writing.
fn below(path: &str, root: &str, windows: bool) -> Option<String> {
    let norm = |s: &str| {
        let s = if windows {
            s.replace('\\', "/")
        } else {
            s.to_owned()
        };
        s.trim_end_matches('/').to_owned()
    };
    let (p, r) = (norm(path), norm(root));
    if r.is_empty() {
        return None;
    }
    let starts = if windows {
        p.get(..r.len()).is_some_and(|h| h.eq_ignore_ascii_case(&r))
    } else {
        p.starts_with(&r)
    };
    let rest = starts.then(|| &p[r.len()..])?;
    match rest.strip_prefix('/') {
        Some(rest) => Some(rest.to_owned()),
        None if rest.is_empty() => Some(String::new()),
        None => None,
    }
}

/// Where a path of the old machine is on this one.
fn place(a: &About, here: &Here, path: &str) -> String {
    let windows = a.paths.os == "windows";
    let home = (a.paths.home.clone(), here.home.clone());
    let best = here
        .moved
        .iter()
        .map(|(o, n)| (o.clone(), n.clone()))
        .chain([home])
        .filter_map(|(o, n)| below(path, &o, windows).map(|rest| (o.len(), n, rest)))
        .max_by_key(|(len, ..)| *len);
    match best {
        Some((_, to, rest)) => text(
            &rest
                .split('/')
                .filter(|s| !s.is_empty())
                .fold(to, |p, s| p.join(s)),
        ),
        None => path.to_owned(),
    }
}

/// A repository, and what the person does about it.
#[derive(Debug, Clone, Serialize)]
pub struct RepoPlan {
    pub was: String,
    pub path: String,
    /// The folder is on this machine already.
    pub there: bool,
    pub origin: Option<String>,
    pub branch: Option<String>,
    pub commit: Option<String>,
    /// What a clone won't have, unless the backup has it (`work`).
    pub uncommitted: u32,
    pub unpushed: u32,
    pub work: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub id: String,
    pub about: About,
    pub files: usize,
    pub bytes: u64,
    /// Transcripts and memory files this machine doesn't have.
    pub new_files: usize,
    /// Ones that are here already.
    pub here_files: usize,
    pub repos: Vec<RepoPlan>,
    /// The data folder has something in it, and is set aside.
    pub aside: bool,
    /// Paths change: the user's folder or the system isn't the same.
    pub paths_change: bool,
    /// What can't be written here, and why.
    pub cant: Vec<(String, String)>,
}

/// Where each file of a backup goes.
enum Goes {
    /// To the data folder.
    Data(PathBuf),
    /// To a runtime's own folder, with the old paths of a repository.
    Runtime(PathBuf, Option<usize>),
    /// Work of a repository, kept in the data folder for the person.
    Work(PathBuf),
}

/// A relative path from a backup, if it stays inside its folder and this
/// system can write it. Anyone with the public half of the key can make a
/// backup file, so names aren't trusted.
fn safe(rel: &str) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for part in rel.split('/') {
        let bad = part.is_empty()
            || part == "."
            || part == ".."
            || part.contains('\0')
            || (cfg!(windows)
                && (part.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
                    || part.ends_with(['.', ' '])));
        if bad {
            bail!("this system can't write a file with that name");
        }
        out.push(part);
    }
    Ok(out)
}

fn goes(about: &About, here: &Here, name: &str) -> Result<Goes> {
    let (kind, rel) = name.split_once('/').unwrap_or((name, ""));
    Ok(match kind {
        "data" => Goes::Data(safe(rel)?),
        "db" if rel == "bus.db" => Goes::Data(PathBuf::from("bus.db")),
        "claude" => {
            let (folder, rest) = rel.split_once('/').unwrap_or((rel, ""));
            let n = about.repos.iter().position(|r| r.claude == folder);
            let folder = match n {
                Some(n) => here.ctx(&place(about, here, &about.repos[n].path)).encoded,
                None => folder.to_owned(),
            };
            let root = here.claude_home.join("projects").join(safe(&folder)?);
            Goes::Runtime(root.join(safe(rest)?), n)
        }
        "codex" => Goes::Runtime(here.codex_home.join(safe(rel)?), None),
        "work" => Goes::Work(Path::new("restored-work").join(safe(rel)?)),
        _ => bail!("this version of Aspen doesn't know what it is"),
    })
}

fn about(b: &Backup) -> Result<About> {
    serde_json::from_value(b.about.clone()).context("the backup doesn't say whose it is")
}

fn paths_change(a: &About, here: &Here) -> bool {
    let now = here.ctx("");
    a.paths.os != now.os
        || a.paths.home != now.home
        || a.paths.codex_home != now.codex_home
        || a.claude_home != text(&here.claude_home)
        || !here.moved.is_empty()
}

/// Whether the data folder has a node, or anything else worth keeping.
fn in_use(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|d| {
        d.flatten()
            .any(|e| !["node.lock", "aspen.log"].contains(&&*e.file_name().to_string_lossy()))
    })
}

pub fn plan(read: &Reader, id: &str, here: &Here) -> Result<Plan> {
    let b = read.backup(id)?;
    let a = about(&b)?;
    let (mut new_files, mut here_files, mut cant) = (0, 0, Vec::new());
    for name in b.files.keys() {
        match goes(&a, here, name) {
            Ok(Goes::Runtime(p, _)) if p.exists() => here_files += 1,
            Ok(Goes::Runtime(..)) => new_files += 1,
            Ok(_) => {}
            Err(e) => cant.push((name.clone(), format!("{e:#}"))),
        }
    }
    let repos = a
        .repos
        .iter()
        .filter(|r| !r.gone)
        .map(|r| {
            let path = place(&a, here, &r.path);
            RepoPlan {
                was: r.path.clone(),
                there: Path::new(&path).is_dir(),
                path,
                origin: r.origin.clone(),
                branch: r.branch.clone(),
                commit: r.commit.clone(),
                uncommitted: r.uncommitted,
                unpushed: r.unpushed,
                work: r.work.is_some(),
            }
        })
        .collect();
    Ok(Plan {
        id: id.to_owned(),
        files: b.files.len(),
        bytes: b.files.values().map(|e| e.size).sum(),
        new_files,
        here_files,
        repos,
        aside: in_use(&here.data_dir),
        paths_change: paths_change(&a, here),
        cant,
        about: a,
    })
}

/// Who the node is, and the meshes it's in, to ask whether its old machine
/// is still there. None for one that never joined a mesh.
pub fn member(
    read: &mut Reader,
    id: &str,
) -> Result<
    Option<(
        aspen_wire::identity::NodeIdentity,
        Vec<crate::mesh::MeshConfig>,
    )>,
> {
    let b = read.backup(id)?;
    let mut get = |name: &str| -> Result<Option<Vec<u8>>> {
        let Some(e) = b.files.get(name) else {
            return Ok(None);
        };
        let mut out = Vec::new();
        read.read(e, &mut out)?;
        Ok(Some(out))
    };
    let (Some(who), Some(mesh)) = (get("data/identity.json")?, get("data/mesh.json")?) else {
        return Ok(None);
    };
    let mut meshes = vec![serde_json::from_slice(&mesh).context("reading its mesh")?];
    for name in b.files.keys() {
        if name.starts_with("data/meshes/") && name.ends_with(".json") {
            if let Some(m) = get(name)?.and_then(|m| serde_json::from_slice(&m).ok()) {
                meshes.push(m);
            }
        }
    }
    let who = serde_json::from_slice(&who).context("reading its identity")?;
    Ok(Some((who, meshes)))
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Done {
    /// Transcripts and memory files written.
    pub written: usize,
    /// Ones this machine had already, the same or longer.
    pub had: usize,
    /// Ones that are here and read otherwise: these stay as they are.
    pub kept: Vec<PathBuf>,
    /// Where the folder that was here is now.
    pub aside: Option<PathBuf>,
    /// The repositories' uncommitted and unpushed work, if the backup has it.
    pub work: Option<PathBuf>,
    pub cant: Vec<(String, String)>,
}

/// Removed when it goes out of scope, unless it was put in its place.
struct Beside(PathBuf);

impl Drop for Beside {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn beside(dir: &Path, what: &str) -> Result<PathBuf> {
    let name = dir.file_name().context("the data folder has no name")?;
    Ok(dir.with_file_name(format!("{}.{what}", name.to_string_lossy())))
}

/// Bring the node back. No node runs on `here.data_dir`: the caller holds
/// its lock, or knows that it's free.
pub fn apply(read: &mut Reader, id: &str, here: &Here) -> Result<Done> {
    if std::env::var_os("ASPEN_DB_DIR").is_some_and(|v| !v.is_empty()) {
        bail!("ASPEN_DB_DIR is set, and a restore can't put the database there. Unset it, restore, then move bus.db");
    }
    let b = read.backup(id)?;
    let a = about(&b)?;
    let change = paths_change(&a, here);
    let new = beside(&here.data_dir, "restoring")?;
    // What an earlier try left.
    if new.exists() {
        std::fs::remove_dir_all(&new).with_context(|| format!("removing {}", new.display()))?;
    }
    private_dir(&new)?;
    let new = Beside(new);
    let (data, runtime) = (new.0.join("data"), new.0.join("runtime"));
    private_dir(&data)?;
    private_dir(&runtime)?;

    // 1. All of it, beside.
    let mut done = Done::default();
    let mut waiting: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (name, e) in &b.files {
        let to = match goes(&a, here, name) {
            Ok(g) => g,
            Err(err) => {
                done.cant.push((name.clone(), format!("{err:#}")));
                continue;
            }
        };
        match to {
            Goes::Data(rel) | Goes::Work(rel) => {
                write(read, name, e, &data.join(rel))?;
            }
            Goes::Runtime(to, repo) => {
                let n = waiting.len();
                let from = stage(read, &a, here, change, name, e, repo, &runtime, n)?;
                waiting.push((from, to));
            }
        }
    }
    let db = data.join("bus.db");
    if !db.is_file() {
        bail!("the backup has no database");
    }
    settle(&db, &data, &a, here).context("preparing the database")?;
    if here.new_keys {
        // Where its peers and relays are, for when it joins again.
        if data.join("mesh.json").is_file() && !data.join("root.key").exists() {
            std::fs::rename(data.join("mesh.json"), data.join(REJOIN))?;
        }
        for k in KEYS {
            let p = data.join(k);
            if p.is_dir() {
                std::fs::remove_dir_all(&p)?;
            } else if p.exists() {
                std::fs::remove_file(&p)?;
            }
        }
    }

    // 2. The runtimes' files.
    for (from, to) in waiting {
        match compare(&from, &to)? {
            Compared::Absent | Compared::Longer => {
                install(&from, &to)?;
                done.written += 1;
            }
            Compared::SameOrShorter => done.had += 1,
            Compared::Differs => done.kept.push(to),
        }
    }

    // 3. The data folder, last.
    if in_use(&here.data_dir) {
        let mut n = 0;
        let aside = loop {
            let what = match n {
                0 => "before-restore".to_owned(),
                n => format!("before-restore-{n}"),
            };
            let p = beside(&here.data_dir, &what)?;
            if !p.exists() {
                break p;
            }
            n += 1;
        };
        std::fs::rename(&here.data_dir, &aside)
            .with_context(|| format!("setting {} aside", here.data_dir.display()))?;
        done.aside = Some(aside);
    } else if here.data_dir.exists() {
        std::fs::remove_dir_all(&here.data_dir)?;
    }
    std::fs::rename(&data, &here.data_dir)
        .with_context(|| format!("putting {} in place", here.data_dir.display()))?;
    let work = here.data_dir.join("restored-work");
    done.work = work.is_dir().then_some(work);
    Ok(done)
}

/// A runtime's file with this machine's paths, in `dir` until it goes to
/// its place.
#[allow(clippy::too_many_arguments)]
fn stage(
    read: &mut Reader,
    a: &About,
    here: &Here,
    change: bool,
    name: &str,
    e: &Entry,
    repo: Option<usize>,
    dir: &Path,
    n: usize,
) -> Result<PathBuf> {
    let raw = dir.join(n.to_string());
    write(read, name, e, &raw)?;
    if !change {
        return Ok(raw);
    }
    let out = dir.join(format!("{n}.new"));
    let r = match repo {
        Some(n) => Some(&a.repos[n]),
        None => rollout_repo(a, &raw),
    };
    let (old, now) = (
        old_ctx(a, r),
        here.ctx(&r.map_or(String::new(), |r| place(a, here, &r.path))),
    );
    rewrite(&raw, &out, name, &old, &now)
        .with_context(|| format!("changing the paths in {name}"))?;
    std::fs::remove_file(&raw)?;
    stamp(&out, e)?;
    Ok(out)
}

/// The runtimes' files that a backup has and this machine doesn't.
pub fn gone(b: &Backup, a: &About, here: &Here) -> Vec<String> {
    b.files
        .keys()
        .filter(|n| matches!(goes(a, here, n), Ok(Goes::Runtime(p, _)) if !p.exists()))
        .cloned()
        .collect()
}

/// Put some of those back, while the node runs. `dir` is a folder for the
/// time it takes.
pub fn put(
    read: &mut Reader,
    b: &Backup,
    a: &About,
    here: &Here,
    names: &[String],
    dir: &Path,
) -> Result<usize> {
    let change = paths_change(a, here);
    let mut n = 0;
    for name in names {
        let (Some(e), Ok(Goes::Runtime(to, repo))) = (b.files.get(name), goes(a, here, name))
        else {
            continue;
        };
        if to.exists() {
            continue;
        }
        let from = stage(read, a, here, change, name, e, repo, dir, n)?;
        install(&from, &to)?;
        n += 1;
    }
    Ok(n)
}

fn private_dir(p: &Path) -> Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(p)
        .with_context(|| format!("making {}", p.display()))
}

/// One file of the backup, checked as it's written, for its owner only.
fn write(read: &mut Reader, name: &str, e: &Entry, to: &Path) -> Result<()> {
    if let Some(d) = to.parent() {
        private_dir(d)?;
    }
    let mut o = std::fs::File::options();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(if e.exec { 0o700 } else { 0o600 });
    }
    let mut f = o
        .open(to)
        .with_context(|| format!("writing {}", to.display()))?;
    read.read(e, &mut f)
        .with_context(|| format!("restoring {name}"))?;
    f.flush()?;
    f.sync_all()?;
    drop(f);
    stamp(to, e)
}

fn stamp(p: &Path, e: &Entry) -> Result<()> {
    if e.modified > 0.0 {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(e.modified);
        let f = std::fs::File::options().write(true).open(p)?;
        let _ = f.set_modified(t);
    }
    Ok(())
}

/// The repository a Codex session ran in.
fn rollout_repo<'a>(a: &'a About, p: &Path) -> Option<&'a Repo> {
    let cwd = aspen_codex::store::read_meta(p)?.cwd;
    let cwd = cwd.to_string_lossy();
    let windows = a.paths.os == "windows";
    a.repos
        .iter()
        .filter(|r| below(&cwd, &r.path, windows).is_some())
        .max_by_key(|r| r.path.len())
}

/// The old machine's paths, as this one writes them.
fn rewrite(from: &Path, to: &Path, name: &str, old: &PathCtx, now: &PathCtx) -> Result<()> {
    let f = |s: &str| localize_str(&canonicalize_str(s, old), now);
    let ext = name.rsplit('.').next().unwrap_or("");
    match ext {
        "jsonl" => rewrite_lines(from, to, &f)?,
        "md" | "txt" | "json" | "toml" | "yml" | "yaml" | "csv" | "log" => {
            std::fs::write(to, rewrite_text_bytes(&std::fs::read(from)?, &f))?;
        }
        _ => {
            std::fs::copy(from, to)?;
        }
    }
    Ok(())
}

/// Change the paths in a transcript, a line at a time. A line without one
/// that changes stays as it was written, to the byte.
fn rewrite_lines(from: &Path, to: &Path, f: &dyn Fn(&str) -> String) -> Result<()> {
    let mut r = BufReader::new(std::fs::File::open(from)?);
    let mut w = std::io::BufWriter::new(std::fs::File::create(to)?);
    let mut line = Vec::new();
    while r.read_until(b'\n', &mut line)? > 0 {
        let had: Option<serde_json::Value> = serde_json::from_slice(&line).ok();
        match had.map(|v| (crate::migrate::map_value(&v, f), v)) {
            Some((new, old)) if new != old => {
                serde_json::to_writer(&mut w, &new)?;
                if line.ends_with(b"\n") {
                    w.write_all(b"\n")?;
                }
            }
            _ => w.write_all(&line)?,
        }
        line.clear();
    }
    w.flush()?;
    Ok(())
}

/// What's in a file's place, beside the one that would go there.
#[derive(Debug, PartialEq)]
enum Compared {
    Absent,
    /// The backup's starts with all of it, and goes on.
    Longer,
    SameOrShorter,
    Differs,
}

fn compare(from: &Path, there: &Path) -> Result<Compared> {
    let b = match std::fs::File::open(there) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Compared::Absent),
        Err(e) => return Err(e).with_context(|| format!("reading {}", there.display())),
    };
    let a = std::fs::File::open(from)?;
    let (na, nb) = (a.metadata()?.len(), b.metadata()?.len());
    let mut left = na.min(nb);
    let (mut a, mut b) = (BufReader::new(a), BufReader::new(b));
    let (mut x, mut y) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    while left > 0 {
        let n = left.min(1 << 16) as usize;
        a.read_exact(&mut x[..n])?;
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(Compared::Differs);
        }
        left -= n as u64;
    }
    Ok(if na > nb {
        Compared::Longer
    } else {
        Compared::SameOrShorter
    })
}

/// Put a file in its place in one step, from another disk too.
fn install(from: &Path, to: &Path) -> Result<()> {
    if let Some(d) = to.parent() {
        private_dir(d)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let name = to.file_name().context("a file without a name")?;
    let part = to.with_file_name(format!("{}.aspen-part", name.to_string_lossy()));
    let modified = std::fs::metadata(from)?.modified()?;
    let copied = (|| {
        std::fs::copy(from, &part)?;
        let f = std::fs::File::options().write(true).open(&part)?;
        f.set_modified(modified)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&part, to)
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    copied.with_context(|| format!("writing {}", to.display()))
}

/// The columns that name a folder on the machine.
const PATHS: &[(&str, &str)] = &[
    ("agents", "repo"),
    ("repos", "path"),
    ("adoptions", "repo"),
    ("seen_sessions", "repo"),
    ("repo_meshes", "path"),
    ("served_roots", "path"),
    ("memory_base", "repo"),
];

/// The database, for this machine: agents stopped, and folders where they
/// are here.
fn settle(db: &Path, data: &Path, a: &About, here: &Here) -> Result<()> {
    // An older version's database gets its new columns first.
    drop(crate::store::BusStore::open(db)?);
    let c = rusqlite::Connection::open(db)?;
    c.execute("UPDATE agents SET live = 0", [])?;
    if paths_change(a, here) {
        let tx = c.unchecked_transaction()?;
        for (table, col) in PATHS {
            let olds: Vec<String> = tx
                .prepare(&format!("SELECT DISTINCT {col} FROM {table}"))?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for old in olds {
                let new = place(a, here, &old);
                if new != old {
                    tx.execute(
                        &format!("UPDATE OR REPLACE {table} SET {col} = ?2 WHERE {col} = ?1"),
                        [&old, &new],
                    )?;
                }
            }
        }
        tx.commit()?;
        // The repositories whose hooks and servers the person looked at.
        let trusted = data.join("trusted-repos.json");
        if let Ok(b) = std::fs::read(&trusted) {
            if let Ok(v) = serde_json::from_slice::<Vec<String>>(&b) {
                let v: Vec<String> = v.iter().map(|p| place(a, here, p)).collect();
                aspen_core::wholefile::write_private(&trusted, serde_json::to_vec(&v)?)?;
            }
        }
    }
    // One file, without a log beside it, before it's moved.
    c.pragma_update(None, "journal_mode", "DELETE")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::Agent;
    use crate::backup_store::{Sent, Writer};
    use crate::store::BusStore;
    use aspen_wire::recovery::RecoveryKey;

    const SLUG: &str = "-home-ana-src-app";
    const LINE: &str = r#"{"cwd":"/home/ana/src/app","text":"see /home/ana/notes.md"}"#;

    struct Rig {
        t: tempfile::TempDir,
        key: String,
        dir: PathBuf,
    }

    impl Rig {
        /// A backup of a node on Ana's Linux machine.
        fn new() -> Self {
            let t = tempfile::tempdir().unwrap();
            let src = t.path().join("src");
            std::fs::create_dir_all(&src).unwrap();
            let db = src.join("bus.db");
            let store = BusStore::open(&db).unwrap();
            store
                .add_repo(Path::new("/home/ana/src/app"), None)
                .unwrap();
            store.add_repo(Path::new("/opt/tool"), None).unwrap();
            let copy = src.join("copy.db");
            store.copy_to(&copy, &[]).unwrap();
            let repo = |path: &str, claude: &str| Repo {
                path: path.into(),
                claude: claude.into(),
                git: true,
                origin: Some("https://example.com/app.git".into()),
                ..Default::default()
            };
            let about = About {
                node: "a".into(),
                node_key: vec![1; 32],
                at: 1.0,
                aspen: "0".into(),
                paths: PathCtx {
                    os: "unix".into(),
                    home: "/home/ana".into(),
                    tmp: "/tmp".into(),
                    codex_home: "/home/ana/.codex".into(),
                    ..Default::default()
                },
                claude_home: "/home/ana/.claude".into(),
                data_dir: "/home/ana/.aspen".into(),
                roots: vec!["m".into()],
                repos: vec![
                    repo("/home/ana/src/app", SLUG),
                    repo("/opt/tool", "-opt-tool"),
                ],
                agents: vec![Agent {
                    name: "one@app".into(),
                    repo: "/home/ana/src/app".into(),
                    harness: aspen_core::Harness::Claude,
                    session: Some("s1".into()),
                }],
                missing: vec![],
                theirs: vec![],
            };
            let key = RecoveryKey::create();
            let dir = t.path().join("to");
            std::fs::create_dir_all(&dir).unwrap();
            let mut sent = Sent::default();
            let mut w = Writer::new(&dir, "1", key.public(), &mut sent).unwrap();
            w.file("db/bus.db", &copy).unwrap();
            for (name, body) in [
                ("data/../../out".to_owned(), "bad".to_owned()),
                ("data/identity.json".into(), "id".into()),
                ("data/root.key".into(), "root".into()),
                (
                    "data/trusted-repos.json".into(),
                    r#"["/home/ana/src/app"]"#.into(),
                ),
                (format!("claude/{SLUG}/s1.jsonl"), format!("{LINE}\n")),
                (
                    format!("claude/{SLUG}/s1/subagents/x.jsonl"),
                    format!("{LINE}\n"),
                ),
                ("work/0/changes.patch".into(), "p".into()),
            ] {
                w.bytes(&name, body.as_bytes(), 1_700_000_000.0).unwrap();
            }
            w.finish(serde_json::to_value(&about).unwrap(), None)
                .unwrap();
            Self {
                key: key.text(),
                dir,
                t,
            }
        }
        fn read(&self) -> Reader {
            Reader::new(&self.dir, RecoveryKey::parse(&self.key).unwrap())
        }
        /// A machine where the user's folder is `home`; its files are kept
        /// under the test's own folder.
        fn here(&self, home: &str) -> Here {
            let at = self.t.path().join("new");
            Here {
                data_dir: at.join(".aspen"),
                claude_home: at.join(".claude"),
                codex_home: at.join(".codex"),
                home: PathBuf::from(home),
                new_keys: false,
                moved: Moved::new(),
            }
        }
    }

    fn slurp(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
    }

    #[cfg(unix)]
    #[test]
    fn a_wiped_machine_gets_its_node_back() {
        let r = Rig::new();
        let here = r.here("/home/ana");
        let p = plan(&r.read(), "1", &here).unwrap();
        assert_eq!((p.new_files, p.here_files, p.aside), (2, 0, false));
        assert_eq!(p.cant.len(), 1, "{:?}", p.cant);
        assert_eq!(p.repos[0].path, "/home/ana/src/app");

        let d = apply(&mut r.read(), "1", &here).unwrap();
        assert_eq!((d.written, d.had, d.kept.len()), (2, 0, 0));
        assert_eq!(slurp(&here.data_dir.join("root.key")), "root");
        assert_eq!(slurp(&d.work.unwrap().join("0/changes.patch")), "p");
        assert!(!r.t.path().join("new/out").exists() && !r.t.path().join("out").exists());
        let project = here.claude_home.join("projects").join(SLUG);
        assert_eq!(
            slurp(&project.join("s1/subagents/x.jsonl")),
            format!("{LINE}\n")
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&here.data_dir.join("root.key")), 0o600);
        assert_eq!(mode(&here.data_dir), 0o700);

        // Again, after the agent went on: its transcript stays longer, one
        // that was cut gets its end back, and one that reads otherwise stays.
        let s1 = project.join("s1.jsonl");
        std::fs::write(&s1, format!("{LINE}\nmore\n")).unwrap();
        std::fs::write(project.join("s1/subagents/x.jsonl"), &LINE[..5]).unwrap();
        let d = apply(&mut r.read(), "1", &here).unwrap();
        assert_eq!((d.written, d.had, d.kept.len()), (1, 1, 0));
        assert_eq!(slurp(&s1), format!("{LINE}\nmore\n"));
        assert_eq!(
            slurp(&project.join("s1/subagents/x.jsonl")),
            format!("{LINE}\n")
        );
        assert_eq!(slurp(&d.aside.unwrap().join("root.key")), "root");
        std::fs::write(&s1, "other").unwrap();
        let d = apply(&mut r.read(), "1", &here).unwrap();
        assert_eq!(d.kept, std::slice::from_ref(&s1));
        assert_eq!(slurp(&s1), "other");
        assert!(d.aside.unwrap().ends_with(".aspen.before-restore-1"));
        assert!(!r.t.path().join("new/.aspen.restoring").exists());
    }

    #[cfg(unix)]
    #[test]
    fn another_users_folder_changes_the_paths() {
        let r = Rig::new();
        let mut here = r.here("/Users/ana");
        here.moved
            .insert("/opt/tool".into(), "/Users/ana/tool".into());
        let p = plan(&r.read(), "1", &here).unwrap();
        assert!(p.paths_change);
        assert_eq!(p.repos[0].path, "/Users/ana/src/app");
        assert_eq!(p.repos[1].path, "/Users/ana/tool");
        apply(&mut r.read(), "1", &here).unwrap();
        let s1 = here
            .claude_home
            .join("projects/-Users-ana-src-app/s1.jsonl");
        assert_eq!(slurp(&s1), LINE.replace("/home/ana", "/Users/ana") + "\n");
        let store = BusStore::open(&here.data_dir.join("bus.db")).unwrap();
        let mut repos: Vec<String> = store
            .repos()
            .unwrap()
            .iter()
            .map(|r| text(&r.path))
            .collect();
        repos.sort();
        assert_eq!(repos, ["/Users/ana/src/app", "/Users/ana/tool"]);
        assert_eq!(
            slurp(&here.data_dir.join("trusted-repos.json")),
            r#"["/Users/ana/src/app"]"#
        );
    }

    #[test]
    fn a_damaged_backup_changes_nothing() {
        let r = Rig::new();
        let here = r.here("/home/ana");
        std::fs::create_dir_all(&here.data_dir).unwrap();
        std::fs::write(here.data_dir.join("identity.json"), "mine").unwrap();
        let pack = std::fs::read_dir(r.dir.join("packs"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut b = std::fs::read(&pack).unwrap();
        // The last piece in it: everything before it has been read by then.
        let n = b.len() - 1;
        b[n] ^= 1;
        std::fs::write(&pack, b).unwrap();
        let e = apply(&mut r.read(), "1", &here).unwrap_err();
        assert!(format!("{e:#}").contains("damaged"), "{e:#}");
        assert_eq!(slurp(&here.data_dir.join("identity.json")), "mine");
        assert!(!here.claude_home.exists());
        assert!(!r.t.path().join("new/.aspen.restoring").exists());
        let other = Reader::new(&r.dir, RecoveryKey::create());
        assert!(plan(&other, "1", &here).is_err());
    }

    #[test]
    fn paths_from_windows_have_a_place_here() {
        let on = |p: &str, root: &str| below(p, root, true);
        assert_eq!(
            on(r"C:\Users\Ana\src\x", r"c:\users\ana").as_deref(),
            Some("src/x")
        );
        assert_eq!(on(r"C:\Users\Anab", r"C:\Users\Ana"), None);
        assert_eq!(on(r"C:\Users\Ana", r"C:\Users\Ana\").as_deref(), Some(""));
        assert_eq!(below("/home/ana2/x", "/home/ana", false), None);
        for bad in ["", "..", "a/../b", "/a", "a//b"] {
            assert!(safe(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_stolen_machines_keys_stay_behind() {
        let r = Rig::new();
        let mut here = r.here("/home/ana");
        here.new_keys = true;
        apply(&mut r.read(), "1", &here).unwrap();
        for f in ["identity.json", "root.key"] {
            assert!(!here.data_dir.join(f).exists(), "{f}");
        }
        assert!(here.data_dir.join("bus.db").is_file());
    }
}
