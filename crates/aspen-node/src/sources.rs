//! What a library's agents may read of the projects it harvests (w-4b83;
//! docs/LIBRARIES.md).
//!
//! A source is a record on the library (`library::Source`). An agent that is
//! on the library reads a source's decisions, files, work, and memory with
//! the tools a member uses, without being a member and without a way to
//! write there (`tools::pick_read`), as far as its person may read the
//! project.
//!
//! The repositories are another matter: the right to read a project says
//! nothing about the code on someone's disk. So the op `repo_look` answers
//! only the node's owner's other nodes. A repository on another person's
//! machine, or on one that is off, is named and never passed over.
//!
//! The same tools read the parts of the code that an agent's own projects
//! list, also on another person's machine (code.rs). There the op is
//! `project_code_read`, with its own checks.
//!
//! What it answers of a repository: the files Git tracks or would track, so
//! nothing it ignores, without those that usually hold secrets. Every answer
//! names the commit, because a standard says where each file came from.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use aspen_wire::standard;
use base64::Engine;
use serde_json::{json, Value};

use crate::artifacts::{git_files, walk_files};
use crate::authz::Cap;
use crate::library::{self, Row, Source};
use crate::node::NodeInner;
use crate::sidecopy::secret;
use crate::store::Board;

/// The most text one answer carries.
const TEXT_MAX: usize = 60_000;
/// The longest line, in an answer of its own and in a list of hits.
const LINE_MAX: usize = 4000;
const HIT_MAX: usize = 300;
const LINES: usize = 2000;
/// Hits from one repository, and names in one list.
const HITS: usize = 100;
const NAMES: usize = 400;
/// A larger file isn't searched, or read.
const SEARCHED: u64 = 1024 * 1024;
const READ: u64 = 8 * 1024 * 1024;
/// How long one repository is searched, and how long its node may take.
const SEARCH: Duration = Duration::from_secs(20);
const CALL: Duration = Duration::from_secs(30);

// ------------------------------------------------------------- the projects

/// A source of a library that the agent is on: its project when this node
/// holds it and the agent's person may read it, else why not.
struct From {
    library: String,
    source: Source,
    project: Result<Board, String>,
}

fn held(inner: &Arc<NodeInner>, lib: &Board, s: &Source) -> Result<Board, String> {
    let b = crate::boards::find(inner, &s.project)
        .ok_or_else(|| "the project isn't on this node".to_owned())?;
    if crate::boards::mesh_of(inner, &b) != crate::boards::mesh_of(inner, lib) {
        return Err("the project is in another mesh".into());
    }
    library::may(inner, &b.id, Cap::ProjectRead)
        .map_err(|_| "you can't read the project".to_owned())?;
    Ok(b)
}

fn of_agent(inner: &Arc<NodeInner>, me: &str) -> Vec<From> {
    crate::projects::of_agent(inner, me)
        .into_iter()
        .filter(library::is_library)
        .flat_map(|l| of_library(inner, &l))
        .collect()
}

fn of_library(inner: &Arc<NodeInner>, l: &Board) -> Vec<From> {
    library::sources(inner, &l.id)
        .into_iter()
        .map(|source| From {
            library: l.id.clone(),
            project: held(inner, l, &source),
            source,
        })
        .collect()
}

fn named(f: &From, which: &str) -> bool {
    f.source.project == which
        || f.project
            .as_ref()
            .map_or(&f.source.name, |b| &b.name)
            .eq_ignore_ascii_case(which)
}

/// The source `which` (a name or an id), for a tool that only reads.
pub fn project(inner: &Arc<NodeInner>, me: &str, which: &str) -> Option<Board> {
    let which = which.trim();
    if which.is_empty() {
        return None;
    }
    let f = of_agent(inner, me)
        .into_iter()
        .find(|f| named(f, which) && f.project.is_ok())?;
    library::source_read(inner, &f.library, &f.source.project);
    f.project.ok()
}

/// What `project_get` adds for an agent on a library.
pub fn for_library(inner: &Arc<NodeInner>, me: &str, b: &Board) -> Vec<String> {
    if !library::is_library(b) || !of_agent(inner, me).iter().any(|f| f.library == b.id) {
        return Vec::new();
    }
    let mut out = vec!["\nProjects this library harvests:".to_owned()];
    for f in of_library(inner, b) {
        let name = f.project.as_ref().map_or(&f.source.name, |p| &p.name);
        let mut l = format!("- \u{201c}{name}\u{201d} (id {})", f.source.project);
        if let Err(e) = &f.project {
            l.push_str(&format!(": can't be read here, because {e}"));
        }
        if !f.source.note.is_empty() {
            l.push_str(&format!("\n  {}", f.source.note.replace('\n', "\n  ")));
        }
        if !f.source.ask.is_empty() {
            l.push_str(&format!(
                "\n  To ask with agent_consult: {}",
                crate::librarian::names(&f.source.ask)
            ));
        }
        out.push(l);
    }
    out.push(
        "source_repos lists their repositories. The tools that read a project take the name of one \
         of these too."
            .into(),
    );
    out
}

/// A library's sources for the console, with the machines of each.
pub fn shown(inner: &Arc<NodeInner>, rows: &[Row]) -> Vec<Value> {
    rows.iter()
        .filter_map(|r| match r {
            Row::Source(s) => Some(s),
            _ => None,
        })
        .map(|s| {
            let mut v = json!(s);
            let b = crate::boards::find(inner, &s.library)
                .ok_or_else(|| "no library".to_owned())
                .and_then(|l| held(inner, &l, s));
            match b {
                Ok(b) => {
                    v["name"] = json!(b.name);
                    v["repos"] = json!(repos_of(inner, &b)
                        .iter()
                        .map(|r| json!({ "repo": r.name, "node": r.node, "state": r.state.word() }))
                        .collect::<Vec<_>>());
                }
                Err(e) => v["unreadable"] = json!(e),
            }
            v
        })
        .collect()
}

// --------------------------------------------------------- the repositories

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Here,
    On,
    Off,
    /// On another person's machine.
    Others,
}

impl State {
    fn word(self) -> &'static str {
        match self {
            State::Here | State::On => "on",
            State::Off => "off",
            State::Others => "others",
        }
    }
}

