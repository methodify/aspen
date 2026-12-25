//! Transcript replication (docs/REPLICATION.md, PROPOSALS-B §1), opt-in.
//!
//! A node with `replication.to = <peer>` streams the tail of every
//! session's transcript files — the main `<sid>.jsonl` and the session's
//! `<sid>/` folder (subagent transcripts, tool results) — to that peer
//! as they grow. The peer keeps them under `<data>/replicas/<node>/
//! <agent>/…` with a `replicas` row per file, so a session whose home
//! node is down can still be read from the console, and a move can start
//! from the copy instead of the (unreachable) original.
//!
//! Transport: two ops on the sealed link. `replica_offsets {agent}` asks
//! the peer how much of each file it holds (the source resumes from
//! there after a restart or a link outage); `replica_append {agent,
//! session_id, repo, title, ctx, rel, offset, data, truncate}` appends
//! one chunk. One chunk in flight per session, 256 KB each, a few per
//! tick, so a big backlog drains without starving the roster.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use aspen_wire::identity::RoleList;

use crate::node::NodeInner;

pub const CHUNK: u64 = 256 * 1024;
const CHUNKS_PER_TICK: usize = 6;
const TICK_SECS: u64 = 5;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReplicationSettings {
    /// Peer node that receives this node's transcripts. None: off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Repo handles to replicate; None: every repo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repos: Option<Vec<String>>,
    /// Refuse replicas from peers when false (default: accept).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accept: Option<bool>,
    /// Prune replicas untouched this long (default 30 days).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_days: Option<u64>,
}

impl ReplicationSettings {
    pub fn accepts(&self) -> bool {
        self.accept.unwrap_or(true)
    }
    pub fn keep_secs(&self) -> f64 {
        self.keep_days.unwrap_or(30) as f64 * 86400.0
    }
    pub fn includes(&self, handle: &str) -> bool {
        match &self.repos {
            Some(r) => r.iter().any(|h| h == handle),
            None => true,
        }
    }
}

/// What the source has confirmed the target holds, per agent and file.
#[derive(Default)]
pub struct SourceState {
    /// agent → (rel → bytes acknowledged). An agent absent here has not
    /// been asked about since the daemon (or the link) came up.
    pub sent: HashMap<String, HashMap<String, u64>>,
    /// The target the offsets were learned from; a change resets them.
    pub target: Option<String>,
    /// The same for project homes (Proposal J §4.6), keyed by
    /// [`home_key`].
    pub home: HashMap<String, HashMap<String, u64>>,
}

/// Where a session's pieces go: the personal target in `replication.to`,
/// or a project's home.
#[derive(Debug, Clone)]
enum Slot {
    Personal,
    Home { project: String },
}

fn home_key(target: &str, project: &str, agent: &str) -> String {
    format!("{target}\u{1}{project}\u{1}{agent}")
}

impl SourceState {
    fn known(&self, slot: &Slot, target: &str, agent: &str) -> Option<HashMap<String, u64>> {
        match slot {
            Slot::Personal => self.sent.get(agent).cloned(),
            Slot::Home { project } => self.home.get(&home_key(target, project, agent)).cloned(),
        }
    }
    fn entry(&mut self, slot: &Slot, target: &str, agent: &str) -> &mut HashMap<String, u64> {
        match slot {
            Slot::Personal => self.sent.entry(agent.to_owned()).or_default(),
            Slot::Home { project } => self
                .home
                .entry(home_key(target, project, agent))
                .or_default(),
        }
    }
    /// Forget what a home was known to hold (its link went down).
    fn forget_home(&mut self, target: &str) {
        let prefix = format!("{target}\u{1}");
        self.home.retain(|k, _| !k.starts_with(&prefix));
    }
}

/// The replicator: every few seconds, push what has grown.
pub fn spawn_replicator(inner: Arc<NodeInner>) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(TICK_SECS)).await;
            if inner
                .shutting_down
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                break;
            }
            if let Err(e) = tick(&inner).await {
                tracing::debug!(%e, "replication tick");
            }
            if let Err(e) = tick_homes(&inner).await {
                tracing::debug!(%e, "project home replication tick");
            }
            let _ = prune(&inner);
            let _ = prune_homes(&inner);
        }
    });
}

async fn tick(inner: &Arc<NodeInner>) -> Result<()> {
    let Some(dd) = inner.data_dir.clone() else {
        return Ok(());
    };
    let settings = crate::settings::load(&dd).replication;
    let Some(target) = settings.to.clone().filter(|t| !t.trim().is_empty()) else {
        inner.replication.lock().unwrap().sent.clear();
        return Ok(());
    };
    let Some(mesh) = inner.mesh() else {
        return Ok(());
    };
    if target == mesh.identity.node {
        return Ok(());
    }
    if !mesh.link_up(&target) {
        // Offsets learned before the outage may be stale (the target may
        // have pruned); ask again when the link returns.
        inner.replication.lock().unwrap().sent.clear();
        return Ok(());
    }
    {
        let mut st = inner.replication.lock().unwrap();
        if st.target.as_deref() != Some(&target) {
            st.sent.clear();
            st.target = Some(target.clone());
        }
    }
    let rows = inner.store.agents()?;
    let mut budget = CHUNKS_PER_TICK;
    for row in rows {
        if budget == 0 {
            break;
        }
        if row.moved_to.is_some() || !settings.includes(&row.channel) {
            continue;
        }
        push_agent(inner, &mesh, &target, &Slot::Personal, &row, &mut budget).await?;
    }
    Ok(())
}

