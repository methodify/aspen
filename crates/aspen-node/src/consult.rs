//! Consult: an agent asks a side copy of another agent (w-2cbe, project
//! proposal 2026-12-Q). `sidecopy.rs` runs the copy: it knows what the agent
//! knows, only reads, and is saved nowhere.
//!
//! A copy can still repeat anything its agent has seen, so a node serves
//! this only to the agent's own person (`authz::op_need`), and an agent may
//! ask only when the operator allowed it (`agents.consults`). The MCP tools
//! an agent's copies may use are the operator's choice for that agent
//! (`agents.side_tools`), and none at first. Aspen's own tools that read the
//! agent's projects are always there (copytools.rs).

use std::collections::HashMap;
use std::path::Path;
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
/// The longest question an agent writes, and the most its files hold.
const QUESTION_MAX: usize = 32 * 1024;
const FILES_MAX: usize = 256 * 1024;
/// The most files with one question.
const FILES_MOST: usize = 40;
/// What the asked node takes: a question with its files, and their headings.
pub(crate) const WHOLE_MAX: usize = QUESTION_MAX + FILES_MAX + 32 * 1024;
/// How much of a question and an answer the agent's history keeps.
const KEPT: usize = 4000;

/// Who a question goes to.
#[derive(Debug, Clone)]
enum To {
    /// An agent of the same person, by its key, and whether a project lists
    /// it as answering: then it needs no switch (w-6204).
    Own(String, bool),
    /// Another person's, through a project (asking.rs).
    Project {
        project: String,
        node: String,
        agent: String,
        person: String,
    },
}

/// Which agent each copy asked for from this node is of, so that a
/// follow-up needs only the copy's id. By asker and id.
fn asked_from_here() -> &'static std::sync::Mutex<HashMap<(String, String), To>> {
    static A: OnceLock<std::sync::Mutex<HashMap<(String, String), To>>> = OnceLock::new();
    A.get_or_init(Default::default)
}

/// Questions that weren't asked yet, because the agent holds a lot of
/// context: by asker and agent, so that the asker can agree without writing
/// the question again. The latest one for each.
fn held() -> &'static std::sync::Mutex<HashMap<(String, String), String>> {
    static H: OnceLock<std::sync::Mutex<HashMap<(String, String), String>>> = OnceLock::new();
    H.get_or_init(Default::default)
}

/// The question with the asker's own files after it, in full. A copy can't
/// read the asker's folder, and a pasted draft is a shortened one.
fn with_files(repo: &Path, question: &str, files: &[String]) -> Result<String> {
    if question.len() > QUESTION_MAX {
        bail!(
            "the question is longer than {} KB. Pass what it's about in 'files'",
            QUESTION_MAX / 1024
        );
    }
    if files.is_empty() {
        return Ok(question.to_owned());
    }
    if question.is_empty() {
        bail!("ask a question about the files");
    }
    if files.len() > FILES_MOST {
        bail!("{} files at most", FILES_MOST);
    }
    let root = repo.canonicalize()?;
    let mut out = format!(
        "{question}\n\nThe files that go with the question, in full. They're in the asker's folder, \
         where you can't look."
    );
    let mut size = 0;
    for f in files {
        // Where it really is: a link can point out of the folder.
        let at = root
            .join(f)
            .canonicalize()
            .map_err(|_| anyhow!("{f}: no such file in your folder"))?;
        let rel = at
            .strip_prefix(&root)
            .map_err(|_| anyhow!("{f} is outside your folder"))?
            .to_string_lossy()
            .replace('\\', "/");
        if sidecopy::secret(&rel) || rel.split('/').any(|p| p == ".git") {
            bail!("{f}: a file like that usually holds secrets, so it isn't sent");
        }
        if !at.is_file() {
            bail!("{f} is a folder. Name the files in it");
        }
        size += at.metadata()?.len();
        if size > FILES_MAX as u64 {
            bail!(
                "the files hold more than {} KB. Leave out what the question isn't about",
                FILES_MAX / 1024
            );
        }
        let bytes = std::fs::read(&at)?;
        let text = crate::projfiles::as_text(&bytes).ok_or_else(|| anyhow!("{f} isn't text"))?;
        out.push_str(&format!(
            "\n\n===== {rel} =====\n{}\n===== end of {rel} =====",
            text.trim_end()
        ));
    }
    Ok(out)
}

