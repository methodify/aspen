//! The session store over Aspen's ACP journals (PROPOSALS-2026-12-S §S1):
//! enumeration by folder, history, usage, lineage, the files to carry.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result};
use serde_json::{json, Value};

use aspen_core::{Harness, ProjectDirs, SessionInfo, SessionOrigin, SessionStore};

use crate::journal;
use crate::normalize::{result_text, usage_of};

static ROOT: OnceLock<PathBuf> = OnceLock::new();

/// Where the node keeps ACP journals: `<data dir>/acp`. Set once at start;
/// before that (tests, tools), `~/.aspen/acp`.
pub fn set_root(dir: PathBuf) {
    let _ = ROOT.set(dir);
}

pub fn root() -> PathBuf {
    ROOT.get().cloned().unwrap_or_else(|| {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        home.join(".aspen").join("acp")
    })
}

/// One harness's journal folder.
pub fn harness_root(h: Harness) -> PathBuf {
    root().join(h.as_str())
}

fn ts(t: Option<f64>) -> String {
    let secs = t.unwrap_or(0.0);
    // RFC 3339 in UTC, as the other stores give timestamps.
    let s = secs as i64;
    let (days, rem) = (s.div_euclid(86_400), s.rem_euclid(86_400));
    let (h, m, sec) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let ms = ((secs - s as f64) * 1000.0).round() as i64;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{sec:02}.{:03}Z",
        ms.clamp(0, 999)
    )
}

fn text_of(u: &Value) -> Option<&str> {
    u.pointer("/content/text").and_then(|t| t.as_str())
}