/// A repository that a member of a source project works in.
#[derive(Debug, Clone)]
struct Repo {
    name: String,
    node: String,
    /// A member that works in it, as its node names it.
    agent: String,
    state: State,
    /// The source projects it belongs to, as (library, project, name).
    of: BTreeSet<(String, String, String)>,
    /// It's a part of the code of a project that the agent is on.
    part: Option<crate::code::Part>,
}

impl Repo {
    fn at(&self) -> String {
        match &self.part {
            Some(_) if self.node.is_empty() => self.name.clone(),
            Some(_) => format!("{} on {}", self.name, self.node),
            None => format!("{}@{}", self.name, self.node),
        }
    }
    /// Its name in a list to pick from.
    fn pick(&self) -> String {
        match &self.part {
            Some(p) => format!("{} (in project {:?})", p.name, p.project_name),
            None => self.at(),
        }
    }
    fn part(p: crate::code::Part) -> Repo {
        Repo {
            name: p.name.clone(),
            node: p.at.as_ref().map(|(n, _)| n.clone()).unwrap_or_default(),
            agent: String::new(),
            state: State::On,
            of: BTreeSet::new(),
            part: Some(p),
        }
    }
    /// Why it can't be read, for one that can't.
    fn why(&self) -> Option<String> {
        if let Some(p) = &self.part {
            return p.at.as_ref().err().map(|e| match p.kept.as_str() {
                "" => e.clone(),
                k => format!("{e}. It's kept in {k:?}"),
            });
        }
        match self.state {
            State::Here | State::On => None,
            State::Off => Some(format!(
                "{} is off, or has no link to this machine",
                self.node
            )),
            State::Others => Some(format!(
                "{} is another person's machine. To read this one, ask your operator for a clone of \
                 the repository on a machine of theirs",
                self.node
            )),
        }
    }
}

fn repos_of(inner: &Arc<NodeInner>, b: &Board) -> Vec<Repo> {
    let here = inner.node_name();
    let mesh = inner.mesh();
    // An archived project has no team, and is still worth reading.
    let b = Board {
        status: None,
        ..b.clone()
    };
    let mut m: BTreeMap<(String, String), Repo> = BTreeMap::new();
    for p in crate::topology::board_panes(inner, &b) {
        let node = crate::addr::node_of(&p).unwrap_or(&here).to_owned();
        let Some(name) = crate::addr::repo_of(&p) else {
            continue;
        };
        let state = match &mesh {
            _ if node == here => State::Here,
            Some(m) if !m.same_owner(&node) => State::Others,
            Some(m) if m.link_up(&node) => State::On,
            _ => State::Off,
        };
        m.entry((name.to_owned(), node.clone()))
            .or_insert_with(|| Repo {
                name: name.to_owned(),
                agent: crate::addr::strip_node(&p, &node).to_owned(),
                node,
                state,
                of: BTreeSet::new(),
                part: None,
            });
    }
    m.into_values().collect()
}

/// Who the tools read for.
pub enum Reads<'a> {
    /// An agent, or a side copy for its own person. `wake`: naming a part
    /// that only a stopped workspace has starts that workspace.
    Agent { me: &'a str, wake: bool },
    /// A side copy of `me` that answers another person about `b`: the parts
    /// `b` lists, as far as the asker may read them, and nothing else.
    Asker {
        me: &'a str,
        b: &'a Board,
        asker: &'a crate::asking::Asker,
    },
}

/// A question starts no machine to read its code.
fn asleep(parts: Vec<crate::code::Part>) -> impl Iterator<Item = crate::code::Part> {
    parts.into_iter().map(|mut p| {
        if let Ok((node, true)) = &p.at {
            p.at = Err(format!(
                "{node} is a workspace that's stopped, and a question to a side copy doesn't start one"
            ));
        }
        p
    })
}

