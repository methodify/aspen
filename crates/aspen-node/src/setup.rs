//! What an agent is set to run with, and what it says it runs (w-52f1):
//! its model, permission mode, and runtime version, for the console's
//! list of every agent. The two can differ: a model picked now answers
//! from the next turn, and a person can type `/model` in the chat.

use std::path::Path;
use std::sync::Arc;

use aspen_core::{Harness, RuntimeInfo};
use serde_json::{json, Value};

use crate::node::{ManagedSession, NodeInner};
use crate::store::AgentRow;

/// A model someone picked; "default" and nothing are the same.
pub fn picked(m: Option<&str>) -> Option<&str> {
    m.map(str::trim)
        .filter(|m| !m.is_empty() && *m != "default")
}

/// The model this runtime uses for a setting, when it said so: Claude names
/// it on each entry of its list, and Codex names the one it started on.
fn resolves(harness: Harness, info: &RuntimeInfo, set: Option<&str>) -> Option<String> {
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    match harness {
        Harness::Claude => {
            let want = set.unwrap_or("default");
            let entry = info
                .models
                .iter()
                .find(|m| m.get("value").and_then(Value::as_str) == Some(want));
            text(entry.and_then(|m| m.get("resolvedModel")))
                // An alias that it doesn't list can't be told.
                .or_else(|| set.filter(|m| m.starts_with("claude-")).map(str::to_owned))
        }
        Harness::Codex => set
            .map(str::to_owned)
            .or_else(|| text(info.raw.get("default_model"))),
        _ => set.map(str::to_owned).or_else(|| info.model.clone()),
    }
}

/// The permission mode of a running agent.
fn mode(s: &ManagedSession, info: &RuntimeInfo) -> Option<String> {
    let seen = s.summary.lock().unwrap().mode.clone();
    seen.or_else(|| info.mode.clone()).or_else(|| {
        info.raw
            .get("current_permission_mode")
            .and_then(Value::as_str)
            .map(str::to_owned)
    })
}

/// A running agent's mode, from whoever changed it.
pub fn mode_is(s: &ManagedSession, mode: &str) {
    let mut w = s.summary.lock().unwrap();
    if w.mode.as_deref() != Some(mode) {
        w.mode = Some(mode.to_owned());
        drop(w);
        s.handle.host_memo("mode", json!(mode));
    }
}

/// A reply named its model.
pub fn answered_with(inner: &NodeInner, s: &ManagedSession, model: &str) {
    {
        let mut w = s.summary.lock().unwrap();
        if w.ran_model.as_deref() == Some(model) {
            return;
        }
        w.ran_model = Some(model.to_owned());
    }
    if let Err(e) = inner.store.set_agent_ran_model(&s.name, model) {
        tracing::warn!(agent = %s.name, err = %e, "the model it answered with isn't kept");
    }
}

/// One agent's row in the list.
pub fn of(inner: &NodeInner, a: &AgentRow, live: Option<&Arc<ManagedSession>>) -> Value {
    let (model, ran) = inner.store.agent_models(&a.name);
    let info = live.map(|s| s.handle.runtime_info());
    let mode = live.zip(info.as_ref()).and_then(|(s, i)| mode(s, i));
    let known = mode.as_deref().and_then(|m| {
        let all = inner.adapter(a.harness)?.permission_modes();
        all.into_iter().find(|p| p.id == m)
    });
    json!({
        "model": model,
        "resolves": info.as_ref().and_then(|i| resolves(a.harness, i, model.as_deref())),
        "ran_model": ran,
        "mode": mode,
        "mode_label": known.as_ref().map(|p| p.label.clone()),
        "posture": known.and_then(|p| p.posture),
        "version": live.and_then(|s| crate::runtimes::started_with(inner, s)),
    })
}

/// The model the last reply in a transcript names, read from its end.
fn last_model(path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 2 << 20;
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut buf = Vec::new();
    f.take(TAIL).read_to_end(&mut buf).ok()?;
    buf.split(|b| *b == b'\n').rev().find_map(model_in_line)
}

fn model_in_line(line: &[u8]) -> Option<String> {
    // Most lines name no model: don't parse those.
    if !line.windows(7).any(|w| w == b"\"model\"") {
        return None;
    }
    let v: Value = serde_json::from_slice(line).ok()?;
    let m = match v.get("type").and_then(Value::as_str)? {
        "assistant" if v.get("isSidechain") != Some(&json!(true)) => v.pointer("/message/model"),
        "turn_context" => v.pointer("/payload/model"),
        _ => None,
    }?
    .as_str()?;
    (!m.is_empty() && !m.starts_with('<')).then(|| m.to_owned())
}