/// A journal as the console's history items: user messages, assistant
/// messages with their tool cards, usage per turn, errors, plans.
pub fn history(lines: &[Value]) -> Vec<Value> {
    let mut items: Vec<Value> = Vec::new();
    let mut model: Option<String> = None;
    // Where each tool card lives: (item index, tool index).
    let mut tools: HashMap<String, (usize, usize)> = HashMap::new();
    let mut cur_msg: Option<String> = None;
    let mut user_open = false;
    let mut plans = 0;
    for (n, line) in lines.iter().enumerate() {
        let t = ts(line.get("t").and_then(|t| t.as_f64()));
        let msg = line.get("msg").unwrap_or(&Value::Null);
        match line.get("dir").and_then(|d| d.as_str()).unwrap_or("") {
            "mark" => {
                if msg.get("mark").and_then(|m| m.as_str()) == Some("turn_started") {
                    let text = msg
                        .get("text")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                        .to_owned();
                    let bus = text.trim_start().starts_with("[aspen bus]");
                    items.push(json!({
                        "role": "user", "bus": bus, "text": text, "images": [],
                        "uuid": msg.get("uuid"), "timestamp": t,
                    }));
                    cur_msg = None;
                    user_open = false;
                }
                if let Some(m) = msg.get("model").and_then(|m| m.as_str()) {
                    model = Some(m.to_owned());
                }
                // The session's config at setup (a picked-up session gets
                // no model of the operator's choosing).
                for o in msg
                    .pointer("/setup/configOptions")
                    .and_then(|c| c.as_array())
                    .into_iter()
                    .flatten()
                {
                    if o["category"] == "model" {
                        if let Some(m) = o["currentValue"].as_str() {
                            model = Some(m.to_owned());
                        }
                    }
                }
            }
            "in" => {
                // A prompt's answer: the turn's usage, or its error.
                if line.get("for").and_then(|f| f.as_str()) == Some("session/prompt") {
                    if let Some(e) = msg.pointer("/error/message").and_then(|m| m.as_str()) {
                        items.push(json!({
                            "role": "assistant", "text": format!("⚠ agy: {e}"), "tools": [],
                            "uuid": format!("err-{n}"), "timestamp": t, "usage": null, "model": model, "error": true,
                        }));
                    } else if let Some(u) = msg.pointer("/result/usage") {
                        if let Some(l) = items.iter_mut().rev().find(|l| l["role"] == "assistant") {
                            l["usage"] = usage_of(u);
                        }
                    }
                    cur_msg = None;
                    continue;
                }
                if msg.get("method").and_then(|m| m.as_str()) != Some("session/update") {
                    continue;
                }
                let u = &msg["params"]["update"];
                match u
                    .get("sessionUpdate")
                    .and_then(|k| k.as_str())
                    .unwrap_or("")
                {
                    // A replayed conversation (adopted through session/load).
                    "user_message_chunk" => {
                        let text = text_of(u).unwrap_or("");
                        if user_open {
                            if let Some(l) = items.last_mut() {
                                let joined =
                                    format!("{}{}", l["text"].as_str().unwrap_or(""), text);
                                l["text"] = json!(joined);
                            }
                        } else {
                            items.push(json!({
                                "role": "user", "bus": text.trim_start().starts_with("[aspen bus]"), "text": text,
                                "images": [], "uuid": format!("u-{n}"), "timestamp": t,
                            }));
                            user_open = true;
                        }
                        cur_msg = None;
                    }
                    "agent_message_chunk" => {
                        user_open = false;
                        let id = u
                            .get("messageId")
                            .and_then(|m| m.as_str())
                            .map(str::to_owned);
                        let text = text_of(u).unwrap_or("");
                        let same = id.is_some()
                            && id == cur_msg
                            && items.last().is_some_and(|l| l["role"] == "assistant");
                        if same {
                            if let Some(l) = items.last_mut() {
                                let joined =
                                    format!("{}{}", l["text"].as_str().unwrap_or(""), text);
                                l["text"] = json!(joined);
                            }
                        } else {
                            items.push(json!({
                                "role": "assistant", "text": text, "tools": [],
                                "uuid": id.clone().map(|i| format!("{n}-{i}")).unwrap_or_else(|| format!("a-{n}")),
                                "timestamp": t, "usage": null, "model": model,
                            }));
                            cur_msg = id;
                        }
                    }
                    "tool_call" | "plan" => {
                        user_open = false;
                        let (id, tool) = if u["sessionUpdate"] == "plan" {
                            plans += 1;
                            let id = format!("plan-{n}-{plans}");
                            (
                                id.clone(),
                                json!({ "id": id, "name": "TodoWrite", "input": crate::normalize::todos_of(&u["entries"]),
                                        "result": "plan updated", "is_error": false }),
                            )
                        } else {
                            let id = u
                                .get("toolCallId")
                                .and_then(|i| i.as_str())
                                .unwrap_or("")
                                .to_owned();
                            let status = u.get("status").and_then(|s| s.as_str()).unwrap_or("");
                            let done = matches!(status, "completed" | "failed");
                            (
                                id.clone(),
                                json!({
                                    "id": id, "name": crate::normalize::name_of(u),
                                    "input": u.get("rawInput").cloned().unwrap_or_else(|| json!({})),
                                    "result": if done { json!(result_text(u)) } else { Value::Null },
                                    "is_error": status == "failed",
                                }),
                            )
                        };
                        if !items.last().is_some_and(|l| l["role"] == "assistant") {
                            items.push(json!({
                                "role": "assistant", "text": "", "tools": [], "uuid": format!("t-{n}"),
                                "timestamp": t, "usage": null, "model": model,
                            }));
                        }
                        let i = items.len() - 1;
                        if let Some(arr) = items[i]["tools"].as_array_mut() {
                            tools.insert(id, (i, arr.len()));
                            arr.push(tool);
                        }
                        cur_msg = None;
                    }
                    "tool_call_update" => {
                        let id = u.get("toolCallId").and_then(|i| i.as_str()).unwrap_or("");
                        let status = u.get("status").and_then(|s| s.as_str()).unwrap_or("");
                        if let (Some(&(i, k)), true) =
                            (tools.get(id), matches!(status, "completed" | "failed"))
                        {
                            items[i]["tools"][k]["result"] = json!(result_text(u));
                            items[i]["tools"][k]["is_error"] = json!(status == "failed");
                        }
                    }
                    "config_option_update" => {
                        for o in u["configOptions"].as_array().into_iter().flatten() {
                            if o["category"] == "model" {
                                model = o["currentValue"].as_str().map(str::to_owned);
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    items
}

/// Tokens and turns, in the shape the other stores give.
pub fn usage(lines: &[Value], sid: &str) -> Value {
    let (mut input, mut output, mut cache_read, mut cache_create, mut turns) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut model = String::from("agy");
    for l in lines {
        if l.get("for").and_then(|f| f.as_str()) == Some("session/prompt") {
            if let Some(u) = l.pointer("/msg/result/usage") {
                let u = usage_of(u);
                let n = |k: &str| u.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
                input += n("input");
                output += n("output");
                cache_read += n("cache_read");
                cache_create += n("cache_create");
            }
        }
        if l.pointer("/msg/mark").and_then(|m| m.as_str()) == Some("turn_started") {
            turns += 1;
        }
        if let Some(m) = l
            .pointer("/msg/mark")
            .and(l.pointer("/msg/model"))
            .and_then(|m| m.as_str())
        {
            model = m.to_owned();
        }
    }
    let per = json!({ "input": input, "output": output, "cache_read": cache_read, "cache_create": cache_create, "calls": turns, "cost_usd": null });
    let first = lines
        .first()
        .and_then(|l| l.get("t"))
        .and_then(|t| t.as_f64());
    let last = lines
        .last()
        .and_then(|l| l.get("t"))
        .and_then(|t| t.as_f64());
    json!({
        "session_id": sid, "models": { model: per }, "total": per, "turns": turns, "cost_usd": null,
        "subagents": 0, "subagent_tokens": 0,
        "first_ts": first.map(|t| ts(Some(t))), "last_ts": last.map(|t| ts(Some(t))),
        "lines_added": null, "lines_removed": null,
    })
}

/// One file a session's tool call named (for the artifact index).
pub struct Touched {
    pub path: String,
    /// "wrote" | "edited" | "read"
    pub kind: String,
    pub tool: String,
    pub at: Option<String>,
}

/// Files a session's tool calls named, newest first, each once.
pub fn touched(lines: &[Value]) -> Vec<Touched> {
    let mut out: Vec<Touched> = Vec::new();
    for l in lines.iter().rev() {
        let u = &l["msg"]["params"]["update"];
        if u["sessionUpdate"] != "tool_call" {
            continue;
        }
        let tool = crate::normalize::name_of(u);
        let kind = match (u["kind"].as_str(), tool.as_str()) {
            (_, "write_file") => "wrote",
            (Some("edit" | "delete" | "move"), _) => "edited",
            (Some("read"), _) => "read",
            _ => continue,
        };
        for loc in u["locations"].as_array().into_iter().flatten() {
            if let Some(p) = loc["path"].as_str() {
                if !out.iter().any(|t| t.path == p) {
                    out.push(Touched {
                        path: p.to_owned(),
                        kind: kind.to_owned(),
                        tool: tool.clone(),
                        at: l.get("t").and_then(|t| t.as_f64()).map(|t| ts(Some(t))),
                    });
                }
            }
        }
    }
    out
}

pub(crate) fn same_dir(a: &Path, b: &Path) -> bool {
    let c = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    a == b || c(a) == c(b)
}

/// The store for one ACP harness.
pub struct AcpStore {
    pub harness: Harness,
    /// The agent's own session list, for sessions started outside Aspen.
    native: Option<crate::native::NativeLister>,
}

impl AcpStore {
    pub fn new(harness: Harness) -> AcpStore {
        AcpStore {
            harness,
            native: None,
        }
    }

    /// Also list the sessions the agent keeps itself (§S4).
    pub fn with_native(mut self, lister: crate::native::NativeLister) -> AcpStore {
        self.native = Some(lister);
        self
    }

    fn dir(&self) -> PathBuf {
        harness_root(self.harness)
    }

    fn path(&self, sid: &str) -> PathBuf {
        journal::path_for(&self.dir(), sid)
    }

    /// Every journal with its meta.
    pub fn journals(&self) -> Vec<(PathBuf, Value)> {
        let Ok(rd) = std::fs::read_dir(self.dir()) else {
            return Vec::new();
        };
        rd.flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "ndjson"))
            .filter_map(|p| journal::meta(&p).map(|m| (p, m)))
            .collect()
    }
}

fn modified_epoch(p: &Path) -> Option<f64> {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
}

impl SessionStore for AcpStore {
    fn harness(&self) -> Harness {
        self.harness
    }
    fn exists(&self, _repo: &Path, sid: &str) -> bool {
        self.path(sid).is_file()
    }
    fn modified(&self, _repo: &Path, sid: &str) -> Option<f64> {
        modified_epoch(&self.path(sid))
    }
    fn enumerate(&self, repo: &Path) -> Result<Vec<SessionInfo>> {
        let mut out = Vec::new();
        for (p, meta) in self.journals() {
            let cwd = meta.get("cwd").and_then(|c| c.as_str()).unwrap_or("");
            if !same_dir(Path::new(cwd), repo) {
                continue;
            }
            let lines = journal::read(&p).unwrap_or_default();
            let title = lines.iter().rev().find_map(|l| {
                let u = &l["msg"]["params"]["update"];
                (u["sessionUpdate"] == "session_info_update")
                    .then(|| u["title"].as_str().map(str::to_owned))
                    .flatten()
            });
            let users = history(&lines)
                .iter()
                .filter(|i| i["role"] == "user")
                .count();
            out.push(SessionInfo {
                session_id: meta
                    .get("session")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_owned(),
                title,
                entrypoint: Some("aspen".into()),
                modified_epoch: modified_epoch(&p).unwrap_or(0.0),
                user_messages: users,
                harness: self.harness,
            });
        }
        out.sort_by(|a, b| b.modified_epoch.total_cmp(&a.modified_epoch));
        Ok(out)
    }
    /// Sessions started outside Aspen: the agent's own list, less the
    /// ones journaled here (ours, or already picked up).
    fn enumerate_outside(&self, repo: &Path) -> Vec<SessionInfo> {
        let mut out = Vec::new();
        if let Some(n) = &self.native {
            for s in n.cached(repo) {
                if self.path(&s.session_id).is_file() {
                    continue;
                }
                out.push(SessionInfo {
                    session_id: s.session_id,
                    title: s.title,
                    entrypoint: Some(self.harness.as_str().into()),
                    modified_epoch: s.updated,
                    // agy lists a session once it has a prompt; how many
                    // isn't known without loading it. Lists skip rows
                    // with none, so say one (the console shows "started
                    // in agy" in place of the count).
                    user_messages: 1,
                    harness: self.harness,
                });
            }
        }
        out
    }
    fn rehydrate(&self, _repo: &Path, sid: &str) -> Result<Vec<Value>> {
        Ok(history(
            &journal::read(&self.path(sid)).with_context(|| {
                format!(
                    "{} kept this session itself, so Aspen has no copy to show. Resume it as an agent to read it here.",
                    self.harness.as_str()
                )
            })?,
        ))
    }
    fn rehydrate_after(&self, repo: &Path, sid: &str, after: &str) -> Result<(Vec<Value>, bool)> {
        let items = self.rehydrate(repo, sid)?;
        match items
            .iter()
            .position(|i| i["role"] == "user" && i["uuid"].as_str() == Some(after))
        {
            Some(i) => Ok((items[i + 1..].to_vec(), true)),
            None => Ok((items, false)),
        }
    }
    fn rehydrate_file(&self, path: &Path) -> Result<Vec<Value>> {
        Ok(history(&journal::read(path)?))
    }
    fn rehydrate_slice(&self, _path: &Path, text: &str) -> Option<Vec<Value>> {
        let lines: Vec<Value> = text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .collect();
        Some(history(&lines))
    }
    fn origin(&self, _repo: &Path, sid: &str) -> Option<SessionOrigin> {
        let p = self.path(sid);
        let meta = journal::meta(&p)?;
        let lines = journal::read(&p).ok()?;
        let first_ref = history(&lines)
            .iter()
            .find(|i| i["role"] == "user")
            .and_then(|i| i["uuid"].as_str().map(str::to_owned));
        Some(SessionOrigin {
            forked_from: meta
                .get("forked_from")
                .and_then(|f| f.as_str())
                .map(|f| (f.to_owned(), None)),
            first_ref,
            last_entrypoint: Some("aspen".into()),
            last_ts: lines
                .last()
                .and_then(|l| l.get("t"))
                .and_then(|t| t.as_f64()),
        })
    }
    fn files(&self, _repo: &Path, sid: &str) -> Vec<(String, PathBuf)> {
        let p = self.path(sid);
        if p.is_file() {
            vec![(format!("acp/{}/{sid}.ndjson", self.harness.as_str()), p)]
        } else {
            Vec::new()
        }
    }
    fn main_path(&self, _repo: &Path, sid: &str) -> PathBuf {
        self.path(sid)
    }
    fn usage(&self, _repo: &Path, sid: &str) -> Value {
        match journal::read(&self.path(sid)) {
            Ok(lines) => usage(&lines, sid),
            Err(_) => Value::Null,
        }
    }
    fn activities(&self, _repo: &Path, _sid: &str, _since: Option<f64>) -> Vec<Value> {
        Vec::new()
    }
    fn activity_counts(&self, _repo: &Path, _sid: Option<&str>, _since: Option<f64>) -> Value {
        json!({ "running": 0, "agents": 0, "tasks": 0, "workflows": 0, "monitors": 0 })
    }
    fn subagent(&self, _repo: &Path, _sid: &str, agent_id: &str) -> Result<Vec<Value>> {
        anyhow::bail!("agy sessions keep no subagent transcripts ({agent_id})")
    }
    fn project_dirs(&self, _repo: &Path) -> ProjectDirs {
        ProjectDirs {
            artifact_roots: vec![self.dir()],
            home: Some(self.dir()),
            ..Default::default()
        }
    }
    fn discover_repos(&self) -> Vec<(PathBuf, usize)> {
        let mut by: HashMap<PathBuf, usize> = HashMap::new();
        for (_, m) in self.journals() {
            if let Some(c) = m.get("cwd").and_then(|c| c.as_str()) {
                let p = PathBuf::from(c);
                if p.is_dir() {
                    *by.entry(p).or_default() += 1;
                }
            }
        }
        by.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<Value> {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/agy-1.6.1")
            .join(name);
        journal::read(&p).unwrap()
    }

    #[test]
    fn timestamps_are_rfc3339() {
        assert_eq!(ts(Some(0.0)), "1970-01-01T00:00:00.000Z");
        assert_eq!(ts(Some(1_766_189_870.25)), "2025-12-20T00:17:50.250Z");
    }

    #[test]
    fn a_replayed_conversation_is_history() {
        // The load in this recording replays the first session's two turns.
        let lines: Vec<Value> = fixture("list-load-config-cancel-fork.ndjson")
            .into_iter()
            .take_while(|l| l["msg"]["id"] != 3 || l["dir"] != "in")
            .collect();
        let h = history(&lines);
        let roles: Vec<&str> = h.iter().map(|i| i["role"].as_str().unwrap()).collect();
        assert_eq!(
            roles,
            ["user", "assistant", "user", "assistant", "assistant"]
        );
        assert_eq!(h[0]["text"], "Reply with exactly the word: hello");
        assert_eq!(h[1]["text"], "hello");
        assert_eq!(h[3]["tools"][0]["name"], "write_file");
        assert_eq!(h[3]["tools"][0]["result"], "wrote /work/a.txt");
    }

    #[test]
    fn live_turns_from_marks_with_usage_and_errors() {
        let t = |x: f64| json!(x);
        let lines = vec![
            json!({"t": t(1.0), "dir": "mark", "msg": {"mark": "meta", "session": "s1", "cwd": "/r"}}),
            json!({"t": t(2.0), "dir": "mark", "msg": {"mark": "turn_started", "uuid": "u1", "text": "hi"}}),
            json!({"t": t(3.0), "dir": "in", "msg": {"method": "session/update", "params": {"update": {"sessionUpdate": "agent_message_chunk", "messageId": "step-1", "content": {"type": "text", "text": "hel"}}}}}),
            json!({"t": t(3.1), "dir": "in", "msg": {"method": "session/update", "params": {"update": {"sessionUpdate": "agent_message_chunk", "messageId": "step-1", "content": {"type": "text", "text": "lo"}}}}}),
            json!({"t": t(4.0), "dir": "in", "for": "session/prompt", "msg": {"id": 3, "result": {"stopReason": "end_turn", "usage": {"inputTokens": 7, "outputTokens": 2}}}}),
            json!({"t": t(5.0), "dir": "mark", "msg": {"mark": "turn_started", "uuid": "u2", "text": "again"}}),
            json!({"t": t(6.0), "dir": "in", "for": "session/prompt", "msg": {"id": 4, "error": {"message": "quota"}}}),
        ];
        let h = history(&lines);
        assert_eq!(h[1]["text"], "hello");
        assert_eq!(h[1]["usage"]["input"], 7);
        assert_eq!(h[3]["text"], "⚠ agy: quota");
        let u = usage(&lines, "s1");
        assert_eq!(u["turns"], 2);
        assert_eq!(u["total"]["output"], 2);
    }

    #[test]
    fn a_journal_is_found_by_its_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let dir = tmp.path().join("acp").join("agy");
        let j = journal::Journal::open(
            &dir,
            "s9",
            json!({"session": "s9", "cwd": repo.to_string_lossy()}),
        )
        .unwrap();
        j.mark("turn_started", json!({"uuid": "u1", "text": "hello there"}));
        drop(j);
        assert_eq!(
            journal::meta(&journal::path_for(&dir, "s9")).unwrap()["session"],
            "s9"
        );
        let lines = journal::read(&journal::path_for(&dir, "s9")).unwrap();
        assert_eq!(history(&lines)[0]["text"], "hello there");
    }
}
