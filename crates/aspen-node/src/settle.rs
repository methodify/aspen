//! Aspen's own notices wait until something else is written to the agent
//! (delivery.rs), and an agent can be idle for days. Before they go out,
//! they are compared with how things stand: a work notice whose item no longer needs
//! what it says is left out, the requests that still wait become one
//! notice, and joined and left notices become the difference that remains.
//!
//! Only ambient rows are touched. What a person or an agent wrote always
//! arrives as it was written.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::node::NodeInner;
use crate::store::StoredMessage;
use crate::work::WorkItem;

const ONE_REQUEST: &str = "It isn't ready until a member accepts it (work_accept)";
const REQUESTS: &str = "ready until a member accepts it (work_accept)";
const TEAM: &str = "[project] On the operator's project \u{201c}";
const PUT_ON: &str = "[project] The operator put you on the project \u{201c}";
const NOW: &str = ". With you now: ";

/// What goes out, and what changes in the store when it does.
pub struct Settled {
    pub keep: Vec<StoredMessage>,
    /// Rows that no longer say anything the agent needs.
    pub drop: Vec<i64>,
    /// Rows of `keep` whose text is new.
    pub rewritten: Vec<(i64, String)>,
}

impl Settled {
    /// Record it, so that a write that fails starts from here.
    pub fn save(self, inner: &NodeInner) -> Vec<StoredMessage> {
        for (id, body) in &self.rewritten {
            if let Err(e) = inner.store.set_message_body(*id, body) {
                tracing::warn!(id, error = %e, "a waiting notice kept its old text");
            }
        }
        if let Err(e) = inner.store.mark_delivered(&self.drop, "outdated", None) {
            tracing::warn!(error = %e, "outdated notices not marked");
        }
        self.keep
    }
}

/// Compare what waits for `agent` with the ledger and its teams. Reads only.
pub fn settle(inner: &Arc<NodeInner>, agent: &str, pending: Vec<StoredMessage>) -> Settled {
    let mut drop: BTreeSet<i64> = BTreeSet::new();
    let mut text: BTreeMap<i64, String> = BTreeMap::new();
    // By thread, which is the project: its request rows, and its team rows.
    let mut asks: BTreeMap<String, Vec<&StoredMessage>> = BTreeMap::new();
    let mut teams: BTreeMap<String, Vec<&StoredMessage>> = BTreeMap::new();
    for m in pending.iter().filter(|m| m.urgency == "ambient") {
        let thread = m.thread.clone().unwrap_or_default();
        if m.body.starts_with("[work] ") {
            if m.body.lines().next().is_some_and(|l| l.contains(REQUESTS)) {
                asks.entry(thread).or_default().push(m);
            } else if !still_so(inner, agent, &m.body) {
                drop.insert(m.id);
            }
        } else if m.body.starts_with(TEAM) {
            teams.entry(thread).or_default().push(m);
        } else if m.body.starts_with(PUT_ON) {
            // It names the whole team: what came before is in it.
            drop.extend(
                teams
                    .remove(&thread)
                    .unwrap_or_default()
                    .iter()
                    .map(|m| m.id),
            );
        }
    }
    for rows in asks.values() {
        let mut open: Vec<WorkItem> = Vec::new();
        let mut unknown = false;
        for id in rows.iter().flat_map(|m| ids(&m.body)) {
            match inner.store.work_item(&id) {
                Ok(Some(w)) if !w.is_open_request() || open.iter().any(|o| o.id == w.id) => {}
                Ok(Some(w)) => open.push(w),
                _ => unknown = true,
            }
        }
        // Not in the ledger here: nothing to compare with, so say it as it was.
        if unknown {
            continue;
        }
        let (Some(last), false) = (rows.last(), open.is_empty()) else {
            drop.extend(rows.iter().map(|m| m.id));
            continue;
        };
        if rows.len() == 1 && ids(&last.body).len() == open.len() {
            continue;
        }
        drop.extend(rows[..rows.len() - 1].iter().map(|m| m.id));
        let name = crate::boards::find(inner, &open[0].project)
            .map(|b| b.name)
            .unwrap_or_default();
        text.insert(last.id, requests(&name, &open));
    }
    for (thread, rows) in &teams {
        // One change is news as it is.
        let (Some(last), true) = (rows.last(), rows.len() > 1) else {
            continue;
        };
        let board = thread
            .strip_prefix("project:")
            .and_then(|id| crate::boards::find(inner, id));
        let (Some(b), Some(before)) = (board, team_before(&rows[0].body)) else {
            continue;
        };
        let mut now: BTreeSet<String> = crate::topology::board_panes(inner, &b)
            .into_iter()
            .collect();
        // Off the team by now: another notice says that.
        let on = now.remove(agent);
        drop.extend(rows[..rows.len() - 1].iter().map(|m| m.id));
        if !on || now == before {
            drop.insert(last.id);
        } else {
            text.insert(last.id, team_text(&b.name, &before, &now));
        }
    }
    let mut rewritten = Vec::new();
    let keep = pending
        .into_iter()
        .filter(|m| !drop.contains(&m.id))
        .map(|mut m| {
            if let Some(t) = text.remove(&m.id).filter(|t| *t != m.body) {
                rewritten.push((m.id, t.clone()));
                m.body = t;
            }
            m
        })
        .collect();
    Settled {
        keep,
        drop: drop.into_iter().collect(),
        rewritten,
    }
}

