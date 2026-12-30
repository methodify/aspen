//! Project files (PROPOSALS-2026-11-A §A-5, as designed in §5).
//!
//! A small shared space per project. The **manifest** (`project_files`)
//! maps each path to an entry: the content's sha256, who wrote it, where,
//! when, the revisions it descends from and the last few versions. It is
//! synced by digest like boards. The content lives in **blobs**
//! (`<data>/blobs/<sha>`), fetched in pieces from a peer that has them.
//!
//! On a node with a member of the project, the files are also a real
//! **folder**, `<data>/projects/<id>/`, linked into each local member's repo
//! as `.aspen/projects/<slug>` (kept out of git by `.git/info/exclude`).
//! Agents use their own file tools there, so the folder is scanned every
//! few seconds: a change made there becomes a version, and a version made
//! elsewhere is written there.
//!
//! Two writes to one path made apart are both kept: the later takes the
//! name, the other becomes `name (from @x).ext`. Every node decides the
//! same way, so they converge.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{anyhow, bail, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::node::{NodeInner, TurnState};
use crate::store::Board;

/// The most a project's files may hold (current versions).
pub const MAX_PROJECT_BYTES: u64 = 64 * 1024 * 1024;
/// Versions of a path kept for restore.
const HISTORY: usize = 10;
/// Revisions an entry remembers descending from.
pub(crate) const ANCESTORS: usize = 32;
/// One piece of a blob over the mesh.
pub const PIECE: u64 = 1024 * 1024;
const TICK_SECS: u64 = 3;
/// Lines one waiting files notice lists before "and more".
const NOTICE_LINES: usize = 30;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileVersion {
    pub sha: String,
    pub size: u64,
    pub by: String,
    pub at: f64,
}

/// One path's entry in a project's manifest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileEntry {
    pub project: String,
    pub path: String,
    /// This revision's id (a write makes a new one).
    pub rev: String,
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub size: u64,
    /// An agent's address, `operator`, or `(folder on <node>)`.
    #[serde(default)]
    pub by: String,
    /// The node it was written on (where its blob is sure to be).
    #[serde(default)]
    pub node: String,
    pub at: f64,
    /// Who wrote it: person, console, and node (PROPOSALS-2026-12-I
    /// Part 2 §5.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_by: Option<crate::caller::By>,
    /// The revisions this one descends from, newest first.
    #[serde(default)]
    pub ancestors: Vec<String>,
    /// Earlier contents of the path, newest first.
    #[serde(default)]
    pub history: Vec<FileVersion>,
    /// Kept beside another write made apart from it (*both kept*).
    #[serde(default)]
    pub conflict: bool,
    #[serde(default)]
    pub deleted: bool,
}

// ------------------------------------------------------------------ merge

/// Where the losing side of a write made apart is kept:
/// `specs/api.md` by `arch@nl` → `specs/api (from @arch).md`.
pub fn conflict_path(path: &str, by: &str, node: &str) -> String {
    let who = if by.starts_with('(') || by.is_empty() {
        node.to_owned()
    } else {
        format!("@{}", crate::addr::bare(by))
    };
    let (dir, file) = match path.rfind('/') {
        Some(i) => (&path[..=i], &path[i + 1..]),
        None => ("", path),
    };
    match file.rfind('.') {
        Some(i) if i > 0 => format!("{dir}{} (from {who}){}", &file[..i], &file[i..]),
        _ => format!("{dir}{file} (from {who})"),
    }
}

fn conflict_copy(e: &FileEntry) -> FileEntry {
    FileEntry {
        path: conflict_path(&e.path, &e.by, &e.node),
        rev: format!("{}~both", e.rev),
        ancestors: Vec::new(),
        history: Vec::new(),
        conflict: true,
        ..e.clone()
    }
}

/// Merge an entry from a peer over the one held: the entries to write
/// (none, the incoming one, and/or a both-kept copy). Pure, and the same
/// on every node.
pub fn merge_entry(local: Option<&FileEntry>, inc: &FileEntry) -> Vec<FileEntry> {
    let Some(l) = local else {
        return vec![inc.clone()];
    };
    if l.rev == inc.rev || l.ancestors.contains(&inc.rev) {
        return Vec::new();
    }
    if inc.ancestors.contains(&l.rev) {
        return vec![inc.clone()];
    }
    // Written apart: the later (at, rev) takes the name.
    let inc_wins = match inc.at.partial_cmp(&l.at) {
        Some(std::cmp::Ordering::Greater) => true,
        Some(std::cmp::Ordering::Less) => false,
        _ => inc.rev > l.rev,
    };
    let (win, lose) = if inc_wins { (inc, l) } else { (l, inc) };
    let mut out = Vec::new();
    if inc_wins {
        out.push(inc.clone());
    }
    // A deletion that lost needs no copy; nor does the same content.
    if !lose.deleted && !(!win.deleted && win.sha == lose.sha) {
        out.push(conflict_copy(lose));
    }
    out
}

// ------------------------------------------------------------------ paths

/// A project-relative path, cleaned: forward slashes, no empty, `.` or
/// `..` parts, no drive or root.
pub fn clean_path(p: &str) -> Result<String> {
    let p = p.trim().replace('\\', "/");
    let mut parts = Vec::new();
    for part in p.split('/') {
        match part {
            "" | "." => continue,
            ".." => bail!("a project path cannot climb out (`..`)"),
            x if x.contains(':') => bail!("a project path is relative (no drive)"),
            x => parts.push(x),
        }
    }
    if parts.is_empty() {
        bail!("an empty path");
    }
    if parts.contains(&".git") {
        bail!("`.git` is not a project path");
    }
    Ok(parts.join("/"))
}

/// Files a folder scan leaves alone: editors' droppings and Aspen's own
/// temporary files.
fn ignored(name: &str) -> bool {
    name.starts_with(".#")
        || name.starts_with("~$")
        || name.starts_with(".aspen-tmp-")
        || name.ends_with('~')
        || name.ends_with(".swp")
        || name.ends_with(".swx")
        || name.ends_with(".tmp")
        || name == "4913"
        || name == ".DS_Store"
        || name == "Thumbs.db"
        || name == "desktop.ini"
        || name == ".git"
}

// ------------------------------------------------------------------ blobs

fn blobs_dir(inner: &NodeInner) -> Result<PathBuf> {
    Ok(inner
        .data_dir
        .as_deref()
        .ok_or_else(|| anyhow!("this node keeps no data directory"))?
        .join("blobs"))
}

fn blob_path(inner: &NodeInner, sha: &str) -> Result<PathBuf> {
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("not a blob id");
    }
    Ok(blobs_dir(inner)?.join(&sha[..2]).join(sha))
}

/// Delete the blobs among `shas` that no file entry here still uses
/// (after a project's copy is deleted, Proposal J §4.5). Returns how many
/// went.
pub fn drop_unused_blobs(inner: &NodeInner, shas: &[String]) -> usize {
    if shas.is_empty() {
        return 0;
    }
    let used: std::collections::HashSet<String> = inner
        .store
        .file_entries(None)
        .unwrap_or_default()
        .into_iter()
        .map(|e| e.sha)
        .chain(crate::library::blobs(inner).into_iter().map(|(_, s, _)| s))
        .collect();
    shas.iter()
        .filter(|s| !used.contains(*s))
        .filter(|s| blob_path(inner, s).is_ok_and(|p| std::fs::remove_file(p).is_ok()))
        .count()
}

pub fn has_blob(inner: &NodeInner, sha: &str) -> bool {
    blob_path(inner, sha).map(|p| p.is_file()).unwrap_or(false)
}

pub fn read_blob(inner: &NodeInner, sha: &str) -> Result<Vec<u8>> {
    Ok(std::fs::read(blob_path(inner, sha)?)?)
}

