//! Sessions on disk (reference §10): the runtime writes the same JSONL
//! transcripts headless as interactive, at
//! `~/.claude/projects/<slug>/<session-id>.jsonl`. The filesystem is the
//! source of truth for what sessions exist — never an app registry — and
//! rehydration parses the JSONL into displayable turns: full fidelity for
//! text, honest degradation for tool traffic.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result};
use aspen_core::lines::Followed;
use serde_json::{json, Value};

/// Slug derivation (reference §10.1): the project path exactly as the CLI
/// saw its cwd, every non-alphanumeric character → `-`. (The >200-char
/// wyhash suffix and NFC edge cases are unimplemented; fall back to prefix
/// matching if they ever bite.)
pub fn project_slug(project_path: &Path) -> String {
    project_path
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

pub fn claude_home() -> PathBuf {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".claude")
}

pub fn transcript_path(project_path: &Path, session_id: &str) -> PathBuf {
    let dir = claude_home()
        .join("projects")
        .join(project_slug(project_path));
    // A session id names one file in the project dir. One that is not a
    // plain name (`../other-project/<id>`, an absolute path) came from a
    // peer or the API and must not reach the filesystem: it becomes a
    // name with a NUL, which every file operation refuses. (A peer read
    // another repo's transcripts through session_preview; the 2026-10
    // quality pass.)
    if !aspen_core::paths::safe_id(session_id) {
        return dir.join("\0invalid-session-id.jsonl");
    }
    dir.join(format!("{session_id}.jsonl"))
}

/// Whether the runtime will wake this session by itself: a wake-up that is
/// still to come (`ScheduleWakeup`), or a scheduled prompt (`CronCreate`)
/// that nobody deleted. Both end with the process, so only what was asked
/// since `since` counts.
pub fn wakes_itself(project_path: &Path, session_id: &str, since: f64, now: f64) -> bool {
    static READ: OnceLock<Followed<Vec<(f64, Wake)>>> = OnceLock::new();
    READ.get_or_init(|| Followed::new(64))
        .read(
            &transcript_path(project_path, session_id),
            wake_line,
            |asked| wakes(asked, since, now),
        )
        .unwrap_or(false)
}

/// What a session asked of the runtime's own clock.
enum Wake {
    Schedule,
    Unschedule,
    /// A wake-up at this time; `None` stops the one to come.
    At(Option<f64>),
}