/// The project homes this node's agents' transcripts go to (Proposal J
/// §4.6): for each project, the `service` nodes its role list names with
/// `service: project-home`, other than this node.
pub fn home_targets(inner: &Arc<NodeInner>) -> HashMap<String, Vec<String>> {
    let me = inner.node_name();
    let t = crate::holders::Projects::load(inner);
    let mut out = HashMap::new();
    for (id, f) in &t.by_id {
        let Some(list) = &f.list else {
            continue;
        };
        let homes: Vec<String> = list
            .service
            .iter()
            .filter(|s| s.service == PROJECT_HOME && s.name != me)
            .map(|s| s.name.clone())
            .collect();
        if !homes.is_empty() {
            out.insert(id.clone(), homes);
        }
    }
    out
}

/// What a role list's `service` entry says a project home does.
pub const PROJECT_HOME: &str = "project-home";

/// Push every local agent's transcript to the homes of the projects it
/// is on. Not `replication.to`'s settings: a home keeps the
/// organization's record, whatever this node's personal choice.
async fn tick_homes(inner: &Arc<NodeInner>) -> Result<()> {
    let homes = home_targets(inner);
    if homes.is_empty() {
        inner.replication.lock().unwrap().home.clear();
        return Ok(());
    }
    let Some(mesh) = inner.mesh() else {
        return Ok(());
    };
    let on = crate::holders::agent_projects(inner);
    let rows = inner.store.agents()?;
    let mut budget = CHUNKS_PER_TICK;
    let mut down: std::collections::HashSet<String> = Default::default();
    for row in rows {
        if row.moved_to.is_some() {
            continue;
        }
        for project in on.get(&row.name).into_iter().flatten() {
            for target in homes.get(project).into_iter().flatten() {
                if budget == 0 {
                    return Ok(());
                }
                if down.contains(target) {
                    continue;
                }
                if !mesh.link_up(target) {
                    inner.replication.lock().unwrap().forget_home(target);
                    down.insert(target.clone());
                    continue;
                }
                let slot = Slot::Home {
                    project: project.clone(),
                };
                if let Err(e) = push_agent(inner, &mesh, target, &slot, &row, &mut budget).await {
                    // One home refusing (or slow) doesn't stop the others.
                    tracing::debug!(%e, home = %target, project = %project, agent = %row.name, "project home append");
                    inner.replication.lock().unwrap().forget_home(target);
                    down.insert(target.clone());
                }
            }
        }
    }
    Ok(())
}

/// Send what has grown of one agent's session files to `target`.
async fn push_agent(
    inner: &Arc<NodeInner>,
    mesh: &crate::federation::MeshState,
    target: &str,
    slot: &Slot,
    row: &crate::store::AgentRow,
    budget: &mut usize,
) -> Result<()> {
    let Some(sid) = row.session_id.clone() else {
        return Ok(());
    };
    let files = inner.store_for(row.harness).files(&row.repo, &sid);
    if files.is_empty() {
        return Ok(());
    }
    let (offsets_op, append_op, project) = match slot {
        Slot::Personal => ("replica_offsets", "replica_append", None),
        Slot::Home { project } => (
            "project_replica_offsets",
            "project_replica_append",
            Some(project.clone()),
        ),
    };
    // A home's op names the agent in the body: the op's `agent` is one of
    // the answering node's own agents, and this one isn't the home's.
    let (op_agent, body_agent) = match slot {
        Slot::Personal => (row.name.as_str(), None),
        Slot::Home { .. } => ("", Some(row.name.as_str())),
    };
    // Learn what the target holds, once per agent per link-life.
    let known = inner
        .replication
        .lock()
        .unwrap()
        .known(slot, target, &row.name);
    let mut offsets = match known {
        Some(k) => k,
        None => {
            let v = mesh
                .api_call(
                    target,
                    offsets_op,
                    op_agent,
                    json!({ "project": project, "agent": body_agent }),
                    std::time::Duration::from_secs(20),
                )
                .await?;
            let m: HashMap<String, u64> = v
                .get("offsets")
                .and_then(|o| serde_json::from_value(o.clone()).ok())
                .unwrap_or_default();
            *inner
                .replication
                .lock()
                .unwrap()
                .entry(slot, target, &row.name) = m.clone();
            m
        }
    };
    let ctx = crate::migrate::PathCtx::local(&row.repo);
    for (rel, path) in files {
        if *budget == 0 {
            break;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        let size = meta.len();
        let have = offsets.get(&rel).copied().unwrap_or(0);
        let (mut offset, truncate) = if size < have {
            (0, true)
        } else {
            (have, false)
        };
        if size == have && !truncate {
            continue;
        }
        while (offset < size || truncate) && *budget > 0 {
            let len = (size - offset).min(CHUNK);
            let data = read_range(&path, offset, len)?;
            let v = mesh
                .api_call(
                    target,
                    append_op,
                    op_agent,
                    json!({
                        "project": project,
                        "agent": body_agent,
                        "session_id": sid,
                        "repo": row.channel,
                        "title": row.title,
                        "ctx": ctx,
                        "rel": rel,
                        "offset": offset,
                        "truncate": truncate && offset == 0,
                        "data": aspen_wire::b64::encode(&data),
                    }),
                    std::time::Duration::from_secs(60),
                )
                .await?;
            *budget -= 1;
            let acked = v
                .get("bytes")
                .and_then(|b| b.as_u64())
                .unwrap_or(offset + len);
            offset = acked;
            offsets.insert(rel.clone(), acked);
            inner
                .replication
                .lock()
                .unwrap()
                .entry(slot, target, &row.name)
                .insert(rel.clone(), acked);
            if truncate || len == 0 {
                break;
            }
        }
    }
    Ok(())
}

fn read_range(path: &Path, offset: u64, len: u64) -> Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len as usize];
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