pub fn sha_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or_else(|| anyhow!("no parent"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".aspen-tmp-{}", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, bytes)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

pub fn store_blob(inner: &NodeInner, bytes: &[u8]) -> Result<String> {
    let sha = sha_of(bytes);
    let p = blob_path(inner, &sha)?;
    if !p.is_file() {
        write_atomic(&p, bytes)?;
    }
    Ok(sha)
}

/// Whether `project` has blob `sha` here: its bytes were written to the
/// project on this node or fetched for it, and are on disk. The only blobs
/// served or read for that project.
///
/// A file entry naming a sha is not enough: any member may write an entry,
/// and one who knows the sha of another project's file (from a project
/// they were on) could name it, so a node holding that file for the other
/// project would serve it here (found on the J6 rig). A pair is added only
/// when someone supplies the bytes for this project.
pub fn project_has_blob(inner: &NodeInner, project: &str, sha: &str) -> bool {
    inner.store.is_project_blob(project, sha) && has_blob(inner, sha)
}

/// Read blob `sha` for `project`: refused unless the project has it here
/// (see [`project_has_blob`]).
pub fn read_project_blob(inner: &NodeInner, project: &str, sha: &str) -> Result<Vec<u8>> {
    if !project_has_blob(inner, project, sha) {
        bail!("no blob {sha} for that project here");
    }
    read_blob(inner, sha)
}

/// One piece of a blob, for a peer (`project_blob`). The caller has
/// checked that the asker may have it.
pub fn blob_piece(inner: &NodeInner, sha: &str, offset: u64) -> Result<Value> {
    use std::io::{Read, Seek, SeekFrom};
    let p = blob_path(inner, sha)?;
    let mut f = std::fs::File::open(&p).map_err(|_| anyhow!("no blob {sha} here"))?;
    let size = f.metadata()?.len();
    f.seek(SeekFrom::Start(offset.min(size)))?;
    let mut buf = vec![0u8; PIECE.min(size.saturating_sub(offset)) as usize];
    f.read_exact(&mut buf)?;
    Ok(json!({
        "size": size,
        "data": base64::engine::general_purpose::STANDARD.encode(&buf),
    }))
}

fn fetching() -> &'static Mutex<HashSet<String>> {
    static F: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    F.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Make sure a blob is here, pulling it from a peer if not: the writer's
/// node first (`hint`), then every reachable peer.
/// Fetch a blob of `project` from a peer: the writer's node first, then
/// any. The peer serves it only when a file of that project has it and
/// this node may read the project (Proposal J §4.3).
pub async fn fetch_blob(
    inner: &Arc<NodeInner>,
    project: &str,
    sha: &str,
    hint: Option<&str>,
) -> Result<()> {
    if project_has_blob(inner, project, sha) {
        return Ok(());
    }
    let mesh = inner
        .mesh()
        .ok_or_else(|| anyhow!("not here, and this node is in no mesh"))?;
    if !fetching().lock().unwrap().insert(sha.to_owned()) {
        bail!("already being fetched");
    }
    struct Done<'a>(&'a str);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            fetching().lock().unwrap().remove(self.0);
        }
    }
    let _done = Done(sha);
    let me = mesh.identity.node.clone();
    let mut peers: Vec<String> = Vec::new();
    if let Some(h) = hint.filter(|h| *h != me && !h.is_empty()) {
        peers.push(h.to_owned());
    }
    for p in mesh.peers_serving("blobs") {
        if !peers.contains(&p.cert.node) {
            peers.push(p.cert.node.clone());
        }
    }
    let mut last = anyhow!("no reachable peer");
    for peer in peers.into_iter().filter(|p| mesh.link_up(p)) {
        let mut buf: Vec<u8> = Vec::new();
        let ok = loop {
            let r = mesh
                .api_call(
                    &peer,
                    "project_blob",
                    "",
                    json!({ "project": project, "sha": sha, "offset": buf.len() }),
                    std::time::Duration::from_secs(60),
                )
                .await;
            let v = match r {
                Ok(v) => v,
                Err(e) => {
                    last = e;
                    break false;
                }
            };
            let size = v.get("size").and_then(|s| s.as_u64()).unwrap_or(0);
            let data = v
                .get("data")
                .and_then(|d| d.as_str())
                .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
                .unwrap_or_default();
            if data.is_empty() && (buf.len() as u64) < size {
                last = anyhow!("an empty piece from {peer}");
                break false;
            }
            buf.extend_from_slice(&data);
            if buf.len() as u64 >= size {
                break true;
            }
        };
        if ok {
            if sha_of(&buf) != sha {
                last = anyhow!("{peer} sent a blob that does not match");
                continue;
            }
            store_blob(inner, &buf)?;
            inner.store.add_project_blob(project, sha)?;
            return Ok(());
        }
    }
    Err(last)
}

// ------------------------------------------------------------- projects

fn self_node(inner: &NodeInner) -> String {
    inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_else(|| "this node".into())
}

fn board(inner: &NodeInner, id: &str) -> Option<Board> {
    inner
        .store
        .boards(false)
        .ok()?
        .into_iter()
        .find(|b| b.id == id)
}

fn status(b: &Board) -> &str {
    b.status
        .as_ref()
        .and_then(|s| s.as_str())
        .unwrap_or("active")
}

/// A project's folder name in repos: its name made path-safe, the id's
/// head added when two projects would share one.
pub fn slugs(boards: &[Board]) -> HashMap<String, String> {
    let slug = |name: &str, id: &str| {
        let mut s = String::new();
        for c in name.to_lowercase().chars() {
            if c.is_alphanumeric() {
                s.push(c);
            } else if !s.ends_with('-') && !s.is_empty() {
                s.push('-');
            }
        }
        let s = s.trim_end_matches('-').to_owned();
        if s.is_empty() {
            id.chars().take(8).collect()
        } else {
            s
        }
    };
    let mut live: Vec<&Board> = boards.iter().filter(|b| !b.deleted).collect();
    live.sort_by(|a, b| a.id.cmp(&b.id));
    let mut taken: HashMap<String, usize> = HashMap::new();
    for b in &live {
        *taken.entry(slug(&b.name, &b.id)).or_default() += 1;
    }
    live.iter()
        .map(|b| {
            let s = slug(&b.name, &b.id);
            let s = if taken.get(&s).copied().unwrap_or(0) > 1 {
                format!("{s}-{}", b.id.chars().take(6).collect::<String>())
            } else {
                s
            };
            (b.id.clone(), s)
        })
        .collect()
}

/// The project's members on this node (local keys).
fn local_members(inner: &Arc<NodeInner>, b: &Board, local: &BTreeSet<String>) -> Vec<String> {
    if b.deleted {
        return Vec::new();
    }
    crate::topology::board_panes(inner, b)
        .into_iter()
        .filter(|m| local.contains(m))
        .collect()
}

fn local_agents(inner: &NodeInner) -> BTreeMap<String, PathBuf> {
    inner
        .store
        .agents()
        .unwrap_or_default()
        .into_iter()
        .map(|a| (a.name, a.repo))
        .collect()
}

pub fn folder(inner: &NodeInner, id: &str) -> Option<PathBuf> {
    if id.is_empty() || id.contains(['/', '\\', '.']) {
        return None;
    }
    Some(inner.data_dir.as_deref()?.join("projects").join(id))
}

/// Where an agent finds a project's files: the link in its repo when the
/// node made one, else the node's folder.
pub fn folder_for(inner: &Arc<NodeInner>, agent: &str, b: &Board) -> Option<String> {
    let repo = local_agents(inner).get(agent).cloned()?;
    let slug = slugs(&inner.store.boards(false).unwrap_or_default())
        .get(&b.id)
        .cloned()?;
    let link = repo.join(".aspen").join("projects").join(&slug);
    let dir = folder(inner, &b.id)?;
    // A member told where its files are before the loop came round: make
    // its link now, so what it is told is where they are.
    if std::fs::symlink_metadata(&link).is_err()
        && crate::topology::board_panes(inner, b)
            .iter()
            .any(|m| m == agent)
        && std::fs::create_dir_all(&dir).is_ok()
        && std::fs::create_dir_all(link.parent()?).is_ok()
    {
        exclude_aspen(&repo);
        if let Err(e) = make_link(&dir, &link) {
            tracing::debug!(link = %link.display(), err = %e, "project link not made yet");
        }
    }
    if std::fs::symlink_metadata(&link).is_ok() {
        return Some(link.to_string_lossy().into_owned());
    }
    Some(dir.to_string_lossy().into_owned())
}

// ---------------------------------------------------------- linked folders

/// A folder on one node kept in sync with the project's files under a
/// prefix (PROPOSALS-2026-12-C): a SharePoint library synced by OneDrive,
/// for example.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Link {
    pub id: String,
    pub node: String,
    pub path: String,
    /// The project folder it fills: `sharepoint` → `sharepoint/…`.
    pub prefix: String,
    /// A delete made on the mesh deletes the file in the folder too. Off:
    /// it waits for the operator to confirm.
    #[serde(default)]
    pub mirror_deletes: bool,
    /// The most the linked files may hold, in MB.
    #[serde(default)]
    pub cap_mb: Option<u64>,
    /// What the folder is called in notices and the console.
    #[serde(default)]
    pub label: Option<String>,
}

/// The default size limit of a linked folder.
pub const LINK_CAP_MB: u64 = 2048;

impl Link {
    pub fn cap(&self) -> u64 {
        self.cap_mb
            .unwrap_or(LINK_CAP_MB)
            .max(1)
            .saturating_mul(1024 * 1024)
    }
    pub fn label(&self) -> String {
        self.label
            .clone()
            .filter(|l| !l.trim().is_empty())
            .unwrap_or_else(|| "linked folder".into())
    }
    /// The path inside the folder for a project path under the prefix.
    pub fn rel<'a>(&self, path: &'a str) -> Option<&'a str> {
        path.strip_prefix(self.prefix.as_str())?.strip_prefix('/')
    }
    /// Where this node keeps its approval of the link (`served_roots`).
    pub fn scope(&self, project: &str) -> String {
        format!("link:{project}:{}", self.id)
    }
}

/// A project's linked folders (the well-formed ones).
pub fn links(b: &Board) -> Vec<Link> {
    b.links
        .as_ref()
        .and_then(|v| serde_json::from_value::<Vec<Link>>(v.clone()).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|l| clean_path(&l.prefix).ok().as_deref() == Some(l.prefix.as_str()))
        .collect()
}

