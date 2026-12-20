//! Conformance against recorded traffic (PROPOSALS-2026-12-S §S1): an
//! `AcpSession` talks to a mock agent that replays a fixture, and the
//! session must turn it into the events the node expects.
//!
//! The mock is this test binary run again: `mock_agent` does nothing in a
//! normal run, and replays the fixture named in `ACP_MOCK_FIXTURE` when the
//! session starts the binary with that set. The test harness's own lines on
//! stdout aren't JSON, so the session's reader skips them.

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use aspen_acp::flavor::Agy;
use aspen_acp::session::{AcpConfig, AcpSession};
use aspen_core::{PermissionPolicy, PolicyBroker, SessionEvent, SessionHandle, SessionId};
use serde_json::{json, Value};

const FIXTURE_ENV: &str = "ACP_MOCK_FIXTURE";

/// The mock agent. For each message from the client, find the next line
/// in the fixture that the client sent with the same method (or the next
/// answer, for an answer), and send every agent line after it up to the
/// client's next line, with the answer's id swapped for the client's.
#[test]
fn mock_agent() {
    let Ok(fixture) = std::env::var(FIXTURE_ENV) else {
        return; // a normal test run
    };
    let lines: Vec<Value> = std::fs::read_to_string(fixture)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let mut at = 0usize;
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    // libtest has written "test mock_agent ... " without a newline.
    writeln!(out).unwrap();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let method = msg
            .get("method")
            .and_then(|m| m.as_str())
            .map(str::to_owned);
        let client_id = msg.get("id").cloned();
        // The fixture's matching line from the client.
        let found = (at..lines.len()).find(|&i| {
            let l = &lines[i];
            l["dir"] == "out"
                && match &method {
                    Some(m) => l["msg"]["method"] == m.as_str(),
                    None => l["msg"].get("method").is_none(),
                }
        });
        let Some(i) = found else {
            // Not in the recording: answer an empty success so the client
            // goes on (a request), or ignore it (a notification).
            if let (Some(_), Some(id)) = (&method, &client_id) {
                let ok = json!({ "jsonrpc": "2.0", "id": id, "result": {} });
                writeln!(out, "{ok}").unwrap();
                out.flush().unwrap();
            }
            continue;
        };
        let fixture_id = lines[i]["msg"].get("id").cloned();
        let mut j = i + 1;
        while j < lines.len() && lines[j]["dir"] != "out" {
            if lines[j]["dir"] == "in" {
                let mut m = lines[j]["msg"].clone();
                let is_answer = m.get("method").is_none() && m.get("id").is_some();
                if is_answer && m.get("id") == fixture_id.as_ref() && method.is_some() {
                    m["id"] = client_id.clone().unwrap_or(Value::Null);
                }
                writeln!(out, "{m}").unwrap();
                out.flush().unwrap();
            }
            j += 1;
        }
        at = j;
    }
}

fn fixture(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/agy-1.6.1")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

/// Events until the turn ends (or the wait runs out).
async fn turn(rx: &mut tokio::sync::mpsc::Receiver<SessionEvent>) -> Vec<SessionEvent> {
    let mut got = Vec::new();
    while let Ok(Some(e)) = tokio::time::timeout(Duration::from_secs(20), rx.recv()).await {
        let end = matches!(e, SessionEvent::TurnEnded { .. });
        got.push(e);
        if end {
            break;
        }
    }
    got
}

fn text_of(events: &[SessionEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            SessionEvent::AssistantMessage { raw, .. } => Some(
                raw["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|b| b["type"] == "text")
                    .filter_map(|b| b["text"].as_str())
                    .collect::<String>(),
            ),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_new_session_with_two_turns() {
    let journals = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let exe = std::env::current_exe().unwrap();
    let cfg = AcpConfig {
        repo: repo.path().to_path_buf(),
        aspen_id: SessionId::new(),
        resume: None,
        fork: false,
        model: None,
        mode: None,
        charter: None,
        effort: None,
        env: vec![(FIXTURE_ENV.into(), fixture("new-turns-edit.ndjson"))],
        // After agy's own `acp`: run only the mock, quietly.
        extra_args: vec![
            "mock_agent".into(),
            "--exact".into(),
            "--nocapture".into(),
            "--test-threads=1".into(),
        ],
        bin: exe.to_string_lossy().into_owned(),
        agent: "mock@repo".into(),
        bridge: None,
        host: None,
        journal_root: journals.path().to_path_buf(),
    };
    let (session, mut rx) = AcpSession::start(
        Arc::new(Agy),
        cfg,
        Arc::new(PolicyBroker(PermissionPolicy::AllowAll)),
    )
    .await
    .expect("the session starts against the mock");

    // The handshake told the node who it is.
    let init = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(init, SessionEvent::RuntimeInit { .. }),
        "first event: {init:?}"
    );

    // Turn 1: a plain reply.
    session.send_user("say hello".into()).await.unwrap();
    let t1 = turn(&mut rx).await;
    assert_eq!(text_of(&t1), "hello");
    assert!(t1
        .iter()
        .any(|e| matches!(e, SessionEvent::UserReplay { .. })));
    assert!(matches!(
        t1.last(),
        Some(SessionEvent::TurnEnded { subtype, .. }) if subtype == "success"
    ));

    // Turn 2: thinking, a file write, and a reply in pieces.
    session.send_user("write a.txt".into()).await.unwrap();
    let t2 = turn(&mut rx).await;
    let tool = t2.iter().find_map(|e| match e {
        SessionEvent::ToolUse {
            tool_name, path, ..
        } => Some((tool_name.clone(), path.clone())),
        _ => None,
    });
    let (name, path) = tool.expect("a tool call");
    assert_eq!(name, "write_file");
    assert!(path.is_some_and(|p| p.ends_with("a.txt")));
    assert!(t2
        .iter()
        .any(|e| matches!(e, SessionEvent::ToolResult { .. })));
    assert!(text_of(&t2).contains("containing `hi`"));
    assert!(matches!(
        t2.last(),
        Some(SessionEvent::TurnEnded { subtype, .. }) if subtype == "success"
    ));

    // Everything went to the journal, and history reads back from it.
    let sid = session.acp_session_id().to_owned();
    let lines =
        aspen_acp::journal::read(&aspen_acp::journal::path_for(journals.path(), &sid)).unwrap();
    let history = aspen_acp::store::history(&lines);
    let users: Vec<_> = history.iter().filter(|i| i["role"] == "user").collect();
    assert_eq!(users.len(), 2);
    assert_eq!(users[0]["text"], "say hello");

    let _ = session.shutdown().await;
}
