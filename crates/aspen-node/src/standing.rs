//! What an agent is told about its person's role on a project (w-6204): what
//! the role leaves out, what works instead, and which agents answer
//! questions. The agent reads it when it starts, when it joins the project,
//! and when the role or the list of answerers changes. It is made from the
//! signed role list, so it says what the checks in authz.rs do.
//!
//! What each agent was last told is kept (`role_told`), so a change is told
//! once, also over a restart of the node.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::authz::Cap;
use crate::node::NodeInner;
use crate::store::Board;

/// Of an answerer's text, how much an agent reads here. `agent_consult` with
/// only a project gives the whole of it.
const TEXT_MAX: usize = 160;

/// This node's person on a project: their role and the list that gives it.
struct Role {
    name: String,
    person: String,
    list: aspen_wire::identity::RoleList,
    now: u64,
}

impl Role {
    fn may(&self, cap: Cap) -> bool {
        cap.held(&self.list, &self.person, self.now)
    }
}

/// None when nothing limits this node's person: one person's mesh, or its
/// owner's. An error when the list says nothing now, such as one that ran
/// out: then nothing is told, rather than that everything is refused.
fn role(inner: &NodeInner, b: &Board) -> Result<Option<Role>, ()> {
    let Some(mesh) = inner.mesh() else {
        return Ok(None);
    };
    let of = crate::boards::mesh_of(inner, b);
    let local = crate::caller::local(inner);
    if (of == mesh.mesh_name() && local.mesh_owner) || crate::authz::owner_in_mesh(inner, &of) {
        return Ok(None);
    }
    let Some(person) = crate::holders::me(inner, &of).person else {
        return Ok(None);
    };
    let list = mesh.role_list(&b.id).filter(|l| l.org == of).ok_or(())?;
    let name = list.role_of(&person).ok_or(())?.to_owned();
    let r = Role {
        name,
        person,
        list,
        now: crate::store::now_epoch() as u64,
    };
    r.may(Cap::ProjectRead).then_some(Some(r)).ok_or(())
}

/// Whether this node's agents may post to the team.
pub fn may_post(inner: &NodeInner, b: &Board) -> bool {
    !matches!(role(inner, b), Ok(Some(r)) if !r.may(Cap::AgentMessage))
}

/// The agents that answer, `others` leaving out this node's person's own.
fn answerers(inner: &NodeInner, b: &Board, me: &str, others: bool) -> Vec<String> {
    let mesh = crate::boards::mesh_of(inner, b);
    let mine = crate::boards::holder_key(&crate::holders::me(inner, &mesh));
    let my_addr = format!("{me}@{}", inner.node_name());
    crate::asking::live(b)
        .iter()
        .filter(|e| e["id"].as_str() != Some(&my_addr))
        .filter(|e| !others || e["person"].as_str() != Some(&mine))
        .map(|e| {
            let text = e["text"].as_str().unwrap_or("");
            let short: String = text.chars().take(TEXT_MAX).collect();
            let more = if short.len() < text.len() { "…" } else { "" };
            let who = format!("@{}", e["agent"].as_str().unwrap_or("?"));
            match text {
                "" => who,
                _ => format!("{who}: {}", json!(format!("{short}{more}"))),
            }
        })
        .collect()
}

