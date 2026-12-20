//! ACP `session/update` → `SessionEvent` (PROPOSALS-2026-12-S §S1). Pure:
//! the live session and the tests feed it the same messages.
//!
//! Agent text streams as chunks keyed by `messageId`; a snapshot in the
//! console's envelope (`{id, content:[…]}`, as the other adapters emit)
//! goes out when the message ends: a new message id, a tool call, or the
//! end of the turn.

use std::collections::HashSet;

use serde_json::{json, Value};

use aspen_core::{SessionEvent, ToolKind};

use crate::flavor::Flavor;

/// What ACP's `kind` says a tool does.
pub fn kind_of(call: &Value, flavor: &dyn Flavor) -> ToolKind {
    if let Some(k) = flavor.classify_tool(call) {
        return k;
    }
    match call.get("kind").and_then(|k| k.as_str()).unwrap_or("") {
        "read" => ToolKind::FileRead,
        "edit" | "delete" | "move" => ToolKind::FileEdit,
        "search" => ToolKind::Search,
        "execute" => ToolKind::Shell,
        "fetch" => ToolKind::Web,
        _ => ToolKind::Other,
    }
}

/// The tool's name: the agent's own (agy sends `name`), else its title.
pub fn name_of(call: &Value) -> String {
    call.get("name")
        .or_else(|| call.get("title"))
        .and_then(|n| n.as_str())
        .unwrap_or("tool")
        .to_owned()
}

/// A finished tool call's text: its content blocks, else its raw output.
pub fn result_text(call: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    for c in call
        .get("content")
        .and_then(|c| c.as_array())
        .into_iter()
        .flatten()
    {
        match c.get("type").and_then(|t| t.as_str()) {
            Some("content") => {
                if let Some(t) = c.pointer("/content/text").and_then(|t| t.as_str()) {
                    parts.push(t.to_owned());
                }
            }
            Some("diff") => {
                let p = c.get("path").and_then(|p| p.as_str()).unwrap_or("a file");
                parts.push(if c.get("oldText").is_some_and(|o| !o.is_null()) {
                    format!("edited {p}")
                } else {
                    format!("wrote {p}")
                });
            }
            Some("terminal") => parts.push("(terminal output)".into()),
            _ => {}
        }
    }
    if parts.is_empty() {
        match call.get("rawOutput") {
            Some(Value::String(s)) => parts.push(s.clone()),
            Some(v) if !v.is_null() && v != &json!({}) => parts.push(v.to_string()),
            _ => {}
        }
    }
    parts.join("\n")
}

/// ACP plan entries as Claude's todo list, so the console draws the same
/// card (decision 9).
pub fn todos_of(entries: &Value) -> Value {
    let todos: Vec<Value> = entries
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| {
            let content = e.get("content").and_then(|c| c.as_str()).unwrap_or("");
            json!({
                "content": content,
                "activeForm": content,
                "status": e.get("status").and_then(|s| s.as_str()).unwrap_or("pending"),
            })
        })
        .collect();
    json!({ "todos": todos })
}

/// Neutral usage from an ACP prompt response's `usage`.
pub fn usage_of(u: &Value) -> Value {
    if u.is_null() {
        return Value::Null;
    }
    let n = |k: &str| u.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
    json!({
        "input": n("inputTokens"),
        "output": n("outputTokens") + n("thoughtTokens"),
        "cache_read": n("cachedReadTokens"),
        "cache_create": n("cachedWriteTokens"),
    })
}

/// The live reader's state for one session.
#[derive(Default)]
pub struct Norm {
    /// Prefix for message ids, so ids from different sessions never meet.
    pub prefix: String,
    pub model: Option<String>,
    cur: Option<String>,
    text: String,
    thinking: String,
    settled: HashSet<String>,
    plans: u32,
    /// Context in use and its size, from `usage_update`.
    pub context: Option<(u64, u64)>,
    pub title: Option<String>,
    pub commands: Vec<Value>,
    pub config: Value,
    pub mode: Option<String>,
}

