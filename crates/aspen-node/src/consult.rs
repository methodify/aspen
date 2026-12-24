//! Consult: an agent asks a side copy of another agent (w-2cbe, project
//! proposal 2026-12-Q). The copy is a fork of the agent's transcript, which
//! is saved nowhere, so the agent can be working, idle, or stopped, and
//! nothing of it changes. It answers several questions until the asker
//! closes it or it has been idle for [`IDLE`].
//!
//! The copy reads files in the agent's repository, and the transcripts of
//! that repository's sessions, so it can look up what a compaction left out
//! of its context. It does nothing else: no shell, no writes, no MCP
//! servers, no bus. It can still repeat anything
//! its agent has seen, so a node serves this only to the agent's own person
//! (`authz::op_need`), and an agent may ask only when the operator allowed
//! it (`agents.consults`).

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use aspen_core::Harness;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use crate::node::NodeInner;

/// How long a copy waits for the next question.
const IDLE: Duration = Duration::from_secs(15 * 60);
/// How long one answer may take.
pub const ANSWER: Duration = Duration::from_secs(5 * 60);
/// The most copies open on a node.
const MOST: usize = 6;
/// An agent with more context than this is asked only when the asker says
/// so, after reading what it costs.
pub const LARGE: u64 = 100_000;
/// The longest question.
const QUESTION_MAX: usize = 32 * 1024;
/// How much of a question and an answer the agent's history keeps.
const KEPT: usize = 4000;

/// Files a copy may not read or find by search, even in the repository.
const SECRET: &[&str] = &[
    ".env",
    ".env.*",
    "*.pem",
    "*.key",
    "*.pfx",
    "*.p12",
    "id_rsa*",
    "id_ed25519*",
    "id_ecdsa*",
    ".netrc",
    ".npmrc",
    ".pgpass",
    ".git-credentials",
    "credentials.json",
];

struct Side {
    agent: String,
    by: String,
    child: tokio::process::Child,
    out: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    err: Arc<std::sync::Mutex<String>>,
    used: Instant,
    asked: u32,
}

type Sides = Mutex<HashMap<String, Arc<Mutex<Side>>>>;
fn sides() -> &'static Sides {
    static S: OnceLock<Sides> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Which agent each copy asked for from this node is of, so that a
/// follow-up needs only the copy's id. By asker and id.
fn asked_from_here() -> &'static std::sync::Mutex<HashMap<(String, String), String>> {
    static A: OnceLock<std::sync::Mutex<HashMap<(String, String), String>>> = OnceLock::new();
    A.get_or_init(Default::default)
}

/// The settings a copy starts with: what it may not read.
fn settings() -> String {
    let deny: Vec<String> = SECRET.iter().map(|p| format!("Read(**/{p})")).collect();
    json!({ "permissions": { "deny": deny } }).to_string()
}

fn args(session: &str, model: Option<&str>, history: &str) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--resume",
        session,
        "--fork-session",
        "--no-session-persistence",
        "--restricted",
        "--strict-mcp-config",
        "--tools",
        "Read,Grep,Glob",
        "--settings",
        &settings(),
        "--add-dir",
        history,
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if let Some(m) = model {
        a.extend(["--model".to_owned(), m.to_owned()]);
    }
    a
}

fn first_question(agent: &str, by: &str, transcript: &str, question: &str) -> String {
    format!(
        "You are a side copy of @{agent}, made to answer questions from @{by}, another agent of the \
         same person. The original doesn't see this and nothing here is saved to its conversation. \
         A tool call of the original with no result yet is still running there. You can read and \
         search files in the repository, and nothing else. When part of this conversation reached \
         you only as a summary, the full text is still in {transcript}, one JSON object a line: \
         search it with Grep for words from the question, and read only the lines you need. Answer from what you know of this work: \
         say what you remember and what you're inferring, name the file, commit, or conversation it \
         rests on when you can, and say so when you don't know. Disagree when you do. Never repeat a \
         password, key, or token.\n\n{question}"
    )
}