/// Adds what one transcript line asks for, and when it asked.
fn wake_line(asked: &mut Vec<(f64, Wake)>, l: &str) {
    if !l.contains("ScheduleWakeup") && !l.contains("\"Cron") {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(l) else {
        return;
    };
    let Some(at) = v["timestamp"]
        .as_str()
        .and_then(aspen_core::time::parse_iso)
    else {
        return;
    };
    for b in v["message"]["content"].as_array().into_iter().flatten() {
        if b["type"] != "tool_use" {
            continue;
        }
        let wake = match b["name"].as_str() {
            Some("CronCreate") => Wake::Schedule,
            Some("CronDelete") => Wake::Unschedule,
            Some("ScheduleWakeup") => Wake::At((b["input"]["stop"] != true).then(|| {
                // The runtime keeps the delay between these.
                at + b["input"]["delaySeconds"]
                    .as_f64()
                    .unwrap_or(3600.0)
                    .clamp(60.0, 3600.0)
            })),
            _ => continue,
        };
        asked.push((at, wake));
    }
}

fn wakes(asked: &[(f64, Wake)], since: f64, now: f64) -> bool {
    let mut schedules = 0i64;
    let mut wake_at = None::<f64>;
    for (_, w) in asked.iter().filter(|(at, _)| *at >= since) {
        match w {
            Wake::Schedule => schedules += 1,
            Wake::Unschedule => schedules -= 1,
            Wake::At(t) => wake_at = *t,
        }
    }
    // A minute more: a wake-up can come a little late.
    schedules > 0 || wake_at.is_some_and(|t| t + 60.0 > now)
}

#[cfg(test)]
mod wake_tests {
    use super::{wake_line, wakes};

    fn line(at: &str, name: &str, input: &str) -> String {
        format!(
            r#"{{"timestamp":"{at}","message":{{"content":[{{"type":"tool_use","name":"{name}","input":{input}}}]}}}}"#
        )
    }

    #[test]
    fn a_wake_up_or_a_schedule_still_to_come() {
        let t0 = aspen_core::time::parse_iso("2026-12-24T10:00:00Z").unwrap();
        let on = |ls: &[String], since: f64, now: f64| {
            let mut asked = Vec::new();
            ls.iter().for_each(|l| wake_line(&mut asked, l));
            wakes(&asked, since, now)
        };
        let wake = line(
            "2026-12-24T10:00:00Z",
            "ScheduleWakeup",
            r#"{"delaySeconds":600}"#,
        );
        assert!(on(std::slice::from_ref(&wake), t0, t0 + 500.0));
        assert!(!on(std::slice::from_ref(&wake), t0, t0 + 700.0));
        // Asked of an earlier process.
        assert!(!on(std::slice::from_ref(&wake), t0 + 1.0, t0 + 500.0));
        let stop = line("2026-12-24T10:01:00Z", "ScheduleWakeup", r#"{"stop":true}"#);
        assert!(!on(&[wake, stop], t0, t0 + 100.0));
        let cron = line(
            "2026-12-24T10:00:00Z",
            "CronCreate",
            r#"{"cron":"7 * * * *"}"#,
        );
        assert!(on(std::slice::from_ref(&cron), t0, t0 + 9000.0));
        let gone = line("2026-12-24T10:02:00Z", "CronDelete", r#"{"id":"x"}"#);
        assert!(!on(&[cron, gone], t0, t0 + 9000.0));
        assert!(!on(&["mentions ScheduleWakeup".into()], t0, t0));
    }
}

/// One session discovered on disk.
#[derive(Debug, Clone)]
pub struct SessionInfo {
    pub session_id: String,
    pub title: Option<String>,
    pub entrypoint: Option<String>,
    pub modified_epoch: f64,
    pub user_messages: usize,
}

/// Scan results memoized per transcript, keyed by (mtime, size). Transcripts
/// are append-only and can be hundreds of MB across a machine; the Library
/// polls this, so an unchanged file must cost a stat(), not a read.
type ScanKey = (std::time::SystemTime, u64);
type Scanned = (Option<String>, Option<String>, usize);
static SCAN_CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, (ScanKey, Scanned)>>> =
    std::sync::OnceLock::new();

fn scan_transcript_cached(path: &Path, meta: &std::fs::Metadata) -> Scanned {
    let key: ScanKey = (meta.modified().unwrap_or(std::time::UNIX_EPOCH), meta.len());
    let cache = SCAN_CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Some((k, v)) = cache.lock().unwrap().get(path) {
        if *k == key {
            return v.clone();
        }
    }
    let scanned = scan_transcript(path);
    cache
        .lock()
        .unwrap()
        .insert(path.to_path_buf(), (key, scanned.clone()));
    scanned
}

/// Enumerate a project's sessions from disk, newest first. A session with
/// zero real user messages is a warm spawn — callers may hide it.
pub fn enumerate_sessions(project_path: &Path) -> Result<Vec<SessionInfo>> {
    let dir = claude_home()
        .join("projects")
        .join(project_slug(project_path));
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return Ok(out), // no sessions yet
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if uuid::Uuid::parse_str(stem).is_err() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let (title, entrypoint, user_messages) = scan_transcript_cached(&path, &meta);
        out.push(SessionInfo {
            session_id: stem.to_owned(),
            title,
            entrypoint,
            modified_epoch: modified,
            user_messages,
        });
    }
    out.sort_by(|a, b| b.modified_epoch.total_cmp(&a.modified_epoch));
    Ok(out)
}

/// Title chain (custom-title → ai-title → first real user message), the
/// entrypoint stamp, and a count of real user messages.
fn scan_transcript(path: &Path) -> Scanned {
    static READ: OnceLock<Followed<Scan>> = OnceLock::new();
    READ.get_or_init(|| Followed::new(256))
        .read(path, Scan::line, |s| {
            let title = s
                .custom
                .as_ref()
                .or(s.ai.as_ref())
                .or(s.first_words.as_ref())
                .or(s.first_user.as_ref());
            (title.cloned(), s.entrypoint.clone(), s.user_count)
        })
        .unwrap_or_default()
}

#[derive(Default)]
struct Scan {
    custom: Option<String>,
    ai: Option<String>,
    /// The first thing the operator wrote, without the bus messages that
    /// came in the same line.
    first_words: Option<String>,
    first_user: Option<String>,
    entrypoint: Option<String>,
    user_count: usize,
}

impl Scan {
    fn line(&mut self, line: &str) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        match v.get("type").and_then(|t| t.as_str()) {
            Some("custom-title") => {
                self.custom = str_field(&v, "customTitle").or(self.custom.take())
            }
            Some("ai-title") => self.ai = str_field(&v, "aiTitle").or(self.ai.take()),
            Some("user") => {
                if self.entrypoint.is_none() {
                    self.entrypoint = str_field(&v, "entrypoint");
                }
                if is_real_user_line(&v) {
                    self.user_count += 1;
                    if self.first_words.is_none() {
                        let text = extract_text(&v).unwrap_or_default();
                        let cut = |t: String| t.chars().take(80).collect::<String>();
                        self.first_words = aspen_core::bus::own_words(&text).map(cut);
                        if self.first_user.is_none() {
                            self.first_user = Some(cut(text));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(str::to_owned)
        .filter(|s| !s.is_empty())
}

fn is_real_user_line(v: &Value) -> bool {
    is_real_user_line_in(v, false)
}

/// `sidechain_file`: the file itself is a subagent's, whose every line is
/// a sidechain — those are its real lines.
fn is_real_user_line_in(v: &Value, sidechain_file: bool) -> bool {
    if v.get("isMeta").and_then(|b| b.as_bool()) == Some(true)
        || v.get("isCompactSummary").and_then(|b| b.as_bool()) == Some(true)
        || (!sidechain_file && v.get("isSidechain").and_then(|b| b.as_bool()) == Some(true))
    {
        return false;
    }
    match extract_text(v) {
        None => false,
        Some(t) => {
            let t = t.trim_start();
            // Harness-injected wrappers are not things the user typed.
            !(t.starts_with("<command-name>")
                || t.starts_with("<local-command")
                || t.starts_with("<system-reminder>")
                || t.starts_with("[Request interrupted"))
        }
    }
}

fn extract_text(v: &Value) -> Option<String> {
    let content = v.get("message")?.get("content")?;
    if let Some(s) = content.as_str() {
        return Some(s.to_owned());
    }
    let blocks = content.as_array()?;
    let mut out = String::new();
    for b in blocks {
        if b.get("type").and_then(|t| t.as_str()) == Some("text") {
            if let Some(t) = b.get("text").and_then(|t| t.as_str()) {
                if !out.is_empty() {
                    out.push_str("\n\n");
                }
                out.push_str(t);
            }
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Per-item cap on tool inputs and results carried by rehydration: enough
/// to open a card and read what happened, small enough that a long
/// session's history stays a quick fetch. Larger values are cut and marked.
pub const REHYDRATE_TOOL_CAP: usize = 16 * 1024;
/// Per-message cap on pasted images carried by rehydration (base64 bytes).
pub const REHYDRATE_IMAGE_CAP: usize = 3 * 1024 * 1024;

/// What a line's thinking blocks say. Most are saved empty; the rest are
/// mostly short notes on what the agent found and does next.
fn thinking_of(v: &Value) -> Option<String> {
    let said: Vec<&str> = v
        .get("message")?
        .get("content")?
        .as_array()?
        .iter()
        .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("thinking"))
        .filter_map(|b| b.get("thinking").and_then(|t| t.as_str()))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    (!said.is_empty()).then(|| cap_text(&said.join("\n\n"), REHYDRATE_TOOL_CAP))
}

fn cap_text(s: &str, cap: usize) -> String {
    if s.len() <= cap {
        return s.to_owned();
    }
    let mut end = cap;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… (truncated, {} more bytes)", &s[..end], s.len() - end)
}

/// Cut long string leaves of a tool input so the structure survives for
/// the per-tool renderers while the payload stays bounded.
fn cap_value(v: &Value, cap: usize) -> Value {
    match v {
        Value::String(s) => Value::String(cap_text(s, cap)),
        Value::Array(a) => Value::Array(a.iter().map(|x| cap_value(x, cap)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), cap_value(x, cap)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The text of a tool_result block: a string, or the text blocks joined.
fn tool_result_text(b: &Value) -> String {
    match b.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|x| {
                if x.get("type").and_then(|t| t.as_str()) == Some("text") {
                    x.get("text").and_then(|t| t.as_str()).map(str::to_owned)
                } else if x.get("type").and_then(|t| t.as_str()) == Some("image") {
                    Some("[image]".to_owned())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Pasted images in a user message: `{media_type, data}` per image block,
/// bounded per message; past the cap an image is replaced by its size.
fn user_images(v: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let mut budget = REHYDRATE_IMAGE_CAP;
    if let Some(blocks) = v
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_array())
    {
        for b in blocks {
            if b.get("type").and_then(|t| t.as_str()) != Some("image") {
                continue;
            }
            let src = b.get("source").cloned().unwrap_or(Value::Null);
            let media = src
                .get("media_type")
                .and_then(|m| m.as_str())
                .unwrap_or("image/png");
            let data = src.get("data").and_then(|d| d.as_str()).unwrap_or("");
            if data.len() <= budget {
                budget -= data.len();
                out.push(json!({ "media_type": media, "data": data }));
            } else {
                out.push(json!({ "media_type": media, "omitted_bytes": data.len() }));
            }
        }
    }
    out
}

/// Rehydrated items after the user line `after` — a delta for a console
/// that already holds the history up to there. `(items, found)`: when the
/// anchor is not in the transcript any more, everything comes back and
/// `found` is false.
pub fn rehydrate_after(
    project_path: &Path,
    session_id: &str,
    after: &str,
) -> Result<(Vec<Value>, bool)> {
    let items = rehydrate(project_path, session_id)?;
    let idx = items.iter().position(|i| {
        i.get("role").and_then(|r| r.as_str()) == Some("user")
            && i.get("uuid").and_then(|u| u.as_str()) == Some(after)
    });
    match idx {
        Some(i) => Ok((items[i + 1..].to_vec(), true)),
        None => Ok((items, false)),
    }
}

pub fn rehydrate(project_path: &Path, session_id: &str) -> Result<Vec<Value>> {
    rehydrate_file(&transcript_path(project_path, session_id))
}

/// Rehydrate any transcript file — the session's, or a subagent's
/// sidechain (activity.rs), which has the same line shapes.
pub fn rehydrate_file(path: &Path) -> Result<Vec<Value>> {
    // A subagent's file is all sidechain lines; only skip sidechains in a
    // main transcript (where they are the odd stray).
    // Anywhere under subagents/: a workflow's agents sit deeper
    // (subagents/workflows/wf_<run>/agent-<id>.jsonl) and read empty when
    // only the parent folder was checked (the 2026-10 quality pass).
    let sidechain_file = path
        .ancestors()
        .skip(1)
        .any(|a| a.file_name().is_some_and(|n| n == "subagents"));
    let mut h = History::new(sidechain_file);
    aspen_core::lines::each_line(path, |l| h.line(l))
        .with_context(|| format!("reading transcript {}", path.display()))?;
    Ok(h.items)
}

/// Rehydrate transcript lines (a whole file, or a slice of one that starts
/// at a line: `rehydrate_tail`) into displayable items, filtered to what
/// the user experienced (reference §10.2): skip meta and sidechain lines
/// and harness wrappers; a compaction becomes one item with its summary;
/// merge consecutive same-id assistant lines; text in full, tool traffic as
/// cards. A tool result follows its call, so a slice holds the result of
/// every call in it.
pub fn rehydrate_text(text: &str, sidechain_file: bool) -> Vec<Value> {
    let mut h = History::new(sidechain_file);
    text.lines().for_each(|l| h.line(l));
    h.items
}

/// The displayable items of a transcript, folded one line at a time.
struct History {
    sidechain_file: bool,
    items: Vec<Value>,
    last_assistant_id: Option<String>,
    /// Where each tool call is, by its id: the item, and its place in the
    /// item's tools. Its result comes on a later user line.
    calls: HashMap<String, Vec<(usize, usize)>>,
}

impl History {
    fn new(sidechain_file: bool) -> Self {
        Self {
            sidechain_file,
            items: Vec::new(),
            last_assistant_id: None,
            calls: HashMap::new(),
        }
    }

    fn place(
        calls: &mut HashMap<String, Vec<(usize, usize)>>,
        item: usize,
        from: usize,
        tools: &[Value],
    ) {
        for (n, t) in tools.iter().enumerate() {
            if let Some(id) = t["id"].as_str() {
                calls
                    .entry(id.to_owned())
                    .or_default()
                    .push((item, from + n));
            }
        }
    }

    /// Puts the results on a user line with their calls.
    fn results(&mut self, v: &Value) {
        let blocks = v.pointer("/message/content").and_then(|c| c.as_array());
        for b in blocks.into_iter().flatten() {
            if b.get("type").and_then(|t| t.as_str()) != Some("tool_result") {
                continue;
            }
            let id = b.get("tool_use_id").and_then(|i| i.as_str()).unwrap_or("");
            let Some(at) = self.calls.get(id) else {
                continue;
            };
            let is_error = b.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false);
            let text = cap_text(&tool_result_text(b), REHYDRATE_TOOL_CAP);
            for (item, n) in at {
                let tool = &mut self.items[*item]["tools"][*n];
                tool["result"] = json!(text);
                tool["is_error"] = json!(is_error);
            }
        }
    }

    fn line(&mut self, line: &str) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        if v.get("type").and_then(|t| t.as_str()) == Some("user")
            && (self.sidechain_file || v.get("isSidechain").and_then(|b| b.as_bool()) != Some(true))
        {
            self.results(&v);
        }
        // A compaction (PROPOSALS-2026-10-Q.md Q-1): the boundary line is a
        // history item; the summary line after it is its text, never
        // something the operator typed.
        if !self.sidechain_file
            && v.get("subtype").and_then(|t| t.as_str()) == Some("compact_boundary")
        {
            let meta = v.get("compactMetadata");
            let num = |k: &str| meta.and_then(|m| m.get(k)).and_then(|x| x.as_u64());
            self.items.push(json!({
                "role": "compaction",
                "uuid": str_field(&v, "uuid"),
                "timestamp": str_field(&v, "timestamp"),
                "trigger": meta.and_then(|m| m.get("trigger")).and_then(|t| t.as_str()),
                "pre_tokens": num("preTokens"),
                "post_tokens": num("postTokens"),
                "summary": Value::Null,
            }));
            self.last_assistant_id = None;
            return;
        }
        if v.get("isCompactSummary").and_then(|b| b.as_bool()) == Some(true) {
            if let Some(last) = self.items.last_mut() {
                if last.get("role").and_then(|r| r.as_str()) == Some("compaction")
                    && last.get("summary").is_none_or(|s| s.is_null())
                {
                    if let Some(t) = extract_text(&v) {
                        last["summary"] = json!(cap_text(&t, REHYDRATE_TOOL_CAP));
                    }
                }
            }
            return;
        }
        if (!self.sidechain_file && v.get("isSidechain").and_then(|b| b.as_bool()) == Some(true))
            || v.get("isMeta").and_then(|b| b.as_bool()) == Some(true)
        {
            return;
        }
        let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
        let timestamp = str_field(&v, "timestamp");
        let uuid = str_field(&v, "uuid");
        // The folder the line was written in. After a repo move (I4) old
        // lines keep the old folder, so relative paths in them resolve there.
        let cwd = str_field(&v, "cwd");
        match ty {
            "user" => {
                if !is_real_user_line_in(&v, self.sidechain_file) {
                    return;
                }
                let Some(text) = extract_text(&v) else {
                    return;
                };
                let is_bus = text.trim_start().starts_with("[aspen bus]");
                let images = user_images(&v);
                self.items.push(json!({
                    "role": "user", "bus": is_bus, "text": text,
                    "images": images,
                    "uuid": uuid, "timestamp": timestamp, "cwd": cwd,
                }));
                self.last_assistant_id = None;
            }
            "assistant" => {
                let msg_id = v
                    .get("message")
                    .and_then(|m| m.get("id"))
                    .and_then(|i| i.as_str())
                    .map(str::to_owned);
                let text = extract_text(&v);
                let thinking = thinking_of(&v);
                let usage = v.get("message").and_then(|m| m.get("usage")).map(|u| {
                    let n = |k: &str| u.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
                    json!({
                        "input": n("input_tokens"),
                        "output": n("output_tokens"),
                        "cache_read": n("cache_read_input_tokens"),
                        "cache_create": n("cache_creation_input_tokens"),
                    })
                });
                let model = v
                    .get("message")
                    .and_then(|m| m.get("model"))
                    .and_then(|m| m.as_str())
                    .map(str::to_owned);
                let mut tools: Vec<Value> = Vec::new();
                if let Some(blocks) = v
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_array())
                {
                    for b in blocks {
                        if b.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                            tools.push(json!({
                                "id": b.get("id"),
                                "name": b.get("name"),
                                "input": b.get("input").map(|i| cap_value(i, REHYDRATE_TOOL_CAP)),
                                "result": Value::Null,
                                "is_error": false,
                            }));
                        }
                    }
                }
                // Merge consecutive lines sharing message.id.
                let at = self.items.len();
                let same = msg_id.is_some() && msg_id == self.last_assistant_id;
                if same {
                    if let Some(last) = self.items.last_mut() {
                        for (key, more) in [("text", &text), ("thinking", &thinking)] {
                            let Some(t) = more else { continue };
                            let prev = last[key].as_str().unwrap_or("").to_owned();
                            last[key] = json!(if prev.is_empty() {
                                t.clone()
                            } else {
                                format!("{prev}\n\n{t}")
                            });
                        }
                        if let Some(arr) = last["tools"].as_array_mut() {
                            Self::place(&mut self.calls, at - 1, arr.len(), &tools);
                            arr.extend(tools);
                        }
                        if let Some(u) = &usage {
                            for k in ["input", "output", "cache_read", "cache_create"] {
                                let a = last["usage"][k].as_u64().unwrap_or(0);
                                let b = u[k].as_u64().unwrap_or(0);
                                last["usage"][k] = json!(a + b);
                            }
                        }
                        return;
                    }
                }
                self.last_assistant_id = msg_id;
                Self::place(&mut self.calls, at, 0, &tools);
                self.items.push(json!({
                    "role": "assistant", "text": text.unwrap_or_default(),
                    "thinking": thinking, "tools": tools, "uuid": uuid, "timestamp": timestamp,
                    "usage": usage, "model": model, "cwd": cwd,
                }));
            }
            _ => {}
        }
    }
}

/// Read `[start, end)` of a file.
fn read_range(path: &Path, start: u64, end: u64) -> Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)
        .with_context(|| format!("reading transcript {}", path.display()))?;
    f.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; (end - start) as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

fn find_all(hay: &[u8], needle: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    if needle.is_empty() || hay.len() < needle.len() {
        return out;
    }
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if &hay[i..i + needle.len()] == needle {
            out.push(i);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    out
}

fn line_start(buf: &[u8], at: usize) -> usize {
    buf[..at]
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |p| p + 1)
}

/// The last page of a transcript read from the end (PROPOSALS-2026-10-Q.md
/// Q-3): only a window of `window` bytes before `before` (or the end of
/// the file) is read. The page starts at the latest compaction that leaves
/// at least `floor` bytes after it; else at the start of the file, if the
/// window reaches it; else at the first operator line in the window.
/// Returns the items and, when the file has more before the page, the
/// page's starting byte offset (the cursor for the page before).
pub fn rehydrate_tail(
    path: &Path,
    before: Option<u64>,
    window: u64,
    floor: u64,
) -> Result<(Vec<Value>, Option<u64>)> {
    let len = std::fs::metadata(path)
        .with_context(|| format!("reading transcript {}", path.display()))?
        .len();
    let end = before.unwrap_or(len).min(len);
    let from = end.saturating_sub(window);
    let buf = read_range(path, from, end)?;
    // The window's first whole line.
    let first = if from == 0 {
        0
    } else {
        buf.iter()
            .position(|b| *b == b'\n')
            .map_or(buf.len(), |p| p + 1)
    };
    let boundaries: Vec<usize> = find_all(&buf, br#""subtype":"compact_boundary""#)
        .into_iter()
        .map(|i| line_start(&buf, i))
        .filter(|s| *s >= first)
        .collect();
    let at_compaction = boundaries
        .iter()
        .rev()
        .find(|b| (buf.len() - **b) as u64 >= floor)
        .copied();
    let start = match at_compaction {
        Some(b) => b,
        None if from == 0 => 0,
        None => {
            // Cut by size: begin at an operator's line, so the page reads
            // from a turn's start and nothing before it is split.
            let mut off = first;
            let mut found = None;
            for line in buf[first..].split(|b| *b == b'\n') {
                if let Ok(v) = serde_json::from_slice::<Value>(line) {
                    if v.get("type").and_then(|t| t.as_str()) == Some("user")
                        && v.get("isMeta").and_then(|b| b.as_bool()) != Some(true)
                        && v.get("isCompactSummary").and_then(|b| b.as_bool()) != Some(true)
                        && is_real_user_line_in(&v, false)
                    {
                        found = Some(off);
                        break;
                    }
                }
                off += line.len() + 1;
            }
            found.unwrap_or(first)
        }
    };
    let text = String::from_utf8_lossy(&buf[start.min(buf.len())..]);
    let items = rehydrate_text(&text, false);
    let abs = from + start as u64;
    Ok((items, (abs > 0).then_some(abs)))
}

/// The history from the line carrying `uuid` to the end of the file, read
/// from the end within `window` bytes (Q-3: a delta). None when that line
/// is not within the window.
pub fn rehydrate_from_uuid(path: &Path, uuid: &str, window: u64) -> Result<Option<Vec<Value>>> {
    let len = std::fs::metadata(path)
        .with_context(|| format!("reading transcript {}", path.display()))?
        .len();
    let from = len.saturating_sub(window);
    let buf = read_range(path, from, len)?;
    let needle = format!("\"uuid\":\"{uuid}\"");
    let Some(at) = find_all(&buf, needle.as_bytes()).last().copied() else {
        return Ok(None);
    };
    let start = line_start(&buf, at);
    if from > 0 && start == 0 {
        // The line began before the window: not wholly read.
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&buf[start..]);
    Ok(Some(rehydrate_text(&text, false)))
}

/// A repo found under ~/.claude/projects: its real working directory,
/// recovered from transcript `cwd` fields (the directory slug is lossy).
pub struct DiscoveredRepo {
    pub path: PathBuf,
    pub sessions: usize,
}

/// Scan every project directory Claude Code has written and recover the
/// real repo paths from the transcripts. Only directories that still exist
/// are returned.
pub fn discover_repos() -> Vec<DiscoveredRepo> {
    let projects = claude_home().join("projects");
    let mut out: Vec<DiscoveredRepo> = Vec::new();
    let Ok(entries) = std::fs::read_dir(&projects) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let mut sessions = 0usize;
        let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
        if let Ok(files) = std::fs::read_dir(&dir) {
            for f in files.flatten() {
                let p = f.path();
                if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                    continue;
                }
                sessions += 1;
                let modified = f
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                if newest.as_ref().is_none_or(|(t, _)| modified > *t) {
                    newest = Some((modified, p));
                }
            }
        }
        let Some((_, transcript)) = newest else {
            continue;
        };
        let Some(cwd) = transcript_cwd(&transcript) else {
            continue;
        };
        if cwd.is_dir() && !out.iter().any(|r| r.path == cwd) {
            out.push(DiscoveredRepo {
                path: cwd,
                sessions,
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// The `cwd` stamped on transcript lines — checked over the first lines
/// only; every real entry carries it.
fn transcript_cwd(path: &Path) -> Option<PathBuf> {
    use std::io::BufRead;
    let file = std::fs::File::open(path).ok()?;
    for line in std::io::BufReader::new(file).lines().take(25).flatten() {
        if let Ok(v) = serde_json::from_str::<Value>(&line) {
            if let Some(cwd) = v.get("cwd").and_then(|c| c.as_str()) {
                return Some(PathBuf::from(cwd));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_matches_reference_examples() {
        assert_eq!(
            project_slug(Path::new("/home/u/src/my proj")),
            "-home-u-src-my-proj"
        );
        assert_eq!(project_slug(Path::new("C:\\Data\\x")), "C--Data-x");
    }

    #[test]
    fn rehydrate_filters_and_merges() {
        let dir = std::env::temp_dir().join(format!("aspen-tr-{}", std::process::id()));
        let proj = Path::new("/tmp/fake-proj");
        let slug_dir = dir.join("projects").join(project_slug(proj));
        std::fs::create_dir_all(&slug_dir).unwrap();
        let sid = "11111111-1111-1111-1111-111111111111";
        let lines = [
            json!({"type":"user","uuid":"u1","message":{"role":"user","content":"hello"}}),
            json!({"type":"user","isMeta":true,"message":{"role":"user","content":"<system-reminder>x</system-reminder>"}}),
            json!({"type":"assistant","uuid":"a1","message":{"id":"m1","content":[{"type":"text","text":"part one"}]}}),
            json!({"type":"assistant","uuid":"a2","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Read"}]}}),
            json!({"type":"assistant","uuid":"a3","message":{"id":"m2","content":[{"type":"text","text":"part two"}]}}),
        ];
        let body: String = lines.iter().map(|l| l.to_string() + "\n").collect();
        std::fs::write(slug_dir.join(format!("{sid}.jsonl")), body).unwrap();

        // Point claude_home at our fixture via env.
        std::env::set_var("CLAUDE_CONFIG_DIR", &dir);
        let items = rehydrate(proj, sid).unwrap();
        std::env::remove_var("CLAUDE_CONFIG_DIR");

        assert_eq!(items.len(), 3); // user + merged m1 + m2
        assert_eq!(items[0]["role"], "user");
        assert_eq!(items[1]["text"], "part one");
        assert_eq!(items[1]["tools"].as_array().unwrap().len(), 1);
        assert_eq!(items[2]["text"], "part two");
        assert!(items[1]["thinking"].is_null());
    }

    #[test]
    fn a_message_keeps_what_its_thinking_says() {
        let a = |id: &str, block: Value| {
            json!({"type":"assistant","uuid":id,"message":{"id":"m1","content":[block]}})
                .to_string()
        };
        let think = |t: &str| json!({"type":"thinking","thinking":t,"signature":"s"});
        let text = [
            a("a1", think("")),
            a(
                "a2",
                think("The scan is clean, so I'm checking the door.\n\n"),
            ),
            a("a3", json!({"type":"tool_use","id":"t1","name":"Read"})),
            a("a4", think("It fits.\n")),
        ]
        .join("\n");
        let items = rehydrate_text(&text, false);
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0]["thinking"],
            "The scan is clean, so I'm checking the door.\n\nIt fits."
        );
        assert_eq!(items[0]["text"], "");
    }
}

/// Where a session came from, read from the head and tail of its transcript
/// (cheap: a few lines each end). Some runtime versions stamp copied lines
/// with `forkedFrom { sessionId, messageUuid }`; 2.1.x does not (observed:
/// the copied prefix keeps the parent's uuids but is rewritten with the new
/// sessionId AND the forking process's entrypoint), so callers fall back to
/// `first_uuid` matching against candidate parents.
#[derive(Debug, Clone, Default)]
pub struct Origin {
    /// (parent session id, last copied message uuid) when stamped.
    pub forked_from: Option<(String, Option<String>)>,
    /// The first conversation line's uuid (shared with the parent if a fork).
    pub first_uuid: Option<String>,
    /// The entrypoint on the newest line — which app is writing the file now.
    pub last_entrypoint: Option<String>,
    /// The newest line's timestamp (epoch seconds), if parseable.
    pub last_ts: Option<f64>,
}

pub fn session_origin(project_path: &Path, session_id: &str) -> Origin {
    use std::io::{BufRead as _, Read as _, Seek as _};
    let path = transcript_path(project_path, session_id);
    let mut out = Origin::default();
    let Ok(mut f) = std::fs::File::open(&path) else {
        return out;
    };
    // Head: first ~64 lines for forkedFrom (the last stamped one wins: it is
    // the fork point) and the first uuid.
    let mut parent: Option<String> = None;
    let mut last_stamped: Option<String> = None;
    {
        let reader = std::io::BufReader::new(&f);
        for line in reader.lines().take(64).map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if out.first_uuid.is_none() {
                out.first_uuid = str_field(&v, "uuid");
            }
            if let Some(ff) = v.get("forkedFrom") {
                if parent.is_none() {
                    parent = ff
                        .get("sessionId")
                        .and_then(|s| s.as_str())
                        .map(str::to_owned);
                }
                last_stamped = ff
                    .get("messageUuid")
                    .and_then(|s| s.as_str())
                    .map(str::to_owned)
                    .or(last_stamped);
            }
        }
    }
    if let Some(p) = parent {
        out.forked_from = Some((p, last_stamped));
    }
    // Tail: the last 64KB, newest parseable line.
    if let Ok(meta) = f.metadata() {
        let len = meta.len();
        let start = len.saturating_sub(64 * 1024);
        if f.seek(std::io::SeekFrom::Start(start)).is_ok() {
            let mut buf = String::new();
            if f.read_to_string(&mut buf).is_ok() {
                // Newest conversation line: metadata lines (titles, mode,
                // queue ops) carry neither entrypoint nor timestamp.
                for line in buf.lines().rev() {
                    let Ok(v) = serde_json::from_str::<Value>(line) else {
                        continue;
                    };
                    let Some(ep) = str_field(&v, "entrypoint") else {
                        continue;
                    };
                    out.last_entrypoint = Some(ep);
                    out.last_ts =
                        str_field(&v, "timestamp").and_then(|t| aspen_core::time::parse_iso(&t));
                    break;
                }
            }
        }
    }
    out
}

/// Conversation-line uuids in file order (user/assistant/attachment lines;
/// metadata lines have none). A fork's list starts with its parent's.
pub fn conversation_uuids(project_path: &Path, session_id: &str) -> Vec<String> {
    let path = transcript_path(project_path, session_id);
    let mut out = Vec::new();
    // A file that can't be read has none.
    let _ = aspen_core::lines::each_json(&path, |v| {
        if v.get("type").and_then(|t| t.as_str()).is_some() {
            out.extend(str_field(&v, "uuid"));
        }
    });
    out
}

/// How many leading uuids `child` shares with `parent` — the fork point.
pub fn shared_prefix(child: &[String], parent: &[String]) -> usize {
    child.iter().zip(parent).take_while(|(a, b)| a == b).count()
}

#[cfg(test)]
mod origin_tests {
    #[test]
    fn rfc3339_epoch() {
        let t = aspen_core::time::parse_iso("2026-09-04T00:00:00.000Z").unwrap();
        assert_eq!(t as i64, 1788480000);
        let t = aspen_core::time::parse_iso("1970-01-01T00:00:10Z").unwrap();
        assert_eq!(t as i64, 10);
    }
}

#[cfg(test)]
mod tail_tests {
    use super::*;

    fn user(uuid: &str, text: &str) -> String {
        json!({"type":"user","uuid":uuid,"timestamp":"2026-10-04T00:00:00Z","message":{"role":"user","content":text}}).to_string()
    }
    fn assistant(uuid: &str, id: &str, text: &str) -> String {
        json!({"type":"assistant","uuid":uuid,"timestamp":"2026-10-04T00:00:01Z","message":{"id":id,"role":"assistant","content":[{"type":"text","text":text}]}}).to_string()
    }
    fn boundary(uuid: &str) -> String {
        json!({"type":"system","subtype":"compact_boundary","uuid":uuid,"timestamp":"2026-10-04T00:00:02Z","compactMetadata":{"trigger":"auto","preTokens":900000,"postTokens":12000}}).to_string()
    }
    fn summary(text: &str) -> String {
        json!({"type":"user","isCompactSummary":true,"uuid":"s","message":{"role":"user","content":text}}).to_string()
    }
    fn write(lines: &[String]) -> tempfile::NamedTempFile {
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), lines.join("\n") + "\n").unwrap();
        f
    }

    #[test]
    fn a_compaction_is_an_item_with_its_summary_never_a_typed_line() {
        let text = [
            user("u1", "hello"),
            assistant("a1", "m1", "hi"),
            boundary("c1"),
            summary("we did things"),
            user("u2", "next"),
        ]
        .join("\n");
        let items = rehydrate_text(&text, false);
        let roles: Vec<_> = items.iter().map(|i| i["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["user", "assistant", "compaction", "user"]);
        assert_eq!(items[2]["summary"], "we did things");
        assert_eq!(items[2]["pre_tokens"], 900000);
        assert_eq!(items[2]["trigger"], "auto");
    }

    #[test]
    fn the_tail_starts_at_the_last_compaction_that_clears_the_floor() {
        let pad = "x".repeat(200);
        let mut lines = vec![user("u0", "start")];
        for k in 0..3 {
            lines.push(boundary(&format!("c{k}")));
            for n in 0..20 {
                lines.push(user(&format!("u{k}-{n}"), "q"));
                lines.push(assistant(&format!("a{k}-{n}"), &format!("m{k}-{n}"), &pad));
            }
        }
        let f = write(&lines);
        // Small floor: the page is what follows the last compaction.
        let (items, cursor) = rehydrate_tail(f.path(), None, 1 << 20, 100).unwrap();
        assert_eq!(items[0]["role"], "compaction");
        assert_eq!(items[0]["uuid"], "c2");
        let off = cursor.unwrap();
        // The page before it starts at the compaction before.
        let (prev, c2) = rehydrate_tail(f.path(), Some(off), 1 << 20, 100).unwrap();
        assert_eq!(prev[0]["uuid"], "c1");
        assert!(c2.unwrap() < off);
        // A floor larger than the last stretch takes the one before too.
        let (bigger, _) = rehydrate_tail(f.path(), None, 1 << 20, 12_000).unwrap();
        assert_eq!(bigger[0]["uuid"], "c1");
        // A window too small for any compaction starts at an operator line.
        let (cut, cur) = rehydrate_tail(f.path(), None, 3_000, 100_000).unwrap();
        assert_eq!(cut[0]["role"], "user");
        assert!(cur.is_some());
    }

    #[test]
    fn a_delta_reads_from_its_line_and_misses_outside_the_window() {
        let pad = "y".repeat(500);
        let mut lines = vec![];
        for n in 0..50 {
            lines.push(user(&format!("u{n}"), "q"));
            lines.push(assistant(&format!("a{n}"), &format!("m{n}"), &pad));
        }
        let f = write(&lines);
        let got = rehydrate_from_uuid(f.path(), "u48", 1 << 20)
            .unwrap()
            .unwrap();
        assert_eq!(got[0]["uuid"], "u48");
        assert_eq!(got.len(), 4);
        assert!(rehydrate_from_uuid(f.path(), "u1", 2_000)
            .unwrap()
            .is_none());
    }
}
