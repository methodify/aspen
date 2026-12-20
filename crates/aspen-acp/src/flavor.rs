//! One ACP agent's own ways: its binary, environment, version floor, mode
//! names and tool titles (PROPOSALS-2026-12-S §S2). The core owns the wire
//! and the journal; a flavor only returns values the core sends or reads.

use serde_json::{json, Value};

use aspen_core::{Harness, PermissionMode, Posture, ToolKind};

use crate::caps::AgentInit;

pub trait Flavor: Send + Sync {
    fn harness(&self) -> Harness;
    /// The binary's name on PATH.
    fn binary(&self) -> &'static str;
    /// Arguments that start its ACP server.
    fn args(&self) -> Vec<String>;
    /// The lowest version Aspen runs.
    fn min_version(&self) -> &'static str;
    /// Variables set for the agent.
    fn env(&self) -> Vec<(String, String)>;
    /// Inherited variables taken away (credentials Aspen must not pass on).
    fn env_remove(&self) -> Vec<String>;
    /// The `_meta` sent with `session/new`, `resume`, `load` and `fork`.
    fn session_meta(&self, init: &AgentInit, charter: Option<&str>, eager_mcp: &[&str]) -> Value;
    fn modes(&self) -> Vec<PermissionMode>;
    fn mode_for_posture(&self, posture: Posture) -> Option<String>;
    /// A tool call's kind, when the agent's own name says more than ACP's
    /// `kind` does.
    fn classify_tool(&self, call: &Value) -> Option<ToolKind>;
    /// A permission request that is really a question (its options are
    /// answers, never approvals).
    fn is_question(&self, params: &Value) -> bool;
    /// Aspen's effort word as the agent's `thought_level` value.
    fn effort_value(&self, effort: &str) -> Option<String>;
    /// An error that means the agent needs signing in on this machine.
    fn sign_in_required(&self, code: i64, message: &str) -> bool;
    /// Slash commands the console doesn't offer.
    fn hidden_commands(&self) -> &'static [&'static str];
}

/// Google's Antigravity CLI (`agy acp`).
pub struct Agy;

const AGY_HINT: &str = "agy enforces this mode, and doesn't block file access outside the repo.";

impl Flavor for Agy {
    fn harness(&self) -> Harness {
        Harness::Agy
    }
    fn binary(&self) -> &'static str {
        "agy"
    }
    fn args(&self) -> Vec<String> {
        vec!["acp".into()]
    }
    fn min_version(&self) -> &'static str {
        "1.6.1"
    }
    fn env(&self) -> Vec<(String, String)> {
        // Aspen updates nothing behind the operator's back; neither does agy.
        vec![("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into())]
    }
    fn env_remove(&self) -> Vec<String> {
        std::env::vars()
            .map(|(k, _)| k)
            .filter(|k| {
                k == "GEMINI_API_KEY"
                    || k == "BROWSER"
                    || k.starts_with("GOOGLE_")
                    || k.starts_with("AGY_ACP_")
            })
            .collect()
    }
    fn session_meta(&self, init: &AgentInit, charter: Option<&str>, eager_mcp: &[&str]) -> Value {
        let mut ag = serde_json::Map::new();
        let append = init.meta.pointer("/antigravity/systemPrompt/append") == Some(&json!(true));
        if let (true, Some(c)) = (append, charter.filter(|c| !c.trim().is_empty())) {
            ag.insert("systemPrompt".into(), json!({ "append": c }));
        }
        if !eager_mcp.is_empty() {
            ag.insert("eagerMcpServers".into(), json!(eager_mcp));
        }
        if ag.is_empty() {
            Value::Null
        } else {
            json!({ "antigravity": ag })
        }
    }
    fn modes(&self) -> Vec<PermissionMode> {
        let m = |id: &str, label: &str, hint: &str, posture: Option<Posture>| PermissionMode {
            id: id.into(),
            label: label.into(),
            hint: format!("{hint} {AGY_HINT}"),
            posture,
        };
        vec![
            m(
                "default",
                "default",
                "Commands ask. Edits in the repo can go through, depending on your agy settings.",
                Some(Posture::Ask),
            ),
            m("accept-edits", "accept edits", "Edits in the repo go through; commands ask.", Some(Posture::Edits)),
            m(
                "auto",
                "auto",
                "Edits and the commands agy judges safe go through; it asks before irreversible actions.",
                Some(Posture::Auto),
            ),
            m("plan", "plan", "agy plans before it acts.", Some(Posture::Plan)),
        ]
    }
    fn mode_for_posture(&self, posture: Posture) -> Option<String> {
        Some(
            match posture {
                Posture::Ask => "default",
                Posture::Edits => "accept-edits",
                Posture::Plan => "plan",
                Posture::Auto | Posture::Guarded => "auto",
            }
            .into(),
        )
    }
    fn classify_tool(&self, call: &Value) -> Option<ToolKind> {
        let name = call.get("name").and_then(|n| n.as_str()).unwrap_or("");
        let title = call.get("title").and_then(|n| n.as_str()).unwrap_or("");
        match name {
            "ask_question" => Some(ToolKind::Question),
            "call_mcp_tool" => Some(ToolKind::Mcp),
            "invoke_subagent" => Some(ToolKind::Agent),
            "write_file" => Some(ToolKind::FileWrite),
            n if n.starts_with("mcp_") => Some(ToolKind::Mcp),
            _ if title.starts_with("MCP Tool") => Some(ToolKind::Mcp),
            _ => None,
        }
    }
    fn is_question(&self, params: &Value) -> bool {
        params
            .pointer("/toolCall/toolCallId")
            .and_then(|i| i.as_str())
            .is_some_and(|i| i.starts_with("interaction_"))
    }
    fn effort_value(&self, effort: &str) -> Option<String> {
        match effort {
            "low" | "medium" | "high" | "xhigh" => Some(effort.into()),
            "max" => Some("xhigh".into()),
            "minimal" | "none" => Some("low".into()),
            _ => None,
        }
    }
    fn sign_in_required(&self, code: i64, message: &str) -> bool {
        code == -32000 && message.to_ascii_lowercase().contains("auth")
            || message.starts_with("No browser is available here")
    }
    fn hidden_commands(&self) -> &'static [&'static str] {
        &["compact"]
    }
}