/// What `agent` reads about its person's role on `b`; empty when there is
/// nothing to say.
fn text(inner: &NodeInner, b: &Board, agent: &str) -> Result<String, ()> {
    let role = role(inner, b)?;
    let limited = role.as_ref().filter(|r| !r.may(Cap::WorkWrite));
    let asks = role.as_ref().is_none_or(|r| r.may(Cap::ConsultAsk));
    let answer = answerers(inner, b, agent, limited.is_none());
    let mut out = String::new();
    if let Some(r) = limited {
        out.push_str(&format!(
            "On \u{201c}{}\u{201d} your person is {} {}.",
            b.name,
            article(&r.name),
            r.name
        ));
    }
    if asks && !answer.is_empty() {
        let lead = if out.is_empty() {
            format!("To ask the project \u{201c}{}\u{201d} a question", b.name)
        } else {
            " To ask the project a question".to_owned()
        };
        out.push_str(&format!(
            "{lead}, use agent_consult with project {}. Who answers, with when to ask each, as their \
             people wrote it: {}.",
            json!(b.name),
            answer.join("; ")
        ));
    } else if asks && limited.is_some() {
        out.push_str(" No agent answers questions about it yet.");
    }
    let code = crate::code::told(b, role.as_ref().is_none_or(|r| r.may(Cap::CodeRead)));
    if !code.is_empty() {
        out.push_str(if out.is_empty() { "" } else { " " });
        out.push_str(&code);
    }
    if let Some(r) = limited {
        if r.may(Cap::WorkRequest) && crate::projects::work_on(b) {
            out.push_str(" To ask for work, use work_request.");
        }
        let no = refused(r);
        if !no.is_empty() {
            out.push_str(&format!(" The role doesn't allow {}.", either(&no)));
        }
    }
    Ok(out)
}

fn refused(r: &Role) -> Vec<&'static str> {
    [
        (Cap::ConsultAsk, "questions to its agents"),
        (
            Cap::AgentMessage,
            "messages to other people's agents or posts to the team",
        ),
        (Cap::FilesWrite, "changes to the project's files"),
        (Cap::MemoryWrite, "changes to its memory"),
        (Cap::WorkWrite, "changes to its work items"),
    ]
    .into_iter()
    .filter(|(c, _)| !r.may(*c))
    .map(|(_, t)| t)
    .collect()
}

fn either(l: &[&str]) -> String {
    match l {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{}, or {last}", first.join(", ")),
    }
}

fn article(w: &str) -> &'static str {
    if w.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    }
}

fn active(b: &Board) -> bool {
    crate::projects::status(b) == "active"
}

/// For the instructions `agent` starts with: each project it is on.
pub fn for_agent(inner: &Arc<NodeInner>, agent: &str) -> String {
    crate::projects::of_agent(inner, agent)
        .iter()
        .filter(|b| active(b))
        .map(|b| on_joining(inner, b, agent))
        .collect()
}

/// For the first lines about `b` that `agent` reads. Notes that it was told.
pub fn on_joining(inner: &NodeInner, b: &Board, agent: &str) -> String {
    let Ok(t) = text(inner, b, agent) else {
        return String::new();
    };
    if let Err(e) = inner.store.set_role_told(agent, &b.id, &t) {
        tracing::warn!(agent, error = %e, "what the agent was told about its role isn't kept");
    }
    match t.as_str() {
        "" => t,
        _ => format!("\n\n{t}"),
    }
}

/// For `project_get`.
pub fn shown(inner: &NodeInner, b: &Board, agent: &str) -> String {
    text(inner, b, agent).unwrap_or_default()
}

/// Tell this node's agents what changed since each was last told: a role
/// list or a project's answerers came in.
pub fn tell(inner: &Arc<NodeInner>) {
    let agents: Vec<String> = inner
        .store
        .agents()
        .unwrap_or_default()
        .into_iter()
        .map(|a| a.name)
        .collect();
    let told = inner.store.role_told().unwrap_or_default();
    let mut on = std::collections::BTreeSet::new();
    for agent in &agents {
        for b in crate::projects::of_agent(inner, agent) {
            on.insert((agent.clone(), b.id.clone()));
            if !active(&b) {
                continue;
            }
            let Ok(new) = text(inner, &b, agent) else {
                continue;
            };
            let old = told.get(&(agent.clone(), b.id.clone()));
            if old.map(String::as_str).unwrap_or("") == new {
                continue;
            }
            let say = if new.is_empty() {
                format!(
                    "[project] Your person's role on \u{201c}{}\u{201d}, who answers questions about it, or \
                     the list of its code changed. What you were told about that no longer applies.",
                    b.name
                )
            } else {
                format!("[project] {new}")
            };
            let _ = inner.store.set_role_told(agent, &b.id, &new);
            let display = format!("@{}", crate::addr::bare(agent));
            let thread = format!("project:{}", b.id);
            match inner.store.insert_message(
                "operator",
                agent,
                &display,
                "ambient",
                &say,
                Some(&thread),
                None,
                None,
            ) {
                Ok(_) => inner.tick_delivery(agent),
                Err(e) => tracing::warn!(agent, error = %e, "a change of role not queued"),
            }
        }
    }
    // Off the project: told again if it comes back.
    for (agent, project) in told.keys().filter(|k| !on.contains(k)) {
        let _ = inner.store.forget_role_told(agent, project);
    }
}