/// The repositories of the agent's sources, each once, and the sources that
/// can't be read, with why.
fn repos(
    inner: &Arc<NodeInner>,
    reads: &Reads<'_>,
    which: &str,
) -> Result<(Vec<Repo>, Vec<String>)> {
    let (me, wake) = match reads {
        Reads::Agent { me, wake } => (*me, *wake),
        Reads::Asker { b, .. } => {
            // The one project, whatever was named.
            let parts = crate::code::of_project(inner, b);
            if parts.is_empty() {
                bail!("\u{201c}{}\u{201d} lists no code", b.name);
            }
            return Ok((asleep(parts).map(Repo::part).collect(), vec![]));
        }
    };
    let all = of_agent(inner, me);
    let parts = crate::code::of_agent(inner, me);
    if all.is_empty() && parts.is_empty() {
        bail!("no project of yours lists its code, and you're on no library with source projects. A person who administers the project adds its parts, on its Brief");
    }
    let mine: Vec<&From> = all
        .iter()
        .filter(|f| which.is_empty() || named(f, which))
        .collect();
    let parts: Vec<crate::code::Part> = parts
        .into_iter()
        .filter(|p| {
            which.is_empty() || p.project == which || p.project_name.eq_ignore_ascii_case(which)
        })
        .collect();
    if mine.is_empty() && parts.is_empty() {
        let names: BTreeSet<String> = all
            .iter()
            .map(|f| f.source.name.clone())
            .chain(
                crate::code::of_agent(inner, me)
                    .into_iter()
                    .map(|p| p.project_name),
            )
            .collect();
        bail!(
            "no project with code to read is called {which:?}; there are: {}",
            names.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    let mut m: BTreeMap<String, Repo> = BTreeMap::new();
    let mut not = Vec::new();
    for f in mine {
        match &f.project {
            Err(e) => not.push(format!("\u{201c}{}\u{201d}: {e}", f.source.name)),
            Ok(b) => {
                let found = repos_of(inner, b);
                if found.is_empty() {
                    not.push(format!(
                        "\u{201c}{}\u{201d}: no agent is on it, so Aspen doesn't know its repository",
                        b.name
                    ));
                }
                for r in found {
                    m.entry(r.at()).or_insert(r).of.insert((
                        f.library.clone(),
                        b.id.clone(),
                        b.name.clone(),
                    ));
                }
            }
        }
    }
    let mut out: Vec<Repo> = match wake {
        true => parts.into_iter().map(Repo::part).collect(),
        false => asleep(parts).map(Repo::part).collect(),
    };
    out.extend(m.into_values());
    Ok((out, not))
}

fn one_repo(all: Vec<Repo>, which: &str) -> Result<Repo> {
    let which = which.trim();
    let list = |l: &[Repo]| l.iter().map(Repo::pick).collect::<Vec<_>>().join(", ");
    if which.is_empty() {
        bail!("say which repository, with 'repo': {}", list(&all));
    }
    let hits: Vec<Repo> = all
        .iter()
        .filter(|r| r.at() == which || r.name == which)
        .cloned()
        .collect();
    let hits = match hits.is_empty() {
        true => all
            .iter()
            .filter(|r| r.name.eq_ignore_ascii_case(which))
            .cloned()
            .collect(),
        false => hits,
    };
    match hits.as_slice() {
        [one] => match one.why() {
            Some(w) => Err(anyhow!("{} can't be read now: {w}", one.at())),
            None => Ok(one.clone()),
        },
        [] => Err(anyhow!(
            "no repository {which:?} in your projects' code; there are: {}",
            list(&all)
        )),
        many => Err(anyhow!(
            "which one: {}? Pass the project's name in 'project' too",
            list(many)
        )),
    }
}

async fn look(inner: &Arc<NodeInner>, reads: &Reads<'_>, r: &Repo, body: Value) -> Result<Value> {
    if let Some(p) = &r.part {
        return match reads {
            Reads::Agent { me, .. } => crate::code::ask(inner, me, p, body).await,
            Reads::Asker { me, asker, .. } => crate::code::ask_for(inner, me, asker, p, body).await,
        };
    }
    if matches!(reads, Reads::Asker { .. }) {
        bail!("that isn't a part of the project's code");
    }
    if r.state == State::Here {
        return serve(inner, &r.agent, body).await;
    }
    let mesh = inner.mesh().ok_or_else(|| anyhow!("not in a mesh"))?;
    mesh.api_call(&r.node, "repo_look", &r.agent, body, CALL)
        .await
        .map_err(|e| {
            if crate::federation::is_unknown_op(&e.to_string()) {
                anyhow!(
                    "{} runs an older version of Aspen, which can't do this. It needs an update",
                    r.node
                )
            } else {
                e
            }
        })
}

// ------------------------------------------------------- on the repo's node

/// The op `repo_look`: `{what, ...}` about the repository `agent` works in.
pub async fn serve(inner: &Arc<NodeInner>, agent: &str, body: Value) -> Result<Value> {
    let root = inner
        .store
        .agents()?
        .into_iter()
        .find(|a| a.name == agent)
        .ok_or_else(|| anyhow!("no agent named @{agent} on this machine"))?
        .repo;
    tokio::task::spawn_blocking(move || Tree::open(&root)?.answer(&body)).await?
}

/// A repository as a librarian sees it.
pub(crate) struct Tree {
    /// As the agent's record has it: Git for Windows takes no other form.
    root: PathBuf,
    /// The same with its links followed, to compare with.
    real: PathBuf,
    /// Relative, `/`-separated, sorted.
    files: Vec<String>,
    /// Files left out because they usually hold secrets.
    pub left_out: usize,
    /// Files that the folder's person left out.
    pub by_person: usize,
    pub git: bool,
}

impl Tree {
    fn open(root: &Path) -> Result<Tree> {
        Tree::open_without(root, &[])
    }

    /// Without the paths in `out`: files, folders, and patterns.
    pub fn open_without(root: &Path, out: &[String]) -> Result<Tree> {
        let real =
            std::fs::canonicalize(root).map_err(|e| anyhow!("the folder can't be opened: {e}"))?;
        let (git, mut files) = match git_files(root) {
            Some(f) => (true, f),
            None => (false, walk_files(root)),
        };
        files.sort();
        let all = files.len();
        files.retain(|f| !secret(f));
        let kept = files.len();
        let out = Out::new(out)?;
        files.retain(|f| !out.has(f));
        Ok(Tree {
            root: root.to_owned(),
            real,
            left_out: all - kept,
            by_person: kept - files.len(),
            files,
            git,
        })
    }

    fn run(&self, args: &[&str]) -> Option<String> {
        if !self.git {
            return None;
        }
        crate::changes::git_ok(&self.root, args).ok()
    }

    /// Whether a path is a file, or a folder with a file, that is shown.
    pub fn shows(&self, path: &str) -> Result<bool> {
        let p = clean(path)?;
        Ok(p.is_empty() || self.children(&p).is_some() || self.files.contains(&p))
    }

    pub fn files(&self) -> &[String] {
        &self.files
    }

    pub fn origin(&self) -> Option<String> {
        let o = self.run(&["remote", "get-url", "origin"])?;
        Some(bare_url(o.trim()))
    }

    /// Settings files with a line that seems to hold a password or a key,
    /// for the folder's person to look at before anyone reads them. Not
    /// every one is found.
    pub fn to_check(&self) -> Vec<&str> {
        const KINDS: &[&str] = &[
            ".config",
            ".json",
            ".xml",
            ".yml",
            ".yaml",
            ".ini",
            ".properties",
            ".settings",
            ".toml",
            ".pubxml",
            ".cfg",
            ".conf",
            ".ps1",
            ".bat",
            ".cmd",
            ".sh",
            ".udl",
            ".dtsconfig",
        ];
        let words = "(password|passwd|pwd|secret|api[_-]?key|account[_-]?key|access[_-]?key|token)";
        let re = regex_lite::Regex::new(&format!(
            r#"(?i){words}["']?\s*[:=]\s*["']?[^\s"'<>{{}}$%(]{{4,}}|{words}[^\n]{{0,60}}value\s*=\s*"[^"{{}}$%]{{4,}}""#
        ))
        .expect("a fixed expression");
        let started = Instant::now();
        self.files
            .iter()
            .map(String::as_str)
            .filter(|f| {
                let low = f.to_lowercase();
                KINDS.iter().any(|k| low.ends_with(k))
            })
            .take_while(|_| started.elapsed() < Duration::from_secs(5))
            .filter(|f| {
                let at = self.root.join(f);
                std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_file() && m.len() < 256 * 1024)
                    && std::fs::read(&at)
                        .ok()
                        .and_then(|b| crate::projfiles::as_text(&b).map(|t| re.is_match(t)))
                        .unwrap_or(false)
            })
            .take(200)
            .collect()
    }

    pub fn answer(&self, body: &Value) -> Result<Value> {
        let s = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("");
        let n = |k: &str| body.get(k).and_then(|v| v.as_u64()).map(|n| n as usize);
        let mut v = match s("what") {
            "about" => self.about(),
            "search" => self.search(s("text"), s("name"), s("any_case") == "yes")?,
            "read" => self.read(s("path"), n("from").unwrap_or(1), n("lines"))?,
            "file" => self.whole(s("path"), s("commit"))?,
            "log" => self.log(s("path"), n("limit").unwrap_or(20))?,
            other => bail!("unknown question {other:?} about a repository"),
        };
        v["commit"] = json!(self
            .run(&["rev-parse", "--short=12", "HEAD"])
            .map(|c| c.trim().to_owned()));
        Ok(v)
    }

    fn about(&self) -> Value {
        let line = |a: &[&str]| self.run(a).map(|t| t.trim().to_owned());
        json!({
            "git": self.git,
            "branch": line(&["rev-parse", "--abbrev-ref", "HEAD"]),
            "date": line(&["log", "-1", "--format=%cs"]),
            "origin": line(&["remote", "get-url", "origin"]).map(|o| bare_url(&o)),
            "changed": self.run(&["status", "--porcelain", "--", "."]).map(|t| t.lines().count()),
            "files": self.files.len(),
            "left_out": self.left_out,
            "top": self.children("").unwrap_or_default(),
        })
    }

    /// What is directly in a folder: a folder as `name/ (count)`. `None`
    /// when no such folder holds a file.
    fn children(&self, dir: &str) -> Option<Vec<String>> {
        let pre = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut dirs: BTreeMap<&str, usize> = BTreeMap::new();
        let mut files = Vec::new();
        for rest in self.files.iter().filter_map(|f| f.strip_prefix(&pre)) {
            match rest.split_once('/') {
                Some((d, _)) => *dirs.entry(d).or_default() += 1,
                None => files.push(rest.to_owned()),
            }
        }
        if dirs.is_empty() && files.is_empty() {
            return None;
        }
        Some(
            dirs.into_iter()
                .map(|(d, n)| format!("{d}/ ({n})"))
                .chain(files)
                .collect(),
        )
    }

    fn search(&self, text: &str, name: &str, any_case: bool) -> Result<Value> {
        if text.is_empty() && name.is_empty() {
            bail!("say what to search for, with 'text' or 'name'");
        }
        let text = (!text.is_empty())
            .then(|| {
                regex_lite::RegexBuilder::new(text)
                    .case_insensitive(any_case)
                    .build()
                    .map_err(|e| anyhow!("'text' isn't a regular expression: {e}"))
            })
            .transpose()?;
        let wanted = by_name(name)?;
        let names = self.files.iter().filter(|f| wanted(f));
        let Some(text) = text else {
            let all: Vec<&String> = names.collect();
            return Ok(json!({
                "names": all.iter().take(NAMES).collect::<Vec<_>>(),
                "more": all.len() > NAMES,
            }));
        };
        let started = Instant::now();
        let (mut hits, mut more, mut large) = (Vec::new(), false, 0);
        'files: for f in names {
            if started.elapsed() > SEARCH {
                more = true;
                break;
            }
            let at = self.root.join(f);
            // What a link leads to is in the list itself, or isn't shown.
            let Ok(m) = std::fs::symlink_metadata(&at) else {
                continue;
            };
            if !m.is_file() {
                continue;
            }
            if m.len() > SEARCHED {
                large += 1;
                continue;
            }
            let Ok(bytes) = std::fs::read(&at) else {
                continue;
            };
            let Some(t) = crate::projfiles::as_text(&bytes) else {
                continue;
            };
            for (i, l) in t.lines().enumerate() {
                if !text.is_match(l) {
                    continue;
                }
                if hits.len() == HITS {
                    more = true;
                    break 'files;
                }
                hits.push(json!([f, i + 1, cut(l.trim(), HIT_MAX)]));
            }
        }
        Ok(json!({ "hits": hits, "more": more, "large": large }))
    }

    /// The file behind a path that the tree lists. A link counts only when
    /// it leads to a file that the tree lists too.
    fn file(&self, path: &str) -> Result<PathBuf> {
        let listed = |p: &str| self.files.binary_search_by(|f| f.as_str().cmp(p)).is_ok();
        if !listed(path) {
            bail!("no file {path:?} in the repository, or Git ignores it");
        }
        let at = std::fs::canonicalize(self.root.join(path))
            .map_err(|_| anyhow!("{path:?} is listed but isn't on the disk"))?;
        let inside = at
            .strip_prefix(&self.real)
            .map(|p| p.to_string_lossy().replace('\\', "/"));
        match inside {
            Ok(p) if listed(&p) => Ok(at),
            _ => bail!("{path:?} is a link to something outside the repository's own files"),
        }
    }

    fn read(&self, path: &str, from: usize, lines: Option<usize>) -> Result<Value> {
        let path = clean(path)?;
        if let Some(l) = self.children(&path) {
            return Ok(json!({ "path": path, "folder": l }));
        }
        if path.is_empty() {
            bail!("the repository has no files");
        }
        let at = self.file(&path)?;
        let size = std::fs::metadata(&at)?.len();
        if size > READ {
            bail!("{path:?} is {} MB, too large to read", size / 1024 / 1024);
        }
        let bytes = std::fs::read(&at)?;
        let text = crate::projfiles::as_text(&bytes)
            .ok_or_else(|| anyhow!("{path:?} isn't text ({size} bytes)"))?;
        let from = from.max(1);
        let total = text.lines().count();
        let mut out = String::new();
        let mut to = from - 1;
        for l in text
            .lines()
            .skip(from - 1)
            .take(lines.unwrap_or(LINES).clamp(1, LINES))
        {
            let l = cut(l, LINE_MAX);
            if !out.is_empty() && out.len() + l.len() > TEXT_MAX {
                break;
            }
            out.push_str(&l);
            out.push('\n');
            to += 1;
        }
        Ok(json!({
            "path": path, "text": out, "from": from, "to": to, "total": total,
            "uncommitted": self.uncommitted(&path),
        }))
    }

    /// A whole file for a standard: as it is now, or as a commit has it.
    fn whole(&self, path: &str, commit: &str) -> Result<Value> {
        let path = clean(path)?;
        let bytes = if commit.is_empty() {
            let at = self.file(&path)?;
            let size = std::fs::metadata(&at)?.len();
            if size > standard::FOLDER_MAX as u64 {
                bail!("{path:?} is larger than a standard may be ({size} bytes)");
            }
            std::fs::read(&at)?
        } else {
            if !self.git || commit.len() > 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
                bail!("{commit:?} isn't a commit");
            }
            let out = crate::changes::git(&self.root, &["show", &format!("{commit}:./{path}")])?;
            if !out.status.success() {
                bail!("the repository has no {path:?} at commit {commit}");
            }
            if out.stdout.len() > standard::FOLDER_MAX {
                bail!("{path:?} was larger than a standard may be");
            }
            out.stdout
        };
        Ok(json!({
            "path": path, "uncommitted": commit.is_empty() && self.uncommitted(&path),
            "content": base64::engine::general_purpose::STANDARD.encode(bytes),
        }))
    }

    /// Not what the commit holds: changed since, or not added yet.
    fn uncommitted(&self, path: &str) -> bool {
        self.run(&["status", "--porcelain", "--", &literal(path)])
            .is_some_and(|t| !t.trim().is_empty())
    }

    fn log(&self, path: &str, limit: usize) -> Result<Value> {
        let path = clean(path)?;
        if !self.git {
            bail!("the folder isn't a Git repository");
        }
        let n = format!("-n{}", limit.clamp(1, 100));
        let t = crate::changes::git_ok(
            &self.root,
            &[
                "log",
                &n,
                "--format=%h%x1f%cs%x1f%s%x1f%b%x1e",
                "--",
                &literal(&path),
            ],
        )?;
        let commits: Vec<Value> = t
            .split('\x1e')
            .filter_map(|c| {
                let mut p = c.trim_start().splitn(4, '\x1f');
                Some(json!({
                    "commit": p.next().filter(|h| !h.is_empty())?, "date": p.next()?,
                    "subject": p.next()?, "body": cut(p.next()?.trim(), 1500),
                }))
            })
            .collect();
        Ok(json!({ "path": path, "commits": commits }))
    }
}