impl Norm {
    pub fn new(prefix: &str) -> Norm {
        Norm {
            prefix: prefix.to_owned(),
            ..Default::default()
        }
    }

    /// The open message as a snapshot, when there is one.
    pub fn flush(&mut self) -> Option<SessionEvent> {
        if self.text.is_empty() && self.thinking.is_empty() {
            self.cur = None;
            return None;
        }
        let id = format!(
            "{}{}",
            self.prefix,
            self.cur.take().unwrap_or_else(|| "msg".into())
        );
        let mut content = Vec::new();
        if !self.thinking.is_empty() {
            content.push(
                json!({ "type": "thinking", "thinking": std::mem::take(&mut self.thinking) }),
            );
        }
        if !self.text.is_empty() {
            content.push(json!({ "type": "text", "text": std::mem::take(&mut self.text) }));
        }
        Some(SessionEvent::AssistantMessage {
            message_id: Some(id.clone()),
            raw: json!({ "id": id, "role": "assistant", "model": self.model, "content": content }),
        })
    }

    fn open(&mut self, id: Option<&str>, out: &mut Vec<SessionEvent>) {
        let id = id.map(str::to_owned);
        if id.is_some() && id != self.cur {
            out.extend(self.flush());
            self.cur = id;
        }
    }

    fn tool_use(&self, u: &Value, flavor: &dyn Flavor) -> SessionEvent {
        let id = u
            .get("toolCallId")
            .and_then(|i| i.as_str())
            .unwrap_or("")
            .to_owned();
        let kind = kind_of(u, flavor);
        let title = u.get("title").and_then(|t| t.as_str()).map(str::to_owned);
        let path = u
            .pointer("/locations/0/path")
            .and_then(|p| p.as_str())
            .map(str::to_owned);
        let input = u.get("rawInput").cloned().unwrap_or_else(|| json!({}));
        let command = (kind == ToolKind::Shell).then(|| {
            input
                .get("CommandLine")
                .or_else(|| input.get("command"))
                .and_then(|c| c.as_str())
                .map(str::to_owned)
                .or_else(|| title.clone())
                .unwrap_or_default()
        });
        SessionEvent::ToolUse {
            tool_use_id: id,
            tool_name: name_of(u),
            input,
            parent_tool_use_id: None,
            tool_kind: kind,
            summary: title,
            path,
            command,
        }
    }

    fn tool_result(&mut self, u: &Value) -> Option<SessionEvent> {
        let id = u.get("toolCallId").and_then(|i| i.as_str())?.to_owned();
        let status = u.get("status").and_then(|s| s.as_str()).unwrap_or("");
        if !matches!(status, "completed" | "failed") || !self.settled.insert(id.clone()) {
            return None;
        }
        Some(SessionEvent::ToolResult {
            tool_use_id: Some(id.clone()),
            raw: json!({ "tool_use_id": id, "content": result_text(u), "is_error": status == "failed" }),
        })
    }

