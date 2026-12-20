//! What an ACP agent says about itself at `initialize`, and versions.

use serde_json::Value;

/// The `initialize` result, read once.
#[derive(Debug, Clone, Default)]
pub struct AgentInit {
    pub protocol_version: u64,
    pub name: String,
    pub version: Option<String>,
    pub load: bool,
    pub resume: bool,
    pub close: bool,
    pub list: bool,
    pub fork: bool,
    pub additional_directories: bool,
    pub image: bool,
    /// The agent's own `_meta` (agy: `antigravity.systemPrompt.append`, …).
    pub meta: Value,
    pub raw: Value,
}

impl AgentInit {
    pub fn parse(r: &Value) -> AgentInit {
        let caps = r.get("agentCapabilities").cloned().unwrap_or(Value::Null);
        let sc = caps
            .get("sessionCapabilities")
            .cloned()
            .unwrap_or(Value::Null);
        let has = |k: &str| {
            sc.get(k)
                .is_some_and(|v| !v.is_null() && v != &Value::Bool(false))
        };
        AgentInit {
            protocol_version: r
                .get("protocolVersion")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            name: r
                .pointer("/agentInfo/name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned(),
            version: r
                .pointer("/agentInfo/version")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
            load: caps
                .get("loadSession")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
                || has("load"),
            resume: has("resume"),
            close: has("close"),
            list: has("list"),
            fork: has("fork"),
            additional_directories: has("additionalDirectories"),
            image: caps
                .pointer("/promptCapabilities/image")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            meta: caps.get("_meta").cloned().unwrap_or(Value::Null),
            raw: r.clone(),
        }
    }
}

/// A dotted version as numbers ("1.6.1" → [1, 6, 1]); text after the
/// numbers (a "-beta") is ignored.
pub fn version_parts(v: &str) -> Vec<u64> {
    v.trim()
        .trim_start_matches('v')
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()
        .unwrap_or("")
        .split('.')
        .filter_map(|p| p.parse().ok())
        .collect()
}

/// `have` is at least `need`.
pub fn version_at_least(have: &str, need: &str) -> bool {
    let (a, b) = (version_parts(have), version_parts(need));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn versions_compare_by_number() {
        assert!(version_at_least("1.6.1", "1.6.1"));
        assert!(version_at_least("1.10.0", "1.6.1"));
        assert!(!version_at_least("1.5.26", "1.6.1"));
        assert!(!version_at_least("1.4.3", "1.6.1"));
        assert!(version_at_least("v2.0.0-beta", "1.6.1"));
    }

    #[test]
    fn agy_initialize_is_read() {
        let r = json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true},
            "sessionCapabilities":{"resume":{},"close":{},"load":{},"list":{},"additionalDirectories":{},"fork":{}},
            "_meta":{"antigravity":{"systemPrompt":{"append":true}}}},
            "agentInfo":{"name":"Antigravity ACP Server","version":"1.6.1"}});
        let i = AgentInit::parse(&r);
        assert_eq!(i.protocol_version, 1);
        assert_eq!(i.version.as_deref(), Some("1.6.1"));
        assert!(i.load && i.resume && i.close && i.list && i.fork && i.image);
        assert_eq!(
            i.meta.pointer("/antigravity/systemPrompt/append"),
            Some(&json!(true))
        );
    }
}