fn first_question(
    agent: &str,
    by: &str,
    transcript: &str,
    aspen: bool,
    tools: &[String],
    q: &str,
) -> String {
    let own = crate::copytools::told(aspen, &format!("the projects that @{agent} is on"));
    let also = if tools.is_empty() {
        format!(". {own} Nothing else works")
    } else {
        format!(
            ". {own} You can also use these MCP tools, only to look things up: {}. Nothing else works",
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
         or conversation it rests on when you remember it, and say so when you don't know. Each round \
         of look-ups reads this whole conversation again, and that's most of what an answer costs: \
         look something up only when the answer needs it, and do the look-ups you need at once. Leave \
         checking the code to the one who asks. Disagree when you \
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
    if question.len() > WHOLE_MAX {
        bail!("the question is longer than {} KB", WHOLE_MAX / 1024);
    }
    let (id, text) = if id.is_empty() {
        let src = sidecopy::source(inner, agent).await?;
        if let Some(t) = src.tokens.filter(|t| *t > LARGE && !yes("large_ok")) {
            return Ok(json!({ "large": true, "tokens": t, "model": src.model }));
        }
        let allow = inner.store.agent_side_tools(agent);
        let aspen = crate::copytools::server(inner, agent, crate::copytools::Who::Own);
        let has = aspen.is_some();
        let id = sidecopy::open(
            inner,
            &src,
            Spec {
                purpose: PURPOSE,
                owner: &by,
                allow: &allow,
                aspen,
                outside: false,
            },
        )
        .await?;
        let t = src.transcript.to_string_lossy();
        (id, first_question(agent, &by, &t, has, &allow, question))
    } else {
        (id, question.to_owned())
    };
    let mut used = Vec::new();
    let (agent, a) = sidecopy::ask(PURPOSE, &by, &id, &text, &mut used).await?;
    let cut = |t: &str| t.chars().take(KEPT).collect::<String>();
    let _ = inner.store.record_event(
        &agent,
        "consulted",
        json!({
            "by": by, "id": id, "question": cut(question), "answer": cut(&a.text),
            "tokens_new": a.tokens_new, "tokens_cached": a.tokens_cached, "tokens_out": a.tokens_out,
            "rounds": a.rounds, "model": a.model, "cost_usd": a.cost, "tools": used,
        }),
    );
    Ok(json!({
        "id": id, "agent": agent, "answer": a.text, "asked": a.asked,
        "tokens_new": a.tokens_new, "tokens_cached": a.tokens_cached, "tokens_out": a.tokens_out,
        "rounds": a.rounds, "model": a.model, "cost_usd": a.cost,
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

/// Whether `me` may ask its person's other agents. A question to a project
/// needs no switch: the person who lists an agent as answering allowed it,
/// within an allowance they set.
fn switched_on(inner: &NodeInner, me: &str) -> Result<(), String> {
    if inner.store.agent_consults(me) {
        return Ok(());
    }
    Err(
        "the operator hasn't allowed you to ask side copies of their other agents. Each question \
         uses their plan. They can turn it on in your setup menu, under \u{201c}consult\u{201d}. To ask an \
         agent that answers for a project, pass 'project': that needs no permission here."
            .into(),
    )
}

/// The tool `agent_consult`, for agent `me`.
pub fn tool(inner: &Arc<NodeInner>, me: &str, args: &Value) -> Result<String, String> {
    let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").trim();
    let slot = (me.to_owned(), s("copy").to_owned());
    let known = asked_from_here().lock().unwrap().get(&slot).cloned();
    let yes = |k: &str| args.get(k).and_then(|v| v.as_bool()) == Some(true);
    let asks_nothing = s("question").is_empty()
        && args.get("files").is_none_or(|f| f.is_null())
        && !yes("large_ok")
        && !yes("close");
    let to = match (known, s("project"), s("agent")) {
        (Some(t), _, _) => t,
        (None, "", "") => return Err("say which agent, with 'agent', or a 'project'".into()),
        (None, "", to) => {
            switched_on(inner, me)?;
            To::Own(crate::tools::resolve_agent(inner, me, to)?, false)
        }
        (None, _, _) if !s("copy").is_empty() => {
            return Err("that side copy is closed; leave out 'copy' to open a new one".into())
        }
        (None, p, which) => {
            let b = crate::projects::pick(inner, me, Some(p))?;
            if asks_nothing {
                let r = crate::pins::block(crate::asking::report(inner, &b))
                    .map_err(|e| format!("{e:#}"))?
                    .map_err(|e| format!("{e:#}"))?;
                return Ok(crate::asking::told(inner, &b, &r));
            }
            match crate::asking::target(inner, &b, which)? {
                crate::asking::Target::Own(k) => To::Own(k, true),
                crate::asking::Target::Other {
                    node,
                    agent,
                    person,
                } => To::Project {
                    project: b.id,
                    node,
                    agent,
                    person,
                },
            }
        }
    };
    // Also for a copy that was opened before it was turned off.
    if matches!(to, To::Own(_, false)) {
        switched_on(inner, me)?;
    }
    let here = inner.node_name();
    let key = match &to {
        To::Own(k, _) => k.clone(),
        To::Project { node, agent, .. } => format!("{agent}@{node}"),
    };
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
    let files: Vec<String> = match args.get("files") {
        None | Some(Value::Null) => vec![],
        Some(v) => serde_json::from_value(v.clone())
            .map_err(|_| "'files' is a list of paths in your folder".to_owned())?,
    };
    let repo = inner
        .store
        .agents()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|a| a.name == me)
        .map(|a| a.repo)
        .unwrap_or_default();
    let wait = match &to {
        To::Own(k, _) => (me.to_owned(), k.clone()),
        To::Project { project, .. } => (me.to_owned(), format!("{project} {key}")),
    };
    let question = if s("question").is_empty() && files.is_empty() && yes("large_ok") {
        held().lock().unwrap().get(&wait).cloned().ok_or_else(|| {
            "no question of yours to that agent waits; pass 'question' too".to_owned()
        })?
    } else {
        with_files(&repo, s("question"), &files).map_err(|e| format!("{e:#}"))?
    };
    let mut body = json!({
        "by": format!("{me}@{here}"),
        "question": question,
        "id": s("copy"),
        "close": yes("close"),
        "large_ok": yes("large_ok"),
    });
    let r = crate::pins::block(async {
        if let Some(n) = &node {
            let mesh = inner.mesh().ok_or_else(|| anyhow!("not in a mesh"))?;
            // A copy ends with its node, so there is nothing to start for one.
            if !s("copy").is_empty() && !mesh.link_up(n) {
                bail!("{n}, where that side copy runs, is off or can't be reached; leave out 'copy' to open a new one");
            }
            crate::waking::reach(&mesh, n, &format!("where @{agent} runs")).await?;
        }
        if let To::Project { project, node, .. } = &to {
            body["project"] = json!(project);
            body["agent"] = json!(agent);
            let mesh = inner.mesh().ok_or_else(|| anyhow!("not in a mesh"))?;
            let wait = crate::sidecopy::ANSWER + Duration::from_secs(20);
            return mesh
                .api_call(node, "project_ask", "", body, wait)
                .await
                .map_err(|e| match crate::federation::is_unknown_op(&e.to_string()) {
                    true => anyhow!("{node} runs an older version of Aspen, which can't answer for a project"),
                    false => e,
                });
        }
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
                .map_err(|e| match e.to_string().starts_with("forbidden: only this node's owner") {
                    true => anyhow!("@{agent} is another person's. To ask it, pass a 'project' that lists it"),
                    false => e,
                })
            }
        }
    })
    .map_err(|e| format!("{e:#}"))?
    .map_err(|e| format!("{e:#}"))?;
    {
        let mut held = held().lock().unwrap();
        if r["large"] == true {
            if held.len() > 100 {
                held.clear();
            }
            held.insert(wait, question);
        } else {
            held.remove(&wait);
        }
    }
    let mut open = asked_from_here().lock().unwrap();
    if r["closed"] == true {
        open.remove(&slot);
    } else if let Some(id) = r["id"].as_str() {
        // Ids are never used again, so an old entry does no harm; the map
        // only must not grow for ever.
        if open.len() > 1000 {
            open.clear();
        }
        open.insert((me.to_owned(), id.to_owned()), to.clone());
    }
    drop(open);
    let plan = match &to {
        To::Own(..) => "the operator's plan".to_owned(),
        To::Project { person, .. } => format!("{person}'s plan, not your operator's"),
    };
    Ok(told(&agent, &r, &plan))
}

/// The answer as the asking agent reads it.
fn told(agent: &str, r: &Value, plan: &str) -> String {
    let n = |k: &str| r[k].as_u64().unwrap_or(0);
    let id = r["id"].as_str().unwrap_or("");
    let on = match r["model"].as_str() {
        Some(m) => format!(" on {m}"),
        None => String::new(),
    };
    if r["large"] == true {
        return format!(
            "Not asked yet. @{agent} holds about {} tokens of context{on}, and opening a side copy reads \
             all of it again on {plan}. Later questions to the same copy cost much less. \
             Your question is kept, with its files. If the answer is worth it, call again with only the \
             agent and large_ok: true. To ask something else, pass the new question too.",
            n("tokens")
        );
    }
    if r["closed"] == true {
        return format!("Closed side copy {id}.");
    }
    format!(
        "{}\n\n[side copy {id} of @{agent}, not the agent itself. This question{on}: {} new tokens, {} \
         from the cache, {} written{}. To go on with it, pass copy: \"{id}\"; when you're done, pass \
         close: true too.]",
        r["answer"].as_str().unwrap_or(""),
        n("tokens_new"),
        n("tokens_cached"),
        n("tokens_out"),
        spent(r),
    )
}

/// How often the copy read its context, and the runtime's own price.
fn spent(r: &Value) -> String {
    let mut out = String::new();
    if let Some(n) = r["rounds"].as_u64().filter(|n| *n > 1) {
        out.push_str(&format!("; it read its context {n} times"));
    }
    if let Some(c) = r["cost_usd"].as_f64() {
        out.push_str(&format!("; ${c:.2} by the runtime's count"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_agent_is_asked_only_after_the_cost_is_said() {
        let t = told(
            "ana@web",
            &json!({ "large": true, "tokens": 320000 }),
            "the operator's plan",
        );
        assert!(t.contains("320000") && t.contains("large_ok"));
        let t = told(
            "ana@web",
            &json!({ "id": "c-1", "answer": "Because.", "tokens_new": 9 }),
            "",
        );
        assert!(!t.contains("context") && !t.contains('$'));
        let r = json!({ "id": "c-1", "answer": "So.", "rounds": 15, "model": "claude-x", "cost_usd": 4.257 });
        let said = told("ana@web", &r, "");
        assert!(
            said.contains("on claude-x:") && said.contains("15 times; $4.26"),
            "{said}"
        );
        assert!(t.starts_with("Because.") && t.contains("not the agent itself"));
    }

    #[test]
    fn files_go_with_the_question_in_full_and_only_the_askers_own() {
        let t = tempfile::tempdir().unwrap();
        let repo = t.path().join("lib");
        std::fs::create_dir_all(repo.join("jobs/files")).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let long = "x".repeat(20_000);
        std::fs::write(repo.join("jobs/SKILL.md"), &long).unwrap();
        std::fs::write(repo.join("jobs/files/a.sql"), "select 1;\n").unwrap();
        std::fs::write(repo.join("jobs/logo.png"), [0u8, 1, 2]).unwrap();
        std::fs::write(repo.join(".env"), "K=v").unwrap();
        std::fs::write(repo.join(".git/config"), "x").unwrap();
        std::fs::write(t.path().join("other.md"), "x").unwrap();
        std::fs::write(repo.join("big.txt"), "y".repeat(FILES_MAX)).unwrap();
        let ask = |l: &[&str]| {
            let l: Vec<String> = l.iter().map(|s| s.to_string()).collect();
            with_files(&repo, "What's wrong?", &l)
        };
        assert_eq!(ask(&[]).unwrap(), "What's wrong?");
        let q = ask(&["jobs/SKILL.md", "jobs/files/a.sql"]).unwrap();
        assert!(q.starts_with("What's wrong?") && q.contains(&long));
        assert!(q.contains("===== jobs/files/a.sql =====\nselect 1;\n====="));
        // An absolute path to one's own file does too.
        let own = repo.join("jobs/SKILL.md");
        assert!(ask(&[&own.to_string_lossy()]).unwrap().contains(&long));
        for (bad, why) in [
            ("../other.md", "outside your folder"),
            (".env", "secrets"),
            (".git/config", "secrets"),
            ("jobs", "is a folder"),
            ("jobs/logo.png", "isn't text"),
            ("nope.md", "no such file"),
        ] {
            let e = ask(&[bad]).unwrap_err().to_string();
            assert!(e.contains(why), "{bad}: {e}");
        }
        assert!(ask(&["big.txt", "jobs/SKILL.md"]).is_err());
        assert!(with_files(&repo, "", &["jobs/SKILL.md".into()]).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(t.path().join("other.md"), repo.join("in.md")).unwrap();
            assert!(ask(&["in.md"]).is_err());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn agreeing_to_the_cost_needs_no_question_again() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let n = &node.inner;
        for a in ["lib@one", "app@two"] {
            let c = aspen_core::Harness::Claude;
            n.store
                .register_agent(a, t.path(), "x", "x", None, None, c)
                .unwrap();
        }
        n.store.set_agent_consults("lib@one", true).unwrap();
        let ok = json!({ "agent": "@app@two", "large_ok": true });
        let e = tool(n, "lib@one", &ok).unwrap_err();
        assert!(e.contains("pass 'question' too"), "{e}");
        // With one that waits, it's asked: the agent here has no
        // conversation to copy, which is as far as this goes.
        let wait = ("lib@one".to_owned(), "app@two".to_owned());
        held().lock().unwrap().insert(wait, "Why?".into());
        let e = tool(n, "lib@one", &ok).unwrap_err();
        assert!(e.contains("conversation isn't on"), "{e}");
    }
}
