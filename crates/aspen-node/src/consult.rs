//! Consult: an agent asks a side copy of another agent (w-2cbe, project
//! proposal 2026-12-Q). `sidecopy.rs` runs the copy: it knows what the agent
//! knows, only reads, and is saved nowhere.
//!
//! A copy can still repeat anything its agent has seen, so a node serves
//! this only to the agent's own person (`authz::op_need`), and an agent may
//! ask only when the operator allowed it (`agents.consults`). The MCP tools
//! an agent's copies may use are the operator's choice for that agent
//! (`agents.side_tools`), and none at first.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use crate::node::NodeInner;
use crate::sidecopy::{self, Spec};

const PURPOSE: &str = "consult";
/// An agent with more context than this is asked only when the asker says
/// so, after reading what it costs.
pub const LARGE: u64 = 100_000;
/// The longest question.
const QUESTION_MAX: usize = 32 * 1024;
/// How much of a question and an answer the agent's history keeps.
const KEPT: usize = 4000;

/// Which agent each copy asked for from this node is of, so that a
/// follow-up needs only the copy's id. By asker and id.
fn asked_from_here() -> &'static std::sync::Mutex<HashMap<(String, String), String>> {
    static A: OnceLock<std::sync::Mutex<HashMap<(String, String), String>>> = OnceLock::new();
    A.get_or_init(Default::default)
}

fn first_question(agent: &str, by: &str, transcript: &str, tools: &[String], q: &str) -> String {
    let also = if tools.is_empty() {
        ", and nothing else".to_owned()
    } else {
        format!(
            ". You can also use these MCP tools, only to look things up: {}. Nothing else works",
            tools.join(", ")
        )
    };
    format!(
        "You are a side copy of @{agent}, made to answer questions from @{by}, another agent of the \
         same person. The original doesn't see this and nothing here is saved to its conversation. \
         A tool call of the original with no result yet is still running there. You can read and \
         search files in the repository{also}. When part of this conversation reached you only as a \
         summary, the full text is still in {transcript}, one JSON object a line: search it with \
         Grep for words from the question, and read only the lines you need. Answer from what you \
         know of this work: say what you remember and what you're inferring, name the file, commit, \
         or conversation it rests on when you can, and say so when you don't know. Disagree when you \
         do. Never repeat a password, key, or token.\n\n{q}"
    )
}

/// The op `consult` on the agent's node: `{by, question, id?, large_ok?,
/// close?}`. Answers `{id, answer, ...}`, or `{large, tokens}` when the
/// asker has to agree to the cost first.
pub async fn serve(inner: &Arc<NodeInner>, agent: &str, body: &Value) -> Result<Value> {
    let s = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("").trim();
    let yes = |k: &str| body.get(k).and_then(|c| c.as_bool()) == Some(true);
    let by = s("by").trim_start_matches('@').to_owned();
    if by.is_empty() {
        bail!("a consult names who asks");
    }
    let id = s("id").to_owned();
    if yes("close") {
        sidecopy::close(PURPOSE, &by, &id).await?;
        return Ok(json!({ "id": id, "closed": true }));
    }
    let question = s("question");
    if question.is_empty() {
        bail!("ask a question");
    }
    if question.len() > QUESTION_MAX {
        bail!("the question is longer than {} KB", QUESTION_MAX / 1024);
    }
    let (id, text) = if id.is_empty() {
        let src = sidecopy::source(inner, agent).await?;
        if let Some(t) = src.tokens.filter(|t| *t > LARGE && !yes("large_ok")) {
            return Ok(json!({ "large": true, "tokens": t }));
        }
        let allow = inner.store.agent_side_tools(agent);
        let id = sidecopy::open(
            inner,
            &src,
            Spec {
                purpose: PURPOSE,
                owner: &by,
                allow: &allow,
            },
        )
        .await?;
        let t = src.transcript.to_string_lossy();
        (id, first_question(agent, &by, &t, &allow, question))
    } else {
        (id, question.to_owned())
    };
    let (agent, a) = sidecopy::ask(PURPOSE, &by, &id, &text).await?;
    let cut = |t: &str| t.chars().take(KEPT).collect::<String>();
    let _ = inner.store.record_event(
        &agent,
        "consulted",
        json!({
            "by": by, "id": id, "question": cut(question), "answer": cut(&a.text),
            "tokens_new": a.tokens_new, "tokens_cached": a.tokens_cached, "tokens_out": a.tokens_out,
        }),
    );
    Ok(json!({
        "id": id, "agent": agent, "answer": a.text, "asked": a.asked,
        "tokens_new": a.tokens_new, "tokens_cached": a.tokens_cached, "tokens_out": a.tokens_out,
    }))
}