/// The link whose prefix holds a path, if any.
fn link_of<'a>(ls: &'a [Link], path: &str) -> Option<&'a Link> {
    ls.iter().find(|l| l.rel(path).is_some())
}

/// What a write would bring a project's (or a link's) files to.
fn check_cap(b: &Board, entries: &[FileEntry], path: &str, held: u64, add: u64) -> Result<()> {
    let ls = links(b);
    match link_of(&ls, path) {
        Some(l) => {
            let used: u64 = entries
                .iter()
                .filter(|e| !e.deleted && l.rel(&e.path).is_some())
                .map(|e| e.size)
                .sum();
            if used - held + add > l.cap() {
                bail!(
                    "the files of {} would pass {} MB",
                    l.label(),
                    l.cap() / (1024 * 1024)
                );
            }
        }
        None => {
            let used: u64 = entries
                .iter()
                .filter(|e| !e.deleted && link_of(&ls, &e.path).is_none())
                .map(|e| e.size)
                .sum();
            if used - held + add > MAX_PROJECT_BYTES {
                bail!(
                    "the project's files would pass {} MB",
                    MAX_PROJECT_BYTES / (1024 * 1024)
                );
            }
        }
    }
    Ok(())
}

/// What a node last found in its linked folders, for the console.
#[derive(Debug, Clone, Default, Serialize)]
pub struct LinkStatus {
    pub scanned_at: f64,
    pub error: Option<String>,
    pub files: usize,
    /// Cloud-only placeholders (OneDrive Files On-Demand): not read until
    /// someone asks.
    pub offline: Vec<String>,
    /// Over the link's size limit: left out.
    pub too_large: Vec<String>,
    /// Left out because the link's files are already at its limit.
    pub left_out: usize,
}

/// How many files each folder scan last left out for the size limit, so
/// the warning is said when the count changes, not every tick.
fn left_out_said() -> &'static Mutex<HashMap<String, usize>> {
    static S: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

fn link_status() -> &'static Mutex<HashMap<String, LinkStatus>> {
    static S: OnceLock<Mutex<HashMap<String, LinkStatus>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Is this link this node's to keep? Its node is this one, and this node
/// approved this very path (PROPOSALS-2026-12-C §C-4).
fn ours(inner: &NodeInner, project: &str, l: &Link) -> bool {
    l.node.eq_ignore_ascii_case(&self_node(inner))
        && inner
            .store
            .served_roots(&[l.scope(project)])
            .unwrap_or_default()
            .iter()
            .any(|(_, p)| *p == l.path)
}

/// The machine name OneDrive puts in its conflict copies
/// (`Report-LAPTOP-1.docx`).
fn machine_names() -> Vec<String> {
    let mut v = Vec::new();
    if let Ok(c) = std::env::var("COMPUTERNAME") {
        v.push(c.to_lowercase());
    }
    if let Ok(h) = std::fs::read_to_string("/etc/hostname") {
        v.push(h.trim().to_lowercase());
    }
    v.retain(|n| !n.is_empty());
    v
}

/// A name a linked folder leaves alone besides the usual: OneDrive's
/// conflict copies of this machine, LibreOffice locks.
fn link_ignored(name: &str, machines: &[String]) -> bool {
    if name.starts_with(".~lock.") {
        return true;
    }
    let stem = name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(name)
        .to_lowercase();
    machines
        .iter()
        .any(|m| stem.ends_with(&format!("-{m}")) || stem.contains(&format!("-{m}-")))
}

/// The links this node keeps, with their projects.
fn our_links(inner: &NodeInner) -> Vec<(Board, Link)> {
    inner
        .store
        .boards(false)
        .unwrap_or_default()
        .into_iter()
        .filter(|b| !b.deleted)
        .flat_map(|b| {
            let mine: Vec<Link> = links(&b)
                .into_iter()
                .filter(|l| ours(inner, &b.id, l))
                .collect();
            mine.into_iter().map(|l| (b.clone(), l)).collect::<Vec<_>>()
        })
        .collect()
}

/// Link a folder on this node into a project (§C-4): the folder must be
/// one this node can open, outside its own data, and not already linked.
/// This node records its approval; the project records the link.
pub fn link_add(inner: &Arc<NodeInner>, project: &str, spec: &Value) -> Result<Link> {
    let b = board(inner, project).ok_or_else(|| anyhow!("no project {project:?}"))?;
    let path = spec
        .get("path")
        .and_then(|p| p.as_str())
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| anyhow!("a linked folder needs its path"))?;
    let dir = std::path::Path::new(path);
    if !dir.is_absolute() {
        bail!("give the folder's full path");
    }
    if !dir.is_dir() {
        bail!("{path} is not a folder this node can open");
    }
    let canon = dunce::canonicalize(dir)?;
    if let Some(dd) = inner
        .data_dir
        .as_deref()
        .and_then(|d| dunce::canonicalize(d).ok())
    {
        if canon.starts_with(&dd) || dd.starts_with(&canon) {
            bail!("a linked folder cannot hold, or be inside, Aspen's own data");
        }
    }
    let path = canon.to_string_lossy().into_owned();
    let default_prefix = canon
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase().replace(' ', "-"))
        .unwrap_or_else(|| "linked".into());
    let prefix = clean_path(
        spec.get("prefix")
            .and_then(|p| p.as_str())
            .filter(|p| !p.trim().is_empty())
            .unwrap_or(&default_prefix),
    )?;
    let existing = links(&b);
    for l in &existing {
        if l.prefix == prefix
            || l.prefix.starts_with(&format!("{prefix}/"))
            || prefix.starts_with(&format!("{}/", l.prefix))
        {
            bail!("{prefix}/ overlaps the linked folder at {}/", l.prefix);
        }
        if l.node.eq_ignore_ascii_case(&self_node(inner)) && l.path == path {
            bail!("{path} is already linked to this project");
        }
    }
    let link = Link {
        id: uuid::Uuid::new_v4().simple().to_string()[..12].to_owned(),
        node: self_node(inner),
        path: path.clone(),
        prefix,
        mirror_deletes: spec
            .get("mirror_deletes")
            .and_then(|m| m.as_bool())
            .unwrap_or(false),
        cap_mb: spec.get("cap_mb").and_then(|c| c.as_u64()),
        label: spec
            .get("label")
            .and_then(|l| l.as_str())
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned),
    };
    inner.store.add_served_root(&link.scope(project), &path)?;
    let mut all = existing;
    all.push(link.clone());
    crate::boards::patch_and_notify(inner, &json!({ "id": project, "links": all }))?;
    wake();
    Ok(link)
}

/// Change a linked folder's settings on the node that keeps it. Only what
/// `spec` names changes: `mirror_deletes`, `label` (empty: none), `cap_mb`
/// (null: the default). The node, the path and the prefix are what the link
/// is, so they never change. Deletes that already wait go on waiting, except
/// the ones named in `delete_waiting`, which are carried out in the folder.
pub fn link_update(inner: &Arc<NodeInner>, project: &str, id: &str, spec: &Value) -> Result<Value> {
    let b = board(inner, project).ok_or_else(|| anyhow!("no project {project:?}"))?;
    let mut all = links(&b);
    let l = all
        .iter_mut()
        .find(|l| l.id == id)
        .ok_or_else(|| anyhow!("no linked folder {id}"))?;
    if !ours(inner, project, l) {
        bail!("this node does not keep that linked folder");
    }
    if let Some(m) = spec.get("mirror_deletes") {
        l.mirror_deletes = m
            .as_bool()
            .ok_or_else(|| anyhow!("mirror_deletes is true or false"))?;
    }
    if let Some(v) = spec.get("label") {
        l.label = v
            .as_str()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned);
    }
    if let Some(v) = spec.get("cap_mb") {
        let cap = match v {
            Value::Null => None,
            v => Some(
                v.as_u64()
                    .filter(|c| *c > 0)
                    .ok_or_else(|| anyhow!("the size limit is a whole number of MB, 1 or more"))?,
            ),
        };
        if cap != l.cap_mb {
            l.cap_mb = cap;
            // Below what it holds, no change to any file would be taken.
            let held: u64 = inner
                .store
                .file_entries(Some(project))?
                .iter()
                .filter(|e| !e.deleted && l.rel(&e.path).is_some())
                .map(|e| e.size)
                .sum();
            if held > l.cap() {
                bail!(
                    "the linked files already hold {} MB: give a size limit of at least that",
                    held.div_ceil(1024 * 1024)
                );
            }
        }
    }
    let l = l.clone();
    crate::boards::patch_and_notify(inner, &json!({ "id": project, "links": all }))?;
    // Only deletes that wait, so a name that isn't one deletes nothing.
    let waiting: HashSet<String> = inner
        .store
        .link_pending(&l.scope(project))?
        .into_iter()
        .map(|(p, _, _)| p)
        .collect();
    let mut failed = Vec::new();
    for rel in spec
        .get("delete_waiting")
        .and_then(|d| d.as_array())
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str())
        .filter(|p| waiting.contains(*p))
    {
        if let Err(e) = link_act(inner, project, id, "delete", Some(rel)) {
            failed.push(format!("{rel}: {e:#}"));
        }
    }
    wake();
    Ok(json!({ "link": l, "failed": failed }))
}

