//! What a session touched, and which of its files the operator may open
//! (PROPOSALS-2026-09 §3).
//!
//! Two things live here. The **provenance index**: every file a session's
//! tool calls named — written, edited, read — scanned from its transcript,
//! so "what did it produce?" is answerable and so a path the agent points
//! at can be served. And the **serving rule**: a path is viewable for an
//! agent when it is inside the agent's repo, inside the harness's own data
//! for that project, inside the system temp dir, inside the session's
//! attachment dir, or named by a tool call in the transcript. Not the
//! whole disk.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One file a session named in a tool call.
#[derive(Debug, Clone, Serialize)]
pub struct Artifact {
    pub path: String,
    /// "wrote" | "edited" | "read"
    pub kind: String,
    /// ISO timestamp of the call, when the transcript had one.
    pub at: Option<String>,
    /// The tool that named it.
    pub tool: String,
}

/// Files a session named, by its harness's own record: Claude's transcript
/// tool calls, Codex's `FileChange` items in the rollout (and the rollouts
/// it chains to).
pub fn touched_paths_for(harness: aspen_core::Harness, main_path: &Path) -> Vec<Artifact> {
    match harness {
        aspen_core::Harness::Claude => touched_paths(main_path),
        aspen_core::Harness::Codex => touched_paths_codex(main_path),
        aspen_core::Harness::Agy => touched_paths_acp(main_path),
    }
}

fn touched_paths_acp(path: &Path) -> Vec<Artifact> {
    let lines = aspen_acp::journal::read(path).unwrap_or_default();
    aspen_acp::store::touched(&lines)
        .into_iter()
        .map(|t| Artifact {
            path: t.path,
            kind: t.kind,
            at: t.at,
            tool: t.tool,
        })
        .collect()
}

