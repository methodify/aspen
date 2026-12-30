//! The search index (PROPOSALS-2026-12-I §I1): a full-text index of what
//! this node holds — transcript items (its own sessions and the replicas
//! it keeps), project files, each project's Brief, decisions, notes and
//! work items, and bus messages. SQLite FTS5 in its own file beside the
//! node's database: derived data, rebuilt in the background when the file
//! is missing or its version is old.
//!
//! Transcripts are read as they grow, from the last byte read, never whole
//! again. Each row carries its project, agent, kind, time and place in the
//! source, so a result opens at the line.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::node::NodeInner;

/// Bump to rebuild every node's index (a schema or row change).
const VERSION: i64 = 3;
const FILE: &str = "index.db";
/// Read at most this much of one transcript per pass, so a first build
/// over a large history never holds the loop for long.
const CHUNK: u64 = 8 * 1024 * 1024;
/// The longest body kept for one row.
const MAX_BODY: usize = 16 * 1024;
/// Project files bigger than this are not indexed.
const MAX_FILE: u64 = 2 * 1024 * 1024;
/// Lines of a project file per row.
const FILE_LINES: usize = 40;

/// One row: what is searched (`body`, `title`) and where it came from.
#[derive(Debug, Clone, Default)]
pub struct Doc {
    pub body: String,
    pub title: String,
    /// transcript | file | brief | decision | memory | work | message
    pub kind: &'static str,
    /// The project's id, when the row belongs to one.
    pub project: String,
    /// The agent it is about (a transcript's, a message's sender).
    pub agent: String,
    pub place: String,
    pub at: f64,
    pub extra: Value,
}

pub struct Index {
    conn: Mutex<Connection>,
    ready: AtomicBool,
}

fn indexes() -> &'static Mutex<HashMap<PathBuf, Arc<Index>>> {
    static S: OnceLock<Mutex<HashMap<PathBuf, Arc<Index>>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// This node's index, opened (and made, or remade) on first use.
pub fn get(inner: &NodeInner) -> Option<Arc<Index>> {
    let dir = inner.data_dir.as_ref()?;
    let path = crate::store::db_dir(dir).join(FILE);
    let mut map = indexes().lock().unwrap();
    if let Some(i) = map.get(&path) {
        return Some(i.clone());
    }
    match Index::open(&path) {
        Ok(i) => {
            let i = Arc::new(i);
            map.insert(path, i.clone());
            Some(i)
        }
        Err(e) => {
            tracing::warn!(err = %e, "search index unavailable");
            None
        }
    }
}

impl Index {
    pub fn open(path: &Path) -> Result<Index> {
        let conn = match Self::open_conn(path) {
            Ok(c) => c,
            Err(e) => {
                // A damaged file is derived data: start again.
                tracing::warn!(err = %e, "search index unreadable; rebuilding it");
                let _ = std::fs::remove_file(path);
                let _ = std::fs::remove_file(path.with_extension("db-wal"));
                let _ = std::fs::remove_file(path.with_extension("db-shm"));
                Self::open_conn(path)?
            }
        };
        Ok(Index {
            conn: Mutex::new(conn),
            ready: AtomicBool::new(false),
        })
    }

    pub fn open_in_memory() -> Result<Index> {
        let conn = Connection::open_in_memory()?;
        Self::schema(&conn)?;
        Ok(Index {
            conn: Mutex::new(conn),
            ready: AtomicBool::new(true),
        })
    }

