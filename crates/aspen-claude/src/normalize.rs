//! Stream-plane frames → the normalized `SessionEvent` vocabulary.
//!
//! Control-plane frames never reach this module; `session` peels them first.
//! Unknown frame types become `Raw`, never errors (forward-compat rule:
//! ignore unknown types/subtypes/fields — reference §11).

use aspen_core::SessionEvent;
use serde_json::Value;

fn s(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(|x| x.as_str()).map(str::to_owned)
}

/// One inbound stream frame may yield several normalized events (an
/// assistant envelope carrying two tool_use blocks yields two `ToolUse`s
/// plus the `AssistantMessage` snapshot).
pub fn normalize(frame: Value) -> Vec<SessionEvent> {
    let ty = frame.get("type").and_then(|t| t.as_str()).unwrap_or("");
    // A subagent's traffic rides the same stream, marked with the parent
    // Agent call's `parent_tool_use_id` (reference §5.2). It is not the
    // session's own conversation: its text, deltas and tool results never
    // become transcript events (they painted a subagent's web searches
    // into the main transcript). Its tool calls do pass, still marked, so
    // a consumer can show "subagents working" without showing the work.
    if s(&frame, "parent_tool_use_id").is_some() {
        return match ty {
            "assistant" => normalize_assistant(frame)
                .into_iter()
                .filter(|e| matches!(e, SessionEvent::ToolUse { .. }))
                .collect(),
            _ => vec![],
        };
    }
    match ty {
        "stream_event" => normalize_stream_event(&frame),
        "assistant" => normalize_assistant(frame),
        "user" => normalize_user(frame),
        "result" => vec![normalize_result(frame)],
        "system" => normalize_system(frame),
        "rate_limit_event" => match usage_limit(frame.get("rate_limit_info")) {
            Some(e) => vec![e],
            None => vec![SessionEvent::Status { raw: frame }],
        },
        "tool_progress" | "tool_use_summary" => {
            vec![SessionEvent::Status { raw: frame }]
        }
        "keep_alive" => vec![],
        _ => vec![SessionEvent::Raw { raw: frame }],
    }
}

/// A `rate_limit_info` as a neutral usage-limit event: `rejected` stops
/// the agent unless extra usage is allowed or in use; `allowed` and
/// `allowed_warning` let it go on. Anything else says nothing.
fn usage_limit(info: Option<&Value>) -> Option<SessionEvent> {
    let info = info?;
    let status = info.get("status").and_then(|x| x.as_str())?;
    let overage = matches!(
        info.get("overageStatus").and_then(|x| x.as_str()),
        Some("allowed" | "allowed_warning")
    ) || info.get("isUsingOverage").and_then(|x| x.as_bool()) == Some(true)
        || info.get("overageInUse").and_then(|x| x.as_bool()) == Some(true);
    let blocked = match status {
        "rejected" => !overage,
        "allowed" | "allowed_warning" => false,
        _ => return None,
    };
    Some(SessionEvent::UsageLimit {
        limit: info
            .get("rateLimitType")
            .and_then(|x| x.as_str())
            .unwrap_or("usage")
            .to_owned(),
        blocked,
        resets_at: info
            .get("resetsAt")
            .and_then(|x| x.as_f64())
            .filter(|t| *t > 0.0),
    })
}

fn normalize_stream_event(frame: &Value) -> Vec<SessionEvent> {
    let event = frame.get("event").cloned().unwrap_or(Value::Null);
    let ety = event.get("type").and_then(|t| t.as_str()).unwrap_or("");
    if ety == "content_block_delta" {
        if let Some(delta) = event.get("delta") {
            let dty = delta.get("type").and_then(|t| t.as_str()).unwrap_or("");
            let text_key = match dty {
                "text_delta" => Some(("text", false)),
                "thinking_delta" => Some(("thinking", true)),
                _ => None,
            };
            if let Some((key, thinking)) = text_key {
                if let Some(text) = delta.get(key).and_then(|t| t.as_str()) {
                    return vec![SessionEvent::TextDelta {
                        text: text.to_owned(),
                        thinking,
                    }];
                }
            }
        }
    }
    // Boundaries (message_start/stop, content_block_start/stop) matter to a
    // renderer; pass them through as Raw so the UI layer can use them.
    vec![SessionEvent::Raw { raw: frame.clone() }]
}