/// Delete a file from a synced folder. One that is already gone is fine;
/// one that can't be deleted (open in Office on Windows, for example) is an
/// error, and the caller keeps its record of it: without the record, the
/// next scan would take the file for a new one and put it back in the
/// project.
fn remove_synced(full: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(full) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Unlink a folder: the project stops syncing it. Its files stay, in the
/// folder and in the project.
pub fn link_remove(inner: &Arc<NodeInner>, project: &str, id: &str) -> Result<()> {
    let b = board(inner, project).ok_or_else(|| anyhow!("no project {project:?}"))?;
    let all = links(&b);
    let l = all
        .iter()
        .find(|l| l.id == id)
        .ok_or_else(|| anyhow!("no linked folder {id}"))?;
    let _ = inner.store.remove_served_root(&l.scope(project), &l.path);
    for (p, _, _) in inner
        .store
        .link_pending(&l.scope(project))
        .unwrap_or_default()
    {
        let _ = inner.store.set_link_pending(&l.scope(project), &p, None);
    }
    let rest: Vec<&Link> = all.iter().filter(|x| x.id != id).collect();
    crate::boards::patch_and_notify(inner, &json!({ "id": project, "links": rest }))?;
    link_status().lock().unwrap().remove(id);
    Ok(())
}

/// What this node knows of a project's links it keeps: status and the
/// deletes waiting for the operator.
pub fn link_report(inner: &Arc<NodeInner>, project: &str) -> Vec<Value> {
    let Some(b) = board(inner, project) else {
        return Vec::new();
    };
    links(&b)
        .into_iter()
        .filter(|l| l.node.eq_ignore_ascii_case(&self_node(inner)))
        .map(|l| {
            let approved = ours(inner, project, &l);
            let st = link_status().lock().unwrap().get(&l.id).cloned();
            let pending: Vec<Value> = inner
                .store
                .link_pending(&l.scope(project))
                .unwrap_or_default()
                .into_iter()
                .map(|(p, _, at)| json!({ "path": p, "at": at }))
                .collect();
            json!({
                "id": l.id,
                "approved": approved,
                // As this node holds them: a change made here takes a
                // moment to reach the project's copy on other nodes.
                "mirror_deletes": l.mirror_deletes,
                "label": l.label,
                "cap_mb": l.cap_mb,
                "status": st,
                "pending_deletes": pending,
            })
        })
        .collect()
}

/// The operator's answer about a linked folder (§C-3): `delete` (a delete
/// from the mesh, carried out in the folder), `keep` (the folder's copy
/// goes back into the project), `download` (fetch a cloud-only file),
/// `rescan`.
pub fn link_act(
    inner: &Arc<NodeInner>,
    project: &str,
    id: &str,
    action: &str,
    rel: Option<&str>,
) -> Result<Value> {
    let b = board(inner, project).ok_or_else(|| anyhow!("no project {project:?}"))?;
    let l = links(&b)
        .into_iter()
        .find(|l| l.id == id)
        .ok_or_else(|| anyhow!("no linked folder {id}"))?;
    if !ours(inner, project, &l) {
        bail!("this node does not keep that linked folder");
    }
    let scope = l.scope(project);
    let key = format!("{project}#{}", l.id);
    let dir = PathBuf::from(&l.path);
    let rel_path = |r: Option<&str>| -> Result<(String, PathBuf)> {
        let r = clean_path(r.ok_or_else(|| anyhow!("which file?"))?)?;
        let full = dir.join(&r);
        Ok((r, full))
    };
    match action {
        "delete" => {
            let (r, full) = rel_path(rel)?;
            remove_synced(&full).map_err(|e| anyhow!("{r} could not be deleted: {e}"))?;
            inner.store.set_disk_state(&key, &r, None)?;
            inner.store.set_link_pending(&scope, &r, None)?;
            prune_dirs(&dir, full.parent());
            Ok(json!({ "ok": true }))
        }
        "keep" => {
            let (r, full) = rel_path(rel)?;
            let bytes = std::fs::read(&full)?;
            inner.store.set_link_pending(&scope, &r, None)?;
            write(
                inner,
                project,
                &format!("{}/{r}", l.prefix),
                &bytes,
                "operator",
            )?;
            Ok(json!({ "ok": true }))
        }
        "download" => {
            let (_, full) = rel_path(rel)?;
            // Reading a placeholder makes the sync client download it.
            let n = std::fs::read(&full)?.len();
            wake();
            Ok(json!({ "ok": true, "bytes": n }))
        }
        "rescan" => {
            wake();
            Ok(json!({ "ok": true }))
        }
        other => bail!("unknown action {other:?}"),
    }
}

/// Is a file a cloud-only placeholder (reading it downloads it)?
#[allow(unused_variables)]
fn placeholder(md: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS
        md.file_attributes() & (0x0000_1000 | 0x0004_0000 | 0x0040_0000) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[allow(clippy::too_many_arguments)]
fn next_entry(
    inner: &NodeInner,
    project: &str,
    path: &str,
    cur: Option<&FileEntry>,
    sha: String,
    size: u64,
    by: &str,
    deleted: bool,
) -> FileEntry {
    let mut ancestors = Vec::new();
    let mut history = Vec::new();
    if let Some(c) = cur {
        ancestors.push(c.rev.clone());
        ancestors.extend(c.ancestors.iter().cloned());
        ancestors.truncate(ANCESTORS);
        history = c.history.clone();
        if !c.deleted {
            history.insert(
                0,
                FileVersion {
                    sha: c.sha.clone(),
                    size: c.size,
                    by: c.by.clone(),
                    at: c.at,
                },
            );
        }
        history.truncate(HISTORY);
    }
    FileEntry {
        project: project.to_owned(),
        path: path.to_owned(),
        rev: uuid::Uuid::new_v4().to_string(),
        sha,
        size,
        by: by.to_owned(),
        node: self_node(inner),
        at: inner.store.hlc_now(),
        edited_by: Some(crate::caller::by(inner)),
        ancestors,
        history,
        conflict: false,
        deleted,
    }
}

/// Write a file into a project, as `by`. Returns the new entry (or the
/// held one when the content is the same).
pub fn write(
    inner: &Arc<NodeInner>,
    project: &str,
    path: &str,
    bytes: &[u8],
    by: &str,
) -> Result<FileEntry> {
    let path = clean_path(path)?;
    let b = board(inner, project).ok_or_else(|| anyhow!("no project {project:?}"))?;
    crate::join::writable(&b)?;
    if status(&b) == "archived" {
        bail!("the project is archived (read-only)");
    }
    let entries = inner.store.file_entries(Some(project))?;
    let cur = entries.iter().find(|e| e.path == path).cloned();
    let held = cur
        .as_ref()
        .filter(|c| !c.deleted)
        .map(|c| c.size)
        .unwrap_or(0);
    check_cap(&b, &entries, &path, held, bytes.len() as u64)?;
    let sha = store_blob(inner, bytes)?;
    inner.store.add_project_blob(project, &sha)?;
    if let Some(c) = cur.as_ref().filter(|c| !c.deleted && c.sha == sha) {
        return Ok(c.clone());
    }
    let e = next_entry(
        inner,
        project,
        &path,
        cur.as_ref(),
        sha,
        bytes.len() as u64,
        by,
        false,
    );
    inner.store.put_file_entry(&e)?;
    changed(inner, std::slice::from_ref(&e));
    Ok(e)
}

/// Delete a path (a tombstone, so the delete travels).
pub fn delete(inner: &Arc<NodeInner>, project: &str, path: &str, by: &str) -> Result<()> {
    let path = clean_path(path)?;
    if let Some(b) = board(inner, project) {
        crate::join::writable(&b)?;
    }
    let cur = inner
        .store
        .file_entry(project, &path)?
        .filter(|c| !c.deleted)
        .ok_or_else(|| anyhow!("no file {path:?} in the project"))?;
    let e = next_entry(
        inner,
        project,
        &path,
        Some(&cur),
        String::new(),
        0,
        by,
        true,
    );
    inner.store.put_file_entry(&e)?;
    changed(inner, &[e]);
    Ok(())
}

/// Write a file as a backup has it (goback.rs), over the entry held. Its
/// content is here already. An archived project takes it too.
pub(crate) fn put_back(
    inner: &Arc<NodeInner>,
    was: &FileEntry,
    cur: Option<&FileEntry>,
    by: &crate::caller::By,
) -> Result<()> {
    let path = clean_path(&was.path)?;
    let mut e = next_entry(
        inner,
        &was.project,
        &path,
        cur.or(Some(was)),
        was.sha.clone(),
        was.size,
        "operator",
        false,
    );
    if cur.is_none() {
        e.history = was.history.clone();
    }
    e.edited_by = Some(by.clone());
    inner.store.put_file_entry(&e)?;
    changed(inner, &[e]);
    Ok(())
}

/// Keep a file of Aspen's own in a project, whatever state it's in.
pub(crate) fn keep(inner: &Arc<NodeInner>, project: &str, path: &str, bytes: &[u8]) -> Result<()> {
    let sha = store_blob(inner, bytes)?;
    inner.store.add_project_blob(project, &sha)?;
    let cur = inner.store.file_entry(project, path)?;
    if cur.as_ref().is_some_and(|c| !c.deleted && c.sha == sha) {
        return Ok(());
    }
    let size = bytes.len() as u64;
    let e = next_entry(
        inner,
        project,
        path,
        cur.as_ref(),
        sha,
        size,
        "operator",
        false,
    );
    inner.store.put_file_entry(&e)?;
    wake();
    Ok(())
}

/// Remove a file that was made since (goback.rs).
pub(crate) fn take_away(
    inner: &Arc<NodeInner>,
    cur: &FileEntry,
    by: &crate::caller::By,
) -> Result<()> {
    let (sha, gone) = (String::new(), true);
    let mut e = next_entry(
        inner,
        &cur.project,
        &cur.path,
        Some(cur),
        sha,
        0,
        "operator",
        gone,
    );
    e.edited_by = Some(by.clone());
    inner.store.put_file_entry(&e)?;
    changed(inner, &[e]);
    Ok(())
}

/// Read a path's content (or an earlier version's, by sha), fetching the
/// blob from a peer if this node lacks it.
pub async fn read(
    inner: &Arc<NodeInner>,
    project: &str,
    path: &str,
    version: Option<&str>,
) -> Result<(FileEntry, Vec<u8>)> {
    let path = clean_path(path)?;
    let e = inner
        .store
        .file_entry(project, &path)?
        .ok_or_else(|| anyhow!("no file {path:?} in the project"))?;
    let sha = match version {
        Some(v) => {
            if v != e.sha && !e.history.iter().any(|h| h.sha == v) {
                bail!("{path:?} has no version {v}");
            }
            v.to_owned()
        }
        None => {
            if e.deleted {
                bail!("{path:?} was deleted");
            }
            e.sha.clone()
        }
    };
    if !project_has_blob(inner, project, &sha) {
        fetch_blob(inner, project, &sha, Some(&e.node)).await?;
    }
    let bytes = read_project_blob(inner, project, &sha)?;
    Ok((e, bytes))
}

/// Merge an entry from a peer; returns whether the manifest changed.
pub fn merge_incoming(inner: &Arc<NodeInner>, inc: &FileEntry) -> bool {
    if clean_path(&inc.path).ok().as_deref() != Some(inc.path.as_str()) {
        return false;
    }
    inner.store.hlc_observe(inc.at);
    let cur = inner
        .store
        .file_entry(&inc.project, &inc.path)
        .ok()
        .flatten();
    let mut wrote = Vec::new();
    for o in merge_entry(cur.as_ref(), inc) {
        let held = inner.store.file_entry(&o.project, &o.path).ok().flatten();
        if held.as_ref() == Some(&o) {
            continue;
        }
        // A both-kept copy lands on a path of its own, unless something
        // else already sits there: then it merges like any write.
        let outs = if o.conflict && held.is_some() {
            merge_entry(held.as_ref(), &o)
        } else {
            vec![o]
        };
        for o in outs {
            if inner.store.put_file_entry(&o).is_ok() {
                wrote.push(o);
            }
        }
    }
    if wrote.is_empty() {
        return false;
    }
    changed(inner, &wrote);
    true
}

// ----------------------------------------------------------- the notice

fn who(by: &str) -> String {
    if by.starts_with('(') || by == "operator" {
        by.to_owned()
    } else {
        format!("@{}", crate::addr::bare(by))
    }
}

/// After the manifest changed: wake the loop (to write the folder), and
/// tell each local member except the writer, in one ambient digest that
/// grows while it waits.
fn changed(inner: &Arc<NodeInner>, entries: &[FileEntry]) {
    wake();
    let local: BTreeSet<String> = local_agents(inner).into_keys().collect();
    let mut by_project: BTreeMap<&str, Vec<&FileEntry>> = BTreeMap::new();
    for e in entries {
        by_project.entry(e.project.as_str()).or_default().push(e);
    }
    for (pid, es) in by_project {
        let Some(b) = board(inner, pid) else { continue };
        if status(&b) != "active" {
            continue;
        }
        let thread = format!("project:{pid}");
        let prefix = format!("[project files] \u{201c}{}\u{201d}", b.name);
        for m in local_members(inner, &b, &local) {
            let lines: Vec<(String, String)> = es
                .iter()
                .filter(|e| e.by != m)
                .map(|e| {
                    let what = if e.deleted {
                        " deleted"
                    } else if e.conflict {
                        " (both kept: written apart from the version at its name)"
                    } else {
                        ""
                    };
                    let w = who(&e.by);
                    let line = if w.starts_with('(') {
                        format!("- {}{what} {w}", e.path)
                    } else {
                        format!("- {}{what} ({w})", e.path)
                    };
                    (format!("- {} ", e.path), line)
                })
                .collect();
            if lines.is_empty() {
                continue;
            }
            match inner.store.pending_ambient(&m, &thread, &prefix) {
                Ok(Some((id, body))) => {
                    let mut body = body;
                    let have = body.lines().filter(|l| l.starts_with("- ")).count();
                    let mut n = have;
                    for (key, l) in lines {
                        // One line per path: a later change replaces it.
                        if body.lines().any(|x| x == l) {
                            continue;
                        }
                        if let Some(old) = body
                            .lines()
                            .find(|x| x.starts_with(&key))
                            .map(str::to_owned)
                        {
                            body = body.replacen(&old, &l, 1);
                            continue;
                        }
                        if n >= NOTICE_LINES {
                            if !body.ends_with("- and more") {
                                body.push_str("\n- and more");
                            }
                            break;
                        }
                        body.push('\n');
                        body.push_str(&l);
                        n += 1;
                    }
                    let _ = inner.store.set_message_body(id, &body);
                }
                _ => {
                    let at = folder_for(inner, &m, &b)
                        .map(|f| format!(" (in {f})"))
                        .unwrap_or_default();
                    let mut body = format!("{prefix} files changed{at}:");
                    for (_, l) in lines.into_iter().take(NOTICE_LINES) {
                        body.push('\n');
                        body.push_str(&l);
                    }
                    let display = format!("@{}", crate::addr::bare(&m));
                    if inner
                        .store
                        .insert_message(
                            "operator",
                            &m,
                            &display,
                            "ambient",
                            &body,
                            Some(&thread),
                            None,
                            None,
                        )
                        .is_ok()
                    {
                        inner.tick_delivery(&m);
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------- the loop

fn waker() -> &'static tokio::sync::Notify {
    static W: OnceLock<tokio::sync::Notify> = OnceLock::new();
    W.get_or_init(tokio::sync::Notify::new)
}

pub(crate) fn wake() {
    waker().notify_one();
}

/// Every few seconds (or at once after a write): fetch the blobs member
/// projects lack, scan and write their folders, keep the repo links.
pub fn spawn_loop(inner: Arc<NodeInner>) {
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        let mut n: u64 = 0;
        loop {
            let i = inner.clone();
            let wants = tokio::task::spawn_blocking(move || missing_blobs(&i))
                .await
                .unwrap_or_default();
            let more = wants.len() > 8;
            // Another eight each time, so files nobody online has don't keep
            // the rest waiting.
            let from = if more {
                (n as usize * 8) % wants.len()
            } else {
                0
            };
            let mut came = false;
            for (project, sha, hint) in wants.iter().cycle().skip(from).take(wants.len().min(8)) {
                match fetch_blob(&inner, project, sha, Some(hint)).await {
                    Ok(()) => came = true,
                    Err(e) => tracing::debug!(sha, err = %e, "project blob not fetched yet"),
                }
            }
            if more && came {
                wake();
            }
            let i = inner.clone();
            let changed = tokio::task::spawn_blocking(move || reconcile(&i))
                .await
                .unwrap_or(false);
            if changed {
                crate::federation::broadcast_roster(&inner);
            }
            n += 1;
            if n % 600 == 1 {
                let i = inner.clone();
                let _ = tokio::task::spawn_blocking(move || gc(&i)).await;
            }
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(TICK_SECS)) => {}
                _ = waker().notified() => {
                    // Let a burst of writes settle into one pass.
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                }
            }
        }
    });
}

/// Blobs the projects with a member here need and lack: (sha, the
/// writer's node). A project home runs no agents, and keeps the files of
/// every project it holds: they're there when no other machine is on.
fn missing_blobs(inner: &Arc<NodeInner>) -> Vec<(String, String, String)> {
    let local: BTreeSet<String> = local_agents(inner).into_keys().collect();
    let home = inner
        .mesh()
        .and_then(|m| m.my_cert())
        .is_some_and(|c| c.kind() == "service");
    let mut out = Vec::new();
    for b in inner.store.boards(false).unwrap_or_default() {
        // A member here needs them all; a linked folder here, its own.
        let mine: Vec<Link> = links(&b)
            .into_iter()
            .filter(|l| ours(inner, &b.id, l))
            .collect();
        let member = !local_members(inner, &b, &local).is_empty()
            || (home && crate::holders::i_hold(inner, &b.id));
        if !member && mine.is_empty() {
            continue;
        }
        for e in inner.store.file_entries(Some(&b.id)).unwrap_or_default() {
            if e.deleted || project_has_blob(inner, &b.id, &e.sha) {
                continue;
            }
            if member || link_of(&mine, &e.path).is_some() {
                out.push((e.project, e.sha, e.node));
            }
        }
    }
    // Every holder keeps a standard's files, with an agent here or not: a
    // project's copy must be there when its next agent starts.
    let mut seen = HashSet::new();
    for (project, sha, node) in crate::library::blobs(inner) {
        if !project_has_blob(inner, &project, &sha) && seen.insert((project.clone(), sha.clone())) {
            out.push((project, sha, node));
        }
    }
    out
}

/// One pass: links, then each member project's folder. Returns whether
/// the manifest changed (a change found in a folder).
fn reconcile(inner: &Arc<NodeInner>) -> bool {
    let agents = local_agents(inner);
    let local: BTreeSet<String> = agents.keys().cloned().collect();
    let boards = inner.store.boards(true).unwrap_or_default();
    let slugs = slugs(&boards);
    let mut changed = false;
    // repo → the links it should have (slug → project id).
    let mut want: BTreeMap<PathBuf, BTreeMap<String, String>> = BTreeMap::new();
    for b in boards.iter().filter(|b| !b.deleted) {
        let members = local_members(inner, b, &local);
        if members.is_empty() {
            continue;
        }
        let Some(dir) = folder(inner, &b.id) else {
            continue;
        };
        if std::fs::create_dir_all(&dir).is_err() {
            continue;
        }
        if let Some(slug) = slugs.get(&b.id) {
            for m in &members {
                if let Some(repo) = agents.get(m) {
                    want.entry(repo.clone())
                        .or_default()
                        .insert(slug.clone(), b.id.clone());
                }
            }
        }
        match sync_folder(inner, b, &dir, &members) {
            Ok(c) => changed |= c,
            Err(e) => tracing::warn!(project = %b.id, err = %e, "project folder not synced"),
        }
    }
    // Linked folders this node keeps (PROPOSALS-2026-12-C).
    for (b, l) in our_links(inner) {
        match sync_link(inner, &b, &l) {
            Ok(c) => changed |= c,
            Err(e) => {
                tracing::warn!(project = %b.id, link = %l.id, err = %e, "linked folder not synced")
            }
        }
    }
    let Some(root) = inner.data_dir.as_deref().map(|d| d.join("projects")) else {
        return changed;
    };
    let repos: BTreeSet<PathBuf> = agents.values().cloned().collect();
    for repo in repos {
        let links = want.remove(&repo).unwrap_or_default();
        keep_links(&repo, &links, &root);
    }
    changed
}

fn mtime(md: &std::fs::Metadata) -> f64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn walk(dir: &Path, rel: &str, out: &mut Vec<(String, PathBuf, std::fs::Metadata)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().into_owned();
        if ignored(&name) {
            continue;
        }
        let Ok(md) = std::fs::symlink_metadata(ent.path()) else {
            continue;
        };
        let r = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        if md.file_type().is_symlink() {
            continue;
        } else if md.is_dir() {
            walk(&ent.path(), &r, out);
        } else if md.is_file() {
            out.push((r, ent.path(), md));
        }
    }
}

/// Who made a change found in a folder: the only local member, or the
/// one local member mid-turn if exactly one is, else the folder itself.
fn folder_author(inner: &NodeInner, members: &[String]) -> String {
    if let [one] = members {
        return one.clone();
    }
    let busy: Vec<&String> = members
        .iter()
        .filter(|m| {
            inner
                .live(m)
                .is_some_and(|s| s.turn_state() == TurnState::Busy)
        })
        .collect();
    match busy.as_slice() {
        [one] => (*one).clone(),
        _ => format!("(folder on {})", self_node(inner)),
    }
}

fn sync_folder(inner: &Arc<NodeInner>, b: &Board, dir: &Path, members: &[String]) -> Result<bool> {
    let by = folder_author(inner, members);
    sync_dir(inner, b, dir, &b.id, None, &by)
}

/// Keep one linked folder in step with the project's files under its
/// prefix (PROPOSALS-2026-12-C).
fn sync_link(inner: &Arc<NodeInner>, b: &Board, l: &Link) -> Result<bool> {
    let dir = PathBuf::from(&l.path);
    let mut st = LinkStatus {
        scanned_at: crate::store::now_epoch(),
        ..Default::default()
    };
    if !dir.is_dir() {
        st.error = Some(format!("{} is not a folder this node can open", l.path));
        link_status().lock().unwrap().insert(l.id.clone(), st);
        return Ok(false);
    }
    let by = format!("({} on {})", l.label(), self_node(inner));
    let key = format!("{}#{}", b.id, l.id);
    let r = sync_dir(inner, b, &dir, &key, Some(l), &by);
    if let Err(e) = &r {
        st.error = Some(format!("{e:#}"));
    }
    // What the scan found, kept by sync_dir in the same map.
    let mut m = link_status().lock().unwrap();
    let found = m.remove(&format!("{key}#scan")).unwrap_or_default();
    st.files = found.files;
    st.offline = found.offline;
    st.too_large = found.too_large;
    st.left_out = found.left_out;
    m.insert(l.id.clone(), st);
    r
}

/// One folder against the manifest: changes found in it become versions,
/// versions made elsewhere are written into it. `link`: a linked folder
/// holding the files under its prefix; None: a members' folder holding all.
fn sync_dir(
    inner: &Arc<NodeInner>,
    b: &Board,
    dir: &Path,
    key: &str,
    link: Option<&Link>,
    by: &str,
) -> Result<bool> {
    let store = &inner.store;
    let ls = links(b);
    let to_path = |rel: &str| match link {
        Some(l) => format!("{}/{rel}", l.prefix),
        None => rel.to_owned(),
    };
    let to_rel = |path: &str| -> Option<String> {
        match link {
            Some(l) => l.rel(path).map(str::to_owned),
            None => Some(path.to_owned()),
        }
    };
    let cap_of = |path: &str| {
        link_of(&ls, path)
            .map(|l| l.cap())
            .unwrap_or(MAX_PROJECT_BYTES)
    };
    let mut disk = store.disk_state(key)?;
    let entries: HashMap<String, FileEntry> = store
        .file_entries(Some(&b.id))?
        .into_iter()
        .filter_map(|e| Some((to_rel(&e.path)?, e)))
        .collect();
    let machines = if link.is_some() {
        machine_names()
    } else {
        Vec::new()
    };
    let mut files = Vec::new();
    walk(dir, "", &mut files);
    if link.is_some() {
        files.retain(|(rel, _, _)| {
            let name = rel.rsplit('/').next().unwrap_or(rel);
            !link_ignored(name, &machines)
        });
    }
    let mut scan = LinkStatus::default();
    let snapshot: Vec<FileEntry> = entries.values().cloned().collect();
    let mut full_buckets: HashSet<Option<String>> = HashSet::new();
    let mut left_out = 0usize;
    let mut seen = HashSet::new();
    let mut changed = false;
    let writable = status(b) != "archived" && crate::join::out(b).is_none();
    // What changed in the folder since this node last looked.
    for (rel, full, md) in &files {
        seen.insert(rel.clone());
        let path = to_path(rel);
        if clean_path(&path).ok().as_deref() != Some(path.as_str()) {
            continue;
        }
        // A cloud-only placeholder: reading it downloads it, so a scan
        // never does; the console offers to.
        if link.is_some() && placeholder(md) {
            scan.offline.push(rel.clone());
            continue;
        }
        scan.files += 1;
        let (size, mt) = (md.len(), mtime(md));
        if let Some((_, s, m)) = disk.get(rel) {
            if *s == size && *m == mt {
                continue;
            }
        }
        if size > cap_of(&path) {
            scan.too_large.push(rel.clone());
            continue;
        }
        // Its project (or link) is already full: left out without reading
        // it, so a folder far over the limit costs a stat per file, not a
        // read and a hash of every file every tick.
        let bucket = link_of(&ls, &path).map(|l| l.prefix.clone());
        if full_buckets.contains(&bucket) {
            left_out += 1;
            continue;
        }
        let held = entries
            .get(rel)
            .filter(|e| !e.deleted)
            .map(|e| e.size)
            .unwrap_or(0);
        if writable && check_cap(b, &snapshot, &path, held, size).is_err() {
            full_buckets.insert(bucket);
            left_out += 1;
            continue;
        }
        let Ok(bytes) = std::fs::read(full) else {
            continue;
        };
        let sha = sha_of(&bytes);
        let base = disk.get(rel).map(|(s, _, _)| s.clone());
        let cur = entries.get(rel);
        if cur.is_some_and(|e| !e.deleted && e.sha == sha) {
            store.set_disk_state(key, rel, Some((&sha, size, mt)))?;
            disk.insert(rel.clone(), (sha, size, mt));
            continue;
        }
        if !writable {
            continue;
        }
        // Written on top of what the manifest holds: a version. Written on
        // top of something older (the manifest moved on meanwhile): kept
        // beside it.
        let on_top = match cur {
            None => true,
            Some(e) if e.deleted => true,
            Some(e) => base.as_deref() == Some(e.sha.as_str()),
        };
        let r = if on_top {
            write(inner, &b.id, &path, &bytes, by).map(|_| ())
        } else {
            let p = conflict_path(&path, by, &self_node(inner));
            write(inner, &b.id, &p, &bytes, by).map(|e| {
                let mut e = e;
                e.conflict = true;
                let _ = store.put_file_entry(&e);
            })
        };
        match r {
            Ok(()) => {
                changed = true;
                if on_top {
                    store.set_disk_state(key, rel, Some((&sha, size, mt)))?;
                    disk.insert(rel.clone(), (sha, size, mt));
                }
                if let Some(l) = link {
                    // Written again in the folder: no delete is waiting.
                    let _ = store.set_link_pending(&l.scope(&b.id), rel, None);
                }
            }
            Err(e) => {
                if e.to_string().contains("would pass") {
                    full_buckets.insert(link_of(&ls, &path).map(|l| l.prefix.clone()));
                    left_out += 1;
                } else {
                    tracing::warn!(project = %b.id, path = %path, err = %e, "a folder change was not taken")
                }
            }
        }
    }
    // Files left out for the size limit: said once, and again only when
    // the count changes (it used to be a line per file per tick).
    {
        let mut said = left_out_said().lock().unwrap();
        let before = said.get(key).copied().unwrap_or(0);
        if left_out != before {
            if left_out > 0 {
                tracing::warn!(
                    project = %b.id,
                    folder = %dir.display(),
                    files = left_out,
                    "files left out of the project: its files would pass the size limit"
                );
            }
            said.insert(key.to_owned(), left_out);
        }
    }
    scan.left_out = left_out;
    if link.is_some() {
        link_status()
            .lock()
            .unwrap()
            .insert(format!("{key}#scan"), scan);
    }
    // Removed from the folder.
    for (rel, (sha, _, _)) in disk.clone() {
        if seen.contains(&rel) {
            continue;
        }
        let cur = entries.get(&rel);
        if writable
            && cur.is_some_and(|e| !e.deleted && e.sha == sha)
            && delete(inner, &b.id, &to_path(&rel), by).is_ok()
        {
            changed = true;
        }
        store.set_disk_state(key, &rel, None)?;
        disk.remove(&rel);
        if let Some(l) = link {
            let _ = store.set_link_pending(&l.scope(&b.id), &rel, None);
        }
    }
    // The manifest, written out.
    let pending: HashSet<String> = match link {
        Some(l) => store
            .link_pending(&l.scope(&b.id))?
            .into_iter()
            .map(|(p, _, _)| p)
            .collect(),
        None => HashSet::new(),
    };
    for e in store.file_entries(Some(&b.id))? {
        let Some(rel) = to_rel(&e.path) else { continue };
        let on_disk = disk.get(&rel).map(|(s, _, _)| s.clone());
        let full = dir.join(&rel);
        if e.deleted {
            if let Some(sha) = on_disk {
                match link {
                    // Someone else's folder: a delete from the mesh waits
                    // for the operator, the file kept (§C-3). One that
                    // waited before deletes were turned on still waits.
                    Some(l) if !l.mirror_deletes || pending.contains(&rel) => {
                        if !pending.contains(&rel) {
                            store.set_link_pending(&l.scope(&b.id), &rel, Some(&sha))?;
                        }
                    }
                    _ => match remove_synced(&full) {
                        Ok(()) => {
                            store.set_disk_state(key, &rel, None)?;
                            prune_dirs(dir, full.parent());
                        }
                        // Tried again at the next scan.
                        Err(e) => {
                            tracing::debug!(path = %full.display(), err = %e, "a deleted file is still in its folder")
                        }
                    },
                }
            }
            continue;
        }
        if let Some(l) = link {
            if pending.contains(&rel) {
                // Written again on the mesh: the delete no longer waits.
                store.set_link_pending(&l.scope(&b.id), &rel, None)?;
            }
        }
        if on_disk.as_deref() == Some(e.sha.as_str()) || !project_has_blob(inner, &b.id, &e.sha) {
            continue;
        }
        // A file there that this node never wrote nor saw (on_disk None):
        // the scan above already took it as a change, so it is safe.
        let bytes = read_project_blob(inner, &b.id, &e.sha)?;
        if link.is_some() {
            write_quiet(&full, &bytes)?;
        } else {
            write_atomic(&full, &bytes)?;
        }
        if let Ok(md) = std::fs::metadata(&full) {
            store.set_disk_state(key, &rel, Some((&e.sha, md.len(), mtime(&md))))?;
        }
    }
    Ok(changed)
}

/// `write_atomic` for a folder a sync client watches: the temporary file
/// ends in `.tmp`, which OneDrive does not upload, and Aspen's scan skips.
fn write_quiet(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or_else(|| anyhow!("no parent"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".aspen-tmp-{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, bytes)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

fn prune_dirs(root: &Path, mut dir: Option<&Path>) {
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) {
            break;
        }
        if std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

fn gc(inner: &Arc<NodeInner>) {
    let Ok(dir) = blobs_dir(inner) else { return };
    let mut keep: HashSet<String> = HashSet::new();
    for e in inner.store.file_entries(None).unwrap_or_default() {
        keep.insert(e.sha.clone());
        for h in e.history {
            keep.insert(h.sha);
        }
    }
    keep.extend(
        crate::library::blobs(inner)
            .into_iter()
            .map(|(_, sha, _)| sha),
    );
    let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return;
    };
    for sub in rd.flatten() {
        let Ok(rd2) = std::fs::read_dir(sub.path()) else {
            continue;
        };
        for f in rd2.flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let old = f
                .metadata()
                .and_then(|m| m.modified())
                .map(|t| t < hour_ago)
                .unwrap_or(false);
            if old && !keep.contains(&name) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
}

// ------------------------------------------------------------ repo links

fn strip_verbatim(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    s.strip_prefix("//?/").map(str::to_owned).unwrap_or(s)
}

/// Make a repo's `.aspen/projects/` hold exactly the links it should
/// (slug → project id). Only links into this node's project folders are
/// ever removed; anything else there is left alone.
fn keep_links(repo: &Path, want: &BTreeMap<String, String>, root: &Path) {
    let dir = repo.join(".aspen").join("projects");
    let root_s = strip_verbatim(root);
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            let Ok(target) = std::fs::read_link(ent.path()) else {
                continue;
            };
            let t = strip_verbatim(&target);
            if !t.starts_with(&root_s) {
                continue;
            }
            let right = want
                .get(&name)
                .is_some_and(|id| strip_verbatim(&root.join(id)) == t);
            if !right {
                remove_link(&ent.path());
            }
        }
    }
    if want.is_empty() {
        // Leave no empty folders behind for a repo with no projects.
        let _ = std::fs::remove_dir(&dir);
        let _ = std::fs::remove_dir(repo.join(".aspen"));
        return;
    }
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    exclude_aspen(repo);
    for (slug, id) in want {
        let link = dir.join(slug);
        if std::fs::symlink_metadata(&link).is_ok() {
            continue;
        }
        if let Err(e) = make_link(&root.join(id), &link) {
            tracing::warn!(link = %link.display(), err = %e, "project link not made");
        }
    }
}

fn remove_link(p: &Path) {
    #[cfg(windows)]
    {
        if std::fs::remove_dir(p).is_err() {
            let _ = std::fs::remove_file(p);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(unix)]
fn make_link(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link)?;
    Ok(())
}

#[cfg(windows)]
fn make_link(target: &Path, link: &Path) -> Result<()> {
    // A directory junction: no admin rights or developer mode needed.
    let out = aspen_core::quiet_command("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .output()?;
    if !out.status.success() {
        bail!("mklink /J: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn make_link(_target: &Path, _link: &Path) -> Result<()> {
    bail!("no links on this platform")
}

/// The repo's git directory, for `info/exclude` (a worktree's `.git` is a
/// file naming its own; exclude lives in the common one).
fn git_common_dir(repo: &Path) -> Option<PathBuf> {
    let dotgit = repo.join(".git");
    let md = std::fs::metadata(&dotgit).ok()?;
    if md.is_dir() {
        return Some(dotgit);
    }
    let text = std::fs::read_to_string(&dotgit).ok()?;
    let gd = text.trim().strip_prefix("gitdir:")?.trim();
    let gd = if Path::new(gd).is_absolute() {
        PathBuf::from(gd)
    } else {
        repo.join(gd)
    };
    match std::fs::read_to_string(gd.join("commondir")) {
        Ok(c) => {
            let c = c.trim();
            Some(if Path::new(c).is_absolute() {
                PathBuf::from(c)
            } else {
                gd.join(c)
            })
        }
        Err(_) => Some(gd),
    }
}

/// Keep `.aspen/` out of git, locally (no tracked file is touched).
pub(crate) fn exclude_aspen(repo: &Path) {
    let Some(gd) = git_common_dir(repo) else {
        return;
    };
    let path = gd.join("info").join("exclude");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    if text
        .lines()
        .any(|l| matches!(l.trim(), "/.aspen/" | ".aspen/" | "/.aspen" | ".aspen"))
    {
        return;
    }
    let mut text = text;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("# Aspen's project folders (linked, not part of the repo)\n/.aspen/\n");
    let _ = std::fs::create_dir_all(gd.join("info"));
    let _ = std::fs::write(&path, text);
}

// ------------------------------------------------------------- listings

/// A project's files for a reader: current entries (deleted left out).
pub fn listing(inner: &NodeInner, project: &str) -> Vec<FileEntry> {
    inner
        .store
        .file_entries(Some(project))
        .unwrap_or_default()
        .into_iter()
        .filter(|e| !e.deleted)
        .collect()
}

pub fn decode_b64(s: &str) -> std::result::Result<Vec<u8>, String> {
    base64::engine::general_purpose::STANDARD
        .decode(s.trim().as_bytes())
        .map_err(|e| e.to_string())
}

/// Text a reader can be shown: UTF-8 with no NULs.
pub fn as_text(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes)
        .ok()
        .filter(|s| !s.contains('\0'))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_linked_folder_maps_its_prefix_and_skips_onedrive_noise() {
        let l = Link {
            id: "l1".into(),
            node: "win".into(),
            path: "/x".into(),
            prefix: "sharepoint".into(),
            mirror_deletes: false,
            cap_mb: None,
            label: None,
        };
        assert_eq!(l.rel("sharepoint/specs/api.md"), Some("specs/api.md"));
        assert_eq!(l.rel("sharepointish/a.md"), None);
        assert_eq!(l.rel("notes.md"), None);
        assert_eq!(l.cap(), LINK_CAP_MB * 1024 * 1024);
        assert_eq!(l.label(), "linked folder");
        let machines = vec!["lt-bryon-t15p".to_string()];
        assert!(link_ignored("Design-LT-BRYON-T15P.docx", &machines));
        assert!(link_ignored("Design-lt-bryon-t15p-2.docx", &machines));
        assert!(link_ignored(".~lock.Design.docx#", &machines));
        assert!(!link_ignored("Design.docx", &machines));
        assert!(!link_ignored("Weekly-status.md", &machines));
    }

    use super::*;

    #[tokio::test]
    async fn a_linked_folders_settings_change_and_waiting_deletes_keep_waiting() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let n = &node.inner;
        let dir = t.path().join("shared");
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["a.md", "b.md", "c.md", "d.md"] {
            std::fs::write(dir.join(f), f).unwrap();
        }
        let p = "p1";
        crate::boards::patch_and_notify(n, &json!({ "id": p, "name": "P" })).unwrap();
        let l = link_add(n, p, &json!({ "path": dir, "prefix": "sp" })).unwrap();
        let sync = || {
            let b = board(n, p).unwrap();
            let l = links(&b).remove(0);
            sync_link(n, &b, &l).unwrap();
        };
        let waiting = || -> Vec<String> {
            let w = n.store.link_pending(&l.scope(p)).unwrap();
            w.into_iter().map(|(p, _, _)| p).collect()
        };
        sync();
        // Off: deletes wait.
        delete(n, p, "sp/a.md", "x").unwrap();
        delete(n, p, "sp/b.md", "x").unwrap();
        sync();
        assert_eq!(waiting(), ["a.md", "b.md"]);

        // On, with one of the two named (and a file nobody deleted, which
        // stays): the other goes on waiting.
        let got = link_update(
            n,
            p,
            &l.id,
            &json!({ "mirror_deletes": true, "delete_waiting": ["a.md", "d.md"] }),
        )
        .unwrap();
        assert_eq!(got["link"]["mirror_deletes"], true);
        assert_eq!(got["failed"], json!([]));
        delete(n, p, "sp/c.md", "x").unwrap();
        sync();
        assert!(!dir.join("a.md").exists());
        assert!(dir.join("b.md").exists());
        assert!(!dir.join("c.md").exists());
        assert!(dir.join("d.md").exists());
        assert_eq!(waiting(), ["b.md"]);

        // Only what is named changes; the fixed parts never do.
        link_update(
            n,
            p,
            &l.id,
            &json!({ "label": " SharePoint ", "path": "/", "prefix": "other", "node": "z" }),
        )
        .unwrap();
        let now = links(&board(n, p).unwrap()).remove(0);
        assert_eq!(now.label.as_deref(), Some("SharePoint"));
        assert!(now.mirror_deletes);
        assert_eq!(
            (&now.path, &now.prefix, &now.node),
            (&l.path, &l.prefix, &l.node)
        );

        // A limit under what the folder holds is refused.
        write(n, p, "sp/big.bin", &vec![7u8; 3 * 1024 * 1024], "x").unwrap();
        let e = link_update(n, p, &l.id, &json!({ "cap_mb": 2 })).unwrap_err();
        assert!(e.to_string().contains("already hold 4 MB"), "{e}");
        assert!(link_update(n, p, &l.id, &json!({ "cap_mb": 0 })).is_err());
        link_update(n, p, &l.id, &json!({ "cap_mb": 5, "label": "" })).unwrap();
        let now = links(&board(n, p).unwrap()).remove(0);
        assert_eq!((now.cap_mb, now.label), (Some(5), None));
        link_update(n, p, &l.id, &json!({ "cap_mb": null })).unwrap();
        assert_eq!(links(&board(n, p).unwrap()).remove(0).cap_mb, None);
    }

    /// A file the system won't delete stays recorded, so the delete is tried
    /// again and the file doesn't come back into the project.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_that_cannot_be_deleted_does_not_come_back() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let n = &node.inner;
        let dir = t.path().join("shared");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.md"), "a").unwrap();
        crate::boards::patch_and_notify(n, &json!({ "id": "p1", "name": "P" })).unwrap();
        let spec = json!({ "path": dir, "prefix": "sp", "mirror_deletes": true });
        let l = link_add(n, "p1", &spec).unwrap();
        let sync = || sync_link(n, &board(n, "p1").unwrap(), &l).unwrap();
        sync();
        delete(n, "p1", "sp/a.md", "x").unwrap();
        let mode = |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        // Root deletes it whatever the folder's mode says.
        let root = std::fs::write(dir.join("probe"), "").is_ok();
        sync();
        sync();
        mode(0o755);
        if !root {
            assert!(dir.join("a.md").exists());
        }
        let e = n.store.file_entry("p1", "sp/a.md").unwrap().unwrap();
        assert!(e.deleted);
        sync();
        assert!(!dir.join("a.md").exists());
    }

    fn e(path: &str, rev: &str, sha: &str, at: f64, anc: &[&str]) -> FileEntry {
        FileEntry {
            project: "p".into(),
            path: path.into(),
            rev: rev.into(),
            sha: sha.into(),
            size: 1,
            by: "arch@nl".into(),
            node: "a".into(),
            at,
            edited_by: None,
            ancestors: anc.iter().map(|s| s.to_string()).collect(),
            history: Vec::new(),
            conflict: false,
            deleted: false,
        }
    }

    #[test]
    fn a_later_version_replaces_and_an_older_one_does_not() {
        let v1 = e("a.md", "r1", "s1", 1.0, &[]);
        let v2 = e("a.md", "r2", "s2", 2.0, &["r1"]);
        assert_eq!(merge_entry(Some(&v1), &v2), vec![v2.clone()]);
        assert!(merge_entry(Some(&v2), &v1).is_empty());
        assert!(merge_entry(Some(&v2), &v2).is_empty());
        assert_eq!(merge_entry(None, &v1), vec![v1]);
    }

    #[test]
    fn writes_made_apart_are_both_kept_the_same_way_on_each_side() {
        let a = e("specs/api.md", "ra", "sa", 5.0, &["r0"]);
        let mut b = e("specs/api.md", "rb", "sb", 6.0, &["r0"]);
        b.by = "far@q".into();
        // On a's node, b arrives: b takes the name, a is kept beside it.
        let on_a = merge_entry(Some(&a), &b);
        assert_eq!(on_a.len(), 2);
        assert_eq!(on_a[0], b);
        assert_eq!(on_a[1].path, "specs/api (from @arch).md");
        assert!(on_a[1].conflict);
        // On b's node, a arrives: only the copy.
        let on_b = merge_entry(Some(&b), &a);
        assert_eq!(on_b, vec![on_a[1].clone()]);
    }

    #[test]
    fn a_lost_delete_needs_no_copy() {
        let mut d = e("x.txt", "rd", "", 5.0, &["r0"]);
        d.deleted = true;
        let w = e("x.txt", "rw", "sw", 6.0, &["r0"]);
        assert_eq!(merge_entry(Some(&d), &w), vec![w.clone()]);
        assert!(merge_entry(Some(&w), &d).is_empty());
    }

    #[test]
    fn paths_stay_inside() {
        assert_eq!(clean_path("./specs//api.md").unwrap(), "specs/api.md");
        assert_eq!(clean_path("a\\b.txt").unwrap(), "a/b.txt");
        assert!(clean_path("../x").is_err());
        assert!(clean_path("C:/x").is_err());
        assert!(clean_path("").is_err());
        assert!(clean_path(".git/config").is_err());
        assert_eq!(
            conflict_path("notes", "(folder on b)", "b"),
            "notes (from b)"
        );
    }
}