/// The MCP tools an agent's side copies may use: `server` or `server/tool`.
pub fn set_side_tools(inner: &Arc<NodeInner>, agent: &str, list: &[String]) -> Result<Value> {
    let list = sidecopy::tidy(list)?;
    if !inner.store.set_agent_side_tools(agent, &list)? {
        bail!("no agent named @{agent}");
    }
    let _ = inner
        .store
        .record_event(agent, "side_tools", json!({ "allow": list }));
    Ok(json!({ "ok": true, "side_tools": list }))
}

/// The operator allows an agent to ask side copies, or stops allowing it.
pub fn allow(inner: &Arc<NodeInner>, agent: &str, on: bool) -> Result<Value> {
    if !inner.store.set_agent_consults(agent, on)? {
        bail!("no agent named @{agent}");
    }
    let _ = inner
        .store
        .record_event(agent, "consults", json!({ "on": on }));
    crate::federation::broadcast_roster(inner);
    Ok(json!({ "ok": true, "consults": on }))
}

/// The tool `agent_consult`, for agent `me`.
pub fn tool(inner: &Arc<NodeInner>, me: &str, args: &Value) -> Result<String, String> {
    if !inner.store.agent_consults(me) {
        return Err(
            "the operator hasn't allowed you to ask side copies of other agents. Each question uses \
             their plan. They can turn it on in your setup menu, under \u{201c}consult\u{201d}."
                .into(),
        );
    }
    let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").trim();
    let slot = (me.to_owned(), s("copy").to_owned());
    let known = asked_from_here().lock().unwrap().get(&slot).cloned();
    let key = match (known, s("agent")) {
        (Some(k), _) => k,
        (None, "") => return Err("say which agent, with 'agent'".into()),
        (None, to) => crate::tools::resolve_agent(inner, me, to)?,
    };
    let here = inner.node_name();
    let (agent, node) = match crate::addr::node_of(&key) {
        Some(n) if n != here => (
            key.strip_suffix(&format!("@{n}"))
                .unwrap_or(&key)
                .to_owned(),
            Some(n.to_owned()),
        ),
        _ => (
            key.strip_suffix(&format!("@{here}"))
                .unwrap_or(&key)
                .to_owned(),
            None,
        ),
    };
    if node.is_none() && agent == me {
        return Err("that's you".into());
    }
    let body = json!({
        "by": format!("{me}@{here}"),
        "question": s("question"),
        "id": s("copy"),
        "close": args.get("close").and_then(|v| v.as_bool()).unwrap_or(false),
        "large_ok": args.get("large_ok").and_then(|v| v.as_bool()).unwrap_or(false),
    });
    let r = crate::pins::block(async {
        match &node {
            None => serve(inner, &agent, &body).await,
            Some(n) => {
                let mesh = inner.mesh().ok_or_else(|| anyhow!("not in a mesh"))?;
                mesh.api_call(
                    n,
                    "consult",
                    &agent,
                    body,
                    crate::sidecopy::ANSWER + Duration::from_secs(20),
                )
                .await
            }
        }
    })
    .map_err(|e| format!("{e:#}"))?
    .map_err(|e| format!("{e:#}"))?;
    let mut open = asked_from_here().lock().unwrap();
    if r["closed"] == true {
        open.remove(&slot);
    } else if let Some(id) = r["id"].as_str() {
        // Ids are never used again, so an old entry does no harm; the map
        // only must not grow for ever.
        if open.len() > 1000 {
            open.clear();
        }
        open.insert((me.to_owned(), id.to_owned()), key);
    }
    drop(open);
    Ok(told(&agent, &r))
}

/// The answer as the asking agent reads it.
fn told(agent: &str, r: &Value) -> String {
    let n = |k: &str| r[k].as_u64().unwrap_or(0);
    let id = r["id"].as_str().unwrap_or("");
    if r["large"] == true {
        return format!(
            "Not asked yet. @{agent} holds about {} tokens of context, and opening a side copy reads \
             all of it again on the operator's plan. Later questions to the same copy cost much less. \
             If it's worth it, gather your questions and call again with large_ok: true.",
            n("tokens")
        );
    }
    if r["closed"] == true {
        return format!("Closed side copy {id}.");
    }
    format!(
        "{}\n\n[side copy {id} of @{agent}, not the agent itself. This question: {} new tokens, {} \
         from the cache, {} written. To go on with it, pass copy: \"{id}\"; when you're done, pass \
         close: true too.]",
        r["answer"].as_str().unwrap_or(""),
        n("tokens_new"),
        n("tokens_cached"),
        n("tokens_out"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_agent_is_asked_only_after_the_cost_is_said() {
        let t = told("ana@web", &json!({ "large": true, "tokens": 320000 }));
        assert!(t.contains("320000") && t.contains("large_ok"));
        let t = told(
            "ana@web",
            &json!({ "id": "c-1", "answer": "Because.", "tokens_new": 9 }),
        );
        assert!(t.starts_with("Because.") && t.contains("not the agent itself"));
    }
}
