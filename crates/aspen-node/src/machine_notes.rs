//! Machine notices (w-b577, docs/SERVICING.md §8f): what a node's owner
//! tells every agent on the machine, such as "the GPU is in use until 5".
//!
//! A notice is never queued for an agent. The node looks for the ones an
//! agent hasn't seen at the moment it writes to it (delivery.rs), so one
//! that ended or was retracted before that is never seen. It starts no
//! turn. `machine_note_told` has a row for each agent that got one, taken
//! before the write, so no agent gets a notice twice.

use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::caller::By;
use crate::node::NodeInner;
use crate::store::{now_epoch, StoredMessage};

const TEXT_MAX: usize = 4096;
/// The most in effect at once: all of them can go with one message.
const MOST: usize = 20;
/// How long an ended notice is kept.
pub const KEEP_SECS: f64 = 30.0 * 86400.0;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MachineNote {
    pub id: String,
    pub text: String,
    pub at: f64,
    /// Seconds since 1970; none: until it's retracted.
    pub expires: Option<f64>,
    pub by: By,
}

/// What the console sends.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Post {
    pub node: Option<String>,
    pub text: String,
    pub expires: Option<f64>,
}

/// The notices in effect, each with the agents that got it.
pub fn list(inner: &NodeInner) -> Result<Value> {
    let agents: Vec<String> = inner
        .store
        .agents()?
        .into_iter()
        .filter(|a| a.moved_to.is_none())
        .map(|a| a.name)
        .collect();
    let mut out = Vec::new();
    for n in inner.store.machine_notes(now_epoch())? {
        let told = inner.store.machine_note_told(&n.id)?;
        let mut v = json!(n);
        v["told"] = json!(told);
        v["waiting"] = json!(agents.iter().filter(|a| !told.contains(a)).count());
        out.push(v);
    }
    Ok(json!({ "node": inner.node_name(), "notices": out }))
}