// ── target side ─────────────────────────────────────────────────────────

pub fn replicas_root(data_dir: &Path) -> PathBuf {
    data_dir.join("replicas")
}

pub fn replica_dir(data_dir: &Path, node: &str, agent: &str) -> PathBuf {
    replicas_root(data_dir).join(safe(node)).join(safe(agent))
}

fn safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '@') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn safe_rel(rel: &str) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains('\\') {
            return Err(anyhow!("bad replica path {rel:?}"));
        }
        out.push(part);
    }
    Ok(out)
}

/// `replica_offsets`: how much of each of this agent's files we hold.
pub fn offsets(inner: &Arc<NodeInner>, from: &str, agent: &str) -> Result<Value> {
    let dd = inner
        .data_dir
        .clone()
        .ok_or_else(|| anyhow!("no data dir"))?;
    if !crate::settings::load(&dd).replication.accepts() {
        return Err(anyhow!("this node does not accept replicas"));
    }
    let rows = inner.store.replica_files(from, agent)?;
    let mut m = serde_json::Map::new();
    for (rel, bytes) in rows {
        // Trust the file, not the row, if they disagree (a crash mid-write).
        let p = replica_dir(&dd, from, agent).join(safe_rel(&rel)?);
        let actual = std::fs::metadata(&p).map(|x| x.len()).unwrap_or(0);
        m.insert(rel, json!(actual.min(bytes)));
    }
    Ok(json!({ "offsets": m }))
}

/// `replica_append`: append (or restart) one file.
pub fn append(inner: &Arc<NodeInner>, from: &str, agent: &str, body: &Value) -> Result<Value> {
    let dd = inner
        .data_dir
        .clone()
        .ok_or_else(|| anyhow!("no data dir"))?;
    if !crate::settings::load(&dd).replication.accepts() {
        return Err(anyhow!("this node does not accept replicas"));
    }
    let dir = replica_dir(&dd, from, agent);
    let (rel, bytes) = write_piece(&dir, body)?;
    inner
        .store
        .upsert_replica(&piece_row(from, agent, &rel, bytes, body))?;
    Ok(json!({ "bytes": bytes }))
}

/// Write one piece of a file under `dir`: `{rel, offset, truncate, data}`.
/// Returns the file and the bytes now held; behind the source, it says
/// where it is instead.
fn write_piece(dir: &Path, body: &Value) -> Result<(String, u64)> {
    let rel = body
        .get("rel")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("rel required"))?
        .to_owned();
    let offset = body.get("offset").and_then(|v| v.as_u64()).unwrap_or(0);
    let truncate = body
        .get("truncate")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let data = aspen_wire::b64::decode(body.get("data").and_then(|v| v.as_str()).unwrap_or(""))?;
    let path = dir.join(safe_rel(&rel)?);
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    use std::io::{Seek, SeekFrom, Write};
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(truncate)
        .open(&path)?;
    let cur = f.metadata()?.len();
    if !truncate && offset > cur {
        // We are behind what the source thinks; tell it where we are.
        return Ok((rel, cur));
    }
    f.seek(SeekFrom::Start(offset))?;
    f.write_all(&data)?;
    f.flush()?;
    let bytes = offset + data.len() as u64;
    f.set_len(bytes)?;
    Ok((rel, bytes))
}

fn piece_row(
    from: &str,
    agent: &str,
    rel: &str,
    bytes: u64,
    body: &Value,
) -> crate::store::ReplicaRow {
    let s = |k: &str| body.get(k).and_then(|v| v.as_str());
    crate::store::ReplicaRow {
        node: from.to_owned(),
        agent: agent.to_owned(),
        session_id: s("session_id").unwrap_or("").to_owned(),
        repo: s("repo").unwrap_or("").to_owned(),
        title: s("title").map(str::to_owned),
        ctx: body.get("ctx").cloned().unwrap_or(Value::Null),
        rel: rel.to_owned(),
        bytes,
        updated_at: crate::store::now_epoch(),
    }
}

// ── a project's home (Proposal J §4.6) ──────────────────────────────────

pub fn home_root(data_dir: &Path) -> PathBuf {
    data_dir.join("project-replicas")
}

