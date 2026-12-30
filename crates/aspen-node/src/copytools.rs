//! The Aspen tools of a side copy (w-fe06; docs/ASKING.md, docs/CONSULT.md):
//! the ones that read a project, and no others.
//!
//! A copy can't have its agent's own connection to Aspen, which acts as the
//! agent with every tool. So the node gives each copy a secret of its own.
//! It works for that copy only, for the tools in [`TOOLS`] only, and ends
//! with the copy. What the secret stands for is kept here and never comes
//! from the copy: the agent, and for a copy that answers another person the
//! project and the asker.
//!
//! For another person's question, every call is checked as the asker, when
//! it's made (`asking::still`): a tool fetches what the asker's role on the
//! project could fetch itself.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};

use crate::asking::Asker;
use crate::node::NodeInner;

/// What a copy gets. Never one that writes, sends, claims, or decides.
pub const TOOLS: [&str; 13] = [
    "project_get",
    "project_files",
    "project_read",
    "project_search",
    "project_recall",
    "work_list",
    "work_get",
    "standards_list",
    "standards_get",
    "source_repos",
    "source_search",
    "source_read",
    "source_log",
];

/// What `project_search` finds for a copy: no transcripts and no messages,
/// for any role.
pub const KINDS: [&str; 5] = ["work", "file", "brief", "decision", "memory"];

/// The most text one call returns. Every later round reads it again.
const RESULT_MAX: usize = 40_000;
/// The most calls for one answer.
const CALLS_MAX: u32 = 30;

/// Whose copy it is.
#[derive(Clone)]
pub enum Who {
    /// It answers another agent of the same person (consult.rs).
    Own,
    /// It answers another person, about this project only (asking.rs).
    Other { project: String, asker: Asker },
}

struct Bound {
    agent: String,
    who: Who,
    calls: AtomicU32,
}

type Open = Mutex<HashMap<[u8; 32], Arc<Bound>>>;
fn open() -> &'static Open {
    static O: OnceLock<Open> = OnceLock::new();
    O.get_or_init(Default::default)
}

fn key(secret: &str) -> [u8; 32] {
    use sha2::Digest as _;
    sha2::Sha256::digest(secret.as_bytes()).into()
}

/// A copy's right to call: dropping it ends the secret.
pub struct Pass {
    key: [u8; 32],
    bound: Arc<Bound>,
}

impl Pass {
    /// The next answer has its own count of calls.
    pub fn next_answer(&self) {
        self.bound.calls.store(0, Ordering::SeqCst);
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        open().lock().unwrap().remove(&self.key);
    }
}

fn pass(agent: &str, who: Who) -> (String, Pass) {
    let secret: String = aspen_wire::random::<32>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let bound = Arc::new(Bound {
        agent: agent.to_owned(),
        who,
        calls: AtomicU32::new(0),
    });
    let key = key(&secret);
    open().lock().unwrap().insert(key, bound.clone());
    (secret, Pass { key, bound })
}

/// The server a copy starts with, by the name its agent's own tools have,
/// so that a tool the copy remembers is the one it gets.
pub struct Server {
    pub config: Value,
    pub pass: Pass,
}

/// None when a program on this machine can't reach the node.
pub fn server(inner: &NodeInner, agent: &str, who: Who) -> Option<Server> {
    let api = inner
        .data_dir
        .as_deref()
        .and_then(crate::node::local_api_addr)?;
    let bin = std::env::current_exe().ok()?;
    // Linux names a program that an update replaced like this.
    let bin = bin.to_string_lossy();
    let bin = bin.strip_suffix(" (deleted)").unwrap_or(&bin).to_owned();
    let (secret, pass) = pass(agent, who);
    let config = json!({
        "command": bin,
        "args": ["mcp"],
        "env": { "ASPEN_NODE_API": api, "ASPEN_COPY_SECRET": secret },
    });
    Some(Server { config, pass })
}

/// How the copy's instructions say what it has. `None` in place of a server:
/// it has none of Aspen's tools.
pub fn told(has: bool, about: &str) -> String {
    let rest =
        "The other Aspen tools that you see used in this conversation don't work in a copy: \
                don't call them.";
    if !has {
        return "The Aspen tools that you see used in this conversation don't work in a copy: don't \
                call them."
            .into();
    }
    format!(
        "These Aspen tools work here, and only read {about}: {}. {rest}",
        TOOLS.join(", ")
    )
}