fn touched_paths_codex(path: &Path) -> Vec<Artifact> {
    let store = aspen_codex::CodexStore::new();
    // Only the lines that name files, newest first below.
    let mut lines: Vec<Value> = Vec::new();
    let read = aspen_codex::store::each_with_history(&store, path, |line| {
        if matches!(
            line.pointer("/payload/item/type").and_then(|t| t.as_str()),
            Some("FileChange" | "CommandExecution")
        ) {
            lines.push(named_only(line));
        }
    });
    if read.is_err() {
        return Vec::new();
    }
    let mut out: Vec<Artifact> = Vec::new();
    for line in lines.iter().rev() {
        if line.get("type").and_then(|t| t.as_str()) != Some("event_msg") {
            continue;
        }
        let p = &line["payload"];
        if p.get("type").and_then(|t| t.as_str()) != Some("item_completed") {
            continue;
        }
        let item = &p["item"];
        let at = line
            .get("timestamp")
            .and_then(|t| t.as_str())
            .map(str::to_owned);
        match item.get("type").and_then(|t| t.as_str()) {
            Some("FileChange") => {
                if item.get("status").and_then(|s| s.as_str()) != Some("completed") {
                    continue;
                }
                if let Some(changes) = item.get("changes").and_then(|c| c.as_object()) {
                    for (path, ch) in changes {
                        let kind = match ch.get("type").and_then(|t| t.as_str()) {
                            Some("add") => "wrote",
                            Some("delete") => continue,
                            _ => "edited",
                        };
                        if let Some(existing) = out.iter_mut().find(|a| &a.path == path) {
                            if existing.kind == "edited" && kind == "wrote" {
                                existing.kind = kind.into();
                            }
                        } else {
                            out.push(Artifact {
                                path: path.clone(),
                                kind: kind.into(),
                                at: at.clone(),
                                tool: "fileChange".into(),
                            });
                        }
                    }
                }
            }
            Some("CommandExecution") => {
                // Reads the app-server parsed (`cat`, `head`, …).
                if let Some(actions) = item.get("parsed_cmd").and_then(|a| a.as_array()) {
                    for a in actions {
                        if a.get("type").and_then(|t| t.as_str()) == Some("read") {
                            if let Some(path) = a
                                .get("path")
                                .or_else(|| a.get("name"))
                                .and_then(|x| x.as_str())
                            {
                                if !out.iter().any(|x| x.path == path) {
                                    out.push(Artifact {
                                        path: path.to_owned(),
                                        kind: "read".into(),
                                        at: at.clone(),
                                        tool: "commandExecution".into(),
                                    });
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// A rollout line without what its file changes and commands contain.
fn named_only(line: &Value) -> Value {
    let item = &line["payload"]["item"];
    let changes = item["changes"].as_object().map(|c| {
        c.iter()
            .map(|(p, ch)| (p.clone(), serde_json::json!({ "type": ch["type"] })))
            .collect::<serde_json::Map<_, _>>()
    });
    serde_json::json!({
        "type": line["type"],
        "timestamp": line["timestamp"],
        "payload": {
            "type": line["payload"]["type"],
            "item": {
                "type": item["type"],
                "status": item["status"],
                "changes": changes,
                "parsed_cmd": item["parsed_cmd"],
            },
        },
    })
}

/// What a Claude transcript says of the files and folders a session worked
/// with, one line at a time.
#[derive(Default)]
struct Touches {
    /// Each file call, in order: its id, and the file.
    calls: Vec<(Option<String>, Artifact)>,
    /// Calls the harness refused or that failed: they named nothing real.
    failed: std::collections::HashSet<String>,
    /// See `shell_dirs`.
    dirs: Vec<PathBuf>,
}

/// Reads what a transcript gained since the last look.
fn touches<R>(path: &Path, done: impl FnOnce(&Touches) -> R) -> Option<R> {
    static READ: std::sync::OnceLock<aspen_core::lines::Followed<Touches>> =
        std::sync::OnceLock::new();
    READ.get_or_init(|| aspen_core::lines::Followed::new(512))
        .read(path, Touches::line, done)
}

impl Touches {
    fn line(&mut self, line: &str) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let cwd = v.get("cwd").and_then(|c| c.as_str()).map(PathBuf::from);
        if let Some(c) = &cwd {
            self.dir(c.clone());
        }
        let blocks = v
            .pointer("/message/content")
            .and_then(|c| c.as_array())
            .into_iter()
            .flatten();
        match v.get("type").and_then(|t| t.as_str()) {
            Some("user") => {
                for b in blocks {
                    if b.get("type").and_then(|t| t.as_str()) == Some("tool_result")
                        && b.get("is_error").and_then(|e| e.as_bool()) == Some(true)
                    {
                        if let Some(id) = b.get("tool_use_id").and_then(|i| i.as_str()) {
                            self.failed.insert(id.to_owned());
                        }
                    }
                }
            }
            Some("assistant") => {
                let at = v.get("timestamp").and_then(|t| t.as_str());
                for b in blocks {
                    if b.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                        self.call(b, at, cwd.as_deref());
                    }
                }
            }
            _ => {}
        }
    }

    fn call(&mut self, b: &Value, at: Option<&str>, cwd: Option<&Path>) {
        let tool = b.get("name").and_then(|n| n.as_str()).unwrap_or("");
        let input = |k: &str| {
            b.get("input")
                .and_then(|i| i.get(k))
                .and_then(|x| x.as_str())
        };
        let (kind, key) = match tool {
            "Write" => ("wrote", "file_path"),
            "Edit" | "MultiEdit" => ("edited", "file_path"),
            "NotebookEdit" => ("edited", "notebook_path"),
            "Read" => ("read", "file_path"),
            "Bash" => {
                for d in input("command").map(command_dirs).unwrap_or_default() {
                    let p = expand_home(&d);
                    if p.is_absolute() {
                        self.dir(p);
                    } else if let Some(c) = cwd {
                        self.dir(c.join(p));
                    }
                }
                return;
            }
            _ => return,
        };
        let Some(p) = input(key).filter(|p| !p.is_empty()) else {
            return;
        };
        self.calls.push((
            b.get("id").and_then(|i| i.as_str()).map(str::to_owned),
            Artifact {
                path: p.to_owned(),
                kind: kind.to_owned(),
                at: at.map(str::to_owned),
                tool: tool.to_owned(),
            },
        ));
    }

    fn dir(&mut self, d: PathBuf) {
        if !self.dirs.contains(&d) {
            self.dirs.push(d);
        }
    }

    /// The files, newest first, deduplicated to the strongest kind seen
    /// (wrote > edited > read).
    fn files(&self) -> Vec<Artifact> {
        let rank = |k: &str| match k {
            "wrote" => 3,
            "edited" => 2,
            _ => 1,
        };
        // Each file, with the place of the last call that named it.
        let mut seen: std::collections::HashMap<&str, (usize, Artifact)> =
            std::collections::HashMap::new();
        for (n, (id, a)) in self.calls.iter().enumerate() {
            if id.as_ref().is_some_and(|id| self.failed.contains(id)) {
                continue;
            }
            match seen.get_mut(a.path.as_str()) {
                Some((last, was)) => {
                    *last = n;
                    if rank(&a.kind) >= rank(&was.kind) {
                        *was = a.clone();
                    }
                }
                None => {
                    seen.insert(&a.path, (n, a.clone()));
                }
            }
        }
        let mut out: Vec<_> = seen.into_values().collect();
        out.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
        out.into_iter().map(|(_, a)| a).collect()
    }
}

/// Files named by a session's tool calls, newest first.
pub fn touched_paths(path: &Path) -> Vec<Artifact> {
    touches(path, Touches::files).unwrap_or_default()
}

/// Where a session's pasted attachments land on its home node.
pub fn attachments_dir(data_dir: &Path, session_id: &str) -> PathBuf {
    data_dir.join("attachments").join(session_id)
}

/// A Windows drive path (`C:\a\b` or `C:/a/b`) as WSL mounts it:
/// `/mnt/c/a/b`. An agent on a WSL node often names files that way, since
/// the files it made for you open in Windows.
fn wsl_drive_path(p: &str) -> Option<String> {
    let b = p.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || !matches!(b[2], b'\\' | b'/') {
        return None;
    }
    let rest = p[3..].replace('\\', "/");
    let drive = (b[0] as char).to_ascii_lowercase();
    Some(if rest.is_empty() {
        format!("/mnt/{drive}")
    } else {
        format!("/mnt/{drive}/{rest}")
    })
}

/// Whether this node runs under WSL (checked once).
fn on_wsl() -> bool {
    static WSL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WSL.get_or_init(|| cfg!(target_os = "linux") && crate::federation::is_wsl())
}

fn expand_home(p: &str) -> PathBuf {
    if on_wsl() {
        if let Some(m) = wsl_drive_path(p) {
            return PathBuf::from(m);
        }
    }
    if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        if let Some(home) = home_dir() {
            return home.join(rest);
        }
    }
    if p == "~" {
        if let Some(home) = home_dir() {
            return home;
        }
    }
    PathBuf::from(p)
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Resolve `path` for `agent` under the serving rule. `Ok(path)` is a
/// canonical path the caller may stat and read (it may not exist);
/// `Err` names the rule that would have admitted it.
/// The directories an agent's files may come from, labelled: the repo, the
/// session's own data, plans, temp and its attachments. One list for
/// reading (`resolve`) and listing (`list_dir`), so they cannot disagree.
fn base_roots(
    data_dir: Option<&Path>,
    repo: &Path,
    session_id: Option<&str>,
) -> Vec<(&'static str, PathBuf)> {
    let claude = aspen_claude::transcript::claude_home();
    let mut v = vec![
        ("repo", canon(repo)),
        (
            "session data",
            canon(
                &claude
                    .join("projects")
                    .join(aspen_claude::transcript::project_slug(repo)),
            ),
        ),
        ("image cache", canon(&claude.join("image-cache"))),
        ("plans", canon(&claude.join("plans"))),
        (
            "codex sessions",
            canon(&aspen_codex::codex_home().join("sessions")),
        ),
        ("temp", canon(&std::env::temp_dir())),
    ];
    if let (Some(dd), Some(sid)) = (data_dir, session_id) {
        v.push(("attachments", canon(&attachments_dir(dd, sid))));
    }
    v
}

/// What may be served for one session (PROPOSALS-2026-11-C): its roots,
/// labelled, and the files its tool calls (and its subagents') named.
#[derive(Debug, Clone, Default)]
pub struct Space {
    pub roots: Vec<(String, PathBuf)>,
    pub named: Vec<Artifact>,
}

/// The session's main transcript path.
pub fn main_path(harness: aspen_core::Harness, repo: &Path, sid: &str) -> PathBuf {
    match harness {
        aspen_core::Harness::Claude => aspen_claude::transcript::transcript_path(repo, sid),
        aspen_core::Harness::Codex => {
            aspen_core::SessionStore::main_path(&aspen_codex::CodexStore::new(), repo, sid)
        }
        aspen_core::Harness::Agy => aspen_core::SessionStore::main_path(
            &aspen_acp::AcpStore::new(aspen_core::Harness::Agy),
            repo,
            sid,
        ),
    }
}

/// The session's space: the fixed roots, every worktree of its repo, every
/// work tree it worked in (C-2), the roots the operator added (`extra`,
/// C-3), and the files named by its own and its subagents' tool calls.
pub fn space(
    data_dir: Option<&Path>,
    repo: &Path,
    session_id: Option<&str>,
    harness: aspen_core::Harness,
    extra: &[(String, PathBuf)],
) -> Space {
    let mut roots: Vec<(String, PathBuf)> = base_roots(data_dir, repo, session_id)
        .into_iter()
        .map(|(l, p)| (l.to_owned(), p))
        .collect();
    let add = |label: &str, p: PathBuf, roots: &mut Vec<(String, PathBuf)>| {
        let p = canon(&p);
        if !roots.iter().any(|(_, r)| p.starts_with(r)) {
            roots.push((label.to_owned(), p));
        }
    };
    for w in repo_worktrees(repo) {
        add("worktree of the repo", w, &mut roots);
    }
    let (named, worked) = match session_id {
        Some(sid) => session_work(harness, &main_path(harness, repo, sid)),
        None => (Vec::new(), Vec::new()),
    };
    for w in worked {
        add("worked in", w, &mut roots);
    }
    for (label, p) in extra {
        add(label, p.clone(), &mut roots);
    }
    Space { roots, named }
}

/// The transcripts of one session: the main one and, for Claude, every
/// subagent's and workflow agent's under `<session>/subagents/` (C-1).
fn session_transcripts(harness: aspen_core::Harness, main: &Path) -> Vec<PathBuf> {
    let mut out = vec![main.to_path_buf()];
    if harness == aspen_core::Harness::Claude {
        fn walk(d: &Path, out: &mut Vec<PathBuf>, depth: usize) {
            let Ok(rd) = std::fs::read_dir(d) else { return };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() && depth < 4 {
                    walk(&p, out, depth + 1);
                } else if p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("agent-") && n.ends_with(".jsonl"))
                {
                    out.push(p);
                }
            }
        }
        walk(&main.with_extension("").join("subagents"), &mut out, 0);
    }
    out
}

type Work = (u64, Vec<Artifact>, Vec<PathBuf>);

fn work_cache() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, Work>> {
    static C: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, Work>>> =
        std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

/// What a session named (main and subagents) and the work trees it worked
/// in, cached until any of its transcripts changes.
pub fn session_work(harness: aspen_core::Harness, main: &Path) -> (Vec<Artifact>, Vec<PathBuf>) {
    let files = session_transcripts(harness, main);
    let mut fp: u64 = 0xcbf29ce484222325;
    for f in &files {
        if let Ok(m) = std::fs::metadata(f) {
            let mt = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            for x in [m.len(), mt] {
                fp ^= x;
                fp = fp.wrapping_mul(0x100000001b3);
            }
        }
    }
    if let Some((f, n, w)) = work_cache().lock().unwrap().get(main) {
        if *f == fp {
            return (n.clone(), w.clone());
        }
    }
    let mut named: Vec<Artifact> = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for f in &files {
        for a in touched_paths_for(harness, f) {
            if !named.iter().any(|x| x.path == a.path) {
                named.push(a);
            }
        }
        if harness == aspen_core::Harness::Claude {
            dirs.extend(shell_dirs(f));
        }
    }
    // Written or edited files name the trees they are in (a read alone
    // does not: reading a file elsewhere is not working there).
    for a in named.iter().filter(|a| a.kind != "read") {
        if let Some(d) = Path::new(&expand_home(&a.path)).parent() {
            dirs.push(d.to_path_buf());
        }
    }
    let mut worked: Vec<PathBuf> = Vec::new();
    for d in dirs {
        if let Some(t) = work_tree_of(&d) {
            if !worked.contains(&t) {
                worked.push(t);
            }
        }
    }
    work_cache()
        .lock()
        .unwrap()
        .insert(main.to_path_buf(), (fp, named.clone(), worked.clone()));
    (named, worked)
}

/// Directories a session's shell calls ran in: each line's `cwd`, and in
/// Bash commands every `cd <dir>`, `pushd <dir>` and `git -C <dir>`.
fn shell_dirs(transcript: &Path) -> Vec<PathBuf> {
    touches(transcript, |t| t.dirs.clone()).unwrap_or_default()
}

/// The directory arguments of `cd`, `pushd` and `git -C` in a shell
/// command (each statement's start: after `&&`, `||`, `;`, `|`, `(`, a
/// newline).
pub fn command_dirs(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let unquote = |t: &str| t.trim_matches(|c| c == '"' || c == '\'').to_owned();
    for stmt in cmd.split(['\n', ';', '(', '|', '&']) {
        let toks: Vec<&str> = stmt.split_whitespace().collect();
        match toks.as_slice() {
            ["cd", d, ..] | ["pushd", d, ..] if !d.starts_with('-') => out.push(unquote(d)),
            ["git", "-C", d, ..] => out.push(unquote(d)),
            _ => {}
        }
    }
    out.retain(|d| !d.is_empty() && !d.contains('$') && !d.contains('`'));
    out
}

/// The top of the git checkout holding `p` (a `.git` folder, or a
/// worktree's `.git` file). Never the home folder or above it, never `/`.
pub fn work_tree_of(p: &Path) -> Option<PathBuf> {
    let home = home_dir().map(|h| canon(&h));
    let p = canon(p);
    let top = p
        .ancestors()
        .find(|a| a.join(".git").exists())?
        .to_path_buf();
    if top.parent().is_none() || home.as_ref().is_some_and(|h| h.starts_with(&top)) {
        return None;
    }
    Some(top)
}

type WorktreeCache =
    std::sync::Mutex<std::collections::HashMap<PathBuf, (std::time::Instant, Vec<PathBuf>)>>;

fn worktree_cache() -> &'static WorktreeCache {
    static C: std::sync::OnceLock<WorktreeCache> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

/// Every worktree of the repo's checkout (`git worktree list`), wherever it
/// lives; held for a minute.
pub fn repo_worktrees(repo: &Path) -> Vec<PathBuf> {
    let key = canon(repo);
    if let Some((at, v)) = worktree_cache().lock().unwrap().get(&key) {
        if at.elapsed() < std::time::Duration::from_secs(60) {
            return v.clone();
        }
    }
    let mut v: Vec<PathBuf> = Vec::new();
    if work_tree_of(&key).is_some() {
        if let Ok(out) = crate::gitstate::quiet_command("git")
            .arg("-C")
            .arg(&key)
            .args(["worktree", "list", "--porcelain"])
            .output()
        {
            let listed: Vec<PathBuf> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|l| l.strip_prefix("worktree "))
                .map(|p| canon(Path::new(p)))
                .collect();
            // Only an answer about this checkout: a folder whose `.git` git
            // does not take (or a folder nested in another checkout) gets
            // the enclosing checkout's list, which is not the repo's.
            if listed.contains(&key) {
                for p in listed {
                    if p != key && !key.starts_with(&p) && work_tree_of(&p).is_some() {
                        v.push(p);
                    }
                }
            }
        }
    }
    worktree_cache()
        .lock()
        .unwrap()
        .insert(key, (std::time::Instant::now(), v.clone()));
    v
}

/// At most this many entries in one listing.
pub const LIST_MAX: usize = 2000;

/// One directory of the agent's file space (PROPOSALS-2026-10-R.md R-1):
/// gated like reading (the directory must lie in a root); an entry whose
/// resolved target leaves the roots (a symlink out) is listed but not
/// served. `.git` is left out; dotfiles and gitignored names are marked
/// `hidden`. In temp, only entries changed since `since` (temp is shared
/// by everything on the machine).
pub fn list_dir(space: &Space, repo: &Path, dir: &str, since: Option<f64>) -> Result<Value> {
    let raw = expand_home(dir.trim());
    let target = canon(&if raw.is_absolute() {
        raw
    } else {
        repo.join(raw)
    });
    let roots = &space.roots;
    let Some((label, root)) = roots
        .iter()
        .filter(|(_, r)| target.starts_with(r))
        .max_by_key(|(_, r)| r.as_os_str().len())
        .cloned()
    else {
        return Err(anyhow!(
            "not served: {} is outside the agent's repo, the work trees it worked in, the session's own data, temp, its attachments and the folders you added",
            target.display()
        ));
    };
    let in_temp = label == "temp";
    let rd = std::fs::read_dir(&target).map_err(|e| anyhow!("{}: {e}", target.display()))?;
    let mut entries: Vec<Value> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut truncated = false;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let Ok(lm) = std::fs::symlink_metadata(e.path()) else {
            continue;
        };
        let meta = std::fs::metadata(e.path()).ok();
        let mtime = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64());
        if in_temp && since.is_some_and(|s| mtime.unwrap_or(0.0) < s) {
            continue;
        }
        if entries.len() >= LIST_MAX {
            truncated = true;
            break;
        }
        let resolved = canon(&e.path());
        let served = roots.iter().any(|(_, r)| resolved.starts_with(r));
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        entries.push(serde_json::json!({
            "name": name,
            "kind": if lm.file_type().is_symlink() { "link" } else if is_dir { "dir" } else { "file" },
            "is_dir": is_dir,
            "size": meta.as_ref().map(|m| m.len()),
            "mtime": mtime,
            "served": served,
            "hidden": name.starts_with('.'),
        }));
        names.push(name);
    }
    // Gitignored names, in one `git check-ignore` for the whole listing.
    if label != "temp" && !names.is_empty() && work_tree_of(&target).is_some() {
        let ignored = git_ignored(&target, &names);
        for e in entries.iter_mut() {
            if e["name"].as_str().is_some_and(|n| ignored.contains(n)) {
                e["hidden"] = Value::Bool(true);
            }
        }
    }
    entries.sort_by(|a, b| {
        let (ad, bd) = (
            a["is_dir"].as_bool().unwrap_or(false),
            b["is_dir"].as_bool().unwrap_or(false),
        );
        bd.cmp(&ad).then_with(|| {
            a["name"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .cmp(&b["name"].as_str().unwrap_or("").to_lowercase())
        })
    });
    let parent = (target != root)
        .then(|| target.parent().map(|p| p.to_string_lossy().into_owned()))
        .flatten();
    Ok(serde_json::json!({
        "dir": target.to_string_lossy(),
        "root": root.to_string_lossy(),
        "root_label": label,
        "parent": parent,
        "entries": entries,
        "truncated": truncated,
    }))
}

/// Which of `names` (in `dir`) git ignores; empty when not a git tree.
fn git_ignored(dir: &Path, names: &[String]) -> std::collections::HashSet<String> {
    use std::io::Write;
    let mut cmd = crate::gitstate::quiet_command("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["check-ignore", "-z", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return Default::default();
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(names.join("\0").as_bytes());
    }
    child
        .wait_with_output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split('\0')
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Files under `root` whose path matches `q` (PROPOSALS-2026-12-E §E-3):
/// every word of `q` in the path, any case. In a git work tree the
/// candidates are `git ls-files` (tracked, and untracked but not
/// ignored), and then what git ignores ([`ignored_files`]): a project's
/// output is often not in git. Elsewhere, a walk that skips dotfolders and
/// build output.
/// Best first: the whole query in the name, then a name starting with it,
/// then shorter paths. When those don't fill the list, paths with the
/// query's characters in order follow (`sopafi` finds `some/path/file.md`),
/// best match first. Paths are relative, `/`-separated.
pub fn find_files(root: &Path, q: &str, limit: usize) -> Vec<Value> {
    let root = canon(root);
    let words: Vec<String> = q
        .split_whitespace()
        .map(|w| w.to_lowercase().replace('\\', "/"))
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let (mut all, tracked) = match git_files(&root) {
        Some(v) => {
            let n = v.len();
            (v, n)
        }
        None => {
            let v = walk_files(&root);
            let n = v.len();
            (v, n)
        }
    };
    if tracked < FIND_CAP && work_tree_of(&root).is_some() {
        all.extend(ignored_files(&root, FIND_CAP - tracked));
    }
    let outside: std::collections::HashSet<&str> =
        all[tracked..].iter().map(String::as_str).collect();
    let whole = words.join(" ");
    let mut hits: Vec<(u8, i32, usize, String)> = all
        .iter()
        .filter_map(|rel| {
            let low = rel.to_lowercase();
            if !words.iter().all(|w| low.contains(w.as_str())) {
                return None;
            }
            let name = low.rsplit('/').next().unwrap_or(&low);
            let rank = if name == whole || name.split('.').next() == Some(whole.as_str()) {
                0
            } else if name.starts_with(&whole) {
                1
            } else if name.contains(&whole) {
                2
            } else {
                3
            };
            let rank = rank + if outside.contains(rel.as_str()) { 4 } else { 0 };
            Some((rank, 0, rel.len(), rel.clone()))
        })
        .collect();
    if hits.len() < limit {
        let typed: Vec<char> = words.concat().chars().collect();
        let plain: std::collections::HashSet<&str> = hits.iter().map(|h| h.3.as_str()).collect();
        let loose: Vec<_> = all
            .iter()
            .filter(|rel| !plain.contains(rel.as_str()))
            .filter_map(|rel| {
                let rank = if outside.contains(rel.as_str()) { 9 } else { 8 };
                Some((rank, -in_order(&typed, rel)?, rel.len(), rel.clone()))
            })
            .collect();
        hits.extend(loose);
    }
    hits.sort();
    hits.into_iter()
        .take(limit)
        .map(|(_, _, _, rel)| {
            let full = root.join(&rel);
            let st = std::fs::metadata(&full).ok();
            serde_json::json!({
                "path": full.to_string_lossy(),
                "rel": rel,
                "ignored": outside.contains(rel.as_str()),
                "size": st.as_ref().map(|m| m.len()),
                "mtime": st
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs_f64()),
            })
        })
        .collect()
}

/// How well `typed` (lowercase) matches `text` as characters in order with
/// anything between them; `None` when it doesn't. A character counts for
/// more at the start of a word or right after the one before it, so the
/// words the person had in mind win over letters scattered around. The
/// console's `inOrder` (ui/src/fuzzy.ts) scores the same way.
fn in_order(typed: &[char], text: &str) -> Option<i32> {
    let chars: Vec<char> = text.chars().collect();
    let low: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let mut at = low.iter();
    if typed.is_empty() || !typed.iter().all(|t| at.any(|c| c == t)) {
        return None;
    }
    // best[j]: the best score with the last typed character on low[j].
    let mut best: Vec<Option<i32>> = Vec::new();
    for (i, t) in typed.iter().enumerate() {
        let mut next = vec![None; low.len()];
        let mut before: Option<i32> = (i == 0).then_some(0);
        for j in 0..low.len() {
            let beside = (i > 0 && j > 0).then(|| best[j - 1]).flatten();
            if low[j] == *t {
                let starts = j == 0
                    || !chars[j - 1].is_alphanumeric()
                    || (chars[j].is_uppercase() && chars[j - 1].is_lowercase());
                next[j] = before
                    .max(beside.map(|b| b + 9))
                    .map(|b| b + 1 + if starts { 8 } else { 0 });
            }
            if i > 0 {
                before = before.max(beside);
            }
        }
        best = next;
    }
    best.into_iter().flatten().max()
}

const FIND_CAP: usize = 200_000;

pub(crate) fn git_files(root: &Path) -> Option<Vec<String>> {
    let out = crate::gitstate::quiet_command("git")
        .arg("-C")
        .arg(root)
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let mut v: Vec<String> = out
        .stdout
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .take(FIND_CAP)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    v.sort();
    v.dedup();
    Some(v)
}

/// What git ignores under `root`, without dotfiles and build output, `most`
/// at most. git names an ignored folder without listing it (`--directory`),
/// so a large `target` costs nothing.
fn ignored_files(root: &Path, most: usize) -> Vec<String> {
    let Ok(out) = crate::gitstate::quiet_command("git")
        .arg("-C")
        .arg(root)
        .args([
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    let mut v = Vec::new();
    for rel in out.stdout.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let rel = String::from_utf8_lossy(rel).into_owned();
        // `root` itself is in an ignored folder.
        if rel == "./" {
            v.extend(walk_files(root));
            break;
        }
        let dir = rel.ends_with('/');
        let rel = rel.trim_end_matches('/');
        if rel
            .split('/')
            .any(|n| n.starts_with('.') || SKIP.contains(&n))
        {
            continue;
        }
        if dir {
            let under = walk_files(&root.join(rel));
            v.extend(under.into_iter().map(|f| format!("{rel}/{f}")));
        } else {
            v.push(rel.to_owned());
        }
        if v.len() >= most {
            break;
        }
    }
    v.retain(|f| !f.rsplit('/').next().unwrap_or(f).starts_with('.'));
    v.truncate(most);
    v
}

/// Folders a search leaves out: what builds and package managers write.
const SKIP: [&str; 6] = [
    "node_modules",
    "target",
    "dist",
    ".venv",
    "__pycache__",
    // Where TFS keeps its own copies of a workspace's files.
    "$tf",
];

pub(crate) fn walk_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            if out.len() >= FIND_CAP {
                return out;
            }
            let name = e.file_name();
            let n = name.to_string_lossy();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if !n.starts_with('.') && !SKIP.contains(&n.as_ref()) {
                    stack.push(e.path());
                }
                continue;
            }
            if let Ok(rel) = e.path().strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out
}

/// The newest-modified files in the repo (R-1 "recent"): what an agent made
/// however it wrote it. Skips `.git`, dependency and build trees; walks at
/// most 50,000 entries.
pub fn recent_files(repo: &Path, limit: usize) -> Vec<Value> {
    const SKIP: [&str; 6] = [
        ".git",
        "node_modules",
        "target",
        "dist",
        ".venv",
        "__pycache__",
    ];
    let mut found: Vec<(f64, PathBuf, u64)> = Vec::new();
    let mut stack = vec![canon(repo)];
    let mut seen = 0usize;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            seen += 1;
            if seen > 50_000 {
                stack.clear();
                break;
            }
            let name = e.file_name();
            let n = name.to_string_lossy();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if !SKIP.contains(&n.as_ref()) {
                    stack.push(e.path());
                }
                continue;
            }
            if let Ok(m) = e.metadata() {
                let t = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0);
                found.push((t, e.path(), m.len()));
            }
        }
    }
    found.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    found
        .into_iter()
        .take(limit)
        .map(|(t, p, size)| {
            serde_json::json!({
                "path": p.to_string_lossy(),
                "name": p.file_name().map(|n| n.to_string_lossy().into_owned()),
                "size": size,
                "mtime": t,
            })
        })
        .collect()
}