pub fn home_dir(data_dir: &Path, project: &str, node: &str, agent: &str) -> PathBuf {
    home_root(data_dir)
        .join(safe(project))
        .join(safe(node))
        .join(safe(agent))
}

/// Whether this node, `me`, keeps a piece of `who`'s agent's transcript
/// for a project with role list `list`, and the person it's kept under.
/// `entry_person` is the person the project's `agents` list names for the
/// agent, if it lists it.
///
/// A home accepts when the list names it `project-home`, the sending
/// node's certificate names a person, that person is on the project (the
/// mesh's owner is on every project), and the agents list doesn't name
/// someone else. The sending node's person owns its agents.
pub fn home_accepts(
    list: Option<&RoleList>,
    me: &str,
    who: &crate::holders::Holder,
    entry_person: Option<&str>,
) -> Result<String> {
    let Some(list) = list else {
        return Err(anyhow!("that project has no role list, so it has no home"));
    };
    if !list
        .service
        .iter()
        .any(|s| s.name == me && s.service == PROJECT_HOME)
    {
        return Err(anyhow!("{me} isn't that project's home"));
    }
    if who.service {
        return Err(anyhow!("{} is a service node and has no agents", who.node));
    }
    let Some(person) = who.person.as_deref() else {
        return Err(anyhow!("{}'s certificate names no person", who.node));
    };
    if !who.mesh_owner && list.role_of(person).is_none() {
        return Err(anyhow!("{}'s person isn't on that project", who.node));
    }
    let key = crate::boards::holder_key(who);
    if entry_person.is_some_and(|p| p != key) {
        return Err(anyhow!("that project lists the agent as someone else's"));
    }
    Ok(key)
}

/// The person a project's `agents` list names for `address`, if it lists
/// it and hasn't removed it.
fn listed_person(inner: &NodeInner, project: &str, address: &str) -> Option<String> {
    let b = inner
        .store
        .boards(true)
        .ok()?
        .into_iter()
        .find(|b| b.id == project && !b.deleted)?;
    b.agents
        .as_ref()?
        .as_array()?
        .iter()
        .filter(|e| e.get("removed").and_then(|r| r.as_bool()) != Some(true))
        .find(|e| e.get("agent").and_then(|a| a.as_str()) == Some(address))
        .and_then(|e| e.get("person").and_then(|p| p.as_str()).map(str::to_owned))
}

/// The project, agent, and person a home op is about, once accepted.
fn home_check(inner: &NodeInner, from: &str, body: &Value) -> Result<(String, String, String)> {
    let project = body
        .get("project")
        .and_then(|v| v.as_str())
        .filter(|p| !p.is_empty())
        .ok_or_else(|| anyhow!("project required"))?;
    let agent = body
        .get("agent")
        .and_then(|v| v.as_str())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| anyhow!("agent required"))?;
    let t = crate::holders::Projects::load(inner);
    let list = t
        .by_id
        .get(project)
        .and_then(|f| f.list.clone())
        .or_else(|| {
            inner
                .mesh()
                .and_then(|m| m.role_list(project))
                .filter(|l| inner.mesh().is_some_and(|m| m.mesh_name() == l.org))
        });
    let who = crate::holders::peer(inner, from);
    let entry = listed_person(inner, project, &format!("{agent}@{from}"));
    let person = home_accepts(list.as_ref(), &inner.node_name(), &who, entry.as_deref())?;
    Ok((project.to_owned(), agent.to_owned(), person))
}

/// `project_replica_offsets {project, agent}`: how much of each file this
/// home holds.
pub fn home_offsets(inner: &Arc<NodeInner>, from: &str, body: &Value) -> Result<Value> {
    let dd = inner
        .data_dir
        .clone()
        .ok_or_else(|| anyhow!("no data dir"))?;
    let (project, agent, _) = home_check(inner, from, body)?;
    let mut m = serde_json::Map::new();
    for (rel, bytes) in inner.store.project_replica_files(&project, from, &agent)? {
        let p = home_dir(&dd, &project, from, &agent).join(safe_rel(&rel)?);
        let actual = std::fs::metadata(&p).map(|x| x.len()).unwrap_or(0);
        m.insert(rel, json!(actual.min(bytes)));
    }
    Ok(json!({ "offsets": m }))
}

/// `project_replica_append {project, agent, …}`: append (or restart) one
/// file, kept under the project and the sending node's person.
pub fn home_append(inner: &Arc<NodeInner>, from: &str, body: &Value) -> Result<Value> {
    let dd = inner
        .data_dir
        .clone()
        .ok_or_else(|| anyhow!("no data dir"))?;
    let (project, agent, person) = home_check(inner, from, body)?;
    let dir = home_dir(&dd, &project, from, &agent);
    let (rel, bytes) = write_piece(&dir, body)?;
    inner.store.upsert_project_replica(
        &project,
        &person,
        &piece_row(from, &agent, &rel, bytes, body),
    )?;
    Ok(json!({ "bytes": bytes }))
}

/// One agent's transcript a home holds for a project.
#[derive(Debug, Clone, Serialize)]
pub struct HomeTranscript {
    pub project: String,
    /// Whose it is: a person id, or `owner` for the mesh's owner.
    pub person: String,
    pub node: String,
    pub agent: String,
    pub session_id: String,
    pub repo: String,
    pub title: Option<String>,
    pub bytes: u64,
    pub files: usize,
    pub updated_at: f64,
    /// The session's main file, relative to its folder, when held.
    pub main: Option<String>,
}