/// A path as Git takes it, with none of its patterns.
fn literal(path: &str) -> String {
    if path.is_empty() {
        ".".into()
    } else {
        format!(":(literal){path}")
    }
}

/// A path in the repository, or why it can't be read.
fn clean(path: &str) -> Result<String> {
    let p = path.trim().replace('\\', "/");
    if p.starts_with('/') || p.contains(':') || p.contains('\0') {
        bail!("give the path relative to the repository");
    }
    let parts: Vec<&str> = p
        .split('/')
        .filter(|x| !x.is_empty() && *x != ".")
        .collect();
    if parts
        .iter()
        .any(|x| *x == ".." || x.eq_ignore_ascii_case(".git"))
    {
        bail!("{path:?} isn't one of the repository's files");
    }
    let p = parts.join("/");
    if secret(&p) {
        bail!("{path:?} is a kind of file that usually holds secrets, so it isn't read. If you need to know what it sets, ask your operator");
    }
    Ok(p)
}

/// A test for paths: a pattern when it has a wildcard, against the name
/// when it has no `/`; else any part of the path, in any case.
fn by_name(name: &str) -> Result<impl Fn(&str) -> bool> {
    let name = name.trim().replace('\\', "/");
    let is_glob = name.contains(['*', '?']);
    let re = glob(&name)?;
    let low = name.to_lowercase();
    let whole = name.contains('/');
    Ok(move |f: &str| {
        if !is_glob {
            return f.to_lowercase().contains(&low);
        }
        re.is_match(if whole {
            f
        } else {
            f.rsplit('/').next().unwrap_or(f)
        })
    })
}