pub fn resolve(space: &Space, repo: &Path, path: &str) -> Result<PathBuf> {
    let raw = expand_home(path.trim());
    let target = if raw.is_absolute() {
        raw
    } else {
        // Repo-relative, as the agent writes them in prose.
        repo.join(raw)
    };
    let target = canon(&target);
    if space.roots.iter().any(|(_, r)| target.starts_with(r)) {
        return Ok(target);
    }
    if space
        .named
        .iter()
        .any(|a| canon(&expand_home(&a.path)) == target)
    {
        return Ok(target);
    }
    Err(anyhow!(
        "not served: {} is outside the agent's repo, the work trees it worked in, the session's own data, temp, its attachments, the folders you added, and the files its tool calls named",
        target.display()
    ))
}

/// Stat for the viewer: existence, size, mtime, a media type guess.
pub fn stat(path: &Path) -> Value {
    match std::fs::metadata(path) {
        Ok(m) => {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs_f64());
            serde_json::json!({
                "exists": true,
                "is_dir": m.is_dir(),
                "size": m.len(),
                "mtime": mtime,
                "media_type": media_type(path),
                "name": path.file_name().map(|n| n.to_string_lossy().into_owned()),
                "path": path.to_string_lossy(),
            })
        }
        Err(_) => serde_json::json!({ "exists": false, "path": path.to_string_lossy() }),
    }
}