pub fn home_list(inner: &NodeInner, project: Option<&str>) -> Vec<HomeTranscript> {
    let rows = inner.store.project_replicas(project).unwrap_or_default();
    let mut by: std::collections::BTreeMap<(String, String, String), HomeTranscript> =
        Default::default();
    for (p, person, r) in rows {
        let e = by
            .entry((p.clone(), r.node.clone(), r.agent.clone()))
            .or_insert_with(|| HomeTranscript {
                project: p.clone(),
                person: person.clone(),
                node: r.node.clone(),
                agent: r.agent.clone(),
                session_id: r.session_id.clone(),
                repo: r.repo.clone(),
                title: r.title.clone(),
                bytes: 0,
                files: 0,
                updated_at: 0.0,
                main: None,
            });
        e.bytes += r.bytes;
        e.files += 1;
        if r.updated_at > e.updated_at {
            e.updated_at = r.updated_at;
            e.session_id = r.session_id.clone();
            e.person = person.clone();
            if r.title.is_some() {
                e.title = r.title.clone();
            }
        }
        if r.rel.ends_with(&format!("{}.jsonl", r.session_id)) {
            e.main = Some(r.rel.clone());
        }
    }
    by.into_values().collect()
}

/// Who is reading a home's transcripts.
#[derive(Debug, Clone)]
pub enum Reader {
    /// This node's own token: the machine's operator, who can read the
    /// files on its disk anyway.
    Local,
    /// A person, by desk key, over a link.
    Person { key: String, person: Option<String> },
}

/// The reader of the request being served.
pub fn reader(inner: &NodeInner) -> Reader {
    match crate::caller::current() {
        None => Reader::Local,
        Some(c) if c.local => Reader::Local,
        Some(c) => {
            let who = crate::holders::peer(inner, &c.peer_name());
            Reader::Person {
                key: crate::boards::holder_key(&who),
                person: who.person,
            }
        }
    }
}

/// Whether `reader` may read `owner`'s transcript on a project with list
/// `list`, by the project's desk rules (Proposal J §4.6, teams design
/// "Sharing a desk"): its person always; another member only when the
/// project has open desks (`settings.open_desks`) and their role may run
/// agents.
pub fn may_read_home(list: Option<&RoleList>, reader: &Reader, owner: &str) -> bool {
    match reader {
        Reader::Local => true,
        Reader::Person { key, person } => {
            if key == owner {
                return true;
            }
            let Some(list) = list else {
                return false;
            };
            let open = list
                .settings
                .other
                .get("open_desks")
                .and_then(|v| v.as_bool())
                == Some(true);
            open && person.as_deref().is_some_and(|p| {
                list.allows(p, "agent.run.write", crate::store::now_epoch() as u64)
            })
        }
    }
}

fn project_list(inner: &NodeInner, project: &str) -> Option<RoleList> {
    crate::holders::Projects::load(inner)
        .by_id
        .get(project)
        .and_then(|f| f.list.clone())
}

/// The transcripts held for `project` that the request's reader may read.
pub fn home_visible(inner: &NodeInner, project: &str) -> Vec<HomeTranscript> {
    let r = reader(inner);
    let list = project_list(inner, project);
    home_list(inner, Some(project))
        .into_iter()
        .filter(|t| may_read_home(list.as_ref(), &r, &t.person))
        .collect()
}

/// The most of a held transcript one read returns.
pub const HOME_PIECE: u64 = 1024 * 1024;

/// `project_transcript {project, node, agent, rel?, offset?}`: a piece of
/// one held file (the main transcript when `rel` is absent), for a reader
/// the desk rules allow.
pub fn home_read(inner: &NodeInner, body: &Value) -> Result<Value> {
    let dd = inner
        .data_dir
        .clone()
        .ok_or_else(|| anyhow!("no data dir"))?;
    let s = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("");
    let (project, node, agent) = (s("project"), s("node"), s("agent"));
    let t = home_visible(inner, project)
        .into_iter()
        .find(|t| t.node == node && t.agent == agent)
        .ok_or_else(|| anyhow!("no transcript of @{agent}@{node} you may read is held here"))?;
    let rel = match body.get("rel").and_then(|v| v.as_str()) {
        Some(r) => r.to_owned(),
        None => t
            .main
            .clone()
            .ok_or_else(|| anyhow!("the main transcript isn't held yet"))?,
    };
    let path = home_dir(&dd, project, node, agent).join(safe_rel(&rel)?);
    let size = std::fs::metadata(&path)?.len();
    let offset = body
        .get("offset")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .min(size);
    let data = read_range(&path, offset, (size - offset).min(HOME_PIECE))?;
    Ok(json!({
        "project": project, "node": node, "agent": agent, "person": t.person,
        "rel": rel, "offset": offset, "size": size,
        "data": aspen_wire::b64::encode(&data),
    }))
}