/// Whether a work notice about one item still holds. One that isn't
/// recognized does.
fn still_so(inner: &NodeInner, agent: &str, body: &str) -> bool {
    let Some(w) = ids(body)
        .first()
        .and_then(|id| inner.store.work_item(id).ok().flatten())
    else {
        return true;
    };
    let mine = w
        .assignee
        .as_deref()
        .is_some_and(|a| crate::project_memory::same_agent(a, agent));
    if body.ends_with(" to you.") {
        mine && w.status != "done" && !w.deleted
    } else if body.contains(", who claimed it first. It is not yours;") {
        !mine
    } else if body.contains(" accepted your request ") && body.ends_with("when it's closed.") {
        // Closed: that has a notice of its own.
        w.status != "done"
    } else {
        true
    }
}

/// The items a notice is about: the first one named, or one for each line
/// of a list. An item reads `w-3f9a [open p2 task] …` (`WorkItem::line`).
fn ids(body: &str) -> Vec<String> {
    let id = |s: &str| -> Option<String> {
        let end = s[2..]
            .find(|c: char| !c.is_ascii_hexdigit())
            .map(|n| n + 2)?;
        (end > 2 && s[end..].starts_with(" [")).then(|| s[..end].to_owned())
    };
    let list: Vec<String> = body
        .lines()
        .filter_map(|l| l.strip_prefix("- ").filter(|l| l.starts_with("w-")))
        .filter_map(id)
        .collect();
    if !list.is_empty() {
        return list;
    }
    body.match_indices("w-")
        .find_map(|(i, _)| id(&body[i..]))
        .into_iter()
        .collect()
}

fn requests(project: &str, open: &[WorkItem]) -> String {
    let head = match open.len() {
        1 => format!("1 request to \u{201c}{project}\u{201d} waits for an answer. {ONE_REQUEST}"),
        n => format!(
            "{n} requests to \u{201c}{project}\u{201d} wait for an answer. None is {REQUESTS}"
        ),
    };
    let mut out = format!(
        "[work] {head} or declines it with a reason (work_decline). To ask an agent about its request, message its address with bus_send."
    );
    for w in open {
        let from = w.request().map(|r| r.sender()).unwrap_or_default();
        out.push_str(&format!("\n- {}, from {from}", w.line()));
    }
    out
}

fn names(s: &str) -> BTreeSet<String> {
    s.split(", ")
        .filter_map(|n| n.trim().strip_prefix('@'))
        .map(str::to_owned)
        .collect()
}

/// The team as the agent last knew it: what the first notice says it was,
/// without who joined and with who left.
fn team_before(body: &str) -> Option<BTreeSet<String>> {
    let (head, now) = body.rsplit_once(NOW)?;
    let (_, parts) = head.rsplit_once("\u{201d}: ")?;
    let mut team = names(now.trim_end().trim_end_matches('.'));
    for p in parts.split("; ") {
        if let Some(j) = p.strip_suffix(" joined") {
            for n in names(j) {
                team.remove(&n);
            }
        } else if let Some(l) = p.strip_suffix(" left") {
            team.extend(names(l));
        }
    }
    Some(team)
}