/// The context an agent holds, in tokens, and its model, from the last
/// answer in its transcript.
fn last_usage(transcript: &std::path::Path) -> (Option<u64>, Option<String>) {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(transcript) else {
        return (None, None);
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(4 * 1024 * 1024)));
    let mut b = Vec::new();
    let _ = f.read_to_end(&mut b);
    for line in String::from_utf8_lossy(&b).lines().rev() {
        if !line.contains("\"usage\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v["type"] != "assistant" || v["isSidechain"] == true {
            continue;
        }
        let Some(model) = v["message"]["model"]
            .as_str()
            .filter(|m| m.starts_with("claude"))
        else {
            continue;
        };
        return (
            Some(tokens_in(&v["message"]["usage"])),
            Some(model.to_owned()),
        );
    }
    (None, None)
}

fn tokens_in(u: &Value) -> u64 {
    [
        "input_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ]
    .iter()
    .map(|k| u[*k].as_u64().unwrap_or(0))
    .sum()
}

/// The op `consult` on the agent's node: `{by, question, id?, large_ok?,
/// close?}`. Answers `{id, answer, ...}`, or `{large, tokens}` when the
/// asker has to agree to the cost first.
pub async fn serve(inner: &Arc<NodeInner>, agent: &str, body: &Value) -> Result<Value> {
    let s = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("").trim();
    let by = s("by").trim_start_matches('@').to_owned();
    if by.is_empty() {
        bail!("a consult names who asks");
    }
    let id = s("id").to_owned();
    if body.get("close").and_then(|c| c.as_bool()) == Some(true) {
        let side = own(&id, &by).await?;
        side.lock().await.child.start_kill().ok();
        sides().lock().await.remove(&id);
        return Ok(json!({ "id": id, "closed": true }));
    }
    let question = s("question");
    if question.is_empty() {
        bail!("ask a question");
    }
    if question.len() > QUESTION_MAX {
        bail!("the question is longer than {} KB", QUESTION_MAX / 1024);
    }
    let (id, side, text) = if id.is_empty() {
        let large_ok = body.get("large_ok").and_then(|c| c.as_bool()) == Some(true);
        match open(inner, agent, &by, large_ok).await? {
            Opened::Large(tokens) => return Ok(json!({ "large": true, "tokens": tokens })),
            Opened::Side(id, side, transcript) => {
                let q = first_question(agent, &by, &transcript, question);
                (id, side, q)
            }
        }
    } else {
        let side = own(&id, &by).await?;
        (id, side, question.to_owned())
    };
    let mut c = side.lock().await;
    let agent = c.agent.clone();
    let got = match tokio::time::timeout(ANSWER, ask(&mut c, &text)).await {
        Ok(r) => r,
        Err(_) => Err(anyhow!(
            "no answer in {} minutes; the copy is closed",
            ANSWER.as_secs() / 60
        )),
    };
    let r = match got {
        Ok(r) => r,
        Err(e) => {
            c.child.start_kill().ok();
            drop(c);
            sides().lock().await.remove(&id);
            return Err(e);
        }
    };
    c.used = Instant::now();
    c.asked += 1;
    let answer = r["result"].as_str().unwrap_or("").trim().to_owned();
    let u = &r["usage"];
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let out = json!({
        "id": id,
        "agent": agent,
        "answer": answer,
        "asked": c.asked,
        "tokens_new": n("input_tokens") + n("cache_creation_input_tokens"),
        "tokens_cached": n("cache_read_input_tokens"),
        "tokens_out": n("output_tokens"),
    });
    let cut = |t: &str| t.chars().take(KEPT).collect::<String>();
    let _ = inner.store.record_event(
        &agent,
        "consulted",
        json!({
            "by": by, "id": id, "question": cut(question), "answer": cut(&answer),
            "tokens_new": out["tokens_new"], "tokens_cached": out["tokens_cached"],
            "tokens_out": out["tokens_out"],
        }),
    );
    Ok(out)
}

/// An open copy, for the one who opened it.
async fn own(id: &str, by: &str) -> Result<Arc<Mutex<Side>>> {
    let gone = || {
        anyhow!("that side copy is closed (it waits 15 minutes for a question); leave out `copy` to open a new one")
    };
    let side = sides().lock().await.get(id).cloned().ok_or_else(gone)?;
    let theirs = side.lock().await.by == by;
    theirs.then_some(side).ok_or_else(gone)
}

enum Opened {
    /// Its id, and where the agent's transcript is.
    Side(String, Arc<Mutex<Side>>, String),
    Large(u64),
}

async fn open(inner: &Arc<NodeInner>, agent: &str, by: &str, large_ok: bool) -> Result<Opened> {
    let row = inner
        .store
        .agents()?
        .into_iter()
        .find(|a| a.name == agent)
        .ok_or_else(|| anyhow!("no agent named @{agent} on {}", inner.node_name()))?;
    if let Some(to) = &row.moved_to {
        bail!("@{agent} moved to {to}; ask it there");
    }
    if row.harness != Harness::Claude {
        bail!(
            "@{agent} runs on {}; only Claude agents can be asked through a side copy",
            row.harness.as_str()
        );
    }
    let sid = row
        .session_id
        .clone()
        .filter(|_| !row.fork_pending)
        .ok_or_else(|| anyhow!("@{agent} has no conversation yet"))?;
    let path = aspen_claude::transcript::transcript_path(&row.repo, &sid);
    if !path.exists() {
        bail!(
            "@{agent}'s conversation isn't on {}'s disk",
            inner.node_name()
        );
    }
    let history = path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let transcript = path.to_string_lossy().into_owned();
    let (tokens, model) = tokio::task::spawn_blocking(move || last_usage(&path)).await?;
    if let Some(t) = tokens.filter(|t| *t > LARGE && !large_ok) {
        return Ok(Opened::Large(t));
    }
    let bin = inner
        .adapter(Harness::Claude)
        .map(|a| a.binary().to_owned())
        .unwrap_or_else(|| "claude".into());
    let mut all = sides().lock().await;
    if all.len() >= MOST {
        bail!(
            "{} side copies are open on {}, the most it runs; close one, or wait",
            all.len(),
            inner.node_name()
        );
    }
    let mut cmd = crate::gitstate::quiet_command(&bin);
    cmd.current_dir(&row.repo)
        .args(args(&sid, model.as_deref(), &history))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, _) in std::env::vars() {
        if k.starts_with("ASPEN_") || k == "CLAUDECODE" || k.starts_with("CLAUDE_CODE_ENTRYPOINT") {
            cmd.env_remove(k);
        }
    }
    let mut child = tokio::process::Command::from(cmd)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| anyhow!("the side copy didn't start: {e}"))?;
    let out = BufReader::new(child.stdout.take().expect("piped")).lines();
    let err = Arc::new(std::sync::Mutex::new(String::new()));
    if let Some(mut e) = child.stderr.take() {
        let keep = err.clone();
        tokio::spawn(async move {
            let mut b = [0u8; 4096];
            while let Ok(n) = e.read(&mut b).await {
                if n == 0 {
                    break;
                }
                let mut k = keep.lock().unwrap();
                if k.len() < 16 * 1024 {
                    k.push_str(&String::from_utf8_lossy(&b[..n]));
                }
            }
        });
    }
    let id = format!(
        "c-{}",
        aspen_wire::random::<4>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let side = Arc::new(Mutex::new(Side {
        agent: agent.to_owned(),
        by: by.to_owned(),
        child,
        out,
        err,
        used: Instant::now(),
        asked: 0,
    }));
    all.insert(id.clone(), side.clone());
    drop(all);
    // Closed once nobody has asked it anything for a while. A copy that is
    // answering holds its lock, so it isn't idle.
    let (id2, weak) = (id.clone(), Arc::downgrade(&side));
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let Some(s) = weak.upgrade() else { break };
            let idle = s
                .try_lock()
                .map(|c| c.used.elapsed() >= IDLE)
                .unwrap_or(false);
            if idle {
                sides().lock().await.remove(&id2);
                break;
            }
        }
    });
    Ok(Opened::Side(id, side, transcript))
}

