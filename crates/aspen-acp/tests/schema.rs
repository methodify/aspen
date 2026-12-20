//! Every message in the recorded agy fixtures decodes as ACP v1 by its
//! method, with the protocol's own types (PROPOSALS-2026-12-S §S1: a
//! test-only schema check). A change in agy's wire shape, or a fixture
//! edited by hand into something agy wouldn't send, fails here.

use std::collections::HashMap;
use std::path::Path;

use agent_client_protocol_schema::v1::{
    AgentNotification, AgentRequest, AgentResponse, ClientNotification, ClientRequest,
    ClientResponse,
};
use serde_json::Value;

fn fixtures() -> Vec<(String, Vec<Value>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/agy-1.6.1");
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().and_then(|x| x.to_str()) != Some("ndjson") {
            continue;
        }
        let lines = std::fs::read_to_string(&p)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect();
        out.push((p.file_name().unwrap().to_string_lossy().into_owned(), lines));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn key(id: &Value) -> String {
    id.to_string()
}

#[test]
fn recorded_traffic_is_acp_v1() {
    let mut checked = 0;
    let mut failures = Vec::new();
    for (name, lines) in fixtures() {
        // Requests by id, per direction, to decode their answers.
        let mut ours: HashMap<String, String> = HashMap::new();
        let mut theirs: HashMap<String, String> = HashMap::new();
        for (n, l) in lines.iter().enumerate() {
            let Some(msg) = l.get("msg") else { continue };
            let dir = l.get("dir").and_then(|d| d.as_str()).unwrap_or("");
            let method = msg.get("method").and_then(|m| m.as_str());
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            let id = msg.get("id");
            let r: Result<(), String> = match (dir, method, id) {
                ("out", Some(m), Some(id)) => {
                    ours.insert(key(id), m.to_owned());
                    ClientRequest::from_method_and_params(m, &params)
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                }
                ("out", Some(m), None) => ClientNotification::from_method_and_params(m, &params)
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                ("in", Some(m), Some(id)) => {
                    theirs.insert(key(id), m.to_owned());
                    AgentRequest::from_method_and_params(m, &params)
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                }
                ("in", Some(m), None) => AgentNotification::from_method_and_params(m, &params)
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                ("in", None, Some(id)) => match (msg.get("result"), ours.get(&key(id))) {
                    (Some(res), Some(m)) => AgentResponse::from_method_and_result(m, res.clone())
                        .map(|_| ())
                        .map_err(|e| e.to_string()),
                    _ => continue, // an error answer, or one we never asked
                },
                ("out", None, Some(id)) => match (msg.get("result"), theirs.get(&key(id))) {
                    (Some(res), Some(m)) => ClientResponse::from_method_and_result(m, res.clone())
                        .map(|_| ())
                        .map_err(|e| e.to_string()),
                    _ => continue,
                },
                _ => continue,
            };
            checked += 1;
            if let Err(e) = r {
                failures.push(format!(
                    "{name}:{} {dir} {}: {e}",
                    n + 1,
                    method.unwrap_or("(answer)")
                ));
            }
        }
    }
    assert!(checked > 50, "only {checked} messages checked");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