fn normalize_assistant(frame: Value) -> Vec<SessionEvent> {
    let mut out = Vec::new();
    let message_id = frame
        .get("message")
        .and_then(|m| m.get("id"))
        .and_then(|i| i.as_str())
        .map(str::to_owned);
    let parent = s(&frame, "parent_tool_use_id");
    if let Some(blocks) = frame
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_array())
    {
        for b in blocks {
            if b.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                let tool_name = s(b, "name").unwrap_or_default();
                let input = b.get("input").cloned().unwrap_or(Value::Null);
                let tool_kind = crate::adapter::classify(&tool_name, &input);
                let (summary, path, command) = crate::adapter::describe(&tool_name, &input);
                out.push(SessionEvent::ToolUse {
                    tool_use_id: s(b, "id").unwrap_or_default(),
                    tool_name,
                    input,
                    parent_tool_use_id: parent.clone(),
                    tool_kind,
                    summary,
                    path,
                    command,
                });
            }
        }
    }
    // A turn a usage limit stopped ends on a synthetic message that
    // carries the limit (the CLI throttles repeated rate_limit_events).
    if frame.get("error").and_then(|e| e.as_str()) == Some("rate_limit") {
        let ev = usage_limit(frame.pointer("/api_error_params/rate_limit_info"));
        match ev {
            Some(e) => out.push(e),
            None if frame.get("api_error_params").is_none() => out.push(SessionEvent::UsageLimit {
                limit: "usage".to_owned(),
                blocked: true,
                resets_at: None,
            }),
            None => {}
        }
    }
    // A turn the sign-in stopped ends on a synthetic message the same way
    // ("Invalid API key · Please run /login"; PROPOSALS-2026-12-I §I2).
    if frame.get("error").and_then(|e| e.as_str()) == Some("authentication_failed") {
        out.push(SessionEvent::SignInFailed);
    }
    out.push(SessionEvent::AssistantMessage {
        message_id,
        raw: frame,
    });
    out
}

fn normalize_user(frame: Value) -> Vec<SessionEvent> {
    if frame.get("isReplay").and_then(|b| b.as_bool()) == Some(true) {
        return vec![SessionEvent::UserReplay {
            uuid: s(&frame, "uuid").unwrap_or_default(),
        }];
    }
    // Tool results arrive inside user-typed envelopes (reference §5.2).
    let mut out = Vec::new();
    if let Some(blocks) = frame
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_array())
    {
        for b in blocks {
            if b.get("type").and_then(|t| t.as_str()) == Some("tool_result") {
                out.push(SessionEvent::ToolResult {
                    tool_use_id: s(b, "tool_use_id"),
                    raw: b.clone(),
                });
            }
        }
    }
    if out.is_empty() {
        out.push(SessionEvent::Raw { raw: frame });
    }
    out
}

fn normalize_result(frame: Value) -> SessionEvent {
    SessionEvent::TurnEnded {
        subtype: s(&frame, "subtype").unwrap_or_else(|| "unknown".into()),
        duration_ms: frame.get("duration_ms").and_then(|d| d.as_u64()),
        // Session-cumulative, not per-turn — label it that way in any UI
        // (the $0.58-for-92-tokens museum entry).
        total_cost_usd: frame.get("total_cost_usd").and_then(|d| d.as_f64()),
        result_text: s(&frame, "result"),
        usage: crate::adapter::turn_usage(&frame),
        raw: frame,
    }
}