/// What works instead, for the end of a refusal of `agent`'s tool call.
pub fn instead(inner: &Arc<NodeInner>, agent: &str) -> String {
    let mut out = String::new();
    for b in crate::projects::of_agent(inner, agent)
        .iter()
        .filter(|b| active(b))
    {
        let Ok(Some(r)) = role(inner, b) else {
            continue;
        };
        let name: Value = json!(b.name);
        if r.may(Cap::ConsultAsk) && !answerers(inner, b, agent, false).is_empty() {
            out.push_str(&format!(
                " To ask a question, use agent_consult with project {name}."
            ));
        }
        if r.may(Cap::WorkRequest) && crate::projects::work_on(b) {
            out.push_str(&format!(
                " To ask for work, use work_request with project {name}."
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(n: &Arc<NodeInner>, agent: &str) -> Vec<String> {
        n.store
            .pending_for(agent)
            .unwrap()
            .into_iter()
            .map(|m| m.body)
            .filter(|b| b.contains("your person is") || b.contains("Your person's role"))
            .collect()
    }

    fn answers(n: &Arc<NodeInner>, text: &str, stamp: f64) {
        let e = json!({ "id": "main@web@pc", "agent": "main@web@pc", "node": "pc", "person": "bo",
                        "person_name": "BO", "text": text, "at": stamp, "edited": stamp });
        crate::boards::patch_and_notify(n, &json!({ "id": "app", "answers": [e] })).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_contributors_agent_hears_what_its_role_leaves_out_once() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::asking::tests::rig_as(t.path(), "contributor");
        let n = &node.inner;
        let start = for_agent(n, "a@r");
        assert!(start.contains("your person is a contributor"), "{start}");
        assert!(start.contains("No agent answers questions"), "{start}");
        tell(n);
        assert!(told(n, "a@r").is_empty(), "its start said it");
        let now = crate::store::now_epoch();
        answers(n, "Billing \"rules\"", now);
        let l = told(n, "a@r");
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].contains("agent_consult with project \"App\""), "{l:?}");
        // The text is quoted: it's another person's.
        assert!(
            l[0].contains(r#"@main@web@pc: "Billing \"rules\"""#),
            "{l:?}"
        );
        tell(n);
        assert_eq!(told(n, "a@r").len(), 1, "once");
        assert!(l[0].contains("doesn't allow messages to other people's agents"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refusal_names_what_works_and_ones_own_person_is_never_refused() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::asking::tests::rig_as(t.path(), "contributor");
        let n = &node.inner;
        answers(n, "Billing", crate::store::now_epoch());
        let tools = crate::tools::build_tools(n.clone(), "a@r".into());
        let call = |name: &str, a: Value| tools.call(name, a);
        let e = call("bus_send", json!({ "to": "@main@web@pc", "body": "Hi" }));
        let e = format!("{e:?}");
        assert!(
            e.contains("agent.message") && e.contains("use agent_consult"),
            "{e}"
        );
        let e = call("bus_send", json!({ "to": "@operator", "body": "Hi" }));
        assert!(format!("{e:?}").contains("Sent"), "{e:?}");
        // Asking a project needs no switch; asking one's own agents does.
        let r = call("agent_consult", json!({ "project": "App" }));
        assert!(format!("{r:?}").contains("Who answers"), "{r:?}");
        let r = call("agent_consult", json!({ "agent": "a@r", "question": "Q" }));
        assert!(format!("{r:?}").contains("their other agents"), "{r:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_contributor_puts_their_own_agent_on_the_team_and_an_observer_doesnt() {
        for (role, ok) in [
            ("contributor", true),
            ("builder", true),
            ("observer", false),
        ] {
            let t = tempfile::tempdir().unwrap();
            let node = crate::asking::tests::rig_as(t.path(), role);
            let n = &node.inner;
            let r = crate::boards::may_join(n, Some("app"));
            assert_eq!(r.is_ok(), ok, "{role}: {r:?}");
            if let Err(e) = r {
                assert!(e.to_string().contains("on no project"), "{e}");
            }
            // Not known here yet: checked when it arrives.
            assert!(crate::boards::may_join(n, Some("later")).is_ok());
            let c = crate::caller::local(n);
            let patch = json!({ "id": "app", "layout": { "kind": "session", "id": "p1", "agent": "a@r@mac" }, "bench": [] });
            let gone =
                json!({ "id": "app", "layout": { "kind": "empty", "id": "p1" }, "bench": [] });
            for p in [patch, gone] {
                let r = crate::caller::scope(c.clone(), async {
                    crate::boards::patch_and_notify(n, &p)
                })
                .await;
                // It's on the project already, and its person can always take
                // it off.
                assert!(r.is_ok(), "{role} {p}: {r:?}");
            }
            let p = json!({ "id": "app", "layout": { "kind": "session", "id": "p1", "agent": "a@r@mac" }, "bench": [] });
            let r = crate::caller::scope(c, async { crate::boards::patch_and_notify(n, &p) }).await;
            assert_eq!(r.is_ok(), ok, "{role} puts it back: {r:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_console_hears_what_its_person_can_use() {
        for (role, opens, runs) in [("contributor", false, false), ("builder", true, true)] {
            let t = tempfile::tempdir().unwrap();
            let node = crate::asking::tests::rig_as(t.path(), role);
            let n = &node.inner;
            let mut b = crate::boards::find(n, "app").unwrap();
            let bo = crate::store::agent_entry("main@web@pc", "bo", "bo", 1.0);
            b.agents.as_mut().unwrap().as_array_mut().unwrap().push(bo);
            let y = crate::boards::yours(n, &b).unwrap();
            assert_eq!(y["role"], role);
            assert_eq!(y["whose"], json!({ "main@web@pc": "BO" }), "not its own");
            let has = |c: &str| y["may"].as_array().unwrap().contains(&json!(c));
            assert_eq!(has("desk.read"), opens, "{y}");
            assert_eq!(has("agent.run.write"), runs, "{y}");
            assert!(has("agent.run.read") && has("consult.ask"), "{y}");
            assert_eq!(y["closed"].as_array().unwrap().is_empty(), opens, "{y}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_contributor_asks_their_own_project_for_work() {
        for (role, asks) in [("contributor", true), ("builder", false)] {
            let t = tempfile::tempdir().unwrap();
            let node = crate::asking::tests::rig_as(t.path(), role);
            let n = &node.inner;
            crate::boards::patch_and_notify(
                n,
                &json!({ "id": "app", "settings": { "work": true } }),
            )
            .unwrap();
            let tools = crate::tools::build_tools(n.clone(), "a@r".into());
            let r = tools.call(
                "work_request",
                json!({ "project": "App", "title": "A limit" }),
            );
            assert_eq!(r.is_ok(), asks, "{role}: {r:?}");
            if asks {
                let w = crate::work::items(n, "app").remove(0);
                assert!(w.is_open_request());
                let task = crate::work::WorkItem {
                    kind: "task".into(),
                    ..w
                };
                assert!(!task.is_open_request(), "only a request");
            }
        }
    }
}
