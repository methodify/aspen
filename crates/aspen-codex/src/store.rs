//! The Codex session store: rollouts on disk (PROPOSALS-HARNESSES.md §3.4,
//! CODEX_RUNTIME_REFERENCE.md §3). One JSONL per thread under
//! `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-<ts>-<thread>.jsonl`; every line
//! is `{timestamp, ordinal, type, payload}`. The first line is
//! `session_meta` (cwd, originator, forked_from_id); `event_msg` lines with
//! `item_completed` payloads carry the conversation in the app-server's
//! own item shapes (PascalCase types, snake_case fields); `token_count`
//! lines carry usage. Everything Aspen reads from a Codex session that is
//! not running comes from here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result};
use aspen_core::lines::Followed;
use serde_json::{json, Value};

use aspen_core::{Harness, ProjectDirs, SessionInfo, SessionOrigin, SessionStore};

/// `$CODEX_HOME`, else `~/.codex`.
pub fn codex_home() -> PathBuf {
    if let Ok(h) = std::env::var("CODEX_HOME") {
        if !h.trim().is_empty() {
            return PathBuf::from(h);
        }
    }
    let home = std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok())
        .unwrap_or_else(|| ".".into());
    PathBuf::from(home).join(".codex")
}

fn sessions_dir() -> PathBuf {
    codex_home().join("sessions")
}

/// What the first line of a rollout says.
#[derive(Debug, Clone)]
pub struct RolloutMeta {
    pub thread_id: String,
    pub cwd: PathBuf,
    pub originator: Option<String>,
    pub forked_from: Option<String>,
    pub timestamp: Option<String>,
    pub cli_version: Option<String>,
    /// A fork's inherited prefix: (parent thread id, exclusive end ordinal).
    pub history_base: Option<(String, u64)>,
    /// Set when the thread is one of Codex's own subagents (`spawn_agent`):
    /// not a session of its own, but background work of its parent.
    pub spawned_by: Option<SpawnedBy>,
}

/// A subagent thread's parent and name (`session_meta.source.subagent`).
#[derive(Debug, Clone)]
pub struct SpawnedBy {
    pub parent: String,
    pub nickname: Option<String>,
    pub path: Option<String>,
    pub role: Option<String>,
}

/// Every rollout file under the sessions tree, newest directory first.
pub fn rollout_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let root = sessions_dir();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
            {
                out.push(p);
            }
        }
    }
    out
}

/// The thread id a rollout file name ends with.
pub fn thread_id_of(path: &Path) -> Option<String> {
    let name = path.file_stem()?.to_str()?;
    // rollout-YYYY-MM-DDThh-mm-ss-<uuid>; the uuid is the last 36 chars.
    if name.len() > 36 {
        let id = &name[name.len() - 36..];
        if id.chars().filter(|c| *c == '-').count() == 4 {
            return Some(id.to_owned());
        }
    }
    None
}

pub fn read_meta(path: &Path) -> Option<RolloutMeta> {
    let file = std::fs::File::open(path).ok()?;
    let mut first = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(file), &mut first).ok()?;
    let v: Value = serde_json::from_str(first.trim()).ok()?;
    if v.get("type").and_then(|t| t.as_str()) != Some("session_meta") {
        return None;
    }
    let p = v.get("payload")?;
    let s = |k: &str| p.get(k).and_then(|x| x.as_str()).map(str::to_owned);
    Some(RolloutMeta {
        thread_id: s("id").or_else(|| thread_id_of(path))?,
        cwd: PathBuf::from(s("cwd").unwrap_or_default()),
        originator: s("originator"),
        forked_from: s("forked_from_id"),
        timestamp: s("timestamp"),
        cli_version: s("cli_version"),
        history_base: p.get("history_base").and_then(|h| {
            Some((
                h.get("thread_id")?.as_str()?.to_owned(),
                h.get("end_ordinal_exclusive")?.as_u64()?,
            ))
        }),
        spawned_by: p
            .pointer("/source/subagent/thread_spawn")
            .and_then(|t| {
                let s = |k: &str| t.get(k).and_then(|x| x.as_str()).map(str::to_owned);
                Some(SpawnedBy {
                    parent: s("parent_thread_id")?,
                    nickname: s("agent_nickname").or_else(|| s("nickname")),
                    path: s("agent_path"),
                    role: s("agent_role"),
                })
            })
            .or_else(|| {
                // Older rollouts name the parent at the top.
                (s("thread_source").as_deref() == Some("subagent")).then(|| SpawnedBy {
                    parent: s("parent_thread_id").unwrap_or_default(),
                    nickname: s("agent_nickname"),
                    path: s("agent_path"),
                    role: None,
                })
            }),
    })
}