fn normalize_system(frame: Value) -> Vec<SessionEvent> {
    match frame.get("subtype").and_then(|t| t.as_str()).unwrap_or("") {
        "init" => {
            // The first MCP picture (name + status only; `mcp_status`
            // fills the rest when the node asks).
            let servers: Vec<aspen_core::McpServerState> = frame
                .get("mcp_servers")
                .and_then(|a| a.as_array())
                .map(|a| a.iter().map(crate::adapter::mcp_state_from).collect())
                .unwrap_or_default();
            let mut out = vec![SessionEvent::RuntimeInit {
                session_id: s(&frame, "session_id").unwrap_or_default(),
                model: s(&frame, "model"),
                raw: frame,
            }];
            if !servers.is_empty() {
                out.push(SessionEvent::McpChanged { servers });
            }
            out
        }
        _ => vec![SessionEvent::Status { raw: frame }],
    }
}

#[cfg(test)]
mod subagent_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn subagent_frames_yield_only_marked_tool_uses() {
        let assistant = json!({
            "type": "assistant", "parent_tool_use_id": "toolu_parent",
            "message": { "id": "m1", "content": [
                { "type": "text", "text": "searching…" },
                { "type": "tool_use", "id": "tu_sub", "name": "WebFetch", "input": { "url": "https://x" } }
            ] }
        });
        let evs = normalize(assistant);
        assert_eq!(evs.len(), 1);
        assert!(
            matches!(&evs[0], SessionEvent::ToolUse { parent_tool_use_id: Some(p), .. } if p == "toolu_parent")
        );
        let result = json!({
            "type": "user", "parent_tool_use_id": "toolu_parent",
            "message": { "content": [ { "type": "tool_result", "tool_use_id": "tu_sub", "content": "ok" } ] }
        });
        assert!(normalize(result).is_empty());
        let delta = json!({
            "type": "stream_event", "parent_tool_use_id": "toolu_parent",
            "event": { "type": "content_block_delta", "delta": { "type": "text_delta", "text": "hi" } }
        });
        assert!(normalize(delta).is_empty());
        // The session's own frames are untouched.
        let own = json!({
            "type": "assistant", "parent_tool_use_id": null,
            "message": { "id": "m2", "content": [ { "type": "text", "text": "mine" } ] }
        });
        assert!(normalize(own)
            .iter()
            .any(|e| matches!(e, SessionEvent::AssistantMessage { .. })));
    }

    #[test]
    fn usage_limits_become_neutral_events() {
        let hit = serde_json::json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1779846000,"rateLimitType":"five_hour","overageStatus":"rejected"}});
        match normalize(hit).as_slice() {
            [SessionEvent::UsageLimit {
                limit,
                blocked: true,
                resets_at: Some(t),
            }] => {
                assert_eq!(limit, "five_hour");
                assert_eq!(*t, 1779846000.0);
            }
            other => panic!("{other:?}"),
        }
        let overage = serde_json::json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","isUsingOverage":true}});
        assert!(matches!(
            normalize(overage).as_slice(),
            [SessionEvent::UsageLimit { blocked: false, .. }]
        ));
        let ok =
            serde_json::json!({"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}});
        assert!(matches!(
            normalize(ok).as_slice(),
            [SessionEvent::UsageLimit { blocked: false, .. }]
        ));
        let signed_out = serde_json::json!({"type":"assistant","error":"authentication_failed","message":{"model":"<synthetic>","content":[{"type":"text","text":"Invalid API key · Please run /login"}]}});
        assert!(normalize(signed_out)
            .iter()
            .any(|e| matches!(e, SessionEvent::SignInFailed)));
        let stopped = serde_json::json!({"type":"assistant","error":"rate_limit","message":{"model":"<synthetic>","content":[]},"api_error_params":{"rate_limit_info":{"status":"rejected","rateLimitType":"seven_day","resetsAt":5}}});
        let ev = normalize(stopped);
        assert!(
            matches!(&ev[0], SessionEvent::UsageLimit { blocked: true, limit, .. } if limit == "seven_day")
        );
        assert!(matches!(&ev[1], SessionEvent::AssistantMessage { .. }));
    }
}