/// Whether a transcript last written at `updated_at` is past a retention
/// of `days` (None: kept).
fn past_retention(updated_at: f64, days: Option<u64>, now: f64) -> bool {
    days.is_some_and(|d| updated_at < now - d as f64 * 86400.0)
}

/// Drop transcripts a project's list says to keep no longer
/// (`settings.transcript_retention_days`). A project with no such setting
/// keeps them.
pub fn prune_homes(inner: &Arc<NodeInner>) -> Result<()> {
    let Some(dd) = inner.data_dir.clone() else {
        return Ok(());
    };
    let t = crate::holders::Projects::load(inner);
    let now = crate::store::now_epoch();
    for h in home_list(inner, None) {
        let days = t
            .by_id
            .get(&h.project)
            .and_then(|f| f.list.as_ref())
            .and_then(|l| l.settings.transcript_retention_days);
        if past_retention(h.updated_at, days, now) {
            let _ = std::fs::remove_dir_all(home_dir(&dd, &h.project, &h.node, &h.agent));
            let _ = inner
                .store
                .delete_project_replica(&h.project, &h.node, &h.agent);
        }
    }
    Ok(())
}

/// A replica of one agent's session held here.
#[derive(Debug, Clone, Serialize)]
pub struct Replica {
    pub node: String,
    pub agent: String,
    pub session_id: String,
    pub repo: String,
    pub title: Option<String>,
    pub bytes: u64,
    pub files: usize,
    pub updated_at: f64,
    pub ctx: Value,
    /// The harness whose files these are (HARNESSES.md); claude until the
    /// source says otherwise.
    #[serde(default)]
    pub harness: aspen_core::Harness,
    /// The main transcript file, when held.
    #[serde(skip)]
    pub main: Option<PathBuf>,
    #[serde(skip)]
    pub dir: PathBuf,
}

pub fn list(inner: &Arc<NodeInner>) -> Vec<Replica> {
    let Some(dd) = inner.data_dir.clone() else {
        return Vec::new();
    };
    let rows = inner.store.replicas().unwrap_or_default();
    let mut by: std::collections::BTreeMap<(String, String), Replica> = Default::default();
    for r in rows {
        let key = (r.node.clone(), r.agent.clone());
        let dir = replica_dir(&dd, &r.node, &r.agent);
        let e = by.entry(key).or_insert_with(|| Replica {
            node: r.node.clone(),
            agent: r.agent.clone(),
            session_id: r.session_id.clone(),
            repo: r.repo.clone(),
            title: r.title.clone(),
            bytes: 0,
            files: 0,
            updated_at: 0.0,
            ctx: r.ctx.clone(),
            harness: aspen_core::Harness::default(),
            main: None,
            dir: dir.clone(),
        });
        e.bytes += r.bytes;
        e.files += 1;
        if r.updated_at > e.updated_at {
            e.updated_at = r.updated_at;
            e.session_id = r.session_id.clone();
            if r.title.is_some() {
                e.title = r.title.clone();
            }
            if !r.ctx.is_null() {
                e.ctx = r.ctx.clone();
            }
        }
        // The session's main file: Claude's `<sid>.jsonl`, Codex's
        // `sessions/<date>/rollout-<ts>-<sid>.jsonl` — both end in the id.
        if r.rel.ends_with(&format!("{}.jsonl", r.session_id)) {
            e.main = Some(dir.join(&r.rel));
        }
    }
    by.into_values().collect()
}

pub fn find(inner: &Arc<NodeInner>, node: &str, agent: &str) -> Option<Replica> {
    list(inner)
        .into_iter()
        .find(|r| r.node == node && r.agent == agent)
}

pub fn replica_json(r: &Replica, held_on: &str) -> Value {
    json!({
        "node": r.node,
        "agent": r.agent,
        "session_id": r.session_id,
        "repo": r.repo,
        "title": r.title,
        "bytes": r.bytes,
        "files": r.files,
        "as_of": r.updated_at,
        "held_on": held_on,
        "has_transcript": r.main.is_some(),
    })
}

/// Drop replicas nobody has written to in `keep_days`.
pub fn prune(inner: &Arc<NodeInner>) -> Result<()> {
    let Some(dd) = inner.data_dir.clone() else {
        return Ok(());
    };
    let keep = crate::settings::load(&dd).replication.keep_secs();
    let cutoff = crate::store::now_epoch() - keep;
    for r in list(inner) {
        if r.updated_at < cutoff {
            let _ = std::fs::remove_dir_all(&r.dir);
            let _ = inner.store.delete_replica(&r.node, &r.agent);
        }
    }
    Ok(())
}