/// A path pattern as an expression: `*` and `?` stay in one folder, and
/// `**` doesn't.
fn glob(name: &str) -> Result<regex_lite::Regex> {
    let mut re = String::from("^");
    let mut rest = name;
    while let Some(c) = rest.chars().next() {
        let (part, n) = if rest.starts_with("**/") {
            ("(.*/)?".to_owned(), 3)
        } else if rest.starts_with("**") {
            (".*".to_owned(), 2)
        } else if c == '*' {
            ("[^/]*".to_owned(), 1)
        } else if c == '?' {
            ("[^/]".to_owned(), 1)
        } else {
            (regex_lite::escape(&c.to_string()), c.len_utf8())
        };
        re.push_str(&part);
        rest = &rest[n..];
    }
    re.push('$');
    regex_lite::Regex::new(&re).map_err(|e| anyhow!("'name': {e}"))
}

/// The paths that a folder's person leaves out. A name counts in any case:
/// leaving out one too many is the safe way to be wrong.
struct Out {
    paths: Vec<String>,
    patterns: Vec<regex_lite::Regex>,
}

impl Out {
    fn new(list: &[String]) -> Result<Out> {
        let mut o = Out {
            paths: vec![],
            patterns: vec![],
        };
        for p in list {
            let p = p.to_lowercase();
            if p.contains(['*', '?']) {
                o.patterns.push(glob(&p)?);
            } else {
                o.paths.push(p);
            }
        }
        Ok(o)
    }

    fn has(&self, f: &str) -> bool {
        let f = f.to_lowercase();
        let name = f.rsplit('/').next().unwrap_or(&f);
        self.paths.iter().any(|p| {
            f.strip_prefix(p.as_str())
                .is_some_and(|r| r.is_empty() || r.starts_with('/'))
        }) || self
            .patterns
            .iter()
            .any(|re| re.is_match(&f) || re.is_match(name))
    }
}

/// A repository's address without a name or a password in it.
pub(crate) fn bare_url(u: &str) -> String {
    match u.split_once("://") {
        Some((scheme, rest)) => {
            let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
            let host = host.rsplit('@').next().unwrap_or(host);
            let path = path.split(['?', '#']).next().unwrap_or(path);
            format!("{scheme}://{host}/{path}")
        }
        None => u.to_owned(),
    }
}

fn cut(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}\u{2026} [cut]", &s[..i]),
        None => s.to_owned(),
    }
}

/// Where a file came from, as a draft keeps it: `repo@node@commit:path`. A
/// `+` after the commit: the file had changes that weren't committed.
fn origin(repo: &Repo, v: &Value, path: &str) -> String {
    format!(
        "{}@{}{}:{path}",
        repo.at(),
        v["commit"].as_str().unwrap_or("none"),
        if v["uncommitted"] == true { "+" } else { "" }
    )
}