pub fn post(inner: &Arc<NodeInner>, p: &Post) -> Result<Value> {
    let text = p.text.trim();
    if text.is_empty() {
        bail!("write the notice first");
    }
    if text.len() > TEXT_MAX {
        bail!("the notice is longer than {TEXT_MAX} bytes");
    }
    let now = now_epoch();
    if p.expires.is_some_and(|e| !e.is_finite() || e <= now) {
        bail!("the notice would end in the past");
    }
    if inner.store.machine_notes(now)?.len() >= MOST {
        bail!("{MOST} notices are in effect here already; retract one first");
    }
    let n = MachineNote {
        id: format!("n-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
        text: text.to_owned(),
        at: now,
        expires: p.expires,
        by: crate::caller::by(inner),
    };
    inner.store.add_machine_note(&n)?;
    recount(inner);
    list(inner)
}

/// Who didn't get it yet, doesn't. Who did isn't told.
pub fn retract(inner: &Arc<NodeInner>, id: &str) -> Result<Value> {
    if !inner.store.retract_machine_note(id, now_epoch())? {
        bail!("no notice {id:?} is in effect here");
    }
    recount(inner);
    list(inner)
}

/// The notices an agent is still to get.
pub fn unseen(inner: &NodeInner, agent: &str) -> Vec<MachineNote> {
    inner
        .store
        .machine_notes_for(agent, now_epoch())
        .unwrap_or_default()
}

/// Take what the agent hasn't seen, to write it now. With `began`, the
/// start of a turn, only what was posted before that turn.
pub fn take(inner: &NodeInner, agent: &str, began: Option<f64>) -> Vec<MachineNote> {
    unseen(inner, agent)
        .into_iter()
        .filter(|n| began.is_none_or(|b| n.at <= b))
        .filter(|n| {
            inner
                .store
                .tell_machine_note(&n.id, agent, now_epoch())
                .unwrap_or(false)
        })
        .collect()
}

/// The write failed: the agent didn't get them after all.
pub fn give_back(inner: &NodeInner, agent: &str, notes: &[MachineNote]) {
    for n in notes {
        let _ = inner.store.untell_machine_note(&n.id, agent);
    }
}

fn clock(t: f64) -> String {
    crate::when::local_time(t as i64).unwrap_or_else(|| "an unknown time".into())
}

/// A notice as the agent reads it, in the envelope of Aspen's own notes.
pub fn message(node: &str, agent: &str, n: &MachineNote) -> StoredMessage {
    let until = match n.expires {
        Some(e) => format!("in effect until {}", clock(e)),
        None => "in effect until it's retracted".into(),
    };
    let who = match n.by.name.trim() {
        "" => String::new(),
        name => format!(" by {name}"),
    };
    StoredMessage {
        id: 0,
        uuid: n.id.clone(),
        thread: None,
        sender: "operator".into(),
        recipient: agent.into(),
        to_display: format!("@{}", crate::addr::bare(agent)),
        urgency: "ambient".into(),
        body: format!(
            "[machine] A notice for every agent on {node}, posted {}{who}, {until}. It needs no reply.\n\n{}",
            clock(n.at),
            n.text
        ),
        record_ref: None,
        created_at: n.at,
        delivered_at: None,
        delivered_via: None,
        ingested_at: None,
        post: None,
    }
}

/// Count again what waits for each running agent, so that the consoles
/// say so. Also each minute, because a notice ends by itself.
pub fn recount(inner: &Arc<NodeInner>) {
    let live: Vec<_> = inner.sessions.lock().unwrap().values().cloned().collect();
    let mut changed = false;
    for s in live {
        let n = crate::delivery::notes(inner, &s.name).len();
        changed |= std::mem::replace(&mut s.summary.lock().unwrap().notes, n) != n;
    }
    if changed {
        crate::federation::broadcast_roster(inner);
    }
}

/// The same call on another machine.
pub async fn elsewhere(inner: &NodeInner, node: &str, op: &str, body: Value) -> Result<Value> {
    let mesh = inner.mesh().ok_or_else(|| anyhow!("not in a mesh"))?;
    mesh.api_call(node, op, "", body, std::time::Duration::from_secs(15))
        .await
        .map_err(|e| {
            if crate::federation::is_unknown_op(&e.to_string()) {
                anyhow!("{node} runs an older version of Aspen, without machine notices")
            } else {
                e
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_agent_gets_a_notice_once_and_only_while_it_is_in_effect() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::node::Node::open(&t.path().join("data")).unwrap();
        let n = &node.inner;
        for a in ["ana@app", "bo@app"] {
            let c = aspen_core::Harness::Claude;
            n.store
                .register_agent(a, t.path(), "x", a, None, None, c)
                .unwrap();
        }
        let say = |text: &str, expires| Post {
            text: text.into(),
            expires,
            ..Default::default()
        };
        assert!(post(n, &say(" ", None)).is_err());
        assert!(post(n, &say("x", Some(now_epoch() - 1.0))).is_err());
        let v = post(n, &say("The GPU is busy", None)).unwrap();
        let id = v["notices"][0]["id"].as_str().unwrap().to_owned();
        assert_eq!(v["notices"][0]["waiting"], 2);

        // Not in a turn that began before it was posted.
        assert!(take(n, "ana@app", Some(now_epoch() - 60.0)).is_empty());
        let got = take(n, "ana@app", Some(now_epoch() + 1.0));
        assert_eq!(got.len(), 1);
        assert!(message("box", "ana@app", &got[0])
            .body
            .contains("every agent on box"));
        assert!(take(n, "ana@app", None).is_empty());
        assert_eq!(list(n).unwrap()["notices"][0]["told"], json!(["ana@app"]));
        // A write that failed doesn't count.
        give_back(n, "ana@app", &got);
        assert_eq!(take(n, "ana@app", None).len(), 1);
        // A new name is the same agent.
        n.store.rename_agent_for_test("ana@app", "eve@app");
        assert!(take(n, "eve@app", None).is_empty());

        // Retracted, or ended, before its turn: it never gets it.
        retract(n, &id).unwrap();
        assert!(retract(n, &id).is_err());
        assert!(take(n, "bo@app", None).is_empty());
        post(n, &say("Soon over", Some(now_epoch() + 0.05))).unwrap();
        assert_eq!(crate::delivery::notes(n, "bo@app").len(), 1);
        std::thread::sleep(std::time::Duration::from_millis(80));
        assert!(take(n, "bo@app", None).is_empty());
        assert!(crate::delivery::notes(n, "bo@app").is_empty());
    }
}