    fn open_conn(path: &Path) -> Result<Connection> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if v != VERSION {
            if v != 0 {
                tracing::info!(
                    from = v,
                    to = VERSION,
                    "search index is from another version; rebuilding it"
                );
            }
            conn.execute_batch("DROP TABLE IF EXISTS docs; DROP TABLE IF EXISTS owner; DROP TABLE IF EXISTS sources;")?;
        }
        Self::schema(&conn)?;
        conn.pragma_update(None, "user_version", VERSION)?;
        Ok(conn)
    }

    fn schema(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS docs USING fts5(
                body, title,
                kind UNINDEXED, project UNINDEXED, agent UNINDEXED,
                place UNINDEXED, at UNINDEXED, extra UNINDEXED,
                tokenize = 'porter unicode61 remove_diacritics 2'
             );
             -- Which source each row came from, so a source's rows go at
             -- once (a delete on an FTS5 column would scan every row).
             CREATE TABLE IF NOT EXISTS owner (id INTEGER PRIMARY KEY, source TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS owner_source ON owner(source);
             -- How far each source has been read: a transcript's byte
             -- offset, the bus's last message id; or a signature of what
             -- was indexed (a file's revision, a hash of a project's work).
             CREATE TABLE IF NOT EXISTS sources (
                source TEXT PRIMARY KEY,
                pos INTEGER NOT NULL DEFAULT 0,
                sig TEXT NOT NULL DEFAULT ''
             );",
        )?;
        Ok(())
    }

    /// Whether the first full pass has finished: until then a search falls
    /// back to reading files.
    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::Relaxed)
    }

    pub fn source(&self, source: &str) -> (i64, String) {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT pos, sig FROM sources WHERE source = ?1",
            params![source],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or((0, String::new()))
    }

    /// Every source whose id starts with `prefix`.
    pub fn sources_like(&self, prefix: &str) -> Vec<String> {
        let conn = self.conn.lock().unwrap();
        let Ok(mut stmt) =
            conn.prepare("SELECT source FROM sources WHERE substr(source, 1, ?2) = ?1")
        else {
            return Vec::new();
        };
        stmt.query_map(params![prefix, prefix.len() as i64], |r| {
            r.get::<_, String>(0)
        })
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
    }

    /// Add rows to a source and move its mark; with `replace`, its old
    /// rows go first.
    pub fn put(
        &self,
        source: &str,
        docs: &[Doc],
        pos: i64,
        sig: &str,
        replace: bool,
    ) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        if replace {
            tx.execute(
                "DELETE FROM docs WHERE rowid IN (SELECT id FROM owner WHERE source = ?1)",
                params![source],
            )?;
            tx.execute("DELETE FROM owner WHERE source = ?1", params![source])?;
        }
        {
            let mut own = tx.prepare("INSERT INTO owner (source) VALUES (?1)")?;
            let mut ins = tx.prepare(
                "INSERT INTO docs (rowid, body, title, kind, project, agent, place, at, extra)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for d in docs {
                own.execute(params![source])?;
                let id = tx.last_insert_rowid();
                let body: String = d.body.chars().take(MAX_BODY).collect();
                ins.execute(params![
                    id,
                    body,
                    d.title,
                    d.kind,
                    d.project,
                    d.agent,
                    d.place,
                    d.at,
                    d.extra.to_string()
                ])?;
            }
        }
        tx.execute(
            "INSERT INTO sources (source, pos, sig) VALUES (?1, ?2, ?3)
             ON CONFLICT(source) DO UPDATE SET pos = excluded.pos, sig = excluded.sig",
            params![source, pos, sig],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// A source and its rows, gone.
    pub fn drop_source(&self, source: &str) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM docs WHERE rowid IN (SELECT id FROM owner WHERE source = ?1)",
            params![source],
        )?;
        tx.execute("DELETE FROM owner WHERE source = ?1", params![source])?;
        tx.execute("DELETE FROM sources WHERE source = ?1", params![source])?;
        tx.commit()?;
        Ok(())
    }

    /// Ranked rows for a query, best first. `kinds` empty: every kind.
    /// Rows with every word first; when there are none (a question such as
    /// "why did we pick sqlite"), rows with any of them, by rank.
    pub fn query(
        &self,
        q: &str,
        kinds: &[String],
        since: Option<f64>,
        until: Option<f64>,
        limit: usize,
    ) -> Vec<Hit> {
        let Some(all) = fts_query(q) else {
            return Vec::new();
        };
        let hits = self.query_expr(&all, kinds, since, until, limit);
        if !hits.is_empty() {
            return hits;
        }
        match fts_query_any(q) {
            Some(any) if any != all => self.query_expr(&any, kinds, since, until, limit),
            _ => hits,
        }
    }

    fn query_expr(
        &self,
        expr: &str,
        kinds: &[String],
        since: Option<f64>,
        until: Option<f64>,
        limit: usize,
    ) -> Vec<Hit> {
        let expr = expr.to_owned();
        let mut sql = String::from(
            "SELECT kind, project, agent, place, at, extra, title,
                    snippet(docs, -1, char(1), char(2), '…', 20),
                    bm25(docs, 1.0, 2.0)
             FROM docs WHERE docs MATCH ?1",
        );
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(expr)];
        if !kinds.is_empty() {
            let marks: Vec<String> = kinds
                .iter()
                .map(|k| {
                    args.push(Box::new(k.clone()));
                    format!("?{}", args.len())
                })
                .collect();
            sql.push_str(&format!(" AND kind IN ({})", marks.join(",")));
        }
        if let Some(s) = since {
            args.push(Box::new(s));
            sql.push_str(&format!(" AND at >= ?{}", args.len()));
        }
        if let Some(u) = until {
            args.push(Box::new(u));
            sql.push_str(&format!(" AND at <= ?{}", args.len()));
        }
        args.push(Box::new(limit as i64));
        sql.push_str(&format!(
            " ORDER BY bm25(docs, 1.0, 2.0) LIMIT ?{}",
            args.len()
        ));
        let conn = self.conn.lock().unwrap();
        let Ok(mut stmt) = conn.prepare(&sql) else {
            return Vec::new();
        };
        let refs: Vec<&dyn rusqlite::ToSql> = args.iter().map(|a| a.as_ref()).collect();
        stmt.query_map(refs.as_slice(), |r| {
            Ok(Hit {
                kind: r.get(0)?,
                project: r.get(1)?,
                agent: r.get(2)?,
                place: r.get(3)?,
                at: r.get::<_, f64>(4).unwrap_or(0.0),
                extra: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or(Value::Null),
                title: r.get(6)?,
                snippet: r.get(7)?,
                rank: r.get(8)?,
            })
        })
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
    }

    /// Rows in the index.
    pub fn count(&self) -> i64 {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT count(*) FROM owner", [], |r| r.get(0))
            .unwrap_or(0)
    }
}