/// Once after an update to this version: the model each agent last answered
/// with, for the ones that Aspen hasn't heard answer since.
pub fn fill(inner: &Arc<NodeInner>) {
    let inner = inner.clone();
    tokio::task::spawn_blocking(move || {
        for a in inner.store.agents().unwrap_or_default() {
            let Some(sid) = a.session_id.as_deref() else {
                continue;
            };
            if inner.store.agent_models(&a.name).1.is_some() {
                continue;
            }
            let path = inner.store_for(a.harness).main_path(&a.repo, sid);
            if let Some(m) = last_model(&path) {
                let _ = inner.store.fill_agent_ran_model(&a.name, &m);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_resolves_as_its_runtime_says() {
        let claude = RuntimeInfo {
            models: vec![
                json!({ "value": "default", "resolvedModel": "claude-opus-5-6[1m]" }),
                json!({ "value": "opus", "resolvedModel": "claude-opus-5-5" }),
            ],
            ..Default::default()
        };
        let r = |set| resolves(Harness::Claude, &claude, set);
        assert_eq!(r(None).as_deref(), Some("claude-opus-5-6[1m]"));
        assert_eq!(r(Some("opus")).as_deref(), Some("claude-opus-5-5"));
        assert_eq!(
            r(Some("claude-haiku-5-5")).as_deref(),
            Some("claude-haiku-5-5")
        );
        assert_eq!(r(Some("sonnet")), None);
        let codex = RuntimeInfo {
            raw: json!({ "default_model": "gpt-6-astra" }),
            ..Default::default()
        };
        assert_eq!(
            resolves(Harness::Codex, &codex, None).as_deref(),
            Some("gpt-6-astra")
        );
    }

    #[test]
    fn a_pick_is_kept_and_a_reply_isnt_overwritten_by_a_transcript() {
        let st = crate::store::BusStore::open_in_memory().unwrap();
        for n in ["a@r", "b@r"] {
            st.register_agent(n, Path::new("/r"), "r", "s", None, None, Harness::Claude)
                .unwrap();
        }
        st.set_agent_model("a@r", Some("opus")).unwrap();
        st.set_agent_ran_model("a@r", "claude-opus-5-6").unwrap();
        st.fill_agent_ran_model("a@r", "claude-opus-5-5").unwrap();
        st.fill_agent_ran_model("b@r", "claude-opus-5-5").unwrap();
        // Started again.
        st.register_agent(
            "a@r",
            Path::new("/r"),
            "r",
            "s",
            None,
            None,
            Harness::Claude,
        )
        .unwrap();
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(
            st.agent_models("a@r"),
            (some("opus"), some("claude-opus-5-6"))
        );
        assert_eq!(st.agent_models("b@r"), (None, some("claude-opus-5-5")));
        st.carry_setup("a@r", "b@r").unwrap();
        assert_eq!(st.agent_models("b@r").0, some("opus"));
        assert_eq!(st.agent_models("nobody@r"), (None, None));
    }

    #[test]
    fn the_last_reply_in_a_transcript_names_the_model() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let lines = [
            json!({ "type": "assistant", "message": { "model": "claude-opus-5-5" } }),
            json!({ "type": "assistant", "message": { "model": "claude-opus-5-6" } }),
            json!({ "type": "assistant", "isSidechain": true, "message": { "model": "claude-haiku-5-5" } }),
            json!({ "type": "assistant", "message": { "model": "<synthetic>" } }),
            json!({ "type": "user", "message": { "content": "the \"model\" is \"x\"" } }),
        ];
        std::fs::write(&p, lines.map(|l| l.to_string()).join("\n")).unwrap();
        assert_eq!(last_model(&p).as_deref(), Some("claude-opus-5-6"));
        let codex = json!({ "type": "turn_context", "payload": { "model": "gpt-6-astra" } });
        std::fs::write(&p, codex.to_string()).unwrap();
        assert_eq!(last_model(&p).as_deref(), Some("gpt-6-astra"));
        assert_eq!(last_model(&dir.path().join("none")), None);
    }
}