fn bound(secret: &str) -> Result<Arc<Bound>, String> {
    open()
        .lock()
        .unwrap()
        .get(&key(secret))
        .cloned()
        .ok_or_else(|| "this side copy is closed".to_owned())
}

/// The tools a copy is offered.
pub fn list(inner: &Arc<NodeInner>, secret: &str) -> Result<Vec<aspen_core::ToolDef>, String> {
    let b = bound(secret)?;
    let other = matches!(b.who, Who::Other { .. });
    let all = crate::tools::build_tools(inner.clone(), b.agent.clone()).list();
    Ok(all
        .into_iter()
        .filter(|t| TOOLS.contains(&t.name))
        .map(|mut t| {
            if let Some(d) = described(t.name) {
                t.description = d.into();
            }
            let props = t.input_schema["properties"].as_object_mut();
            if let Some(p) = props {
                if other {
                    p.remove("project");
                }
                match t.name {
                    "project_read" => {
                        p.insert(
                            "from".into(),
                            json!({ "type": "integer", "minimum": 1, "description": "The line to begin at, for a long file." }),
                        );
                    }
                    "project_search" => {
                        p.insert("kind".into(), json!({ "type": "string", "enum": KINDS }));
                    }
                    "work_list" if other => {
                        p.insert(
                            "which".into(),
                            json!({ "type": "string", "enum": ["ready", "mine", "all", "requests", "sent"], "default": "ready",
                                    "description": "sent: the requests this project sent to others." }),
                        );
                    }
                    _ => {}
                }
            }
            t
        })
        .collect())
}

/// Where a copy's tool does less than its agent's, or something else.
fn described(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "project_files" => "List a project's shared files: path, size, who wrote it.",
        "project_search" => {
            "Search the project's files, Brief, decisions, notes, and work items. Ranked, best first."
        }
        "standards_get" => {
            "Read one of the project's standards: the approach, the reason for it, and what to change. \
             With `changes` true, you get the difference between the version it uses and the newest one."
        }
        _ => return None,
    })
}

/// A copy calls a tool.
pub async fn call(
    inner: &Arc<NodeInner>,
    secret: &str,
    tool: &str,
    args: Value,
) -> Result<String, String> {
    let b = bound(secret)?;
    if !TOOLS.contains(&tool) {
        return Err(format!("{tool:?} doesn't work in a side copy"));
    }
    if b.calls.fetch_add(1, Ordering::SeqCst) >= CALLS_MAX {
        return Err(format!(
            "this answer has used its {CALLS_MAX} calls of Aspen's tools. Answer from what you have"
        ));
    }
    let from = args["from"].as_u64().filter(|_| tool == "project_read");
    let got = match &b.who {
        Who::Own => {
            // The agent's person, whoever the request seems to be from.
            let me = crate::caller::local(inner);
            crate::caller::scope(me, async {
                crate::tools::for_own_copy(inner, &b.agent, tool, args)
            })
            .await
        }
        Who::Other { project, asker } => {
            let (as_asker, board) = crate::asking::still(inner, &b.agent, project, asker)?;
            crate::caller::scope(as_asker, async {
                crate::tools::for_asker(inner, &b.agent, &board, asker, tool, args)
            })
            .await
        }
    }?;
    Ok(cut(&got, from.unwrap_or(1).max(1) as usize, tool))
}