/// One ranked row.
#[derive(Debug, Clone)]
pub struct Hit {
    pub kind: String,
    pub project: String,
    pub agent: String,
    pub place: String,
    pub at: f64,
    pub extra: Value,
    pub title: String,
    /// The text around the match, the matched words between \u{1} and \u{2}.
    pub snippet: String,
    /// bm25: lower is better.
    pub rank: f64,
}

impl Hit {
    /// The snippet as the console shows it: text before the first match,
    /// the match, and the rest.
    pub fn snippet_json(&self) -> Value {
        let s = &self.snippet;
        let (before, rest) = s.split_once('\u{1}').unwrap_or((s.as_str(), ""));
        let (matched, after) = rest.split_once('\u{2}').unwrap_or((rest, ""));
        let clean = |t: &str| t.replace(['\u{1}', '\u{2}'], "").replace('\n', " ");
        json!({ "before": clean(before), "match": clean(matched), "after": clean(after) })
    }
}

/// Any of the query's words (each at least three letters, so "a" and "is"
/// don't match everything). None: no such word.
pub fn fts_query_any(q: &str) -> Option<String> {
    let words: Vec<String> = q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(|w| format!("\"{}\"", w.to_lowercase()))
        .collect();
    (!words.is_empty()).then(|| words.join(" OR "))
}