/// The name an agent's MCP tool for one of Aspen's bus tools can carry:
/// the bare name, `mcp_aspen_<tool>`, `MCP Tool aspen.<tool>`, with or
/// without agy's `_<8 hex>` suffix on a renamed server. Returns the bare
/// tool name when the call is one of the `aspen` server's.
pub fn aspen_tool(call: &Value) -> Option<String> {
    let name = call.get("name").and_then(|n| n.as_str()).unwrap_or("");
    let input = call.get("rawInput").unwrap_or(&Value::Null);
    if name == "call_mcp_tool" {
        let server = input
            .get("server")
            .or_else(|| input.get("ServerName"))
            .or_else(|| input.get("server_name"))
            .and_then(|s| s.as_str())?;
        let tool = input
            .get("tool")
            .or_else(|| input.get("ToolName"))
            .or_else(|| input.get("tool_name"))
            .and_then(|s| s.as_str())?;
        return is_aspen_server(server).then(|| tool.to_owned());
    }
    let rest = name.strip_prefix("mcp_aspen_")?;
    // `mcp_aspen_1a2b3c4d_<tool>`: a renamed server.
    if let Some((suffix, tool)) = rest.split_once('_') {
        if suffix.len() == 8 && suffix.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(tool.to_owned());
        }
    }
    (!rest.is_empty()).then(|| rest.to_owned())
}

fn is_aspen_server(s: &str) -> bool {
    s == "aspen"
        || s.strip_prefix("aspen_")
            .is_some_and(|h| h.len() == 8 && h.chars().all(|c| c.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspen_tools_are_known_in_every_form() {
        assert_eq!(
            aspen_tool(&json!({"name":"mcp_aspen_bus_send"})).as_deref(),
            Some("bus_send")
        );
        assert_eq!(
            aspen_tool(&json!({"name":"mcp_aspen_1a2b3c4d_bus_send"})).as_deref(),
            Some("bus_send")
        );
        assert_eq!(
            aspen_tool(
                &json!({"name":"call_mcp_tool","rawInput":{"server":"aspen","tool":"bus_status"}})
            )
            .as_deref(),
            Some("bus_status")
        );
        assert!(aspen_tool(&json!({"name":"mcp_github_create_issue"})).is_none());
        assert!(aspen_tool(&json!({"name":"run_command"})).is_none());
    }

    #[test]
    fn agy_meta_carries_the_charter_and_eager_servers() {
        let init = AgentInit {
            meta: json!({"antigravity":{"systemPrompt":{"append":true}}}),
            ..Default::default()
        };
        let m = Agy.session_meta(&init, Some("be brief"), &["aspen"]);
        assert_eq!(
            m.pointer("/antigravity/systemPrompt/append"),
            Some(&json!("be brief"))
        );
        assert_eq!(
            m.pointer("/antigravity/eagerMcpServers/0"),
            Some(&json!("aspen"))
        );
        // Not advertised: no charter, still the eager list.
        let m = Agy.session_meta(&AgentInit::default(), Some("x"), &["aspen"]);
        assert!(m.pointer("/antigravity/systemPrompt").is_none());
    }

    #[test]
    fn postures_map_to_agy_modes() {
        assert_eq!(
            Agy.mode_for_posture(Posture::Edits).as_deref(),
            Some("accept-edits")
        );
        assert_eq!(
            Agy.mode_for_posture(Posture::Guarded).as_deref(),
            Some("auto")
        );
        assert!(Agy
            .modes()
            .iter()
            .all(|m| m.hint.contains("outside the repo")));
    }
}