/// The text from line `from`, as much as one call returns.
fn cut(text: &str, from: usize, tool: &str) -> String {
    let rest = match from {
        0 | 1 => text,
        n => text
            .match_indices('\n')
            .nth(n - 2)
            .map_or("", |(i, _)| &text[i + 1..]),
    };
    if rest.len() <= RESULT_MAX {
        return rest.to_owned();
    }
    let mut end = RESULT_MAX;
    while !rest.is_char_boundary(end) {
        end -= 1;
    }
    // Whole lines, unless one line is all there is.
    let end = rest[..end].rfind('\n').map_or(end, |i| i + 1);
    let more = if tool == "project_read" {
        let next = from.max(1) + rest[..end].matches('\n').count();
        format!("go on with from: {next}")
    } else {
        "ask for less".to_owned()
    };
    format!(
        "{}\n[cut after {} KB: {more}]",
        rest[..end].trim_end(),
        RESULT_MAX / 1000
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asking::tests::rig_as;

    fn bo() -> Who {
        Who::Other {
            project: "app".into(),
            asker: Asker::test("bo", "BO", "builder", "pc"),
        }
    }

    /// Bo asks Ana's agent, which Ana let answer.
    async fn rig(dir: &std::path::Path) -> crate::node::Node {
        let node = rig_as(dir, "owner");
        let n = &node.inner;
        n.store
            .upsert_board_from_console(&json!({
                "id": "app", "charter": "Build the app.",
                "settings": { "work": true, "memory": true },
            }))
            .unwrap();
        n.store
            .upsert_board_from_console(&json!({
                "id": "secret", "name": "Secret plan", "mesh": "acme", "charter": "Hidden.",
                "settings": { "work": true, "memory": true },
                "agents": [crate::store::agent_entry("a@r@mac", "ana", "ana", 1.0)],
            }))
            .unwrap();
        let grant = json!({ "project": "app", "allowance": 1000 });
        crate::asking::allow(n, "a@r", &grant).await.unwrap();
        node
    }

    async fn run(n: &Arc<NodeInner>, secret: &str, tool: &str, args: Value) -> String {
        match call(n, secret, tool, args).await {
            Ok(t) => t,
            Err(e) => format!("refused: {e}"),
        }
    }
    fn has(got: &str, want: &str) {
        assert!(got.contains(want), "{got}\nwanted {want}");
    }
    fn hasnt(got: &str, no: &str) {
        assert!(!got.contains(no), "{got}\nhas {no}");
    }
    fn item(n: &Arc<NodeInner>, project: &str, title: &str) -> String {
        let b = crate::boards::find(n, project).unwrap();
        let new = crate::work::NewItem {
            title: title.into(),
            ..Default::default()
        };
        crate::work::add(n, &b, "a@r", new).unwrap().id
    }

    #[test]
    fn every_tool_reads_and_none_is_unknown() {
        for t in TOOLS {
            assert!(crate::authz::tool_need(t).is_some(), "{t}");
        }
        for t in [
            "bus_send",
            "bus_inbox",
            "bus_status",
            "agent_consult",
            "project_list",
            "project_write",
            "work_claim",
            "standards_review",
            "library_list",
        ] {
            assert!(!TOOLS.contains(&t), "{t}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_asker_reads_one_project_and_nothing_of_the_agents() {
        let t = tempfile::tempdir().unwrap();
        let node = rig(t.path()).await;
        let n = &node.inner;
        let (s, _p) = pass("a@r", bo());
        item(n, "app", "Paint it");
        let hidden = item(n, "secret", "Buy the rival");

        // The project is the node's to say, whatever the copy says.
        for p in ["secret", "Secret plan", ""] {
            let got = run(n, &s, "project_get", json!({ "project": p })).await;
            has(&got, "Build the app.");
            hasnt(&got, "Hidden");
            hasnt(&got, "(you)");
            hasnt(&got, "yours:");
            hasnt(&got, &t.path().to_string_lossy());
            let got = run(n, &s, "work_list", json!({ "project": p, "which": "all" })).await;
            has(&got, "Paint it");
            hasnt(&got, "rival");
        }
        let got = run(n, &s, "work_get", json!({ "id": hidden })).await;
        has(&got, "refused");
        hasnt(&got, "rival");
        let got = run(n, &s, "project_files", json!({})).await;
        hasnt(&got, "folder");
        hasnt(&got, &t.path().to_string_lossy());

        for tool in [
            "bus_send",
            "bus_inbox",
            "work_add",
            "project_write",
            "project_list",
            "agent_consult",
        ] {
            has(&run(n, &s, tool, json!({})).await, "doesn't work");
        }
        for t in list(n, &s).unwrap() {
            assert!(t.input_schema["properties"].get("project").is_none());
        }
        // Transcripts and messages, by any spelling of the kind.
        for k in ["transcript", "message", "work,transcript"] {
            let got = run(n, &s, "project_search", json!({ "query": "x", "kind": k })).await;
            has(&got, "refused");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn requests_name_only_projects_the_asker_reads() {
        let t = tempfile::tempdir().unwrap();
        let node = rig(t.path()).await;
        let n = &node.inner;
        let (app, sec) = (
            crate::boards::find(n, "app").unwrap(),
            crate::boards::find(n, "secret").unwrap(),
        );
        crate::work::request(n, &sec, "a@r", Some(&app), "Sell it", "").unwrap();
        // One that the agent sent for its other project.
        crate::work::request(n, &app, "a@r", Some(&sec), "Fix the door", "").unwrap();
        let (s, _p) = pass("a@r", bo());
        let got = run(n, &s, "work_list", json!({ "which": "sent" })).await;
        has(&got, "1 request");
        hasnt(&got, "Sell it");
        hasnt(&got, "Secret");
        hasnt(&got, "door");
        // Its own person's copy sees the agent's own.
        let (own, _q) = pass("a@r", Who::Own);
        let args = json!({ "which": "sent", "project": "app" });
        let got = run(n, &own, "work_list", args).await;
        has(&got, "Sell it");
        has(&got, "Fix the door");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_ends_with_the_copy_the_role_and_the_permission() {
        let t = tempfile::tempdir().unwrap();
        let node = rig(t.path()).await;
        let n = &node.inner;
        let get = |s: String| async move { run(n, &s, "project_get", json!({})).await };
        let (s, p) = pass("a@r", bo());
        has(&get(s.clone()).await, "Build the app.");
        has(&get("guess".into()).await, "closed");

        // An observer can't ask, and someone else's machine isn't Bo's.
        for (id, node) in [("cy", "lap"), ("di", "far"), ("bo", "lap")] {
            let who = Who::Other {
                project: "app".into(),
                asker: Asker::test(id, "X", "builder", node),
            };
            let (s, _p) = pass("a@r", who);
            has(&get(s).await, "refused");
        }

        let grant = |aspen: bool| json!({ "project": "app", "allowance": 1000, "aspen": aspen });
        crate::asking::allow(n, "a@r", &grant(false)).await.unwrap();
        has(&get(s.clone()).await, "turned Aspen's tools off");
        crate::asking::allow(n, "a@r", &grant(true)).await.unwrap();
        has(&get(s.clone()).await, "Build the app.");
        crate::asking::stop(n, "a@r", "app").await.unwrap();
        has(&get(s.clone()).await, "refused");

        crate::asking::allow(n, "a@r", &grant(true)).await.unwrap();
        has(&get(s.clone()).await, "Build the app.");
        drop(p);
        has(&get(s).await, "closed");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_answer_has_its_calls() {
        let t = tempfile::tempdir().unwrap();
        let node = rig(t.path()).await;
        let n = &node.inner;
        let (s, p) = pass("a@r", bo());
        for _ in 0..CALLS_MAX {
            hasnt(&run(n, &s, "work_list", json!({})).await, "refused");
        }
        has(&run(n, &s, "work_list", json!({})).await, "has used its");
        p.next_answer();
        hasnt(&run(n, &s, "work_list", json!({})).await, "refused");
    }

    #[test]
    fn a_long_result_is_cut_at_a_line_and_goes_on() {
        assert_eq!(cut("a\nb\nc", 1, "project_read"), "a\nb\nc");
        assert_eq!(cut("a\nb\nc", 3, "project_read"), "c");
        assert_eq!(cut("a\nb\nc", 9, "project_read"), "");
        let long: String = (1..=9000).map(|i| format!("line {i}\n")).collect();
        let got = cut(&long, 1, "project_read");
        assert!(got.len() < RESULT_MAX + 100);
        let next: usize = got
            .rsplit("from: ")
            .next()
            .unwrap()
            .trim_end_matches(']')
            .parse()
            .unwrap();
        has(&got, &format!("line {}\n[cut", next - 1));
        assert!(cut(&long, next, "project_read").starts_with(&format!("line {next}\n")));
        // One line with no end, in a script of more than a byte a letter.
        let got = cut(&"é".repeat(RESULT_MAX), 1, "work_get");
        has(&got, "ask for less");
    }
}