/// A media type from the extension; text-like unknowns read as text.
pub fn media_type(path: &Path) -> String {
    let guess = mime_guess::from_path(path).first();
    match guess {
        Some(m) => m.essence_str().to_owned(),
        None => {
            // Common agent outputs without a registered type.
            match path.extension().and_then(|e| e.to_str()) {
                Some("jsonl") => "application/x-ndjson".into(),
                Some("toml") | Some("yml") | Some("yaml") | Some("rs") | Some("ts")
                | Some("tsx") | Some("py") | Some("sh") | Some("log") | Some("cfg")
                | Some("ini") | Some("env") | None => "text/plain".into(),
                _ => "application/octet-stream".into(),
            }
        }
    }
}

/// Largest chunk one `file_read` returns (raw bytes; base64 on the wire).
pub const READ_CHUNK: u64 = 256 * 1024;
/// Largest file the viewer serves whole; beyond it, download only.
pub const VIEW_CAP: u64 = 32 * 1024 * 1024;

/// `len` bytes from `offset`, capped at `READ_CHUNK`.
pub fn read_chunk(path: &Path, offset: u64, len: u64) -> Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len.min(READ_CHUNK) as usize];
    let mut got = 0usize;
    while got < buf.len() {
        let n = f.read(&mut buf[got..])?;
        if n == 0 {
            break;
        }
        got += n;
    }
    buf.truncate(got);
    Ok(buf)
}