/// (running, ended at, its task). Running while its last `task_started` has
/// no `task_complete` after it.
type SubagentState = (bool, Option<String>, Option<String>);

/// A subagent's state from its own rollout.
fn subagent_state(path: &Path) -> SubagentState {
    static READ: OnceLock<Followed<SubagentState>> = OnceLock::new();
    READ.get_or_init(|| Followed::new(256))
        .read(path, subagent_line, Clone::clone)
        .unwrap_or_default()
}

fn subagent_line((running, ended, task): &mut SubagentState, line: &str) {
    if let Ok(l) = serde_json::from_str::<Value>(line) {
        if l.get("type").and_then(|t| t.as_str()) != Some("event_msg") {
            return;
        }
        let p = &l["payload"];
        match p.get("type").and_then(|t| t.as_str()) {
            Some("task_started") => *running = true,
            Some("task_complete") | Some("turn_aborted") => {
                *running = false;
                *ended = l
                    .get("timestamp")
                    .and_then(|t| t.as_str())
                    .map(str::to_owned);
            }
            Some("item_completed")
                if task.is_none()
                    && p["item"].get("type").and_then(|t| t.as_str()) == Some("UserMessage") =>
            {
                let t = item_text(&p["item"]);
                if !t.trim().is_empty() {
                    *task = Some(t.trim().chars().take(300).collect());
                }
            }
            _ => {}
        }
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn modified_epoch(path: &Path) -> Option<f64> {
    std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
}

/// The rollout store, with a small (path, mtime) → meta cache so repeated
/// enumeration does not reread every first line.
#[derive(Default)]
pub struct CodexStore {
    meta_cache: Mutex<HashMap<PathBuf, (f64, RolloutMeta)>>,
    /// thread id → rollout path, rebuilt at most every few seconds (the
    /// tree walk is a directory scan per day; every store call needs it).
    index: Mutex<Option<(std::time::Instant, HashMap<String, PathBuf>)>>,
}

impl CodexStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn meta_cached(&self, path: &Path) -> Option<RolloutMeta> {
        let mtime = modified_epoch(path).unwrap_or(0.0);
        if let Some((t, m)) = self.meta_cache.lock().unwrap().get(path) {
            if *t == mtime {
                return Some(m.clone());
            }
        }
        let m = read_meta(path)?;
        self.meta_cache
            .lock()
            .unwrap()
            .insert(path.to_path_buf(), (mtime, m.clone()));
        Some(m)
    }

    fn index(&self, force: bool) -> HashMap<String, PathBuf> {
        let mut guard = self.index.lock().unwrap();
        if !force {
            if let Some((at, m)) = guard.as_ref() {
                if at.elapsed() < std::time::Duration::from_secs(5) {
                    return m.clone();
                }
            }
        }
        let m: HashMap<String, PathBuf> = rollout_files()
            .into_iter()
            .filter_map(|p| thread_id_of(&p).map(|id| (id, p)))
            .collect();
        *guard = Some((std::time::Instant::now(), m.clone()));
        m
    }

    /// The rollout file for a thread id, if any (indexed; a miss rescans
    /// once, so a thread started seconds ago is found).
    pub fn rollout_path(&self, thread_id: &str) -> Option<PathBuf> {
        if let Some(p) = self.index(false).get(thread_id) {
            return Some(p.clone());
        }
        self.index(true).get(thread_id).cloned()
    }

    fn rollouts_for(&self, repo: &Path) -> Vec<(PathBuf, RolloutMeta)> {
        rollout_files()
            .into_iter()
            .filter_map(|p| self.meta_cached(&p).map(|m| (p, m)))
            .filter(|(_, m)| same_dir(&m.cwd, repo))
            .collect()
    }

    /// The turn that holds an item (a message's `uuid` in the console), for
    /// a fork through it (PROPOSALS-2026-12-B §B-6).
    pub fn turn_of(&self, thread_id: &str, item_id: &str) -> Option<String> {
        let path = self.rollout_path(thread_id)?;
        let mut found = None;
        each_with_history(self, &path, |l| {
            if found.is_none() && l.pointer("/payload/item/id").is_some_and(|i| i == item_id) {
                found = l
                    .pointer("/payload/turn_id")
                    .and_then(|t| t.as_str())
                    .map(str::to_owned);
            }
        })
        .ok()?;
        found
    }

    /// The repo's sessions: its rollouts without Codex's own subagents.
    fn sessions_for(&self, repo: &Path) -> Vec<(PathBuf, RolloutMeta)> {
        self.rollouts_for(repo)
            .into_iter()
            .filter(|(_, m)| m.spawned_by.is_none())
            .collect()
    }

    /// A thread's subagents (PROPOSALS-2026-12-B §B-2) as ledger entries,
    /// shaped like Claude's (`aspen_claude::activity::Activity`). One
    /// started before `since` (the agent's current process) and still
    /// marked running is stopped: its process went with the old one.
    pub fn subagent_activities(&self, repo: &Path, sid: &str, since: Option<f64>) -> Vec<Value> {
        let mut out = Vec::new();
        for (path, meta) in self.rollouts_for(repo) {
            let Some(sp) = meta.spawned_by.as_ref().filter(|sp| sp.parent == sid) else {
                continue;
            };
            let (running, ended, task) = subagent_state(&path);
            let started = meta.timestamp.clone();
            let stale = running
                && since.is_some_and(|s| {
                    started
                        .as_deref()
                        .and_then(aspen_core::time::parse_iso)
                        .is_some_and(|t| t < s)
                });
            let status = if stale {
                "stopped"
            } else if running {
                "running"
            } else {
                "completed"
            };
            let name = sp
                .path
                .as_deref()
                .and_then(|p| p.rsplit('/').next())
                .filter(|n| !n.is_empty())
                .map(|n| n.replace('_', " "))
                .or_else(|| sp.nickname.clone())
                .unwrap_or_else(|| "subagent".into());
            out.push(json!({
                "id": meta.thread_id,
                "kind": "agent",
                "label": name,
                "tool_use_id": "",
                "started_at": started,
                "ended_at": if running && !stale { None } else { ended },
                "status": status,
                "detail": {
                    "agent_type": sp.role.clone().or_else(|| sp.nickname.clone()),
                    "nickname": sp.nickname,
                    "path": sp.path,
                    "prompt": task,
                },
                "has_transcript": true,
            }));
        }
        out.sort_by(|a, b| {
            a["started_at"]
                .as_str()
                .unwrap_or("")
                .cmp(b["started_at"].as_str().unwrap_or(""))
        });
        out
    }
}

/// Each line of a rollout with its inherited history: a fork's rollout
/// starts where the parent's `history_base` ends, so the parent's lines up
/// to that ordinal come first (and its own parent's before them).
pub fn each_with_history(store: &CodexStore, path: &Path, mut f: impl FnMut(&Value)) -> Result<()> {
    // The rollouts to read, the newest first, each with the ordinal its
    // own lines stop at.
    let mut chain = vec![(path.to_owned(), None)];
    while let Some((parent, end)) = store
        .meta_cached(&chain[chain.len() - 1].0)
        .filter(|_| chain.len() <= 9)
        .and_then(|m| m.history_base)
    {
        let Some(p) = store.rollout_path(&parent) else {
            break;
        };
        chain.push((p, Some(end)));
    }
    for (p, end) in chain.iter().rev() {
        each_rollout_line(p, |l| {
            let own = l.get("ordinal").and_then(|o| o.as_u64());
            if end.is_none_or(|end| own.is_none_or(|o| o < end)) {
                f(&l);
            }
        })?;
    }
    Ok(())
}

/// Each line of one rollout, in order.
fn each_rollout_line(path: &Path, f: impl FnMut(Value)) -> Result<()> {
    aspen_core::lines::each_json(path, f)
        .with_context(|| format!("reading rollout {}", path.display()))
}

/// A thread's title (its first message that isn't from the bus), and how
/// many messages it was sent.
fn asked(path: &Path) -> (Option<String>, usize) {
    static READ: OnceLock<Followed<(Option<String>, usize)>> = OnceLock::new();
    READ.get_or_init(|| Followed::new(256))
        .read(
            path,
            |(title, n), l| {
                let Ok(l) = serde_json::from_str::<Value>(l) else {
                    return;
                };
                let p = &l["payload"];
                if l["type"] != "event_msg"
                    || p["type"] != "item_completed"
                    || p["item"]["type"] != "UserMessage"
                {
                    return;
                }
                *n += 1;
                if title.is_none() {
                    let t = item_text(&p["item"]);
                    if !t.trim_start().starts_with("[aspen bus]") {
                        *title = Some(t.lines().next().unwrap_or("").chars().take(80).collect());
                    }
                }
            },
            Clone::clone,
        )
        .unwrap_or_default()
}

fn item_text(item: &Value) -> String {
    item.get("content")
        .and_then(|c| c.as_array())
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn command_string(item: &Value) -> String {
    match item.get("command") {
        Some(Value::Array(parts)) => {
            // ["/bin/bash","-lc","echo x"] → the script; else joined.
            if parts.len() == 3 && parts[1].as_str() == Some("-lc") {
                parts[2].as_str().unwrap_or("").to_owned()
            } else {
                parts
                    .iter()
                    .filter_map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            }
        }
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

/// Folds a rollout into the console's rehydrated item shape (the same one
/// the Claude store produces: `{role, text, tools[], usage, timestamp, uuid}`).
#[derive(Default)]
struct History {
    items: Vec<Value>,
    model: Option<String>,
}

impl History {
    /// The items of one rollout file.
    fn of(path: &Path) -> Result<Vec<Value>> {
        let mut h = Self::default();
        each_rollout_line(path, |l| h.line(&l))?;
        Ok(h.items)
    }

    fn line(&mut self, line: &Value) {
        let Self { items, model } = self;
        let ts = line
            .get("timestamp")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_owned();
        let ty = line.get("type").and_then(|t| t.as_str()).unwrap_or("");
        let payload = line.get("payload").cloned().unwrap_or(Value::Null);
        // A compaction (PROPOSALS-2026-10-Q.md Q-1): the rollout's
        // `compacted` record carries the summary; the `context_compacted`
        // event may come with it. One item either way.
        let compaction = |items: &mut Vec<Value>, summary: Option<&str>| {
            if let Some(last) = items.last_mut() {
                if last.get("role").and_then(|r| r.as_str()) == Some("compaction") {
                    if let (Some(sm), true) = (summary, last["summary"].is_null()) {
                        last["summary"] = json!(sm.chars().take(16 * 1024).collect::<String>());
                    }
                    return;
                }
            }
            items.push(json!({
                "role": "compaction",
                "uuid": format!("compaction-{ts}"),
                "timestamp": ts,
                "trigger": Value::Null,
                "pre_tokens": Value::Null,
                "post_tokens": Value::Null,
                "summary": summary.map(|s| s.chars().take(16 * 1024).collect::<String>()),
            }));
        };
        match ty {
            "compacted" => {
                compaction(items, payload.get("message").and_then(|m| m.as_str()));
            }
            "turn_context" => {
                if let Some(m) = payload.get("model").and_then(|m| m.as_str()) {
                    *model = Some(m.to_owned());
                }
            }
            "event_msg" => {
                let pt = payload.get("type").and_then(|t| t.as_str()).unwrap_or("");
                if pt == "context_compacted" {
                    compaction(items, None);
                    return;
                }
                match pt {
                    "item_completed" => {
                        let item = payload.get("item").cloned().unwrap_or(Value::Null);
                        let it = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
                        let id = item
                            .get("id")
                            .and_then(|i| i.as_str())
                            .unwrap_or("")
                            .to_owned();
                        match it {
                            "UserMessage" => {
                                let text = item_text(&item);
                                let is_bus = text.trim_start().starts_with("[aspen bus]");
                                items.push(json!({
                                    "role": "user", "bus": is_bus, "text": text,
                                    "images": [], "uuid": id, "timestamp": ts,
                                }));
                            }
                            "AgentMessage" => {
                                let text = item_text(&item);
                                items.push(json!({
                                    "role": "assistant", "text": text, "tools": [],
                                    "uuid": id, "timestamp": ts, "usage": null, "model": model,
                                }));
                            }
                            "Reasoning" | "ContextCompaction" | "Extension" | "Sleep" => {}
                            _ => {
                                // A tool-shaped item: attach to the open assistant
                                // bubble (or open one for it).
                                let (name, input, result, is_error) = tool_from_item(it, &item);
                                let tool = json!({
                                    "id": id, "name": name, "input": input,
                                    "result": result, "is_error": is_error,
                                });
                                let attach = items.last().is_some_and(|l| {
                                    l.get("role").and_then(|r| r.as_str()) == Some("assistant")
                                });
                                if attach {
                                    if let Some(arr) =
                                        items.last_mut().and_then(|l| l["tools"].as_array_mut())
                                    {
                                        arr.push(tool);
                                    }
                                } else {
                                    items.push(json!({
                                        "role": "assistant", "text": "", "tools": [tool],
                                        "uuid": id, "timestamp": ts, "usage": null, "model": model,
                                    }));
                                }
                            }
                        }
                    }
                    // A turn that ended in an error leaves no agent message —
                    // only this. Without it the history showed a question
                    // Codex never answered (a sign-in failure, say).
                    "task_complete" | "turn_aborted" => {
                        if let Some(msg) = payload
                            .get("error")
                            .and_then(|e| e.get("message"))
                            .and_then(|m| m.as_str())
                        {
                            items.push(json!({
                                "role": "assistant", "text": format!("⚠ Codex: {msg}"), "tools": [],
                                "uuid": format!("err-{}", payload.get("turn_id").and_then(|t| t.as_str()).unwrap_or(&ts)),
                                "timestamp": ts, "usage": null, "model": model, "error": true,
                            }));
                        }
                    }
                    "token_count" => {
                        if let Some(last) =
                            payload.get("info").and_then(|i| i.get("last_token_usage"))
                        {
                            let n = |k: &str| last.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
                            let usage = json!({
                                "input": n("input_tokens"), "output": n("output_tokens"),
                                "cache_read": n("cached_input_tokens"), "cache_create": n("cache_write_input_tokens"),
                            });
                            if let Some(l) = items.iter_mut().rev().find(|l| {
                                l.get("role").and_then(|r| r.as_str()) == Some("assistant")
                            }) {
                                l["usage"] = usage;
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// A rollout item as a tool card: (name, input, result, is_error).
fn tool_from_item(it: &str, item: &Value) -> (String, Value, Value, bool) {
    let status = item.get("status").and_then(|s| s.as_str()).unwrap_or("");
    let is_error = matches!(status, "failed" | "declined");
    match it {
        "CommandExecution" => {
            let cmd = command_string(item);
            let out = item
                .get("formatted_output")
                .or_else(|| item.get("aggregated_output"))
                .and_then(|o| o.as_str())
                .unwrap_or("")
                .to_owned();
            let exit = item.get("exit_code").and_then(|e| e.as_i64());
            let result = match (status, exit) {
                ("declined", _) => "declined".to_owned(),
                (_, Some(c)) if c != 0 => format!("{out}\n(exit code {c})"),
                _ => out,
            };
            (
                "commandExecution".into(),
                json!({ "command": cmd, "cwd": item.get("cwd") }),
                Value::String(result),
                is_error || exit.is_some_and(|c| c != 0),
            )
        }
        "FileChange" => {
            let changes: Vec<Value> = item
                .get("changes")
                .and_then(|c| c.as_object())
                .map(|m| {
                    m.iter()
                        .map(|(path, ch)| {
                            json!({
                                "path": path,
                                "kind": ch.get("type"),
                                "diff": ch.get("unified_diff").or_else(|| ch.get("content")).cloned().unwrap_or(Value::Null),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let out = item
                .get("stdout")
                .and_then(|o| o.as_str())
                .unwrap_or("")
                .to_owned();
            (
                "fileChange".into(),
                json!({ "changes": changes }),
                Value::String(out),
                is_error,
            )
        }
        "McpToolCall" => {
            let server = item.get("server").and_then(|s| s.as_str()).unwrap_or("mcp");
            let tool = item.get("tool").and_then(|s| s.as_str()).unwrap_or("tool");
            let result = item
                .get("result")
                .map(|r| serde_json::to_string_pretty(r).unwrap_or_default())
                .or_else(|| {
                    item.get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|m| m.as_str())
                        .map(str::to_owned)
                })
                .unwrap_or_default();
            (
                format!("mcp__{server}__{tool}"),
                item.get("arguments").cloned().unwrap_or(json!({})),
                Value::String(result),
                is_error || item.get("error").is_some_and(|e| !e.is_null()),
            )
        }
        "WebSearch" => (
            "webSearch".into(),
            json!({ "query": item.get("query") }),
            Value::Null,
            false,
        ),
        other => (lower_camel(other), item.clone(), Value::Null, is_error),
    }
}

fn lower_camel(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Usage folded from `token_count` lines, in the console's SessionUsage shape.
fn usage_of(thread_id: &str, each: impl FnOnce(&mut dyn FnMut(&Value))) -> Value {
    let mut input = 0u64;
    let mut output = 0u64;
    let mut cache_read = 0u64;
    let mut cache_create = 0u64;
    let mut calls = 0u64;
    let mut turns = 0u64;
    let mut model = String::from("codex");
    let mut first_ts: Option<String> = None;
    let mut last_ts: Option<String> = None;
    each(&mut |line: &Value| {
        let ts = line
            .get("timestamp")
            .and_then(|t| t.as_str())
            .map(str::to_owned);
        if first_ts.is_none() {
            first_ts = ts.clone();
        }
        last_ts = ts.or(last_ts.take());
        let payload = line.get("payload").cloned().unwrap_or(Value::Null);
        match line.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "turn_context" => {
                if let Some(m) = payload.get("model").and_then(|m| m.as_str()) {
                    model = m.to_owned();
                }
            }
            "event_msg" => match payload.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                "task_started" => turns += 1,
                "token_count" => {
                    if let Some(last) = payload.get("info").and_then(|i| i.get("last_token_usage"))
                    {
                        let n = |k: &str| last.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
                        input += n("input_tokens");
                        output += n("output_tokens");
                        cache_read += n("cached_input_tokens");
                        cache_create += n("cache_write_input_tokens");
                        calls += 1;
                    }
                }
                _ => {}
            },
            _ => {}
        }
    });
    let per = json!({
        "input": input, "output": output, "cache_read": cache_read, "cache_create": cache_create,
        "calls": calls, "cost_usd": null,
    });
    json!({
        "session_id": thread_id,
        "models": { model: per },
        "total": per,
        "turns": turns,
        "cost_usd": null,
        "subagents": 0,
        "subagent_tokens": 0,
        "first_ts": first_ts,
        "last_ts": last_ts,
        "lines_added": null,
        "lines_removed": null,
    })
}

impl SessionStore for CodexStore {
    fn harness(&self) -> Harness {
        Harness::Codex
    }
    fn exists(&self, _repo: &Path, sid: &str) -> bool {
        self.rollout_path(sid).is_some()
    }
    fn modified(&self, _repo: &Path, sid: &str) -> Option<f64> {
        self.rollout_path(sid).and_then(|p| modified_epoch(&p))
    }
    fn enumerate(&self, repo: &Path) -> Result<Vec<SessionInfo>> {
        let mut out = Vec::new();
        for (path, meta) in self.sessions_for(repo) {
            let (title, user_messages) = asked(&path);
            out.push(SessionInfo {
                session_id: meta.thread_id.clone(),
                title: title.filter(|t| !t.is_empty()),
                entrypoint: meta.originator.clone(),
                modified_epoch: modified_epoch(&path).unwrap_or(0.0),
                user_messages,
                harness: Harness::Codex,
            });
        }
        out.sort_by(|a, b| b.modified_epoch.total_cmp(&a.modified_epoch));
        Ok(out)
    }
    fn rehydrate(&self, _repo: &Path, sid: &str) -> Result<Vec<Value>> {
        let path = self
            .rollout_path(sid)
            .with_context(|| format!("no rollout for thread {sid}"))?;
        let mut h = History::default();
        each_with_history(self, &path, |l| h.line(l))?;
        Ok(h.items)
    }
    fn rehydrate_after(&self, repo: &Path, sid: &str, after: &str) -> Result<(Vec<Value>, bool)> {
        let items = self.rehydrate(repo, sid)?;
        let idx = items.iter().position(|i| {
            i.get("role").and_then(|r| r.as_str()) == Some("user")
                && i.get("uuid").and_then(|u| u.as_str()) == Some(after)
        });
        match idx {
            Some(i) => Ok((items[i + 1..].to_vec(), true)),
            None => Ok((items, false)),
        }
    }
    fn rehydrate_file(&self, path: &Path) -> Result<Vec<Value>> {
        History::of(path)
    }
    fn rehydrate_slice(&self, _path: &Path, text: &str) -> Option<Vec<Value>> {
        let mut h = History::default();
        text.lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .for_each(|l| h.line(&l));
        Some(h.items)
    }
    fn origin(&self, _repo: &Path, sid: &str) -> Option<SessionOrigin> {
        let path = self.rollout_path(sid)?;
        let meta = self.meta_cached(&path)?;
        let mut first_ref = None;
        aspen_core::lines::until(&path, |l| {
            first_ref = serde_json::from_str::<Value>(l).ok().and_then(|l| {
                let p = l.get("payload")?;
                (l.get("type")? == "event_msg"
                    && p.get("type")? == "item_completed"
                    && p["item"].get("type")? == "UserMessage")
                    .then(|| p["item"].get("id")?.as_str().map(str::to_owned))?
            });
            first_ref.is_none()
        })
        .ok()?;
        let last_ts = aspen_core::lines::newest(&path, |l| {
            serde_json::from_str::<Value>(l)
                .ok()?
                .get("timestamp")?
                .as_str()
                .and_then(aspen_core::time::parse_iso)
        });
        Some(SessionOrigin {
            forked_from: meta.forked_from.map(|p| (p, None)),
            first_ref,
            last_entrypoint: meta.originator,
            last_ts,
        })
    }
    fn files(&self, _repo: &Path, sid: &str) -> Vec<(String, PathBuf)> {
        let mut out = Vec::new();
        let mut next = Some(sid.to_owned());
        let mut seen = 0;
        while let Some(id) = next.take() {
            let Some(path) = self.rollout_path(&id) else {
                break;
            };
            let rel = path
                .strip_prefix(codex_home())
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| {
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                });
            out.push((rel, path.clone()));
            // A fork carries its parent's rollout too (the history base).
            next = self
                .meta_cached(&path)
                .and_then(|m| m.history_base)
                .map(|(p, _)| p);
            seen += 1;
            if seen > 8 {
                break;
            }
        }
        out
    }
    fn main_path(&self, _repo: &Path, sid: &str) -> PathBuf {
        self.rollout_path(sid)
            .unwrap_or_else(|| sessions_dir().join(format!("rollout-{sid}.jsonl")))
    }
    fn usage(&self, _repo: &Path, sid: &str) -> Value {
        let Some(path) = self.rollout_path(sid) else {
            return Value::Null;
        };
        let mut read = Ok(());
        let usage = usage_of(sid, |f| read = each_with_history(self, &path, f));
        read.map_or(Value::Null, |()| usage)
    }
    fn activities(&self, repo: &Path, sid: &str, since: Option<f64>) -> Vec<Value> {
        self.subagent_activities(repo, sid, since)
    }
    fn subagent(&self, _repo: &Path, sid: &str, agent_id: &str) -> Result<Vec<Value>> {
        // A Codex subagent is a thread of its own: its rollout, when it is
        // this session's.
        let path = self
            .rollout_path(agent_id)
            .with_context(|| format!("no rollout for subagent {agent_id}"))?;
        match self.meta_cached(&path).and_then(|m| m.spawned_by) {
            Some(sp) if sp.parent == sid => History::of(&path),
            _ => anyhow::bail!("{agent_id} is not a subagent of this session"),
        }
    }
    fn project_dirs(&self, _repo: &Path) -> ProjectDirs {
        let home = codex_home();
        ProjectDirs {
            project_dir: None,
            memory_dir: None,
            artifact_roots: vec![home.join("sessions")],
            encoded: None,
            home: Some(home),
        }
    }
    fn discover_repos(&self) -> Vec<(PathBuf, usize)> {
        let mut by_cwd: HashMap<PathBuf, usize> = HashMap::new();
        for p in rollout_files() {
            if let Some(m) = self.meta_cached(&p).filter(|m| m.spawned_by.is_none()) {
                if m.cwd.is_dir() {
                    *by_cwd.entry(m.cwd).or_default() += 1;
                }
            }
        }
        by_cwd.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_codex_compaction_is_one_item_with_its_summary() {
        let lines = vec![
            json!({"timestamp":"t1","type":"compacted","payload":{"message":"what happened so far"}}),
            json!({"timestamp":"t1","type":"event_msg","payload":{"type":"context_compacted"}}),
        ];
        let items = rehydrate_lines(&lines);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["role"], "compaction");
        assert_eq!(items[0]["summary"], "what happened so far");
    }

    use super::*;

    fn rehydrate_lines(lines: &[Value]) -> Vec<Value> {
        let mut h = History::default();
        lines.iter().for_each(|l| h.line(l));
        h.items
    }

    #[test]
    fn a_subagent_rollout_names_its_parent_and_says_when_it_is_done() {
        // Line shapes from a real `spawn_agent` run (codex-cli 0.153.4).
        let t = tempfile::tempdir().unwrap();
        let p = t
            .path()
            .join("rollout-2026-12-07T10-38-40-01a251cd-06bf-7df3-b72c-ded05105cee4.jsonl");
        let meta = json!({"timestamp":"2026-12-07T18:38:40.838Z","type":"session_meta","payload":{
            "id":"01a251cd-06bf-7df3-b72c-ded05105cee4","forked_from_id":"P","parent_thread_id":"P",
            "timestamp":"2026-12-07T18:38:40.835Z","cwd":"/r","originator":"codex_exec",
            "source":{"subagent":{"thread_spawn":{"parent_thread_id":"P","depth":1,"agent_path":"/root/sleep_command","agent_nickname":"Plato","agent_role":null}}},
            "thread_source":"subagent"}});
        let started = json!({"timestamp":"2026-12-07T18:38:41Z","type":"event_msg","payload":{"type":"task_started","turn_id":"t1"}});
        let asked = json!({"timestamp":"2026-12-07T18:38:41Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"u1","content":[{"type":"text","text":"run sleep 20"}]}}});
        let done = json!({"timestamp":"2026-12-07T18:39:02Z","type":"event_msg","payload":{"type":"task_complete","turn_id":"t1"}});
        let write = |lines: &[&Value]| {
            let text: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
            std::fs::write(&p, text.join("\n") + "\n").unwrap();
        };
        write(&[&meta, &started, &asked]);
        let m = read_meta(&p).unwrap();
        let sp = m.spawned_by.unwrap();
        assert_eq!(sp.parent, "P");
        assert_eq!(sp.nickname.as_deref(), Some("Plato"));
        assert_eq!(sp.path.as_deref(), Some("/root/sleep_command"));
        let (running, ended, task) = subagent_state(&p);
        assert!(running);
        assert!(ended.is_none());
        assert_eq!(task.as_deref(), Some("run sleep 20"));
        write(&[&meta, &started, &asked, &done]);
        let (running, ended, _) = subagent_state(&p);
        assert!(!running);
        assert_eq!(ended.as_deref(), Some("2026-12-07T18:39:02Z"));
    }

    #[test]
    fn epoch_parse() {
        let e = aspen_core::time::parse_iso("2026-09-07T21:50:34.330Z").unwrap();
        assert!((e - 1788817834.33).abs() < 0.01, "{e}");
    }

    #[test]
    fn thread_id_from_name() {
        let p =
            Path::new("/x/rollout-2026-09-07T14-50-31-01a07dd9-f5a1-7810-8a13-d723094e2739.jsonl");
        assert_eq!(
            thread_id_of(p).as_deref(),
            Some("01a07dd9-f5a1-7810-8a13-d723094e2739")
        );
    }

    #[test]
    fn rehydrates_items() {
        let lines: Vec<Value> = vec![
            json!({"timestamp":"t0","type":"turn_context","payload":{"model":"gpt-6"}}),
            json!({"timestamp":"t1","type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"u1","content":[{"type":"text","text":"hi"}]}}}),
            json!({"timestamp":"t2","type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","id":"a1","content":[{"type":"Text","text":"running"}]}}}),
            json!({"timestamp":"t3","type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","id":"e1","command":["/bin/bash","-lc","echo x"],"status":"completed","aggregated_output":"x\n","exit_code":0}}}),
            json!({"timestamp":"t4","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":10,"output_tokens":2,"cached_input_tokens":4,"cache_write_input_tokens":0}}}}),
        ];
        let items = rehydrate_lines(&lines);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["role"], "user");
        assert_eq!(items[1]["tools"][0]["input"]["command"], "echo x");
        assert_eq!(items[1]["usage"]["input"], 10);
        assert_eq!(items[1]["model"], "gpt-6");
        let u = usage_of("th", |f| lines.iter().for_each(f));
        assert_eq!(u["total"]["input"], 10);
    }

    #[test]
    fn a_failed_turn_shows_its_error() {
        let lines = vec![
            json!({"timestamp":"t1","type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"u1","content":[{"type":"text","text":"hi"}]}}}),
            json!({"timestamp":"t2","type":"event_msg","payload":{"type":"task_complete","turn_id":"tr1","last_agent_message":null,"error":{"message":"sign in again"}}}),
        ];
        let items = rehydrate_lines(&lines);
        assert_eq!(items.len(), 2);
        assert_eq!(items[1]["role"], "assistant");
        assert!(items[1]["text"].as_str().unwrap().contains("sign in again"));
    }
}