/// A file of a source for a draft, with where it came from.
pub(crate) fn copy(
    inner: &Arc<NodeInner>,
    me: &str,
    repo: &str,
    path: &str,
) -> Result<(Vec<u8>, String)> {
    let reads = Reads::Agent { me, wake: true };
    let r = one_repo(repos(inner, &reads, "")?.0, repo)?;
    if r.part.is_some() {
        bail!("{} is code of a project you're on, and not of a source project. Only a source project's files go in a draft", r.name);
    }
    let v = crate::pins::block(look(
        inner,
        &reads,
        &r,
        json!({ "what": "file", "path": path }),
    ))??;
    for (lib, project, _) in &r.of {
        library::source_read(inner, lib, project);
    }
    let bytes = crate::projfiles::decode_b64(v["content"].as_str().unwrap_or(""))
        .map_err(|e| anyhow!("{e}"))?;
    let from = origin(&r, &v, v["path"].as_str().unwrap_or(path));
    Ok((bytes, from))
}

/// The file that a draft's copy was made from, read again where it is. The
/// library keeps no copy of it: it can name things that no standard may.
pub(crate) fn original(inner: &Arc<NodeInner>, lib: &Board, from: &str) -> Result<Vec<u8>> {
    let (at, path) = from
        .split_once(':')
        .ok_or_else(|| anyhow!("it doesn't say which file"))?;
    let (repo, commit) = at
        .rsplit_once('@')
        .ok_or_else(|| anyhow!("it doesn't say which commit"))?;
    if commit.ends_with('+') || commit == "none" {
        bail!("the file wasn't committed when it was copied, so what it was can't be shown");
    }
    let all = of_library(inner, lib)
        .iter()
        .filter_map(|f| f.project.as_ref().ok())
        .flat_map(|b| repos_of(inner, b))
        .collect();
    let r = one_repo(all, repo)?;
    let v = crate::pins::block(look(
        inner,
        &Reads::Agent { me: "", wake: true },
        &r,
        json!({ "what": "file", "path": path, "commit": commit }),
    ))??;
    crate::projfiles::decode_b64(v["content"].as_str().unwrap_or("")).map_err(|e| anyhow!("{e}"))
}

// ---------------------------------------------------------------- the tools

/// `source_repos`, `source_search`, `source_read`, and `source_log`.
pub fn tool(inner: &Arc<NodeInner>, reads: &Reads<'_>, name: &str, args: &Value) -> Result<String> {
    let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").trim();
    let (all, not) = repos(inner, reads, s("project"))?;
    let read = |r: &Repo| {
        for (lib, project, _) in &r.of {
            library::source_read(inner, lib, project);
        }
    };
    let one = !s("repo").is_empty();
    let many = |l: Vec<Repo>, body: Value| {
        crate::pins::block(futures_util::future::join_all(l.into_iter().map(|r| {
            let body = body.clone();
            async move {
                let sleeps = r
                    .part
                    .as_ref()
                    .is_some_and(|p| matches!(p.at, Ok((_, true))));
                let a = match r.why() {
                    Some(w) => Err(anyhow!(w)),
                    // Nobody asked for this one by name.
                    None if sleeps && !one => Err(anyhow!(
                        "{} is a workspace that's stopped. Reading this one by its name starts it",
                        r.node
                    )),
                    None => look(inner, reads, &r, body).await,
                };
                (r, a)
            }
        })))
    };
    match name {
        "source_repos" => {
            let got = many(all, json!({ "what": "about" }))?;
            let mut out = Vec::new();
            for (r, a) in &got {
                let mut of: Vec<String> =
                    r.of.iter()
                        .map(|(_, _, n)| format!("\u{201c}{n}\u{201d}"))
                        .collect();
                let mut said = String::new();
                if let Some(p) = &r.part {
                    of.push(format!("\u{201c}{}\u{201d}", p.project_name));
                    if !p.what.is_empty() {
                        said.push_str(&format!("\n  its people say: {:?}", p.what));
                    }
                    if !p.kept.is_empty() && a.is_ok() {
                        said.push_str(&format!("\n  kept in {:?}", p.kept));
                    }
                }
                let head = format!("{} (in {}){said}", r.at(), of.join(", "));
                out.push(match a {
                    Ok(v) => format!("{head}\n{}", about_text(v)),
                    Err(e) => format!("{head}\n  Not read: {e:#}."),
                });
            }
            out.extend(not.iter().map(|n| format!("Not read: {n}.")));
            Ok(out.join("\n\n"))
        }
        "source_search" => {
            let l = match s("repo") {
                "" => all,
                one => vec![one_repo(all, one)?],
            };
            if s("text").is_empty() && s("name").is_empty() {
                bail!("say what to search for, with 'text' or 'name'");
            }
            let any = args.get("any_case").and_then(|v| v.as_bool()) == Some(true);
            let body = json!({
                "what": "search", "text": s_raw(args, "text"), "name": s("name"),
                "any_case": if any { "yes" } else { "" },
            });
            let got = many(l, body)?;
            // One that can't answer at all says so as an error.
            if let [(_, Err(e))] = got.as_slice() {
                bail!("{e:#}");
            }
            for (r, a) in &got {
                if a.is_ok() {
                    read(r);
                }
            }
            Ok(found_text(&got, &not))
        }
        "source_read" => {
            let r = one_repo(all, s("repo"))?;
            let n = |k: &str| args.get(k).and_then(|v| v.as_u64());
            let body = json!({ "what": "read", "path": s("path"), "from": n("from"), "lines": n("lines") });
            let v = crate::pins::block(look(inner, reads, &r, body))??;
            read(&r);
            Ok(read_text(&r.at(), &v))
        }
        "source_log" => {
            let r = one_repo(all, s("repo"))?;
            let body = json!({
                "what": "log", "path": s("path"),
                "limit": args.get("limit").and_then(|v| v.as_u64()),
            });
            let v = crate::pins::block(look(inner, reads, &r, body))??;
            read(&r);
            Ok(log_text(&r.at(), &v))
        }
        other => bail!("unknown tool {other:?}"),
    }
}

/// An expression keeps its spaces.
fn s_raw<'a>(args: &'a Value, k: &str) -> &'a str {
    args.get(k).and_then(|v| v.as_str()).unwrap_or("")
}