/// One pasted attachment on an operator message: `n` matches the marker
/// `[attachment n: name]` in the text; `data` is base64.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attachment {
    pub n: u32,
    pub name: String,
    pub media_type: String,
    pub data: String,
}

/// Per-attachment and per-message caps (raw bytes).
pub const ATTACHMENT_MAX: usize = 8 * 1024 * 1024;
pub const ATTACHMENTS_MAX_TOTAL: usize = 24 * 1024 * 1024;

fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "attachment".into()
    } else {
        cleaned
    }
}

/// Save attachments under `dir` and build the runtime content array:
/// text split at markers, raster images inserted as image blocks where
/// their marker was, other files' markers rewritten to the saved path.
/// Returns the content and a plain-text rendering for summaries.
pub fn compose_with_attachments(
    dir: &Path,
    text: &str,
    attachments: &[Attachment],
) -> Result<(Value, String)> {
    std::fs::create_dir_all(dir)?;
    let mut total = 0usize;
    let mut saved: std::collections::HashMap<u32, (PathBuf, &Attachment, Vec<u8>)> =
        std::collections::HashMap::new();
    for a in attachments {
        let bytes = aspen_wire::b64::decode(&a.data)
            .map_err(|e| anyhow!("attachment {}: bad base64: {e}", a.n))?;
        if bytes.len() > ATTACHMENT_MAX {
            return Err(anyhow!(
                "attachment {} ({}) is {} bytes; the cap is {}",
                a.n,
                a.name,
                bytes.len(),
                ATTACHMENT_MAX
            ));
        }
        total += bytes.len();
        if total > ATTACHMENTS_MAX_TOTAL {
            return Err(anyhow!(
                "attachments total more than {} bytes",
                ATTACHMENTS_MAX_TOTAL
            ));
        }
        let path = dir.join(format!("{}-{}", a.n, safe_name(&a.name)));
        std::fs::write(&path, &bytes)?;
        saved.insert(a.n, (path, a, bytes));
    }
    let is_raster = |m: &str| matches!(m, "image/png" | "image/jpeg" | "image/gif" | "image/webp");

    // Walk the text; at each marker emit what came before, then the block.
    let re = regex_lite::Regex::new(r"\[attachment (\d+): [^\]]*\]").expect("marker regex");
    let mut blocks: Vec<Value> = Vec::new();
    let mut plain = String::new();
    let mut buf = String::new();
    let mut last = 0usize;
    for m in re.find_iter(text) {
        buf.push_str(&text[last..m.start()]);
        let n: u32 = m.as_str()[12..]
            .split(':')
            .next()
            .and_then(|x| x.trim().parse().ok())
            .unwrap_or(0);
        match saved.get(&n) {
            Some((path, a, _)) if is_raster(&a.media_type) => {
                let note = format!(
                    "[attachment {}: {} — image below, also saved at {}]",
                    n,
                    a.name,
                    path.display()
                );
                buf.push_str(&note);
                plain.push_str(&buf);
                blocks
                    .push(serde_json::json!({ "type": "text", "text": std::mem::take(&mut buf) }));
                blocks.push(serde_json::json!({
                    "type": "image",
                    "source": { "type": "base64", "media_type": a.media_type, "data": a.data },
                }));
            }
            Some((path, a, _)) => {
                let note = format!(
                    "[attachment {}: {} — saved at {}; read it from there]",
                    n,
                    a.name,
                    path.display()
                );
                buf.push_str(&note);
            }
            None => buf.push_str(m.as_str()),
        }
        last = m.end();
    }
    buf.push_str(&text[last..]);
    // Attachments never referenced by a marker still ride along, at the end.
    let mut unreferenced: Vec<&(PathBuf, &Attachment, Vec<u8>)> = saved
        .values()
        .filter(|(_, a, _)| {
            !re.find_iter(text)
                .any(|m| m.as_str().starts_with(&format!("[attachment {}:", a.n)))
        })
        .collect();
    unreferenced.sort_by_key(|(_, a, _)| a.n);
    for (path, a, _) in unreferenced {
        if is_raster(&a.media_type) {
            buf.push_str(&format!(
                "\n[attachment {}: {} — image below, also saved at {}]",
                a.n,
                a.name,
                path.display()
            ));
            plain.push_str(&buf);
            blocks.push(serde_json::json!({ "type": "text", "text": std::mem::take(&mut buf) }));
            blocks.push(serde_json::json!({
                "type": "image",
                "source": { "type": "base64", "media_type": a.media_type, "data": a.data },
            }));
        } else {
            buf.push_str(&format!(
                "\n[attachment {}: {} — saved at {}; read it from there]",
                a.n,
                a.name,
                path.display()
            ));
        }
    }
    if !buf.is_empty() || blocks.is_empty() {
        plain.push_str(&buf);
        blocks.push(serde_json::json!({ "type": "text", "text": buf }));
    }
    Ok((Value::Array(blocks), plain))
}