/// Stage a bundle from a replica so `migrate::import` can install it as
/// a session here — tiers A and B, canonicalized with the source's
/// `PathCtx` so paths translate the same way a real export would.
pub fn stage_bundle(data_dir: &Path, r: &Replica) -> Result<PathBuf> {
    use crate::migrate::{BundleFile, Manifest, PathCtx};
    let ctx: PathCtx = serde_json::from_value(r.ctx.clone()).map_err(|_| {
        anyhow!(
            "replica of @{} carries no path context; it predates v0.16",
            r.agent
        )
    })?;
    let bundle_id = uuid::Uuid::new_v4().to_string();
    let dir = crate::migrate::staging_root(data_dir).join(format!("replica-{bundle_id}"));
    std::fs::create_dir_all(&dir)?;
    let mut files: Vec<BundleFile> = Vec::new();
    let sid = r.session_id.clone();
    for (rel, bytes) in files_in(&r.dir)? {
        let src = r.dir.join(&rel);
        let (tier, dest, out_rel) = if rel == format!("{sid}.jsonl") {
            ("A", "transcript", format!("transcript/{sid}.jsonl"))
        } else if rel.starts_with("sessions/") && rel.ends_with(".jsonl") {
            // Codex rollouts (the session's and its history base) keep
            // their date path (MIGRATION.md, Harnesses).
            ("A", "rollout", format!("rollout/{rel}"))
        } else if let Some(rest) = rel.strip_prefix(&format!("{sid}/")) {
            ("B", "sidechain", format!("sidechain/{rest}"))
        } else {
            continue;
        };
        let out = dir.join(&out_rel);
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p)?;
        }
        let texty = rel.ends_with(".jsonl")
            || rel.ends_with(".json")
            || rel.ends_with(".md")
            || rel.ends_with(".txt");
        if rel.ends_with(".jsonl") {
            crate::migrate::rewrite_jsonl_file(
                &src,
                &out,
                &|s| crate::migrate::canonicalize_str(s, &ctx),
                |_| (),
            )?;
        } else if texty {
            let text = std::fs::read_to_string(&src).unwrap_or_default();
            let canon = crate::migrate::rewrite_jsonl(&text, &|s| {
                crate::migrate::canonicalize_str(s, &ctx)
            });
            std::fs::write(&out, canon)?;
        } else {
            std::fs::copy(&src, &out)?;
        }
        files.push(BundleFile {
            tier: tier.into(),
            rel: out_rel,
            kind: if rel.ends_with(".jsonl") {
                "jsonl".into()
            } else if texty {
                "text".into()
            } else {
                "binary".into()
            },
            dest: dest.into(),
            canon_path: None,
            size: bytes,
        });
    }
    let manifest = Manifest {
        version: 1,
        bundle_id: bundle_id.clone(),
        created_at: crate::store::now_epoch(),
        source_node: r.node.clone(),
        source: ctx,
        harness_version: None,
        mode: "copy".into(),
        agent: crate::migrate::AgentSpec {
            name: r.agent.clone(),
            channel: r.repo.clone(),
            session_id: sid,
            charter: None,
            title: r.title.clone(),
            extra_args: None,
            repo_basename: r.repo.clone(),
            repo_origin: None,
            harness: r.harness,
        },
        tiers: vec!["A".into(), "B".into()],
        files,
        lineage: Vec::new(),
        bookmarks: Vec::new(),
        notes: vec![format!(
            "started from the replica held on this node; {} may still run the original",
            r.node
        )],
    };
    std::fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(dir)
}

