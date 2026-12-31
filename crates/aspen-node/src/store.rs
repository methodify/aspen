//! The bus store: SQLite, WAL, one per node.
//!
//! The store memorializes passively — sent, delivered (when, via what),
//! ingested (the runtime's replay ack) — and answers questions. It never
//! asks agents to file receipts; there is deliberately no ack primitive
//! (plumb's scar: a skipped protocol with a monitor attached manufactures
//! false signal).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};

const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS messages(
  id            INTEGER PRIMARY KEY,
  uuid          TEXT NOT NULL,
  thread        TEXT,
  sender        TEXT NOT NULL,
  recipient     TEXT NOT NULL,
  to_display    TEXT NOT NULL,
  urgency       TEXT NOT NULL CHECK(urgency IN ('gating','normal','notice','ambient')),
  body          TEXT NOT NULL,
  record_ref    TEXT,
  created_at    REAL NOT NULL,
  delivered_at  REAL,
  delivered_via TEXT,
  ingest_uuid   TEXT,
  ingested_at   REAL,
  post          TEXT
);
CREATE INDEX IF NOT EXISTS idx_pending ON messages(recipient, delivered_at);
CREATE INDEX IF NOT EXISTS idx_ingest ON messages(ingest_uuid);
CREATE UNIQUE INDEX IF NOT EXISTS idx_uuid ON messages(uuid);
CREATE INDEX IF NOT EXISTS idx_to_display ON messages(to_display, created_at);
CREATE TABLE IF NOT EXISTS agents(
  name            TEXT PRIMARY KEY,  -- the address: bare@repo-handle
  repo            TEXT NOT NULL,
  channel         TEXT NOT NULL,     -- the repo handle (== repo channel)
  session_id      TEXT,
  charter         TEXT,
  created_at      REAL NOT NULL,
  last_spawned_at REAL,
  title           TEXT,
  extra_args      TEXT,
  live            INTEGER NOT NULL DEFAULT 0,
  last_exit_code  INTEGER,
  last_exit_at    REAL
);
CREATE TABLE IF NOT EXISTS repos(
  path             TEXT PRIMARY KEY,
  skip_permissions INTEGER NOT NULL DEFAULT 0,
  added_at         REAL NOT NULL,
  last_used_at     REAL,
  handle           TEXT
);
CREATE TABLE IF NOT EXISTS channels(
  name        TEXT PRIMARY KEY,
  topic       TEXT,
  created_at  REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS channel_members(
  channel  TEXT NOT NULL,
  member   TEXT NOT NULL,
  PRIMARY KEY(channel, member)
);
CREATE INDEX IF NOT EXISTS idx_chanmem ON channel_members(channel);
CREATE TABLE IF NOT EXISTS bookmarks(
  id           INTEGER PRIMARY KEY,
  agent        TEXT NOT NULL,
  session_id   TEXT NOT NULL,
  message_uuid TEXT,
  label        TEXT,
  reason       TEXT NOT NULL,
  created_at   REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_bookmark_agent ON bookmarks(agent);
CREATE TABLE IF NOT EXISTS events(
  id     INTEGER PRIMARY KEY,
  ts     REAL NOT NULL,
  agent  TEXT NOT NULL,
  kind   TEXT NOT NULL,
  detail TEXT
);
CREATE INDEX IF NOT EXISTS idx_events_ts ON events(ts);
CREATE INDEX IF NOT EXISTS idx_events_agent ON events(agent, ts);
CREATE TABLE IF NOT EXISTS links(
  id         INTEGER PRIMARY KEY,
  src        TEXT NOT NULL,
  dst        TEXT NOT NULL,
  two_way    INTEGER NOT NULL DEFAULT 0,
  purpose    TEXT,
  urgency    TEXT,
  created_at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS lineage(
  child_session  TEXT PRIMARY KEY,
  parent_session TEXT NOT NULL,
  fork_message   TEXT,
  agent          TEXT NOT NULL,
  created_at     REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS boards(
  id         TEXT PRIMARY KEY,
  name       TEXT NOT NULL,
  layout     TEXT NOT NULL,
  updated_at REAL NOT NULL,
  deleted    INTEGER NOT NULL DEFAULT 0,
  query      TEXT
);
CREATE TABLE IF NOT EXISTS marketplaces(
  name       TEXT PRIMARY KEY,
  source     TEXT NOT NULL,
  added_at   REAL NOT NULL,
  updated_at REAL NOT NULL,
  deleted    INTEGER NOT NULL DEFAULT 0,
  library    TEXT
);
CREATE TABLE IF NOT EXISTS plugin_library(
  marketplace TEXT NOT NULL,
  plugin      TEXT NOT NULL,
  added_at    REAL NOT NULL,
  updated_at  REAL NOT NULL,
  deleted     INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(marketplace, plugin)
);
CREATE TABLE IF NOT EXISTS plugin_rules(
  id          TEXT PRIMARY KEY,
  marketplace TEXT NOT NULL,
  plugin      TEXT NOT NULL,
  scope_kind  TEXT NOT NULL,
  scope       TEXT NOT NULL,
  enabled     INTEGER NOT NULL DEFAULT 1,
  pin         TEXT,
  updated_at  REAL NOT NULL,
  deleted     INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS notices(
  id INTEGER PRIMARY KEY,
  ts REAL NOT NULL,
  agent TEXT NOT NULL,
  kind TEXT NOT NULL,
  title TEXT NOT NULL,
  body TEXT,
  link TEXT
);
CREATE INDEX IF NOT EXISTS idx_notices_id ON notices(id);
CREATE TABLE IF NOT EXISTS replicas(
  node TEXT NOT NULL,
  agent TEXT NOT NULL,
  rel TEXT NOT NULL,
  session_id TEXT NOT NULL,
  repo TEXT NOT NULL,
  title TEXT,
  ctx TEXT,
  bytes INTEGER NOT NULL,
  updated_at REAL NOT NULL,
  PRIMARY KEY(node, agent, rel)
);
CREATE TABLE IF NOT EXISTS project_blobs(
  project TEXT NOT NULL,
  sha TEXT NOT NULL,
  PRIMARY KEY(project, sha)
);
CREATE TABLE IF NOT EXISTS project_replicas(
  project TEXT NOT NULL,
  person TEXT NOT NULL,
  node TEXT NOT NULL,
  agent TEXT NOT NULL,
  rel TEXT NOT NULL,
  session_id TEXT NOT NULL,
  repo TEXT NOT NULL,
  title TEXT,
  ctx TEXT,
  bytes INTEGER NOT NULL,
  updated_at REAL NOT NULL,
  PRIMARY KEY(project, node, agent, rel)
);
CREATE TABLE IF NOT EXISTS repo_meshes(
  path TEXT NOT NULL,
  mesh TEXT NOT NULL,
  PRIMARY KEY(path, mesh)
);
CREATE TABLE IF NOT EXISTS templates(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  spec TEXT NOT NULL,
  updated_at REAL NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS skills(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  spec TEXT NOT NULL,
  updated_at REAL NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS harness_defaults(
  scope TEXT NOT NULL,
  harness TEXT NOT NULL,
  args TEXT NOT NULL,
  updated_at REAL NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(scope, harness)
);
CREATE TABLE IF NOT EXISTS inputs(
  id           INTEGER PRIMARY KEY,
  agent        TEXT NOT NULL,
  ingest_uuid  TEXT NOT NULL UNIQUE,
  ts           REAL NOT NULL,
  source       TEXT NOT NULL,   -- operator | bus | boundary
  text         TEXT NOT NULL,
  mid_turn     INTEGER NOT NULL DEFAULT 0,
  acked_at     REAL
);
CREATE INDEX IF NOT EXISTS idx_inputs_agent ON inputs(agent, ts);
CREATE TABLE IF NOT EXISTS push_subs(
  id INTEGER PRIMARY KEY,
  console TEXT NOT NULL,
  endpoint TEXT NOT NULL UNIQUE,
  p256dh TEXT NOT NULL,
  auth TEXT NOT NULL,
  kinds TEXT NOT NULL,
  created_at REAL NOT NULL,
  last_ok REAL,
  last_error TEXT
);
CREATE TABLE IF NOT EXISTS memory_base(
  repo TEXT NOT NULL,
  rel TEXT NOT NULL,
  content TEXT,
  deleted INTEGER NOT NULL DEFAULT 0,
  updated_at REAL NOT NULL,
  PRIMARY KEY(repo, rel)
);
CREATE TABLE IF NOT EXISTS seen_sessions(
  repo       TEXT NOT NULL,
  session_id TEXT NOT NULL,
  PRIMARY KEY(repo, session_id)
);
CREATE TABLE IF NOT EXISTS adoptions(
  id             INTEGER PRIMARY KEY,
  repo           TEXT NOT NULL,
  session_id     TEXT NOT NULL UNIQUE,
  kind           TEXT NOT NULL,
  of_agent       TEXT,
  parent_session TEXT,
  fork_message   TEXT,
  title          TEXT,
  entrypoint     TEXT,
  first_seen     REAL NOT NULL,
  resolved       TEXT,
  resolved_at    REAL,
  resolved_as    TEXT
);
";

pub fn now_epoch() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct InputRow {
    pub ingest_uuid: String,
    pub ts: f64,
    pub source: String,
    pub text: String,
    pub mid_turn: bool,
    pub acked_at: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct StoredMessage {
    pub id: i64,
    pub uuid: String,
    pub thread: Option<String>,
    pub sender: String,
    pub recipient: String,
    pub to_display: String,
    pub urgency: String,
    pub body: String,
    pub record_ref: Option<String>,
    pub created_at: f64,
    pub delivered_at: Option<f64>,
    pub delivered_via: Option<String>,
    pub ingested_at: Option<f64>,
    pub post: Option<String>,
}

impl StoredMessage {
    /// The message as the console and peers read it.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "uuid": self.uuid,
            "sender": self.sender,
            "recipient": self.recipient,
            "to_display": self.to_display,
            "urgency": self.urgency,
            "body": self.body,
            "thread": self.thread,
            "record": self.record_ref,
            "created_at": self.created_at,
            "delivered_at": self.delivered_at,
            "delivered_via": self.delivered_via,
            "ingested_at": self.ingested_at,
            "post": self.post,
        })
    }
}

/// One logical channel post (a fan-out collapsed to a single entry).
#[derive(Debug, Clone)]
pub struct ChannelPost {
    pub post: String,
    pub sender: String,
    pub urgency: String,
    pub body: String,
    pub thread: Option<String>,
    pub record_ref: Option<String>,
    pub created_at: f64,
    pub recipients: i64,
    pub delivered: i64,
    pub ingested: i64,
}

#[derive(Debug, Clone)]
pub struct RepoRow {
    pub path: PathBuf,
    pub skip_permissions: bool,
    pub last_used_at: Option<f64>,
    /// The repo's handle: its address segment and channel name. Defaults
    /// to the directory basename, unique per node, operator-renamable.
    pub handle: String,
}

/// A board: a named split-tree layout of panes (PROPOSALS-2026-09 §6).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Board {
    pub id: String,
    pub name: String,
    /// A desk's layout (Proposal J §4.4): null in the project record, set
    /// only in a board served to a console with its person's desk.
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub layout: serde_json::Value,
    /// A dynamic board's fleet query (panes are computed by the console).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<serde_json::Value>,
    /// Pair mode (BOARDS.md §pairs): `[[paneA, paneB], …]` — two panes'
    /// sessions joined on a bus thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairs: Option<serde_json::Value>,
    /// The bench (PROPOSALS-2026-10-T §3): members not shown right now,
    /// `[{agent, at, slot?}, …]`. Still the team: board-mates read it
    /// beside the layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bench: Option<serde_json::Value>,
    /// The tabs' order (PROPOSALS-2026-10-U §U-4): agent addresses; members
    /// it does not name follow in layout order. The layout does not move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_order: Option<serde_json::Value>,
    /// A project's life (PROPOSALS-2026-11-A §A-1): active | paused |
    /// archived. None reads as active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<serde_json::Value>,
    /// The project's charter, to every member at spawn (A-2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub charter: Option<serde_json::Value>,
    /// The operator's notes; never shown to agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<serde_json::Value>,
    /// The rail: `{shown, order}`, synced like the rest (A-7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rail: Option<serde_json::Value>,
    /// Folders served to the project's members (PROPOSALS-2026-11-C §C-3):
    /// `[{node, path}]`, each applied on its node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roots: Option<serde_json::Value>,
    /// Folders kept in sync with part of the project's files
    /// (PROPOSALS-2026-12-C): `[{id, node, path, prefix, mirror_deletes,
    /// cap_mb, label}]`, each kept by its node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<serde_json::Value>,
    /// Pinned files and folders in the members' repos
    /// (PROPOSALS-2026-12-E §E-1): `[{id, node, repo, repo_name, path,
    /// kind, label?, by, at, removed?, edited?}]`, a set merged by id
    /// like the decisions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pins: Option<serde_json::Value>,
    /// The project's settings (PROPOSALS-2026-12-F): an object, e.g.
    /// `{continue_at_reset: true}`, replaced whole like the charter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<serde_json::Value>,
    /// The team's decisions (§5): `[{id, at, by, text, pinned, edited?}]`,
    /// a set merged by id, never a value replaced whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decisions: Option<serde_json::Value>,
    /// The project's memory (PROPOSALS-2026-12-G §G2): keyed notes
    /// `[{id, key, text, type, by, at, edited, removed?}]`, the id being
    /// the key; a set merged by id like the decisions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<serde_json::Value>,
    /// Who answers for the project (asking.rs): `[{id, agent, node, person,
    /// person_name, text, text_by, at, edited, removed?}]`, a set merged by
    /// id. An entry permits nothing by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<serde_json::Value>,
    /// The project's code (code.rs): its parts, `[{id, name, what, kept,
    /// origin?, by, at, edited, removed?}]`, and the machines that have one,
    /// `[{id, of, node, person, person_name, at, edited, removed?}]`. A set
    /// merged by id. An entry permits nothing by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<serde_json::Value>,
    /// Where the project went, or where it came from, when a person joined
    /// it to an organization (join.rs): a set merged by id. An entry permits
    /// nothing by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joins: Option<serde_json::Value>,
    /// The project's goal (project_goal.rs), replaced whole like the charter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<serde_json::Value>,
    /// Who made the last change: person, console, and node
    /// (PROPOSALS-2026-12-I Part 2 §5.2). Merged like any field; a write
    /// that changes nothing else doesn't change it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_by: Option<serde_json::Value>,
    /// Field-level last-writer-wins (A-9): each field's hybrid-clock
    /// stamp. Absent on a row from a node before v0.53.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamps: Option<serde_json::Value>,
    pub updated_at: f64,
    #[serde(default)]
    pub deleted: bool,
    /// The mesh the project belongs to (Proposal J §4.1): set when it is
    /// made and never changed, so a merge keeps the first one a node saw.
    /// Its project state syncs only with that mesh's peers. None on a row
    /// from before J2: the primary mesh's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<String>,
    /// The person who made the project (their id), set once like `mesh`.
    /// Until the project has a role list, only their nodes hold it
    /// (Proposal J §4.2). None on a project from before J3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<String>,
    /// Which agents are on the project (Proposal J §4.4): entries from
    /// [`agent_entry`], merged as a set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<serde_json::Value>,
}

/// A project this node was removed from (Proposal J §4.5).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RemovedProject {
    pub id: String,
    pub name: String,
    pub mesh: String,
    pub at: f64,
    /// `hide` (the copy is kept, read-only) or `delete`.
    pub mode: String,
}

/// The fields a board merges one by one (PROPOSALS-2026-11-A §A-9).
pub const BOARD_FIELDS: &[&str] = &[
    "name",
    "query",
    "status",
    "charter",
    "notes",
    "agents",
    "decisions",
    "roots",
    "links",
    "pins",
    "settings",
    "memory",
    "answers",
    "code",
    "joins",
    "goal",
    "edited_by",
    "deleted",
];

/// A desk's fields (Proposal J §4.4): one person's arrangement of one
/// project, kept in `desks`, not in the project record. `bench` keeps
/// only where a benched pane sat; who is on the bench is derived.
pub const DESK_FIELDS: &[&str] = &["layout", "tab_order", "rail", "pairs", "bench"];

/// An agent's person lets it answer other people for a project (asking.rs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permit {
    pub agent: String,
    pub project: String,
    pub allowance: u64,
    /// The person's other MCP servers a copy may use for this project, as
    /// `Spec::allow` names them.
    pub tools: Vec<String>,
    /// A copy gets Aspen's own reading tools (copytools.rs).
    pub aspen: bool,
}

/// One question from another person, as the agent's person sees it.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Asked {
    pub agent: String,
    pub project: String,
    pub project_name: String,
    pub copy: String,
    pub ts: f64,
    pub person: String,
    pub person_name: String,
    pub role: String,
    /// The asking agent, by its node's word.
    pub by: String,
    pub question: String,
    #[serde(default)]
    pub answer: String,
    /// Why there's no answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// What it counts for against the allowance.
    #[serde(default)]
    pub counted: u64,
    /// The MCP tools the copy called for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<crate::sidecopy::Use>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
}

/// The desk key of the mesh's owner (and of everyone before people).
pub const OWNER_DESK: &str = "owner";

/// Merge a desk over the held one, field by field: from the console an
/// edit is stamped `now`; from a peer the later stamp wins (a tie to the
/// larger value).
pub fn merge_desk_json(
    cur: Option<&serde_json::Value>,
    inc: &serde_json::Value,
    console: bool,
    now: f64,
) -> serde_json::Value {
    use serde_json::{json, Map, Value};
    let null = Value::Null;
    let st = |b: Option<&Value>, f: &str| -> Option<f64> {
        b.and_then(|b| b.get("stamps"))
            .and_then(|s| s.get(f))
            .and_then(|t| t.as_f64())
    };
    let mut out = Map::new();
    let mut stamps = Map::new();
    for &f in DESK_FIELDS {
        let cv = cur.and_then(|c| c.get(f)).unwrap_or(&null);
        let cs = st(cur, f).unwrap_or(0.0);
        let present = inc.get(f).is_some();
        let iv = inc.get(f).unwrap_or(&null);
        let (v, t) = if console {
            if present && (iv != cv || cur.is_none()) {
                (iv.clone(), now)
            } else {
                (cv.clone(), cs)
            }
        } else {
            match st(Some(inc), f) {
                Some(t)
                    if t > cs
                        || (t == cs
                            && !iv.is_null()
                            && (cv.is_null()
                                || serde_json::to_string(iv).unwrap_or_default()
                                    > serde_json::to_string(cv).unwrap_or_default())) =>
                {
                    (iv.clone(), t)
                }
                _ => (cv.clone(), cs),
            }
        };
        if !v.is_null() {
            out.insert(f.to_owned(), v);
        }
        if t > 0.0 {
            stamps.insert(f.to_owned(), json!(t));
        }
    }
    out.insert("stamps".into(), Value::Object(stamps));
    Value::Object(out)
}

/// The agents named in a layout and a bench: the membership a board had
/// before Proposal J §4.4.
pub fn panes_and_bench(
    layout: &serde_json::Value,
    bench: Option<&serde_json::Value>,
) -> Vec<String> {
    let mut out = Vec::new();
    crate::topology::layout_agents(layout, &mut out);
    for e in bench.and_then(|b| b.as_array()).into_iter().flatten() {
        if let Some(a) = e.get("agent").and_then(|a| a.as_str()) {
            if !out.iter().any(|x| x == a) {
                out.push(a.to_owned());
            }
        }
    }
    out
}

/// An `agents` entry (Proposal J §4.4): `{id, agent, node, person,
/// added_by, at}`, merged as a set by `id` (the agent's address); a
/// removal is the entry with `removed: true` and a later `edited`.
pub fn agent_entry(agent: &str, person: &str, added_by: &str, at: f64) -> serde_json::Value {
    let node = agent.rsplit_once('@').map(|(_, n)| n).unwrap_or("");
    serde_json::json!({
        "id": agent, "agent": agent, "node": node, "person": person,
        "added_by": added_by, "at": at, "edited": at,
    })
}

/// The agents on a project now: its `agents` entries not removed.
pub fn live_agents(agents: Option<&serde_json::Value>) -> Vec<String> {
    agents
        .and_then(|a| a.as_array())
        .into_iter()
        .flatten()
        .filter(|e| e.get("removed").and_then(|r| r.as_bool()) != Some(true))
        .filter_map(|e| e.get("agent").and_then(|a| a.as_str()).map(str::to_owned))
        .collect()
}

/// Merge two decision lists (PROPOSALS-2026-11-A §5): the union by id;
/// for one id the later edit (`edited`, else `at`), a tie to the larger
/// JSON so every node picks the same. Oldest first.
pub fn merge_decisions(a: &serde_json::Value, b: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    let mut by: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();
    let when = |d: &Value| {
        d.get("edited")
            .and_then(|t| t.as_f64())
            .or_else(|| d.get("at").and_then(|t| t.as_f64()))
            .unwrap_or(0.0)
    };
    for d in a
        .as_array()
        .into_iter()
        .flatten()
        .chain(b.as_array().into_iter().flatten())
    {
        let Some(id) = d.get("id").and_then(|i| i.as_str()) else {
            continue;
        };
        let take = match by.get(id) {
            None => true,
            Some(cur) => {
                let (tc, td) = (when(cur), when(d));
                td > tc
                    || (td == tc
                        && serde_json::to_string(d).unwrap_or_default()
                            > serde_json::to_string(cur).unwrap_or_default())
            }
        };
        if take {
            by.insert(id.to_owned(), d.clone());
        }
    }
    let mut out: Vec<Value> = by.into_values().collect();
    out.sort_by(|x, y| {
        let at = |d: &Value| d.get("at").and_then(|t| t.as_f64()).unwrap_or(0.0);
        at(x)
            .partial_cmp(&at(y))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    if out.is_empty() {
        Value::Null
    } else {
        Value::Array(out)
    }
}

/// Merge an incoming board (JSON) over the held one, field by field.
///
/// - From a **peer**: each field takes the side with the later stamp. A
///   row with no stamps (a node before v0.53) stamps every field it
///   carries with its `updated_at`; a field it does not carry is kept,
///   except `query` and `pairs`, which such a row replaced whole.
/// - From the **console**: it sends a patch, only the fields the operator
///   changed (an older console sends the whole board), so a field present
///   and different is an edit, stamped `now`; a field it does not send is
///   kept. A console that held a stale copy of a field it did not touch
///   therefore cannot revert a newer edit made elsewhere.
pub fn merge_board_json(
    cur: Option<&serde_json::Value>,
    inc: &serde_json::Value,
    console: bool,
    now: f64,
) -> serde_json::Value {
    use serde_json::{json, Map, Value};
    let null = Value::Null;
    let stamp_of = |b: &Value, f: &str| -> Option<f64> {
        b.get("stamps")
            .and_then(|s| s.get(f))
            .and_then(|t| t.as_f64())
    };
    let cur_t = cur
        .and_then(|c| c.get("updated_at"))
        .and_then(|t| t.as_f64())
        .unwrap_or(0.0);
    let inc_t = inc
        .get("updated_at")
        .and_then(|t| t.as_f64())
        .unwrap_or(0.0);
    let inc_has_stamps = inc.get("stamps").is_some_and(|s| s.is_object());
    let mut out = Map::new();
    let mut stamps = Map::new();
    for &f in BOARD_FIELDS {
        let cv = cur.and_then(|c| c.get(f)).unwrap_or(&null);
        let cs = cur.and_then(|c| stamp_of(c, f)).unwrap_or(cur_t);
        let iv = inc.get(f).unwrap_or(&null);
        // Nobody clears one of these to nothing at all (the charter becomes
        // an empty text), so nothing there means that nobody wrote it,
        // whatever its stamp says. Up to v0.78.0 a node that joined an
        // organization's project stamped them when it made its record, which
        // hid what others had written before.
        let unwritten =
            |v: &Value| v.is_null() && matches!(f, "settings" | "charter" | "notes" | "goal");
        let cs = if unwritten(cv) && !iv.is_null() {
            0.0
        } else {
            cs
        };
        let present = inc.get(f).is_some();
        let (v, t) = if matches!(
            f,
            "decisions" | "pins" | "memory" | "agents" | "answers" | "code" | "joins"
        ) && cur.is_some()
        {
            // A set: whoever sends it adds to it.
            let v = merge_decisions(cv, iv);
            let t = if v == *cv {
                cs
            } else if console {
                now
            } else {
                stamp_of(inc, f).unwrap_or(inc_t).max(cs)
            };
            (v, t)
        } else if cur.is_none() {
            (
                iv.clone(),
                if console {
                    now
                } else {
                    stamp_of(inc, f).unwrap_or(inc_t)
                },
            )
        } else if console {
            if present && iv != cv {
                (iv.clone(), now)
            } else {
                (cv.clone(), cs)
            }
        } else if inc_has_stamps {
            // A tie (two edits stamped at the same instant) goes to the
            // larger value (never to an absent one), so both sides pick the same.
            match stamp_of(inc, f).filter(|_| !unwritten(iv) || cv.is_null()) {
                Some(t)
                    if t > cs
                        || (t == cs
                            && !iv.is_null()
                            && (cv.is_null()
                                || serde_json::to_string(iv).unwrap_or_default()
                                    > serde_json::to_string(cv).unwrap_or_default())) =>
                {
                    (iv.clone(), t)
                }
                _ => (cv.clone(), cs),
            }
        } else if (present || matches!(f, "query" | "pairs")) && inc_t > cs {
            (iv.clone(), inc_t)
        } else {
            (cv.clone(), cs)
        };
        // Few projects have one, and a node that doesn't know the field
        // would never agree on the record because of its stamp.
        if f == "joins" && v.is_null() {
            continue;
        }
        if !v.is_null() {
            out.insert(f.to_owned(), v);
        }
        stamps.insert(f.to_owned(), json!(t));
    }
    let updated = stamps
        .values()
        .filter_map(|t| t.as_f64())
        .fold(0.0_f64, f64::max);
    out.insert("id".into(), inc.get("id").cloned().unwrap_or(null));
    if !out.contains_key("name") {
        out.insert("name".into(), json!(""));
    }
    if !out.contains_key("deleted") {
        out.insert("deleted".into(), json!(false));
    }
    // The mesh and the creator are set once (Proposal J §4.1, §4.2): the
    // one held wins, else the incoming one.
    for f in ["mesh", "creator"] {
        if let Some(m) = cur
            .and_then(|c| c.get(f))
            .filter(|m| m.is_string())
            .or_else(|| inc.get(f).filter(|m| m.is_string()))
        {
            out.insert(f.into(), m.clone());
        }
    }
    out.insert("stamps".into(), Value::Object(stamps));
    out.insert("updated_at".into(), json!(updated));
    Value::Object(out)
}

/// One entry in the fleet event log.
/// A session template (PLUGINS.md §templates): a named recipe, synced
/// mesh-wide like boards. `spec` is the recipe as JSON: `{repo?, model?,
/// permission?, charter?, extra_args?, plugins: [{marketplace, plugin,
/// pin?}], board?: {id, mode}}`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Template {
    pub id: String,
    pub name: String,
    pub spec: serde_json::Value,
    pub updated_at: f64,
    #[serde(default)]
    pub deleted: bool,
}

/// A harness's default CLI args, mesh-wide (`scope = "mesh"`) or for one
/// node (`scope = "node:<name>"`), synced like templates
/// (PROPOSALS-MCP.md §5; SYNC.md §4).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HarnessDefault {
    pub scope: String,
    pub harness: String,
    pub args: String,
    pub updated_at: f64,
    #[serde(default)]
    pub deleted: bool,
    /// Claude: where the agents compact, in tokens (passed as
    /// `CLAUDE_CODE_AUTO_COMPACT_WINDOW` at start). None: Claude's own
    /// settings decide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_window: Option<u64>,
}

/// The last content both sides of a memory sync agreed on (MEMORY.md).
#[derive(Debug, Clone)]
pub struct MemoryBase {
    pub content: Option<String>,
    pub deleted: bool,
    pub updated_at: f64,
}

/// One replicated file (REPLICATION.md): a peer's session file held here.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ReplicaRow {
    pub node: String,
    pub agent: String,
    pub session_id: String,
    pub repo: String,
    pub title: Option<String>,
    pub ctx: serde_json::Value,
    pub rel: String,
    pub bytes: u64,
    pub updated_at: f64,
}