/// Ask an open copy: one user line in, and the `result` frame out.
async fn ask(c: &mut Side, text: &str) -> Result<Value> {
    let line = json!({ "type": "user", "message": { "role": "user", "content": text } });
    let ended = |c: &Side| {
        let e = c.err.lock().unwrap().clone();
        let why = e.lines().rev().find(|l| !l.trim().is_empty());
        anyhow!(
            "the side copy ended: {}",
            why.unwrap_or("it gave no reason").trim()
        )
    };
    let stdin = c.child.stdin.as_mut().ok_or_else(|| anyhow!("closed"))?;
    if stdin
        .write_all(format!("{line}\n").as_bytes())
        .await
        .is_err()
        || stdin.flush().await.is_err()
    {
        tokio::time::sleep(Duration::from_millis(200)).await;
        return Err(ended(c));
    }
    while let Some(l) = c.out.next_line().await? {
        let Ok(v) = serde_json::from_str::<Value>(&l) else {
            continue;
        };
        if v["type"] == "result" {
            if v["is_error"] == true {
                bail!(
                    "the side copy couldn't answer: {}",
                    v["result"].as_str().unwrap_or("no reason given")
                );
            }
            return Ok(v);
        }
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    Err(ended(c))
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
                mesh.api_call(n, "consult", &agent, body, ANSWER + Duration::from_secs(20))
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
    fn a_copy_can_only_read_and_is_never_saved() {
        let a = args("s1", Some("claude-x"), "/h");
        assert!(a.windows(2).any(|w| w == ["--add-dir", "/h"]));
        let after = |k: &str| a[a.iter().position(|x| x == k).unwrap() + 1].clone();
        assert_eq!(after("--resume"), "s1");
        assert_eq!(after("--tools"), "Read,Grep,Glob");
        assert_eq!(after("--model"), "claude-x");
        for k in [
            "--fork-session",
            "--no-session-persistence",
            "--restricted",
            "--strict-mcp-config",
        ] {
            assert!(a.iter().any(|x| x == k), "{k}");
        }
        let s: Value = serde_json::from_str(&after("--settings")).unwrap();
        let deny = s["permissions"]["deny"].as_array().unwrap();
        assert!(deny.contains(&json!("Read(**/.env)")));
        assert!(deny.contains(&json!("Read(**/*.pem)")));
        assert!(!args("s1", None, "/h").iter().any(|x| x == "--model"));
    }

    #[test]
    fn the_last_answers_context_and_model_are_read() {
        let p = std::env::temp_dir().join(format!("consult-{}.jsonl", std::process::id()));
        std::fs::write(
            &p,
            concat!(
                r#"{"type":"assistant","message":{"model":"claude-a","usage":{"input_tokens":1}}}"#,
                "\n",
                r#"{"type":"assistant","message":{"model":"claude-b","usage":{"input_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":20}}}"#,
                "\n",
                r#"{"type":"assistant","isSidechain":true,"message":{"model":"claude-c","usage":{"input_tokens":9}}}"#,
                "\n",
                r#"{"type":"assistant","message":{"model":"<synthetic>","usage":{"input_tokens":0}}}"#,
                "\n{\"type\":\"user\"}\n"
            ),
        )
        .unwrap();
        let got = last_usage(&p);
        std::fs::remove_file(&p).unwrap();
        assert_eq!(got, (Some(125), Some("claude-b".into())));
    }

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