    /// One `session/update` notification's `update`.
    pub fn update(&mut self, u: &Value, flavor: &dyn Flavor) -> Vec<SessionEvent> {
        let mut out = Vec::new();
        let kind = u
            .get("sessionUpdate")
            .and_then(|k| k.as_str())
            .unwrap_or("");
        match kind {
            "agent_message_chunk" | "agent_thought_chunk" => {
                let thinking = kind == "agent_thought_chunk";
                self.open(u.get("messageId").and_then(|m| m.as_str()), &mut out);
                if let Some(t) = u.pointer("/content/text").and_then(|t| t.as_str()) {
                    if thinking {
                        self.thinking.push_str(t);
                    } else {
                        self.text.push_str(t);
                    }
                    out.push(SessionEvent::TextDelta {
                        text: t.to_owned(),
                        thinking,
                    });
                }
            }
            "tool_call" => {
                out.extend(self.flush());
                out.push(self.tool_use(u, flavor));
                out.extend(self.tool_result(u));
            }
            "tool_call_update" => {
                out.extend(self.tool_result(u));
            }
            "plan" => {
                out.extend(self.flush());
                self.plans += 1;
                let id = format!("{}plan-{}", self.prefix, self.plans);
                out.push(SessionEvent::ToolUse {
                    tool_use_id: id.clone(),
                    tool_name: "TodoWrite".into(),
                    input: todos_of(u.get("entries").unwrap_or(&Value::Null)),
                    parent_tool_use_id: None,
                    tool_kind: ToolKind::Other,
                    summary: Some("plan".into()),
                    path: None,
                    command: None,
                });
                out.push(SessionEvent::ToolResult {
                    tool_use_id: Some(id.clone()),
                    raw: json!({ "tool_use_id": id, "content": "plan updated", "is_error": false }),
                });
            }
            "usage_update" => {
                let used = u.get("used").and_then(|v| v.as_u64()).unwrap_or(0);
                let size = u.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                self.context = Some((used, size));
                out.push(SessionEvent::Status {
                    raw: json!({ "type": "context", "used": used, "size": size }),
                });
            }
            "session_info_update" => {
                if let Some(t) = u.get("title").and_then(|t| t.as_str()) {
                    self.title = Some(t.to_owned());
                }
                out.push(SessionEvent::Status { raw: u.clone() });
            }
            "available_commands_update" => {
                let hidden = flavor.hidden_commands();
                self.commands = u
                    .get("availableCommands")
                    .and_then(|c| c.as_array())
                    .into_iter()
                    .flatten()
                    .filter(|c| {
                        !c.get("name")
                            .and_then(|n| n.as_str())
                            .is_some_and(|n| hidden.contains(&n))
                    })
                    .cloned()
                    .collect();
            }
            "config_option_update" => {
                self.config = u.get("configOptions").cloned().unwrap_or(Value::Null);
                self.read_config();
                out.push(SessionEvent::Status { raw: u.clone() });
            }
            "current_mode_update" => {
                self.mode = u
                    .get("currentModeId")
                    .or_else(|| u.get("modeId"))
                    .and_then(|m| m.as_str())
                    .map(str::to_owned);
                out.push(SessionEvent::Status { raw: u.clone() });
            }
            // Replays of the conversation (session/load): the store reads
            // them; live they don't occur.
            "user_message_chunk" => {}
            _ => out.push(SessionEvent::Raw { raw: u.clone() }),
        }
        out
    }

    /// Model and mode from the config options (`category` model / mode).
    /// The current model's display name ("Gemini Neon"), as the config's
    /// options name it.
    pub fn model_name(&self) -> Option<String> {
        let o = self
            .config
            .as_array()?
            .iter()
            .find(|o| o.get("category").and_then(|c| c.as_str()) == Some("model"))?;
        let cur = o.get("currentValue")?.as_str()?;
        o.get("options")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .find(|x| x.get("value").and_then(|v| v.as_str()) == Some(cur))
            .and_then(|x| x.get("name").and_then(|n| n.as_str()))
            .map(str::to_owned)
    }