/// A change of the team, for a member that stays on it.
pub fn team_text(project: &str, before: &BTreeSet<String>, now: &BTreeSet<String>) -> String {
    let list = |v: Vec<&String>| {
        v.iter()
            .map(|m| format!("@{m}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let joined: Vec<&String> = now.difference(before).collect();
    let left: Vec<&String> = before.difference(now).collect();
    let mut parts = Vec::new();
    if !joined.is_empty() {
        parts.push(format!("{} joined", list(joined)));
    }
    if !left.is_empty() {
        parts.push(format!("{} left", list(left)));
    }
    format!(
        "{TEAM}{project}\u{201d}: {}{NOW}{}.",
        parts.join("; "),
        if now.is_empty() {
            "nobody".to_owned()
        } else {
            list(now.iter().collect())
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::now_epoch;
    use serde_json::json;

    fn wait(n: &Arc<NodeInner>, urgency: &str, body: &str) {
        let thread = Some("project:app");
        n.store
            .insert_message("operator", "a@r", "@a", urgency, body, thread, None, None)
            .unwrap();
    }

    fn put(n: &Arc<NodeInner>, id: &str, more: serde_json::Value) -> WorkItem {
        let mut w = json!({ "id": id, "project": "app", "title": "Fix it", "by": "operator",
                            "at": 1.0, "edited": 1.0 });
        for (k, v) in more.as_object().unwrap() {
            w[k] = v.clone();
        }
        let w: WorkItem = serde_json::from_value(w).unwrap();
        n.store.put_work(&w).unwrap();
        w
    }

    fn request(n: &Arc<NodeInner>, id: &str, state: &str) -> WorkItem {
        let kind = if state == "open" { "request" } else { "task" };
        let r = json!({ "from": "x@y", "node": "far", "state": state });
        put(n, id, json!({ "kind": kind, "metadata": { "request": r } }))
    }

    fn asks(w: &WorkItem) -> String {
        format!(
            "[work] @x@y@far on \u{201c}Site\u{201d} asks \u{201c}App\u{201d}: {}. It isn't ready until a member accepts it (work_accept) or declines it with a reason (work_decline). To ask @x@y@far about it, message that address with bus_send.",
            w.line()
        )
    }

    /// What the agent would get, saved as a delivery saves it.
    fn go(n: &Arc<NodeInner>) -> Vec<String> {
        let waits = n.store.pending_for("a@r").unwrap();
        let out = settle(n, "a@r", waits).save(n);
        let left = n.store.pending_for("a@r").unwrap();
        let bodies = |v: &[StoredMessage]| v.iter().map(|m| m.body.clone()).collect::<Vec<_>>();
        assert_eq!(bodies(&out), bodies(&left), "the store has the same");
        bodies(&out)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn answered_requests_go_and_the_rest_are_one_notice() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::asking::tests::rig_as(t.path(), "builder");
        let n = &node.inner;
        for (id, state) in [
            ("w-a1", "open"),
            ("w-a2", "open"),
            ("w-a3", "open"),
            ("w-a4", "declined"),
        ] {
            let mut w = request(n, id, "open");
            wait(n, "ambient", &asks(&w));
            if state != "open" {
                w = request(n, id, state);
            }
            assert_eq!(w.is_open_request(), state == "open");
        }
        // Someone's own words about a request that is answered stay.
        let quoted = asks(&request(n, "w-a4", "declined"));
        wait(n, "normal", &quoted);

        let got = go(n);
        assert_eq!(got.len(), 2, "{got:#?}");
        assert!(got[0].starts_with("[work] 3 requests to \u{201c}App\u{201d} wait for an answer."));
        assert!(got[0].contains("\n- w-a2 [open p2 request] Fix it, from @x@y@far"));
        assert!(!got[0].contains("w-a4"));
        assert_eq!(got[1], quoted);

        // It still waits (the write failed), and more is answered.
        assert_eq!(go(n), got);
        request(n, "w-a1", "accepted");
        request(n, "w-a2", "accepted");
        let one = go(n);
        assert!(one[0].starts_with("[work] 1 request to"), "{}", one[0]);
        assert!(one[0].contains("- w-a3 ["));
        // Another arrives beside it.
        wait(n, "ambient", &asks(&request(n, "w-a5", "open")));
        assert!(go(n)[1].starts_with("[work] 2 requests to"));
        request(n, "w-a3", "accepted");
        request(n, "w-a5", "accepted");
        // Every way out of the store goes through here.
        assert!(crate::delivery::notes(n, "a@r").is_empty());
        let waits = n.store.pending_for("a@r").unwrap();
        assert_eq!(waits.len(), 2);
        let (out, labels) = crate::delivery::prepare(n, "a@r", waits);
        assert_eq!((out.len(), labels.len()), (1, 1));
        assert_eq!(out[0].body, quoted);
        assert_eq!(go(n), [quoted]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_lone_open_request_and_an_unknown_item_stay_as_written() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::asking::tests::rig_as(t.path(), "builder");
        let n = &node.inner;
        let text = asks(&request(n, "w-b1", "open"));
        wait(n, "ambient", &text);
        assert_eq!(go(n), std::slice::from_ref(&text));
        let gone = text.replace("w-b1", "w-b2");
        wait(n, "ambient", &gone);
        assert_eq!(go(n), [text, gone]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_assignment_goes_when_it_no_longer_holds() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::asking::tests::rig_as(t.path(), "builder");
        let n = &node.inner;
        let mine = put(n, "w-c1", json!({ "assignee": "a@r" }));
        let text = format!("[work] {} is assigned to you.", mine.line());
        wait(n, "ambient", &text);
        assert_eq!(go(n), std::slice::from_ref(&text));
        put(n, "w-c1", json!({ "assignee": "b@r" }));
        assert!(go(n).is_empty());
        wait(n, "ambient", &text);
        put(n, "w-c1", json!({ "assignee": "a@r", "status": "done" }));
        assert!(go(n).is_empty());
        // How a request of its own ended is still news.
        let ended = format!(
            "[work] Your request {} in \u{201c}App\u{201d} is done: shipped",
            mine.line()
        );
        wait(n, "ambient", &ended);
        assert_eq!(go(n), [ended]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn joined_and_left_become_what_remains() {
        let t = tempfile::tempdir().unwrap();
        let node = crate::asking::tests::rig_as(t.path(), "builder");
        let n = &node.inner;
        let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let (none, b, bc) = (set(&[]), set(&["b@s@pc"]), set(&["b@s@pc", "c@s@pc"]));
        // The team on this rig is the agent alone.
        wait(n, "ambient", &team_text("App", &none, &b));
        wait(n, "ambient", &team_text("App", &b, &bc));
        wait(n, "ambient", &team_text("App", &bc, &none));
        assert!(go(n).is_empty(), "nothing changed in the end");

        wait(n, "ambient", &team_text("App", &b, &bc));
        wait(n, "ambient", &team_text("App", &bc, &none));
        assert_eq!(
            go(n),
            ["[project] On the operator's project \u{201c}App\u{201d}: @b@s@pc left. With you now: nobody."]
        );
    }

    #[test]
    fn a_late_notice_says_when_it_was_written() {
        let m = |urgency: &str, at: f64| StoredMessage {
            id: 1,
            uuid: "u".into(),
            thread: None,
            sender: "operator".into(),
            recipient: "a".into(),
            to_display: "@a".into(),
            urgency: urgency.into(),
            body: "hi".into(),
            record_ref: None,
            created_at: at,
            delivered_at: None,
            delivered_via: None,
            ingested_at: None,
            post: None,
        };
        let head = |m| {
            crate::delivery::compose(&[m])
                .lines()
                .next()
                .unwrap()
                .to_owned()
        };
        let old = now_epoch() - 9.0 * 86_400.0;
        assert!(head(m("ambient", old)).contains(" \u{b7} written "));
        assert!(!head(m("ambient", now_epoch())).contains("written"));
        assert!(!head(m("normal", old)).contains("written"));
    }
}