/// A query as FTS5 reads it: every word must appear, the last may be the
/// start of a word. Words are quoted, so no character in what the person
/// typed is FTS5 syntax. None: nothing to search for.
pub fn fts_query(q: &str) -> Option<String> {
    let words: Vec<String> = q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect();
    let last = words.len().checked_sub(1)?;
    let open_end = !q.ends_with(|c: char| c.is_whitespace());
    Some(
        words
            .iter()
            .enumerate()
            .map(|(i, w)| {
                if i == last && open_end && w.chars().count() >= 2 {
                    format!("\"{w}\"*")
                } else {
                    format!("\"{w}\"")
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

// ------------------------------------------------------------------ refresh

/// The visible text of a transcript item: its text and its tool chips'
/// name, summary, path and command.
pub fn item_text(it: &Value) -> String {
    let mut out = String::new();
    if let Some(t) = it.get("text").and_then(|t| t.as_str()) {
        out.push_str(t);
    }
    if let Some(tools) = it.get("tools").and_then(|t| t.as_array()) {
        for t in tools {
            for k in ["name", "summary", "path", "command"] {
                if let Some(v) = t.get(k).and_then(|v| v.as_str()) {
                    out.push(' ');
                    out.push_str(v);
                }
            }
        }
    }
    out
}

fn iso_epoch(v: Option<&Value>) -> Option<f64> {
    crate::when::epoch(v?.as_str()?)
}

/// A transcript this node holds, to index.
struct Transcript {
    path: PathBuf,
    harness: aspen_core::Harness,
    session_id: String,
    repo: String,
    repo_handle: String,
    agent: String,
    title: String,
    replica: bool,
    home: String,
}

fn transcripts(inner: &Arc<NodeInner>) -> Vec<Transcript> {
    let me = inner
        .mesh()
        .map(|m| m.identity.node.clone())
        .unwrap_or_default();
    let agents = inner.store.agents().unwrap_or_default();
    let mut out = Vec::new();
    for r in inner.store.repos().unwrap_or_default() {
        for si in crate::node::enumerate_all(inner, &r.path) {
            let st = inner.store_for(si.harness);
            // A repo move leaves a copy in each repo under one id: the
            // row in this repo first.
            let has = |a: &&crate::store::AgentRow| {
                a.session_id.as_deref() == Some(si.session_id.as_str())
            };
            let row = agents
                .iter()
                .filter(has)
                .find(|a| {
                    crate::node::normalize_repo(&a.repo) == crate::node::normalize_repo(&r.path)
                })
                .or_else(|| agents.iter().find(has));
            out.push(Transcript {
                path: st.main_path(&r.path, &si.session_id),
                harness: si.harness,
                session_id: si.session_id.clone(),
                repo: r.path.to_string_lossy().into_owned(),
                repo_handle: r.handle.clone(),
                agent: row.map(|a| a.name.clone()).unwrap_or_default(),
                title: row
                    .and_then(|a| a.title.clone())
                    .or_else(|| si.title.clone())
                    .unwrap_or_default(),
                replica: false,
                home: me.clone(),
            });
        }
    }
    for r in crate::replicate::list(inner) {
        let Some(main) = r.main.clone() else { continue };
        out.push(Transcript {
            path: main,
            harness: r.harness,
            session_id: r.session_id.clone(),
            repo_handle: Path::new(&r.repo)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| r.repo.clone()),
            repo: r.repo.clone(),
            agent: r.agent.clone(),
            title: r.title.clone().unwrap_or_default(),
            replica: true,
            home: r.node.clone(),
        });
    }
    out
}

/// Read what a transcript gained since the last pass. Returns whether
/// more is left to read.
fn index_transcript(inner: &Arc<NodeInner>, ix: &Index, t: &Transcript) -> Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let source = format!("t:{}", t.path.display());
    let Ok(meta) = std::fs::metadata(&t.path) else {
        return Ok(false);
    };
    let len = meta.len();
    let (pos, _) = ix.source(&source);
    let mut pos = pos.max(0) as u64;
    let mut replace = false;
    if len < pos {
        // Rewritten shorter (a branch undone, a replica replaced): again.
        pos = 0;
        replace = true;
    }
    if len == pos {
        return Ok(false);
    }
    let want = (len - pos).min(CHUNK);
    let mut f = std::fs::File::open(&t.path)?;
    f.seek(SeekFrom::Start(pos))?;
    let mut buf = vec![0u8; want as usize];
    f.read_exact(&mut buf)?;
    // Up to the last whole line; a line still being written waits.
    let Some(end) = buf.iter().rposition(|b| *b == b'\n') else {
        if want == CHUNK {
            // One line longer than a chunk: skip it rather than stall.
            ix.put(&source, &[], (pos + want) as i64, "", replace)?;
            return Ok(true);
        }
        return Ok(false);
    };
    let text = String::from_utf8_lossy(&buf[..=end]);
    let st = inner.store_for(t.harness);
    let mut whole = false;
    let items = match st.rehydrate_slice(&t.path, &text) {
        Some(items) => items,
        None => {
            // A store that reads whole files: index it whole, each time.
            replace = true;
            whole = true;
            st.rehydrate_file(&t.path).unwrap_or_default()
        }
    };
    let fallback_at = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let docs: Vec<Doc> = items
        .iter()
        .filter_map(|it| {
            let body = item_text(it);
            if body.trim().is_empty() {
                return None;
            }
            Some(Doc {
                body,
                // The session's title stays out of the searched text: it
                // would match every item of the session.
                title: String::new(),
                kind: "transcript",
                project: String::new(),
                agent: t.agent.clone(),
                place: it
                    .get("uuid")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_owned(),
                at: iso_epoch(it.get("timestamp")).unwrap_or(fallback_at),
                extra: json!({
                    "session_id": t.session_id,
                    "repo": t.repo,
                    "repo_handle": t.repo_handle,
                    "harness": t.harness,
                    "replica": t.replica,
                    "home": t.home,
                    "role": it.get("role"),
                    "timestamp": it.get("timestamp"),
                    "title": t.title,
                }),
            })
        })
        .collect();
    let new_pos = if whole { len } else { pos + end as u64 + 1 };
    ix.put(&source, &docs, new_pos as i64, "", replace)?;
    Ok(new_pos < len)
}

fn sig_of(v: &impl serde::Serialize) -> String {
    crate::projfiles::sha_of(serde_json::to_string(v).unwrap_or_default().as_bytes())
}

/// Each project's Brief, decisions, notes and work items: a source each,
/// replaced when its signature changes.
fn index_projects(inner: &Arc<NodeInner>, ix: &Index) -> Result<()> {
    let boards = inner.store.boards(false)?;
    let mut keep: HashSet<String> = HashSet::new();
    for b in &boards {
        if b.query.is_some() {
            continue;
        }
        let mut put = |source: String, docs: Vec<Doc>, sig_src: Value| -> Result<()> {
            let sig = sig_of(&sig_src);
            if ix.source(&source).1 != sig {
                ix.put(&source, &docs, 0, &sig, true)?;
            }
            keep.insert(source);
            Ok(())
        };
        let text = |v: &Option<Value>| match v {
            Some(Value::String(s)) => s.clone(),
            Some(v) => v
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_owned(),
            None => String::new(),
        };
        let (charter, notes) = (text(&b.charter), text(&b.notes));
        let brief: Vec<Doc> = [("charter", &charter), ("notes", &notes)]
            .into_iter()
            .filter(|(_, t)| !t.trim().is_empty())
            .map(|(which, t)| Doc {
                body: t.clone(),
                title: format!("{} · {which}", b.name),
                kind: "brief",
                project: b.id.clone(),
                place: which.into(),
                at: b.updated_at,
                ..Default::default()
            })
            .collect();
        put(
            format!("b:{}", b.id),
            brief,
            json!([charter, notes, b.name]),
        )?;

        let decisions: Vec<Value> = b
            .decisions
            .as_ref()
            .and_then(|d| d.as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter(|d| !d.get("removed").and_then(|r| r.as_bool()).unwrap_or(false))
            .collect();
        let docs = decisions
            .iter()
            .map(|d| Doc {
                body: d
                    .get("text")
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .to_owned(),
                title: format!("{} · decision", b.name),
                kind: "decision",
                project: b.id.clone(),
                agent: d
                    .get("by")
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .to_owned(),
                place: d
                    .get("id")
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .to_owned(),
                at: d.get("at").and_then(|t| t.as_f64()).unwrap_or(0.0),
                ..Default::default()
            })
            .collect();
        put(format!("d:{}", b.id), docs, json!(decisions))?;

        // Notes and work items only while the project has them on: off,
        // they are kept but not shown, so not found either.
        let notes = if crate::projects::memory_on(b) {
            crate::project_memory::notes(b)
        } else {
            Vec::new()
        };
        let docs = notes
            .iter()
            .map(|n| Doc {
                body: format!("{} {}", n.key, n.text),
                title: format!("{} · note {}", b.name, n.key),
                kind: "memory",
                project: b.id.clone(),
                agent: n.by.clone(),
                place: n.key.clone(),
                at: n.edited.max(n.at),
                ..Default::default()
            })
            .collect();
        put(
            format!("m:{}", b.id),
            docs,
            json!(notes
                .iter()
                .map(|n| (&n.key, &n.text, n.edited))
                .collect::<Vec<_>>()),
        )?;

        let items = if crate::projects::work_on(b) {
            crate::work::items(inner, &b.id)
        } else {
            Vec::new()
        };
        let docs = items
            .iter()
            .map(|w| Doc {
                // With the id it had before its project joined an
                // organization: that's what people remember.
                body: match crate::join::was_id(w) {
                    Some(was) => format!("{}\n{}\nwas {was}", w.title, w.body),
                    None => format!("{}\n{}", w.title, w.body),
                },
                title: format!("{} {}", w.id, w.title),
                kind: "work",
                project: b.id.clone(),
                agent: w.assignee.clone().unwrap_or_default(),
                place: w.id.clone(),
                at: w.edited,
                extra: json!({ "status": w.status, "kind": w.kind }),
            })
            .collect();
        put(
            format!("w:{}", b.id),
            docs,
            json!(items
                .iter()
                .map(|w| (&w.id, &w.title, &w.body, &w.status, &w.assignee, w.edited))
                .collect::<Vec<_>>()),
        )?;
    }
    for prefix in ["b:", "d:", "m:", "w:"] {
        for s in ix.sources_like(prefix) {
            if !keep.contains(&s) {
                ix.drop_source(&s)?;
            }
        }
    }
    Ok(())
}

/// Project files, by revision: a changed file's rows are replaced, a
/// deleted one's go.
fn index_files(inner: &Arc<NodeInner>, ix: &Index) -> Result<()> {
    let mut keep = HashSet::new();
    for e in inner.store.file_entries(None)? {
        if e.deleted || e.size > MAX_FILE || e.sha.is_empty() {
            continue;
        }
        let source = format!("f:{}:{}", e.project, e.path);
        keep.insert(source.clone());
        if ix.source(&source).1 == e.rev {
            continue;
        }
        let Ok(bytes) = crate::projfiles::read_project_blob(inner, &e.project, &e.sha) else {
            continue;
        };
        let docs = match std::str::from_utf8(&bytes) {
            Ok(text) => {
                let lines: Vec<&str> = text.lines().collect();
                lines
                    .chunks(FILE_LINES)
                    .enumerate()
                    .filter(|(_, c)| c.iter().any(|l| !l.trim().is_empty()))
                    .map(|(i, c)| Doc {
                        body: c.join("\n"),
                        title: e.path.clone(),
                        kind: "file",
                        project: e.project.clone(),
                        agent: e.by.clone(),
                        place: (i * FILE_LINES + 1).to_string(),
                        at: e.at,
                        extra: json!({ "path": e.path }),
                    })
                    .collect()
            }
            // Not text: findable by its path only.
            Err(_) => vec![Doc {
                body: e.path.clone(),
                title: e.path.clone(),
                kind: "file",
                project: e.project.clone(),
                agent: e.by.clone(),
                place: "1".into(),
                at: e.at,
                extra: json!({ "path": e.path }),
            }],
        };
        ix.put(&source, &docs, 0, &e.rev, true)?;
    }
    for s in ix.sources_like("f:") {
        if !keep.contains(&s) {
            ix.drop_source(&s)?;
        }
    }
    Ok(())
}

/// Bus messages since the last one indexed. Returns whether more remain.
fn index_messages(inner: &Arc<NodeInner>, ix: &Index) -> Result<bool> {
    const BATCH: i64 = 2000;
    let (pos, _) = ix.source("bus");
    let msgs = inner.store.messages_after(pos, BATCH)?;
    let Some(last) = msgs.last().map(|m| m.id) else {
        return Ok(false);
    };
    let docs: Vec<Doc> = msgs
        .iter()
        .filter(|m| !m.body.trim().is_empty())
        .map(|m| {
            let thread = m.thread.clone().unwrap_or_default();
            let project = thread
                .strip_prefix("project:")
                .or_else(|| thread.strip_prefix("board:"))
                .unwrap_or("")
                .to_owned();
            Doc {
                body: m.body.clone(),
                title: format!("@{} → {}", crate::addr::bare(&m.sender), m.to_display),
                kind: "message",
                project,
                agent: m.sender.clone(),
                place: m.uuid.clone(),
                at: m.created_at,
                extra: json!({ "thread": m.thread, "sender": m.sender, "recipient": m.recipient }),
            }
        })
        .collect();
    ix.put("bus", &docs, last, "", false)?;
    Ok(msgs.len() as i64 == BATCH)
}

/// One pass over everything this node holds. Returns whether work is left
/// (a large transcript read in chunks, a long bus backlog).
pub fn refresh(inner: &Arc<NodeInner>, ix: &Index) -> bool {
    let mut more = false;
    let mut seen = HashSet::new();
    for t in transcripts(inner) {
        seen.insert(format!("t:{}", t.path.display()));
        match index_transcript(inner, ix, &t) {
            Ok(m) => more |= m,
            Err(e) => tracing::debug!(path = %t.path.display(), err = %e, "transcript not indexed"),
        }
    }
    // A transcript no longer held (a replica dropped, a repo forgotten).
    for s in ix.sources_like("t:") {
        if !seen.contains(&s) {
            let _ = ix.drop_source(&s);
        }
    }
    if let Err(e) = index_projects(inner, ix) {
        tracing::debug!(err = %e, "projects not indexed");
    }
    if let Err(e) = index_files(inner, ix) {
        tracing::debug!(err = %e, "project files not indexed");
    }
    match index_messages(inner, ix) {
        Ok(m) => more |= m,
        Err(e) => tracing::debug!(err = %e, "messages not indexed"),
    }
    if !more && !ix.ready() {
        ix.ready.store(true, Ordering::Relaxed);
        tracing::info!(rows = ix.count(), "search index ready");
    }
    more
}

/// The index's loop: a pass at once (a first build runs pass after pass
/// until it catches up), then every 20 seconds.
pub fn spawn_loop(inner: Arc<NodeInner>) {
    tokio::spawn(async move {
        let Some(ix) = get(&inner) else { return };
        loop {
            let (i2, x2) = (inner.clone(), ix.clone());
            let more = tokio::task::spawn_blocking(move || refresh(&i2, &x2))
                .await
                .unwrap_or(false);
            let wait = if more { 1 } else { 20 };
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_words_are_quoted_and_the_last_is_a_prefix() {
        assert_eq!(
            fts_query("postgres decision").unwrap(),
            "\"postgres\" \"decision\"*"
        );
        assert_eq!(fts_query("w-a529 ").unwrap(), "\"w\" \"a529\"");
        assert_eq!(fts_query("AND OR \"x").unwrap(), "\"and\" \"or\" \"x\"");
        assert!(fts_query("  -- ").is_none());
    }

    #[test]
    fn rows_go_in_ranked_and_a_source_replaces() {
        let ix = Index::open_in_memory().unwrap();
        let d = |body: &str, kind: &'static str| Doc {
            body: body.into(),
            title: "t".into(),
            kind,
            project: "p1".into(),
            ..Default::default()
        };
        ix.put(
            "w:p1",
            &[d("Use Postgres for the ledger", "work")],
            0,
            "s1",
            true,
        )
        .unwrap();
        ix.put(
            "d:p1",
            &[d("We decided: Postgres, not SQLite", "decision")],
            0,
            "s2",
            true,
        )
        .unwrap();
        ix.put("bus", &[d("unrelated chatter", "message")], 7, "", false)
            .unwrap();
        let hits = ix.query("postgres", &[], None, None, 10);
        assert_eq!(hits.len(), 2);
        assert!(hits[0].snippet.contains('\u{1}'));
        assert_eq!(
            ix.query("postgres", &["decision".into()], None, None, 10)
                .len(),
            1
        );
        // Prefix on the last word.
        assert_eq!(ix.query("postg", &[], None, None, 10).len(), 2);
        // No row has every word: rows with any, ranked.
        let q = ix.query("why did we decide on postgres", &[], None, None, 10);
        assert_eq!(q.len(), 2);
        assert_eq!(q[0].kind, "decision");
        // Replacing a source drops its old rows.
        ix.put("w:p1", &[d("Use MySQL", "work")], 0, "s3", true)
            .unwrap();
        assert_eq!(ix.query("postgres", &[], None, None, 10).len(), 1);
        assert_eq!(ix.source("w:p1").1, "s3");
        assert_eq!(ix.source("bus").0, 7);
        ix.drop_source("d:p1").unwrap();
        assert!(ix.query("postgres", &[], None, None, 10).is_empty());
        assert_eq!(ix.count(), 2);
    }

    /// Scale check on real transcripts (not run by default):
    /// `ASPEN_INDEX_FILES=a.jsonl:b.jsonl cargo test -p aspen-node index_scale -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn index_scale() {
        let files = std::env::var("ASPEN_INDEX_FILES").expect("ASPEN_INDEX_FILES");
        let dir = std::env::temp_dir().join(format!("aspen-index-scale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ix = Index::open(&dir.join(FILE)).unwrap();
        let started = std::time::Instant::now();
        let mut bytes = 0u64;
        for f in files.split(':') {
            let text = std::fs::read_to_string(f).unwrap();
            bytes += text.len() as u64;
            // In chunks, as the loop reads them.
            let mut pos = 0usize;
            while pos < text.len() {
                let end = (pos + CHUNK as usize).min(text.len());
                let end = text[..end]
                    .rfind('\n')
                    .map(|e| e + 1)
                    .filter(|e| *e > pos)
                    .unwrap_or(text.len());
                let items = aspen_claude::transcript::rehydrate_text(&text[pos..end], false);
                let docs: Vec<Doc> = items
                    .iter()
                    .filter_map(|it| {
                        let body = item_text(it);
                        (!body.trim().is_empty()).then(|| Doc {
                            body,
                            kind: "transcript",
                            place: it.get("uuid").and_then(|u| u.as_str()).unwrap_or("").into(),
                            at: iso_epoch(it.get("timestamp")).unwrap_or(0.0),
                            ..Default::default()
                        })
                    })
                    .collect();
                ix.put(&format!("t:{f}"), &docs, end as i64, "", false)
                    .unwrap();
                pos = end;
            }
        }
        let built = started.elapsed();
        let size = std::fs::metadata(dir.join(FILE))
            .map(|m| m.len())
            .unwrap_or(0)
            + std::fs::metadata(dir.join("index.db-wal"))
                .map(|m| m.len())
                .unwrap_or(0);
        println!(
            "indexed {} MB in {:?}: {} rows, index {} MB",
            bytes >> 20,
            built,
            ix.count(),
            size >> 20
        );
        for q in [
            "goal active chip",
            "release",
            "why did we pick sqlite",
            "watchdog quiet notice",
            "zzqx",
        ] {
            let _ = ix.query(q, &[], None, None, 200); // warm
            let t = std::time::Instant::now();
            let n = ix.query(q, &[], None, None, 200).len();
            println!("{q:?}: {n} hits in {:?}", t.elapsed());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snippet_splits_at_the_match() {
        let h = Hit {
            kind: "work".into(),
            project: String::new(),
            agent: String::new(),
            place: String::new(),
            at: 0.0,
            extra: Value::Null,
            title: String::new(),
            snippet: "we chose \u{1}Postgres\u{2} for \u{1}it\u{2}".into(),
            rank: 0.0,
        };
        let s = h.snippet_json();
        assert_eq!(s["before"], "we chose ");
        assert_eq!(s["match"], "Postgres");
        assert_eq!(s["after"], " for it");
    }
}