/// Every file under a replica dir as `(rel, bytes)`.
fn files_in(dir: &Path) -> Result<Vec<(String, u64)>> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, prefix)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if p.is_dir() {
                stack.push((p, rel));
            } else if let Ok(m) = p.metadata() {
                out.push((rel, m.len()));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::holders::Holder;
    use aspen_wire::identity::{RoleMember, ServiceEntry};

    /// A project with Ana a builder, Bo an observer, and `home` its home.
    fn project(open_desks: bool) -> RoleList {
        let m = |p: &str, role: &str| RoleMember {
            person: p.into(),
            name: String::new(),
            role: role.into(),
            via: None,
        };
        let mut settings = aspen_wire::identity::RoleSettings::default();
        if open_desks {
            settings.other.insert("open_desks".into(), json!(true));
        }
        RoleList {
            v: 1,
            org: "acme".into(),
            project: "p".into(),
            serial: 1,
            issued_at: 0,
            not_after: u64::MAX,
            roles: aspen_wire::identity::starting_roles(),
            members: vec![m("ana", "builder"), m("bo", "observer"), m("cy", "builder")],
            service: vec![ServiceEntry {
                name: "home".into(),
                service: PROJECT_HOME.into(),
            }],
            settings,
        }
    }

    fn node(name: &str, person: Option<&str>) -> Holder {
        Holder {
            node: name.into(),
            person: person.map(str::to_owned),
            mesh_owner: false,
            service: false,
        }
    }

    #[test]
    fn a_home_keeps_a_members_transcript_under_their_name() {
        let l = project(false);
        let ana = node("ana-lt", Some("ana"));
        assert_eq!(home_accepts(Some(&l), "home", &ana, None).unwrap(), "ana");
        assert_eq!(
            home_accepts(Some(&l), "home", &ana, Some("ana")).unwrap(),
            "ana"
        );
        // An observer's node holds the project, so its agents count too.
        let bo = node("bo-lt", Some("bo"));
        assert_eq!(home_accepts(Some(&l), "home", &bo, None).unwrap(), "bo");
        // The mesh's owner is on every project.
        let owner = Holder {
            mesh_owner: true,
            ..node("own-lt", Some("bryon"))
        };
        assert_eq!(
            home_accepts(Some(&l), "home", &owner, None).unwrap(),
            "owner"
        );
    }

    #[test]
    fn a_home_refuses_what_isnt_the_senders_to_give() {
        let l = project(false);
        let ana = node("ana-lt", Some("ana"));
        // Not this project's home, or a project with no list.
        assert!(home_accepts(Some(&l), "other", &ana, None).is_err());
        assert!(home_accepts(None, "home", &ana, None).is_err());
        // A person who isn't on the project.
        assert!(home_accepts(Some(&l), "home", &node("eve-lt", Some("eve")), None).is_err());
        // A node with no person, and a service node.
        assert!(home_accepts(Some(&l), "home", &node("old", None), None).is_err());
        let svc = Holder {
            service: true,
            ..node("svc", Some("ana"))
        };
        assert!(home_accepts(Some(&l), "home", &svc, None).is_err());
        // The project lists the agent as someone else's.
        assert!(home_accepts(Some(&l), "home", &ana, Some("cy")).is_err());
        // A service entry that is something other than a home.
        let mut other = project(false);
        other.service[0].service = "backup".into();
        assert!(home_accepts(Some(&other), "home", &ana, None).is_err());
    }

    #[test]
    fn retention_drops_only_what_the_list_says() {
        let day = 86400.0;
        let now = 100.0 * day;
        assert!(!past_retention(now - 40.0 * day, None, now));
        assert!(!past_retention(now - 20.0 * day, Some(30), now));
        assert!(past_retention(now - 40.0 * day, Some(30), now));
    }

    #[test]
    fn a_held_transcript_is_read_only_by_its_person() {
        let l = project(false);
        let p = |key: &str| Reader::Person {
            key: key.into(),
            person: Some(key.into()),
        };
        assert!(may_read_home(Some(&l), &p("ana"), "ana"));
        assert!(!may_read_home(Some(&l), &p("cy"), "ana"));
        assert!(!may_read_home(Some(&l), &p("bo"), "ana"));
        // The mesh's owner reads their own, not Ana's.
        let owner = Reader::Person {
            key: "owner".into(),
            person: Some("bryon".into()),
        };
        assert!(may_read_home(Some(&l), &owner, "owner"));
        assert!(!may_read_home(Some(&l), &owner, "ana"));
        // The home's own operator reads what is on its disk.
        assert!(may_read_home(Some(&l), &Reader::Local, "ana"));
        // Open desks: builders see each other's; an observer still doesn't.
        let open = project(true);
        assert!(may_read_home(Some(&open), &p("cy"), "ana"));
        assert!(!may_read_home(Some(&open), &p("bo"), "ana"));
    }

    #[test]
    fn rel_paths_are_confined() {
        assert!(safe_rel("abc.jsonl").is_ok());
        assert!(safe_rel("abc/subagents/agent-1.jsonl").is_ok());
        assert!(safe_rel("../x").is_err());
        assert!(safe_rel("a/../../x").is_err());
        assert!(safe_rel("a\\b").is_err());
        assert!(safe_rel("").is_err());
    }

    #[test]
    fn walks_a_replica_dir() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("s.jsonl"), b"12345").unwrap();
        std::fs::create_dir_all(d.path().join("s/subagents")).unwrap();
        std::fs::write(d.path().join("s/subagents/agent-1.jsonl"), b"123").unwrap();
        let mut v = files_in(d.path()).unwrap();
        v.sort();
        assert_eq!(
            v,
            vec![
                ("s.jsonl".to_owned(), 5),
                ("s/subagents/agent-1.jsonl".to_owned(), 3)
            ]
        );
    }

    #[test]
    fn stages_a_bundle_with_canonical_paths() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("data");
        let rdir = d.path().join("replica");
        std::fs::create_dir_all(&rdir).unwrap();
        let ctx = crate::migrate::PathCtx {
            os: "unix".into(),
            home: "/home/alice".into(),
            repo: "/home/alice/src/hub".into(),
            project_dir: "/home/alice/.claude/projects/-home-alice-src-hub".into(),
            encoded: "-home-alice-src-hub".into(),
            tmp: "/tmp".into(),
            codex_home: String::new(),
        };
        std::fs::write(
            rdir.join("sid1.jsonl"),
            "{\"cwd\":\"/home/alice/src/hub\",\"type\":\"user\"}\n",
        )
        .unwrap();
        let r = Replica {
            node: "j1".into(),
            agent: "far@hub".into(),
            session_id: "sid1".into(),
            repo: "hub".into(),
            title: None,
            bytes: 10,
            files: 1,
            updated_at: 0.0,
            ctx: serde_json::to_value(&ctx).unwrap(),
            harness: aspen_core::Harness::Claude,
            main: Some(rdir.join("sid1.jsonl")),
            dir: rdir.clone(),
        };
        let out = stage_bundle(&data, &r).unwrap();
        let manifest: crate::migrate::Manifest =
            serde_json::from_slice(&std::fs::read(out.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest.mode, "copy");
        assert_eq!(manifest.files.len(), 1);
        assert_eq!(manifest.files[0].tier, "A");
        let staged = std::fs::read_to_string(out.join("transcript/sid1.jsonl")).unwrap();
        assert!(staged.contains("{{REPO}}"), "{staged}");
        assert!(!staged.contains("/home/alice"), "{staged}");
    }
}