#[cfg(test)]
mod list_tests {

    #[test]
    fn a_windows_drive_path_maps_to_its_wsl_mount() {
        assert_eq!(
            super::wsl_drive_path(r"C:\localdata\tmp\statue\a.png").as_deref(),
            Some("/mnt/c/localdata/tmp/statue/a.png")
        );
        assert_eq!(
            super::wsl_drive_path("D:/x/y").as_deref(),
            Some("/mnt/d/x/y")
        );
        assert_eq!(super::wsl_drive_path(r"C:\").as_deref(), Some("/mnt/c"));
        assert_eq!(super::wsl_drive_path("/mnt/c/x"), None);
        assert_eq!(super::wsl_drive_path("C:relative"), None);
        assert_eq!(super::wsl_drive_path("src/a.rs"), None);
    }

    #[test]
    fn shell_commands_name_the_folders_they_run_in() {
        let d = super::command_dirs(
            "cd /home/x/src/peer-hw/hardware/cad && sed -i 's/a/b/' p.py; git -C ~/src/other log -1 | head; pushd \"/tmp/q\" && cd -",
        );
        assert_eq!(
            d,
            vec!["/home/x/src/peer-hw/hardware/cad", "~/src/other", "/tmp/q"]
        );
        assert!(super::command_dirs("cd $HOME/x && ls").is_empty());
    }

    #[test]
    fn a_session_works_in_peer_checkouts_its_subagents_and_shell_touched() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let mk = |n: &str| {
            let p = root.join(n);
            std::fs::create_dir_all(p.join(".git")).unwrap();
            std::fs::create_dir_all(p.join("hardware/cad")).unwrap();
            p
        };
        let repo = mk("deck");
        let hw = mk("deck-hw");
        let notes = mk("deck-notes");
        let elsewhere = root.join("not-a-checkout");
        std::fs::create_dir_all(&elsewhere).unwrap();
        // The main transcript: shell work in deck-hw, a read elsewhere.
        let main = root.join("proj").join("s1.jsonl");
        std::fs::create_dir_all(main.parent().unwrap()).unwrap();
        let bash = serde_json::json!({"type":"assistant","cwd": repo,"message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command": format!("cd {}/hardware/cad && sed -i s/a/b/ params.py", hw.display())}},
            {"type":"tool_use","id":"t2","name":"Read","input":{"file_path": elsewhere.join("x.md")}}
        ]}});
        std::fs::write(&main, format!("{bash}\n")).unwrap();
        // A subagent wrote in deck-notes.
        let sub = root.join("proj").join("s1").join("subagents");
        std::fs::create_dir_all(&sub).unwrap();
        let write = serde_json::json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"w1","name":"Write","input":{"file_path": notes.join("buylist.md"), "content":"x"}}
        ]}});
        std::fs::write(sub.join("agent-a1.jsonl"), format!("{write}\n")).unwrap();
        let (named, worked) = super::session_work(aspen_core::Harness::Claude, &main);
        let c = |p: &std::path::Path| std::fs::canonicalize(p).unwrap();
        assert!(worked.contains(&c(&hw)), "shell worked there: {worked:?}");
        assert!(worked.contains(&c(&notes)), "a subagent wrote there");
        assert!(
            !worked.iter().any(|w| w.starts_with(c(&elsewhere))),
            "a read is not work"
        );
        assert!(
            named.iter().any(|a| a.path.ends_with("buylist.md")),
            "a subagent's file is named"
        );
        // The space serves the peer checkouts whole, not the other folder.
        let sp = super::Space {
            roots: worked
                .iter()
                .map(|w| ("worked in".to_string(), w.clone()))
                .collect(),
            named,
        };
        std::fs::write(hw.join("hardware/cad/params.py"), "x").unwrap();
        assert!(super::resolve(
            &sp,
            &repo,
            &hw.join("hardware/cad/params.py").to_string_lossy()
        )
        .is_ok());
        std::fs::write(elsewhere.join("y.md"), "y").unwrap();
        assert!(super::resolve(&sp, &repo, &elsewhere.join("y.md").to_string_lossy()).is_err());
    }

    use super::*;

    #[test]
    fn a_directory_lists_inside_its_root_and_nothing_escapes() {
        // Not under the system temp dir: that is a root itself.
        let t = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let repo = t.path().join("repo");
        std::fs::create_dir_all(repo.join("docs")).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join("docs/report.md"), "x").unwrap();
        std::fs::write(repo.join(".env"), "SECRET=1").unwrap();
        let outside = t.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, repo.join("escape")).unwrap();

        let v = list_dir(
            &space(None, &repo, None, aspen_core::Harness::Claude, &[]),
            &repo,
            ".",
            None,
        )
        .unwrap();
        let names: Vec<&str> = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"docs"));
        assert!(!names.contains(&".git"), "{names:?}");
        let env = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == ".env")
            .unwrap();
        assert_eq!(env["hidden"], true);
        #[cfg(unix)]
        {
            let esc = v["entries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["name"] == "escape")
                .unwrap();
            assert_eq!(esc["served"], false);
            // Listing through the link is refused: it resolves outside.
            assert!(list_dir(
                &space(None, &repo, None, aspen_core::Harness::Claude, &[]),
                &repo,
                "escape",
                None
            )
            .is_err());
        }
        assert!(list_dir(
            &space(None, &repo, None, aspen_core::Harness::Claude, &[]),
            &repo,
            &outside.to_string_lossy(),
            None
        )
        .is_err());
        let sub = list_dir(
            &space(None, &repo, None, aspen_core::Harness::Claude, &[]),
            &repo,
            "docs",
            None,
        )
        .unwrap();
        assert_eq!(sub["entries"][0]["name"], "report.md");
        assert!(sub["parent"].as_str().unwrap().ends_with("repo"));
    }

    #[test]
    fn recent_lists_newest_files_first_and_skips_build_trees() {
        let t = tempfile::tempdir().unwrap();
        let repo = t.path();
        std::fs::create_dir_all(repo.join("node_modules/x")).unwrap();
        std::fs::write(repo.join("node_modules/x/big.js"), "x").unwrap();
        std::fs::write(repo.join("old.md"), "x").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(repo.join("new.md"), "x").unwrap();
        let r = recent_files(repo, 10);
        let names: Vec<&str> = r.iter().map(|e| e["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["new.md", "old.md"]);
    }
}

#[cfg(test)]
mod find_tests {
    use super::*;

    /// aura: the audio it makes is in `out/`, which git ignores.
    #[test]
    fn finds_what_git_ignores_after_what_it_tracks() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        let w = |p: &str| {
            let p = d.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        };
        let git = crate::gitstate::quiet_command("git")
            .arg("-C")
            .arg(d)
            .args(["init", "-q"])
            .status();
        assert!(git.unwrap().success());
        std::fs::write(d.join(".gitignore"), "/out/\ntarget/\n*.log\n.env\n").unwrap();
        for p in [
            "docs/romance-notes.md",
            "out/takes/romance.wav",
            "out/.cache/romance.wav",
            "out/node_modules/romance.js",
            "target/debug/romance",
            "romance.log",
            ".env",
            "out/añil romance.wav",
        ] {
            w(p);
        }
        let hits = find_files(d, "romance", 10);
        let got: Vec<(&str, bool)> = hits
            .iter()
            .map(|h| (h["rel"].as_str().unwrap(), h["ignored"] == true))
            .collect();
        assert_eq!(
            got,
            [
                ("docs/romance-notes.md", false),
                ("romance.log", true),
                ("out/takes/romance.wav", true),
                ("out/añil romance.wav", true),
            ]
        );
        assert!(find_files(d, ".env", 10).is_empty());
        // From inside the ignored folder.
        let hits = find_files(&d.join("out"), "takes", 10);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0]["rel"], "takes/romance.wav");
        // A name outside ASCII is marked too.
        let space = git_ignored(&d.join("out"), &["añil romance.wav".into()]);
        assert_eq!(space.len(), 1);
    }

    #[test]
    fn finds_by_name_first() {
        let d = std::env::temp_dir().join(format!("aspen-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("docs/old")).unwrap();
        std::fs::create_dir_all(d.join(".hidden")).unwrap();
        std::fs::write(d.join("docs/BACKLOG.md"), "x").unwrap();
        std::fs::write(d.join("docs/old/backlog-2025.md"), "x").unwrap();
        std::fs::write(d.join("docs/api.md"), "x").unwrap();
        std::fs::write(d.join(".hidden/backlog.md"), "x").unwrap();
        let hits = find_files(&d, "backlog", 10);
        let rels: Vec<&str> = hits.iter().map(|h| h["rel"].as_str().unwrap()).collect();
        assert_eq!(rels, ["docs/BACKLOG.md", "docs/old/backlog-2025.md"]);
        let hits = find_files(&d, "docs api", 10);
        assert_eq!(hits.len(), 1);
        assert!(find_files(&d, "  ", 10).is_empty());
        // Characters in order, whole words' starts first.
        let rels = |q: &str| -> Vec<String> {
            let hits = find_files(&d, q, 10);
            let rel = |h: &Value| h["rel"].as_str().unwrap().to_owned();
            hits.iter().map(rel).collect()
        };
        assert_eq!(
            rels("doba"),
            ["docs/BACKLOG.md", "docs/old/backlog-2025.md"]
        );
        assert_eq!(rels("oldba25"), ["docs/old/backlog-2025.md"]);
        assert!(rels("abdoc").is_empty(), "the order counts");
        let _ = std::fs::remove_dir_all(&d);
    }
}