    pub fn read_config(&mut self) {
        for o in self.config.as_array().into_iter().flatten() {
            let cur = o
                .get("currentValue")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            match o.get("category").and_then(|c| c.as_str()) {
                Some("model") => self.model = cur,
                Some("mode") => self.mode = cur,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flavor::Agy;

    fn fixture(name: &str) -> Vec<Value> {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/agy-1.6.1")
            .join(name);
        std::fs::read_to_string(p)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect()
    }

    fn updates(lines: &[Value]) -> Vec<Value> {
        lines
            .iter()
            .filter(|l| l["dir"] == "in" && l["msg"]["method"] == "session/update")
            .map(|l| l["msg"]["params"]["update"].clone())
            .collect()
    }

    fn run(name: &str) -> (Norm, Vec<SessionEvent>) {
        let mut n = Norm::new("s-");
        let mut ev = Vec::new();
        for u in updates(&fixture(name)) {
            ev.extend(n.update(&u, &Agy));
        }
        ev.extend(n.flush());
        (n, ev)
    }

    #[test]
    fn turns_with_an_edit_become_text_a_tool_and_snapshots() {
        let (n, ev) = run("new-turns-edit.ndjson");
        let snaps: Vec<&Value> = ev
            .iter()
            .filter_map(|e| match e {
                SessionEvent::AssistantMessage { raw, .. } => Some(raw),
                _ => None,
            })
            .collect();
        assert_eq!(snaps[0]["content"][0]["text"], "hello");
        assert_eq!(snaps[0]["id"], "s-step-1");
        // The thought before the tool call is its own snapshot.
        assert_eq!(snaps[1]["content"][0]["type"], "thinking");
        assert!(snaps[2]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("a.txt"));
        let tool = ev.iter().find_map(|e| match e {
            SessionEvent::ToolUse {
                tool_name,
                tool_kind,
                path,
                ..
            } => Some((tool_name.clone(), *tool_kind, path.clone())),
            _ => None,
        });
        assert_eq!(
            tool,
            Some((
                "write_file".into(),
                ToolKind::FileWrite,
                Some("/work/a.txt".into())
            ))
        );
        let res = ev.iter().find_map(|e| match e {
            SessionEvent::ToolResult { raw, .. } => Some(raw.clone()),
            _ => None,
        });
        assert_eq!(res.unwrap()["content"], "wrote /work/a.txt");
        assert_eq!(n.title.as_deref(), Some("Greeting Request Test"));
        assert_eq!(n.context.map(|c| c.1), Some(1048576));
        assert!(!n.commands.iter().any(|c| c["name"] == "compact"));
    }

    #[test]
    fn a_denied_command_is_a_failed_shell_call() {
        let (_, ev) = run("shell-deny-question.ndjson");
        let shell = ev.iter().find_map(|e| match e {
            SessionEvent::ToolUse {
                tool_kind: ToolKind::Shell,
                command,
                ..
            } => command.clone(),
            _ => None,
        });
        assert_eq!(shell.as_deref(), Some("ls -la"));
        let failed = ev.iter().find_map(|e| match e {
            SessionEvent::ToolResult { raw, .. } if raw["is_error"] == true => {
                Some(raw["content"].as_str().unwrap().to_owned())
            }
            _ => None,
        });
        assert!(failed.unwrap().contains("user denied permission"));
        assert!(ev.iter().any(|e| matches!(
            e,
            SessionEvent::ToolUse {
                tool_kind: ToolKind::Question,
                ..
            }
        )));
    }

    #[test]
    fn plans_are_todo_cards_and_usage_is_neutral() {
        let mut n = Norm::new("");
        let ev = n.update(
            &json!({"sessionUpdate":"plan","entries":[{"content":"read","priority":"high","status":"completed"},{"content":"write","priority":"low","status":"in_progress"}]}),
            &Agy,
        );
        match &ev[0] {
            SessionEvent::ToolUse {
                tool_name, input, ..
            } => {
                assert_eq!(tool_name, "TodoWrite");
                assert_eq!(input["todos"][1]["status"], "in_progress");
            }
            other => panic!("{other:?}"),
        }
        let u = usage_of(
            &json!({"inputTokens":10,"outputTokens":3,"thoughtTokens":2,"cachedReadTokens":5}),
        );
        assert_eq!(
            u,
            json!({"input":10,"output":5,"cache_read":5,"cache_create":0})
        );
    }

    #[test]
    fn names_the_current_model() {
        let mut n = Norm::new("x-");
        n.config = json!([{"category": "model", "currentValue": "gemini-4-neon", "id": "model",
            "options": [{"name": "Gemini Neon", "value": "gemini-4-neon"}, {"name": "Gemini Carbon", "value": "gemini-4-carbon"}]}]);
        assert_eq!(n.model_name().as_deref(), Some("Gemini Neon"));
        n.config = Value::Null;
        assert_eq!(n.model_name(), None);
    }
}