fn commit(v: &Value) -> &str {
    v["commit"].as_str().unwrap_or("no commit")
}

fn about_text(v: &Value) -> String {
    let mut out = String::from("  ");
    if v["git"] == true {
        out.push_str(&format!(
            "commit {} of {}, on branch {}",
            commit(v),
            v["date"].as_str().unwrap_or("?"),
            v["branch"].as_str().unwrap_or("?")
        ));
        match v["changed"].as_u64() {
            Some(n) if n > 0 => out.push_str(&format!("\n  {n} path(s) have changes that aren't committed; source_read says so when a file is one of them")),
            _ => {}
        }
        if let Some(o) = v["origin"].as_str() {
            out.push_str(&format!("\n  from {o}"));
        }
    } else {
        out.push_str("a folder without Git");
    }
    let names: Vec<&str> = v["top"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
        .unwrap_or_default();
    out.push_str(&format!(
        "\n  {} files: {}",
        v["files"].as_u64().unwrap_or(0),
        names[..names.len().min(60)].join(", ")
    ));
    if names.len() > 60 {
        out.push_str(&format!(", and {} more here", names.len() - 60));
    }
    match v["left_out"].as_u64() {
        Some(n) if n > 0 => out.push_str(&format!(
            "\n  {n} file(s) left out, because their kind usually holds secrets"
        )),
        _ => {}
    }
    out
}

fn found_text(got: &[(Repo, Result<Value>)], not: &[String]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut none = Vec::new();
    let mut missed = Vec::new();
    let mut size = 0;
    for (r, a) in got {
        let v = match a {
            Ok(v) => v,
            Err(e) => {
                missed.push(format!("{}: {e:#}", r.at()));
                continue;
            }
        };
        let names = v["names"].as_array();
        let hits = v["hits"].as_array();
        let n = names.or(hits).map_or(0, Vec::len);
        let large = v["large"].as_u64().unwrap_or(0);
        if n == 0 && large == 0 && v["more"] != true {
            none.push(r.at());
            continue;
        }
        let mut t = format!("{} at {}:", r.at(), commit(v));
        let mut left = 0;
        let lines = names
            .into_iter()
            .flatten()
            .map(|f| f.as_str().unwrap_or("").to_owned())
            .chain(hits.into_iter().flatten().map(|h| {
                format!(
                    "{}:{}: {}",
                    h[0].as_str().unwrap_or(""),
                    h[1],
                    h[2].as_str().unwrap_or("")
                )
            }));
        for l in lines {
            if size + l.len() > TEXT_MAX {
                left += 1;
                continue;
            }
            size += l.len();
            t.push_str("\n  ");
            t.push_str(&l);
        }
        if left > 0 || v["more"] == true {
            t.push_str("\n  There is more. To see it, search for less, or in one repository.");
        }
        if large > 0 {
            t.push_str(&format!("\n  {large} file(s) over 1 MB weren't searched."));
        }
        out.push(t);
    }
    if !none.is_empty() {
        out.push(format!("Nothing in {}.", none.join(", ")));
    }
    missed.extend(not.iter().cloned());
    if !missed.is_empty() {
        out.push(format!("Not searched:\n  {}", missed.join("\n  ")));
    }
    out.join("\n\n")
}

pub(crate) fn read_text(at: &str, v: &Value) -> String {
    let path = v["path"].as_str().unwrap_or("");
    if let Some(l) = v["folder"].as_array() {
        let names: Vec<&str> = l.iter().filter_map(|x| x.as_str()).collect();
        let more = names.len().saturating_sub(NAMES);
        return format!(
            "[{at} {}:{}/]\n{}{}",
            commit(v),
            path,
            names[..names.len().min(NAMES)].join("\n"),
            if more > 0 {
                format!("\nand {more} more; source_search with 'name' finds them")
            } else {
                String::new()
            }
        );
    }
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    let mut head = format!("[{at} {}:{path}", commit(v));
    if v["uncommitted"] == true {
        head.push_str(", with changes that aren't committed");
    }
    if n("from") > 1 || n("to") < n("total") {
        head.push_str(&format!(
            ", lines {} to {} of {}",
            n("from"),
            n("to"),
            n("total")
        ));
        if n("to") < n("total") {
            head.push_str(&format!("; go on with from: {}", n("to") + 1));
        }
    }
    format!("{head}]\n{}", v["text"].as_str().unwrap_or(""))
}

fn log_text(at: &str, v: &Value) -> String {
    let path = v["path"].as_str().unwrap_or("");
    let l = v["commits"].as_array().cloned().unwrap_or_default();
    if l.is_empty() {
        return format!("No commit in {at} changed {path:?}.");
    }
    let mut out = format!(
        "[{at} {}:{path}, {} commit{}]",
        commit(v),
        l.len(),
        if l.len() == 1 { "" } else { "s" }
    );
    for c in l {
        let f = |k: &str| c[k].as_str().unwrap_or("").to_owned();
        out.push_str(&format!("\n{} {} {}", f("commit"), f("date"), f("subject")));
        let body = f("body");
        if !body.is_empty() && out.len() < TEXT_MAX {
            out.push_str(&format!("\n    {}", body.replace('\n', "\n    ")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(dir: &Path) {
        let w = |p: &str, t: &str| {
            let at = dir.join(p);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, t).unwrap();
        };
        w("src/main.rs", "fn main() {\n    start();\n}\n");
        w("src/deep/a.rs", "// start here\n");
        w("deploy/app.yml", "name: app\n");
        w(".env", "TOKEN=abc\n");
        w("deploy/tls.KEY", "start\n");
        w(".gitignore", "local.txt\n");
        w("local.txt", "start\n");
        for a in [
            vec!["init", "-q"],
            vec!["add", "-A"],
            vec![
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-q",
                "-m",
                "Start the app\n\nBecause it has to run.",
            ],
        ] {
            crate::changes::git_ok(dir, &a).unwrap();
        }
    }

    #[test]
    fn a_repository_shows_its_own_files_and_no_others() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("r");
        std::fs::create_dir_all(&dir).unwrap();
        repo(&dir);
        std::fs::write(d.path().join("outside.txt"), "start\n").unwrap();
        let t = Tree::open(&dir).unwrap();
        assert_eq!(t.left_out, 2);
        let v = t.answer(&json!({ "what": "about" })).unwrap();
        assert_eq!(v["changed"], 0);
        assert_eq!(v["commit"].as_str().unwrap().len(), 12);
        assert!(about_text(&v).contains("src/ (2)"));

        let v = t.search("start", "", false).unwrap();
        let hits: Vec<&str> = v["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h[0].as_str().unwrap())
            .collect();
        assert_eq!(hits, ["src/deep/a.rs", "src/main.rs"]);
        assert!(t.search("(", "", false).is_err() && t.search("", "", false).is_err());

        for p in [
            ".env",
            "deploy/tls.KEY",
            "local.txt",
            "../outside.txt",
            "/etc/hosts",
            ".git/config",
            "src/../.env",
        ] {
            assert!(t.read(p, 1, None).is_err(), "{p}");
        }
        let v = t.read("src/main.rs", 2, Some(1)).unwrap();
        assert_eq!(v["text"], "    start();\n");
        assert_eq!((&v["to"], &v["total"]), (&json!(2), &json!(3)));
        assert_eq!(v["uncommitted"], false);
        assert!(read_text("r@n", &v).contains("go on with from: 3"));
        assert_eq!(
            t.read("src", 1, None).unwrap()["folder"],
            json!(["deep/ (1)", "main.rs"])
        );
        std::fs::write(dir.join("src/main.rs"), "changed\n").unwrap();
        assert_eq!(t.read("src/main.rs", 1, None).unwrap()["uncommitted"], true);

        let v = t.log("src/main.rs", 5).unwrap();
        assert_eq!(v["commits"][0]["subject"], "Start the app");
        assert_eq!(v["commits"][0]["body"], "Because it has to run.");
        assert_eq!(t.log("nothing", 5).unwrap()["commits"], json!([]));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_leads_only_to_a_listed_file() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("r");
        std::fs::create_dir_all(&dir).unwrap();
        repo(&dir);
        std::fs::write(d.path().join("outside.txt"), "x\n").unwrap();
        let link = |to: &str, at: &str| std::os::unix::fs::symlink(to, dir.join(at)).unwrap();
        link("../outside.txt", "out");
        link(".env", "env");
        link("local.txt", "ignored");
        link("src/main.rs", "good");
        let t = Tree::open(&dir).unwrap();
        for p in ["out", "env", "ignored"] {
            assert!(t.read(p, 1, None).is_err(), "{p}");
        }
        assert!(t.read("good", 1, None).is_ok());
    }

    #[test]
    fn names_match_by_part_or_by_pattern() {
        let m = |n: &str, f: &str| by_name(n).unwrap()(f);
        assert!(m("MAIN", "src/main.rs"));
        assert!(m("*.rs", "src/deep/a.rs"));
        assert!(m("src/**/*.rs", "src/main.rs") && m("src/**/*.rs", "src/deep/a.rs"));
        assert!(!m("src/*.rs", "src/deep/a.rs") && !m("*.rs", "a.rsx"));
        assert_eq!(
            bare_url("https://me:pw@example.com/a/b.git?x=1"),
            "https://example.com/a/b.git"
        );
        assert_eq!(
            bare_url("git@example.com:a/b.git"),
            "git@example.com:a/b.git"
        );
    }

    #[tokio::test]
    async fn an_agent_on_the_library_reads_a_source_and_never_writes_there() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let n = &node.inner;
        let lib = library::create(n, "Rust apps", "", None).unwrap();
        let repo_dir = t.path().join("lib");
        std::fs::create_dir_all(&repo_dir).unwrap();
        for name in ["keeper@lib", "other@lib"] {
            n.store
                .register_agent(
                    name,
                    &repo_dir,
                    "#lib",
                    "s",
                    None,
                    None,
                    aspen_core::Harness::Claude,
                )
                .unwrap();
        }
        crate::boards::patch_and_notify(
            n,
            &json!({ "id": "app", "name": "App", "settings": { "work": true } }),
        )
        .unwrap();
        crate::boards::patch_and_notify(
            n,
            &json!({ "id": lib, "layout": { "kind": "session", "id": "k", "agent": "keeper@lib" } }),
        )
        .unwrap();
        assert!(project(n, "keeper@lib", "App").is_none());
        library::add_source(n, &lib, "app", "the sign-in").unwrap();
        assert!(library::add_source(n, &lib, &lib, "").is_err());
        assert_eq!(project(n, "keeper@lib", "app").unwrap().id, "app");
        assert!(library::sources(n, &lib)[0].read_at.is_some());
        assert!(project(n, "other@lib", "app").is_none());

        let tools = crate::tools::build_tools(n.clone(), "keeper@lib".into());
        let app = |extra: Value| {
            let mut a = json!({ "project": "App" });
            for (k, v) in extra.as_object().unwrap() {
                a[k] = v.clone();
            }
            a
        };
        let got = tools.call("project_get", app(json!({}))).unwrap();
        assert!(!got.contains("Shared files"), "{got}");
        assert!(tools.call("work_list", app(json!({}))).is_ok());
        assert!(tools
            .call("work_add", app(json!({ "title": "x" })))
            .is_err());
        assert!(tools
            .call(
                "project_write",
                app(json!({ "path": "a.md", "content": "x" }))
            )
            .is_err());
        assert!(tools
            .call("project_get", json!({}))
            .unwrap()
            .contains("the sign-in"));

        library::drop_source(n, &lib, "app").unwrap();
        assert!(project(n, "keeper@lib", "app").is_none());
        // A late read doesn't bring it back.
        library::source_read(n, &lib, "app");
        assert!(library::sources(n, &lib).is_empty());
    }

    #[test]
    fn a_late_read_and_a_removal_both_count() {
        let base = Source {
            library: "l".into(),
            project: "p".into(),
            name: "P".into(),
            note: String::new(),
            at: 1.0,
            by: Default::default(),
            edited: 1.0,
            ask: vec![],
            edited_by: Default::default(),
            read_at: None,
            removed: false,
        };
        let gone = Source {
            edited: 5.0,
            removed: true,
            ..base.clone()
        };
        let read = Source {
            read_at: Some(9.0),
            ..base
        };
        let (a, b) = (Row::Source(gone), Row::Source(read));
        let one = library::merge(&a, &b).unwrap();
        assert_eq!(Some(&one), library::merge(&b, &a).as_ref());
        let Row::Source(s) = one else { panic!() };
        assert!(s.removed && s.read_at == Some(9.0));
    }
}