/// A notice (PROPOSALS-B §3): a moment the operator may want told about.
/// A browser's Web Push subscription, registered by a console
/// (PROPOSALS-2026-09-D.md §4).
#[derive(Debug, Clone, serde::Serialize)]
pub struct PushSub {
    pub id: i64,
    pub console: String,
    pub endpoint: String,
    #[serde(skip_serializing)]
    pub p256dh: String,
    #[serde(skip_serializing)]
    pub auth: String,
    pub kinds: Vec<String>,
    pub created_at: f64,
    pub last_ok: Option<f64>,
    pub last_error: Option<String>,
    /// The sender key the console gave with its subscription (JSON, a
    /// `push::Vapid`), when it did: the subscription was made with that
    /// key, so only it can deliver. Absent for subscriptions made with
    /// the node's own key. Never serialized.
    #[serde(skip_serializing)]
    pub vapid: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Notice {
    pub id: i64,
    pub ts: f64,
    pub agent: String,
    pub kind: String,
    pub title: String,
    pub body: Option<String>,
    pub link: Option<String>,
    /// The person it is for, `person:<id>`; none is the node owner's.
    pub person: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct FleetEvent {
    pub id: i64,
    pub ts: f64,
    pub agent: String,
    pub kind: String,
    pub detail: serde_json::Value,
}

/// What an agent's recorded turns cost.
#[derive(Debug, Clone, Default)]
pub struct TurnCosts {
    /// In the range asked for: the cost, the turns, and how many of them
    /// the runtime priced.
    pub window: f64,
    pub window_turns: i64,
    pub window_priced: i64,
    /// Every turn on record.
    pub all: f64,
    pub priced: i64,
    /// The running total at the last priced turn, and its session (turns
    /// before v0.76 don't name one).
    pub last_total: Option<f64>,
    pub last_session: Option<String>,
    /// Questions to the agent's side copies, which leave no transcript: in
    /// the range, and in all.
    pub side_window: SideCosts,
    pub side: SideCosts,
}

/// What side copies used (consult.rs).
#[derive(Debug, Clone, Default)]
pub struct SideCosts {
    pub asked: i64,
    pub priced: i64,
    pub cost: f64,
    /// By model; "" before v0.82, which didn't record it: new, cached, and
    /// written tokens, and calls.
    pub tokens: std::collections::BTreeMap<String, [u64; 4]>,
}

impl SideCosts {
    fn add(&mut self, d: &serde_json::Value) {
        let n = |k: &str| d[k].as_u64().unwrap_or(0);
        self.asked += 1;
        if let Some(c) = d["cost_usd"].as_f64() {
            self.priced += 1;
            self.cost += c;
        }
        let t = self
            .tokens
            .entry(d["model"].as_str().unwrap_or("").to_owned())
            .or_default();
        let new = [
            n("tokens_new"),
            n("tokens_cached"),
            n("tokens_out"),
            n("rounds").max(1),
        ];
        for (a, b) in t.iter_mut().zip(new) {
            *a += b;
        }
    }
}

/// A session that appeared outside Aspen and relates to an agent: a fork
/// of its head, or its head being driven from elsewhere (adoption.rs).
#[derive(Debug, Clone, serde::Serialize)]
pub struct Adoption {
    pub id: i64,
    pub repo: PathBuf,
    pub session_id: String,
    /// fork | resumed
    pub kind: String,
    pub of_agent: Option<String>,
    pub parent_session: Option<String>,
    pub fork_message: Option<String>,
    pub title: Option<String>,
    pub entrypoint: Option<String>,
    pub first_seen: f64,
    /// carry | split | ignore | revive, once answered.
    pub resolved: Option<String>,
    pub resolved_at: Option<f64>,
    /// The agent that took the session (split/carry).
    pub resolved_as: Option<String>,
}

/// A declared pathway between two endpoints (see topology.rs).
#[derive(Debug, Clone, serde::Serialize)]
pub struct Link {
    pub id: i64,
    pub src: String,
    pub dst: String,
    pub two_way: bool,
    pub purpose: Option<String>,
    pub urgency: Option<String>,
    pub created_at: f64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Bookmark {
    pub id: i64,
    pub session_id: String,
    pub message_uuid: Option<String>,
    pub label: Option<String>,
    /// "branch" (the tip left behind by branch-here), "swap" (the tip left
    /// behind by resuming a bookmark), or "manual".
    pub reason: String,
    pub created_at: f64,
}

/// A message waiting for the agent's next turn (PROPOSALS-2026-12-F §F3).
#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct QueuedInput {
    pub id: String,
    pub text: String,
    pub at: f64,
    pub ord: f64,
}

#[derive(Debug, Clone)]
pub struct AgentRow {
    pub name: String,
    pub repo: PathBuf,
    pub channel: String,
    pub session_id: Option<String>,
    pub charter: Option<String>,
    /// Operator-set display title (the agent name stays the bus identity).
    pub title: Option<String>,
    /// Per-session harness CLI args (a raw string, split at spawn time);
    /// re-applied on revive. Harness defaults live in settings, not here.
    pub extra_args: Option<String>,
    /// How and when the process last exited (None = never / clean daemon stop).
    pub last_exit_code: Option<i64>,
    pub last_exit_at: Option<f64>,
    /// The agent was spawned as a fork whose new session id the runtime
    /// has not announced yet (that comes with the first turn). A revive
    /// before then must fork again, or it resumes the parent in place.
    pub fork_pending: bool,
    /// When the current (or last) process was started; activities from
    /// before it cannot still be running.
    pub last_spawned_at: Option<f64>,
    /// Which harness runs this agent (HARNESSES.md); rows from before
    /// v0.20 are claude.
    pub harness: aspen_core::Harness,
}

/// See [`BusStore::board_facts`].
#[derive(Debug, Clone)]
pub struct BoardFacts {
    pub id: String,
    pub name: String,
    pub mesh: Option<String>,
    pub creator: Option<String>,
    /// It's a dynamic board: a view, with no project.
    pub query: bool,
}

#[cfg(test)]
thread_local! {
    /// How often this thread read every project whole.
    pub static FULL_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone)]
pub struct BusStore {
    /// The topics written since the change feed last looked (feed.rs).
    pub dirty: Arc<crate::feed::Dirty>,
    conn: Arc<crate::datadir::Conn>,
    /// Hybrid logical clock (SYNC.md §3): the last `updated_at` this node
    /// issued or merged, so "last writer wins" on mesh-wide rows means
    /// causally last, not whose wall clock runs fast.
    clock: Arc<Mutex<f64>>,
    /// This node's desk key (Proposal J §4.4): `owner` on the mesh
    /// owner's nodes and before people, else its person's id. Set at
    /// start.
    desk_key: Arc<Mutex<String>>,
}

/// Columns added after a store was first created. New stores already have
/// them via SCHEMA; the duplicate-column error on those is expected and
/// ignored.
fn additive_columns(conn: &Connection) -> Result<()> {
    for stmt in [
        "ALTER TABLE messages ADD COLUMN post TEXT",
        "ALTER TABLE marketplaces ADD COLUMN library TEXT",
        "ALTER TABLE agents ADD COLUMN title TEXT",
        "ALTER TABLE agents ADD COLUMN extra_args TEXT",
        "ALTER TABLE agents ADD COLUMN live INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE repos ADD COLUMN handle TEXT",
        "ALTER TABLE agents ADD COLUMN last_exit_code INTEGER",
        "ALTER TABLE agents ADD COLUMN moved_to TEXT",
        "ALTER TABLE agents ADD COLUMN fork_pending INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE boards ADD COLUMN query TEXT",
        "ALTER TABLE boards ADD COLUMN pairs TEXT",
        "ALTER TABLE agents ADD COLUMN harness TEXT",
        "ALTER TABLE repos ADD COLUMN default_harness TEXT",
        "ALTER TABLE agents ADD COLUMN last_exit_at REAL",
        "ALTER TABLE push_subs ADD COLUMN vapid TEXT",
        "ALTER TABLE boards ADD COLUMN bench TEXT",
        "ALTER TABLE boards ADD COLUMN tab_order TEXT",
        "ALTER TABLE boards ADD COLUMN status TEXT",
        "ALTER TABLE boards ADD COLUMN charter TEXT",
        "ALTER TABLE boards ADD COLUMN notes TEXT",
        "ALTER TABLE boards ADD COLUMN rail TEXT",
        "ALTER TABLE boards ADD COLUMN stamps TEXT",
        "ALTER TABLE agents ADD COLUMN effort TEXT",
        "ALTER TABLE agents ADD COLUMN consults INTEGER NOT NULL DEFAULT 0",
        "ALTER TABLE agents ADD COLUMN side_tools TEXT",
        // The model picked for it, and the one its last reply named (setup.rs).
        "ALTER TABLE agents ADD COLUMN model TEXT",
        "ALTER TABLE agents ADD COLUMN ran_model TEXT",
        "ALTER TABLE boards ADD COLUMN decisions TEXT",
        "ALTER TABLE boards ADD COLUMN roots TEXT",
        "ALTER TABLE boards ADD COLUMN links TEXT",
        "ALTER TABLE boards ADD COLUMN pins TEXT",
        "ALTER TABLE boards ADD COLUMN settings TEXT",
        "ALTER TABLE boards ADD COLUMN memory TEXT",
        "ALTER TABLE harness_defaults ADD COLUMN compact_window INTEGER",
        "ALTER TABLE inputs ADD COLUMN by_json TEXT",
        "ALTER TABLE boards ADD COLUMN edited_by TEXT",
        // The person a notice is for (Part 2 §5.6); none is the node owner's.
        "ALTER TABLE notices ADD COLUMN person TEXT",
        // The mesh a project belongs to (Proposal J §4.1).
        "ALTER TABLE boards ADD COLUMN mesh TEXT",
        // The person who made it: its holder until it has a role list (§4.2).
        "ALTER TABLE boards ADD COLUMN creator TEXT",
        // Which agents are on the project (§4.4).
        "ALTER TABLE boards ADD COLUMN agents TEXT",
        // Who answers for the project (asking.rs).
        "ALTER TABLE boards ADD COLUMN answers TEXT",
        // The project's code (code.rs).
        "ALTER TABLE boards ADD COLUMN code TEXT",
        // Where a project went (join.rs).
        "ALTER TABLE boards ADD COLUMN joins TEXT",
        // The project's goal (project_goal.rs).
        "ALTER TABLE boards ADD COLUMN goal TEXT",
    ] {
        if let Err(e) = conn.execute(stmt, []) {
            if !e.to_string().contains("duplicate column") {
                return Err(e.into());
            }
        }
    }
    // Project files (PROPOSALS-2026-11-A §5): the manifest, synced, and
    // what this node last saw in each project folder.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS project_files(
           project TEXT NOT NULL, path TEXT NOT NULL, entry TEXT NOT NULL,
           PRIMARY KEY(project, path));
         CREATE TABLE IF NOT EXISTS served_roots(
           scope TEXT NOT NULL, path TEXT NOT NULL, added_at REAL NOT NULL,
           PRIMARY KEY(scope, path));
         CREATE TABLE IF NOT EXISTS project_disk(
           project TEXT NOT NULL, path TEXT NOT NULL, sha TEXT NOT NULL,
           size INTEGER NOT NULL, mtime REAL NOT NULL,
           PRIMARY KEY(project, path));
         CREATE TABLE IF NOT EXISTS link_pending(
           link TEXT NOT NULL, path TEXT NOT NULL, sha TEXT NOT NULL, at REAL NOT NULL,
           PRIMARY KEY(link, path));
         CREATE TABLE IF NOT EXISTS project_work(
           id TEXT PRIMARY KEY, project TEXT NOT NULL, item TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS project_work_by_project ON project_work(project);
         CREATE TABLE IF NOT EXISTS project_standards(
           project TEXT NOT NULL, id TEXT NOT NULL, row TEXT NOT NULL,
           PRIMARY KEY(project, id));
         CREATE TABLE IF NOT EXISTS moves(
           name TEXT PRIMARY KEY, to_addr TEXT NOT NULL,
           session_id TEXT, repo TEXT, at REAL NOT NULL);
         CREATE TABLE IF NOT EXISTS queued_inputs(
           id TEXT PRIMARY KEY, agent TEXT NOT NULL, text TEXT NOT NULL,
           at REAL NOT NULL, ord REAL NOT NULL);
         CREATE TABLE IF NOT EXISTS machine_notes(
           id TEXT PRIMARY KEY, note TEXT NOT NULL, at REAL NOT NULL,
           ends REAL);
         CREATE TABLE IF NOT EXISTS machine_note_told(
           note TEXT NOT NULL, agent TEXT NOT NULL, at REAL NOT NULL,
           PRIMARY KEY(note, agent));
         CREATE TABLE IF NOT EXISTS role_told(
           agent TEXT NOT NULL, project TEXT NOT NULL, text TEXT NOT NULL,
           PRIMARY KEY(agent, project));
         CREATE TABLE IF NOT EXISTS answer_permits(
           agent TEXT NOT NULL, project TEXT NOT NULL, allowance INTEGER NOT NULL,
           at REAL NOT NULL, PRIMARY KEY(agent, project));
         CREATE TABLE IF NOT EXISTS asked(
           id INTEGER PRIMARY KEY, agent TEXT NOT NULL, project TEXT NOT NULL,
           ts REAL NOT NULL, counted INTEGER NOT NULL, refused INTEGER NOT NULL,
           rec TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS code_permits(
           project TEXT NOT NULL, part TEXT NOT NULL, path TEXT NOT NULL,
           leave_out TEXT NOT NULL, at REAL NOT NULL, PRIMARY KEY(project, part));
         CREATE TABLE IF NOT EXISTS code_reads(
           id INTEGER PRIMARY KEY, project TEXT NOT NULL, part TEXT NOT NULL, rec TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS asked_by_agent ON asked(agent, project, ts);
         CREATE TABLE IF NOT EXISTS desks(
           project TEXT NOT NULL, person TEXT NOT NULL, desk TEXT NOT NULL,
           updated_at REAL NOT NULL, PRIMARY KEY(project, person));
         CREATE TABLE IF NOT EXISTS removed_projects(
           id TEXT PRIMARY KEY, name TEXT NOT NULL, mesh TEXT NOT NULL,
           at REAL NOT NULL, mode TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS merged_via(
           kind TEXT NOT NULL, id TEXT NOT NULL, peer TEXT NOT NULL, at REAL NOT NULL,
           PRIMARY KEY(kind, id));",
    )?;
    // What a copy may use for a project (w-fe06).
    for ddl in [
        "ALTER TABLE answer_permits ADD COLUMN tools TEXT",
        "ALTER TABLE answer_permits ADD COLUMN aspen INTEGER NOT NULL DEFAULT 1",
    ] {
        let _ = conn.execute(ddl, []);
    }
    // Ambient notices (PROPOSALS-2026-11-A §A-3): the urgency CHECK cannot
    // be altered in place, so a store made before v0.53 rebuilds the
    // table once, rows and indexes kept.
    let sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='messages'",
            [],
            |r| r.get(0),
        )
        .unwrap_or_default();
    if !sql.is_empty() && !sql.contains("'ambient'") {
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE messages_v53(
               id            INTEGER PRIMARY KEY,
               uuid          TEXT NOT NULL,
               thread        TEXT,
               sender        TEXT NOT NULL,
               recipient     TEXT NOT NULL,
               to_display    TEXT NOT NULL,
               urgency       TEXT NOT NULL CHECK(urgency IN ('gating','normal','notice','ambient')),
               body          TEXT NOT NULL,
               record_ref    TEXT,
               created_at    REAL NOT NULL,
               delivered_at  REAL,
               delivered_via TEXT,
               ingest_uuid   TEXT,
               ingested_at   REAL,
               post          TEXT
             );
             INSERT INTO messages_v53(id,uuid,thread,sender,recipient,to_display,urgency,body,record_ref,created_at,delivered_at,delivered_via,ingest_uuid,ingested_at,post)
               SELECT id,uuid,thread,sender,recipient,to_display,urgency,body,record_ref,created_at,delivered_at,delivered_via,ingest_uuid,ingested_at,post FROM messages;
             DROP TABLE messages;
             ALTER TABLE messages_v53 RENAME TO messages;
             CREATE INDEX IF NOT EXISTS idx_pending ON messages(recipient, delivered_at);
             CREATE INDEX IF NOT EXISTS idx_ingest ON messages(ingest_uuid);
             CREATE UNIQUE INDEX IF NOT EXISTS idx_uuid ON messages(uuid);
             CREATE INDEX IF NOT EXISTS idx_to_display ON messages(to_display, created_at);
             COMMIT;",
        )?;
    }
    Ok(())
}

/// Is Litestream copying this node's `bus.db` (`ASPEN_LITESTREAM` set to
/// anything but empty or `0`)? Then it, not SQLite, checkpoints the WAL.
fn litestream() -> bool {
    std::env::var("ASPEN_LITESTREAM").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// Where the node keeps `bus.db` and `index.db`: `ASPEN_DB_DIR` when set
/// (a container's local disk, with the data folder on a share that can't
/// hold a SQLite database; w-851d), else the data folder.
pub fn db_dir(data_dir: &Path) -> PathBuf {
    match std::env::var_os("ASPEN_DB_DIR").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => data_dir.to_owned(),
    }
}

/// A folder of its own for a database that isn't the node's: a copy for a
/// backup, or one that a backup has. It's beside `bus.db`, because the data
/// folder may be on a share that no SQLite database opens on (w-70a8).
pub(crate) fn aside(data_dir: &Path, prefix: &str) -> Result<tempfile::TempDir> {
    let dir = crate::migrate::staging_root(&db_dir(data_dir));
    std::fs::create_dir_all(&dir)?;
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(&dir)
        .with_context(|| format!("making a folder for a database in {}", dir.display()))
}

/// The path of `bus.db`, given the folder the databases are in. A store in
/// the data folder that the setting would leave behind is an error: the
/// node would otherwise start empty, without its messages and agents.
pub fn bus_db(data_dir: &Path, db_dir: &Path) -> Result<PathBuf> {
    let path = db_dir.join("bus.db");
    let left = data_dir.join("bus.db");
    if !path.exists() && left != path && left.is_file() {
        anyhow::bail!(
            "ASPEN_DB_DIR is {}, which has no bus.db, but this node's messages and agents are in {}. \
             To keep them, stop the node and move bus.db there, with bus.db-wal and bus.db-shm if \
             they exist. To start empty, move them somewhere else",
            db_dir.display(),
            left.display()
        );
    }
    Ok(path)
}

/// Fleet event rows kept (History); older ones are pruned on insert.
const EVENTS_KEEP: i64 = 50_000;

impl BusStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let mut conn = Connection::open(path)
            .with_context(|| format!("opening bus store {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // Another handle on the same file (a CLI command, a checkpoint
        // stalled by an indexer on Windows) makes us wait, not fail.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        // WAL + NORMAL: durable across a crash, no fsync per insert (the
        // pump records an event per tool call).
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // Beside Litestream (`ASPEN_LITESTREAM=1`), no automatic
        // checkpoints: Litestream makes them, and one of ours would make it
        // take a fresh snapshot. Otherwise SQLite's default (1000 pages).
        if litestream() {
            conn.pragma_update(None, "wal_autocheckpoint", 0)?;
        }
        let found: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if found != 0 && found != SCHEMA_VERSION {
            anyhow::bail!(
                "bus store {} was written by schema v{found}, this build speaks v{SCHEMA_VERSION}; \
                 messages are ephemeral coordination — retire the old store (delete the .db and \
                 its -wal/-shm sidecars) and a fresh one is created on the next run",
                path.display()
            );
        }
        let blobs_new = !Self::has_table(&conn, "project_blobs");
        conn.execute_batch(SCHEMA)?;
        additive_columns(&conn)?;
        conn.execute_batch("CREATE UNIQUE INDEX IF NOT EXISTS idx_repo_handle ON repos(handle)")?;
        if blobs_new {
            Self::seed_project_blobs(&conn)?;
        }
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Self::normalize_stored_paths(&conn)?;
        Self::assign_repo_handles(&conn)?;
        Self::scope_agent_names(&conn)?;
        let seed = Self::max_updated_at(&conn);
        let dirty = Self::tell_writes(&mut conn)?;
        Ok(Self {
            dirty,
            conn: Arc::new(crate::datadir::Conn::new(conn)),
            clock: Arc::new(Mutex::new(seed)),
            desk_key: Arc::new(Mutex::new(OWNER_DESK.to_owned())),
        })
    }

    /// Each row this connection writes marks its table's topics.
    fn tell_writes(conn: &mut Connection) -> Result<Arc<crate::feed::Dirty>> {
        let dirty = Arc::new(crate::feed::Dirty::default());
        let told = dirty.clone();
        conn.update_hook(Some(move |_, _: &str, table: &str, _| told.wrote(table)))?;
        Ok(dirty)
    }

    /// Changes when a person's mail does: a new message, or one read.
    pub fn mail_mark(&self) -> Vec<(String, i64, i64, i64)> {
        let conn = self.conn.lock().unwrap();
        conn.prepare_cached(
            "SELECT recipient, COUNT(*), COUNT(delivered_at), MAX(rowid) FROM messages
             WHERE recipient = 'operator' OR (recipient >= 'person:' AND recipient < 'person;')
             GROUP BY recipient",
        )
        .and_then(|mut q| {
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect()
        })
        .unwrap_or_default()
    }

    /// Changes when another process (a command) writes to the store.
    pub fn written_elsewhere(&self) -> i64 {
        let conn = self.conn.lock().unwrap();
        conn.pragma_query_value(None, "data_version", |r| r.get(0))
            .unwrap_or(0)
    }

    #[cfg(test)]
    pub fn table_names(&self) -> Vec<String> {
        let conn = self.conn.lock().unwrap();
        let mut q = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap();
        let v = q.query_map([], |r| r.get(0)).unwrap();
        v.collect::<rusqlite::Result<_>>().unwrap()
    }

    fn has_table(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
            params![name],
            |_| Ok(()),
        )
        .is_ok()
    }

    /// Once, when `project_blobs` is new: every blob a project's files
    /// name now (contents and earlier versions) counts as that project's.
    /// From then on a pair is added only when the bytes arrive for the
    /// project.
    fn seed_project_blobs(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "INSERT OR IGNORE INTO project_blobs(project, sha)
               SELECT project, json_extract(entry, '$.sha') FROM project_files
               WHERE json_extract(entry, '$.sha') IS NOT NULL;
             INSERT OR IGNORE INTO project_blobs(project, sha)
               SELECT f.project, json_extract(h.value, '$.sha')
               FROM project_files f, json_each(f.entry, '$.history') h
               WHERE json_extract(h.value, '$.sha') IS NOT NULL;",
        )?;
        Ok(())
    }

    /// Record that `project` has blob `sha`: its bytes were written to the
    /// project here or fetched for it (Proposal J §4.3).
    pub fn add_project_blob(&self, project: &str, sha: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO project_blobs(project, sha) VALUES(?1, ?2)",
            params![project, sha],
        )?;
        Ok(())
    }

    pub fn is_project_blob(&self, project: &str, sha: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT 1 FROM project_blobs WHERE project=?1 AND sha=?2",
            params![project, sha],
            |_| Ok(()),
        )
        .is_ok()
    }

    /// The newest `updated_at` across the mesh-wide tables, to seed the
    /// clock after a restart so a fresh write is never behind a row we
    /// already hold.
    fn max_updated_at(conn: &Connection) -> f64 {
        let mut m = 0.0f64;
        for sql in [
            "SELECT COALESCE(MAX(updated_at), 0) FROM boards",
            "SELECT COALESCE(MAX(updated_at), 0) FROM marketplaces",
            "SELECT COALESCE(MAX(updated_at), 0) FROM plugin_rules",
            "SELECT COALESCE(MAX(updated_at), 0) FROM plugin_library",
            "SELECT COALESCE(MAX(updated_at), 0) FROM templates",
        ] {
            if let Ok(v) = conn.query_row(sql, [], |r| r.get::<_, f64>(0)) {
                m = m.max(v);
            }
        }
        m
    }

    /// Issue a timestamp for a mesh-wide row: wall time, unless that would
    /// not be later than the last issued or merged one, in which case one
    /// millisecond past it. Stays in seconds so older nodes interoperate.
    pub fn hlc_now(&self) -> f64 {
        let mut c = self.clock.lock().unwrap();
        let t = now_epoch().max(*c + 0.001);
        *c = t;
        t
    }

    /// Note a timestamp seen on a peer's row, so our next write is later.
    pub fn hlc_observe(&self, t: f64) {
        let mut c = self.clock.lock().unwrap();
        if t > *c {
            *c = t;
        }
    }

    /// Fold every stored repo path onto its normalized form (see
    /// `node::normalize_repo`). Stores written before normalization hold
    /// paths as Claude Code wrote them or as canonicalize returned them:
    /// on Windows that means `c:\…` vs `C:\…`, 8.3 short names
    /// (`BRYONW~1`), and `\\?\` verbatim prefixes — several rows for one
    /// repo, and lookups that miss. Paths that no longer exist are left as
    /// they are.
    fn normalize_stored_paths(conn: &Connection) -> Result<()> {
        for (table, col) in [("repos", "path"), ("agents", "repo")] {
            let mut stmt = conn.prepare(&format!("SELECT {col} FROM {table}"))?;
            let rows: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            drop(stmt);
            for old in rows {
                let plain = crate::node::normalize_repo(Path::new(&old))
                    .to_string_lossy()
                    .into_owned();
                if plain == old {
                    continue;
                }
                if table == "repos" {
                    let exists: bool = conn
                        .query_row("SELECT 1 FROM repos WHERE path=?1", params![plain], |_| {
                            Ok(true)
                        })
                        .optional()?
                        .unwrap_or(false);
                    if exists {
                        conn.execute("DELETE FROM repos WHERE path=?1", params![old])?;
                        continue;
                    }
                }
                conn.execute(
                    &format!("UPDATE {table} SET {col}=?2 WHERE {col}=?1"),
                    params![old, plain],
                )?;
            }
        }
        Ok(())
    }

    /// Give every repo a handle: the directory basename, suffixed `-2`,
    /// `-3`… when two repos on this node share a basename. Handles are the
    /// address segment and the channel name, so they must be unique.
    fn assign_repo_handles(conn: &Connection) -> Result<()> {
        let mut stmt =
            conn.prepare("SELECT path FROM repos WHERE handle IS NULL ORDER BY added_at, path")?;
        let paths: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        for path in paths {
            let base = Path::new(&path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "repo".into());
            let mut handle = base.clone();
            let mut n = 2;
            while conn
                .query_row(
                    "SELECT 1 FROM repos WHERE handle=?1",
                    params![handle],
                    |_| Ok(()),
                )
                .optional()?
                .is_some()
            {
                handle = format!("{base}-{n}");
                n += 1;
            }
            conn.execute(
                "UPDATE repos SET handle=?2 WHERE path=?1",
                params![path, handle],
            )?;
        }
        Ok(())
    }

    /// Agent names are per repo: the key is `bare@handle`. Stores from
    /// before scoped names hold bare keys; rewrite them (and every place a
    /// bare local name appears: channel members, bus rows).
    fn scope_agent_names(conn: &Connection) -> Result<()> {
        let mut stmt =
            conn.prepare("SELECT name, repo, channel FROM agents WHERE name NOT LIKE '%@%'")?;
        let rows: Vec<(String, String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        for (bare, repo, _channel) in rows {
            // The handle wins over the old channel (they only differ for
            // basename collisions, where the handle got a suffix).
            let handle: String = conn
                .query_row(
                    "SELECT handle FROM repos WHERE path=?1",
                    params![repo],
                    |r| r.get(0),
                )
                .optional()?
                .flatten()
                .unwrap_or_else(|| {
                    Path::new(&repo)
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "repo".into())
                });
            let key = format!("{bare}@{handle}");
            conn.execute(
                "UPDATE agents SET name=?2, channel=?3 WHERE name=?1",
                params![bare, key, handle],
            )?;
            conn.execute(
                "UPDATE channel_members SET member=?2 WHERE member=?1 OR member=?3",
                params![bare, key, format!("@{bare}")],
            )?;
            for col in ["sender", "recipient"] {
                conn.execute(
                    &format!("UPDATE messages SET {col}=?2 WHERE {col}=?1"),
                    params![bare, key],
                )?;
            }
            conn.execute(
                "UPDATE messages SET to_display=?2 WHERE to_display=?1",
                params![format!("@{bare}"), format!("@{key}")],
            )?;
        }
        Ok(())
    }

    /// Write a copy of the database as of now to a new file, for a backup.
    /// Phones' sign-ups for notices stay out of it: they're made again.
    pub fn copy_to(&self, to: &Path, without: &[String]) -> Result<()> {
        // Our own connection stays free while the copy is written.
        let from = self.conn.lock().unwrap().path().map(str::to_owned);
        match from.filter(|p| !p.is_empty()) {
            Some(p) => {
                let c = Connection::open(p)?;
                c.busy_timeout(std::time::Duration::from_secs(30))?;
                c.execute("VACUUM INTO ?1", [to.to_string_lossy()])
            }
            None => self
                .conn
                .lock()
                .unwrap()
                .execute("VACUUM INTO ?1", [to.to_string_lossy()]),
        }
        .context("copying the database")?;
        let copy = Connection::open(to)?;
        copy.pragma_update(None, "secure_delete", "ON")?;
        copy.execute("DELETE FROM push_subs", [])?;
        for id in without {
            copy.execute("DELETE FROM boards WHERE id = ?1", [id])?;
            for t in [
                "project_work",
                "project_standards",
                "project_files",
                "project_blobs",
                "project_disk",
                "project_replicas",
                "desks",
            ] {
                copy.execute(&format!("DELETE FROM {t} WHERE project = ?1"), [id])?;
            }
        }
        Ok(())
    }

    /// The sessions an agent has had, from its lineage.
    pub fn sessions_of(&self, agent: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut q = conn.prepare(
            "SELECT child_session FROM lineage WHERE agent = ?1
             UNION SELECT parent_session FROM lineage WHERE agent = ?1
             UNION SELECT session_id FROM agents WHERE name = ?1 AND session_id IS NOT NULL",
        )?;
        let v = q
            .query_map([agent], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    /// Take an agent this node doesn't have from another database (a
    /// backup's), with its repository, lineage, and bookmarks. It's stopped.
    pub fn take_agent(&self, from: &Path, name: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        conn.execute("ATTACH ?1 AS was", [from.to_string_lossy()])?;
        let took = (|| -> Result<bool> {
            let tx = conn.unchecked_transaction()?;
            // Both have this version's columns, but not in one order.
            let copy = |table: &str, cond: &str| -> Result<usize> {
                let cols: Vec<String> = tx
                    .prepare("SELECT name FROM pragma_table_info(?1) WHERE pk = 0 OR name <> 'id'")?
                    .query_map([table], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                let cols = cols.join(", ");
                Ok(tx.execute(
                    &format!(
                        "INSERT OR IGNORE INTO main.{table}({cols}) \
                         SELECT {cols} FROM was.{table} WHERE {cond}"
                    ),
                    [name],
                )?)
            };
            if copy("agents", "name = ?1")? == 0 {
                return Ok(false);
            }
            tx.execute(
                "UPDATE main.agents SET live = 0, moved_to = NULL WHERE name = ?1",
                [name],
            )?;
            tx.execute("DELETE FROM main.moves WHERE name = ?1", [name])?;
            copy(
                "repos",
                "path = (SELECT repo FROM was.agents WHERE name = ?1)",
            )?;
            copy("lineage", "agent = ?1")?;
            copy("bookmarks", "agent = ?1")?;
            tx.commit()?;
            Ok(true)
        })();
        conn.execute("DETACH was", [])?;
        took
    }

    pub fn open_in_memory() -> Result<Self> {
        let mut conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        additive_columns(&conn)?;
        let dirty = Self::tell_writes(&mut conn)?;
        Ok(Self {
            dirty,
            conn: Arc::new(crate::datadir::Conn::new(conn)),
            clock: Arc::new(Mutex::new(0.0)),
            desk_key: Arc::new(Mutex::new(OWNER_DESK.to_owned())),
        })
    }

    // ---------------------------------------------------------------- agents

    #[allow(clippy::too_many_arguments)]
    pub fn register_agent(
        &self,
        name: &str,
        repo: &Path,
        channel: &str,
        session_id: &str,
        charter: Option<&str>,
        extra_args: Option<&str>,
        harness: aspen_core::Harness,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO agents(name,repo,channel,session_id,charter,extra_args,created_at,last_spawned_at,harness)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?7,?8)
             ON CONFLICT(name) DO UPDATE SET repo=?2, channel=?3, session_id=?4,
               charter=COALESCE(?5, agents.charter),
               extra_args=COALESCE(?6, agents.extra_args), last_spawned_at=?7, harness=?8",
            params![
                name,
                repo.to_string_lossy(),
                channel,
                session_id,
                charter,
                extra_args,
                now_epoch(),
                harness.as_str()
            ],
        )?;
        // The address is in use again: nothing to redirect.
        conn.execute("DELETE FROM moves WHERE name=?1", params![name])?;
        Ok(())
    }

    /// A repo's default harness for new sessions (None: claude).
    pub fn repo_default_harness(&self, path: &Path) -> Option<aspen_core::Harness> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT default_harness FROM repos WHERE path=?1",
            params![path.to_string_lossy()],
            |r| r.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()
        .and_then(|h| aspen_core::Harness::parse(&h))
    }

    pub fn set_repo_default_harness(
        &self,
        path: &Path,
        harness: Option<aspen_core::Harness>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE repos SET default_harness=?2 WHERE path=?1",
            params![
                path.to_string_lossy(),
                harness.map(|h| h.as_str().to_owned())
            ],
        )?;
        Ok(())
    }

    pub fn agents(&self) -> Result<Vec<AgentRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT name, repo, channel, session_id, charter, title, extra_args, last_exit_code, last_exit_at, fork_pending, last_spawned_at, harness FROM agents ORDER BY name",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(AgentRow {
                    name: r.get(0)?,
                    repo: PathBuf::from(r.get::<_, String>(1)?),
                    channel: r.get(2)?,
                    session_id: r.get(3)?,
                    charter: r.get(4)?,
                    title: r.get(5)?,
                    extra_args: r.get(6)?,
                    last_exit_code: r.get(7)?,
                    last_exit_at: r.get(8)?,
                    fork_pending: r.get::<_, i64>(9)? != 0,
                    last_spawned_at: r.get(10)?,
                    harness: r
                        .get::<_, Option<String>>(11)?
                        .and_then(|h| aspen_core::Harness::parse(&h))
                        .unwrap_or_default(),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The crash-safe resume ledger: `live` is set on spawn and cleared when
    /// the operator stops the agent or its process exits on its own — but
    /// NOT when the daemon itself shuts down. So whatever is still marked
    /// live at the next `aspen up` is exactly what was running when the
    /// daemon went away, cleanly or not.
    pub fn set_agent_exit(&self, name: &str, code: Option<i32>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE agents SET last_exit_code=?2, last_exit_at=?3 WHERE name=?1",
            params![name, code.map(|c| c as i64), now_epoch()],
        )?;
        Ok(())
    }

    pub fn set_agent_live(&self, name: &str, live: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE agents SET live=?2 WHERE name=?1",
            params![name, live as i64],
        )?;
        Ok(())
    }

    pub fn agents_marked_live(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT name FROM agents WHERE live=1 ORDER BY name")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The runtime announced a session id for this agent (a fork, or a
    /// drift we should trust): move the head.
    pub fn set_agent_session(&self, name: &str, session_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE agents SET session_id=?2, fork_pending=0 WHERE name=?1",
            params![name, session_id],
        )?;
        Ok(())
    }

    /// Fold one name into another: everything that names `old` (earlier
    /// points, events, lineage, notices, inputs, replicas, adoptions,
    /// channel seats, messages, links, board panes) names `into`, and the
    /// `old` row goes. What `into` already has (a seat in the same
    /// channel) is kept once.
    pub fn merge_agent(&self, old: &str, into: &str, self_node: Option<&str>) -> Result<()> {
        let t = self.hlc_now();
        let conn = self.conn.lock().unwrap();
        let exists: Option<String> = conn
            .query_row(
                "SELECT name FROM agents WHERE name=?1",
                params![into],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(anyhow::anyhow!("no agent named @{into} on record"));
        }
        let n = conn.execute("DELETE FROM agents WHERE name=?1", params![old])?;
        if n == 0 {
            return Err(anyhow::anyhow!("no agent named @{old} on record"));
        }
        Self::rewrite_agent_key(&conn, old, into, self_node, t)
    }

    /// Remove an agent row outright (a move that failed after registering
    /// its new address).
    pub fn delete_agent_row(&self, name: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM agents WHERE name=?1", params![name])?;
        Ok(())
    }

    /// The name keeps nothing: its next start is a fresh session.
    pub fn clear_agent_session(&self, name: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE agents SET session_id=NULL, fork_pending=0 WHERE name=?1",
            params![name],
        )?;
        Ok(())
    }

    /// The session an agent is on.
    pub fn agent_session(&self, name: &str) -> Option<String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT session_id FROM agents WHERE name=?1",
            params![name],
            |r| r.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()
    }

    /// The effort the operator chose for an agent (PROPOSALS-2026-11-A
    /// §A-10); None is the model's default.
    pub fn agent_effort(&self, name: &str) -> Option<String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT effort FROM agents WHERE name=?1",
            params![name],
            |r| r.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()
    }

    pub fn set_agent_effort(&self, name: &str, effort: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE agents SET effort=?2 WHERE name=?1",
            params![name, effort],
        )?;
        Ok(())
    }

    /// The model picked for an agent, and the one its last reply named
    /// (setup.rs).
    pub fn agent_models(&self, name: &str) -> (Option<String>, Option<String>) {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT model, ran_model FROM agents WHERE name=?1",
            params![name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or_default()
    }

    pub fn set_agent_model(&self, name: &str, model: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE agents SET model=?2 WHERE name=?1",
            params![name, model],
        )?;
        Ok(())
    }

    pub fn set_agent_ran_model(&self, name: &str, model: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE agents SET ran_model=?2 WHERE name=?1",
            params![name, model],
        )?;
        Ok(())
    }

    /// Only where none is known: a reply can come while transcripts are read.
    pub fn fill_agent_ran_model(&self, name: &str, model: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE agents SET ran_model=?2 WHERE name=?1 AND ran_model IS NULL",
            params![name, model],
        )?;
        Ok(())
    }

    /// Whether the operator allowed this agent to ask side copies of other
    /// agents (consult.rs).
    pub fn agent_consults(&self, name: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT consults FROM agents WHERE name=?1",
            params![name],
            |r| r.get::<_, i64>(0),
        )
        .is_ok_and(|v| v != 0)
    }

    /// False when there is no such agent.
    pub fn set_agent_consults(&self, name: &str, on: bool) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE agents SET consults=?2 WHERE name=?1",
            params![name, on as i64],
        )? > 0)
    }

    /// The MCP tools the agent's side copies may use (sidecopy.rs).
    pub fn agent_side_tools(&self, name: &str) -> Vec<String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT side_tools FROM agents WHERE name=?1",
            params![name],
            |r| r.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
    }

    /// False when there is no such agent.
    pub fn set_agent_side_tools(&self, name: &str, list: &[String]) -> Result<bool> {
        let text = (!list.is_empty()).then(|| serde_json::json!(list).to_string());
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE agents SET side_tools=?2 WHERE name=?1",
            params![name, text],
        )? > 0)
    }

    /// How many tokens a day the agent's person lets other people's
    /// questions use, for a project (asking.rs). None: it doesn't answer.
    pub fn answer_permit(&self, agent: &str, project: &str) -> Option<Permit> {
        self.answer_permits(Some(agent))
            .ok()?
            .into_iter()
            .find(|p| p.project == project)
    }

    pub fn set_answer_permit(&self, p: &Permit) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO answer_permits(agent, project, allowance, at, tools, aspen)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(agent, project) DO UPDATE SET allowance=?3, tools=?5, aspen=?6",
            params![
                p.agent,
                p.project,
                p.allowance.min(i64::MAX as u64) as i64,
                now_epoch(),
                serde_json::to_string(&p.tools)?,
                p.aspen as i64
            ],
        )?;
        Ok(())
    }

    pub fn drop_answer_permit(&self, agent: &str, project: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM answer_permits WHERE agent=?1 AND project=?2",
            params![agent, project],
        )?;
        Ok(())
    }

    /// Every permission here, or one agent's.
    pub fn answer_permits(&self, agent: Option<&str>) -> Result<Vec<Permit>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT agent, project, allowance, tools, aspen FROM answer_permits
             WHERE ?1 IS NULL OR agent=?1 ORDER BY at",
        )?;
        let rows = stmt.query_map(params![agent], |r| {
            Ok(Permit {
                agent: r.get(0)?,
                project: r.get(1)?,
                allowance: r.get::<_, i64>(2)?.max(0) as u64,
                tools: r
                    .get::<_, Option<String>>(3)?
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or_default(),
                aspen: r.get::<_, i64>(4)? != 0,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// The folder this machine's person lets a project read as one of its
    /// parts, and what they leave out.
    pub fn code_permit(&self, project: &str, part: &str) -> Option<(PathBuf, Vec<String>)> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT path, leave_out FROM code_permits WHERE project=?1 AND part=?2",
            params![project, part],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .ok()
        // A list that can't be read must not come out as nothing left out.
        .and_then(|(p, l)| Some((PathBuf::from(p), serde_json::from_str(&l).ok()?)))
    }

    pub fn set_code_permit(
        &self,
        project: &str,
        part: &str,
        path: &str,
        leave_out: &[String],
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO code_permits(project, part, path, leave_out, at) VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(project, part) DO UPDATE SET path=?3, leave_out=?4",
            params![
                project,
                part,
                path,
                serde_json::to_string(leave_out)?,
                now_epoch()
            ],
        )?;
        Ok(())
    }

    pub fn drop_code_permit(&self, project: &str, part: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM code_permits WHERE project=?1 AND part=?2",
            params![project, part],
        )?;
        Ok(())
    }

    /// Every such folder here, as (project, part).
    pub fn code_permits(&self) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT project, part FROM code_permits")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Keep that another person's agent read a part, or was refused: the
    /// last 1,000 of each project.
    pub fn record_code_read(
        &self,
        project: &str,
        part: &str,
        rec: &serde_json::Value,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO code_reads(project, part, rec) VALUES(?1, ?2, ?3)",
            params![project, part, rec.to_string()],
        )?;
        conn.execute(
            "DELETE FROM code_reads WHERE project=?1 AND id <=
               (SELECT id FROM code_reads WHERE project=?1 ORDER BY id DESC LIMIT 1 OFFSET 1000)",
            params![project],
        )?;
        Ok(())
    }

    /// Those reads, newest first.
    pub fn code_reads(&self, project: &str, limit: usize) -> Result<Vec<serde_json::Value>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT rec FROM code_reads WHERE project=?1 ORDER BY id DESC LIMIT ?2")?;
        let rows = stmt.query_map(params![project, limit as i64], |r| r.get::<_, String>(0))?;
        Ok(rows
            .flatten()
            .filter_map(|t| serde_json::from_str(&t).ok())
            .collect())
    }

    /// Keep a question of another person's, answered or refused, for the
    /// agent's person. Of the refused ones, the last 200.
    pub fn record_asked(&self, a: &Asked) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO asked(agent, project, ts, counted, refused, rec) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                a.agent,
                a.project,
                a.ts,
                a.counted.min(i64::MAX as u64) as i64,
                a.refused.is_some() as i64,
                serde_json::to_string(a)?
            ],
        )?;
        // One that used tokens counts against its day, so it stays.
        conn.execute(
            "DELETE FROM asked WHERE agent=?1 AND refused=1 AND counted=0 AND id NOT IN
               (SELECT id FROM asked WHERE agent=?1 AND refused=1 AND counted=0 ORDER BY id DESC LIMIT 200)",
            params![a.agent],
        )?;
        Ok(())
    }

    /// What questions counted for since `since`.
    pub fn answers_used(&self, agent: &str, project: &str, since: f64) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT COALESCE(SUM(counted), 0) FROM asked WHERE agent=?1 AND project=?2 AND ts>=?3",
            params![agent, project, since],
            |r| r.get::<_, i64>(0),
        )? as u64)
    }

    /// How many questions it has answered for a project.
    pub fn answered(&self, agent: &str, project: &str) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM asked WHERE agent=?1 AND project=?2 AND refused=0",
            params![agent, project],
            |r| r.get::<_, i64>(0),
        )? as u64)
    }

    /// An agent's exchanges with other people, newest first.
    pub fn asked_log(&self, agent: &str, limit: usize) -> Result<Vec<Asked>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT rec FROM asked WHERE agent=?1 ORDER BY id DESC LIMIT ?2")?;
        let rows = stmt.query_map(params![agent, limit as i64], |r| r.get::<_, String>(0))?;
        Ok(rows
            .flatten()
            .filter_map(|t| serde_json::from_str(&t).ok())
            .collect())
    }

    pub fn set_fork_pending(&self, name: &str, pending: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE agents SET fork_pending=?2 WHERE name=?1",
            params![name, pending as i64],
        )?;
        Ok(())
    }

    /// Has `sender` ever messaged `recipient`? (Replies are always allowed.)
    pub fn has_messaged(&self, sender: &str, recipient: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT 1 FROM messages WHERE sender=?1 AND recipient=?2 LIMIT 1",
                params![sender, recipient],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// The last write that the disk refused, since this was asked.
    pub(crate) fn take_failed(&self) -> Option<crate::datadir::Failure> {
        self.conn.take_failed()
    }

    /// Whether the store answers a query (`/healthz`).
    pub fn healthy(&self) -> bool {
        self.conn
            .lock()
            .is_ok_and(|c| c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0)).is_ok())
    }

    // ----------------------------------------------------------------- events

    /// Append to the fleet event log (History). `detail` is free-form JSON.
    pub fn record_event(&self, agent: &str, kind: &str, detail: serde_json::Value) -> Result<()> {
        static SINCE_PRUNE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO events(ts, agent, kind, detail) VALUES(?1, ?2, ?3, ?4)",
            params![now_epoch(), agent, kind, detail.to_string()],
        )?;
        // The log is the fleet's History; it only ever grew. Keep the
        // newest EVENTS_KEEP rows, pruning every few hundred inserts.
        if SINCE_PRUNE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 500 == 499 {
            let _ = conn.execute(
                "DELETE FROM events WHERE id <= (SELECT id FROM events ORDER BY id DESC LIMIT 1 OFFSET ?1)",
                params![EVENTS_KEEP],
            );
        }
        Ok(())
    }

    /// Meshes a repo is exposed to (MESHES.md); meaningful only while the
    /// node is in more than one mesh.
    pub fn exposed_meshes(&self, path: &Path) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT mesh FROM repo_meshes WHERE path=?1 ORDER BY mesh")?;
        let rows = stmt.query_map(params![path.to_string_lossy()], |r| r.get::<_, String>(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn set_exposure(&self, path: &Path, meshes: &[String]) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let p = path.to_string_lossy().to_string();
        conn.execute("DELETE FROM repo_meshes WHERE path=?1", params![p])?;
        for m in meshes {
            conn.execute(
                "INSERT OR IGNORE INTO repo_meshes(path, mesh) VALUES(?1, ?2)",
                params![p, m],
            )?;
        }
        Ok(())
    }

    pub fn exposure_rows(&self) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row("SELECT COUNT(*) FROM repo_meshes", [], |r| {
            r.get::<_, i64>(0)
        })? as usize)
    }

    pub fn templates(&self, with_deleted: bool) -> Result<Vec<Template>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT id, name, spec, updated_at, deleted FROM templates ORDER BY name")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Template {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    spec: serde_json::from_str(&r.get::<_, String>(2)?)
                        .unwrap_or(serde_json::Value::Null),
                    updated_at: r.get(3)?,
                    deleted: r.get::<_, i64>(4)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter(|t| with_deleted || !t.deleted)
            .collect())
    }

    /// Write a template if newer than what we hold (LWW per row).
    pub fn upsert_template(&self, t: &Template) -> Result<bool> {
        self.hlc_observe(t.updated_at);
        let conn = self.conn.lock().unwrap();
        let cur: Option<f64> = conn
            .query_row(
                "SELECT updated_at FROM templates WHERE id=?1",
                params![t.id],
                |r| r.get(0),
            )
            .ok();
        if cur.is_some_and(|c| c >= t.updated_at) {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO templates(id, name, spec, updated_at, deleted) VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET name=?2, spec=?3, updated_at=?4, deleted=?5",
            params![
                t.id,
                t.name,
                t.spec.to_string(),
                t.updated_at,
                t.deleted as i64
            ],
        )?;
        Ok(true)
    }

    pub fn delete_template(&self, id: &str) -> Result<()> {
        let t = self.hlc_now();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE templates SET deleted=1, updated_at=?2 WHERE id=?1",
            params![id, t],
        )?;
        Ok(())
    }

    pub fn harness_defaults(&self, with_deleted: bool) -> Result<Vec<HarnessDefault>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT scope, harness, args, updated_at, deleted, compact_window FROM harness_defaults ORDER BY scope, harness")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(HarnessDefault {
                    scope: r.get(0)?,
                    harness: r.get(1)?,
                    args: r.get(2)?,
                    updated_at: r.get(3)?,
                    deleted: r.get::<_, i64>(4)? != 0,
                    compact_window: r.get::<_, Option<i64>>(5)?.map(|w| w.max(0) as u64),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter(|d| with_deleted || !d.deleted)
            .collect())
    }

    /// Write a default if newer than what we hold (LWW per row).
    pub fn upsert_harness_default(&self, d: &HarnessDefault) -> Result<bool> {
        self.hlc_observe(d.updated_at);
        let conn = self.conn.lock().unwrap();
        let cur: Option<f64> = conn
            .query_row(
                "SELECT updated_at FROM harness_defaults WHERE scope=?1 AND harness=?2",
                params![d.scope, d.harness],
                |r| r.get(0),
            )
            .ok();
        if cur.is_some_and(|c| c >= d.updated_at) {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO harness_defaults(scope, harness, args, updated_at, deleted, compact_window) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(scope, harness) DO UPDATE SET args=?3, updated_at=?4, deleted=?5, compact_window=?6",
            params![d.scope, d.harness, d.args, d.updated_at, d.deleted as i64, d.compact_window.map(|w| w as i64)],
        )?;
        Ok(true)
    }

    /// The effective default args for a harness on this node: the node's
    /// own row, else the mesh row, else nothing. Returns (args, source).
    pub fn effective_harness_default(&self, node: &str, harness: &str) -> Option<(String, String)> {
        let rows = self.harness_defaults(false).ok()?;
        let me = format!("node:{node}");
        if let Some(r) = rows.iter().find(|r| r.scope == me && r.harness == harness) {
            return Some((r.args.clone(), me));
        }
        rows.iter()
            .find(|r| r.scope == "mesh" && r.harness == harness)
            .map(|r| (r.args.clone(), "mesh".to_owned()))
    }

    /// Where this node's agents of a runtime compact: the node's own row
    /// when it sets one, else the mesh row's, else none.
    pub fn effective_compact_window(&self, node: &str, harness: &str) -> Option<(u64, String)> {
        let rows = self.harness_defaults(false).ok()?;
        let me = format!("node:{node}");
        for scope in [me.as_str(), "mesh"] {
            if let Some(w) = rows
                .iter()
                .find(|r| r.scope == scope && r.harness == harness)
                .and_then(|r| r.compact_window)
            {
                return Some((w, scope.to_owned()));
            }
        }
        None
    }

    pub fn harness_defaults_digest(&self) -> String {
        let conn = self.conn.lock().unwrap();
        let mut h: u64 = 0xcbf29ce484222325;
        if let Ok(mut stmt) = conn.prepare(
            "SELECT scope, harness, updated_at FROM harness_defaults ORDER BY scope, harness",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(2)?,
                ))
            }) {
                for (sc, hn, t) in rows.flatten() {
                    for b in format!("{sc}/{hn}{t:.3}").bytes() {
                        h ^= b as u64;
                        h = h.wrapping_mul(0x100000001b3);
                    }
                }
            }
        }
        format!("{h:016x}")
    }

    // ---------------------------------------------------------------- skills
    // (PROPOSALS-2026-11-F): the mesh's skill library, rows shaped like
    // templates (`spec` = {description, body, scopes}), synced the same way.

    pub fn skills(&self, with_deleted: bool) -> Result<Vec<Template>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT id, name, spec, updated_at, deleted FROM skills ORDER BY name")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Template {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    spec: serde_json::from_str(&r.get::<_, String>(2)?)
                        .unwrap_or(serde_json::Value::Null),
                    updated_at: r.get(3)?,
                    deleted: r.get::<_, i64>(4)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter(|t| with_deleted || !t.deleted)
            .collect())
    }

    /// Write a skill if newer than what this node holds (last writer wins).
    pub fn upsert_skill(&self, t: &Template) -> Result<bool> {
        self.hlc_observe(t.updated_at);
        let conn = self.conn.lock().unwrap();
        let cur: Option<f64> = conn
            .query_row(
                "SELECT updated_at FROM skills WHERE id=?1",
                params![t.id],
                |r| r.get(0),
            )
            .ok();
        if cur.is_some_and(|c| c >= t.updated_at) {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO skills(id, name, spec, updated_at, deleted) VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET name=?2, spec=?3, updated_at=?4, deleted=?5",
            params![
                t.id,
                t.name,
                t.spec.to_string(),
                t.updated_at,
                t.deleted as i64
            ],
        )?;
        Ok(true)
    }

    pub fn skills_digest(&self) -> String {
        let conn = self.conn.lock().unwrap();
        let mut h: u64 = 0xcbf29ce484222325;
        if let Ok(mut stmt) = conn.prepare("SELECT id, updated_at FROM skills ORDER BY id") {
            if let Ok(rows) =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))
            {
                for (id, t) in rows.flatten() {
                    for b in format!("{id}{t:.3}").bytes() {
                        h ^= b as u64;
                        h = h.wrapping_mul(0x100000001b3);
                    }
                }
            }
        }
        format!("{h:016x}")
    }

    pub fn templates_digest(&self) -> String {
        let conn = self.conn.lock().unwrap();
        let mut h: u64 = 0xcbf29ce484222325;
        if let Ok(mut stmt) = conn.prepare("SELECT id, updated_at FROM templates ORDER BY id") {
            if let Ok(rows) =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))
            {
                for (id, t) in rows.flatten() {
                    for b in format!("{id}{t:.3}").bytes() {
                        h ^= b as u64;
                        h = h.wrapping_mul(0x100000001b3);
                    }
                }
            }
        }
        format!("{h:016x}")
    }

    pub fn memory_base(
        &self,
        repo: &str,
    ) -> Result<std::collections::BTreeMap<String, MemoryBase>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT rel, content, deleted, updated_at FROM memory_base WHERE repo=?1")?;
        let rows = stmt.query_map(params![repo], |r| {
            Ok((
                r.get::<_, String>(0)?,
                MemoryBase {
                    content: r.get(1)?,
                    deleted: r.get::<_, i64>(2)? != 0,
                    updated_at: r.get(3)?,
                },
            ))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn set_memory_base(
        &self,
        repo: &str,
        rel: &str,
        content: Option<&str>,
        deleted: bool,
        updated_at: f64,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO memory_base(repo, rel, content, deleted, updated_at) VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(repo, rel) DO UPDATE SET content=?3, deleted=?4, updated_at=?5",
            params![repo, rel, content, deleted as i64, updated_at],
        )?;
        Ok(())
    }

    pub fn upsert_replica(&self, r: &ReplicaRow) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO replicas(node, agent, rel, session_id, repo, title, ctx, bytes, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(node, agent, rel) DO UPDATE SET session_id=?4, repo=?5, title=COALESCE(?6, title),
               ctx=COALESCE(?7, ctx), bytes=?8, updated_at=?9",
            params![
                r.node,
                r.agent,
                r.rel,
                r.session_id,
                r.repo,
                r.title,
                if r.ctx.is_null() { None } else { Some(r.ctx.to_string()) },
                r.bytes as i64,
                r.updated_at
            ],
        )?;
        Ok(())
    }

    pub fn replicas(&self) -> Result<Vec<ReplicaRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT node, agent, rel, session_id, repo, title, ctx, bytes, updated_at FROM replicas ORDER BY node, agent, rel",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ReplicaRow {
                node: r.get(0)?,
                agent: r.get(1)?,
                rel: r.get(2)?,
                session_id: r.get(3)?,
                repo: r.get(4)?,
                title: r.get(5)?,
                ctx: r
                    .get::<_, Option<String>>(6)?
                    .and_then(|c| serde_json::from_str(&c).ok())
                    .unwrap_or(serde_json::Value::Null),
                bytes: r.get::<_, i64>(7)? as u64,
                updated_at: r.get(8)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// A piece of a transcript held for a project (Proposal J §4.6), on
    /// the project's home.
    pub fn upsert_project_replica(
        &self,
        project: &str,
        person: &str,
        r: &ReplicaRow,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO project_replicas(project, person, node, agent, rel, session_id, repo, title, ctx, bytes, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(project, node, agent, rel) DO UPDATE SET person=?2, session_id=?6, repo=?7,
               title=COALESCE(?8, title), ctx=COALESCE(?9, ctx), bytes=?10, updated_at=?11",
            params![
                project,
                person,
                r.node,
                r.agent,
                r.rel,
                r.session_id,
                r.repo,
                r.title,
                if r.ctx.is_null() { None } else { Some(r.ctx.to_string()) },
                r.bytes as i64,
                r.updated_at
            ],
        )?;
        Ok(())
    }

    /// `(project, person, row)` for every piece held for a project, or
    /// for every project.
    pub fn project_replicas(
        &self,
        project: Option<&str>,
    ) -> Result<Vec<(String, String, ReplicaRow)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT project, person, node, agent, rel, session_id, repo, title, ctx, bytes, updated_at
             FROM project_replicas WHERE ?1 IS NULL OR project=?1 ORDER BY project, node, agent, rel",
        )?;
        let rows = stmt.query_map(params![project], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                ReplicaRow {
                    node: r.get(2)?,
                    agent: r.get(3)?,
                    rel: r.get(4)?,
                    session_id: r.get(5)?,
                    repo: r.get(6)?,
                    title: r.get(7)?,
                    ctx: r
                        .get::<_, Option<String>>(8)?
                        .and_then(|c| serde_json::from_str(&c).ok())
                        .unwrap_or(serde_json::Value::Null),
                    bytes: r.get::<_, i64>(9)? as u64,
                    updated_at: r.get(10)?,
                },
            ))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// `(rel, bytes)` for one agent's transcript held for a project.
    pub fn project_replica_files(
        &self,
        project: &str,
        node: &str,
        agent: &str,
    ) -> Result<Vec<(String, u64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT rel, bytes FROM project_replicas WHERE project=?1 AND node=?2 AND agent=?3",
        )?;
        let rows = stmt.query_map(params![project, node, agent], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn delete_project_replica(&self, project: &str, node: &str, agent: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM project_replicas WHERE project=?1 AND node=?2 AND agent=?3",
            params![project, node, agent],
        )?;
        Ok(())
    }

    /// `(rel, bytes)` for one agent's replica from one node.
    pub fn replica_files(&self, node: &str, agent: &str) -> Result<Vec<(String, u64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT rel, bytes FROM replicas WHERE node=?1 AND agent=?2")?;
        let rows = stmt.query_map(params![node, agent], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn delete_replica(&self, node: &str, agent: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM replicas WHERE node=?1 AND agent=?2",
            params![node, agent],
        )?;
        Ok(())
    }

    /// Add a notice; notices older than seven days are pruned as we go.
    /// Was a notice with this agent, kind and title raised in the last
    /// `within_secs`? (Repeat failures — an MCP server that is always down
    /// — should not toast on every daemon restart.)
    pub fn notice_recent(&self, agent: &str, kind: &str, title: &str, within_secs: f64) -> bool {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM notices WHERE agent=?1 AND kind=?2 AND title=?3 AND ts > ?4",
            params![agent, kind, title, now_epoch() - within_secs],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
        .unwrap_or(false)
    }

    // ---- Web Push subscriptions (PROPOSALS-2026-09-D.md §4)

    pub fn push_subs(&self) -> Result<Vec<PushSub>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare("SELECT id, console, endpoint, p256dh, auth, kinds, created_at, last_ok, last_error, vapid FROM push_subs ORDER BY created_at")?;
        let rows = st.query_map([], |r| {
            let kinds: String = r.get(5)?;
            Ok(PushSub {
                id: r.get(0)?,
                console: r.get(1)?,
                endpoint: r.get(2)?,
                p256dh: r.get(3)?,
                auth: r.get(4)?,
                kinds: serde_json::from_str(&kinds).unwrap_or_default(),
                created_at: r.get(6)?,
                last_ok: r.get(7)?,
                last_error: r.get(8)?,
                vapid: r.get(9)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// One subscription per endpoint; a repeat subscribe updates the
    /// console name and the kinds.
    pub fn push_sub_upsert(
        &self,
        console: &str,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
        kinds: &[String],
        vapid: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO push_subs(console, endpoint, p256dh, auth, kinds, created_at, vapid) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(endpoint) DO UPDATE SET console=?1, p256dh=?3, auth=?4, kinds=?5, vapid=?7",
            params![console, endpoint, p256dh, auth, serde_json::to_string(kinds)?, now_epoch(), vapid],
        )?;
        Ok(())
    }

    pub fn push_sub_delete(&self, endpoint: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute("DELETE FROM push_subs WHERE endpoint=?1", params![endpoint])? > 0)
    }

    pub fn push_sub_outcome(&self, endpoint: &str, ok: bool, error: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        if ok {
            conn.execute(
                "UPDATE push_subs SET last_ok=?2, last_error=NULL WHERE endpoint=?1",
                params![endpoint, now_epoch()],
            )?;
        } else {
            conn.execute(
                "UPDATE push_subs SET last_error=?2 WHERE endpoint=?1",
                params![endpoint, error],
            )?;
        }
        Ok(())
    }

    // ---- the input record (PROPOSALS-2026-09-H.md §4): every write to a
    // session's stdin, with the exact text, so the transcript can be
    // completed where the harness consumed input mid-turn without
    // recording it.

    pub fn record_input(
        &self,
        agent: &str,
        ingest_uuid: &str,
        source: &str,
        text: &str,
        mid_turn: bool,
        by: Option<&crate::caller::By>,
    ) -> Result<()> {
        let by = by.and_then(|b| serde_json::to_string(b).ok());
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO inputs(agent, ingest_uuid, ts, source, text, mid_turn, by_json) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![agent, ingest_uuid, now_epoch(), source, text, mid_turn as i64, by],
        )?;
        Ok(())
    }

    pub fn mark_input_acked(&self, ingest_uuid: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE inputs SET acked_at=?1 WHERE ingest_uuid=?2 AND acked_at IS NULL",
            params![now_epoch(), ingest_uuid],
        )?;
        Ok(())
    }

    /// Inputs written for an agent since `since` (epoch), oldest first.
    pub fn inputs_since(&self, agent: &str, since: f64) -> Result<Vec<InputRow>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare(
            "SELECT ingest_uuid, ts, source, text, mid_turn, acked_at FROM inputs WHERE agent=?1 AND ts>=?2 ORDER BY ts, id",
        )?;
        let rows = st.query_map(params![agent, since], |r| {
            Ok(InputRow {
                ingest_uuid: r.get(0)?,
                ts: r.get(1)?,
                source: r.get(2)?,
                text: r.get(3)?,
                mid_turn: r.get::<_, i64>(4)? != 0,
                acked_at: r.get(5)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    // ------------------------------------------------------------ queue

    /// An agent's queued messages, in order (PROPOSALS-2026-12-F §F3).
    pub fn queue(&self, agent: &str) -> Result<Vec<QueuedInput>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, text, at, ord FROM queued_inputs WHERE agent=?1 ORDER BY ord, at",
        )?;
        let rows = stmt
            .query_map([agent], |r| {
                Ok(QueuedInput {
                    id: r.get(0)?,
                    text: r.get(1)?,
                    at: r.get(2)?,
                    ord: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Queue a message last.
    pub fn queue_add(&self, agent: &str, text: &str) -> Result<QueuedInput> {
        let conn = self.conn.lock().unwrap();
        let at = now_epoch();
        let ord: f64 = conn
            .query_row(
                "SELECT COALESCE(MAX(ord), 0) FROM queued_inputs WHERE agent=?1",
                [agent],
                |r| r.get(0),
            )
            .unwrap_or(0.0)
            + 1.0;
        let id = format!("q{}", uuid::Uuid::new_v4().simple());
        conn.execute(
            "INSERT INTO queued_inputs(id, agent, text, at, ord) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![id, agent, text, at, ord],
        )?;
        Ok(QueuedInput {
            id,
            text: text.to_owned(),
            at,
            ord,
        })
    }

    pub fn queue_edit(&self, agent: &str, id: &str, text: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE queued_inputs SET text=?3 WHERE agent=?1 AND id=?2",
            params![agent, id, text],
        )? > 0)
    }

    pub fn queue_remove(&self, agent: &str, id: &str) -> Result<Option<QueuedInput>> {
        let item = self.queue(agent)?.into_iter().find(|q| q.id == id);
        if item.is_some() {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "DELETE FROM queued_inputs WHERE agent=?1 AND id=?2",
                params![agent, id],
            )?;
        }
        Ok(item)
    }

    /// Move a queued message one place up (`-1`) or down (`1`).
    pub fn queue_move(&self, agent: &str, id: &str, by: i32) -> Result<bool> {
        let items = self.queue(agent)?;
        let Some(i) = items.iter().position(|q| q.id == id) else {
            return Ok(false);
        };
        let j = i as i64 + by.signum() as i64;
        if j < 0 || j as usize >= items.len() {
            return Ok(false);
        }
        let (a, b) = (&items[i], &items[j as usize]);
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE queued_inputs SET ord=?2 WHERE id=?1",
            params![a.id, b.ord],
        )?;
        conn.execute(
            "UPDATE queued_inputs SET ord=?2 WHERE id=?1",
            params![b.id, a.ord],
        )?;
        Ok(true)
    }

    pub fn add_notice(
        &self,
        agent: &str,
        kind: &str,
        title: &str,
        body: Option<&str>,
        link: Option<&str>,
        person: Option<&str>,
    ) -> Result<Notice> {
        let conn = self.conn.lock().unwrap();
        let ts = now_epoch();
        // The id starts from the clock in milliseconds, not the last id: a
        // store restored from a copy a moment old (Litestream) would hand
        // out the lost ids again, and a console whose cursor had passed
        // them would skip that many new notices.
        conn.execute(
            "INSERT INTO notices(id, ts, agent, kind, title, body, link, person)
             VALUES(MAX(CAST(?1 * 1000 AS INTEGER), COALESCE((SELECT MAX(id) FROM notices), 0) + 1),
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![ts, agent, kind, title, body, link, person],
        )?;
        let id = conn.last_insert_rowid();
        let _ = conn.execute(
            "DELETE FROM notices WHERE ts < ?1",
            params![ts - 7.0 * 86400.0],
        );
        Ok(Notice {
            id,
            ts,
            agent: agent.to_owned(),
            kind: kind.to_owned(),
            title: title.to_owned(),
            body: body.map(str::to_owned),
            link: link.map(str::to_owned),
            person: person.map(str::to_owned),
        })
    }

    /// Notices with id > `since`, oldest first, at most `limit`.
    pub fn notices_since(&self, since: i64, limit: i64) -> Result<Vec<Notice>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, ts, agent, kind, title, body, link, person FROM notices WHERE id > ?1 ORDER BY id ASC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![since, limit], |r| {
            Ok(Notice {
                id: r.get(0)?,
                ts: r.get(1)?,
                agent: r.get(2)?,
                kind: r.get(3)?,
                title: r.get(4)?,
                body: r.get(5)?,
                link: r.get(6)?,
                person: r.get(7)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// The newest notice id (0 when none) — a cursor for "from now on".
    pub fn notices_head(&self) -> i64 {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT COALESCE(MAX(id), 0) FROM notices", [], |r| r.get(0))
            .unwrap_or(0)
    }

    /// What each agent's turns cost, from the `turn` events: in [from, to],
    /// and in all.
    pub fn turn_costs(
        &self,
        from: f64,
        to: f64,
    ) -> Result<std::collections::BTreeMap<String, TurnCosts>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT agent, ts, detail, kind FROM events WHERE kind IN ('turn', 'consulted') ORDER BY id ASC")?;
        let mut acc: std::collections::BTreeMap<String, TurnCosts> = Default::default();
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, f64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for (agent, ts, detail, kind) in rows.flatten() {
            let d: serde_json::Value = serde_json::from_str(&detail).unwrap_or_default();
            let e = acc.entry(agent).or_default();
            let within = ts >= from && ts <= to;
            if kind == "consulted" {
                e.side.add(&d);
                if within {
                    e.side_window.add(&d);
                }
                continue;
            }
            e.window_turns += i64::from(within);
            if let Some(t) = d["cost_usd"].as_f64() {
                e.last_total = Some(t);
                e.last_session = d["session"].as_str().map(str::to_owned);
            }
            if let Some(c) = d["cost_delta"].as_f64() {
                e.all += c;
                e.priced += 1;
                if within {
                    e.window += c;
                    e.window_priced += 1;
                }
            }
        }
        Ok(acc)
    }

    /// The total at an agent's last turn since `since`.
    pub fn last_turn_total(&self, agent: &str, since: f64) -> Result<Option<f64>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT detail FROM events WHERE kind = 'turn' AND agent = ?1 AND ts >= ?2 ORDER BY id DESC LIMIT 20",
        )?;
        let rows = stmt.query_map(params![agent, since], |r| r.get::<_, String>(0))?;
        let last = rows
            .flatten()
            .find_map(|d| serde_json::from_str::<serde_json::Value>(&d).ok()?["cost_usd"].as_f64());
        Ok(last)
    }

    /// Every turn and start on record, oldest first (turn_cost.rs).
    pub fn cost_events(&self) -> Result<Vec<FleetEvent>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, ts, agent, kind, detail FROM events WHERE kind IN ('turn', 'spawn', 'revive', 'branch') ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(FleetEvent {
                id: r.get(0)?,
                ts: r.get(1)?,
                agent: r.get(2)?,
                kind: r.get(3)?,
                detail: r
                    .get::<_, Option<String>>(4)?
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(serde_json::Value::Null),
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Set a recorded turn's cost, keeping what it said as `cost_was`.
    pub fn correct_turn_cost(&self, id: i64, cost: Option<f64>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let detail: String = conn.query_row(
            "SELECT detail FROM events WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        let mut d: serde_json::Value = serde_json::from_str(&detail)?;
        d["cost_was"] = d["cost_delta"].take();
        d["cost_delta"] = serde_json::json!(cost);
        conn.execute(
            "UPDATE events SET detail = ?2 WHERE id = ?1",
            params![id, d.to_string()],
        )?;
        Ok(())
    }

    /// Events in [from, to], optionally for one agent, newest last.
    pub fn events(
        &self,
        from: f64,
        to: f64,
        agent: Option<&str>,
        limit: i64,
    ) -> Result<Vec<FleetEvent>> {
        let conn = self.conn.lock().unwrap();
        let mut sql = String::from(
            "SELECT id, ts, agent, kind, detail FROM events WHERE ts >= ?1 AND ts <= ?2",
        );
        if agent.is_some() {
            sql.push_str(" AND agent = ?3");
        }
        sql.push_str(" ORDER BY ts DESC LIMIT ?4");
        let mut stmt = conn.prepare(&sql)?;
        let map = |r: &rusqlite::Row<'_>| {
            Ok(FleetEvent {
                id: r.get(0)?,
                ts: r.get(1)?,
                agent: r.get(2)?,
                kind: r.get(3)?,
                detail: r
                    .get::<_, Option<String>>(4)?
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(serde_json::Value::Null),
            })
        };
        let rows = if let Some(a) = agent {
            stmt.query_map(params![from, to, a, limit], map)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            stmt.query_map(params![from, to, "", limit], map)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        let mut rows = rows;
        rows.reverse();
        Ok(rows)
    }

    /// A project's messages (PROPOSALS-2026-11-A §A-6): its team thread,
    /// the older `board:` thread and its pairs' threads, newest `limit`,
    /// oldest first. Aspen's ambient notices are left out (the project's
    /// events say what they said), and a post to several members is one.
    pub fn project_messages(&self, id: &str, limit: i64) -> Result<Vec<StoredMessage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,uuid,thread,sender,recipient,to_display,urgency,body,record_ref,
                    created_at,delivered_at,delivered_via,ingested_at,post
             FROM messages
             WHERE (thread = ?1 OR thread = ?2 OR thread LIKE ?3) AND urgency != 'ambient'
             ORDER BY created_at DESC LIMIT ?4",
        )?;
        let rows = stmt
            .query_map(
                params![
                    format!("project:{id}"),
                    format!("board:{id}"),
                    format!("pair:{id}:%"),
                    limit * 4
                ],
                row_to_message,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut seen = std::collections::HashSet::new();
        let mut out: Vec<StoredMessage> = rows
            .into_iter()
            .filter(|m| seen.insert(m.post.clone().unwrap_or_else(|| m.id.to_string())))
            .take(limit as usize)
            .collect();
        out.reverse();
        Ok(out)
    }

    /// Bus rows in a time window (for the History timeline).
    /// Messages after this id, oldest first (the search index reads the
    /// bus as it grows).
    pub fn messages_after(&self, after: i64, limit: i64) -> Result<Vec<StoredMessage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,uuid,thread,sender,recipient,to_display,urgency,body,record_ref,
                    created_at,delivered_at,delivered_via,ingested_at,post
             FROM messages WHERE id > ?1 ORDER BY id LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![after, limit], row_to_message)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn messages_between(&self, from: f64, to: f64, limit: i64) -> Result<Vec<StoredMessage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,uuid,thread,sender,recipient,to_display,urgency,body,record_ref,
                    created_at,delivered_at,delivered_via,ingested_at,post
             FROM messages WHERE created_at >= ?1 AND created_at <= ?2 ORDER BY created_at DESC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![from, to, limit], row_to_message)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut rows = rows;
        rows.reverse();
        Ok(rows)
    }

    // ------------------------------------------------------------------ links

    pub fn add_link(
        &self,
        src: &str,
        dst: &str,
        two_way: bool,
        purpose: Option<&str>,
        urgency: Option<&str>,
    ) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        // One link per (src, dst); re-adding updates it.
        let existing: Option<i64> = conn
            .query_row(
                "SELECT id FROM links WHERE src=?1 AND dst=?2",
                params![src, dst],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            conn.execute(
                "UPDATE links SET two_way=?2, purpose=?3, urgency=?4 WHERE id=?1",
                params![id, two_way as i64, purpose, urgency],
            )?;
            return Ok(id);
        }
        conn.execute(
            "INSERT INTO links(src, dst, two_way, purpose, urgency, created_at) VALUES(?1,?2,?3,?4,?5,?6)",
            params![src, dst, two_way as i64, purpose, urgency, now_epoch()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn links(&self) -> Result<Vec<Link>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, src, dst, two_way, purpose, urgency, created_at FROM links ORDER BY created_at",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Link {
                    id: r.get(0)?,
                    src: r.get(1)?,
                    dst: r.get(2)?,
                    two_way: r.get::<_, i64>(3)? != 0,
                    purpose: r.get(4)?,
                    urgency: r.get(5)?,
                    created_at: r.get(6)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn delete_link(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM links WHERE id=?1", params![id])?;
        Ok(())
    }

    /// Delete by endpoints (used when mirroring a peer's deletion).
    pub fn delete_link_by_ends(&self, src: &str, dst: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM links WHERE src=?1 AND dst=?2",
            params![src, dst],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------ adoptions

    /// Sessions already looked at for a repo. Empty = the detector has never
    /// run here (it baselines instead of announcing history).
    pub fn seen_sessions(&self, repo: &Path) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT session_id FROM seen_sessions WHERE repo=?1")?;
        let rows = stmt
            .query_map(params![repo.to_string_lossy()], |r| r.get(0))?
            .collect::<std::result::Result<Vec<String>, _>>()?;
        Ok(rows)
    }

    pub fn mark_seen(&self, repo: &Path, sessions: &[String]) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        for s in sessions {
            conn.execute(
                "INSERT OR IGNORE INTO seen_sessions(repo, session_id) VALUES(?1, ?2)",
                params![repo.to_string_lossy(), s],
            )?;
        }
        Ok(())
    }

    /// Every session id Aspen has ever attached a name to: heads, bookmarks,
    /// lineage children. The detector treats these as "ours".
    pub fn known_sessions(&self) -> Result<std::collections::HashSet<String>> {
        let conn = self.conn.lock().unwrap();
        let mut out = std::collections::HashSet::new();
        for sql in [
            "SELECT session_id FROM agents WHERE session_id IS NOT NULL",
            "SELECT session_id FROM bookmarks",
            "SELECT child_session FROM lineage",
            "SELECT parent_session FROM lineage",
        ] {
            let mut stmt = conn.prepare(sql)?;
            for r in stmt.query_map([], |r| r.get::<_, String>(0))? {
                out.insert(r?);
            }
        }
        Ok(out)
    }

    /// Which agent owns a session: its head, or a bookmark of it.
    pub fn agent_for_session(&self, session: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let head: Option<String> = conn
            .query_row(
                "SELECT name FROM agents WHERE session_id=?1",
                params![session],
                |r| r.get(0),
            )
            .optional()?;
        if head.is_some() {
            return Ok(head);
        }
        let bm: Option<String> = conn
            .query_row(
                "SELECT agent FROM bookmarks WHERE session_id=?1 ORDER BY created_at DESC LIMIT 1",
                params![session],
                |r| r.get(0),
            )
            .optional()?;
        if bm.is_some() {
            return Ok(bm);
        }
        Ok(conn
            .query_row(
                "SELECT agent FROM lineage WHERE child_session=?1",
                params![session],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Record (or reopen) an adoption. Returns the row id, or None if an
    /// unresolved row for the session already exists.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_adoption(
        &self,
        repo: &Path,
        session_id: &str,
        kind: &str,
        of_agent: Option<&str>,
        parent_session: Option<&str>,
        fork_message: Option<&str>,
        title: Option<&str>,
        entrypoint: Option<&str>,
    ) -> Result<Option<i64>> {
        let conn = self.conn.lock().unwrap();
        let existing: Option<(i64, Option<String>)> = conn
            .query_row(
                "SELECT id, resolved FROM adoptions WHERE session_id=?1",
                params![session_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match existing {
            Some((_, None)) => Ok(None),
            Some((id, Some(_))) => {
                conn.execute(
                    "UPDATE adoptions SET kind=?2, of_agent=?3, title=?4, entrypoint=?5,
                     first_seen=?6, resolved=NULL, resolved_at=NULL, resolved_as=NULL WHERE id=?1",
                    params![id, kind, of_agent, title, entrypoint, now_epoch()],
                )?;
                Ok(Some(id))
            }
            None => {
                conn.execute(
                    "INSERT INTO adoptions(repo, session_id, kind, of_agent, parent_session,
                     fork_message, title, entrypoint, first_seen)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        repo.to_string_lossy(),
                        session_id,
                        kind,
                        of_agent,
                        parent_session,
                        fork_message,
                        title,
                        entrypoint,
                        now_epoch()
                    ],
                )?;
                Ok(Some(conn.last_insert_rowid()))
            }
        }
    }

    pub fn adoptions(&self, unresolved_only: bool) -> Result<Vec<Adoption>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT id, repo, session_id, kind, of_agent, parent_session, fork_message, title,
                    entrypoint, first_seen, resolved, resolved_at, resolved_as
             FROM adoptions {} ORDER BY first_seen DESC LIMIT 200",
            if unresolved_only {
                "WHERE resolved IS NULL"
            } else {
                ""
            }
        ))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Adoption {
                    id: r.get(0)?,
                    repo: PathBuf::from(r.get::<_, String>(1)?),
                    session_id: r.get(2)?,
                    kind: r.get(3)?,
                    of_agent: r.get(4)?,
                    parent_session: r.get(5)?,
                    fork_message: r.get(6)?,
                    title: r.get(7)?,
                    entrypoint: r.get(8)?,
                    first_seen: r.get(9)?,
                    resolved: r.get(10)?,
                    resolved_at: r.get(11)?,
                    resolved_as: r.get(12)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn adoption(&self, id: i64) -> Result<Option<Adoption>> {
        Ok(self.adoptions(false)?.into_iter().find(|a| a.id == id))
    }

    pub fn resolve_adoption(&self, id: i64, how: &str, as_agent: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE adoptions SET resolved=?2, resolved_at=?3, resolved_as=?4 WHERE id=?1",
            params![id, how, now_epoch(), as_agent],
        )?;
        Ok(())
    }

    /// When an adoption for this session was last answered (any kind).
    pub fn adoption_resolved_at(&self, session: &str) -> Result<Option<f64>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT resolved_at FROM adoptions WHERE session_id=?1",
                params![session],
                |r| r.get::<_, Option<f64>>(0),
            )
            .optional()?
            .flatten())
    }

    // ------------------------------------------------------------ boards

    /// Every board, tombstones included when `with_deleted` (sync needs
    /// them; the console does not).
    pub fn boards(&self, with_deleted: bool) -> Result<Vec<Board>> {
        #[cfg(test)]
        FULL_READS.with(|n| n.set(n.get() + 1));
        self.read_boards(with_deleted, None)
    }

    /// One project, deleted or not. For its mesh alone, use
    /// [`Self::board_facts`].
    pub fn board(&self, id: &str) -> Result<Option<Board>> {
        Ok(self.read_boards(true, Some(id))?.pop())
    }

    /// What a permission or a holder test needs about every project,
    /// deleted ones too. [`Self::boards`] decodes all of each one's record,
    /// its team, notes, and decisions, which is too much for a question
    /// that's asked many times in one answer (w-f369).
    pub fn board_facts(&self) -> Result<Vec<BoardFacts>> {
        self.read_facts(None)
    }

    /// The same about one project.
    pub fn board_fact(&self, id: &str) -> Result<Option<BoardFacts>> {
        Ok(self.read_facts(Some(id))?.pop())
    }

    fn read_facts(&self, id: Option<&str>) -> Result<Vec<BoardFacts>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare_cached(
            "SELECT id, name, mesh, creator, query FROM boards WHERE ?1 IS NULL OR id = ?1",
        )?;
        let rows = stmt
            .query_map([id], |r| {
                Ok(BoardFacts {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    mesh: r.get(2)?,
                    creator: r.get(3)?,
                    // As `boards` reads it: a query that isn't JSON is none.
                    query: r.get::<_, Option<String>>(4)?.is_some_and(|q| {
                        serde_json::from_str::<Option<serde_json::Value>>(&q)
                            .is_ok_and(|q| q.is_some())
                    }),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    fn read_boards(&self, with_deleted: bool, only: Option<&str>) -> Result<Vec<Board>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare_cached(
            "SELECT id, name, layout, updated_at, deleted, query, pairs, bench, tab_order, status, charter, notes, rail, stamps, decisions, roots, links, pins, settings, memory, edited_by, mesh, creator, agents, answers, goal, code, joins FROM boards WHERE ?1 IS NULL OR id = ?1 ORDER BY updated_at DESC",
        )?;
        let rows = stmt
            .query_map([only], |r| {
                Ok(Board {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    layout: serde_json::from_str(&r.get::<_, String>(2)?)
                        .unwrap_or(serde_json::Value::Null),
                    updated_at: r.get(3)?,
                    deleted: r.get::<_, i64>(4)? != 0,
                    query: r
                        .get::<_, Option<String>>(5)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    pairs: r
                        .get::<_, Option<String>>(6)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    bench: r
                        .get::<_, Option<String>>(7)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    tab_order: r
                        .get::<_, Option<String>>(8)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    status: r
                        .get::<_, Option<String>>(9)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    charter: r
                        .get::<_, Option<String>>(10)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    notes: r
                        .get::<_, Option<String>>(11)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    rail: r
                        .get::<_, Option<String>>(12)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    stamps: r
                        .get::<_, Option<String>>(13)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    decisions: r
                        .get::<_, Option<String>>(14)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    roots: r
                        .get::<_, Option<String>>(15)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    links: r
                        .get::<_, Option<String>>(16)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    pins: r
                        .get::<_, Option<String>>(17)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    settings: r
                        .get::<_, Option<String>>(18)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    memory: r
                        .get::<_, Option<String>>(19)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    edited_by: r
                        .get::<_, Option<String>>(20)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    mesh: r.get::<_, Option<String>>(21)?,
                    creator: r.get::<_, Option<String>>(22)?,
                    agents: r
                        .get::<_, Option<String>>(23)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    answers: r
                        .get::<_, Option<String>>(24)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    goal: r
                        .get::<_, Option<String>>(25)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    code: r
                        .get::<_, Option<String>>(26)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                    joins: r
                        .get::<_, Option<String>>(27)?
                        .and_then(|q| serde_json::from_str(&q).ok()),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        // A project this node was removed from is out of every list
        // (Proposal J §4.5); with tombstones, sync and the Removed
        // projects view still see it.
        let removed: std::collections::HashSet<String> = if with_deleted {
            Default::default()
        } else {
            Self::removed_ids(&conn)
        };
        Ok(rows
            .into_iter()
            .filter(|b| with_deleted || (!b.deleted && !removed.contains(&b.id)))
            .collect())
    }

    /// The ids in `removed_projects`, on a connection the caller holds
    /// (the store's lock isn't reentrant).
    fn removed_ids(conn: &rusqlite::Connection) -> std::collections::HashSet<String> {
        let Ok(mut stmt) = conn.prepare("SELECT id FROM removed_projects") else {
            return Default::default();
        };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
            .unwrap_or_default()
    }

    /// The projects this node was removed from (Proposal J §4.5): `hide`
    /// kept the copy, `delete` didn't.
    pub fn removed_projects(&self) -> Result<Vec<RemovedProject>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT id, name, mesh, at, mode FROM removed_projects ORDER BY at DESC")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(RemovedProject {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    mesh: r.get(2)?,
                    at: r.get(3)?,
                    mode: r.get(4)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Record that this node was removed from a project. With `delete`,
    /// its rows go too: the board, work items, and file entries, never
    /// tombstoned, so no peer takes the delete. Returns the shas of the
    /// file entries removed, for the caller to drop unused blobs.
    pub fn remove_project(
        &self,
        id: &str,
        name: &str,
        mesh: &str,
        mode: &str,
    ) -> Result<Vec<String>> {
        let shas: Vec<String> = if mode == "delete" {
            self.file_entries(Some(id))?
                .into_iter()
                .map(|e| e.sha)
                .chain(
                    self.standard_rows(Some(id))?
                        .iter()
                        .flat_map(|r| r.files().iter().map(|f| f.sha.clone())),
                )
                .filter(|s| !s.is_empty())
                .collect()
        } else {
            vec![]
        };
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO removed_projects(id, name, mesh, at, mode) VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET mode = excluded.mode",
            params![id, name, mesh, now_epoch(), mode],
        )?;
        if mode == "delete" {
            conn.execute("DELETE FROM boards WHERE id = ?1", params![id])?;
            conn.execute("DELETE FROM project_work WHERE project = ?1", params![id])?;
            conn.execute(
                "DELETE FROM project_standards WHERE project = ?1",
                params![id],
            )?;
            conn.execute("DELETE FROM project_files WHERE project = ?1", params![id])?;
            conn.execute("DELETE FROM project_disk WHERE project = ?1", params![id])?;
            conn.execute("DELETE FROM desks WHERE project = ?1", params![id])?;
        }
        Ok(shas)
    }

    /// Forget a removal: the node holds the project again, or the person
    /// deleted the hidden copy (then `purge` deletes its rows too).
    pub fn forget_removal(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM removed_projects WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Merge a board from a peer, field by field (A-9); returns whether
    /// the stored row changed.
    pub fn upsert_board(&self, b: &Board) -> Result<bool> {
        self.hlc_observe(b.updated_at);
        self.merge_board(&serde_json::to_value(b)?, false)
    }

    /// Merge the console's write (its raw JSON: a field it does not send
    /// is kept), the edited fields stamped now.
    pub fn upsert_board_from_console(&self, b: &serde_json::Value) -> Result<bool> {
        self.merge_board(b, true)
    }

    fn merge_board(&self, inc: &serde_json::Value, console: bool) -> Result<bool> {
        let id = inc
            .get("id")
            .and_then(|i| i.as_str())
            .ok_or_else(|| anyhow::anyhow!("a board needs an id"))?
            .to_owned();
        // A desk's fields aren't the project's (Proposal J §4.4). A board
        // with them is from a node before J4, always the mesh owner's
        // (only they pull whole tables), or from code that hasn't split
        // them: they go to the owner's desk.
        let mut desk_changed = false;
        let has_desk = DESK_FIELDS.iter().any(|f| inc.get(*f).is_some());
        let stripped;
        let inc = if has_desk {
            let mut d = serde_json::Map::new();
            let mut v = inc.clone();
            let o = v.as_object_mut().expect("a board is an object");
            let mut dst = serde_json::Map::new();
            let t = inc
                .get("updated_at")
                .and_then(|t| t.as_f64())
                .unwrap_or(0.0);
            for f in DESK_FIELDS {
                if let Some(x) = o.remove(*f) {
                    d.insert((*f).to_owned(), x);
                    let st = inc
                        .get("stamps")
                        .and_then(|s| s.get(*f))
                        .and_then(|x| x.as_f64())
                        .unwrap_or(t);
                    dst.insert((*f).to_owned(), serde_json::json!(st));
                }
                if let Some(st) = o.get_mut("stamps").and_then(|s| s.as_object_mut()) {
                    st.remove(*f);
                }
            }
            // Who is on it, for a board that has no `agents` yet.
            let held_agents = self
                .boards(true)?
                .into_iter()
                .find(|x| x.id == id)
                .and_then(|b| b.agents);
            let names = panes_and_bench(
                d.get("layout").unwrap_or(&serde_json::Value::Null),
                d.get("bench"),
            );
            if held_agents.is_none() && o.get("agents").is_none() && !names.is_empty() {
                let at = if t > 0.0 { t } else { now_epoch() };
                o.insert(
                    "agents".into(),
                    serde_json::Value::Array(
                        names
                            .iter()
                            .map(|a| agent_entry(a, OWNER_DESK, "migration", at))
                            .collect(),
                    ),
                );
            }
            d.insert("stamps".into(), serde_json::Value::Object(dst));
            // A board with desk fields comes from this node's console or an
            // older node of the owner's (before J4, a board carried the
            // owner's layout). The console's go to this node's person; the
            // older node's to the owner's desk, kept only on the owner's
            // nodes (desks go to their person's nodes).
            let mine = self.desk_key();
            let to = if console {
                Some(mine)
            } else {
                (mine == OWNER_DESK).then(|| OWNER_DESK.to_owned())
            };
            if let Some(to) = to {
                desk_changed = self.merge_desk(&id, &to, &serde_json::Value::Object(d), console)?;
            }
            stripped = v;
            &stripped
        } else {
            inc
        };
        let now = self.hlc_now();
        let cur = self
            .boards(true)?
            .into_iter()
            .find(|x| x.id == id)
            .map(serde_json::to_value)
            .transpose()?;
        // A project made on this version starts with work items and memory
        // on; one from before (or from an older node) has neither set, so
        // both stay off until the operator turns them on (§G).
        let defaulted;
        let inc = if cur.is_none() && console {
            let mut v = inc.clone();
            if let Some(o) = v.as_object_mut() {
                let s = o.entry("settings").or_insert_with(|| serde_json::json!({}));
                if !s.is_object() {
                    *s = serde_json::json!({});
                }
                let s = s.as_object_mut().expect("an object");
                s.entry("work").or_insert(serde_json::Value::Bool(true));
                s.entry("memory").or_insert(serde_json::Value::Bool(true));
            }
            defaulted = v;
            &defaulted
        } else {
            inc
        };
        let merged = merge_board_json(cur.as_ref(), inc, console, now);
        // Who wrote it isn't a change by itself.
        let without = |v: Option<&serde_json::Value>| {
            v.and_then(|s| s.as_object()).map(|o| {
                let mut o = o.clone();
                o.remove("edited_by");
                o
            })
        };
        let unchanged = cur.as_ref().is_some_and(|c| {
            BOARD_FIELDS
                .iter()
                .filter(|f| **f != "edited_by")
                .all(|f| c.get(*f) == merged.get(*f))
                && c.get("mesh") == merged.get("mesh")
                && c.get("creator") == merged.get("creator")
                && without(c.get("stamps")) == without(merged.get("stamps"))
        });
        if unchanged {
            return Ok(desk_changed);
        }
        let b: Board = serde_json::from_value(merged)?;
        self.write_board(&b)?;
        Ok(true)
    }

    /// One desk (Proposal J §4.4), with its `stamps`.
    pub fn desk(&self, project: &str, person: &str) -> Option<serde_json::Value> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT desk FROM desks WHERE project = ?1 AND person = ?2",
            params![project, person],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
    }

    /// Every desk held here: (project, person, desk).
    /// This node's desk key (see the field).
    pub fn desk_key(&self) -> String {
        self.desk_key.lock().unwrap().clone()
    }

    pub fn set_desk_key(&self, key: &str) {
        *self.desk_key.lock().unwrap() = key.to_owned();
    }

    pub fn delete_desk(&self, project: &str, person: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM desks WHERE project=?1 AND person=?2",
            params![project, person],
        )?;
        Ok(())
    }

    pub fn desks(&self) -> Vec<(String, String, serde_json::Value)> {
        let conn = self.conn.lock().unwrap();
        let Ok(mut stmt) =
            conn.prepare("SELECT project, person, desk FROM desks ORDER BY project, person")
        else {
            return vec![];
        };
        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map(|it| {
            it.filter_map(|r| r.ok())
                .filter_map(|(p, q, d)| serde_json::from_str(&d).ok().map(|d| (p, q, d)))
                .collect()
        })
        .unwrap_or_default()
    }

    /// Merge a desk (see [`merge_desk_json`]); returns whether it changed.
    pub fn merge_desk(
        &self,
        project: &str,
        person: &str,
        inc: &serde_json::Value,
        console: bool,
    ) -> Result<bool> {
        let now = self.hlc_now();
        let cur = self.desk(project, person);
        let merged = merge_desk_json(cur.as_ref(), inc, console, now);
        if cur.as_ref() == Some(&merged) {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO desks(project, person, desk, updated_at) VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(project, person) DO UPDATE SET desk = excluded.desk, updated_at = excluded.updated_at",
            params![project, person, merged.to_string(), now],
        )?;
        Ok(true)
    }

    /// A digest of one desk, for the roster's desk map.
    pub fn desk_digests(&self) -> std::collections::BTreeMap<(String, String), String> {
        self.desks()
            .into_iter()
            .map(|(p, q, d)| {
                let text = d.to_string();
                ((p, q), fnv_hex(&[text.as_bytes()]))
            })
            .collect()
    }

    /// Move every board's desk fields to the desk of `key`, this node's
    /// person (the owner's on the owner's nodes), and fill its `agents`
    /// from its panes and bench, once (Proposal J §4.4). The console then
    /// reads the same layout it showed before. Returns how many boards
    /// moved.
    pub fn split_desks(&self, key: &str) -> Result<usize> {
        let rows: Vec<(String, String)> = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT id, json_object('id', id, 'layout', json(layout), 'tab_order', json(tab_order), 'rail', json(rail), 'pairs', json(pairs), 'bench', json(bench), 'stamps', json(stamps), 'updated_at', updated_at, 'agents', json(agents))
                 FROM boards WHERE layout IS NOT NULL AND layout != 'null'",
            )?;
            let it =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            it.filter_map(|r| r.ok()).collect()
        };
        let mut n = 0;
        for (id, text) in rows {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            let t = v.get("updated_at").and_then(|t| t.as_f64()).unwrap_or(0.0);
            let mut d = serde_json::Map::new();
            let mut st = serde_json::Map::new();
            for f in DESK_FIELDS {
                if let Some(x) = v.get(*f).filter(|x| !x.is_null()) {
                    d.insert((*f).to_owned(), x.clone());
                    st.insert(
                        (*f).to_owned(),
                        serde_json::json!(v
                            .get("stamps")
                            .and_then(|s| s.get(*f))
                            .and_then(|x| x.as_f64())
                            .unwrap_or(t)),
                    );
                }
            }
            d.insert("stamps".into(), serde_json::Value::Object(st));
            if self.desk(&id, key).is_none() {
                self.merge_desk(&id, key, &serde_json::Value::Object(d), false)?;
            }
            let names = panes_and_bench(
                v.get("layout").unwrap_or(&serde_json::Value::Null),
                v.get("bench"),
            );
            let agents = if v.get("agents").is_some_and(|a| !a.is_null()) || names.is_empty() {
                None
            } else {
                Some(serde_json::Value::Array(
                    names
                        .iter()
                        .map(|a| agent_entry(a, OWNER_DESK, "migration", t))
                        .collect(),
                ))
            };
            let conn = self.conn.lock().unwrap();
            // The desk's stamps leave the record, so every node's record
            // digest agrees after it splits.
            let stamps = v.get("stamps").and_then(|s| s.as_object()).map(|o| {
                let mut o = o.clone();
                for f in DESK_FIELDS {
                    o.remove(*f);
                }
                serde_json::Value::Object(o).to_string()
            });
            conn.execute(
                "UPDATE boards SET layout = 'null', tab_order = NULL, rail = NULL, pairs = NULL, bench = NULL,
                   stamps = COALESCE(?2, stamps), agents = COALESCE(?3, agents) WHERE id = ?1",
                params![id, stamps, agents.map(|a| a.to_string())],
            )?;
            n += 1;
        }
        Ok(n)
    }

    /// Give every project from before J2 the primary mesh, once at start
    /// (Proposal J §4.1). Every node of a mesh writes the same value, so
    /// the digests agree again. Returns how many rows it set.
    pub fn fill_board_mesh(&self, primary: &str) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "UPDATE boards SET mesh = ?1 WHERE mesh IS NULL",
            params![primary],
        )?)
    }

    fn write_board(&self, b: &Board) -> Result<()> {
        let j = |v: &Option<serde_json::Value>| v.as_ref().map(|q| q.to_string());
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO boards(id, name, layout, updated_at, deleted, query, pairs, bench, tab_order, status, charter, notes, rail, stamps, decisions, roots, links, pins, settings, memory, edited_by, mesh, creator, agents, answers, goal, code, joins)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)
             ON CONFLICT(id) DO UPDATE SET name=?2, layout=?3, updated_at=?4, deleted=?5, query=?6, pairs=?7,
               bench=?8, tab_order=?9, status=?10, charter=?11, notes=?12, rail=?13, stamps=?14, decisions=?15, roots=?16, links=?17, pins=?18, settings=?19, memory=?20, edited_by=?21, mesh=?22, creator=?23, agents=?24, answers=?25, goal=?26, code=?27, joins=?28",
            params![
                b.id,
                b.name,
                serde_json::to_string(&b.layout)?,
                b.updated_at,
                b.deleted as i64,
                j(&b.query),
                j(&b.pairs),
                j(&b.bench),
                j(&b.tab_order),
                j(&b.status),
                j(&b.charter),
                j(&b.notes),
                j(&b.rail),
                j(&b.stamps),
                j(&b.decisions),
                j(&b.roots),
                j(&b.links),
                j(&b.pins),
                j(&b.settings),
                j(&b.memory),
                j(&b.edited_by),
                b.mesh,
                b.creator,
                j(&b.agents),
                j(&b.answers),
                j(&b.goal),
                j(&b.code),
                j(&b.joins)
            ],
        )?;
        Ok(())
    }

    /// Tombstone a board: `deleted` stamped now, the rest kept (so a peer
    /// merging it field by field takes the delete).
    pub fn delete_board(&self, id: &str) -> Result<()> {
        let mut v = serde_json::json!({ "id": id, "deleted": true });
        if let Some(cur) = self.boards(true)?.into_iter().find(|x| x.id == id) {
            if let Some(st) = cur.stamps {
                v["stamps"] = st;
            }
        }
        self.merge_board(&v, true)?;
        Ok(())
    }

    /// A digest of (id, updated_at) over every board including tombstones;
    /// rides the roster so peers know when to pull.
    /// A digest of every board, tombstones included, rides the roster so
    /// peers know when to pull. It covers each row whole (values and
    /// per-field stamps, A-9): two nodes that stamped different edits at
    /// the same instant still differ, and pull.
    pub fn boards_digest(&self) -> String {
        let mut acc: u64 = 0xcbf29ce484222325;
        let mut rows = self.boards(true).unwrap_or_default();
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        for b in rows {
            let text = serde_json::to_string(&b).unwrap_or_default();
            for byte in text.as_bytes() {
                acc ^= *byte as u64;
                acc = acc.wrapping_mul(0x100000001b3);
            }
        }
        format!("{acc:016x}")
    }

    // --------------------------------------------------------- served roots

    /// Folders the operator added to what is served (PROPOSALS-2026-11-C
    /// §C-3), for `agent:<key>` or `repo:<path>` scopes: (scope, path).
    pub fn served_roots(&self, scopes: &[String]) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT scope, path FROM served_roots ORDER BY added_at")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .filter_map(|r| r.ok())
            .filter(|(sc, _)| scopes.iter().any(|x| x == sc))
            .collect();
        Ok(rows)
    }

    pub fn add_served_root(&self, scope: &str, path: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO served_roots(scope, path, added_at) VALUES(?1, ?2, ?3)",
            params![scope, path, now_epoch()],
        )?;
        Ok(())
    }

    pub fn remove_served_root(&self, scope: &str, path: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute(
            "DELETE FROM served_roots WHERE scope = ?1 AND path = ?2",
            params![scope, path],
        )? > 0)
    }

    // --------------------------------------------------------- project files

    /// The manifest (PROPOSALS-2026-11-A §5): every entry of one project,
    /// or of all, deleted ones included.
    pub fn file_entries(&self, project: Option<&str>) -> Result<Vec<crate::projfiles::FileEntry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT entry FROM project_files WHERE (?1 IS NULL OR project = ?1) ORDER BY project, path",
        )?;
        let rows = stmt
            .query_map(params![project], |r| r.get::<_, String>(0))?
            .filter_map(|r| r.ok())
            .filter_map(|t| serde_json::from_str(&t).ok())
            .collect();
        Ok(rows)
    }

    pub fn file_entry(
        &self,
        project: &str,
        path: &str,
    ) -> Result<Option<crate::projfiles::FileEntry>> {
        let conn = self.conn.lock().unwrap();
        let t: Option<String> = conn
            .query_row(
                "SELECT entry FROM project_files WHERE project = ?1 AND path = ?2",
                params![project, path],
                |r| r.get(0),
            )
            .optional()?;
        Ok(t.and_then(|t| serde_json::from_str(&t).ok()))
    }

    pub fn put_file_entry(&self, e: &crate::projfiles::FileEntry) -> Result<()> {
        self.hlc_observe(e.at);
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO project_files(project, path, entry) VALUES(?1, ?2, ?3)
             ON CONFLICT(project, path) DO UPDATE SET entry = ?3",
            params![e.project, e.path, serde_json::to_string(e)?],
        )?;
        Ok(())
    }

    // -------------------------------------------------------------- libraries

    /// Rows of libraries and of the projects that use them (library.rs):
    /// one project's, or every project's.
    pub fn standard_rows(&self, project: Option<&str>) -> Result<Vec<crate::library::Row>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT row FROM project_standards WHERE (?1 IS NULL OR project = ?1) ORDER BY project, id",
        )?;
        let rows = stmt
            .query_map(params![project], |r| r.get::<_, String>(0))?
            .filter_map(|r| r.ok())
            .filter_map(|t| serde_json::from_str(&t).ok())
            .collect();
        Ok(rows)
    }

    pub fn standard_row(&self, project: &str, id: &str) -> Result<Option<crate::library::Row>> {
        let conn = self.conn.lock().unwrap();
        let t: Option<String> = conn
            .query_row(
                "SELECT row FROM project_standards WHERE project = ?1 AND id = ?2",
                params![project, id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(t.and_then(|t| serde_json::from_str(&t).ok()))
    }

    pub fn put_standard_row(&self, r: &crate::library::Row) -> Result<()> {
        self.hlc_observe(r.stamp());
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO project_standards(project, id, row) VALUES(?1, ?2, ?3)
             ON CONFLICT(project, id) DO UPDATE SET row = ?3",
            params![r.project(), r.id(), serde_json::to_string(r)?],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------ work ledger

    /// Work items (PROPOSALS-2026-12-G §G1): one project's, or every
    /// project's, deleted ones included.
    pub fn work_items(&self, project: Option<&str>) -> Result<Vec<crate::work::WorkItem>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT item FROM project_work WHERE (?1 IS NULL OR project = ?1) ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![project], |r| r.get::<_, String>(0))?
            .filter_map(|r| r.ok())
            .filter_map(|t| serde_json::from_str(&t).ok())
            .collect();
        Ok(rows)
    }

    pub fn work_item(&self, id: &str) -> Result<Option<crate::work::WorkItem>> {
        let conn = self.conn.lock().unwrap();
        let t: Option<String> = conn
            .query_row(
                "SELECT item FROM project_work WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(t.and_then(|t| serde_json::from_str(&t).ok()))
    }

    pub fn put_work(&self, w: &crate::work::WorkItem) -> Result<()> {
        self.hlc_observe(w.edited.max(w.at));
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO project_work(id, project, item) VALUES(?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET project = ?2, item = ?3",
            params![w.id, w.project, serde_json::to_string(w)?],
        )?;
        Ok(())
    }

    /// Note the peer a record's version came through, when that peer
    /// didn't make it (PROPOSALS-2026-12-I Part 2 §5.3: "by X, via P").
    /// Kept on this node only. `at` is the version's stamp: a later
    /// version, from anywhere, hides it.
    pub fn set_via(&self, kind: &str, id: &str, peer: &str, at: f64) {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO merged_via(kind, id, peer, at) VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(kind, id) DO UPDATE SET peer = ?3, at = ?4",
            params![kind, id, peer, at],
        );
    }

    /// The peer a record's version `at` came through, if it was relayed.
    pub fn via(&self, kind: &str, id: &str, at: f64) -> Option<String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT peer, at FROM merged_via WHERE kind = ?1 AND id = ?2",
            params![kind, id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)),
        )
        .ok()
        .filter(|(_, t)| (*t - at).abs() < 1e-6)
        .map(|(p, _)| p)
    }

    /// A digest over every work item; rides the roster like boards'.
    pub fn work_digest(&self) -> String {
        let mut acc: u64 = 0xcbf29ce484222325;
        let conn = self.conn.lock().unwrap();
        let Ok(mut stmt) = conn.prepare("SELECT item FROM project_work ORDER BY id") else {
            return String::new();
        };
        let rows: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map(|it| it.filter_map(|r| r.ok()).collect())
            .unwrap_or_default();
        for text in rows {
            for byte in text.as_bytes() {
                acc ^= *byte as u64;
                acc = acc.wrapping_mul(0x100000001b3);
            }
        }
        format!("{acc:016x}")
    }

    /// A digest of each project's parts: its record (the board), its work
    /// items, its file entries (Proposal J §4.3), and its standards. A part this
    /// node holds nothing of is empty. Every project any part names is
    /// listed.
    pub fn project_digests(&self) -> std::collections::BTreeMap<String, ProjectDigest> {
        let mut out: std::collections::BTreeMap<String, ProjectDigest> = Default::default();
        for b in self.boards(true).unwrap_or_default() {
            let text = serde_json::to_string(&b).unwrap_or_default();
            out.entry(b.id.clone()).or_default().record = fnv_hex(&[text.as_bytes()]);
        }
        for (table, order, part) in [
            ("project_work", "project, id", 1usize),
            ("project_files", "project, path", 2usize),
        ] {
            let col = if part == 1 { "item" } else { "entry" };
            let rows: Vec<(String, String)> = {
                let conn = self.conn.lock().unwrap();
                let Ok(mut stmt) = conn.prepare(&format!(
                    "SELECT project, {col} FROM {table} ORDER BY {order}"
                )) else {
                    continue;
                };
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                    .map(|it| it.filter_map(|r| r.ok()).collect())
                    .unwrap_or_default()
            };
            // Each row in one form, so two copies that hold the same data
            // agree however each was written.
            let canon = |t: &str| -> String {
                let v = if part == 1 {
                    serde_json::from_str::<crate::work::WorkItem>(t)
                        .ok()
                        .and_then(|w| serde_json::to_string(&w).ok())
                } else {
                    serde_json::from_str::<crate::projfiles::FileEntry>(t)
                        .ok()
                        .and_then(|e| serde_json::to_string(&e).ok())
                };
                v.unwrap_or_else(|| t.to_owned())
            };
            let mut i = 0;
            while i < rows.len() {
                let project = rows[i].0.clone();
                let mut texts: Vec<String> = Vec::new();
                while i < rows.len() && rows[i].0 == project {
                    texts.push(canon(&rows[i].1));
                    i += 1;
                }
                let refs: Vec<&[u8]> = texts.iter().map(|t| t.as_bytes()).collect();
                let d = fnv_hex(&refs);
                let e = out.entry(project).or_default();
                if part == 1 {
                    e.work = d;
                } else {
                    e.files = d;
                }
            }
        }
        let mut rows: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for r in self.standard_rows(None).unwrap_or_default() {
            let text = serde_json::to_string(&r).unwrap_or_default();
            rows.entry(r.project().to_owned()).or_default().push(text);
        }
        for (project, texts) in rows {
            let refs: Vec<&[u8]> = texts.iter().map(|t| t.as_bytes()).collect();
            out.entry(project).or_default().standards = fnv_hex(&refs);
        }
        out
    }

    /// A digest over the whole manifest; rides the roster like boards'.
    pub fn project_files_digest(&self) -> String {
        let mut acc: u64 = 0xcbf29ce484222325;
        let conn = self.conn.lock().unwrap();
        let Ok(mut stmt) = conn.prepare("SELECT entry FROM project_files ORDER BY project, path")
        else {
            return String::new();
        };
        let rows: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map(|it| it.filter_map(|r| r.ok()).collect())
            .unwrap_or_default();
        for text in rows {
            for byte in text.as_bytes() {
                acc ^= *byte as u64;
                acc = acc.wrapping_mul(0x100000001b3);
            }
        }
        format!("{acc:016x}")
    }

    /// What this node last saw (or wrote) in a project folder: path →
    /// (sha, size, mtime).
    pub fn disk_state(
        &self,
        project: &str,
    ) -> Result<std::collections::HashMap<String, (String, u64, f64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT path, sha, size, mtime FROM project_disk WHERE project = ?1")?;
        let rows = stmt
            .query_map(params![project], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)? as u64,
                        r.get::<_, f64>(3)?,
                    ),
                ))
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    }

    /// Deletes from the mesh a linked folder holds for the operator to
    /// confirm (PROPOSALS-2026-12-C): path → (sha, when).
    pub fn link_pending(&self, link: &str) -> Result<Vec<(String, String, f64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT path, sha, at FROM link_pending WHERE link = ?1 ORDER BY path")?;
        let rows = stmt
            .query_map(params![link], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn set_link_pending(&self, link: &str, path: &str, sha: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        match sha {
            Some(sha) => conn.execute(
                "INSERT INTO link_pending(link, path, sha, at) VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(link, path) DO UPDATE SET sha = ?3",
                params![link, path, sha, now_epoch()],
            )?,
            None => conn.execute(
                "DELETE FROM link_pending WHERE link = ?1 AND path = ?2",
                params![link, path],
            )?,
        };
        Ok(())
    }

    pub fn set_disk_state(
        &self,
        project: &str,
        path: &str,
        st: Option<(&str, u64, f64)>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        match st {
            Some((sha, size, mtime)) => conn.execute(
                "INSERT INTO project_disk(project, path, sha, size, mtime) VALUES(?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(project, path) DO UPDATE SET sha = ?3, size = ?4, mtime = ?5",
                params![project, path, sha, size as i64, mtime],
            )?,
            None => conn.execute(
                "DELETE FROM project_disk WHERE project = ?1 AND path = ?2",
                params![project, path],
            )?,
        };
        Ok(())
    }

    // ---------------------------------------- machine notices (w-b577)

    /// Keep a machine notice, and drop the ones that ended long ago.
    pub fn add_machine_note(&self, n: &crate::machine_notes::MachineNote) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let old = n.at - crate::machine_notes::KEEP_SECS;
        conn.execute(
            "DELETE FROM machine_note_told WHERE note IN (SELECT id FROM machine_notes WHERE ends < ?1)",
            params![old],
        )?;
        conn.execute("DELETE FROM machine_notes WHERE ends < ?1", params![old])?;
        conn.execute(
            "INSERT INTO machine_notes(id, note, at, ends) VALUES(?1, ?2, ?3, ?4)",
            params![n.id, serde_json::to_string(n)?, n.at, n.expires],
        )?;
        Ok(())
    }

    /// End a notice now; false when it isn't in effect.
    pub fn retract_machine_note(&self, id: &str, now: f64) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE machine_notes SET ends = ?2 WHERE id = ?1 AND (ends IS NULL OR ends > ?2)",
            params![id, now],
        )?;
        Ok(n > 0)
    }

    /// The notices in effect, oldest first.
    pub fn machine_notes(&self, now: f64) -> Result<Vec<crate::machine_notes::MachineNote>> {
        self.machine_notes_for("", now)
    }

    /// The notices in effect that `agent` didn't get, oldest first.
    pub fn machine_notes_for(
        &self,
        agent: &str,
        now: f64,
    ) -> Result<Vec<crate::machine_notes::MachineNote>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT note FROM machine_notes n WHERE (ends IS NULL OR ends > ?2)
               AND NOT EXISTS (SELECT 1 FROM machine_note_told t WHERE t.note = n.id AND t.agent = ?1)
             ORDER BY at",
        )?;
        let rows = stmt.query_map(params![agent, now], |r| r.get::<_, String>(0))?;
        Ok(rows
            .flatten()
            .filter_map(|t| serde_json::from_str(&t).ok())
            .collect())
    }

    /// Note that `agent` gets a notice now: false when it had it, or when
    /// the notice isn't in effect any more.
    pub fn tell_machine_note(&self, id: &str, agent: &str, now: f64) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "INSERT OR IGNORE INTO machine_note_told(note, agent, at)
             SELECT id, ?2, ?3 FROM machine_notes WHERE id = ?1 AND (ends IS NULL OR ends > ?3)",
            params![id, agent, now],
        )?;
        Ok(n > 0)
    }

    /// What each agent was last told about its person's role, by agent and
    /// project (standing.rs).
    pub fn role_told(&self) -> Result<std::collections::HashMap<(String, String), String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT agent, project, text FROM role_told")?;
        let rows = stmt.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn set_role_told(&self, agent: &str, project: &str, text: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO role_told(agent, project, text) VALUES(?1, ?2, ?3)",
            params![agent, project, text],
        )?;
        Ok(())
    }

    pub fn forget_role_told(&self, agent: &str, project: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM role_told WHERE agent=?1 AND project=?2",
            params![agent, project],
        )?;
        Ok(())
    }

    pub fn untell_machine_note(&self, id: &str, agent: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM machine_note_told WHERE note = ?1 AND agent = ?2",
            params![id, agent],
        )?;
        Ok(())
    }

    /// The agents that got a notice, first one first.
    pub fn machine_note_told(&self, id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT agent FROM machine_note_told WHERE note = ?1 ORDER BY at, agent")?;
        let rows = stmt.query_map(params![id], |r| r.get(0))?;
        Ok(rows.flatten().collect())
    }

    #[cfg(test)]
    pub fn rename_agent_for_test(&self, old: &str, new: &str) {
        let conn = self.conn.lock().unwrap();
        Self::rewrite_agent_key(&conn, old, new, None, 1.0).unwrap();
    }

    /// The newest undelivered ambient message to `recipient` on `thread`
    /// whose body starts with `prefix`, to grow in place (§5's digest).
    pub fn pending_ambient(
        &self,
        recipient: &str,
        thread: &str,
        prefix: &str,
    ) -> Result<Option<(i64, String)>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT id, body FROM messages WHERE recipient = ?1 AND thread = ?2 AND urgency = 'ambient'
                   AND delivered_at IS NULL AND substr(body, 1, length(?3)) = ?3
                 ORDER BY id DESC LIMIT 1",
                params![recipient, thread, prefix],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn set_message_body(&self, id: i64, body: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE messages SET body = ?2 WHERE id = ?1",
            params![id, body],
        )?;
        Ok(())
    }

    // ----------------------------------------------------- plugin registry

    pub fn marketplaces(&self, with_deleted: bool) -> Result<Vec<crate::plugins::Marketplace>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT name, source, added_at, updated_at, deleted, library FROM marketplaces ORDER BY name",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(2)?,
                    r.get::<_, f64>(3)?,
                    r.get::<_, i64>(4)? != 0,
                    r.get::<_, Option<String>>(5)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(name, source, added_at, updated_at, deleted, library)| {
                let source = match serde_json::from_str(&source) {
                    Ok(s) => s,
                    Err(e) => {
                        tracing::warn!(marketplace = %name, error = %e, "marketplace row with an unreadable source skipped");
                        return None;
                    }
                };
                (with_deleted || !deleted).then_some(crate::plugins::Marketplace {
                    name,
                    source,
                    added_at,
                    updated_at,
                    deleted,
                    library,
                })
            })
            .collect())
    }

    pub fn upsert_marketplace(&self, m: &crate::plugins::Marketplace) -> Result<bool> {
        self.hlc_observe(m.updated_at);
        let conn = self.conn.lock().unwrap();
        let cur: Option<f64> = conn
            .query_row(
                "SELECT updated_at FROM marketplaces WHERE name=?1",
                params![m.name],
                |r| r.get(0),
            )
            .ok();
        if cur.is_some_and(|t| t >= m.updated_at) {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO marketplaces(name, source, added_at, updated_at, deleted, library) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(name) DO UPDATE SET source=?2, updated_at=?4, deleted=?5, library=?6",
            params![m.name, serde_json::to_string(&m.source)?, m.added_at, m.updated_at, m.deleted as i64, m.library],
        )?;
        Ok(true)
    }

    pub fn plugin_library(&self, with_deleted: bool) -> Result<Vec<crate::plugins::LibraryEntry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT marketplace, plugin, added_at, updated_at, deleted FROM plugin_library ORDER BY marketplace, plugin",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(crate::plugins::LibraryEntry {
                    marketplace: r.get(0)?,
                    plugin: r.get(1)?,
                    added_at: r.get(2)?,
                    updated_at: r.get(3)?,
                    deleted: r.get::<_, i64>(4)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter(|r| with_deleted || !r.deleted)
            .collect())
    }

    pub fn upsert_library_entry(&self, l: &crate::plugins::LibraryEntry) -> Result<bool> {
        self.hlc_observe(l.updated_at);
        let conn = self.conn.lock().unwrap();
        let cur: Option<f64> = conn
            .query_row(
                "SELECT updated_at FROM plugin_library WHERE marketplace=?1 AND plugin=?2",
                params![l.marketplace, l.plugin],
                |x| x.get(0),
            )
            .ok();
        if cur.is_some_and(|t| t >= l.updated_at) {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO plugin_library(marketplace, plugin, added_at, updated_at, deleted) VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(marketplace, plugin) DO UPDATE SET added_at=?3, updated_at=?4, deleted=?5",
            params![l.marketplace, l.plugin, l.added_at, l.updated_at, l.deleted as i64],
        )?;
        Ok(true)
    }

    pub fn plugin_rules(&self, with_deleted: bool) -> Result<Vec<crate::plugins::Rule>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, marketplace, plugin, scope_kind, scope, enabled, pin, updated_at, deleted FROM plugin_rules ORDER BY updated_at DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(crate::plugins::Rule {
                    id: r.get(0)?,
                    marketplace: r.get(1)?,
                    plugin: r.get(2)?,
                    scope_kind: r.get(3)?,
                    scope: r.get(4)?,
                    enabled: r.get::<_, i64>(5)? != 0,
                    pin: r.get(6)?,
                    updated_at: r.get(7)?,
                    deleted: r.get::<_, i64>(8)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter(|r| with_deleted || !r.deleted)
            .collect())
    }

    pub fn upsert_plugin_rule(&self, r: &crate::plugins::Rule) -> Result<bool> {
        self.hlc_observe(r.updated_at);
        let conn = self.conn.lock().unwrap();
        let cur: Option<f64> = conn
            .query_row(
                "SELECT updated_at FROM plugin_rules WHERE id=?1",
                params![r.id],
                |x| x.get(0),
            )
            .ok();
        if cur.is_some_and(|t| t >= r.updated_at) {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO plugin_rules(id, marketplace, plugin, scope_kind, scope, enabled, pin, updated_at, deleted)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET marketplace=?2, plugin=?3, scope_kind=?4, scope=?5, enabled=?6, pin=?7, updated_at=?8, deleted=?9",
            params![r.id, r.marketplace, r.plugin, r.scope_kind, r.scope, r.enabled as i64, r.pin, r.updated_at, r.deleted as i64],
        )?;
        Ok(true)
    }

    /// Digest over both registry tables (tombstones included); rides the
    /// roster so peers know when to pull.
    pub fn plugin_registry_digest(&self) -> String {
        let conn = self.conn.lock().unwrap();
        let mut acc: u64 = 0xcbf29ce484222325;
        let mut feed = |s: &str| {
            for b in s.as_bytes() {
                acc ^= *b as u64;
                acc = acc.wrapping_mul(0x100000001b3);
            }
        };
        if let Ok(mut st) = conn.prepare("SELECT name, updated_at FROM marketplaces ORDER BY name")
        {
            if let Ok(rows) =
                st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))
            {
                for (n, t) in rows.flatten() {
                    feed(&format!("m{n}{t:.3}"));
                }
            }
        }
        if let Ok(mut st) = conn.prepare("SELECT id, updated_at FROM plugin_rules ORDER BY id") {
            if let Ok(rows) =
                st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))
            {
                for (n, t) in rows.flatten() {
                    feed(&format!("r{n}{t:.3}"));
                }
            }
        }
        if let Ok(mut st) = conn.prepare(
            "SELECT marketplace || '/' || plugin, updated_at FROM plugin_library ORDER BY marketplace, plugin",
        ) {
            if let Ok(rows) =
                st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))
            {
                for (n, t) in rows.flatten() {
                    feed(&format!("l{n}{t:.3}"));
                }
            }
        }
        format!("{acc:016x}")
    }

    // ------------------------------------------------------ bookmarks/lineage

    pub fn add_bookmark(
        &self,
        agent: &str,
        session_id: &str,
        message_uuid: Option<&str>,
        label: Option<&str>,
        reason: &str,
    ) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO bookmarks(agent, session_id, message_uuid, label, reason, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![agent, session_id, message_uuid, label, reason, now_epoch()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn bookmarks(&self, agent: &str) -> Result<Vec<Bookmark>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, session_id, message_uuid, label, reason, created_at
             FROM bookmarks WHERE agent=?1 ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map(params![agent], |r| {
                Ok(Bookmark {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    message_uuid: r.get(2)?,
                    label: r.get(3)?,
                    reason: r.get(4)?,
                    created_at: r.get(5)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every bookmark on the node, with its agent — for the sessions list.
    pub fn bookmarks_all(&self) -> Result<Vec<(String, Bookmark)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT agent, id, session_id, message_uuid, label, reason, created_at
             FROM bookmarks ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Bookmark {
                        id: r.get(1)?,
                        session_id: r.get(2)?,
                        message_uuid: r.get(3)?,
                        label: r.get(4)?,
                        reason: r.get(5)?,
                        created_at: r.get(6)?,
                    },
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The parent a session was branched from, if the node recorded it.
    pub fn lineage_parent(&self, child: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT parent_session FROM lineage WHERE child_session=?1",
                params![child],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn bookmark(&self, agent: &str, id: i64) -> Result<Option<Bookmark>> {
        Ok(self.bookmarks(agent)?.into_iter().find(|b| b.id == id))
    }

    pub fn delete_bookmark(&self, agent: &str, id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM bookmarks WHERE agent=?1 AND id=?2",
            params![agent, id],
        )?;
        Ok(())
    }

    pub fn record_lineage(
        &self,
        agent: &str,
        child: &str,
        parent: &str,
        fork_message: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO lineage(child_session, parent_session, fork_message, agent, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            params![child, parent, fork_message, agent, now_epoch()],
        )?;
        Ok(())
    }

    /// Parent chain of a session, nearest first.
    pub fn lineage_of(&self, session: &str) -> Result<Vec<(String, Option<String>)>> {
        let conn = self.conn.lock().unwrap();
        let mut out = Vec::new();
        let mut cur = session.to_owned();
        for _ in 0..64 {
            let row: Option<(String, Option<String>)> = conn
                .query_row(
                    "SELECT parent_session, fork_message FROM lineage WHERE child_session=?1",
                    params![cur],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((parent, at)) = row else { break };
            out.push((parent.clone(), at));
            cur = parent;
        }
        Ok(out)
    }

    /// Finish a move: `old` stops being an agent, and its address leads to
    /// `to_full` (`name@repo@node`) from now on. When the agent is on this
    /// node, everything the store holds under the old name goes to the new
    /// one; when it's on another, waiting messages, channel seats, and links
    /// do. Returns how many messages were waiting.
    pub fn finish_move(&self, old: &str, to_full: &str, self_node: Option<&str>) -> Result<usize> {
        let t = self.hlc_now();
        let conn = self.conn.lock().unwrap();
        let tx = conn.unchecked_transaction()?;
        let (sid, repo): (Option<String>, String) = tx
            .query_row(
                "SELECT session_id, repo FROM agents WHERE name=?1",
                params![old],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("no agent named @{old} on record"))?;
        let key = self_node.map_or(to_full, |n| crate::addr::strip_node(to_full, n));
        if key == old {
            anyhow::bail!("@{old} can't move to its own address");
        }
        let here = tx
            .query_row("SELECT 1 FROM agents WHERE name=?1", params![key], |_| {
                Ok(())
            })
            .optional()?
            .is_some();
        let n = tx.query_row(
            "SELECT COUNT(*) FROM messages WHERE recipient=?1 AND delivered_at IS NULL",
            params![old],
            |r| r.get::<_, i64>(0),
        )? as usize;
        tx.execute("DELETE FROM agents WHERE name=?1", params![old])?;
        // Its person lets it answer where it is, not wherever it goes.
        tx.execute("DELETE FROM answer_permits WHERE agent=?1", params![old])?;
        if here {
            // An earlier version copied the bookmarks as it moved.
            tx.execute(
                "DELETE FROM bookmarks WHERE agent=?1 AND EXISTS(
                   SELECT 1 FROM bookmarks b WHERE b.agent=?2
                     AND b.session_id=bookmarks.session_id
                     AND b.message_uuid IS bookmarks.message_uuid
                     AND b.reason=bookmarks.reason)",
                params![old, key],
            )?;
            // Messages an earlier version addressed to the full name on
            // this node, where nothing delivers them.
            if key != to_full {
                tx.execute(
                    "UPDATE messages SET recipient=?2 WHERE recipient=?1 AND delivered_at IS NULL",
                    params![to_full, key],
                )?;
            }
            Self::rewrite_agent_key(&tx, old, key, self_node, t)?;
        } else {
            tx.execute(
                "UPDATE messages SET recipient=?2, to_display=?3 WHERE recipient=?1 AND delivered_at IS NULL",
                params![old, to_full, format!("@{to_full}")],
            )?;
            tx.execute(
                "UPDATE OR IGNORE channel_members SET member=?2 WHERE member=?1",
                params![old, to_full],
            )?;
            tx.execute("DELETE FROM channel_members WHERE member=?1", params![old])?;
            for col in ["src", "dst"] {
                for was in [
                    format!("agent:{old}"),
                    format!("agent:{old}@{}", self_node.unwrap_or_default()),
                ] {
                    tx.execute(
                        &format!("UPDATE links SET {col}=?2 WHERE {col}=?1"),
                        params![was, format!("agent:{to_full}")],
                    )?;
                }
            }
            tx.execute(
                "DELETE FROM served_roots WHERE scope=?1",
                params![format!("agent:{old}")],
            )?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO moves(name, to_addr, session_id, repo, at) VALUES(?1,?2,?3,?4,?5)",
            params![old, if here { key } else { to_full }, sid, repo, now_epoch()],
        )?;
        tx.commit()?;
        Ok(n)
    }

    /// Where the agent that left this address went, one step.
    pub fn moved_to(&self, name: &str) -> Option<String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT to_addr FROM moves WHERE name=?1",
            params![name],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    /// Transcripts left behind in `repo` by moves: session id → new address.
    pub fn moved_sessions(&self, repo: &Path) -> Result<std::collections::HashMap<String, String>> {
        let conn = self.conn.lock().unwrap();
        let mut q = conn.prepare(
            "SELECT session_id, to_addr FROM moves WHERE repo=?1 AND session_id IS NOT NULL",
        )?;
        let rows = q
            .query_map([repo.to_string_lossy()], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Agents that a version before `moves` marked as moved and kept.
    pub fn unfinished_moves(&self) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut q = conn.prepare("SELECT name, moved_to FROM agents WHERE moved_to IS NOT NULL")?;
        let rows = q
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Give `new` what the operator set on `old`: its model and effort, and what it may
    /// ask of other agents.
    pub fn carry_setup(&self, old: &str, new: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE agents SET (model, effort, consults, side_tools) =
               (SELECT o.model, o.effort, o.consults, o.side_tools FROM agents o WHERE o.name=?1)
             WHERE name=?2",
            params![old, new],
        )?;
        Ok(())
    }

    /// How many earlier points an agent has, and messages wait for it.
    pub fn agent_leftovers(&self, name: &str) -> Result<(usize, usize)> {
        let conn = self.conn.lock().unwrap();
        let count = |sql: &str| conn.query_row(sql, params![name], |r| r.get::<_, i64>(0));
        Ok((
            count("SELECT COUNT(*) FROM bookmarks WHERE agent=?1")? as usize,
            count("SELECT COUNT(*) FROM messages WHERE recipient=?1 AND delivered_at IS NULL")?
                as usize,
        ))
    }

    /// Forget an agent: its row and what only it uses. What it did stays:
    /// events, messages sent and received, notices.
    pub fn forget_agent(&self, name: &str, self_node: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let tx = conn.unchecked_transaction()?;
        let gone: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT repo, session_id FROM agents WHERE name=?1",
                params![name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((repo, sid)) = gone else {
            anyhow::bail!("no agent named @{name} on record");
        };
        // Its transcript stays on disk; nothing asks about it as if it
        // were new.
        if let Some(sid) = sid {
            tx.execute(
                "INSERT OR IGNORE INTO seen_sessions(repo, session_id) VALUES(?1, ?2)",
                params![repo, sid],
            )?;
        }
        for sql in [
            "DELETE FROM agents WHERE name=?1",
            "DELETE FROM bookmarks WHERE agent=?1",
            "DELETE FROM queued_inputs WHERE agent=?1",
            "DELETE FROM machine_note_told WHERE agent=?1",
            "DELETE FROM role_told WHERE agent=?1",
            "DELETE FROM answer_permits WHERE agent=?1",
            "DELETE FROM asked WHERE agent=?1",
            "DELETE FROM channel_members WHERE member=?1",
            "DELETE FROM messages WHERE recipient=?1 AND delivered_at IS NULL",
            "DELETE FROM adoptions WHERE of_agent=?1 AND resolved IS NULL",
            "DELETE FROM moves WHERE to_addr=?1",
            "DELETE FROM served_roots WHERE scope='agent:' || ?1",
            "DELETE FROM links WHERE src='agent:' || ?1 OR dst='agent:' || ?1",
        ] {
            tx.execute(sql, params![name])?;
        }
        if let Some(node) = self_node {
            tx.execute(
                "DELETE FROM links WHERE src='agent:' || ?1 OR dst='agent:' || ?1",
                params![format!("{name}@{node}")],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_agent_title(&self, name: &str, title: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE agents SET title=?2 WHERE name=?1",
            params![name, title.filter(|t| !t.trim().is_empty())],
        )?;
        if n == 0 {
            anyhow::bail!("no agent named @{name} on record");
        }
        Ok(())
    }

    /// Update the stored charter. Takes effect at the next spawn/revive —
    /// a charter rides `appendSystemPrompt` and cannot change mid-session.
    pub fn set_agent_charter(&self, name: &str, charter: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE agents SET charter=?2 WHERE name=?1",
            params![name, charter.filter(|c| !c.trim().is_empty())],
        )?;
        if n == 0 {
            anyhow::bail!("no agent named @{name} on record");
        }
        Ok(())
    }

    // ------------------------------------------------------------------ repos

    /// Remember a repo (idempotent). Preserves an existing skip default
    /// unless `skip` is given.
    pub fn add_repo(&self, path: &Path, skip: Option<bool>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO repos(path, skip_permissions, added_at, last_used_at)
             VALUES(?1, ?2, ?3, ?3)
             ON CONFLICT(path) DO UPDATE SET
               skip_permissions = COALESCE(?4, repos.skip_permissions),
               last_used_at = ?3",
            params![
                path.to_string_lossy(),
                skip.unwrap_or(false) as i64,
                now_epoch(),
                skip.map(|b| b as i64),
            ],
        )?;
        // A repo has its handle from the moment it is registered — the
        // list and the address book show it at once, not after the first
        // spawn happens to ask.
        Self::assign_repo_handles(&conn)?;
        Ok(())
    }

    /// The handle for a repo path, registering the repo if needed. This is
    /// the one way a spawn learns its address segment / channel.
    pub fn ensure_handle(&self, path: &Path) -> Result<String> {
        self.add_repo(path, None)?;
        let conn = self.conn.lock().unwrap();
        Self::assign_repo_handles(&conn)?;
        let h: Option<String> = conn.query_row(
            "SELECT handle FROM repos WHERE path=?1",
            params![path.to_string_lossy()],
            |r| r.get(0),
        )?;
        h.ok_or_else(|| anyhow::anyhow!("no handle for {}", path.display()))
    }

    /// Rename a repo's handle. Refused while any agent in the repo is
    /// running (their addresses would change under them); otherwise every
    /// stored address that carries the old handle is rewritten.
    /// Rename an agent: `old` (local key) becomes `new_bare@<same repo>`
    /// everywhere the node keeps the name — the agents row, bookmarks,
    /// lineage, events, notices, inputs, replicas, adoptions, channel
    /// membership, the bus record, links, and board panes (which carry
    /// the node-qualified form). The caller has stopped the process.
    /// Returns the new key. Boards it touched are bumped so peers merge them.
    pub fn rename_agent(
        &self,
        old: &str,
        new_bare: &str,
        self_node: Option<&str>,
    ) -> Result<String> {
        let channel = crate::addr::repo_of(old)
            .ok_or_else(|| anyhow::anyhow!("{old} is not a local key"))?
            .to_owned();
        let new = format!("{new_bare}@{channel}");
        if new == old {
            return Ok(new);
        }
        let t = self.hlc_now();
        let conn = self.conn.lock().unwrap();
        let taken: Option<String> = conn
            .query_row("SELECT name FROM agents WHERE name=?1", params![new], |r| {
                r.get(0)
            })
            .optional()?;
        if taken.is_some() {
            return Err(anyhow::anyhow!("an agent named @{new} already exists"));
        }
        let n = conn.execute("UPDATE agents SET name=?2 WHERE name=?1", params![old, new])?;
        if n == 0 {
            return Err(anyhow::anyhow!("no agent named @{old} on record"));
        }
        conn.execute("DELETE FROM moves WHERE name=?1", params![new])?;
        Self::rewrite_agent_key(&conn, old, &new, self_node, t)?;
        Ok(new)
    }

    /// Every row that names an agent by its key, moved from `old` to `new`:
    /// bookmarks, events, lineage, notices, inputs, replicas, adoptions,
    /// channel membership, messages, links and board panes. Shared by an
    /// agent's rename, a merge (`merge_agent`) and a repo handle's (which had drifted to agents,
    /// membership and messages only, stranding the rest; the 2026-10
    /// quality pass).
    fn rewrite_agent_key(
        conn: &Connection,
        old: &str,
        new: &str,
        self_node: Option<&str>,
        t: f64,
    ) -> Result<()> {
        let new_bare = crate::addr::bare(new).to_owned();
        for (table, col) in [
            ("bookmarks", "agent"),
            ("events", "agent"),
            ("lineage", "agent"),
            ("notices", "agent"),
            ("inputs", "agent"),
            ("queued_inputs", "agent"),
            ("machine_note_told", "agent"),
            ("role_told", "agent"),
            ("replicas", "agent"),
            ("adoptions", "of_agent"),
            ("adoptions", "resolved_as"),
            ("channel_members", "member"),
            ("messages", "sender"),
            ("messages", "recipient"),
        ] {
            // OR IGNORE + the delete: a key `new` already holds (a merge)
            // stays once; a rename meets none.
            conn.execute(
                &format!("UPDATE OR IGNORE {table} SET {col}=?2 WHERE {col}=?1"),
                params![old, new],
            )?;
            conn.execute(&format!("DELETE FROM {table} WHERE {col}=?1"), params![old])?;
        }
        // Its person let the old name answer (asking.rs), so a new agent of
        // that name mustn't, and the new name is asked about again.
        conn.execute("DELETE FROM answer_permits WHERE agent=?1", params![old])?;
        conn.execute(
            "UPDATE asked SET agent=?2 WHERE agent=?1",
            params![old, new],
        )?;
        conn.execute(
            "UPDATE messages SET to_display=?2 WHERE to_display=?1",
            params![
                format!("@{}", crate::addr::bare(old)),
                format!("@{new_bare}")
            ],
        )?;
        // Links name endpoints as `agent:<key>` or `agent:<key>@<node>`.
        for col in ["src", "dst"] {
            conn.execute(
                &format!("UPDATE links SET {col}=?2 WHERE {col}=?1"),
                params![format!("agent:{old}"), format!("agent:{new}")],
            )?;
            if let Some(node) = self_node {
                conn.execute(
                    &format!("UPDATE links SET {col}=?2 WHERE {col}=?1"),
                    params![format!("agent:{old}@{node}"), format!("agent:{new}@{node}")],
                )?;
            }
        }
        // Folders served for the agent, and addresses that lead to it.
        let (was, is) = (format!("agent:{old}"), format!("agent:{new}"));
        conn.execute(
            "UPDATE OR IGNORE served_roots SET scope=?2 WHERE scope=?1",
            params![was, is],
        )?;
        conn.execute("DELETE FROM served_roots WHERE scope=?1", params![was])?;
        conn.execute(
            "UPDATE moves SET to_addr=?2 WHERE to_addr=?1",
            params![old, new],
        )?;
        if let Some(node) = self_node {
            conn.execute(
                "UPDATE moves SET to_addr=?2 WHERE to_addr=?1",
                params![format!("{old}@{node}"), format!("{new}@{node}")],
            )?;
        }
        // Desks (Proposal J §4.4): panes `key@node` (and the bare key on a
        // node with no mesh); the bench (`[{agent, …}]`) is walked as a
        // split's children; the tab order is a list of addresses.
        fn renamed(a: &str, old: &str, new: &str, node: Option<&str>) -> Option<String> {
            if a == old {
                Some(new.to_owned())
            } else if let Some(nd) = node {
                (a == format!("{old}@{nd}")).then(|| format!("{new}@{nd}"))
            } else if a.matches('@').count() == 2
                && a.strip_suffix(&a[a.rfind('@').unwrap_or(a.len())..]) == Some(old)
            {
                // no mesh: whatever node suffix the console used
                Some(format!("{new}{}", &a[a.rfind('@').unwrap()..]))
            } else {
                None
            }
        }
        fn walk(
            n: &mut serde_json::Value,
            old: &str,
            new: &str,
            node: Option<&str>,
            hit: &mut bool,
        ) {
            if let Some(arr) = n.get_mut("children").and_then(|c| c.as_array_mut()) {
                for c in arr {
                    walk(c, old, new, node, hit);
                }
            }
            if let Some(r) = n
                .get("agent")
                .and_then(|a| a.as_str())
                .and_then(|a| renamed(a, old, new, node))
            {
                n["agent"] = serde_json::Value::String(r);
                *hit = true;
            }
        }
        let desks: Vec<(String, String, String)> = {
            let mut stmt = conn.prepare("SELECT project, person, desk FROM desks")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        for (project, person, text) in desks {
            let Ok(mut d) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            let mut touched: Vec<&str> = Vec::new();
            if let Some(l) = d.get_mut("layout") {
                let mut hit = false;
                walk(l, old, new, self_node, &mut hit);
                if hit {
                    touched.push("layout");
                }
            }
            if let Some(b) = d.get("bench").cloned() {
                let mut hit = false;
                let mut w = serde_json::json!({ "children": b });
                walk(&mut w, old, new, self_node, &mut hit);
                if hit {
                    d["bench"] = w["children"].take();
                    touched.push("bench");
                }
            }
            // After a merge a name the list already holds stays once.
            if let Some(list) = d
                .get("tab_order")
                .and_then(|t| serde_json::from_value::<Vec<String>>(t.clone()).ok())
            {
                let mut hit = false;
                let mut out: Vec<String> = Vec::new();
                for a in list {
                    let r = match renamed(&a, old, new, self_node) {
                        Some(r) => {
                            hit = true;
                            r
                        }
                        None => a,
                    };
                    if !out.contains(&r) {
                        out.push(r);
                    }
                }
                if hit {
                    d["tab_order"] = serde_json::json!(out);
                    touched.push("tab_order");
                }
            }
            if touched.is_empty() {
                continue;
            }
            // The fields it rewrote get a fresh stamp, or a node merging
            // field by field would keep its old names.
            if !d.get("stamps").is_some_and(|s| s.is_object()) {
                d["stamps"] = serde_json::json!({});
            }
            for f in touched {
                d["stamps"][f] = serde_json::json!(t);
            }
            conn.execute(
                "UPDATE desks SET desk = ?3, updated_at = ?4 WHERE project = ?1 AND person = ?2",
                params![project, person, d.to_string(), t],
            )?;
        }
        // Each project's `agents`: the old entry goes, the new one comes
        // (after a merge, the one already there stays).
        let rows: Vec<(String, String, Option<String>)> = {
            let mut stmt = conn.prepare(
                "SELECT id, agents, stamps FROM boards WHERE deleted = 0 AND agents IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        for (id, agents, stamps) in rows {
            let Ok(mut list) = serde_json::from_str::<Vec<serde_json::Value>>(&agents) else {
                continue;
            };
            let mut adds: Vec<serde_json::Value> = Vec::new();
            for e in list.iter_mut() {
                if e.get("removed").and_then(|r| r.as_bool()) == Some(true) {
                    continue;
                }
                let Some(r) = e
                    .get("agent")
                    .and_then(|a| a.as_str())
                    .and_then(|a| renamed(a, old, new, self_node))
                else {
                    continue;
                };
                let mut n = e.clone();
                n["id"] = serde_json::json!(r);
                n["agent"] = serde_json::json!(r);
                n["edited"] = serde_json::json!(t);
                e["removed"] = serde_json::json!(true);
                e["edited"] = serde_json::json!(t);
                adds.push(n);
            }
            if adds.is_empty() {
                continue;
            }
            for n in adds {
                match list.iter_mut().find(|x| x.get("id") == n.get("id")) {
                    Some(x) => {
                        if let Some(o) = x.as_object_mut() {
                            o.remove("removed");
                        }
                        x["edited"] = serde_json::json!(t);
                    }
                    None => list.push(n),
                }
            }
            let mut st: serde_json::Value = stamps
                .and_then(|x| serde_json::from_str(&x).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            st["agents"] = serde_json::json!(t);
            conn.execute(
                "UPDATE boards SET agents = ?2, stamps = ?3, updated_at = ?4 WHERE id = ?1",
                params![id, serde_json::json!(list).to_string(), st.to_string(), t],
            )?;
        }
        Ok(())
    }

    pub fn rename_handle(
        &self,
        path: &Path,
        new: &str,
        live_names: &[String],
        self_node: Option<&str>,
    ) -> Result<()> {
        let new = new.trim();
        if new.is_empty()
            || !new
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        {
            anyhow::bail!("handle must be [A-Za-z0-9._-]+");
        }
        let t = self.hlc_now();
        let conn = self.conn.lock().unwrap();
        let old: String = conn
            .query_row(
                "SELECT handle FROM repos WHERE path=?1",
                params![path.to_string_lossy()],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .ok_or_else(|| anyhow::anyhow!("repo not registered: {}", path.display()))?;
        if old == new {
            return Ok(());
        }
        if conn
            .query_row("SELECT 1 FROM repos WHERE handle=?1", params![new], |_| {
                Ok(())
            })
            .optional()?
            .is_some()
        {
            anyhow::bail!("handle '{new}' is already used by another repo on this node");
        }
        if live_names.iter().any(|n| n.ends_with(&format!("@{old}"))) {
            anyhow::bail!("stop the sessions in #{old} before renaming it");
        }
        conn.execute(
            "UPDATE repos SET handle=?2 WHERE path=?1",
            params![path.to_string_lossy(), new],
        )?;
        let suffix_old = format!("@{old}");
        let suffix_new = format!("@{new}");
        // agents keyed bare@old → bare@new; channel column too
        let mut stmt = conn.prepare("SELECT name FROM agents WHERE channel=?1")?;
        let names: Vec<String> = stmt
            .query_map(params![old], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        for name in names {
            let newname = name.replacen(&suffix_old, &suffix_new, 1);
            conn.execute(
                "UPDATE agents SET name=?2, channel=?3 WHERE name=?1",
                params![name, newname, new],
            )?;
            Self::rewrite_agent_key(&conn, &name, &newname, self_node, t)?;
        }
        // Addresses agents left in this repo carry the handle too.
        conn.execute(
            "UPDATE OR REPLACE moves SET name = substr(name, 1, length(name) - length(?1)) || ?2
             WHERE substr(name, -length(?1)) = ?1",
            params![suffix_old, suffix_new],
        )?;
        // channel_members may reference the repo channel itself (#old)
        conn.execute(
            "UPDATE channel_members SET member=?2 WHERE member=?1",
            params![format!("#{old}"), format!("#{new}")],
        )?;
        Ok(())
    }

    pub fn set_repo_skip(&self, path: &Path, skip: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE repos SET skip_permissions=?2 WHERE path=?1",
            params![path.to_string_lossy(), skip as i64],
        )?;
        if n == 0 {
            anyhow::bail!("repo not registered: {}", path.display());
        }
        Ok(())
    }

    pub fn remove_repo(&self, path: &Path) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM repos WHERE path=?1", [path.to_string_lossy()])?;
        Ok(())
    }

    pub fn repos(&self) -> Result<Vec<RepoRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT path, skip_permissions, last_used_at, handle FROM repos ORDER BY last_used_at DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(RepoRow {
                    path: PathBuf::from(r.get::<_, String>(0)?),
                    skip_permissions: r.get::<_, i64>(1)? != 0,
                    last_used_at: r.get(2)?,
                    handle: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn repo(&self, path: &Path) -> Result<Option<RepoRow>> {
        Ok(self.repos()?.into_iter().find(|r| r.path == path))
    }

    /// Members of a repo auto-channel: the local agents homed in it.
    pub fn channel_members(&self, channel: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT name FROM agents WHERE channel=?1 ORDER BY name")?;
        let rows = stmt
            .query_map([channel], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // --------------------------------------------------------------- channels

    /// Custom channels (explicit membership; may span repos and nodes) —
    /// distinct from a repo's implicit auto-channel.
    pub fn create_channel(&self, name: &str, topic: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO channels(name, topic, created_at) VALUES(?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET topic=COALESCE(?2, channels.topic)",
            params![name, topic, now_epoch()],
        )?;
        Ok(())
    }

    pub fn delete_channel(&self, name: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM channels WHERE name=?1", [name])?;
        conn.execute("DELETE FROM channel_members WHERE channel=?1", [name])?;
        Ok(())
    }

    /// Add a member address to a custom channel. `member` is a bare local
    /// agent name, a qualified `name@node`, or `@operator`.
    pub fn add_channel_member(&self, channel: &str, member: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO channel_members(channel, member) VALUES(?1, ?2)",
            params![channel, member],
        )?;
        Ok(())
    }

    pub fn remove_channel_member(&self, channel: &str, member: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM channel_members WHERE channel=?1 AND member=?2",
            params![channel, member],
        )?;
        Ok(())
    }

    /// Explicit members of a custom channel (addresses, verbatim).
    pub fn custom_channel_members(&self, channel: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT member FROM channel_members WHERE channel=?1 ORDER BY member")?;
        let rows = stmt
            .query_map([channel], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// True if a custom channel row exists (vs an implicit repo channel).
    /// Rewrite legacy `bare@node` channel members (pre-scoped-names) to
    /// `bare@repo@node` once the node's roster tells us the repo — only
    /// when exactly one agent of that bare name lives there.
    pub fn heal_legacy_remote_members(&self, node: &str, keys: &[String]) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT DISTINCT member FROM channel_members WHERE member LIKE ?1")?;
        let members: Vec<String> = stmt
            .query_map(params![format!("%@{node}")], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        for m in members {
            let raw = m.trim_start_matches('@');
            // Legacy = exactly two segments, the second being the node.
            if raw.matches('@').count() != 1 {
                continue;
            }
            let bare = raw.split('@').next().unwrap_or("");
            let matches: Vec<&String> = keys
                .iter()
                .filter(|k| k.split('@').next() == Some(bare))
                .collect();
            if let [key] = matches.as_slice() {
                conn.execute(
                    "UPDATE channel_members SET member=?2 WHERE member=?1",
                    params![m, format!("{key}@{node}")],
                )?;
            }
        }
        Ok(())
    }

    /// The custom channels an address belongs to (member stored as
    /// `key`, `@key`, or `key@node`).
    pub fn channels_of(&self, member: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT channel FROM channel_members WHERE member=?1 OR member=?2 ORDER BY channel",
        )?;
        let rows = stmt
            .query_map(params![member, format!("@{member}")], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn channel_exists(&self, name: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row("SELECT 1 FROM channels WHERE name=?1", [name], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// (name, topic, member_count) for every custom channel.
    pub fn channels(&self) -> Result<Vec<(String, Option<String>, i64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT c.name, c.topic, COUNT(m.member)
             FROM channels c LEFT JOIN channel_members m ON m.channel = c.name
             GROUP BY c.name, c.topic ORDER BY c.name",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -------------------------------------------------------------- messages

    /// Insert one message bound for one resolved recipient. Fan-out (channel
    /// → members) happens above this layer, which sees only resolved rows.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_message(
        &self,
        sender: &str,
        recipient: &str,
        to_display: &str,
        urgency: &str,
        body: &str,
        thread: Option<&str>,
        record_ref: Option<&str>,
        post: Option<&str>,
    ) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO messages(uuid,thread,sender,recipient,to_display,urgency,body,record_ref,created_at,post)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                uuid::Uuid::new_v4().to_string(),
                thread,
                sender,
                recipient,
                to_display,
                urgency,
                body,
                record_ref,
                now_epoch(),
                post
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Insert a message that arrived over federation, keeping its origin
    /// uuid. Duplicate forwards (at-least-once) no-op on the unique index;
    /// returns whether a row was actually inserted.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_federated(
        &self,
        uuid: &str,
        sender: &str,
        recipient: &str,
        to_display: &str,
        urgency: &str,
        body: &str,
        thread: Option<&str>,
        record_ref: Option<&str>,
        created_at: Option<f64>,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "INSERT INTO messages(uuid,thread,sender,recipient,to_display,urgency,body,record_ref,created_at,post)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?1)
             ON CONFLICT(uuid) DO NOTHING",
            params![
                uuid,
                thread,
                sender,
                recipient,
                to_display,
                urgency,
                body,
                record_ref,
                created_at.unwrap_or_else(now_epoch)
            ],
        )?;
        Ok(n > 0)
    }

    /// Federation ack path: the home node stored it; the origin's row is
    /// done traveling.
    pub fn mark_delivered_by_uuid(&self, uuid: &str, via: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE messages SET delivered_at=?1, delivered_via=?2
             WHERE uuid=?3 AND delivered_at IS NULL",
            params![now_epoch(), via, uuid],
        )?;
        Ok(())
    }

    /// Undelivered messages for a recipient, in send order. Class never
    /// reorders.
    /// Distinct recipients with undelivered rows (for periodic re-ticks).
    pub fn pending_recipients(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT DISTINCT recipient FROM messages WHERE delivered_at IS NULL")?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<Vec<String>, _>>()?;
        Ok(rows)
    }

    pub fn pending_for(&self, recipient: &str) -> Result<Vec<StoredMessage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,uuid,thread,sender,recipient,to_display,urgency,body,record_ref,
                    created_at,delivered_at,delivered_via,ingested_at,post
             FROM messages WHERE recipient=?1 AND delivered_at IS NULL ORDER BY id",
        )?;
        let rows = stmt
            .query_map([recipient], row_to_message)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn pending_count(&self, recipient: &str) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE recipient=?1 AND delivered_at IS NULL",
            [recipient],
            |r| r.get(0),
        )?)
    }

    /// The operator's mail (PROPOSALS-2026-11-D §D-1): every message to
    /// `operator` on this node, read or not, newest first. Read is
    /// `delivered_at` set; nothing is removed.
    pub fn operator_mail(&self, limit: i64) -> Result<Vec<StoredMessage>> {
        self.mail_for(&["operator".to_owned()], limit)
    }

    /// A person's mail on this node (Part 2 §5.6): every message to any of
    /// `recipients` (`operator`, `person:<id>`), read or not, newest first.
    pub fn mail_for(&self, recipients: &[String], limit: i64) -> Result<Vec<StoredMessage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,uuid,thread,sender,recipient,to_display,urgency,body,record_ref,
                    created_at,delivered_at,delivered_via,ingested_at,post
             FROM messages WHERE recipient = ?1 AND urgency != 'ambient'
             ORDER BY id DESC LIMIT ?2",
        )?;
        let mut rows = Vec::new();
        for r in recipients {
            rows.extend(
                stmt.query_map(params![r, limit], row_to_message)?
                    .collect::<std::result::Result<Vec<_>, _>>()?,
            );
        }
        rows.sort_by_key(|m| std::cmp::Reverse(m.id));
        rows.truncate(limit.max(0) as usize);
        Ok(rows)
    }

    /// Mark operator mail read (by the operator) or unread again.
    pub fn set_mail_read(&self, ids: &[i64], read: bool) -> Result<usize> {
        self.set_mail_read_for(&["operator".to_owned()], ids, read)
    }

    /// Mark mail to any of `recipients` read or unread again: each
    /// person's read state is their own.
    pub fn set_mail_read_for(
        &self,
        recipients: &[String],
        ids: &[i64],
        read: bool,
    ) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let now = now_epoch();
        let mut n = 0;
        for id in ids {
            for r in recipients {
                n += if read {
                    conn.execute(
                        "UPDATE messages SET delivered_at=?1, delivered_via='operator-ui'
                         WHERE id=?2 AND recipient=?3 AND delivered_at IS NULL",
                        params![now, id, r],
                    )?
                } else {
                    conn.execute(
                        "UPDATE messages SET delivered_at=NULL, delivered_via=NULL
                         WHERE id=?1 AND recipient=?2",
                        params![id, r],
                    )?
                };
            }
        }
        Ok(n)
    }

    pub fn mark_delivered(&self, ids: &[i64], via: &str, ingest_uuid: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = now_epoch();
        for id in ids {
            conn.execute(
                "UPDATE messages SET delivered_at=?1, delivered_via=?2, ingest_uuid=?3 WHERE id=?4",
                params![now, via, ingest_uuid, id],
            )?;
        }
        Ok(())
    }

    /// The runtime acknowledged the user message that carried these rows:
    /// ingestion proven.
    pub fn mark_ingested(&self, ingest_uuid: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE messages SET ingested_at=?1 WHERE ingest_uuid=?2 AND ingested_at IS NULL",
            params![now_epoch(), ingest_uuid],
        )?;
        Ok(())
    }

    /// One channel's conversation: posts to `#name`, grouped by post id so a
    /// fan-out to N members is one entry, with per-post delivery aggregates.
    pub fn channel_log(&self, display: &str, limit: i64) -> Result<Vec<ChannelPost>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT COALESCE(post, uuid) AS pid,
                    MIN(id) AS first_id,
                    sender, urgency, body, thread, record_ref, MIN(created_at),
                    COUNT(*) AS recipients,
                    SUM(CASE WHEN delivered_at IS NOT NULL THEN 1 ELSE 0 END) AS delivered,
                    SUM(CASE WHEN ingested_at IS NOT NULL THEN 1 ELSE 0 END) AS ingested
             FROM messages WHERE to_display=?1
             GROUP BY pid ORDER BY first_id DESC LIMIT ?2",
        )?;
        let mut rows = stmt
            .query_map(params![display, limit], |r| {
                Ok(ChannelPost {
                    post: r.get(0)?,
                    sender: r.get(2)?,
                    urgency: r.get(3)?,
                    body: r.get(4)?,
                    thread: r.get(5)?,
                    record_ref: r.get(6)?,
                    created_at: r.get(7)?,
                    recipients: r.get(8)?,
                    delivered: r.get(9)?,
                    ingested: r.get(10)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.reverse();
        Ok(rows)
    }

    /// Each channel's last message time, keyed by its display (`#name`):
    /// how Flow tells a quiet channel from an active one in one read.
    pub fn channel_last_at(&self) -> Result<std::collections::HashMap<String, f64>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT to_display, MAX(created_at) FROM messages
             WHERE to_display LIKE '#%' GROUP BY to_display",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))?
            .collect::<std::result::Result<std::collections::HashMap<_, _>, _>>()?;
        Ok(rows)
    }

    /// Direct-message conversations: every counterpart pair that has
    /// exchanged direct (non-channel) traffic, with last-activity ordering.
    /// Returned as (a, b, last_at, message_count) with a<b lexically so a
    /// pair appears once.
    pub fn dm_pairs(&self) -> Result<Vec<(String, String, f64, i64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT CASE WHEN sender < recipient THEN sender ELSE recipient END AS a,
                    CASE WHEN sender < recipient THEN recipient ELSE sender END AS b,
                    MAX(created_at), COUNT(*)
             FROM messages WHERE to_display NOT LIKE '#%'
             GROUP BY a, b ORDER BY MAX(created_at) DESC",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// One direct conversation, both directions, chronological.
    pub fn dm_log(&self, a: &str, b: &str, limit: i64) -> Result<Vec<StoredMessage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,uuid,thread,sender,recipient,to_display,urgency,body,record_ref,
                    created_at,delivered_at,delivered_via,ingested_at,post
             FROM messages
             WHERE to_display NOT LIKE '#%'
               AND ((sender=?1 AND recipient=?2) OR (sender=?2 AND recipient=?1))
             ORDER BY id DESC LIMIT ?3",
        )?;
        let mut rows = stmt
            .query_map(params![a, b, limit], row_to_message)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.reverse();
        Ok(rows)
    }

    /// Filtered lookback — the trail's query surface. Every filter is
    /// optional; `q` is a body substring.
    #[allow(clippy::too_many_arguments)]
    pub fn log_filtered(
        &self,
        sender: Option<&str>,
        recipient: Option<&str>,
        thread: Option<&str>,
        record: Option<&str>,
        urgency: Option<&str>,
        pending_only: bool,
        q: Option<&str>,
        limit: i64,
    ) -> Result<Vec<StoredMessage>> {
        let mut sql = String::from(
            "SELECT id,uuid,thread,sender,recipient,to_display,urgency,body,record_ref,
                    created_at,delivered_at,delivered_via,ingested_at,post
             FROM messages WHERE 1=1",
        );
        let mut params_vec: Vec<String> = Vec::new();
        let mut push = |sql: &mut String, clause: &str, v: &str| {
            params_vec.push(v.to_owned());
            sql.push_str(&clause.replace('?', &format!("?{}", params_vec.len())));
        };
        if let Some(v) = sender {
            push(&mut sql, " AND sender=?", v);
        }
        if let Some(v) = recipient {
            push(&mut sql, " AND recipient=?", v);
        }
        if let Some(v) = thread {
            push(&mut sql, " AND thread=?", v);
        }
        if let Some(v) = record {
            push(&mut sql, " AND record_ref LIKE ?", &format!("%{v}%"));
        }
        if let Some(v) = urgency {
            push(&mut sql, " AND urgency=?", v);
        }
        if pending_only {
            sql.push_str(" AND delivered_at IS NULL");
        }
        if let Some(v) = q {
            push(&mut sql, " AND body LIKE ?", &format!("%{v}%"));
        }
        params_vec.push(limit.to_string());
        sql.push_str(&format!(" ORDER BY id DESC LIMIT ?{}", params_vec.len()));

        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt
            .query_map(
                rusqlite::params_from_iter(params_vec.iter()),
                row_to_message,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.reverse();
        Ok(rows)
    }

    /// Per-recipient delivery receipts for one logical post — the
    /// watch-it-land view. Proof of ingestion per recipient.
    pub fn post_receipts(&self, post: &str) -> Result<Vec<StoredMessage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,uuid,thread,sender,recipient,to_display,urgency,body,record_ref,
                    created_at,delivered_at,delivered_via,ingested_at,post
             FROM messages WHERE post=?1 OR uuid=?1 ORDER BY recipient",
        )?;
        let rows = stmt
            .query_map([post], row_to_message)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The lookback: chronology at a glance (`bus log`).
    pub fn log(&self, limit: i64) -> Result<Vec<StoredMessage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,uuid,thread,sender,recipient,to_display,urgency,body,record_ref,
                    created_at,delivered_at,delivered_via,ingested_at,post
             FROM messages ORDER BY id DESC LIMIT ?1",
        )?;
        let mut rows = stmt
            .query_map([limit], row_to_message)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.reverse();
        Ok(rows)
    }
}

fn row_to_message(r: &rusqlite::Row<'_>) -> std::result::Result<StoredMessage, rusqlite::Error> {
    Ok(StoredMessage {
        id: r.get(0)?,
        uuid: r.get(1)?,
        thread: r.get(2)?,
        sender: r.get(3)?,
        recipient: r.get(4)?,
        to_display: r.get(5)?,
        urgency: r.get(6)?,
        body: r.get(7)?,
        record_ref: r.get(8)?,
        created_at: r.get(9)?,
        delivered_at: r.get(10)?,
        delivered_via: r.get(11)?,
        ingested_at: r.get(12)?,
        post: r.get(13)?,
    })
}

#[cfg(test)]
mod hlc_tests {
    use super::*;

    #[test]
    fn issues_monotonic_and_past_observed() {
        let st = BusStore::open_in_memory().unwrap();
        let a = st.hlc_now();
        let b = st.hlc_now();
        assert!(b > a);
        let far = now_epoch() + 3600.0;
        st.hlc_observe(far);
        let c = st.hlc_now();
        assert!(c > far && c < far + 0.01);
        let d = st.hlc_now();
        assert!(d > c);
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    #[test]
    fn a_queue_keeps_order_moves_and_edits() {
        let st = BusStore::open_in_memory().unwrap();
        let a = st.queue_add("x@r", "first").unwrap();
        let b = st.queue_add("x@r", "second").unwrap();
        st.queue_add("y@r", "other").unwrap();
        let texts = |st: &BusStore| {
            st.queue("x@r")
                .unwrap()
                .into_iter()
                .map(|q| q.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(texts(&st), ["first", "second"]);
        assert!(st.queue_move("x@r", &b.id, -1).unwrap());
        assert_eq!(texts(&st), ["second", "first"]);
        assert!(!st.queue_move("x@r", &b.id, -1).unwrap());
        assert!(st.queue_edit("x@r", &a.id, "first, edited").unwrap());
        assert_eq!(
            st.queue_remove("x@r", &b.id).unwrap().unwrap().text,
            "second"
        );
        assert_eq!(texts(&st), ["first, edited"]);
        assert!(st.queue_remove("x@r", &b.id).unwrap().is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restored_store_never_hands_out_a_lost_notice_id_again() {
        let st = BusStore::open_in_memory().unwrap();
        let a = st.add_notice("x", "k", "a", None, None, None).unwrap();
        let b = st.add_notice("x", "k", "b", None, None, None).unwrap();
        assert!(b.id > a.id);
        // A copy a moment old: the newest notice is gone, and a console's
        // cursor stands at it.
        st.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM notices WHERE id=?1", params![b.id])
            .unwrap();
        // A restart takes longer than this; the clock has moved on.
        std::thread::sleep(std::time::Duration::from_millis(5));
        let c = st.add_notice("x", "k", "c", None, None, None).unwrap();
        assert!(c.id > b.id, "{} after {}", c.id, b.id);
        assert_eq!(st.notices_since(b.id, 10).unwrap().len(), 1);
    }

    #[test]
    fn send_pending_deliver_ingest_roundtrip() {
        let s = BusStore::open_in_memory().unwrap();
        s.insert_message("arch", "impl", "@impl", "normal", "hello", None, None, None)
            .unwrap();
        s.insert_message(
            "arch",
            "impl",
            "@impl",
            "gating",
            "now!",
            Some("t-1"),
            None,
            None,
        )
        .unwrap();
        let pending = s.pending_for("impl").unwrap();
        assert_eq!(pending.len(), 2);
        // Send order, never class order.
        assert_eq!(pending[0].urgency, "normal");
        let ids: Vec<i64> = pending.iter().map(|m| m.id).collect();
        s.mark_delivered(&ids, "wake", Some("wire-uuid-1")).unwrap();
        assert_eq!(s.pending_count("impl").unwrap(), 0);
        s.mark_ingested("wire-uuid-1").unwrap();
        let log = s.log(10).unwrap();
        assert!(log.iter().all(|m| m.ingested_at.is_some()));
    }

    #[test]
    fn channel_last_at_is_the_newest_post_per_channel() {
        let s = BusStore::open_in_memory().unwrap();
        s.insert_message("a", "b", "#hub", "normal", "one", None, None, None)
            .unwrap();
        s.insert_message("a", "c", "#hub", "normal", "two", None, None, None)
            .unwrap();
        s.insert_message("a", "b", "@b", "normal", "direct", None, None, None)
            .unwrap();
        let last = s.channel_last_at().unwrap();
        assert_eq!(last.len(), 1, "direct messages are not channels");
        let newest = s
            .channel_log("#hub", 10)
            .unwrap()
            .last()
            .unwrap()
            .created_at;
        assert_eq!(last.get("#hub").copied(), Some(newest));
    }

    #[test]
    fn channel_membership_via_agent_registry() {
        let s = BusStore::open_in_memory().unwrap();
        s.register_agent(
            "a",
            Path::new("/r/proj"),
            "proj",
            "sid-a",
            None,
            None,
            aspen_core::Harness::Claude,
        )
        .unwrap();
        s.register_agent(
            "b",
            Path::new("/r/proj"),
            "proj",
            "sid-b",
            None,
            None,
            aspen_core::Harness::Claude,
        )
        .unwrap();
        s.register_agent(
            "c",
            Path::new("/r/other"),
            "other",
            "sid-c",
            None,
            None,
            aspen_core::Harness::Claude,
        )
        .unwrap();
        assert_eq!(s.channel_members("proj").unwrap(), vec!["a", "b"]);
    }
}

#[cfg(test)]
mod plugin_library_tests {
    use super::*;

    #[test]
    fn renaming_a_repo_handle_moves_everything_its_agents_own() {
        let s = BusStore::open_in_memory().unwrap();
        let repo = std::path::Path::new("/w/proj");
        let h = s.ensure_handle(repo).unwrap();
        let key = format!("ada@{h}");
        s.register_agent(
            &key,
            repo,
            &h,
            "sid-1",
            None,
            None,
            aspen_core::Harness::Claude,
        )
        .unwrap();
        s.add_bookmark(&key, "sid-1", None, Some("mark"), "test")
            .unwrap();
        s.rename_handle(repo, "renamed", &[], Some("n1")).unwrap();
        assert!(s.bookmarks(&key).unwrap().is_empty());
        assert_eq!(s.bookmarks("ada@renamed").unwrap().len(), 1);
    }

    #[test]
    fn a_library_row_moves_the_registry_digest_and_merges_last_writer_wins() {
        let s = BusStore::open_in_memory().unwrap();
        let before = s.plugin_registry_digest();
        let mut l = crate::plugins::LibraryEntry {
            marketplace: "m".into(),
            plugin: "p".into(),
            added_at: 10.0,
            updated_at: 10.0,
            deleted: false,
        };
        assert!(s.upsert_library_entry(&l).unwrap());
        assert_ne!(s.plugin_registry_digest(), before);
        // An older write loses; a newer tombstone wins.
        l.updated_at = 5.0;
        l.deleted = true;
        assert!(!s.upsert_library_entry(&l).unwrap());
        l.updated_at = 20.0;
        assert!(s.upsert_library_entry(&l).unwrap());
        assert!(s.plugin_library(false).unwrap().is_empty());
        assert_eq!(s.plugin_library(true).unwrap().len(), 1);
    }

    #[test]
    fn merging_a_name_moves_what_named_it() {
        let s = BusStore::open_in_memory().unwrap();
        let repo = std::path::Path::new("/r/pw");
        let h = aspen_core::Harness::Claude;
        s.register_agent("main@pw", repo, "pw", "s1", None, None, h)
            .unwrap();
        s.register_agent("product@pw", repo, "pw", "s1", None, None, h)
            .unwrap();
        s.add_channel_member("pw", "main@pw").unwrap();
        s.add_channel_member("pw", "product@pw").unwrap();
        s.add_bookmark("product@pw", "s0", None, None, "move")
            .unwrap();
        s.merge_agent("product@pw", "main@pw", None).unwrap();
        let names: Vec<String> = s.agents().unwrap().into_iter().map(|a| a.name).collect();
        assert_eq!(names, vec!["main@pw".to_string()]);
        // One seat, not two (the key main already held).
        assert_eq!(
            s.channel_members("pw").unwrap(),
            vec!["main@pw".to_string()]
        );
        assert_eq!(s.bookmarks("main@pw").unwrap().len(), 1);
        assert!(s.merge_agent("gone@pw", "main@pw", None).is_err());
    }

    #[test]
    fn a_rename_and_a_merge_reach_the_bench() {
        let s = BusStore::open_in_memory().unwrap();
        let repo = std::path::Path::new("/r/pw");
        let h = aspen_core::Harness::Claude;
        s.register_agent("a@pw", repo, "pw", "s1", None, None, h)
            .unwrap();
        s.register_agent("keep@pw", repo, "pw", "s2", None, None, h)
            .unwrap();
        s.upsert_board(&Board {
            id: "b1".into(),
            name: "team".into(),
            layout: serde_json::json!({ "kind": "session", "id": "p1", "agent": "keep@pw" }),
            query: None,
            pairs: None,
            bench: Some(serde_json::json!([{ "agent": "a@pw", "at": 1.0 }])),
            tab_order: Some(serde_json::json!(["keep@pw", "a@pw"])),
            status: None,
            charter: None,
            notes: None,
            rail: None,
            stamps: None,
            decisions: None,
            roots: None,
            links: None,
            pins: None,
            settings: None,
            memory: None,
            answers: None,
            code: None,
            joins: None,
            goal: None,
            edited_by: None,
            updated_at: 1.0,
            deleted: false,
            mesh: None,
            creator: None,
            agents: None,
        })
        .unwrap();
        // The board's desk fields went to the owner's desk (Proposal J
        // §4.4), and its panes and bench to its `agents`.
        let desk = |s: &BusStore| s.desk("b1", OWNER_DESK).unwrap();
        let on = |s: &BusStore| live_agents(s.boards(false).unwrap()[0].agents.as_ref());
        assert_eq!(desk(&s)["bench"][0]["agent"], "a@pw");
        assert_eq!(on(&s), ["keep@pw", "a@pw"]);
        s.rename_agent("a@pw", "b", None).unwrap();
        assert_eq!(desk(&s)["bench"][0]["agent"], "b@pw");
        assert_eq!(
            desk(&s)["tab_order"],
            serde_json::json!(["keep@pw", "b@pw"])
        );
        assert_eq!(on(&s), ["keep@pw", "b@pw"]);
        s.merge_agent("b@pw", "keep@pw", None).unwrap();
        assert_eq!(desk(&s)["bench"][0]["agent"], "keep@pw");
        assert_eq!(desk(&s)["tab_order"], serde_json::json!(["keep@pw"]));
        assert_eq!(on(&s), ["keep@pw"]);
    }

    /// A move within a node takes everything under the old name with it, and
    /// the old address leads to the new one, through a rename and another
    /// move. A move to another node leaves the address leading there.
    #[test]
    fn a_moved_agent_leaves_only_its_address() {
        let s = BusStore::open_in_memory().unwrap();
        let h = aspen_core::Harness::Claude;
        let (hub, grove) = (Path::new("/r/hub"), Path::new("/r/grove"));
        s.register_agent("a@hub", hub, "hub", "s1", None, None, h)
            .unwrap();
        s.register_agent("a@grove", grove, "grove", "s1", None, None, h)
            .unwrap();
        s.record_event("a@hub", "turn", serde_json::json!({}))
            .unwrap();
        s.add_bookmark("a@hub", "s0", None, None, "move").unwrap();
        s.add_bookmark("a@grove", "s0", None, None, "move").unwrap();
        let send = |to: &str| {
            s.insert_message("operator", to, "@a", "normal", "hi", None, None, None)
                .unwrap()
        };
        send("a@hub");
        // Where versions before this one put waiting messages.
        send("a@grove@n1");
        assert_eq!(s.finish_move("a@hub", "a@grove@n1", Some("n1")).unwrap(), 1);
        let names = |s: &BusStore| {
            s.agents()
                .unwrap()
                .into_iter()
                .map(|a| a.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&s), ["a@grove"]);
        assert_eq!(s.pending_count("a@grove").unwrap(), 2);
        assert_eq!(s.bookmarks("a@grove").unwrap().len(), 1);
        assert_eq!(s.moved_to("a@hub").as_deref(), Some("a@grove"));
        assert_eq!(s.moved_sessions(hub).unwrap()["s1"], "a@grove");
        // The address follows a rename.
        s.rename_agent("a@grove", "b", Some("n1")).unwrap();
        assert_eq!(s.moved_to("a@hub").as_deref(), Some("b@grove"));
        // To another node: what waits is addressed there.
        s.finish_move("b@grove", "b@grove@n2", Some("n1")).unwrap();
        assert!(names(&s).is_empty());
        assert_eq!(s.pending_count("b@grove@n2").unwrap(), 2);
        assert_eq!(s.moved_to("b@grove").as_deref(), Some("b@grove@n2"));
        // A new agent at an old address is that agent.
        s.register_agent("a@hub", hub, "hub", "s9", None, None, h)
            .unwrap();
        assert_eq!(s.moved_to("a@hub"), None);
    }

    /// Forgetting an agent keeps what it did, and nothing waits for it.
    #[test]
    fn a_forgotten_agent_leaves_its_history() {
        let s = BusStore::open_in_memory().unwrap();
        let h = aspen_core::Harness::Claude;
        let hub = Path::new("/r/hub");
        for n in ["a@hub", "ab@hub"] {
            s.register_agent(n, hub, "hub", n, None, None, h).unwrap();
            s.add_bookmark(n, "s0", None, None, "move").unwrap();
            s.record_event(n, "turn", serde_json::json!({})).unwrap();
            s.insert_message("operator", n, "@a", "normal", "hi", None, None, None)
                .unwrap();
        }
        assert_eq!(s.agent_leftovers("a@hub").unwrap(), (1, 1));
        s.forget_agent("a@hub", Some("n1")).unwrap();
        assert_eq!(s.agent_leftovers("a@hub").unwrap(), (0, 0));
        assert_eq!(s.agent_leftovers("ab@hub").unwrap(), (1, 1));
        assert_eq!(s.agents().unwrap().len(), 1);
        let conn = s.conn.lock().unwrap();
        let events: i64 = conn
            .query_row("SELECT COUNT(*) FROM events WHERE agent='a@hub'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(events, 1);
        drop(conn);
        assert!(s.forget_agent("a@hub", Some("n1")).is_err());
    }

    /// `ASPEN_DB_DIR` moves the databases, and never leaves a store behind
    /// without saying so.
    #[test]
    fn a_separate_database_folder_never_hides_a_store() {
        let t = tempfile::tempdir().unwrap();
        let (data, db) = (t.path().join("data"), t.path().join("db"));
        std::fs::create_dir_all(&data).unwrap();
        // New node: the folder is made on open, and the data folder has none.
        let p = bus_db(&data, &db).unwrap();
        drop(BusStore::open(&p).unwrap());
        assert!(db.join("bus.db").is_file() && !data.join("bus.db").exists());
        // Unset: the data folder, as before.
        assert_eq!(bus_db(&data, &data).unwrap(), data.join("bus.db"));
        // A store in both: the setting's is used.
        std::fs::write(data.join("bus.db"), b"x").unwrap();
        assert_eq!(bus_db(&data, &db).unwrap(), db.join("bus.db"));
        // A store only in the data folder: refused, and nothing made.
        let other = t.path().join("other");
        let e = bus_db(&data, &other).unwrap_err().to_string();
        assert!(e.contains("move bus.db"), "{e}");
        assert!(!other.exists());
    }

    #[test]
    fn operator_mail_is_kept_read_or_unread() {
        let t = tempfile::tempdir().unwrap();
        let st = BusStore::open(&t.path().join("bus.db")).unwrap();
        let a = st
            .insert_message(
                "main@deck",
                "operator",
                "@operator",
                "normal",
                "ticket 1",
                None,
                None,
                None,
            )
            .unwrap();
        let b = st
            .insert_message(
                "main@deck",
                "operator",
                "@operator",
                "normal",
                "ticket 2",
                None,
                None,
                None,
            )
            .unwrap();
        st.insert_message(
            "operator",
            "main@deck",
            "@main",
            "ambient",
            "a notice",
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(st.pending_for("operator").unwrap().len(), 2);
        assert_eq!(st.set_mail_read(&[a], true).unwrap(), 1);
        // Read is not gone: the mail still lists it, the pending view does not.
        let mail = st.operator_mail(10).unwrap();
        assert_eq!(mail.len(), 2);
        assert!(mail
            .iter()
            .find(|m| m.id == a)
            .unwrap()
            .delivered_at
            .is_some());
        assert_eq!(st.pending_for("operator").unwrap().len(), 1);
        // Unread again.
        assert_eq!(st.set_mail_read(&[a], false).unwrap(), 1);
        assert_eq!(st.pending_for("operator").unwrap().len(), 2);
        // Only the operator's mail is touched.
        assert_eq!(st.set_mail_read(&[b + 1], true).unwrap(), 0);
    }

    #[test]
    fn a_projects_mesh_is_set_once() {
        use serde_json::json;
        let a = json!({ "id": "p", "name": "P", "mesh": "home", "stamps": { "name": 1.0 }, "updated_at": 1.0 });
        // Neither a peer's copy nor a console patch moves it.
        let peer = json!({ "id": "p", "name": "P", "mesh": "work", "stamps": { "name": 1.0, "mesh": 9.0 }, "updated_at": 9.0 });
        assert_eq!(
            merge_board_json(Some(&a), &peer, false, 10.0)["mesh"],
            "home"
        );
        let patch = json!({ "mesh": "work" });
        assert_eq!(
            merge_board_json(Some(&a), &patch, true, 10.0)["mesh"],
            "home"
        );
        // A project from before J2 takes the first mesh it's given.
        let old = json!({ "id": "p", "name": "P", "stamps": { "name": 1.0 }, "updated_at": 1.0 });
        assert_eq!(
            merge_board_json(Some(&old), &peer, false, 10.0)["mesh"],
            "work"
        );
        assert_eq!(merge_board_json(None, &a, false, 10.0)["mesh"], "home");
    }

    #[test]
    fn a_removed_project_is_hidden_or_deleted_here_only() {
        let st = BusStore::open_in_memory().unwrap();
        for id in ["p1", "p2"] {
            st.merge_board(&serde_json::json!({ "id": id, "name": id, "layout": { "kind": "empty", "id": "e1" } }), false)
                .unwrap();
        }
        // Hidden: out of the lists, kept with tombstones, never stamped
        // deleted (a peer would take that).
        st.remove_project("p1", "p1", "home", "hide").unwrap();
        assert_eq!(
            st.boards(false)
                .unwrap()
                .iter()
                .map(|b| b.id.as_str())
                .collect::<Vec<_>>(),
            ["p2"]
        );
        let kept = st.boards(true).unwrap();
        assert!(kept.iter().any(|b| b.id == "p1" && !b.deleted));
        // Deleted: the rows go, the removal stays listed.
        st.remove_project("p1", "p1", "home", "delete").unwrap();
        assert!(!st.boards(true).unwrap().iter().any(|b| b.id == "p1"));
        let r = st.removed_projects().unwrap();
        assert_eq!((r.len(), r[0].mode.as_str()), (1, "delete"));
        // On it again: back in the lists.
        st.remove_project("p2", "p2", "home", "hide").unwrap();
        st.forget_removal("p2").unwrap();
        assert!(st.boards(false).unwrap().iter().any(|b| b.id == "p2"));
    }

    #[test]
    fn old_projects_get_the_primary_mesh() {
        let st = BusStore::open_in_memory().unwrap();
        st.merge_board(&serde_json::json!({ "id": "p1", "name": "One", "layout": { "kind": "empty", "id": "e1" } }), false)
            .unwrap();
        st.merge_board(
            &serde_json::json!({ "id": "p2", "name": "Two", "mesh": "work", "layout": { "kind": "empty", "id": "e1" } }),
            false,
        )
        .unwrap();
        assert_eq!(st.fill_board_mesh("home").unwrap(), 1);
        assert_eq!(st.fill_board_mesh("home").unwrap(), 0);
        let b = st.boards(true).unwrap();
        let mesh = |id: &str| b.iter().find(|x| x.id == id).and_then(|x| x.mesh.clone());
        assert_eq!(mesh("p1").as_deref(), Some("home"));
        assert_eq!(mesh("p2").as_deref(), Some("work"));
    }

    #[test]
    fn decisions_merge_as_a_set() {
        use serde_json::json;
        let a = json!({ "id": "p", "name": "P", "decisions": [{ "id": "d1", "at": 1.0, "by": "x", "text": "one", "pinned": true }],
                        "stamps": { "decisions": 5.0, "name": 1.0 }, "updated_at": 5.0 });
        let b = json!({ "id": "p", "name": "P", "decisions": [{ "id": "d2", "at": 2.0, "by": "y", "text": "two", "pinned": true }],
                        "stamps": { "decisions": 6.0, "name": 1.0 }, "updated_at": 6.0 });
        // Each side takes the other's: both decisions, either way round.
        let ab = merge_board_json(Some(&a), &b, false, 7.0);
        let ba = merge_board_json(Some(&b), &a, false, 7.0);
        assert_eq!(ab["decisions"].as_array().unwrap().len(), 2);
        assert_eq!(ab["decisions"], ba["decisions"]);
        // An unpin (a later edit) wins over the pinned copy.
        let unpin = json!({ "id": "p", "decisions": [{ "id": "d1", "at": 1.0, "by": "x", "text": "one", "pinned": false, "edited": 9.0 }] });
        let c = merge_board_json(Some(&ab), &unpin, true, 9.5);
        let d1 = c["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == "d1")
            .unwrap()
            .clone();
        assert_eq!(d1["pinned"], json!(false));
        let again = merge_board_json(Some(&c), &a, false, 10.0);
        assert_eq!(again["decisions"], c["decisions"]);
    }

    #[test]
    fn a_board_merges_field_by_field() {
        use serde_json::json;
        let base = json!({ "id": "b", "name": "team", "layout": { "kind": "empty", "id": "e" },
            "charter": "old", "deleted": false, "updated_at": 1.0,
            "stamps": { "name": 1.0, "layout": 1.0, "charter": 1.0, "deleted": 1.0 } });
        // Two nodes edit different fields apart: both edits survive.
        let mut a = base.clone();
        a["name"] = json!("team A");
        a["stamps"]["name"] = json!(5.0);
        let mut b = base.clone();
        b["charter"] = json!("new charter");
        b["stamps"]["charter"] = json!(6.0);
        let m = merge_board_json(
            Some(&merge_board_json(Some(&base), &a, false, 0.0)),
            &b,
            false,
            0.0,
        );
        assert_eq!(m["name"], "team A");
        assert_eq!(m["charter"], "new charter");
        assert_eq!(m["updated_at"], 6.0);

        // The console renames with a patch: the rename lands, the charter
        // it never sent (newer, from elsewhere) stays.
        let patch = json!({ "id": "b", "name": "renamed" });
        let m2 = merge_board_json(Some(&m), &patch, true, 7.0);
        assert_eq!(m2["name"], "renamed");
        assert_eq!(m2["stamps"]["name"], 7.0);
        assert_eq!(m2["charter"], "new charter");

        // An older console sends no stamps and none of the new fields: its
        // edit is taken, the fields it does not know are kept.
        let legacy = json!({ "id": "b", "name": "legacy", "layout": { "kind": "empty", "id": "e" }, "deleted": false, "updated_at": 0.0 });
        let m3 = merge_board_json(Some(&m2), &legacy, true, 8.0);
        assert_eq!(m3["name"], "legacy");
        assert_eq!(m3["charter"], "new charter");

        // A node before v0.53 (no stamps) with a newer row: its fields win,
        // the ones it does not carry are kept.
        let old_node = json!({ "id": "b", "name": "from old", "layout": { "kind": "empty", "id": "e" }, "deleted": false, "updated_at": 9.0 });
        let m4 = merge_board_json(Some(&m3), &old_node, false, 0.0);
        assert_eq!(m4["name"], "from old");
        assert_eq!(m4["charter"], "new charter");
    }

    /// w-39cb: a node added to an organization's library after it was made
    /// took it for a project.
    #[test]
    fn a_record_made_from_a_role_list_takes_what_was_set_before() {
        use serde_json::json;
        let made = |kind| {
            serde_json::to_value(crate::boards::listed_board("p", "P", "contoso", kind)).unwrap()
        };
        let owners = json!({ "id": "p", "name": "Patterns", "charter": "c",
            "settings": { "kind": "library", "work": false },
            "stamps": { "name": 100.0, "charter": 100.0, "settings": 100.0 }, "updated_at": 100.0 });
        let joined = merge_board_json(None, &made(None), false, 200.0);
        assert_eq!(joined["settings"], json!({ "work": true, "memory": true }));
        for (a, b) in [(&joined, &owners), (&owners, &joined)] {
            let m = merge_board_json(Some(a), b, false, 200.0);
            for f in ["name", "charter", "settings"] {
                assert_eq!(m[f], owners[f], "{f}");
            }
        }
        // A record that v0.78.0 made: nothing set, and stamped later.
        let empty = json!({ "id": "p", "name": "P",
            "stamps": { "charter": 200.0, "settings": 200.0 }, "updated_at": 200.0 });
        for (a, b) in [(&empty, &owners), (&owners, &empty)] {
            let m = merge_board_json(Some(a), b, false, 300.0);
            assert_eq!(m["settings"], owners["settings"]);
            assert_eq!(m["charter"], "c");
        }
        // Two such records agree, so they stop asking each other.
        let m = merge_board_json(Some(&empty), &empty, false, 300.0);
        assert_eq!(m["stamps"]["settings"], 200.0);
        // The list may say that it's a library.
        let lib: Board = serde_json::from_value(made(Some("library"))).unwrap();
        assert!(crate::library::is_library(&lib));
    }

    #[test]
    fn a_new_project_has_work_and_memory_on_an_old_one_not() {
        let s = BusStore::open_in_memory().unwrap();
        // Made in the console on this version: both on, other settings kept.
        let v = serde_json::json!({ "id": "new", "name": "n", "layout": {}, "settings": { "continue_at_reset": true } });
        s.upsert_board_from_console(&v).unwrap();
        // From a peer (or held from before): nothing added.
        let old: Board = serde_json::from_value(
            serde_json::json!({ "id": "old", "name": "o", "layout": {}, "updated_at": 1.0 }),
        )
        .unwrap();
        s.upsert_board(&old).unwrap();
        let all = s.boards(false).unwrap();
        let get = |id: &str| all.iter().find(|b| b.id == id).unwrap().clone();
        let n = get("new");
        assert!(crate::projects::work_on(&n) && crate::projects::memory_on(&n));
        assert_eq!(n.settings.as_ref().unwrap()["continue_at_reset"], true);
        let o = get("old");
        assert!(!crate::projects::work_on(&o) && !crate::projects::memory_on(&o));
        // A later console edit of an old project doesn't turn them on.
        s.upsert_board_from_console(&serde_json::json!({ "id": "old", "name": "renamed" }))
            .unwrap();
        let o = s
            .boards(false)
            .unwrap()
            .into_iter()
            .find(|b| b.id == "old")
            .unwrap();
        assert!(!crate::projects::work_on(&o));
    }

    #[test]
    fn a_project_has_the_blobs_its_files_named_once_then_only_what_arrives() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bus.db");
        {
            let s = BusStore::open(&path).unwrap();
            let entry = serde_json::json!({ "project": "p", "path": "a.md", "sha": "s1",
                "history": [{ "sha": "s0" }] });
            s.conn
                .lock()
                .unwrap()
                .execute_batch(&format!(
                    "INSERT INTO project_files(project, path, entry) VALUES('p', 'a.md', '{entry}');
                     DROP TABLE project_blobs;"
                ))
                .unwrap();
        }
        // A store from before the table: what the files name counts, once.
        let s = BusStore::open(&path).unwrap();
        assert!(s.is_project_blob("p", "s1") && s.is_project_blob("p", "s0"));
        assert!(!s.is_project_blob("q", "s1"));
        // A later entry naming a sha adds nothing by itself.
        s.conn
            .lock()
            .unwrap()
            .execute_batch(
                r#"INSERT INTO project_files(project, path, entry) VALUES('q', 'x.md', '{"sha":"s1"}');"#,
            )
            .unwrap();
        drop(s);
        let s = BusStore::open(&path).unwrap();
        assert!(!s.is_project_blob("q", "s1"));
        s.add_project_blob("q", "s1").unwrap();
        assert!(s.is_project_blob("q", "s1"));
    }

    #[test]
    fn the_split_gives_the_old_layout_to_this_nodes_person() {
        let s = BusStore::open_in_memory().unwrap();
        s.upsert_board_from_console(&serde_json::json!({ "id": "p", "name": "proj" }))
            .unwrap();
        // A board as a node before J4 kept it: the layout on the record.
        s.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE boards SET layout=?1 WHERE id='p'",
                params![r#"{"kind":"pane","id":"x","agent":"a1@repo@n1"}"#],
            )
            .unwrap();
        assert_eq!(s.split_desks("ana").unwrap(), 1);
        assert_eq!(s.desk("p", "ana").unwrap()["layout"]["id"], "x");
        assert!(s.desk("p", OWNER_DESK).is_none());
        // Once: the record no longer carries a layout.
        assert_eq!(s.split_desks("ana").unwrap(), 0);
    }

    #[test]
    fn an_older_nodes_layout_is_kept_only_on_the_owners_nodes() {
        let old = serde_json::json!({ "id": "p", "name": "proj", "updated_at": 5.0,
            "layout": { "kind": "empty", "id": "o" } });
        // On the owner's node it is the owner's desk.
        let s = BusStore::open_in_memory().unwrap();
        s.merge_board(&old, false).unwrap();
        assert_eq!(s.desk("p", OWNER_DESK).unwrap()["layout"]["id"], "o");
        // On Ana's node the record merges and the owner's layout doesn't.
        let a = BusStore::open_in_memory().unwrap();
        a.set_desk_key("ana");
        a.merge_board(&old, false).unwrap();
        assert!(a.desk("p", OWNER_DESK).is_none());
        assert!(a.desk("p", "ana").is_none());
        assert_eq!(a.boards(false).unwrap()[0].name, "proj");
    }

    #[test]
    fn a_console_write_and_a_delete_are_stamped() {
        let s = BusStore::open_in_memory().unwrap();
        let v = serde_json::json!({ "id": "p", "name": "proj", "layout": { "kind": "empty", "id": "e" }, "charter": "build it" });
        assert!(s.upsert_board_from_console(&v).unwrap());
        // The same write again changes nothing.
        let held = serde_json::to_value(&s.boards(false).unwrap()[0]).unwrap();
        assert!(!s.upsert_board_from_console(&held).unwrap());
        // The layout went to the owner's desk (Proposal J §4.4).
        assert_eq!(s.desk("p", OWNER_DESK).unwrap()["layout"]["id"], "e");
        assert!(held.get("layout").is_none());
        s.delete_board("p").unwrap();
        let all = s.boards(true).unwrap();
        assert!(all[0].deleted);
        assert_eq!(all[0].charter.as_ref().unwrap(), "build it");
        assert!(s.boards(false).unwrap().is_empty());
    }

    #[test]
    fn a_store_from_before_ambient_takes_ambient_rows() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("bus.db");
        {
            // The table as it was, with a row in it.
            let c = rusqlite::Connection::open(&p).unwrap();
            c.execute_batch(
                "CREATE TABLE messages(id INTEGER PRIMARY KEY, uuid TEXT NOT NULL, thread TEXT, sender TEXT NOT NULL,
                   recipient TEXT NOT NULL, to_display TEXT NOT NULL,
                   urgency TEXT NOT NULL CHECK(urgency IN ('gating','normal','notice')), body TEXT NOT NULL,
                   record_ref TEXT, created_at REAL NOT NULL, delivered_at REAL, delivered_via TEXT,
                   ingest_uuid TEXT, ingested_at REAL, post TEXT);
                 INSERT INTO messages(uuid,sender,recipient,to_display,urgency,body,created_at)
                   VALUES('u1','a','b','@b','normal','kept',1.0);",
            )
            .unwrap();
        }
        let s = BusStore::open(&p).unwrap();
        s.insert_message("operator", "b", "@b", "ambient", "quiet", None, None, None)
            .unwrap();
        let bodies: Vec<String> = s
            .pending_for("b")
            .unwrap()
            .into_iter()
            .map(|m| m.body)
            .collect();
        assert_eq!(bodies, ["kept", "quiet"]);
    }
}

/// One project's digest, by part (Proposal J §4.3).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProjectDigest {
    #[serde(default)]
    pub record: String,
    #[serde(default)]
    pub work: String,
    #[serde(default)]
    pub files: String,
    /// Its standards (library.rs).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub standards: String,
}

impl ProjectDigest {
    /// The parts in one, for the roster's project map. Standards count only
    /// where there are some, so a node from before libraries still agrees
    /// about every other project.
    pub fn combined(&self) -> String {
        let mut l: Vec<&[u8]> = vec![
            self.record.as_bytes(),
            b"|",
            self.work.as_bytes(),
            b"|",
            self.files.as_bytes(),
        ];
        if !self.standards.is_empty() {
            l.extend([b"|".as_slice(), self.standards.as_bytes()]);
        }
        fnv_hex(&l)
    }
}

/// FNV-64 over some byte strings, as 16 hex digits (the roster digests).
pub fn fnv_hex(parts: &[&[u8]]) -> String {
    let mut acc: u64 = 0xcbf29ce484222325;
    for p in parts {
        for byte in p.iter() {
            acc ^= *byte as u64;
            acc = acc.wrapping_mul(0x100000001b3);
        }
    }
    format!("{acc:016x}")
}

#[cfg(test)]
mod project_digest_tests {
    use super::*;

    fn work(id: &str, project: &str, title: &str) -> crate::work::WorkItem {
        serde_json::from_value(serde_json::json!({
            "id": id, "project": project, "title": title, "kind": "task",
            "priority": 2, "status": "open", "by": "operator", "at": 1.0,
        }))
        .unwrap()
    }

    fn file(project: &str, path: &str, sha: &str) -> crate::projfiles::FileEntry {
        serde_json::from_value(serde_json::json!({
            "project": project, "path": path, "rev": "r1", "sha": sha, "at": 1.0,
        }))
        .unwrap()
    }

    #[test]
    fn each_project_has_its_own_digest_by_part() {
        let t = tempfile::tempdir().unwrap();
        let a = BusStore::open(&t.path().join("a.db")).unwrap();
        let b = BusStore::open(&t.path().join("b.db")).unwrap();
        for st in [&a, &b] {
            st.put_work(&work("w-1", "p1", "one")).unwrap();
            st.put_work(&work("w-2", "p2", "two")).unwrap();
            st.put_file_entry(&file("p1", "a.md", "s1")).unwrap();
        }
        let da = a.project_digests();
        assert_eq!(da, b.project_digests());
        assert!(da["p1"].files.len() == 16 && da["p2"].files.is_empty());

        // A change to one project's work changes only that project, and
        // only its work part.
        b.put_work(&work("w-2", "p2", "two, edited")).unwrap();
        let db = b.project_digests();
        assert_eq!(da["p1"], db["p1"]);
        assert_ne!(da["p2"].work, db["p2"].work);
        assert_eq!(da["p2"].files, db["p2"].files);
        assert_ne!(da["p2"].combined(), db["p2"].combined());
    }
}
